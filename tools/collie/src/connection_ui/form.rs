//! Shared editor for saved endpoints. The original endpoint remains managed by
//! the system profile. Its display name can still be edited here.
use super::manager;
use crate::{
    State,
    servers::{self, Config},
    theme,
    ui::{chrome_button, color, divider, form_field, label},
};
use rune::{El, TextEdit, col};

#[derive(Default)]
pub(super) struct Form {
    name: TextEdit,
    host: TextEdit,
    user: TextEdit,
    port: TextEdit,
    socket: TextEdit,
    fingerprint: TextEdit,
    hq_port: TextEdit,
    hq_token: TextEdit,
    hq_url: TextEdit,
    token_file: TextEdit,
    editing: bool,
    keep_token: bool,
    copied: bool,
}

impl Form {
    pub(super) fn new(cfg: Option<Config>) -> Self {
        let editing = cfg.is_some();
        let cfg = cfg.unwrap_or_else(|| Config {
            port: "22".into(),
            ..Config::default()
        });
        Self {
            editing,
            keep_token: !cfg.hq_port.is_empty(),
            name: TextEdit::new(cfg.name),
            host: TextEdit::new(cfg.host),
            user: TextEdit::new(cfg.user),
            port: TextEdit::new(cfg.port),
            socket: TextEdit::new(cfg.socket),
            fingerprint: TextEdit::new(cfg.fingerprint),
            hq_port: TextEdit::new(cfg.hq_port),
            hq_url: TextEdit::new(cfg.hq_url),
            token_file: TextEdit::new(cfg.token_file),
            ..Self::default()
        }
    }

    pub(super) fn values(&self, android: bool) -> Config {
        let read = |edit: &TextEdit| edit.text.trim().to_owned();
        let mut cfg = Config {
            name: read(&self.name),
            host: read(&self.host),
            socket: read(&self.socket),
            ..Config::default()
        };
        if android {
            cfg.user = read(&self.user);
            cfg.port = read(&self.port);
            cfg.fingerprint = read(&self.fingerprint);
            cfg.hq_port = read(&self.hq_port);
            cfg.hq_token = read(&self.hq_token);
        } else {
            if cfg.host.is_empty() {
                cfg.hq_url = read(&self.hq_url)
            } else {
                cfg.hq_port = read(&self.hq_port)
            }
            cfg.token_file = read(&self.token_file);
        }
        cfg
    }
}

pub(super) fn body(s: &State, rename: bool, touch: bool) -> El {
    let form = s.connection_details.form.as_deref().expect("server editor");
    let android = s.connection_details.device.is_some();
    let field = |key: &'static str,
                 caption: &str,
                 edit: &TextEdit,
                 get: fn(&mut Form) -> &mut TextEdit| {
        let mut input = form_field(edit)
            .key(key)
            .label(caption)
            .w_full()
            .h(if touch { 44. } else { 34. })
            .border(1., color(theme::QUIET))
            .focus_ring(1., -1., color(theme::LINK))
            .on_edit(move |s: &mut State| get(s.connection_details.form.get_or_insert_default()))
            .on_input_change(|s: &mut State, _| s.connection_details.error = None);
        if key == "server-token" {
            input = input.secure();
        }
        if rename || matches!(key, "server-token" | "server-token-file") {
            input = input.on_submit(manager::save);
        }
        col()
            .key(format!("field/{key}"))
            .w_full()
            .gap(4.)
            .child(label(caption).w_full().wrap_anywhere())
            .child(input)
    };
    let mut body = col().key("server-form").w_full().gap(10.).child(field(
        "server-name",
        "Server name",
        &form.name,
        |f| &mut f.name,
    ));
    if rename {
        return body;
    }
    if form.editing {
        let mut endpoint = vec![];
        if android {
            endpoint.push(format!(
                "{}@{} · port {}",
                form.user.text, form.host.text, form.port.text
            ));
            endpoint.push(form.fingerprint.text.clone());
        } else if !form.host.text.is_empty() {
            endpoint.push(form.host.text.clone());
        }
        endpoint.push(form.socket.text.clone());
        body = body
            .child(
                label(endpoint.join("\n"))
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
            )
            .child(
                label("To change the Rex endpoint, add a new server.")
                    .w_full()
                    .wrap_anywhere(),
            );
    } else if android {
        body = body
            .child(field("server-host", "SSH host", &form.host, |f| {
                &mut f.host
            }))
            .child(field("server-user", "SSH user", &form.user, |f| {
                &mut f.user
            }))
            .child(field("server-port", "SSH port", &form.port, |f| {
                &mut f.port
            }))
            .child(field(
                "server-fingerprint",
                "Host fingerprint (SHA256)",
                &form.fingerprint,
                |f| &mut f.fingerprint,
            ));
        if let Some(key) = servers::public_key(s) {
            body = body.child(
                chrome_button(
                    "server-key",
                    if form.copied {
                        "Key copied"
                    } else {
                        "Copy SSH public key"
                    },
                    false,
                    move |s, tx| {
                        tx.copy(&key);
                        if let Some(f) = s.connection_details.form.as_mut() {
                            f.copied = true;
                        }
                        tx.announce("Public key copied", rune::LiveRegion::Polite);
                    },
                )
                .w_full()
                .h(44.)
                .border(1., color(theme::BORDER)),
            );
        }
    } else {
        body = body
            .child(field("server-host", "SSH host or alias", &form.host, |f| {
                &mut f.host
            }))
            .child(
                label("Leave blank for a local socket.")
                    .w_full()
                    .wrap_anywhere(),
            );
    }
    if !form.editing {
        body = body.child(field(
            "server-socket",
            "Rex socket (absolute path)",
            &form.socket,
            |f| &mut f.socket,
        ));
    }
    body = body.child(divider()).child(
        label("HQ is optional. Leave both fields blank for terminal access only.")
            .w_full()
            .wrap_anywhere(),
    );
    if android || !form.host.text.trim().is_empty() {
        body = body.child(field("server-hq-port", "HQ port", &form.hq_port, |f| {
            &mut f.hq_port
        }));
    } else {
        body = body
            .child(field("server-hq-url", "HQ URL", &form.hq_url, |f| {
                &mut f.hq_url
            }))
            .child(
                label("Example · http://127.0.0.1:8765")
                    .w_full()
                    .wrap_anywhere(),
            );
    }
    if android {
        body.child(field("server-token", "HQ token", &form.hq_token, |f| {
            &mut f.hq_token
        }))
        .children(form.keep_token.then(|| {
            label("Leave the token blank to keep it on the same HQ port.")
                .w_full()
                .wrap_anywhere()
        }))
    } else {
        body.child(field(
            "server-token-file",
            "HQ token file (local path)",
            &form.token_file,
            |f| &mut f.token_file,
        ))
    }
}
