//! The HTML pages a task's agent wrote or named, such as an overview of a review or a design:
//! a quiet footer link that opens the list, each page opening in the Browser view, which can
//! hand it to its default app when it needs scripts. HQ keeps
//! them as the agent writes them or names them in a reply, so they needn't be found again in
//! the scrollback.

use std::path::Path;

use collie::hq::{Agent, TaskPage};
use rune::{El, Tx, col, row, text};

use super::attention::OUTER_SCROLL;
use crate::{
    State, theme,
    ui::{chrome_button, color, font, label},
};

pub(super) const PAGES: &str = "task-pages";
const LIST: &str = "task-page-list";

#[derive(Default)]
pub(crate) struct Pages {
    /// The conversation whose list is open.
    open: Option<String>,
}

pub(crate) fn of_agent<'a>(s: &'a State, agent: &'a str) -> impl Iterator<Item = &'a TaskPage> {
    s.attention
        .task_pages
        .iter()
        .filter(move |page| page.agent == agent)
}

pub(super) fn any(s: &State, agent: &Agent) -> bool {
    of_agent(s, &agent.id).next().is_some()
}

fn open(s: &State, agent: &Agent) -> bool {
    s.command.inspector.pages.open.as_deref() == Some(agent.id.as_str())
}

/// The footer's link, once the task has a page: how many it has.
pub(super) fn footer_link(s: &State, agent: &Agent) -> Option<El> {
    let count = of_agent(s, &agent.id).count();
    if count == 0 {
        return None;
    }
    let id = agent.id.clone();
    let title = if count == 1 {
        "1 page".to_owned()
    } else {
        format!("{count} pages")
    };
    Some(
        super::footer_toggle(PAGES, &title, open(s, agent), move |s, tx| {
            let pages = &mut s.command.inspector.pages;
            if pages.open.as_deref() == Some(id.as_str()) {
                pages.open = None;
            } else {
                pages.open = Some(id.clone());
                tx.scroll_into_view_in(OUTER_SCROLL, LIST);
            }
        })
        .label(format!("HTML pages from this task, {count}"))
        .help("Overviews and other pages this task's agent wrote"),
    )
}

/// The open list for the task: its pages, the newest first.
pub(super) fn body(s: &State, agent: &Agent) -> Option<El> {
    if !open(s, agent) || !any(s, agent) {
        return None;
    }
    let now = crate::ui::unix_time();
    Some(
        col().key(LIST).w_full().min_w(0.0).gap(10.0).children(
            of_agent(s, &agent.id)
                .enumerate()
                .map(|(index, page)| entry(page, index, now)),
        ),
    )
}

fn entry(page: &TaskPage, index: usize, now: u64) -> El {
    let path = Path::new(&page.path);
    let name = path.file_name().map_or_else(
        || page.path.clone(),
        |name| name.to_string_lossy().into_owned(),
    );
    let place = path
        .parent()
        .map(|folder| near_home(&folder.to_string_lossy()))
        .unwrap_or_default();
    let detail = match age(now, page.modified) {
        // The age first, since a long folder truncates.
        Some(age) => format!("{age} · {place}"),
        None => place,
    };
    let shown = page.path.clone();
    let copied = page.path.clone();
    let actions = row().gap(2.0).items_center().group_opacity(0.0, 1.0).child(
        chrome_button(
            &format!("task-page-copy/{index}"),
            "Copy",
            false,
            move |_, tx| {
                tx.copy(copied.clone());
                tx.announce("Page path copied", rune::LiveRegion::Polite);
            },
        )
        .h(20.0)
        .px(5.0)
        .label("Copy the page's path"),
    );
    row()
        .key(format!("task-page/{index}"))
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .hover_group()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .role("link")
                .label(&name)
                .help(&page.path)
                .focusable(true)
                .focus_ring(1.0, 3.0, color(theme::LINK))
                .on_press_tx(crate::journal::press(
                    "task-page-open",
                    move |s: &mut State, tx| show(s, &shown, tx),
                ))
                .child(
                    text(&name)
                        .font(font(12.0, 400.0))
                        .color(color(theme::LINK))
                        .truncate(),
                )
                .child(label(detail).truncate()),
        )
        .child(actions)
}

/// Opens the page in the Browser view, where a task report opens too.
fn show(s: &mut State, path: &str, tx: &mut Tx) {
    if !Path::new(path).is_file() {
        let message = "This page isn't on this computer anymore.";
        crate::command_ui::navigation::set_feedback(s, message.into(), tx);
        tx.announce(message, rune::LiveRegion::Polite);
        return;
    }
    #[cfg(target_os = "macos")]
    if let Some(link) = collie::terminal_screen::WebLink::file(Path::new(path)) {
        crate::local_html::show_web(s, &link);
        tx.focus_when_shown("reload-html", tx.by_keys());
        return;
    }
    if let Err(error) = tx.open_path(Path::new(path)) {
        crate::command_ui::navigation::set_feedback(s, error.to_string(), tx);
    }
}

/// `folder` with the home folder written as `~`, as the terminal shows it.
fn near_home(folder: &str) -> String {
    match std::env::var("HOME") {
        Ok(home)
            if !home.is_empty()
                && folder
                    .strip_prefix(&home)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/')) =>
        {
            format!("~{}", &folder[home.len()..])
        }
        _ => folder.to_owned(),
    }
}

/// How long ago the page last changed, such as "5m ago".
fn age(now: u64, modified: u64) -> Option<String> {
    let elapsed = now.checked_sub(modified / 1000)?;
    Some(match elapsed {
        0..=59 => "Just now".into(),
        60..=3599 => format!("{}m ago", elapsed / 60),
        3600..=86399 => format!("{}h ago", elapsed / 3600),
        _ => format!("{}d ago", elapsed / 86400),
    })
}

#[cfg(test)]
mod tests {
    use super::{age, near_home};

    #[test]
    fn a_page_reads_by_its_folder_and_age() {
        assert_eq!(age(1_000_120, 1_000_000_000).as_deref(), Some("2m ago"));
        assert_eq!(age(1_000_000, 1_000_000_000).as_deref(), Some("Just now"));
        assert_eq!(age(10, 20_000), None);
        let home = std::env::var("HOME").unwrap_or_default();
        if !home.is_empty() {
            assert_eq!(
                near_home(&format!("{home}/Documents/overviews")),
                "~/Documents/overviews"
            );
        }
        assert_eq!(near_home("/opt/pages"), "/opt/pages");
        if !home.is_empty() {
            assert_eq!(
                near_home(&format!("{home}2/pages")),
                format!("{home}2/pages")
            );
        }
    }
}
