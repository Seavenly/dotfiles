//! Disposable, local Rex processes with explicitly configured cat terminals.
use super::*;
use crate::server_id::local;
use std::{
    fs,
    process::{Child, Command as Process, Stdio},
};
use tokio::time::{sleep, timeout};

struct Fixture {
    process: Child,
    _dir: tempfile::TempDir,
    socket: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Fixture {
    async fn start(marker: &str) -> Result<(Self, Backend, Target)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rex.sock");
        let socket = path
            .to_str()
            .context("non-UTF-8 test directory")?
            .to_owned();
        fs::write(dir.path().join("init.lua"), "")?;
        let mut fixture = Self {
            process: Process::new("rex")
                .current_dir(dir.path())
                .env("HOME", dir.path())
                .env("SHELL", "/bin/sh")
                .env("XDG_CONFIG_HOME", dir.path())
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
            socket,
            _dir: dir,
        };
        while !path.exists() {
            ensure!(fixture.process.try_wait()?.is_none(), "Rex fixture stopped");
            sleep(Duration::from_millis(10)).await;
        }
        let mut client = Backend::connect(&fixture.socket).await?;
        let created = client.control.call("session.create",json!({"initial_windows":[{"layout":{"block":{
            "flavor":"com.superlogical.terminal.shell",
            "options":{"shell":"none","command":["/bin/sh","-c","printf '%s' \"$1\"; exec /bin/cat","sh",marker],"cwd":fixture._dir.path()}
        }}}]})).await?;
        let target = Target {
            session: created["session_id"].as_str().context("session ID")?.into(),
            block: created["initial_windows"][0]["block_ids"][0]
                .as_str()
                .context("block ID")?
                .into(),
        };
        client.attach(&target.session).await?;
        Ok((fixture, client, target))
    }
}

async fn wait(worker: &Worker, check: impl Fn(&Snapshot) -> bool) -> Result<Snapshot> {
    let mut last = 0;
    loop {
        if let Some((revision, snapshot)) = worker.snapshot(last) {
            last = revision;
            if let Some(frame) = &snapshot.frame {
                ensure!(Some(&frame.target) == snapshot.selected.as_ref());
                ensure!(server_of(&frame.target.session) == worker.active_server());
            }
            if check(&snapshot) {
                return Ok(snapshot);
            }
        }
        sleep(Duration::from_millis(10)).await;
    }
}

fn shows(snapshot: &Snapshot, text: &str) -> bool {
    snapshot
        .frame
        .as_ref()
        .is_some_and(|frame| frame.contents().contains(text))
}

fn paste(text: &str) -> Value {
    json!({"type":"paste","payload":{"text":text}})
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn switching_servers_isolates_input_ownership_and_reconnects() -> Result<()> {
    timeout(Duration::from_secs(20), async {
        let (one, mut first, primary) = Fixture::start("PRIMARY").await?;
        let (two, mut second, remote) = Fixture::start("SECONDARY").await?;
        let secondary = routing::qualify_target("work", remote.clone());
        let worker = Worker::start_for(one.socket.clone(), Some(secondary.clone()), || {});
        wait(&worker, |s| s.sessions.len() == 1).await?;
        assert!(!worker.accepting_commands());
        assert_eq!(worker.active_server(), "work");
        assert!(
            worker
                .servers
                .lock()
                .unwrap()
                .find("")?
                .shared
                .lock()
                .unwrap()
                .snapshot
                .frame
                .is_none()
        );

        worker.add_unix("work", two.socket.clone(), None)?;
        let initial = wait(&worker, |s| s.sessions.len() == 2 && shows(s, "SECONDARY")).await?;
        assert_eq!(initial.selected.as_ref(), Some(&secondary));
        assert_eq!(initial.sessions[0].session_id, primary.session);
        assert_eq!(initial.sessions[1].session_id, secondary.session);
        assert!(
            initial.sessions[1].windows[0]
                .tiled()
                .unwrap()
                .contains(&secondary.block)
        );
        let epoch = initial.connection_epoch;
        let held = worker.reserve_for(epoch).context("cannot reserve input")?;
        worker.send(Command::TakeTerminalSize {
            target: secondary.clone(),
            cols: 78,
            rows: 24,
            selection: initial.selection_ack,
        })?;
        wait(&worker, |s| s.interactive).await?;
        assert!(second.catalog().await?[0].blocks[0].owner.is_some());

        // The unfocused connection must keep its catalog current without
        // changing the focused epoch or selected frame.
        first
            .set_label(&LabelTarget::Session(primary.session.clone()), "Renamed")
            .await?;
        wait(&worker, |s| {
            s.sessions.iter().any(|row| row.label == "Renamed")
                && s.connection_epoch == epoch
                && shows(s, "SECONDARY")
        })
        .await?;
        let (paste_reply, clipboard) = oneshot::channel();
        worker.send(Command::Input(
            secondary.clone(),
            TerminalInput::Clipboard(clipboard),
            epoch,
            InputRequirement::Frame,
        ))?;
        worker.send_for(epoch, Command::Select(primary.clone(), 42))?;
        let selected = wait(&worker, |s| s.selection_ack == 42 && shows(s, "PRIMARY")).await?;
        assert_ne!(selected.connection_epoch, epoch);
        assert!(
            worker
                .send_for(epoch, Command::Close(secondary.clone()))
                .is_err()
        );
        assert!(
            worker
                .send(Command::TakeTerminalSize {
                    target: secondary.clone(),
                    cols: 88,
                    rows: 27,
                    selection: 0
                })
                .is_err()
        );
        assert!(
            worker
                .send(Command::ReviewAgent(Some(ReviewAgentRoute {
                    target: secondary.clone(),
                    serial: 3
                })))
                .is_err()
        );
        let (reply, receipt) = oneshot::channel();
        worker.send(Command::SetLabel {
            target: LabelTarget::Session(secondary.session.clone()),
            label: "Unfocused".into(),
            epoch: selected.connection_epoch,
            reply,
        })?;
        receipt.await?.map_err(anyhow::Error::msg)?;
        let renamed = wait(&worker, |s| {
            s.sessions
                .iter()
                .any(|session| session.label == "Unfocused")
        })
        .await?;
        assert!(shows(&renamed, "PRIMARY"));
        assert_eq!(renamed.connection_epoch, selected.connection_epoch);
        assert!(
            worker
                .send_for(epoch, Command::Select(secondary.clone(), 43))
                .is_err()
        );
        assert_eq!(worker.active_server(), "");
        while second.catalog().await?[0].blocks[0].owner.is_some() {
            sleep(Duration::from_millis(10)).await;
        }
        assert!(paste_reply.send(paste("STALE_CLIPBOARD")).is_err());

        worker.focus_server("work")?;
        let returned = wait(&worker, |s| shows(s, "SECONDARY")).await?;
        assert!(!returned.interactive);
        assert_ne!(returned.connection_epoch, epoch);
        held.send(Command::Close(secondary.clone()));
        worker.send_for(
            epoch,
            Command::Input(
                secondary.clone(),
                paste("STALE_INPUT").into(),
                epoch,
                InputRequirement::Frame,
            ),
        )?;
        worker.send(Command::Input(
            secondary.clone(),
            paste("CURRENT").into(),
            returned.connection_epoch,
            InputRequirement::Frame,
        ))?;
        let received = wait(&worker, |s| shows(s, "CURRENT")).await?;
        assert!(!shows(&received, "STALE"));
        assert!(!first.capture(&primary).await?.vt.contains("CURRENT"));

        // The transport recovered while the user was tapping Retry now.
        // The next action must still reach the same live terminal.
        worker.retry_server("work")?;
        let (reply, receipt) = oneshot::channel();
        worker.send(Command::SetLabel {
            target: LabelTarget::Block(secondary.clone()),
            label: "Work block".into(),
            epoch: received.connection_epoch,
            reply,
        })?;
        receipt.await?.map_err(anyhow::Error::msg)?;
        assert_eq!(second.catalog().await?[0].blocks[0].label, "Work block");
        let prior = worker.servers.lock().unwrap().find("")?.epoch();
        worker.reconnect_server("")?;
        wait(&worker, |s| {
            worker.servers.lock().unwrap().find("").unwrap().epoch() != prior
                && s.sessions.len() == 2
                && s.connection_epoch == received.connection_epoch
                && shows(s, "CURRENT")
        })
        .await?;
        worker.send(Command::Close(primary.clone()))?;
        let remaining = wait(&worker, |s| {
            selection::locate(&s.sessions, &primary).is_none()
        })
        .await?;
        assert_eq!(remaining.connection_epoch, received.connection_epoch);
        assert!(shows(&remaining, "CURRENT"));
        worker.remove_server("work")?;
        let fallback = wait(&worker, |s| s.selected.is_none() && s.frame.is_none()).await?;
        assert!(
            fallback
                .sessions
                .iter()
                .all(|s| server_of(&s.session_id).is_empty())
        );
        assert_eq!(worker.active_server(), "");
        assert!(worker.send(Command::Select(secondary, 0)).is_err());
        Ok(())
    })
    .await
    .context("multi-server fixture timed out")?
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn shell_creation_returns_a_qualified_address_on_secondary_only() -> Result<()> {
    timeout(Duration::from_secs(15), async {
        let (two, mut client, remote) = Fixture::start("WORK").await?;
        let worker = Worker::empty(|| {}, None);
        worker.add_unix("work", two.socket.clone(), None)?;
        let initial = wait(&worker, |s| s.catalog_loaded && shows(s, "WORK")).await?;
        let (reply, receipt) = oneshot::channel();
        worker.send(Command::CreateShell {
            place: ShellPlace::Session(initial.sessions[0].session_id.clone()),
            directory: ShellDirectory::Exact {
                cwd: None,
                check: None,
            },
            epoch: initial.connection_epoch,
            reply,
        })?;
        let target = receipt.await?.map_err(anyhow::Error::msg)?;
        assert_eq!(target.session, initial.sessions[0].session_id);
        assert_eq!(server_of(&target.block), "work");
        assert_ne!(local(&target.block), remote.block);
        assert!(
            client.catalog().await?[0]
                .blocks
                .iter()
                .any(|b| b.block_id == local(&target.block))
        );
        Ok(())
    })
    .await
    .context("shell creation timed out")?
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn resume_recovers_a_returning_socket_and_keeps_the_live_terminal() -> Result<()> {
    returning_socket(false).await
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn manual_retry_recovers_only_the_requested_socket() -> Result<()> {
    returning_socket(true).await
}

async fn returning_socket(manual: bool) -> Result<()> {
    timeout(Duration::from_secs(10), async {
        let (one, _client, target) = Fixture::start("STILL_LIVE").await?;
        let (two, _other, _) = Fixture::start("SECONDARY").await?;
        let worker = Worker::start_for(one.socket.clone(), Some(target.clone()), || {});
        let epoch = wait(&worker, |s| shows(s, "STILL_LIVE"))
            .await?
            .connection_epoch;
        let link = two._dir.path().join("returning.sock");
        worker.add_unix("work", link.to_string_lossy().into_owned(), None)?;
        while !matches!(
            worker.server_status("work").unwrap().connection,
            Connection::Offline(_)
        ) {
            sleep(Duration::from_millis(5)).await;
        }
        std::os::unix::fs::symlink(&two.socket, &link)?;
        let start = tokio::time::Instant::now();
        if manual {
            worker.retry_server("work")?;
        } else {
            resume_connections();
        }
        let restored = wait(&worker, |s| s.sessions.len() == 2).await?;
        eprintln!("Resume to visible secondary catalog: {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_millis(400));
        assert_eq!(restored.connection_epoch, epoch);
        assert_eq!(restored.selected, Some(target));
        assert!(shows(&restored, "STILL_LIVE"));
        Ok(())
    })
    .await?
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn foreground_transport_blip() -> Result<()> {
    timeout(Duration::from_secs(8), async {
        let (rex, _client, target) = Fixture::start("STAY_VISIBLE").await?;
        let proxy = rex._dir.path().join("forward.sock");
        let listener = tokio::net::UnixListener::bind(&proxy)?;
        let (reset, mut cut) = oneshot::channel::<()>();
        let socket = rex.socket.clone();
        let relay = tokio::spawn(async move {
            let mut links = JoinSet::new();
            let mut reset_done = false;
            loop {
                tokio::select! {
                    _ = &mut cut, if !reset_done => {
                        links.abort_all();
                        reset_done = true;
                    }
                    Ok((mut client, _)) = listener.accept() => {
                        let mut upstream = tokio::net::UnixStream::connect(&socket).await.unwrap();
                        links.spawn(async move {
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                        });
                    }
                }
            }
        });
        let worker = Worker::start_for(
            proxy.to_string_lossy().into_owned(),
            Some(target.clone()),
            || {},
        );
        let epoch = wait(&worker, |s| shows(s, "STAY_VISIBLE"))
            .await?
            .connection_epoch;
        let start = tokio::time::Instant::now();
        reset.send(()).unwrap();
        let restored = wait(&worker, |s| {
            s.connection_epoch != epoch && shows(s, "STAY_VISIBLE")
        })
        .await?;
        relay.abort();
        assert_eq!(worker.last_drop("").map(|(_, _, count)| count), Some(1));
        eprintln!("Transport reset to terminal: {:?}", start.elapsed());
        assert_eq!(restored.selected, Some(target));
        assert!(start.elapsed() < Duration::from_millis(400));
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn foreground_resize_burst() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("slow.sock");
    let _listener = tokio::net::UnixListener::bind(&path)?;
    let target = Target {
        session: "s".into(),
        block: "b".into(),
    };
    let worker = Worker::start_for(
        path.to_string_lossy().into_owned(),
        Some(target.clone()),
        || {},
    );
    for _ in 0..160 {
        worker.send(Command::Input(
            target.clone(),
            TerminalInput::WheelNotches {
                cell: (2, 4),
                lines: 1,
            },
            1,
            InputRequirement::Frame,
        ))?;
    }
    for cols in 80..240 {
        worker.send(Command::Resize(target.clone(), cols, 30))?;
    }
    let visit = ReviewAgentRoute {
        target: target.clone(),
        serial: 5,
    };
    for cols in 80..240 {
        worker.send(Command::ReviewAgentResize(visit.clone(), cols, 30))?;
    }
    for rows in 10..170 {
        worker.send(Command::ReviewTuicrResize(target.clone(), 80, rows))?;
    }
    for _ in 0..160 {
        worker.send(Command::ReviewAgentViewport(
            visit.clone(),
            ViewportChange::Scroll(1),
        ))?;
    }
    for _ in 0..160 {
        worker.send(Command::ReviewTuicrViewport(
            target.clone(),
            ViewportChange::Scroll(-1),
        ))?;
    }
    let wheel = || TerminalInput::WheelNotches {
        cell: (1, 2),
        lines: 1,
    };
    for _ in 0..160 {
        worker.send(Command::ReviewAgentInput(visit.clone(), wheel()))?;
    }
    for _ in 0..160 {
        worker.send(Command::ReviewTuicrInput(target.clone(), wheel()))?;
    }
    worker.send(Command::Select(target, 1))?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn foreground_size_handoff() -> Result<()> {
    timeout(Duration::from_secs(8), async {
        let (rex, mut other, target) = Fixture::start("SAME_SESSION").await?;
        let worker = Worker::start_for(rex.socket.clone(), Some(target.clone()), || {});
        let initial = wait(&worker, |s| shows(s, "SAME_SESSION")).await?;
        worker.send(Command::TakeTerminalSize {
            target: target.clone(),
            cols: 80,
            rows: 28,
            selection: initial.selection_ack,
        })?;
        wait(&worker, |s| s.interactive).await?;
        other.take_size(&target, 110, 40).await?;
        worker.send(Command::Resize(target.clone(), 75, 24))?;
        worker.send(Command::Select(target.clone(), 42))?;
        let after = wait(&worker, |s| {
            s.selection_ack == 42
                || s.connection_epoch != initial.connection_epoch
                || matches!(s.connection, Connection::Offline(_))
        })
        .await?;
        assert!(
            matches!(after.connection, Connection::Online(_)),
            "{:?}",
            after.connection
        );
        assert_eq!(after.connection_epoch, initial.connection_epoch);
        Ok(())
    })
    .await?
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn foreground_preview_drains_attached_control() -> Result<()> {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
        net::{UnixListener, UnixStream},
    };
    let (rex, _client, target) = Fixture::start("PREVIEW").await?;
    let proxy = rex._dir.path().join("preview.sock");
    let listener = UnixListener::bind(&proxy)?;
    let endpoint = crate::protocol::Endpoint::Unix(proxy.to_string_lossy().into_owned());
    let local = tokio::task::LocalSet::new();
    timeout(Duration::from_secs(6), local.run_until(async {
        let mut reader = PreviewReader::start(&endpoint, Arc::new(|| {}));
        reader.select(Some(target));
        // The preview opens its control first, then exchanges a ticket for data.
        let (mut control, _) = listener.accept().await?;
        let mut upstream = UnixStream::connect(&rex.socket).await?;
        tokio::select! {
            result = copy_bidirectional(&mut control, &mut upstream) => anyhow::bail!("preview control exited: {result:?}"),
            ready = async {
                let (mut data, _) = listener.accept().await?;
                let mut server = UnixStream::connect(&rex.socket).await?;
                tokio::task::spawn_local(async move {
                    let _ = copy_bidirectional(&mut data, &mut server).await;
                });
                reader.frames.changed().await?;
                ensure!(matches!(&*reader.frames.borrow(), Some((_, Ok(_)))));
                Ok::<_, anyhow::Error>(())
            } => ready?,
        }
        // Beyond russh's default 100-message channel buffer, every ping must
        // still receive a masked WebSocket pong while the terminal is idle.
        for _ in 0..128 {
            control.write_all(&[0x89, 0]).await?;
            let mut pong = [0; 6];
            control.read_exact(&mut pong).await?;
            assert_eq!(&pong[..2], &[0x8a, 0x80]);
        }
        Ok(())
    })).await?
}

#[test]
fn foreground_scroll_respects_visit_and_reversal_boundaries() {
    let mut tail = motion::Tail::default();
    let scroll = |selection, lines| Command::TerminalViewport {
        target: Target {
            session: "session".into(),
            block: "block".into(),
        },
        connection: 8,
        selection,
        change: ViewportChange::Scroll(lines),
    };
    let Some(Command::QueuedMotion(first)) = tail.enqueue(8, scroll(1, 2)) else {
        panic!()
    };
    for _ in 0..160 {
        assert!(tail.enqueue(8, scroll(1, 1)).is_none());
    }
    let reverse = tail.enqueue(8, scroll(1, -1)).unwrap();
    let other = tail.enqueue(8, scroll(2, -1)).unwrap();
    assert!(matches!(
        first.lock().unwrap().take(),
        Some(Command::TerminalViewport {
            change: ViewportChange::Scroll(162),
            ..
        })
    ));
    let Command::QueuedMotion(slot) = other else {
        panic!()
    };
    assert!(slot.lock().unwrap().take().is_some());
    assert!(tail.enqueue(8, scroll(2, -1)).is_some());
    drop(reverse);
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn interrupted_auxiliary_preview_recovers_with_its_search() -> Result<()> {
    use tokio::{
        io::copy_bidirectional,
        net::{UnixListener, UnixStream},
    };
    let (rex, _client, target) = Fixture::start("AUXILIARY").await?;
    let proxy = rex._dir.path().join("aux.sock");
    let listener = UnixListener::bind(&proxy)?;
    let endpoint = crate::protocol::Endpoint::Unix(proxy.to_string_lossy().into_owned());
    let local = tokio::task::LocalSet::new();
    timeout(
        Duration::from_secs(6),
        local.run_until(async {
            let mut reader = PreviewReader::start(&endpoint, Arc::new(|| {}));
            reader.select(Some(target.clone()));
            let mut tasks = Vec::new();
            for _ in 0..2 {
                let (mut local, _) = listener.accept().await?;
                let mut remote = UnixStream::connect(&rex.socket).await?;
                tasks.push(tokio::task::spawn_local(async move {
                    let _ = copy_bidirectional(&mut local, &mut remote).await;
                }));
            }
            reader.frames.changed().await?;
            reader.search(crate::worker::SearchAction::Query {
                revision: 51,
                text: "AUXILIARY".into(),
            });
            let found =
                |value: &Option<(u64, Result<crate::terminal_screen::TerminalFrame, String>)>| {
                    matches!(value, Some((_, Ok(frame))) if frame.target == target
                && frame.search.as_ref().is_some_and(|search| search.revision == 51
                    && search.result.as_ref().is_ok_and(|r| r.count > 0)))
                };
            drop(reader.frames.wait_for(found).await?);
            // Interrupt only the data socket. The Rex process and session remain live.
            drop(listener);
            fs::remove_file(&proxy)?;
            std::os::unix::fs::symlink(&rex.socket, &proxy)?;
            tasks.pop().unwrap().abort();
            drop(
                reader
                    .frames
                    .wait_for(|value| matches!(value, Some((_, Err(_)))))
                    .await?,
            );
            drop(reader.frames.wait_for(found).await?);
            Ok(())
        }),
    )
    .await
    .context("Auxiliary terminal stayed disconnected")?
}

#[tokio::test]
async fn auxiliary_preview_stops_retrying_when_hidden_or_exhausted() -> Result<()> {
    use tokio::net::UnixListener;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("dead.sock");
    let listener = UnixListener::bind(&path)?;
    let endpoint = crate::protocol::Endpoint::Unix(path.to_string_lossy().into_owned());
    let local = tokio::task::LocalSet::new();
    timeout(Duration::from_secs(9), local.run_until(async {
        let mut reader = PreviewReader::start(&endpoint, Arc::new(|| {}));
        for (block, attempts) in [("hidden", 1), ("visible", 3)] {
            reader.select(Some(Target { session: "session".into(), block: block.into() }));
            let current = reader.epoch();
            for _ in 0..attempts {
                drop(listener.accept().await?);
                reader.frames.changed().await?;
                ensure!(matches!(&*reader.frames.borrow(), Some((epoch, Err(_))) if *epoch == current));
            }
            if block == "hidden" {
                reader.select(None);
            }
            ensure!(timeout(Duration::from_millis(750), listener.accept()).await.is_err());
        }
        Ok(())
    })).await?
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn hidden_preview_suspends_and_recovers_only_in_data_saver() -> Result<()> {
    check_hidden_preview(PreviewCase::Background).await
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn hidden_preview_while_reading_another_workspace() -> Result<()> {
    check_hidden_preview(PreviewCase::Workspace).await
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn review_preview_waits_for_fresh_output_after_data_saver() -> Result<()> {
    check_hidden_preview(PreviewCase::Review).await
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn hidden_preview_bounds_large_bursts_during_grace() -> Result<()> {
    check_hidden_preview(PreviewCase::Burst).await
}

enum PreviewCase {
    Background,
    Workspace,
    Review,
    Burst,
}

async fn check_hidden_preview(case: PreviewCase) -> Result<()> {
    let another_workspace = matches!(case, PreviewCase::Workspace);
    let command = !matches!(case, PreviewCase::Review);
    let burst = matches!(case, PreviewCase::Burst);
    use crate::polling::PreviewInterest;
    use tokio::{
        io::copy_bidirectional,
        net::{UnixListener, UnixStream},
    };
    let (rex, mut client, target) = Fixture::start("BACKGROUND").await?;
    let proxy = rex._dir.path().join("hidden.sock");
    let listener = UnixListener::bind(&proxy)?;
    let endpoint = crate::protocol::Endpoint::Unix(proxy.to_string_lossy().into_owned());
    let local = tokio::task::LocalSet::new();
    timeout(
        Duration::from_secs(8),
        local.run_until(async {
            let visible = PreviewInterest {
                visible: true,
                saver: true,
                command_hidden: false,
            };
            let hidden = PreviewInterest {
                visible: another_workspace,
                command_hidden: another_workspace,
                saver: true,
            };
            let (activity, interest) = watch::channel(visible);
            let mut reader = PreviewReader::start_observing(
                &endpoint,
                Arc::new(|| {}),
                interest,
                if burst {
                    Duration::from_secs(15)
                } else {
                    Duration::from_millis(150)
                },
                command,
            );
            reader.select(Some(target.clone()));
            let mut sockets = Vec::new();
            for _ in 0..2 {
                let (mut mobile, _) = listener.accept().await?;
                let mut host = UnixStream::connect(&rex.socket).await?;
                sockets.push(tokio::task::spawn_local(async move {
                    let _ = copy_bidirectional(&mut mobile, &mut host).await;
                }));
            }
            reader.frames.changed().await?;
            reader.search(crate::worker::SearchAction::Query {
                revision: 77,
                text: "BACKGROUND".into(),
            });
            let found =
                |value: &Option<(u64, Result<crate::terminal_screen::TerminalFrame, String>)>| {
                    matches!(value, Some((_, Ok(frame))) if frame.target == target
                && frame.search.as_ref().is_some_and(|s| s.revision == 77
                    && s.result.as_ref().is_ok_and(|r| r.count > 0)))
                };
            drop(reader.frames.wait_for(found).await?);
            activity.send_replace(hidden);
            sleep(Duration::from_millis(35)).await;
            activity.send_replace(visible);
            sleep(Duration::from_millis(175)).await;
            ensure!(
                sockets.iter().all(|s| !s.is_finished()),
                "Quick app switch dropped a stream"
            );
            activity.send_replace(hidden);
            // Command can be covered long before the first output arrives.
            // A delayed burst must not buy another full grace period.
            if !another_workspace {
                client.event(&target, paste("quiet\n")).await?;
            }
            sleep(Duration::from_millis(250)).await;
            ensure!(
                sockets.iter().all(|s| !s.is_finished()),
                "Idle session would redownload its snapshot"
            );
            let lines = if burst { 425 } else { 30 };
            for _ in 0..lines {
                client
                    .event(
                        &target,
                        paste(&format!("BACKGROUND {}\n", "x".repeat(3000))),
                    )
                    .await?;
            }
            for socket in sockets {
                timeout(Duration::from_secs(1), socket)
                    .await
                    .context("Hidden data socket remained open")??;
            }
            ensure!(
                found(&reader.frames.borrow_and_update()),
                "Suspension discarded the last screen"
            );
            ensure!(
                matches!(&*reader.frames.borrow(), Some((_, Ok(frame))) if frame.paused),
                "Input still enabled for a frozen terminal"
            );
            ensure!(
                timeout(Duration::from_millis(200), listener.accept())
                    .await
                    .is_err()
            );
            // Hold the new control socket after resume so the stale screen is
            // observable before the first fresh terminal snapshot arrives.
            activity.send_replace(visible);
            let (mut mobile, _) = listener.accept().await?;
            ensure!(reader.paused());
            let frozen = reader.frames.borrow().as_ref().unwrap().1.as_ref().unwrap().clone();
            ensure!(!frozen.live_for(&target));
            let mut host = UnixStream::connect(&rex.socket).await?;
            drop(listener);
            fs::remove_file(&proxy)?;
            std::os::unix::fs::symlink(&rex.socket, &proxy)?;
            tokio::task::spawn_local(async move {
                let _ = copy_bidirectional(&mut mobile, &mut host).await;
            });
            reader.frames.changed().await?;
            ensure!(
                found(&reader.frames.borrow()),
                "Lost active search on foreground"
            );
            ensure!(matches!(&*reader.frames.borrow(), Some((_, Ok(frame))) if !frame.paused));
            Ok(())
        }),
    )
    .await?
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn preview_selection_keeps_the_last_drag_before_copy() -> Result<()> {
    use crate::terminal_screen::SelectionPointer;
    let (rex, _client, target) = Fixture::start("SELECTED").await?;
    let endpoint = crate::protocol::Endpoint::Unix(rex.socket.clone());
    let local = tokio::task::LocalSet::new();
    timeout(Duration::from_secs(6), local.run_until(async {
        let mut reader = PreviewReader::start(&endpoint, Arc::new(|| {}));
        reader.select(Some(target));
        reader.frames.wait_for(|update| {
            matches!(update, Some((_, Ok(frame))) if frame.contents().contains("SELECTED"))
        }).await?;
        let pointer = |x| SelectionPointer {
            x,
            y: 5.0,
            cell_width: 10.0,
            cell_height: 20.0,
            at: std::time::Instant::now(),
            rectangle: false,
            clicks: 1,
        };
        let send = |event| reader.selection(SelectionAction::Pointer(event));
        send(SelectionEvent::Press(pointer(1.0)));
        // Hold the local preview task until every sample and Copy are queued.
        for i in 0..256 {
            send(SelectionEvent::Drag(pointer(12.0 + i as f32 / 10.0)));
        }
        send(SelectionEvent::Drag(pointer(79.0)));
        send(SelectionEvent::Release);
        let (reply, result) = oneshot::channel();
        reader.selection(SelectionAction::Copy(reply));
        send(SelectionEvent::Cancel);
        let (after, cleared) = oneshot::channel();
        reader.selection(SelectionAction::Copy(after));
        assert_eq!(result.await?.unwrap().as_deref(), Some("SELECTED"));
        assert_eq!(cleared.await?.unwrap(), None);
        Ok(())
    })).await?
}

#[tokio::test]
#[ignore = "requires Rex and /bin/sh"]
async fn rex_details_and_conditional_preview() -> Result<()> {
    use crate::worker::download::{Content, Request, Response, read};
    let (fixture, mut client, target) = Fixture::start("ARTIFACT").await?;
    let endpoint = Endpoint::Unix(fixture.socket.clone());
    let file = fixture._dir.path().join("test.txt");
    fs::write(&file, "sample")?;
    client.take_size(&target, 80, 24).await?;
    let info = inspect::read(&endpoint, &target).await?;
    ensure!(
        info.owner.as_deref().is_some_and(|s| s.contains("Collie")),
        "{info:?}"
    );
    ensure!(info.recovery == inspect::Recovery::Empty, "{info:?}");
    let request = |approved, version| Request {
        path: file.display().to_string(),
        approved,
        version,
    };
    sleep(Duration::from_millis(1550)).await;
    ensure!(matches!(
        read(&endpoint, &target, request(None, None)).await?,
        Response::Confirm(6)
    ));
    let Response::Loaded(Some(version), Content::Text(data)) =
        read(&endpoint, &target, request(Some(6), None)).await?
    else {
        anyhow::bail!("Missing preview")
    };
    ensure!(data == "sample");
    ensure!(matches!(
        read(&endpoint, &target, request(None, Some(version.clone()))).await?,
        Response::Unchanged
    ));
    fs::write(&file, "replaced")?;
    ensure!(matches!(
        read(&endpoint, &target, request(Some(6), Some(version))).await?,
        Response::Confirm(8)
    ));
    fs::remove_file(&file)?;
    ensure!(read(&endpoint, &target, request(None, None)).await.is_err());
    Ok(())
}

#[cfg(all(feature = "android-client", not(target_os = "android")))]
#[tokio::test]
#[ignore = "run scripts/test-rex-preview.py"]
async fn isolated_ssh_web_preview() -> Result<()> {
    use crate::worker::forward;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };
    let local = tokio::task::LocalSet::new();
    local.run_until(async {
        let (fixture,mut backend,_)=Fixture::start("preview").await?;
        fs::write(fixture._dir.path().join("example.txt"),"live server")?;
        let session=backend.control.call("session.create",json!({"initial_windows":[{"layout":{"block":{
            "flavor":"com.superlogical.terminal.shell","options":{"shell":"none","command":["/usr/bin/python3","-m","http.server","0","--bind","127.0.0.1"],"cwd":fixture._dir.path()}
        }}}]})).await?;
        let target=Target{session:session["session_id"].as_str().unwrap().into(),block:session["initial_windows"][0]["block_ids"][0].as_str().unwrap().into()};
        let unix=Endpoint::Unix(fixture.socket.clone());
        let ssh=crate::android_ssh::preview_fixture(&fixture.socket).await?;
        let port=timeout(Duration::from_secs(10),async{
            loop {
                if let Some(port)=inspect::read(&unix,&target).await?.ports.unwrap_or_default().first(){
                    break Ok::<_,anyhow::Error>(port.port)
                }
                sleep(Duration::from_millis(150)).await;
            }
        }).await??;
        let mut leases=Vec::new();
        for endpoint in [unix,ssh] {
            let (reply,result)=oneshot::channel();
            let request=forward::Request{port,ssh:Some(("fixture".into(),Some(std::env::var("COLLIE_PREVIEW_CONFIG")?.into())))};
            tokio::task::spawn_local(forward::run(endpoint,target.clone(),request,reply,Arc::new(||{})));
            leases.push(result.await?.map_err(anyhow::Error::msg)?);
        }
        ensure!(leases[0].port!=leases[1].port);
        while let Some(lease)=leases.pop(){
            let addr=("127.0.0.1",lease.port);
            let mut stream=TcpStream::connect(addr).await?;
            stream.write_all(b"GET /example.txt?x=1 HTTP/1.0\r\nHost: localhost\r\n\r\n").await?;
            let mut body=String::new();
            timeout(Duration::from_secs(6),stream.read_to_string(&mut body)).await??;
            ensure!(body.ends_with("live server"),"Preview failed");
            drop(lease);
            sleep(Duration::from_millis(100)).await;
            ensure!(TcpStream::connect(addr).await.is_err());
        }
        Ok(())
    }).await
}
