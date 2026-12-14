use collie::{
    hq::{Provider, ReviewDepth},
    worker::Connection,
};
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, auto_grow, col, el, row, text, text_input};

use super::repositories;
use crate::ui::controls::target_size;
use crate::{
    State, theme,
    ui::{
        chrome_button, color, divider, font, form_field, form_overlay, label, primary_button,
        with_availability,
    },
};

const HEADER_HEIGHT: f32 = 44.0;
const ACTIONS_HEIGHT: f32 = 47.0;
const FIELDS: &str = "launch-fields";
const PROMPT: &str = "launch-prompt";
const PROMPT_SCROLL: &str = "launch-prompt-scroll";
const PROMPT_REGION: &str = "launch-prompt-region";
const ERROR_REGION: &str = "launch-error";

/// What the chosen review does, under its options. Claude's reviews run the review-flow
/// skill; Codex's, and a walkthrough, are a prompt. None posts to GitHub.
fn depth_summary(provider: Provider, depth: ReviewDepth) -> &'static str {
    match (provider, depth) {
        (_, ReviewDepth::Walkthrough) => {
            "Summarizes the changes and their intent, notes risks, then waits for your questions."
        }
        (Provider::Claude, ReviewDepth::Quick) => {
            "Runs /review-flow --depth quick: one reviewer for criticals and importants, audited by Codex."
        }
        (Provider::Claude, ReviewDepth::Detailed) => {
            "Runs /review-flow: parallel reviewers, a verifier and a Codex cross-check, with an overview page. Takes longer."
        }
        (Provider::Codex, ReviewDepth::Quick) => {
            "Looks for consequential correctness risks in the changed code and its callers, findings first."
        }
        (Provider::Codex, ReviewDepth::Detailed) => {
            "Reads the changed files, their callers and tests, then findings, open questions and what it couldn't verify."
        }
        (_, ReviewDepth::Feedback) => {
            "Drafts a reply or change for each unresolved request, and waits for you to choose what to apply."
        }
    }
}

pub(crate) fn reveal_error(tx: &mut Tx) {
    tx.scroll_into_view_in(FIELDS, ERROR_REGION);
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.launch.discard_focus.is_some() {
        return false;
    }
    let mods = event.mods;
    if s.launch.review.is_none()
        && mods.ctrl
        && !mods.shift
        && !mods.alt
        && !mods.logo
        && (!cfg!(target_os = "macos") || !mods.cmd)
        && (event.is_command('t')
            || tx.key_base() == Some('t')
            || matches!(&event.key, Key::Text(text) if matches!(text.as_str(), "t" | "\x14")))
    {
        if !tx.key_repeat() {
            set_shell(s, !s.launch.shell, tx);
        }
        return true;
    }
    if event.mods.cmd && !event.mods.alt && matches!(event.key, Key::Enter) {
        if !tx.key_repeat() {
            s.submit_launch(tx);
        }
        return true;
    }
    false
}

fn set_shell(s: &mut State, shell: bool, tx: &mut Tx) {
    if !s.launch.pending && s.launch.shell != shell {
        s.launch.shell = shell;
        s.launch.error = None;
        s.focus_launch_input(tx);
    }
}

fn name_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.launch.split.is_some() && super::leader::consume_text_repeat(s, event, tx, b'A') {
        return true;
    }
    if event.mods == Default::default() {
        match event.key {
            Key::Up => tx.focus("launch-cwd", false),
            Key::Down => tx.focus("launch-prompt", false),
            Key::Enter => {
                if !tx.key_repeat() {
                    s.submit_launch(tx);
                }
            }
            _ => return key(s, event, tx),
        }
        return true;
    }
    key(s, event, tx)
}

fn directory_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods == Default::default() && matches!(event.key, Key::Enter) {
        if s.launch.shell {
            if !tx.key_repeat() {
                s.submit_launch(tx);
            }
        } else {
            s.focus_launch_input(tx);
        }
        return true;
    }
    key(s, event, tx)
}

fn prompt_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods == Default::default() && matches!(event.key, Key::Enter) {
        s.launch.prompt.insert("\n");
        tx.scroll_into_view_in(FIELDS, PROMPT_REGION);
        return true;
    }
    key(s, event, tx)
}

// A system swipe can dismiss the whole form after the IME has gone away.
// Keep the draft in its existing owner until the user explicitly discards it.
fn dismiss(s: &mut State, tx: &mut Tx) {
    if crate::system_back::in_progress()
        && !s.launch.pending
        && (!s.launch.prompt.text.is_empty() || !s.launch.title.text.is_empty())
    {
        let fallback = if s.launch.shell { "launch-cwd" } else { PROMPT };
        s.launch.discard_focus = Some(tx.focused().unwrap_or(fallback).to_owned());
        tx.focus_when_shown("launch-keep", true);
    } else {
        s.cancel_launch(tx);
    }
}

fn keep_draft(s: &mut State, tx: &mut Tx) {
    if let Some(key) = s.launch.discard_focus.take() {
        tx.focus_when_shown(&key, false);
    }
}

fn discard_dialog(bounds: [f32; 4]) -> El {
    let title = "Discard draft?";
    form_overlay("launch-overlay", bounds).padding(6.0).child(
        crate::ui::controls::dialog("launch-confirm", title, theme::CHROME)
            .modal_tx(true, keep_draft)
            .w_full()
            .max_w(320.0)
            .padding(8.0)
            .gap(10.0)
            .child(
                text(title)
                    .font(font(16.0, 650.0))
                    .color(color(theme::TEXT)),
            )
            .child(
                row()
                    .w_full()
                    .gap(4.0)
                    .child(
                        chrome_button("launch-keep", "Keep editing", false, keep_draft)
                            .grow(1.0)
                            .px(4.0)
                            .h(44.0),
                    )
                    .child(
                        crate::ui::danger_button("launch-discard", "Discard", State::cancel_launch)
                            .px(8.0)
                            .h(44.0),
                    ),
            ),
    )
}

fn choose_server(s: &mut State, id: &str, tx: &mut Tx) {
    if s.launch.pending || s.launch.server == id || s.launch.split.is_some()
        || s.launch.review.is_some() || s.launch.from_triage {
        return;
    }
    if let Err(err) = crate::servers::activate(s, id) {
        s.launch.show_error(err.to_string(), tx);
        return;
    }
    // A directory, split or session inherited from another machine is unsafe here.
    s.launch.server = id.to_owned();
    s.launch.session = None;
    s.launch.new_session = true;
    s.launch.repo = None;
    s.launch.cwd = rune::TextEdit::new("");
    s.launch.error = None;
    crate::servers::sync_readers(s);
}

fn destination(s: &State, height: f32, width: f32) -> El {
    let draft = &s.launch;
    let fixed = draft.split.is_some() || draft.review.is_some() || draft.from_triage;
    let mut picker = row().items_center().flex_wrap().gap(6.0)
        .role("group").label("Destination server").child(label("Server"));
    for server in crate::servers::list(s) {
        let id = server.id;
        let selected = draft.server == id;
        if fixed {
            if selected { picker = picker.child(label(&server.name)); }
            continue;
        }
        if !server.enabled && !selected { continue; }
        let key = format!("launch-server/{id}");
        picker = picker.child(chrome_button(&key, &server.name, selected, move |s,tx| choose_server(s, &id, tx))
            .h(height).max_w(width).border(1.0, color(theme::BORDER)).checked(selected)
            .disabled(draft.pending || !server.enabled).press_on_return());
    }
    picker
}

pub(crate) fn view(
    s: &State,
    bounds @ [_, _, width, window_height]: [f32; 4],
    touch: bool,
) -> Option<El> {
    let draft = &s.launch;
    if !draft.open {
        return None;
    }
    if draft.discard_focus.is_some() {
        return Some(discard_dialog(bounds));
    }
    let choice_height = target_size(touch, 28.0);
    let field_height = target_size(touch, 34.0);
    let short = touch && window_height < 240.0;
    let narrow = touch && width < 300.0;
    let inset = if short || narrow { 6.0 } else { 12.0 };
    let header_height = if short { 32.0 } else { HEADER_HEIGHT };
    let content_pad = if narrow { 8.0 } else { 14.0 };
    let field_space = (window_height - header_height - ACTIONS_HEIGHT - 2.0 * inset - 4.0)
        .max(if touch { 0.0 } else { 80.0 });
    let heading = if draft.split.is_some() {
        if draft.shell {
            "New terminal in split"
        } else {
            "New task in split"
        }
    } else if draft.review.is_some() {
        "Review agent"
    } else if draft.shell {
        "New terminal"
    } else {
        "New task"
    };
    let mut providers = row()
        .items_center()
        .gap(if narrow { 2.0 } else { 7.0 })
        .role("group")
        .label(if draft.review.is_some() {
            "Agent provider"
        } else {
            "Terminal type"
        });
    for (provider, key) in [
        (Provider::Claude, "choose-claude"),
        (Provider::Codex, "choose-codex"),
    ] {
        let selected = !draft.shell && draft.provider == provider;
        providers = providers.child(
            chrome_button(key, provider.name(), selected, move |s, tx| {
                if !s.launch.pending {
                    s.launch.provider = provider;
                    set_shell(s, false, tx);
                }
            })
            .h(choice_height)
            .min_w(target_size(touch, 0.0))
            .px(if narrow { 5.0 } else { 8.0 })
            .role("radio")
            .checked(selected)
            .press_on_return()
            .disabled(draft.pending),
        );
    }
    if draft.review.is_none() {
        providers = providers.child(
            chrome_button("choose-shell", "Shell", draft.shell, |s, tx| {
                set_shell(s, true, tx)
            })
            .h(choice_height)
            .role("radio")
            .min_w(target_size(touch, 0.0))
            .px(if narrow { 5.0 } else { 8.0 })
            .checked(draft.shell)
            .press_on_return()
            .disabled(draft.pending)
            .shortcut_hint("Ctrl-T"),
        );
    }
    let mut choices = row()
        .w_full()
        .items_center()
        .flex_wrap()
        .gap(7.0)
        .child(providers);
    let new_destination = if draft.reuse_review {
        "Project space"
    } else {
        "New space"
    };
    if draft.split.is_some() {
        choices = choices
            .child(el().grow(1.0))
            .child(label("Right split").key("launch-split-destination"));
    } else if draft.session.is_some() {
        let existing = s
            .snapshot
            .sessions
            .iter()
            .find(|session| draft.session.as_ref() == Some(&session.session_id))
            .filter(|session| !session.label.is_empty())
            .map(|session| format!("In {}", session.label));
        let destination = if draft.new_session {
            new_destination
        } else {
            existing.as_deref().unwrap_or("Existing space")
        };
        choices = choices.child(el().grow(1.0)).child(
            chrome_button(
                "launch-destination",
                &format!("↔ {destination}"),
                draft.new_session,
                |s, _| {
                    if !s.launch.pending {
                        s.launch.new_session = !s.launch.new_session;
                    }
                },
            )
            .h(choice_height)
            .press_on_return()
            .label(format!("Space destination, {destination}"))
            .border(1.0, color(theme::BORDER))
            .checked(draft.new_session)
            .disabled(draft.pending)
            .max_w((width - 2.0 * (inset + content_pad)).clamp(0.0, 225.0))
            .help("Switch between a tab in the existing space and a new space"),
        );
    } else {
        choices = choices.child(el().grow(1.0)).child(label(new_destination));
    }

    let cwd = form_field(&draft.cwd)
        .key("launch-cwd")
        .h(field_height)
        .min_w(0.0)
        .label("Working directory on Rex")
        .placeholder(
            if draft.review.is_some() {
                "Matching project checkout"
            } else {
                "Home directory"
            },
            color(crate::theme::MUTED),
        );
    let cwd = if draft.pending {
        cwd.disabled(true)
    } else {
        cwd.on_edit(|s: &mut State| &mut s.launch.cwd)
            .on_input_change(|s: &mut State, _| {
                if s.launch.shell && !s.launch.pending {
                    s.launch.error = None;
                }
            })
            .on_input_key(directory_key)
    };
    let choose = chrome_button(
        "launch-choose-repo",
        "Choose repo…",
        false,
        repositories::for_launch,
    )
    .h(choice_height)
    .border(1.0, color(theme::BORDER))
    .press_on_return()
    .disabled(draft.pending);
    let directory = col()
        .gap(5.0)
        .child(label("Working directory on Rex"))
        .child(if narrow {
            col()
                .w_full()
                .gap(4.0)
                .child(cwd.w_full())
                .child(choose.w_full())
        } else {
            row()
                .gap(8.0)
                .items_center()
                .child(cwd.grow(1.0))
                .child(choose)
        });
    let name = form_field(&draft.title)
        .key("launch-name")
        .h(field_height)
        .w_full()
        .label("Task name")
        .placeholder("Optional", color(theme::MUTED));
    let name = if draft.pending {
        name.disabled(true)
    } else {
        name.on_edit(|s: &mut State| &mut s.launch.title)
            .on_input_key(name_key)
    };
    let name = col().gap(5.0).child(label("Task name")).child(name);
    let prompt = text_input(&draft.prompt, font(13.0, 450.0))
        .key(PROMPT)
        .w_full()
        .padding(8.0)
        .label("First message for the agent")
        .color(color(theme::TEXT))
        .placeholder("Optional", color(theme::MUTED));
    let prompt = if draft.pending {
        prompt.disabled(true)
    } else {
        prompt
            .on_edit(|s: &mut State| &mut s.launch.prompt)
            .on_input_change(|_: &mut State, tx| {
                tx.scroll_into_view_in(FIELDS, PROMPT_REGION);
            })
            .on_input_key(prompt_key)
    };
    // Keep the inner text scroller entirely inside the outer form. Otherwise
    // its caret can move behind the fixed action bar when the keyboard opens.
    let show_label = !touch || field_space >= 68.0;
    let editor = auto_grow(prompt, 4, 12);
    let editor = if touch && field_space < 220.0 {
        let available = (field_space - if show_label { 24.0 } else { 0.0 }).max(1.0);
        editor.min_h(available.min(64.0)).max_h(available)
    } else {
        editor
    };
    let prompt = col()
        .key(PROMPT_REGION)
        .gap(5.0)
        .children(show_label.then(|| {
            label(if draft.review.is_some() {
                "Additional instructions"
            } else {
                "First message"
            })
        }))
        .child(
            editor
                .key(PROMPT_SCROLL)
                .on_layout_tx(|s: &mut State, _, tx| {
                    if tx.focused() == Some(PROMPT)
                        && s.launch.prompt.focus == s.launch.prompt.text.len()
                    {
                        tx.scroll_to_bottom_instant(PROMPT_SCROLL);
                        tx.scroll_into_view_in(FIELDS, PROMPT_REGION);
                    }
                    tx.live_only();
                })
                .fill(color(theme::FIELD))
                .radius(4.0),
        );
    let mut fields = col()
        .w_full()
        .padding(content_pad)
        .gap(12.0);
    if crate::servers::multiple(s) {
        fields = fields.child(destination(s, choice_height, (width - 2.0 * (inset + content_pad)).clamp(0.0, 250.0)));
        if !draft.shell && !s.hq_worker.as_ref().is_some_and(|h| h.has_server(&draft.server)) {
            fields = fields.child(label("Connect HQ on this server to start agents.").wrap());
        }
    }
    fields = fields.child(choices)
        .child(directory);
    if !draft.shell {
        fields = fields.child(name);
    }
    if let Some(review) = &draft.review {
        let mut mode = row()
            .items_center()
            .flex_wrap()
            .gap(7.0)
            .role("group")
            .label("Review depth");
        for (depth, title, key) in [
            (
                ReviewDepth::Walkthrough,
                "Walkthrough",
                "review-walkthrough",
            ),
            (ReviewDepth::Quick, "Quick review", "review-quick"),
            (ReviewDepth::Detailed, "Detailed review", "review-detailed"),
            (ReviewDepth::Feedback, "Draft replies", "review-feedback"),
        ] {
            if depth == ReviewDepth::Feedback
                && draft.review_depth != depth
                && !s.review.has_new_feedback(review)
            {
                continue;
            }
            let selected = draft.review_depth == depth;
            mode = mode.child(
                chrome_button(key, title, selected, move |s, _| {
                    if !s.launch.pending {
                        s.launch.review_depth = depth;
                    }
                })
                .h(choice_height)
                .role("radio")
                .checked(selected)
                .press_on_return()
                .disabled(draft.pending),
            );
        }
        fields = fields.child(
            col()
                .gap(6.0)
                .child(mode)
                .child(
                    label(depth_summary(draft.provider, draft.review_depth))
                        .key("review-depth-summary")
                        .wrap(),
                )
                .child(
                    row().child(
                        chrome_button(
                            "launch-another-review",
                            "Use a separate agent",
                            !draft.reuse_review,
                            |s, _| {
                                if !s.launch.pending {
                                    s.launch.reuse_review = !s.launch.reuse_review;
                                }
                            },
                        )
                        .h(choice_height)
                        .role("checkbox")
                        .checked(!draft.reuse_review)
                        .help("Start a fresh agent even when a review session already exists")
                        .press_on_return()
                        .disabled(draft.pending),
                    ),
                ),
        );
    }
    if !draft.shell {
        fields = fields.child(prompt);
    }
    if let Some(error) = &draft.error {
        let mut problem = col().key(ERROR_REGION).gap(6.0).child(
            text(error)
                .role("alert")
                .font(font(12.0, 450.0))
                .wrap()
                .color(color(theme::WORKING)),
        );
        if let Some(url) = draft.review.as_deref().and_then(collie::review::pull_url) {
            problem = problem.child(
                row().child(
                    chrome_button(
                        "launch-open-review-github",
                        "Open PR on GitHub",
                        false,
                        move |s, tx| {
                            if let Err(error) = tx.open_url(&url) {
                                s.launch.show_error(error.to_string(), tx);
                            }
                        },
                    )
                    .h(choice_height)
                    .press_on_return(),
                ),
            );
        }
        fields = fields.child(problem);
    }
    let mut actions = row()
        .w_full()
        .h(ACTIONS_HEIGHT)
        .px(content_pad)
        .gap(if narrow { 4.0 } else { 8.0 })
        .items_center()
        .child(el().grow(1.0));
    if draft.pending {
        actions = actions.child(
            label(if draft.reuse_review {
                "Opening…"
            } else {
                "Starting…"
            })
            .key("launch-pending")
            .role("status"),
        );
    } else {
        let ready = if draft.shell {
            matches!(s.snapshot.connection, Connection::Online(_)) && draft.server == crate::servers::active(s)
        } else {
            s.hq_worker.as_ref().is_some_and(|h| h.has_server(&draft.server))
        };
        actions = actions
            .child(
                chrome_button("launch-cancel", "Cancel", false, State::cancel_launch)
                    .press_on_return()
                    .h(choice_height),
            )
            .child(with_availability(
                primary_button(
                    "launch-start",
                    if draft.reuse_review {
                        "Open agent"
                    } else if draft.shell {
                        "Open terminal"
                    } else {
                        "Start"
                    },
                    State::submit_launch,
                )
                .min_w(if touch { 64.0 } else { 0.0 })
                .px(if narrow { 6.0 } else { 10.0 })
                .h(target_size(touch, 30.0)),
                ready,
            ));
    }

    let title = row()
        .h(header_height)
        .px(14.0)
        .gap(9.0)
        .items_center()
        .child(
            text(heading)
                .font(font(16.0, 650.0))
                .color(color(theme::TEXT))
                .min_w(0.0)
                .truncate(),
        )
        .children(draft.review.as_deref().map(|review| {
            text(review)
                .key("launch-review-reference")
                .font(font(11.0, 550.0).mono())
                .color(color(theme::PROSE))
                .min_w(0.0)
                .truncate_head()
                .help_when_truncated(review)
        }));
    let dialog_label = draft.review.as_deref().map_or_else(
        || heading.to_owned(),
        |review| format!("{heading} for {review}"),
    );
    Some(
        form_overlay("launch-overlay", bounds).padding(inset).child(
            crate::ui::controls::dialog("launch-dialog", dialog_label, crate::theme::CHROME)
                .w_full()
                .max_w(610.0)
                .max_h((window_height - 2.0 * inset).max(0.0))
                .modal_tx(true, dismiss)
                .child(title)
                .child(divider())
                .child(
                    fields
                        .key(FIELDS)
                        .min_h(0.0)
                        .shrink()
                        .max_h(field_space)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .on_layout_tx(move |_: &mut State, _, tx| {
                            if touch {
                                let focus = match tx.focused() {
                                    Some("launch-name") => Some("launch-name"),
                                    Some("launch-cwd") => Some("launch-cwd"),
                                    Some(PROMPT) => Some(PROMPT_REGION),
                                    _ => None,
                                };
                                if let Some(focus) = focus {
                                    tx.scroll_center_unless_visible_in_instant(FIELDS, focus);
                                }
                            }
                            tx.live_only();
                        }),
                )
                .child(divider())
                .child(actions),
        ),
    )
}
