#![allow(unsafe_code)]

use std::{
    ffi::{CStr, CString, c_char, c_int},
    sync::Mutex,
    time::{Duration, Instant},
};

use collie::{hq::Notification, worker::Connection};
use rune::{El, Tx, Waker};

use super::open_toast;
use crate::{State, command_ui::CommandView, ui::chrome_button};

unsafe extern "C" {
    fn collie_notification_install(handler: extern "C" fn(*const c_char, c_int));
    fn collie_notification_request();
    fn collie_notification_post(event: *const c_char, title: *const c_char);
    fn collie_notification_remove(event: *const c_char);
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Permission {
    #[default]
    Unavailable,
    Unknown,
    Denied,
    Allowed,
}

struct Inbox {
    wake: Option<Waker>,
    status: Option<Permission>,
    activation: Option<String>,
}

static INBOX: Mutex<Inbox> = Mutex::new(Inbox {
    wake: None,
    status: None,
    activation: None,
});

#[derive(Default)]
pub(crate) struct View {
    permission: Permission,
    activation: Option<(String, Instant)>,
}

extern "C" fn event(identifier: *const c_char, status: c_int) {
    let Ok(mut inbox) = INBOX.lock() else {
        return;
    };
    if identifier.is_null() {
        inbox.status = match status {
            1 => Some(Permission::Unknown),
            2 => Some(Permission::Denied),
            3 => Some(Permission::Allowed),
            _ => None,
        };
    } else {
        // The native delegate lends a terminated string only for this call.
        let identifier = unsafe { CStr::from_ptr(identifier) };
        if let Ok(id) = identifier.to_str()
            && id.len() == 32
            && id.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            inbox.activation = Some(id.to_owned());
        }
    }
    let wake = inbox.wake.clone();
    drop(inbox);
    if let Some(wake) = wake {
        wake();
    }
}

pub(crate) fn install() {
    // Install before entering the native event loop so a cold activation can be queued.
    unsafe {
        collie_notification_install(event);
    }
}

pub(crate) fn setup(wake: Waker) {
    if let Ok(mut inbox) = INBOX.lock() {
        inbox.wake = Some(wake);
    }
}

pub(super) fn controls(s: &State) -> Option<El> {
    let enabled = s.command.desktop_alerts();
    let help = match s.desktop_alerts.permission {
        Permission::Unavailable => return None,
        Permission::Unknown => {
            "Enable macOS banners for requests and ready waits while Collie is in the background."
        }
        Permission::Denied => "Allow Collie notifications in macOS System Settings.",
        Permission::Allowed if enabled => "Disable macOS banners from this Collie profile.",
        Permission::Allowed => "Enable macOS banners while Collie is in the background.",
    };
    Some(
        chrome_button("desktop-alerts", "Mac alerts", enabled, |s, _| {
            let enabled = !s.command.desktop_alerts();
            CommandView::save_desktop_alerts(s, enabled);
            if enabled {
                // Trigger the system permission request only through the user-facing control.
                unsafe {
                    collie_notification_request();
                }
            }
        })
        .press_on_return()
        .checked(enabled)
        .help(help),
    )
}

pub(crate) fn post(s: &State, event: &Notification) {
    if !s.command.desktop_alerts()
        || s.desktop_alerts.permission != Permission::Allowed
        || !super::system_alert(event)
    {
        return;
    }
    let title: String = event.title.chars().take(120).collect();
    if let (Ok(id), Ok(title)) = (CString::new(event.id.as_str()), CString::new(title)) {
        // The native bridge copies these strings before returning and checks application activity.
        unsafe {
            collie_notification_post(id.as_ptr(), title.as_ptr());
        }
    }
}

pub(crate) fn remove(id: &str) {
    if let Ok(id) = CString::new(id) {
        unsafe {
            collie_notification_remove(id.as_ptr());
        }
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let (status, activation) = INBOX.lock().ok().map_or((None, None), |mut inbox| {
        (inbox.status.take(), inbox.activation.take())
    });
    let changed = status.is_some_and(|status| {
        let previous = s.desktop_alerts.permission;
        s.desktop_alerts.permission = status;
        previous != status
    });
    if let Some(id) = activation {
        s.desktop_alerts.activation = Some((id, Instant::now() + Duration::from_secs(15)));
        tx.wake_after(Duration::from_secs(15));
    }
    if let Some((id, expires)) = s.desktop_alerts.activation.take() {
        if s.attention_loaded
            && matches!(s.snapshot.connection, Connection::Online(_))
            && !s.launch.open
            && s.wait_target.is_none()
            && s.link_draft.is_none()
            && s.confirm_close.is_none()
        {
            s.notification_needs_you = false;
            open_toast(s, tx, &id);
            return true;
        }
        if Instant::now() < expires {
            s.desktop_alerts.activation = Some((id, expires));
        }
    }
    changed
}
