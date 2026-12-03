use std::time::{Duration, Instant};

use collie::{
    backend::{Axis, Target},
    worker::Connection,
};
use rune::{El, Key, KeyEvent, Tx, col, row, text};

use super::{
    CommandView, finder, navigation, palette, pane_sizes, rename, repositories, shortcuts, sidebar,
    split,
};
use crate::{
    State, theme,
    ui::{color, font, label},
};

// The hint appears after a short pause and stays until a key completes or
// cancels the prefix (Escape or Ctrl-G), so it can be read at any pace.
const HINT_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Terminal {
    Main,
    ReviewAgent,
    Tuicr,
    /// No terminal: the prefix began from any other focus (a sidebar row, Epic, a text
    /// field). The keys that act on a terminal don't apply; the rest do.
    Anywhere,
}

pub(super) struct Prefix {
    terminal: Terminal,
    target: Target,
    epoch: u64,
    selection: u64,
    focus: Option<String>,
    began: Instant,
    hinted: bool,
}

#[derive(Clone, Copy)]
pub(super) enum RepeatKey {
    Control(char),
    Text(u8),
    Arrow(split::Direction, bool),
}

fn target(s: &State, terminal: Terminal) -> Option<(Target, u64)> {
    if s.command.shortcuts.is_some() {
        return None;
    }
    if terminal == Terminal::Anywhere {
        let nowhere = Target {
            session: String::new(),
            block: String::new(),
        };
        return Some((nowhere, 0));
    }
    if !matches!(s.snapshot.connection, Connection::Online(_)) {
        return None;
    }
    match terminal {
        Terminal::Main if super::showing_shell_workspace(s) => {
            Some((s.snapshot.selected.clone()?, s.selection_request))
        }
        Terminal::ReviewAgent => {
            let route = s.review_agent_route()?;
            Some((route.target.clone(), route.serial))
        }
        Terminal::Tuicr => Some((s.review_tuicr_target()?, s.selection_request)),
        _ => None,
    }
}

impl Prefix {
    fn active(&self, s: &State, tx: &Tx) -> bool {
        self.epoch == s.snapshot.connection_epoch
            && self.focus.as_deref() == tx.focused()
            && target(s, self.terminal).is_some_and(|(target, selection)| {
                target == self.target && selection == self.selection
            })
    }
}

fn control_letter(event: &KeyEvent, tx: &Tx, letter: char) -> bool {
    let mods = event.mods;
    mods.ctrl
        && !mods.alt
        && !mods.shift
        && !mods.logo
        && (!cfg!(target_os = "macos") || !mods.cmd)
        && (event.is_command(letter)
            || tx.key_base() == Some(letter)
            || matches!(&event.key, Key::Text(text)
                if text.as_bytes().eq_ignore_ascii_case(&[letter as u8])
                    || text.as_bytes() == [letter as u8 & 0x1f]))
}

fn plain_or_shifted(event: &KeyEvent) -> bool {
    let mods = event.mods;
    !mods.ctrl && !mods.cmd && !mods.alt && !mods.logo
}

fn text_key(event: &KeyEvent) -> Option<u8> {
    if !plain_or_shifted(event) {
        return None;
    }
    match &event.key {
        Key::Text(text) => match text.as_bytes() {
            [key] => Some(*key),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn consume_text_repeat(s: &mut State, event: &KeyEvent, tx: &mut Tx, key: u8) -> bool {
    if !tx.key_repeat() {
        s.command.prefix_repeat = None;
    }
    if matches!(s.command.prefix_repeat, Some(RepeatKey::Text(held)) if held == key)
        && text_key(event) == Some(key)
    {
        tx.live_only();
        return true;
    }
    false
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx, terminal: Terminal) -> bool {
    if !s.command.preferences.terminal_leader {
        return false;
    }
    if !tx.key_repeat() {
        s.command.prefix_repeat = None;
    } else if s.command.prefix_repeat.is_some_and(|key| match key {
        RepeatKey::Control(letter) => control_letter(event, tx, letter),
        RepeatKey::Text(letter) => text_key(event) == Some(letter),
        RepeatKey::Arrow(direction, shifted) => {
            plain_or_shifted(event)
                && event.mods.shift == shifted
                && split::Direction::from_arrow(&event.key) == Some(direction)
        }
    }) {
        tx.live_only();
        return true;
    }
    let control_a = control_letter(event, tx, 'a');
    if control_a && tx.key_repeat() {
        return target(s, terminal).is_some();
    }
    if let Some(prefix) = s.command.prefix.as_ref()
        && prefix.terminal == terminal
        && prefix.active(s, tx)
    {
        if tx.key_repeat() {
            return true;
        }
        s.command.prefix = None;
        if control_a {
            return false;
        }
        if event.key != Key::Escape
            && !control_action(s, event, tx, terminal)
            && !action(s, event, tx, terminal)
        {
            if let Some(key) = text_key(event).filter(u8::is_ascii_graphic) {
                let panel = crate::journal::current_panel(s, tx.focused().unwrap_or_default());
                crate::journal::leader_unbound(s, char::from(key), panel);
            }
            navigation::set_feedback(
                s,
                "No shortcut for that key. Ctrl-A then ? shows keys.".into(),
                tx,
            );
        }
        return true;
    }
    s.command.prefix = None;
    if !control_a {
        return false;
    }
    let Some((target, selection)) = target(s, terminal) else {
        return false;
    };
    s.command.prefix = Some(Prefix {
        terminal,
        target,
        epoch: s.snapshot.connection_epoch,
        selection,
        focus: tx.focused().map(str::to_owned),
        began: Instant::now(),
        hinted: false,
    });
    tx.wake_after(HINT_DELAY);
    true
}

fn control_action(s: &mut State, event: &KeyEvent, tx: &mut Tx, terminal: Terminal) -> bool {
    let Some(letter) = ['g', 'l', 'p', 'b']
        .into_iter()
        .find(|&letter| control_letter(event, tx, letter))
    else {
        return false;
    };
    if letter == 'b'
        && (!matches!(terminal, Terminal::Main | Terminal::Anywhere)
            || s.today.open
            || s.review.open
            || s.epic.open)
    {
        return false;
    }
    s.command.prefix_repeat = Some(RepeatKey::Control(letter));
    if letter == 'g' {
        return true;
    }
    let panel = s
        .command
        .usage_journal()
        .then(|| crate::journal::current_panel(s, tx.focused().unwrap_or_default()));
    let (key, name) = match letter {
        'l' => {
            navigation::previous_view(s, tx);
            ("ctrl-l", "previous_view")
        }
        'p' => {
            navigation::previous_space(s, tx);
            ("ctrl-p", "previous_space")
        }
        'b' => {
            pane_sizes::toggle(s, pane_sizes::Pane::Sidebar, tx);
            ("ctrl-b", "toggle_sidebar")
        }
        _ => unreachable!("matched a binding above"),
    };
    if let Some(panel) = panel {
        crate::journal::leader_action(s, key, name, panel);
    }
    true
}

fn action(s: &mut State, event: &KeyEvent, tx: &mut Tx, terminal: Terminal) -> bool {
    let panel = s
        .command
        .usage_journal()
        .then(|| crate::journal::current_panel(s, tx.focused().unwrap_or_default()));
    if terminal == Terminal::Main
        && plain_or_shifted(event)
        && let Some(direction) = split::Direction::from_arrow(&event.key)
    {
        let shifted = event.mods.shift;
        let action = if shifted {
            split::swap(s, direction, tx);
            "swap_panes"
        } else {
            focus_pane(s, direction, tx);
            "focus_pane"
        };
        s.command.prefix_repeat = Some(RepeatKey::Arrow(direction, shifted));
        if let Some(panel) = panel {
            let key = if shifted {
                format!("shift-{}", direction.name())
            } else {
                direction.name().to_owned()
            };
            crate::journal::leader_action(s, key, action, panel);
        }
        return true;
    }
    // Without a terminal, Left and Right (or h and l) move between the view's panes.
    if terminal == Terminal::Anywhere
        && plain_or_shifted(event)
        && !event.mods.shift
        && matches!(event.key, Key::Left | Key::Right)
    {
        navigation::cycle_workspace_focus(s, tx);
        return true;
    }
    let Some(key) = text_key(event) else {
        return false;
    };
    let action = match key {
        b'?' => {
            shortcuts::toggle(s, tx);
            "shortcuts"
        }
        b':' if palette::toggle(s, tx) => "command_palette",
        b's' => {
            finder::toggle(s, tx);
            "finder"
        }
        b'f' => {
            repositories::toggle(s, tx);
            "repositories"
        }
        // Command, as t, r and e open Today, Review and Epic. Notifications keep
        // Command-Option-A.
        b'a' => {
            navigation::command(s, tx);
            "command"
        }
        #[cfg(target_os = "macos")]
        b'v' if s.review.open && s.can_toggle_review_report() => {
            s.toggle_review_report(tx);
            "task_report"
        }
        #[cfg(target_os = "macos")]
        b'r' if s.html.in_review() => {
            s.show_review_diff(tx);
            "review_patch"
        }
        b'i' if s.hq_worker.is_some() => {
            s.open_notifications(tx);
            "notifications"
        }
        b'd' => {
            crate::notifications::hide_toasts(s);
            "hide_toasts"
        }
        b'r' if s.review.worker.is_some() => {
            if terminal == Terminal::Main {
                navigation::open_related_review(s, tx);
            } else {
                s.show_review(tx);
            }
            "review"
        }
        b't' if s.today.worker.is_some() => {
            s.back_to_today(tx);
            "today"
        }
        b'e' if s.epic.worker.is_some() => {
            let origin = (terminal != Terminal::Anywhere)
                .then(|| target(s, terminal).map(|(target, _)| target))
                .flatten();
            s.show_epic_for(origin.as_ref(), tx);
            "epic"
        }
        b'n' | b'p' => {
            let next = key == b'n';
            navigation::step_agent(s, next, None, tx);
            if next { "next_agent" } else { "previous_agent" }
        }
        b'h' | b'l' if terminal == Terminal::Anywhere => {
            navigation::cycle_workspace_focus(s, tx);
            "focus_pane"
        }
        b'h' | b'j' | b'k' | b'l' if terminal == Terminal::Main => {
            let direction = match key {
                b'h' => split::Direction::Left,
                b'j' => split::Direction::Down,
                b'k' => split::Direction::Up,
                _ => split::Direction::Right,
            };
            focus_pane(s, direction, tx);
            "focus_pane"
        }
        b'%' | b'"' if terminal == Terminal::Main && split::has_controls(s) => {
            let right = key == b'%';
            split::create(
                s,
                if right {
                    Axis::Horizontal
                } else {
                    Axis::Vertical
                },
            );
            if right { "split_right" } else { "split_down" }
        }
        b'z' if terminal == Terminal::Main => {
            if split::visible(s) {
                split::zoom(s, tx);
            } else {
                navigation::set_terminal_feedback(s, "No split panes to zoom", tx);
            }
            "zoom_pane"
        }
        b'/' => {
            if terminal == Terminal::Main {
                crate::terminal::search::open(s, tx);
            } else if !crate::terminal::search::open_review(s, tx) {
                return false;
            }
            "terminal_search"
        }
        b'o' if s.today.open && terminal == Terminal::Main => {
            s.focus_today_pane(tx);
            "focus_today"
        }
        b'o' if terminal == Terminal::Main => {
            sidebar::focus_main(s, tx);
            "focus_sidebar"
        }
        b'o' if s.review.open => {
            crate::review_ui::focus_queue(s, tx);
            "focus_review_queue"
        }
        b'o' if s.today.open => {
            s.focus_today_pane(tx);
            "focus_today"
        }
        b'o' if s.epic.open => {
            navigation::cycle_workspace_focus(s, tx);
            "focus_pane"
        }
        b'o' => {
            sidebar::focus_main(s, tx);
            "focus_sidebar"
        }
        b'b' if terminal == Terminal::Main && !s.today.open => {
            super::worktrees::review_branch(s, tx);
            "branch_review"
        }
        b'g' if terminal == Terminal::Main && split::has_controls(s) => {
            super::worktrees::open_lazygit(s, tx);
            "lazygit_split"
        }
        b'c' if s.hq_worker.is_some() && terminal == Terminal::Main => {
            s.begin_launch(tx);
            "new_agent"
        }
        b'A' if s.hq_worker.is_some() && terminal == Terminal::Main && split::has_controls(s) => {
            s.begin_split_launch(tx);
            "new_agent_split"
        }
        b'C' if terminal == Terminal::Main => {
            s.begin_shell_launch(tx);
            "new_shell"
        }
        b',' if !matches!(terminal, Terminal::Tuicr | Terminal::Anywhere) => {
            if !target(s, terminal)
                .is_some_and(|(target, _)| rename::exact_terminal(s, &target, tx))
            {
                return false;
            }
            "rename_task"
        }
        b'x' if terminal == Terminal::Main => {
            if let Some(target) = s.snapshot.selected.clone() {
                s.ask_terminal_close(target, tx);
            }
            "close_task"
        }
        b'X' if terminal == Terminal::Main => {
            if let Some(target) = s.snapshot.selected.clone() {
                crate::task_cleanup_ui::open(s, &target, tx);
            }
            "task_cleanup"
        }
        b'w' if s.hq_worker.is_some() && terminal == Terminal::Main => {
            if let Some(target) = s.snapshot.selected.clone() {
                s.edit_wait(target, tx);
            }
            "edit_wait"
        }
        // As tmux's prefix R does: start a meeting recording, or stop and transcribe it.
        #[cfg(target_os = "macos")]
        b'R' if super::recorder::installed() => {
            super::recorder::toggle(s, tx);
            "recorder"
        }
        b'P' if terminal == Terminal::Main && !s.today.open => {
            pane_sizes::toggle(s, pane_sizes::Pane::Inspector, tx);
            "toggle_inspector"
        }
        b'1'..=b'9' => {
            navigation::numbered_agent(s, usize::from(key - b'1'), tx);
            "numbered_agent"
        }
        _ => return false,
    };
    s.command.prefix_repeat = Some(RepeatKey::Text(key));
    if let Some(panel) = panel {
        crate::journal::leader_action(s, char::from(key), action, panel);
    }
    true
}

/// Ctrl-A then an arrow (or h j k l) moves between split panes. Left from the leftmost
/// pane carries on into the panel beside the terminal, as `o` does: Spaces and Agents, or
/// Today's Brief and Triage.
fn focus_pane(s: &mut State, direction: split::Direction, tx: &mut Tx) {
    if split::focus(s, direction, tx) {
        return;
    }
    if direction == split::Direction::Left {
        if s.today.open {
            s.focus_today_pane(tx);
        } else {
            sidebar::focus_main(s, tx);
        }
    } else if !split::visible(s) {
        navigation::set_terminal_feedback(s, "No split panes to move between", tx);
    }
}

/// Ctrl-A from any focus but a terminal, which runs the prefix through its own key handler
/// (so a second Ctrl-A reaches the program). Called before the focused element sees the
/// key, so a text field's Ctrl-A starts the prefix too; a second one goes on to the field.
/// With a terminal showing, the prefix is the main terminal's, as it was from the sidebar.
pub(crate) fn preview(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if super::layers::terminal(tx.focused().unwrap_or_default()) {
        return false;
    }
    let terminal = if target(s, Terminal::Main).is_some() {
        Terminal::Main
    } else {
        Terminal::Anywhere
    };
    key(s, event, tx, terminal)
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(prefix) = &s.command.prefix else {
        return false;
    };
    if !prefix.active(s, tx) {
        s.command.prefix = None;
        return true;
    }
    if prefix.began.elapsed() >= HINT_DELAY && !prefix.hinted {
        s.command
            .prefix
            .as_mut()
            .expect("prefix remained active")
            .hinted = true;
        return true;
    }
    false
}

pub(crate) fn cancel(s: &mut State) {
    s.command.prefix = None;
}

pub(super) fn navigation_keys(s: &State) -> [(&'static str, &'static str); 6] {
    let panel = if s.review.open {
        "Focus the Review queue"
    } else if s.epic.open {
        "Focus another pane"
    } else if s.today.open {
        "Focus Triage or Brief"
    } else {
        "Focus Spaces or Agents"
    };
    [
        ("O", panel),
        ("S", "Find a task"),
        ("F", "Browse repositories"),
        ("/", "Find terminal output"),
        (":", "Command palette"),
        ("?", "Open Shortcuts"),
    ]
}

/// The prefix's own keys for this view: where to go, what to open, then how to stop.
type Keys = Vec<(String, &'static str)>;

// The hint's columns, and the key column inside each.
const COLUMN: f32 = 252.0;
const KEY_WIDTH: f32 = 86.0;

/// Every prefix key that applies here, as `action` and `control_action` bind them: where
/// to go and what to open, then what acts on the terminal or task.
fn prefix_keys(s: &State, terminal: Terminal) -> (Keys, Keys) {
    let main = terminal == Terminal::Main;
    let command_view = !(s.today.open || s.review.open || s.epic.open);
    let splits = main && split::has_controls(s);
    let hq = s.hq_worker.is_some();
    #[cfg(target_os = "macos")]
    let report = s.review.open && s.can_toggle_review_report();
    #[cfg(target_os = "macos")]
    let report_close = if s.review.report_only() {
        "Return to the terminal"
    } else {
        "Return to the patch"
    };
    #[cfg(not(target_os = "macos"))]
    let report_close = "Return to the patch";
    #[cfg(not(target_os = "macos"))]
    let report = false;
    #[cfg(target_os = "macos")]
    let in_report = s.html.in_review();
    #[cfg(not(target_os = "macos"))]
    let in_report = false;
    let pick = |rows: &[(bool, &str, &'static str)]| -> Keys {
        rows.iter()
            .filter(|(available, ..)| *available)
            .map(|(_, key, action)| ((*key).to_owned(), *action))
            .collect()
    };
    let mut go: Keys = navigation_keys(s)
        .into_iter()
        .map(|(key, action)| (key.to_owned(), action))
        .collect();
    go.extend(pick(&[
        (main, "H J K L", "Move between panes"),
        (terminal == Terminal::Anywhere, "← →", "Move between panes"),
        (true, "N / P", "Next or previous agent"),
        (true, "1–9", "Go to that agent"),
        (!command_view, "A", "Open Command"),
        (s.today.worker.is_some(), "T", "Open Today"),
        (in_report, "R", report_close),
        (s.review.worker.is_some() && !in_report, "R", "Open Review"),
        (s.epic.worker.is_some(), "E", "Open Epic"),
        (report && !in_report, "V", "Open the task report"),
        (hq, "I", "Open notifications"),
        (true, "Ctrl-L", "Last view"),
        (true, "Ctrl-P", "Last space"),
    ]));
    let act = pick(&[
        (hq && main, "C", "Start an agent"),
        (hq && splits, "Shift-A", "Start an agent in a split"),
        (main, "Shift-C", "New terminal"),
        (splits, "% / \"", "Split right or down"),
        (main, "Z", "Zoom the pane"),
        (main, "Shift-arrow", "Swap with a neighbor"),
        (
            !matches!(terminal, Terminal::Tuicr | Terminal::Anywhere),
            ",",
            "Rename the task or tab",
        ),
        (hq && main, "W", "Set or edit a wait"),
        (main, "X", "Close the task"),
        (main, "Shift-X", "Preview task cleanup"),
        (
            hq && main && !s.today.open,
            "B",
            "Review a local branch in tuicr",
        ),
        (splits, "G", "Open lazygit in a split"),
        (main && !s.today.open, "Shift-P", "Toggle the inspector"),
        (
            matches!(terminal, Terminal::Main | Terminal::Anywhere) && command_view,
            "Ctrl-B",
            "Toggle Spaces and Agents",
        ),
        (recorder_installed(), "Shift-R", recorder_action()),
        (true, "D", "Hide on-screen toasts"),
        (true, "Esc", "Cancel the prefix"),
    ]);
    (go, act)
}

/// Whether the dotfiles recorder is here for Shift-R. It is the Mac's.
pub(super) fn recorder_installed() -> bool {
    #[cfg(target_os = "macos")]
    {
        super::recorder::installed()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// What Shift-R does now: starts a recording, or stops the one running.
fn recorder_action() -> &'static str {
    #[cfg(target_os = "macos")]
    if super::recorder::recording() {
        return "Stop and transcribe the recording";
    }
    "Start a meeting recording"
}

/// The keys at hand while the prefix waits, in layers from the most specific: the focused
/// item, its panel, then the prefix's own keys.
pub(crate) fn hint(s: &State, width: f32) -> Option<El> {
    let prefix = s.command.prefix.as_ref().filter(|prefix| prefix.hinted)?;
    let render = |id: String, key: &str, title: &str| {
        row()
            .key(id)
            .h(20.0)
            .items_center()
            .gap(8.0)
            .child(
                text(crate::ui::keycap(key).into_owned())
                    .w(KEY_WIDTH)
                    .font(font(11.0, 600.0).mono())
                    .color(color(theme::TEXT)),
            )
            .child(label(title).truncate())
    };
    let heading = |title: &str, tone: theme::Role| {
        text(title.to_owned())
            .font(font(11.0, 600.0))
            .color(color(tone))
            .pb(2.0)
    };
    let layers = super::layers::for_focus(s, prefix.focus.as_deref().unwrap_or_default());
    let here = (!layers.is_empty()).then(|| {
        col()
            .w(COLUMN)
            .gap(10.0)
            .children(layers.iter().map(|layer| {
                col().children(std::iter::once(heading(layer.title, theme::MUTED)).chain(
                    layer.keys.iter().enumerate().map(|(index, (key, action))| {
                        render(format!("prefix-layer/{}/{index}", layer.title), key, action)
                    }),
                ))
            }))
    });
    let (go, act) = prefix_keys(s, prefix.terminal);
    let column =
        |title: &str, keys: &Keys| {
            col()
                .w(COLUMN)
                .child(heading(title, theme::ACCENT))
                .children(keys.iter().map(|(key, action)| {
                    render(format!("terminal-prefix-choice/{key}"), key, action)
                }))
        };
    let own = row()
        .gap(18.0)
        .items_start()
        .child(column("Ctrl-A · Go to", &go))
        .child(column("Ctrl-A · Act", &act));
    // Three columns side by side when the window has room; else the layers above.
    let frame = if width >= 3.0 * COLUMN + 140.0 {
        row()
    } else {
        col()
    };
    Some(
        frame
            .key("terminal-prefix-hint")
            .role("status")
            .label("Ctrl-A prefix is active. Press question mark for Shortcuts.")
            .pin(None, None, Some(16.0), Some(46.0))
            .radius(6.0)
            .padding(12.0)
            .gap(18.0)
            .items_start()
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::CHROME))
            .children(here)
            .child(own),
    )
}

pub(super) fn setting(s: &State) -> El {
    let enabled = s.command.preferences.terminal_leader;
    crate::ui::chrome_button(
        "terminal-prefix-toggle",
        if enabled { "Ctrl-A prefix on" } else { "Ctrl-A prefix off" },
        enabled,
        move |s, _| {
            cancel(s);
            CommandView::change(s, move |prefs| prefs.terminal_leader = !enabled);
        },
    )
    .press_on_return()
    .checked(enabled)
    .help("Use Ctrl-A as a shortcut prefix inside a Rex terminal. Press Ctrl-A twice to send it to the terminal.")
}
