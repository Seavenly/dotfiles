use collie::terminal_screen::WebLink;
use rune::{PointerPress, PopupItem, PopupMenu, Tx};

use super::{
    ReviewTerminal, TerminalVisit, copy_selection, input_target, jump_live, jump_to_live,
    paste_clipboard, request_review_clipboard,
    routes::{ReviewVisit, RoutedTerminal},
    search, selection,
};
use crate::State;
use crate::command_ui::pane_sizes;

pub(super) fn open(s: &mut State, press: PointerPress, web_link: Option<WebLink>, tx: &mut Tx) {
    let Some(target) = input_target(s) else {
        return;
    };
    let Some(frame) = &s.snapshot.frame else {
        return;
    };
    let visit = TerminalVisit::capture(s, target);
    let selected = frame.rows.iter().any(|row| row.selected.is_some());
    let mut menu = items(
        s,
        selected,
        frame.reading_history,
        web_link.as_ref(),
        &visit.target,
        cfg!(collie_webview),
    );
    menu = menu.item(PopupItem::new("attach-file", "Attach file…"));
    if pane_sizes::can_toggle_focus(s) {
        menu = menu.separator().item(PopupItem::new(
            "side-panels",
            if pane_sizes::side_panels_hidden(s) {
                "Show panels"
            } else {
                "Hide side panels"
            },
        ));
    }
    tx.popup_menu(menu, press, move |s: &mut State, picked, tx| {
        if !visit.current(s) {
            return;
        }
        match picked {
            Some("copy") => copy_selection(s, visit),
            Some("copy-screen") => selection::copy_screen(s, &RoutedTerminal::Main(visit), tx),
            Some("select-text") => selection::begin_touch(s, RoutedTerminal::Main(visit), tx),
            Some("paste") => {
                tx.focus("terminal", false);
                paste_clipboard(s, visit, tx);
            }
            Some("attach-file") => super::file_upload::pick(s, tx),
            Some("attach-image") => {
                super::clipboard_image::pick(s, RoutedTerminal::Main(visit), tx)
            }
            Some("find") => search::open(s, tx),
            Some("live") => jump_live(s, tx),
            Some("side-panels") => pane_sizes::toggle_focus(s, tx),
            #[cfg(collie_webview)]
            Some("open-collie-link") => {
                if let Some(link) = web_link {
                    open_in_collie(s, &RoutedTerminal::Main(visit), &link, tx);
                }
            }
            _ => {
                if let Err(error) = link_action(s, &visit.target, picked, web_link, tx) {
                    crate::command_ui::navigation::set_feedback(s, error, tx);
                }
            }
        }
    });
}

fn items(
    s: &State,
    selected: bool,
    history: bool,
    web_link: Option<&WebLink>,
    target: &collie::backend::Target,
    preview: bool,
) -> PopupMenu {
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("copy", "Copy selection").enabled(selected))
        .item(PopupItem::new("copy-screen", "Copy terminal screen"))
        .item(PopupItem::new("paste", "Paste"));
    if s.compact_layout || cfg!(target_os = "android") {
        menu = menu.item(PopupItem::new("select-text", "Select text"));
    }
    if (!s.review.open || super::clipboard_image::hq_available(s, target))
        && (s.compact_layout || cfg!(target_os = "android"))
    {
        menu = menu.item(PopupItem::new("attach-image", "Attach image…"));
    }
    menu = menu.item(PopupItem::new("find", "Find output"));
    if history {
        menu = menu.item(PopupItem::new("live", "Back to live"));
    }
    if let Some(link) = web_link {
        if !crate::reports::local_files(s, &target.session) && crate::rex_ui::forwardable(link) {
            return menu
                .separator()
                .item(PopupItem::new("open-link", "Preview from Rex…"))
                .item(PopupItem::new("copy-link", "Copy link address"));
        }
        menu = link_items(
            menu,
            link,
            preview,
            crate::reports::local_files(s, &target.session),
        );
    }
    menu
}

fn link_items(mut menu: PopupMenu, link: &WebLink, preview: bool, local_files: bool) -> PopupMenu {
    menu = menu.separator();
    if link.is_session() {
        return menu.item(PopupItem::new("find-session", "Find session"))
            .item(PopupItem::new("copy-link", "Copy link address"));
    }
    if link.is_file() && !local_files {
        return menu
            .item(PopupItem::new("rex-file", "Preview from Rex…"))
            .item(PopupItem::new("copy-link", "Copy link address"));
    }
    if preview {
        menu = menu.item(PopupItem::new("open-collie-link", "Open in Collie"));
    }
    if link.is_file() {
        menu = menu
            .item(PopupItem::new(
                "open-link",
                format!("Open {} in its default app", link.authority),
            ))
            .item(PopupItem::new("reveal-link", REVEAL));
    } else if link.opens_outside() {
        menu = menu.item(PopupItem::new(
            "open-link",
            format!("Open {} in browser", link.authority),
        ));
    }
    menu.item(PopupItem::new("copy-link", "Copy link address"))
}

const REVEAL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in folder"
};

fn link_action(
    s: &mut State,
    target: &collie::backend::Target,
    action: Option<&str>,
    link: Option<WebLink>,
    tx: &mut Tx,
) -> Result<(), String> {
    if action == Some("find-session") && let Some(link) = &link && link.is_session() {
        crate::command_ui::finder::open_session(s, &link.url, tx);
        return Ok(());
    }
    if action == Some("open-link")
        && let Some(link) = &link
        && crate::rex_ui::web(s, target, link, tx)
    {
        return Ok(());
    }
    if action == Some("rex-file")
        && let Some(link) = &link
    {
        crate::rex_ui::preview(s, target, link, tx);
        return Ok(());
    }
    if action != Some("copy-link")
        && link
            .as_ref()
            .is_some_and(|link| link.is_file() && !crate::reports::local_files(s, &target.session))
    {
        return Ok(());
    }
    match (action, link) {
        (Some("open-link"), Some(link)) if link.opens_outside() => {
            super::links::open_outside(&link, tx)
        }
        (Some("reveal-link"), Some(link)) => {
            match link.file_path() {
                Some(path) => tx.reveal_path(path).map_err(|error| error.to_string()),
                None => Ok(()),
            }
        }
        (Some("copy-link"), Some(link)) => {
            tx.copy(link.url);
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(collie_webview)]
pub(super) fn open_in_collie(
    s: &mut State,
    terminal: &RoutedTerminal,
    link: &WebLink,
    tx: &mut Tx,
) {
    if !terminal.current(s) || !can_preview(s, terminal) || !super::links::can_open_on_client(s, terminal.target(), link) {
        return;
    }
    if link.is_session() {
        crate::command_ui::finder::open_session(s, &link.url, tx);
        return;
    }
    if link.is_file() && !crate::reports::local_files(s, &terminal.target().session) {
        crate::rex_ui::preview(s, terminal.target(), link, tx);
        return;
    }
    if crate::rex_ui::web(s, terminal.target(), link, tx) {
        return;
    }
    let target = terminal.target().clone();
    let report_id = if link.is_current_terminal_report() {
        let Some(report) = crate::reports::published(s, &target) else {
            crate::command_ui::navigation::set_feedback(
                s, "This terminal has no published report.".into(), tx,
            );
            return;
        };
        Some(collie::server_id::local(&report.id).to_owned())
    } else {
        None
    };
    let report = report_id.as_deref()
        .and_then(|id| collie::report_link::ReportLink::new(id, None))
        .or_else(|| link.report());
    let owner = collie::server_id::server_of(&target.session);
    let report = report.map(|link| (link, collie::server_id::qualify(owner, link.id)));
    if terminal.preview() == Some(ReviewTerminal::Agent)
        && let Some((report, id)) = &report
    {
        let binding = crate::reports::Binding {
            target,
            id: id.clone(),
        };
        if s.show_report_in_review(binding.clone(), tx) {
            crate::local_html::revisit_report_location(
                s, &binding, report.page, report.section, None,
            );
        }
        return;
    }
    if terminal.preview().is_some() {
        s.show_task(&target, tx);
    }
    if s.snapshot.selected.as_ref() != Some(&target) {
        return;
    }
    if let Some((report, id)) = report {
        crate::local_html::show_linked_report(s, &target, &id);
        let binding = crate::reports::Binding {
            target,
            id,
        };
        crate::local_html::revisit_report_location(s, &binding, report.page, report.section, None);
    } else {
        crate::local_html::show_web(s, link);
    }
    tx.focus_when_shown("reload-html", tx.by_keys());
}

pub(super) fn can_preview(s: &State, terminal: &RoutedTerminal) -> bool {
    cfg!(collie_webview)
        && terminal.preview().is_none_or(|kind| {
            kind == ReviewTerminal::Agent && crate::ui::terminal_for(s, terminal.target()).is_some()
        })
}

pub(super) fn review(
    s: &mut State,
    press: PointerPress,
    visit: &ReviewVisit,
    cell: Option<(u16, usize)>,
    tx: &mut Tx,
) {
    let target = RoutedTerminal::Review(visit.clone());
    let Some(frame) = target.frame(s) else {
        return;
    };
    let selected = frame.rows.iter().any(|row| row.selected.is_some());
    let link = cell
        .and_then(|(x, y)| frame.web_link_at(x, y))
        .map(std::borrow::Cow::into_owned);
    let menu = items(
        s,
        selected,
        frame.reading_history,
        link.as_ref(),
        target.target(),
        can_preview(s, &target),
    );
    let visit = visit.clone();
    tx.focus(visit.focus(), false);
    tx.popup_menu(menu, press, move |s: &mut State, picked, tx| {
        if !target.current(s) {
            return;
        }
        match picked {
            Some("select-text") => selection::begin_touch(s, target, tx),
            Some("copy-screen") => selection::copy_screen(s, &target, tx),
            Some("copy") => {
                tx.focus(visit.focus(), false);
                selection::copy_review(s, visit.kind());
            }
            Some("paste") => {
                tx.focus(visit.focus(), false);
                request_review_clipboard(s, visit, tx);
            }
            Some("attach-image") => super::clipboard_image::pick(s, target, tx),
            Some("find") => search::open_target(s, tx, target),
            Some("live") => jump_to_live(s, tx, &target),
            #[cfg(collie_webview)]
            Some("open-collie-link") => {
                if let Some(link) = link {
                    open_in_collie(s, &target, &link, tx);
                }
            }
            _ => {
                if let Err(error) = link_action(s, target.target(), picked, link, tx) {
                    s.notice = error;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_menu_observes_where_file_links_can_open() {
        let file = WebLink::file(std::path::Path::new("/tmp/review.html")).unwrap();
        let phone = link_items(PopupMenu::new(), &file, true, false);
        assert!(phone.find("copy-link").is_some());
        assert!(phone.find("rex-file").is_some());
        for id in ["open-collie-link", "open-link", "reveal-link"] {
            assert!(phone.find(id).is_none(), "Phone offers {id} for a Rex file");
        }

        let desktop = link_items(PopupMenu::new(), &file, true, true);
        assert!(phone.find("rex-file").is_some());
        for id in ["open-collie-link", "open-link", "reveal-link"] {
            assert!(desktop.find(id).is_some(), "Desktop lost {id} for a local file");
        }

        let report = WebLink {
            url: format!("collie://report/{}", "a".repeat(48)),
            authority: "Task report".into(),
        };
        let phone = link_items(PopupMenu::new(), &report, true, false);
        assert!(phone.find("open-collie-link").is_some());
        assert!(phone.find("open-link").is_none());

        let page = WebLink {
            url: "https://example.org/review".into(),
            authority: "example.org".into(),
        };
        let phone = link_items(PopupMenu::new(), &page, true, false);
        assert!(phone.find("open-collie-link").is_some());
        assert!(phone.find("open-link").is_some());
    }
}
