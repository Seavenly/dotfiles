//! In-app notifications and their transient previews.
use crate::{
    State, theme,
    ui::{chrome_button, color, dot, font, label},
};
use collie::hq::Notification;
use rune::{Color, Cx, El, Key, LineCap, Path, ScrollSpec, Shape, Tx, canvas, col, el, row, text};

#[cfg(all(target_os = "android", collie_webview))]
pub(crate) mod android;
mod archive;
#[cfg(any(all(target_os = "android", collie_webview), test))]
mod background_lease;
mod center;
#[cfg(target_os = "macos")]
pub(crate) mod desktop;
#[cfg(all(target_os = "android", collie_webview))]
pub(crate) use android as system;
pub(crate) use archive::{ArchiveUndo, poll as poll_archive, undo_archive, undo_identity};
use center::open_toast;
pub(super) use center::{focus_first, sync_focus, view as center};
mod completion;
mod rex_completion;
#[cfg(target_os = "macos")]
pub(crate) use desktop as system;

pub(crate) fn channel_settings(s: &State) -> Option<El> {
    let reason = s.blocked_alert_channel?;
    #[cfg(all(target_os = "android", collie_webview))]
    if !s.command.desktop_alerts() {
        return None;
    }
    Some(crate::ui::controls::settings_link(
        "phone-channel-settings",
        reason,
        "Android",
        44.,
        |_, _| {
            #[cfg(all(target_os = "android", collie_webview))]
            android::channel_settings();
        },
    ).help("Open Android notification settings for this channel"))
}

#[cfg(any(collie_webview, test))]
pub(crate) fn system_alert(event: &collie::hq::Notification) -> bool {
    event.dismissed.is_none()
        && ((event.source == "agent" && event.question.is_some())
            || (event.source == "wait" && event.target.is_some()))
}

#[cfg(any(collie_webview, test))]
fn valid_event_id(id: &str) -> bool {
    let local = crate::server_id::local(id);
    local.len() == 32
        && local.bytes().all(|byte| byte.is_ascii_hexdigit())
        && crate::server_id::server_of(id)
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub(crate) fn queue_activation(s: &mut State, tx: &mut Tx, id: String) {
    crate::command_ui::navigation::cancel_workspace_restore(s);
    let timeout = std::time::Duration::from_secs(15);
    s.notification_activation = Some((id, std::time::Instant::now() + timeout));
    tx.wake_after(timeout);
}

pub(crate) fn poll_activation(s: &mut State, tx: &mut Tx) -> bool {
    let Some((id, expires)) = s.notification_activation.take() else {
        return false;
    };
    #[cfg(all(target_os = "android", feature = "android-client"))]
    let configuring = s.android.editing;
    #[cfg(not(all(target_os = "android", feature = "android-client")))]
    let configuring = false;
    let from_rex = rex_completion::block_id(&id).is_some();
    let owner = crate::server_id::server_of(&id);
    let (online, hq_error) = if crate::servers::multiple(s)
        && let Some(worker) = &s.worker
    {
        let online = worker.server_statuses().iter().any(|server| {
            server.id == owner && matches!(server.connection, crate::worker::Connection::Online(_))
        });
        (
            online,
            s.hq_worker
                .as_ref()
                .is_none_or(|hq| !hq.has_server(owner) || hq.error_for(owner).is_some()),
        )
    } else {
        (
            matches!(s.snapshot.connection, crate::worker::Connection::Online(_)),
            s.hq_error.is_some(),
        )
    };
    let blocked = configuring
        || crate::command_ui::workspace_dialog_open(s)
        || crate::review_ui::drafts::open(s)
        || (!from_rex && (!s.attention_loaded || hq_error))
        || !online;
    if blocked {
        s.notification_activation = Some((id, expires));
        return false;
    }
    if center::open_activation(s, tx, &id) {
        return true;
    }
    if std::time::Instant::now() >= expires {
        center::show_activation_history(s, tx, &id);
        return true;
    }
    s.notification_activation = Some((id, expires));
    false
}

pub(crate) fn hide_toasts(s: &mut State) {
    s.toast_ids.clear();
    s.archive_undo = None;
    crate::today_ui::dismiss_undo_toast(s);
}

pub(crate) fn available(s: &State) -> bool {
    #[cfg(target_os = "android")]
    let rex_alerts = s.android.rex_profile().is_some();
    #[cfg(not(target_os = "android"))]
    let rex_alerts = false;
    s.hq_expected() || rex_alerts
}

pub(crate) fn open_search(s: &mut State, tx: &mut Tx) {
    s.open_notifications(tx);
    center::begin_search(s, tx);
}

pub(super) fn toolbar(s: &State, compact: bool) -> Option<El> {
    if !available(s) {
        return None;
    }
    let unread = s
        .attention
        .notifications
        .iter()
        .filter(|event| event.dismissed.is_none())
        .count();
    let title = if unread > 0 {
        format!("Notifications ({unread})")
    } else {
        "Notifications".into()
    };
    let open = s.show_notifications;
    let tone = color(if unread > 0 || open {
        theme::TEXT
    } else {
        theme::MUTED
    });
    let bell = Path::new()
        .move_to([2.5, 11.6])
        .line_to([3.8, 10.0])
        .line_to([3.8, 6.4])
        .quad_to([3.8, 2.3], [8.0, 2.3])
        .quad_to([12.2, 2.3], [12.2, 6.4])
        .line_to([12.2, 10.0])
        .line_to([13.5, 11.6])
        .close()
        .move_to([6.4, 13.8])
        .quad_to([8.0, 15.4], [9.6, 13.8]);
    let glyph = Shape::new().stroke_path(&bell, 1.2, LineCap::Round, tone);
    Some(
        row()
            .key("show-notifications")
            .role("button")
            .label(&title)
            .help(title)
            .expanded(open)
            .focusable(true)
            .press_on_return()
            .focus_ring(1.0, 0.0, color(theme::LINK))
            .size(52.0, if compact { 44.0 } else { 28.0 })
            .center()
            .gap(4.0)
            .radius(4.0)
            .fill(if open {
                color(theme::SELECTED)
            } else {
                Color::TRANSPARENT
            })
            .hover(color(theme::BORDER))
            .on_press_tx(crate::journal::press(
                "show-notifications",
                |s: &mut State, tx| {
                    if s.show_notifications {
                        s.close_notifications(tx);
                    } else {
                        s.open_notifications(tx);
                    }
                },
            ))
            .child(
                canvas(glyph)
                    .key("notifications-glyph")
                    .size(16.0, 16.0)
                    .a11y_hidden(),
            )
            .child(row().w(20.0).center().children((unread > 0).then(|| {
                text(if unread > 99 {
                    "99+".into()
                } else {
                    unread.to_string()
                })
                .key("notification-unread-count")
                .font(font(10.0, 650.0).mono())
                .color(color(theme::WORKING))
                .a11y_hidden()
            }))),
    )
}

fn notification_dot(level: &str) -> El {
    dot(match level {
        "error" => "error",
        "success" => "done",
        "warning" => "working",
        _ => "idle",
    })
}

fn server_name<'a>(s: &'a State, event: &Notification) -> Option<&'a str> {
    if !crate::servers::multiple(s) {
        return None;
    }
    crate::servers::name(s, collie::server_id::server_of(&event.id))
}

fn toast(s: &State, event: &Notification) -> El {
    let id = event.id.clone();
    let open_id = id.clone();
    let open = move |s: &mut State, tx: &mut Tx| open_toast(s, tx, &open_id);
    let action = center::toast_action(s, event);
    let action = server_name(s, event).map_or_else(|| action.to_owned(), |host| format!("{host} · {action}"));
    let needs_you = center::agent_request(event);
    let dismiss_size = if cfg!(target_os = "android") || s.compact_layout {
        44.0
    } else {
        24.0
    };
    row()
        .key(format!("toast/{id}"))
        .w_full()
        .gap(5.0)
        .padding(6.0)
        .radius(7.0)
        .border(1.0, color(theme::BORDER))
        .fill(color(theme::CHROME))
        .children(needs_you.then(|| el().w(2.0).h_full().radius(1.0).fill(color(theme::WORKING))))
        .child(
            col()
                .key(format!("toast-open/{id}"))
                .role("button")
                .label(format!("{} · {action}", event.title))
                .help(&event.body)
                .focusable(true)
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .padding(4.0)
                .radius(4.0)
                .hover(color(theme::BORDER))
                .on_press_tx(crate::journal::press("toast-open", open.clone()))
                .on_key(move |s: &mut State, event, tx| {
                    if event.key != Key::Enter || event.mods != Default::default() {
                        return false;
                    }
                    if !tx.key_repeat() {
                        open(s, tx);
                    }
                    true
                })
                .child(
                    row()
                        .w_full()
                        .gap(7.0)
                        .items_center()
                        .child(notification_dot(&event.level))
                        .child(
                            text(&event.title)
                                .font(font(13.0, 650.0))
                                .color(color(theme::TEXT))
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .children(needs_you.then(|| {
                            text("Needs you")
                                .font(font(10.5, 650.0))
                                .color(color(theme::WORKING))
                        })),
                )
                .child(label(&event.body).truncate())
                .child(
                    text(format!("{action} ›"))
                        .truncate()
                        .font(font(11.0, 550.0))
                        .color(color(theme::LINK)),
                ),
        )
        .child(
            chrome_button(&format!("toast-dismiss/{id}"), "×", false, move |s, tx| {
                if s.dismiss_notification(Some(&id), tx) && tx.by_keys() {
                    tx.focus_when_shown("show-notifications", true);
                }
            })
            .press_on_return()
            .preserve_focus_on_press(true)
            .size(dismiss_size, dismiss_size)
            .px(0.0)
            .label("Dismiss notification")
            .help("Dismiss notification"),
        )
}

pub(super) fn toasts(
    s: &State,
    cx: &Cx<State>,
    (width, height): (f32, f32),
    [_, right, bottom, _]: [f32; 4],
) -> Option<El> {
    let touch = cfg!(target_os = "android") || s.compact_layout || cx.touch_controls();
    let today = crate::today_ui::undo_toast(s, touch);
    if (s.toast_ids.is_empty()
        && !s.archive_undo.as_ref().is_some_and(ArchiveUndo::available)
        && today.is_none()
        && !crate::command_ui::recorder_failed(s))
        || s.show_notifications
        || s.launch.open
        || s.wait_target.is_some()
        || crate::command_ui::pulls::link_editor::editing(s)
        || crate::command_ui::inspector::links::editing(s)
        || s.confirm_close.is_some()
    {
        return None;
    }
    let margin = if width < 370.0 { 12.0 } else { 22.0 };
    let vertical_margin = if height <= 260.0 { 8.0 } else { margin };
    let header_height = cx.layout_with("app-header", |rect| rect[3]).unwrap_or(0.0);
    let composer_height = if cx.keyboard_inset() > 0.0 {
        composer_height(cx)
    } else {
        0.0
    };
    let stack_height = height - header_height - composer_height - 2.0 * vertical_margin;
    if stack_height <= 0.0 {
        return None;
    }
    let mut stack = col()
        .key("notification-toasts")
        .w((width - 2.0 * margin).clamp(0.0, 326.0))
        .max_h(stack_height)
        .gap(8.0)
        .pin(
            None,
            None,
            Some(right + margin),
            Some(bottom + composer_height + vertical_margin),
        )
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if !s.toast_ids.is_empty() {
        stack = stack.child(
            row().w_full().justify_end().child(
                chrome_button("hide-toasts", "Hide toasts", false, |s, tx| {
                    hide_toasts(s);
                    if tx.by_keys() {
                        tx.focus_when_shown("show-notifications", true);
                    }
                })
                .h(if cfg!(target_os = "android") || s.compact_layout {
                    44.0
                } else {
                    28.0
                })
                .press_on_return()
                .preserve_focus_on_press(true),
            ),
        );
    }
    stack = stack
        .children(crate::command_ui::recorder_failure(s))
        .children(archive::card(s))
        .children(today);
    for event in s
        .attention
        .notifications
        .iter()
        .filter(|event| s.toast_ids.contains(&event.id))
    {
        stack = stack.child(toast(s, event));
    }
    Some(stack)
}

fn composer_height(cx: &Cx<State>) -> f32 {
    if let Some([_, top, _, height]) = cx.layout_with("compact-composer", |rect| rect) {
        // In portrait the key panel sits above the composer. In short landscape
        // it sits beside it, so both rows can share the same bottom clearance.
        let keys_top = cx
            .layout_with("compact-special-keys", |rect| rect[1])
            .unwrap_or(top);
        return height + (top - keys_top).max(0.0);
    }
    cx.layout_with("review-tuicr-composer", |rect| rect[3])
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::system_alert;
    use collie::{backend::Target, hq::Notification};

    #[test]
    fn event_activation_preserves_valid_server_ids_only() {
        let id = "a".repeat(32);
        assert!(super::valid_event_id(&id));
        assert!(super::valid_event_id(&crate::server_id::qualify(
            "office-1", &id
        )));
        for server in ["bad/name", "~rx.inject", "space key"] {
            assert!(!super::valid_event_id(&crate::server_id::qualify(
                server, &id
            )));
        }
        assert!(!super::valid_event_id(&crate::server_id::qualify(
            "office-1", "bad"
        )));
    }

    #[test]
    fn banners_are_for_unread_requests_and_ready_waits() {
        let mut event = Notification {
            id: String::new(),
            target: None,
            agent: None,
            agent_archived_at: None,
            pr: None,
            question: Some("request".into()),
            day: None,
            title: String::new(),
            body: String::new(),
            level: "warning".into(),
            source: "agent".into(),
            at: 0,
            dismissed: None,
        };
        assert!(system_alert(&event));
        event.dismissed = Some(1);
        assert!(!system_alert(&event));
        event.dismissed = None;
        event.question = None;
        event.target = Some(Target {
            session: "fixture".into(),
            block: "terminal".into(),
        });
        assert!(!system_alert(&event));
        event.source = "wait".into();
        assert!(system_alert(&event));
        event.source = "review".into();
        assert!(!system_alert(&event));
    }
}
