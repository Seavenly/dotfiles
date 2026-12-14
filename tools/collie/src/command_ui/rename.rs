use collie::{
    backend::{LabelTarget, Target},
    worker::Command,
};
use rune::{El, Key, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};
use tokio::sync::oneshot;

use crate::{
    State, theme,
    ui::{chrome_button, color, divider, font, form_overlay, label, primary_button, terminal_for},
};

const FIELD: &str = "rename-value";

pub(super) struct Editor {
    subject: Subject,
    value: TextEdit,
    response: Option<oneshot::Receiver<Result<(), String>>>,
    error: Option<String>,
    menu_trigger: Option<&'static str>,
}

enum Subject {
    Rex(LabelTarget),
    Agent(String),
}

impl Subject {
    fn title(&self) -> &'static str {
        match self {
            Self::Rex(LabelTarget::Session(_)) => "Rename space",
            Self::Rex(LabelTarget::Block(_)) => "Rename terminal",
            Self::Rex(LabelTarget::Window { .. }) => "Rename tab",
            Self::Agent(_) => "Rename agent task",
        }
    }

    fn allows_default(&self) -> bool {
        matches!(self, Self::Rex(LabelTarget::Window { .. }))
    }
}

pub(super) fn space(s: &mut State, id: &str, tx: &mut Tx) {
    if let Some(space) = s
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id == id)
    {
        let name = space.label.clone();
        open(
            s,
            tx,
            Subject::Rex(LabelTarget::Session(id.to_owned())),
            name,
        );
    }
}

pub(super) fn terminal(s: &mut State, target: &Target, tx: &mut Tx) {
    if let Some(block) = terminal_for(s, target) {
        let name = block.label.clone();
        open(
            s,
            tx,
            Subject::Rex(LabelTarget::Block(target.clone())),
            name,
        );
    }
}

pub(super) fn window(s: &mut State, session: &str, id: &str, tx: &mut Tx) {
    if let Some(window) = s
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id == session)
        .and_then(|space| space.windows.iter().find(|window| window.window_id == id))
    {
        let name = window.custom_label().unwrap_or_default().to_owned();
        let target = LabelTarget::Window {
            session: session.to_owned(),
            window: id.to_owned(),
        };
        open(s, tx, Subject::Rex(target), name);
    }
}

pub(super) fn agent(s: &mut State, id: &str, tx: &mut Tx) {
    if let Some(agent) = s.tracked_agent(id) {
        let name = agent.title.clone();
        open(s, tx, Subject::Agent(id.to_owned()), name);
    }
}

pub(super) fn task(s: &mut State, target: &Target, tx: &mut Tx) {
    if let Some(id) = s
        .active_terminal_agent(target)
        .map(|agent| agent.id.clone())
    {
        agent(s, &id, tx);
    } else {
        terminal(s, target, tx);
    }
}

pub(super) fn exact_terminal(s: &mut State, target: &Target, tx: &mut Tx) -> bool {
    if let Some(id) = s
        .active_terminal_agent(target)
        .map(|agent| agent.id.clone())
    {
        agent(s, &id, tx);
    } else if let Some(block) = terminal_for(s, target) {
        if let Some(id) = block.window_id.clone() {
            window(s, &target.session, &id, tx);
        } else {
            terminal(s, target, tx);
        }
    }
    s.command.rename.is_some()
}

fn open(s: &mut State, tx: &mut Tx, subject: Subject, name: String) {
    s.hide_report();
    let mut value = TextEdit::new(name);
    value.set_selection(0, value.text.len());
    let menu_trigger = s.take_active_menu_trigger();
    s.command.rename = Some(Editor {
        subject,
        value,
        response: None,
        error: None,
        menu_trigger,
    });
    tx.focus(FIELD, false);
}

fn save(s: &mut State, _: &mut Tx) {
    let ready = s
        .command
        .rename
        .as_ref()
        .is_some_and(|editor| match &editor.subject {
            Subject::Agent(_) => true,
            Subject::Rex(
                LabelTarget::Session(session)
                | LabelTarget::Window { session, .. }
                | LabelTarget::Block(Target { session, .. }),
            ) => super::tabs::actions::space_online(s, session),
        });
    let Some(editor) = &mut s.command.rename else {
        return;
    };
    if editor.response.is_some() {
        return;
    }
    let name = editor.value.text.trim();
    if (name.is_empty() && !editor.subject.allows_default())
        || name.chars().count() > 128
        || name.chars().any(char::is_control)
    {
        editor.error = Some("Enter a name of 1 to 128 characters.".into());
        return;
    }
    let (reply, response) = oneshot::channel();
    let save_rex = |target, reply| {
        let epoch = s.snapshot.connection_epoch;
        s.worker
            .as_ref()
            .filter(|_| ready)
            .ok_or_else(|| "Reconnect to Rex to save the name.".to_owned())
            .and_then(|worker| {
                worker
                    .send_for(
                        epoch,
                        Command::SetLabel {
                            target,
                            label: name.to_owned(),
                            epoch,
                            reply,
                        },
                    )
                    .map_err(|error| error.to_string())
            })
    };
    let result = match &editor.subject {
        Subject::Rex(target) => save_rex(target.clone(), reply),
        Subject::Agent(id) => s
            .hq_worker
            .as_ref()
            .ok_or_else(|| "Connect to HQ to save the task name.".to_owned())
            .and_then(|worker| {
                worker
                    .rename_agent(id, name, reply)
                    .map_err(|error| error.to_string())
            }),
    };
    match result {
        Ok(()) => {
            editor.error = None;
            editor.response = Some(response);
        }
        Err(error) => editor.error = Some(error),
    }
}

fn close(s: &mut State) {
    if s.command
        .rename
        .as_ref()
        .is_some_and(|editor| editor.response.is_none())
    {
        s.command.rename = None;
    }
}

pub(crate) fn poll(s: &mut State) -> bool {
    let Some(editor) = &mut s.command.rename else {
        return false;
    };
    let Some(response) = &mut editor.response else {
        return false;
    };
    match response.try_recv() {
        Ok(Ok(())) => s.command.rename = None,
        Ok(Err(error)) => {
            editor.response = None;
            editor.error = Some(error);
        }
        Err(oneshot::error::TryRecvError::Closed) => {
            editor.response = None;
            editor.error =
                Some("The connection changed. Check the current name before retrying.".into());
        }
        Err(oneshot::error::TryRecvError::Empty) => return false,
    }
    true
}

pub(crate) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let editor = s.command.rename.as_ref()?;
    let busy = editor.response.is_some();
    let title = editor.subject.title();
    let short = height < 240.0;
    let mut form = col()
        .w_full()
        .gap(if short { 8.0 } else { 12.0 })
        .padding(if short { 9.0 } else { 14.0 })
        .child(
            text(title)
                .font(font(16.0, 650.0))
                .color(color(theme::TEXT)),
        )
        .child(
            text_input(&editor.value, font(14.0, 500.0))
                .key(FIELD)
                .label(title)
                .disabled(busy)
                .single_line()
                .align_y(rune::Align::Center)
                .h(if touch { 44.0 } else { 36.0 })
                .px(9.0)
                .w_full()
                .radius(5.0)
                .fill(color(theme::FIELD))
                .color(color(theme::TEXT))
                .on_edit(|s: &mut State| {
                    &mut s
                        .command
                        .rename
                        .as_mut()
                        .expect("rename editor is open")
                        .value
                })
                .on_input_key(|s: &mut State, event, tx| {
                    if super::leader::consume_text_repeat(s, event, tx, b',') {
                        true
                    } else if event.key == Key::Enter {
                        save(s, tx);
                        true
                    } else {
                        false
                    }
                }),
        );
    if let Some(error) = &editor.error {
        form = form.child(label(error).wrap().color(color(theme::WORKING)));
    }
    let secondary_height = if touch { 44.0 } else { 28.0 };
    let primary_height = if touch { 44.0 } else { 30.0 };
    let actions = row().w_full().gap(6.0).items_center().child(el().grow(1.0));
    let actions = if busy {
        actions.child(label("Saving…"))
    } else {
        actions
            .children(editor.subject.allows_default().then(|| {
                chrome_button("rename-default", "Use default", false, |s, tx| {
                    if let Some(editor) = &mut s.command.rename {
                        editor.value.replace_text("");
                    }
                    save(s, tx);
                })
                .press_on_return()
                .h(secondary_height)
            }))
            .child(
                chrome_button("rename-cancel", "Cancel", false, |s, _| close(s))
                    .press_on_return()
                    .h(secondary_height),
            )
            .child(primary_button("rename-save", "Save", save).h(primary_height))
    };
    let dialog = crate::ui::controls::dialog("rename-dialog", title, theme::CHROME)
        .w((width - 24.0).clamp(0.0, 388.0))
        .max_h((height - 16.0).max(0.0))
        .modal(!busy, close)
        .child(form.shrink().min_h(0.0).scroll(ScrollSpec::default()))
        .child(divider())
        .child(
            actions
                .padding(if short { 6.0 } else { 9.0 })
                .shrink_by(0.0),
        );
    let dialog = if let Some(trigger) = editor.menu_trigger {
        dialog.focus_return(trigger)
    } else {
        dialog
    };
    Some(form_overlay("rename-overlay", bounds).child(dialog))
}
