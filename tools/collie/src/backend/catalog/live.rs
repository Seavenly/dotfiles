//! Disposable real-server check of the event ordering that makes idle reads safe.
use super::*;
use crate::backend::Target;
use crate::protocol::{Control, Endpoint};
use anyhow::{Context, ensure};
use serde_json::json;
use std::{
    fs,
    process::{Child, Command, Stdio},
};
use tokio::time::{sleep, timeout};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn an_idle_reader_sees_ownership_status_and_new_sessions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("rex.sock");
    let socket = path.to_str().context("non-UTF-8 test directory")?;
    fs::write(tmp.path().join("init.lua"), "")?;
    let mut server = Server(
        Command::new("rex")
            .current_dir(tmp.path())
            .args([
                "server",
                "run",
                "--listen",
                &format!("unix://{socket}"),
                "--state-dir",
                "state",
                "--config",
                "init.lua",
                "--restore=false",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    timeout(Duration::from_secs(10), async {
        while !path.exists() {
            ensure!(server.0.try_wait()?.is_none(), "fixture server stopped");
            sleep(Duration::from_millis(25)).await;
        }
        let mut control = Backend::connect(socket).await?;
        let command = r#"printf '\033]7501;app=codex:state=working:kind=task\007'
            n=0
            while [ ! -f proceed ]; do
                n=$((n+1))
                [ "$n" -lt 500 ] || exit 1
                sleep 0.02
            done
            printf '\033]0;Review pending\007\033]7501;app=codex:state=blocked:kind=task\007'
            while [ ! -f finish ]; do sleep 0.02; done
            printf '\033]7501;app=codex:state=done:kind=task\007'
            exec /bin/cat"#;
        let payload = json!({"initial_windows":[{"layout":{"block":{
            "flavor":"com.superlogical.terminal.shell",
            "options":{"shell":"none", "command":["/bin/sh","-c",command], "cwd":tmp.path()}
        }}}]});
        let created = control
            .control
            .call("session.create", payload.clone())
            .await?;
        let target = Target {
            session: created["session_id"].as_str().context("session ID")?.into(),
            block: created["initial_windows"][0]["block_ids"][0]
                .as_str()
                .context("block ID")?
                .into(),
        };
        control.attach(&target.session).await?;
        // The Android service keeps its own alerts-only reader while the
        // foreground catalog is unavailable. Exercise it on a separate socket.
        let mut alerts = Reader::new(Backend::connect(socket).await?);
        alerts.read(Read::Alerts).await?;
        let mut reader = Reader::new(Backend::connect(socket).await?);
        let mut sessions = reader.read(Read::Workspace).await?;
        while sessions[0].blocks[0].statuses.is_empty() {
            sleep(Duration::from_millis(20)).await;
            sessions = reader.read(Read::Workspace).await?;
        }
        assert_eq!(sessions[0].blocks[0].statuses[0].state, "working");
        // A client-joined or initial status event can arrive during the
        // first details read. Drain it before checking idle reuse.
        loop {
            let next = reader.read(Read::Poll).await?;
            if Arc::ptr_eq(&sessions, &next) {
                break;
            }
            sessions = next;
        }

        let working = alerts.read(Read::Alerts).await?;
        assert_eq!(working[0].blocks[0].statuses[0].state, "working");
        assert!(working[0].windows.is_empty() && working[0].blocks[0].cwd.is_empty());
        assert!(Arc::ptr_eq(&working, &alerts.read(Read::Alerts).await?));

        let refreshed = reader.last.as_ref().unwrap().refreshed;
        fs::write(tmp.path().join("proceed"), "")?;
        loop {
            let status = control
                .terminal_call(&target, "program_status", json!({}))
                .await?;
            if status["records"][0]["state"] == "blocked" {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        let blocked = reader.read(Read::Poll).await?;
        assert_eq!(blocked[0].blocks[0].statuses[0].state, "blocked");
        // A targeted read must preserve the original full-read deadline.
        assert_eq!(reader.last.as_ref().unwrap().refreshed, refreshed);
        let pending = alerts.read(Read::Alerts).await?;
        assert_eq!(pending[0].blocks[0].statuses[0].state, "blocked");
        assert_eq!(pending[0].blocks[0].title, "Review pending");
        control
            .control
            .call(
                "session.own_block",
                json!({
                    "session_id": target.session, "block_ids": [target.block], "mode":"request"
                }),
            )
            .await?;
        // The mutation reply and the ownership events use independent
        // sockets. Wait for delivery before asserting the next poll sees it.
        reader.backend.control.service_idle().await?;
        alerts.backend.control.service_idle().await?;
        let owned = reader.read(Read::Poll).await?;
        assert_eq!(
            owned[0].blocks[0].owner.as_ref(),
            Some(&control.control.client_id)
        );
        let alert_owned = alerts.read(Read::Alerts).await?;
        assert_eq!(alert_owned[0].blocks[0].owner, owned[0].blocks[0].owner);
        fs::write(tmp.path().join("finish"), "")?;
        loop {
            let done = alerts.read(Read::Alerts).await?;
            if done[0].blocks[0].statuses[0].state == "done" {
                assert!(Arc::ptr_eq(&done, &alerts.read(Read::Alerts).await?));
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        // Simulate missing the completion event on the foreground socket.
        // The periodic refresh must rediscover it even without further events.
        reader.backend.list_sessions().await?;
        reader.backend.control.take_events();
        reader.last.as_mut().unwrap().refreshed -= crate::polling::current().catalog() * 5;
        let recovered = reader.read(Read::Poll).await?;
        assert_eq!(recovered[0].blocks[0].statuses[0].state, "done");

        control.control.call("session.create", payload).await?;
        assert_eq!(alerts.read(Read::Alerts).await?.len(), 2);
        assert_eq!(reader.read(Read::Poll).await?.len(), 2);
        // Older servers do not promise the same event semantics.
        let endpoint = Endpoint::Unix(socket.to_owned());
        let legacy = Control::connect_endpoint(&endpoint, 23).await?;
        let mut legacy = Reader::new(Backend::with_control(&endpoint, legacy));
        legacy.read(Read::Workspace).await?;
        assert!(legacy.last.is_none());
        legacy.read(Read::Alerts).await?;
        assert!(legacy.last.is_none());
        Ok::<_, anyhow::Error>(())
    })
    .await?
}
