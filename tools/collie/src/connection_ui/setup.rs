//! A setup code fills an unsaved draft. Never interpret clipboard text as a command.
use crate::servers::Config;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Details {
    name: String,
    host: String,
    user: String,
    port: u16,
    socket: String,
    fingerprint: String,
    #[serde(default)]
    hq_port: Option<u16>,
    #[serde(default)]
    hq_token: Option<String>,
}

pub(crate) fn parse(text: &str) -> Result<Config> {
    const BAD: &str = "Copy the full setup code from collie-setup.py and try again.";
    ensure!(text.len() <= 4096, BAD);
    let payload = text.trim().strip_prefix("collie-v1:").context(BAD)?;
    let d: Details = serde_json::from_str(payload).map_err(|_| anyhow::anyhow!(BAD))?;
    let valid = |s: &str, n| {
        !s.is_empty() && s.trim() == s && s.chars().count() <= n && !s.chars().any(char::is_control)
    };
    ensure!(
        valid(&d.name, 32)
            && valid(&d.host, 253)
            && valid(&d.user, 128)
            && !d.host.starts_with('-')
            && d.host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
            && !d.user.chars().any(char::is_whitespace)
            && d.port > 0
            && valid(&d.socket, 512)
            && d.socket.starts_with('/')
            && !d.socket.contains(':'),
        BAD
    );
    ensure!(
        d.fingerprint
            .strip_prefix("SHA256:")
            .and_then(|s| STANDARD_NO_PAD.decode(s).ok())
            .is_some_and(|b| b.len() == 32),
        BAD
    );
    ensure!(
        match (&d.hq_port, &d.hq_token) {
            (None, None) => true,
            (Some(p), Some(t)) =>
                *p > 0 && t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()),
            _ => false,
        },
        BAD
    );
    Ok(Config {
        name: d.name,
        host: d.host,
        user: d.user,
        port: d.port.to_string(),
        socket: d.socket,
        fingerprint: d.fingerprint,
        hq_port: d.hq_port.map(|p| p.to_string()).unwrap_or_default(),
        hq_token: d.hq_token.unwrap_or_default(),
        ..Config::default()
    })
}

pub(crate) fn hq_choice(
    automatic: bool,
    toggle: impl Fn(&mut crate::State, &mut rune::Tx) + 'static,
) -> rune::El {
    use crate::ui::{chrome_button, label};
    rune::col()
        .w_full()
        .gap(4.)
        .child(
            label(if automatic {
                "HQ connects automatically over SSH."
            } else {
                "Manual HQ settings"
            })
            .w_full()
            .wrap_anywhere(),
        )
        .child(
            chrome_button(
                "setup-hq-mode",
                if automatic {
                    "Change HQ settings"
                } else {
                    "Use automatic HQ"
                },
                false,
                toggle,
            )
            .w_full()
            .h(44.),
        )
}
