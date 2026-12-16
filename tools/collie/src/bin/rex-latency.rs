//! Measure the desktop worker's actual key-to-observed-echo latency against Rex.
//! A disposable cat terminal avoids agents, shell startup, and command execution.
use anyhow::{Context, Result, ensure};
use collie::{
    backend::{
        Backend, Target,
        catalog::{Read, Reader},
    },
    worker::{Command, Connection, InputRequirement, Snapshot, Worker},
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};

struct Proxy {
    bytes: Arc<AtomicUsize>,
    path: PathBuf,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}
async fn forward(
    mut read: impl AsyncRead + Unpin,
    mut write: impl AsyncWrite + Unpin,
    delay: Duration,
    counter: &AtomicUsize,
) -> Result<()> {
    let mut bytes = vec![0; 131072];
    loop {
        let n = read.read(&mut bytes).await?;
        if n == 0 {
            return Ok(());
        }
        counter.fetch_add(n, Ordering::Relaxed);
        tokio::time::sleep(delay).await;
        write.write_all(&bytes[..n]).await?;
    }
}
fn proxy(server: String, millis: u64) -> Result<Proxy> {
    let path = std::env::temp_dir().join(format!("collie-latency-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&path)?;
    let bytes = Arc::new(AtomicUsize::new(0));
    let count = bytes.clone();
    let task = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let Ok((client, _)) = accepted else { break };
                    let server = server.clone();
                    let count = count.clone();
                    connections.spawn(async move {
                        if let Ok(server) = UnixStream::connect(server).await {
                            let (cr, cw) = client.into_split();
                            let (sr, sw) = server.into_split();
                            let delay = Duration::from_millis(millis);
                            let _ = tokio::try_join!(forward(cr, sw, delay, &count), forward(sr, cw, delay, &count));
                        }
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    });
    Ok(Proxy { path, task, bytes })
}
async fn wait(worker: &Worker, check: impl Fn(&Snapshot) -> bool) -> Result<Snapshot> {
    wait_until(worker, false, check).await
}

async fn wait_until(
    worker: &Worker,
    reconnecting: bool,
    check: impl Fn(&Snapshot) -> bool,
) -> Result<Snapshot> {
    let until = Instant::now() + Duration::from_secs(15);
    let mut revision = 0;
    while Instant::now() < until {
        if let Some((next, snapshot)) = worker.snapshot(revision) {
            revision = next;
            ensure!(
                snapshot
                    .frame
                    .as_ref()
                    .is_none_or(|f| snapshot.selected.as_ref() == Some(&f.target)),
                "A stale frame replaced the selected terminal"
            );
            if check(&snapshot) {
                return Ok(snapshot);
            }
            if !reconnecting && let Connection::Offline(e) = &snapshot.connection {
                anyhow::bail!("{e}");
            }
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    anyhow::bail!("Timed out waiting for worker output")
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let socket = args
        .next()
        .context("Usage: rex-latency SOCKET [delay-ms-per-direction] [max-p95-ms]")?;
    if socket == "--catalog" {
        let socket = args.next().context(
            "Usage: rex-latency --catalog SOCKET SESSION_COUNT [delay-ms-per-direction] [max-ms]",
        )?;
        let sessions = args
            .next()
            .context("Missing expected session count")?
            .parse()?;
        let delay = args
            .next()
            .map(|value| value.parse())
            .transpose()?
            .unwrap_or(0);
        let limit = args.next().map(|value| value.parse()).transpose()?;
        return measure_catalog(&socket, sessions, delay, limit).await;
    }
    let delay = args
        .next()
        .map(|v| v.parse::<u64>())
        .transpose()?
        .unwrap_or(0);
    let limit = args
        .next()
        .map(|v| v.parse::<u64>())
        .transpose()?
        .unwrap_or(120);
    let mut backend = Backend::connect(&socket).await?;
    let label = format!(
        "collie-latency-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
    );
    let reply=backend.control.call("session.create",json!({"label":label,"initial_windows":[{"layout":{"block":{"flavor":"com.superlogical.terminal.shell","options":{"shell":"none","command":["/bin/cat"]}}}}]})).await?;
    let target = Target {
        session: reply["session_id"]
            .as_str()
            .context("Missing session ID")?
            .into(),
        block: reply["initial_windows"][0]["block_ids"][0]
            .as_str()
            .context("Missing block ID")?
            .into(),
    };
    let result = measure(&socket, delay, &target).await;
    let cleanup = async {
        let mut cleanup = Backend::connect(&socket).await?;
        cleanup.attach(&target.session).await?;
        cleanup
            .control
            .call("session.destroy", json!({"session_id":target.session}))
            .await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    cleanup.context("Could not remove the latency probe's session")?;
    let mut samples = result?;
    samples.sort_by(f64::total_cmp);
    let p50 = samples[samples.len() / 2];
    let p95 = samples[(samples.len() * 95 / 100).min(samples.len() - 1)];
    println!(
        "key-to-worker-frame: p50={p50:.1}ms p95={p95:.1}ms samples={} delay-per-direction={delay}ms",
        samples.len()
    );
    if delay > 0 {
        println!(
            "p95 above simulated round trip: {:.1}ms",
            p95 - 2.0 * delay as f64
        );
    }
    ensure!(
        p95 <= limit as f64,
        "Typing refresh exceeds {limit}ms p95 budget"
    );
    println!("PASS: every key was observed in order; latency session removed");
    Ok(())
}

async fn measure_catalog(socket: &str, count: usize, delay: u64, limit: Option<f64>) -> Result<()> {
    // Warm the same backend before counting one steady-state read. Isolate
    // this socket from the interactive worker and its live terminal stream.
    let (full_bytes, idle_bytes) = {
        let probe = proxy(socket.into(), 0)?;
        let mut reader = Backend::connect(&probe.path.to_string_lossy()).await?;
        reader.catalog().await?;
        probe.bytes.store(0, Ordering::Relaxed);
        let full = reader.catalog().await?;
        ensure!(full.len() == count, "Incomplete catalog");
        let normal = probe.bytes.swap(0, Ordering::Relaxed);
        let mut reader = Reader::new(reader);
        let alerts = reader.read(Read::Alerts).await?;
        let reduced = probe.bytes.swap(0, Ordering::Relaxed);
        let quiet_alerts = reader.read(Read::Alerts).await?;
        let alert_check = probe.bytes.swap(0, Ordering::Relaxed);
        ensure!(
            Arc::ptr_eq(&alerts, &quiet_alerts),
            "Unchanged alert list was reloaded"
        );
        let workspace = reader.read(Read::Poll).await?;
        ensure!(
            workspace.as_ref() == full,
            "A partial alert snapshot reached the workspace"
        );
        probe.bytes.store(0, Ordering::Relaxed);
        let quiet = reader.read(Read::Poll).await?;
        let idle = probe.bytes.swap(0, Ordering::Relaxed);
        ensure!(
            Arc::ptr_eq(&workspace, &quiet),
            "Unchanged workspace was reloaded"
        );
        ensure!(
            idle < normal && alert_check < reduced,
            "Idle checks did not reduce traffic"
        );
        let explicit = reader.read(Read::Workspace).await?;
        ensure!(
            !Arc::ptr_eq(&quiet, &explicit),
            "An explicit refresh reused a stale snapshot"
        );
        let names = |sessions: &[collie::backend::Session]| {
            sessions
                .iter()
                .flat_map(|session| &session.blocks)
                .map(|b| {
                    (
                        b.block_id.clone(),
                        (b.display_name().to_owned(), b.statuses.clone()),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        ensure!(
            names(&full) == names(&alerts),
            "Missing completion metadata"
        );
        ensure!(reduced < normal, "Alert catalog did not reduce traffic");
        println!(
            "catalog-refresh: full={normal} idle={idle} alert-only={reduced} idle-alert={alert_check} bytes both directions before SSH"
        );
        (normal, idle)
    };
    let link = proxy(socket.into(), delay)?;
    let start = Instant::now();
    let worker = Worker::start(link.path.to_string_lossy().into_owned(), || {});
    let catalog = wait(&worker, |state| state.sessions.len() == count).await?;
    let millis = start.elapsed().as_secs_f64() * 1000.0;
    let mut blocks = 0;
    for session in catalog.sessions.iter() {
        for block in &session.blocks {
            ensure!(
                block.terminal() && block.warning.is_empty() && !block.cwd.is_empty(),
                "Catalog lost metadata for {}",
                block.block_id
            );
            blocks += 1;
        }
    }
    println!(
        "catalog-ready: {millis:.1}ms sessions={count} blocks={blocks} delay-per-direction={delay}ms"
    );
    if let Some(limit) = limit {
        ensure!(millis <= limit, "Catalog took more than {limit}ms");
    }
    if std::env::var_os("COLLIE_MEASURE_IDLE").is_some() {
        // Measure the initial selection and attach events separately. They
        // can invalidate the first snapshot before the next steady poll.
        link.bytes.store(0, Ordering::Relaxed);
        // The first refresh starts two seconds after initial load. On
        // slower links the full refresh itself may take several seconds.
        let settle = Duration::from_millis(3000 + millis.ceil() as u64);
        tokio::time::sleep(settle).await;
        let settling = link.bytes.swap(0, Ordering::Relaxed);
        println!("worker-settling: {settling} bytes in {settle:?}");
        tokio::time::sleep(Duration::from_millis(4050)).await;
        let bytes = link.bytes.load(Ordering::Relaxed);
        println!("worker-idle: {bytes} bytes in 4.05s, full catalog={full_bytes}");
        // Request IDs vary in length between connections. Allow small
        // framing differences while ruling out a missing second poll.
        ensure!(
            bytes >= idle_bytes * 19 / 10 && bytes < idle_bytes * 3 && bytes < full_bytes,
            "Expected two lightweight desktop polls, observed {bytes} bytes"
        );
    }
    Ok(())
}

async fn measure(socket: &str, delay: u64, target: &Target) -> Result<Vec<f64>> {
    let initial_proxy = proxy(socket.into(), delay)?;
    let started = Instant::now();
    let worker = Worker::start_for(
        initial_proxy.path.to_string_lossy().into_owned(),
        Some(target.clone()),
        || {},
    );
    wait(&worker, |s| matches!(s.connection, Connection::Online(_))).await?;
    let saved = wait(&worker, |s| {
        s.selected.as_ref() == Some(target) && s.frame.as_ref().is_some_and(|f| &f.target == target)
    })
    .await?;
    println!(
        "saved-terminal-ready: {:.1}ms delay-per-direction={delay}ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    ensure!(
        !saved.interactive,
        "Reopening a saved terminal took ownership"
    );
    worker.send(Command::TakeTerminalSize {
        target: target.clone(),
        cols: 96,
        rows: 30,
        selection: saved.selection_ack,
    })?;
    wait(&worker, |s| {
        s.interactive && s.selected.as_ref() == Some(target)
    })
    .await?;
    let mut expected = String::new();
    let mut samples = Vec::new();
    for c in "abcdefghijklmnopqrstuvwx".chars() {
        expected.push(c);
        let start = Instant::now();
        let epoch = worker
            .snapshot(u64::MAX)
            .context("Missing worker connection")?
            .1
            .connection_epoch;
        worker.send(Command::Input(target.clone(),json!({"type":"key","payload":{"key":format!("key_{c}"),"mods":"","consumed_mods":"","text":c.to_string(),"unshifted_codepoint":u32::from(c),"composing":false,"action":"press"}}).into(), epoch, InputRequirement::Frame))?;
        wait(&worker, |s| {
            s.frame
                .as_ref()
                .is_some_and(|f| &f.target == target && f.contents().contains(&expected))
        })
        .await?;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        // Human typing cadence also spans the periodic metadata refresh.
        tokio::time::sleep(Duration::from_millis(70)).await;
    }
    let old_epoch = worker
        .snapshot(u64::MAX)
        .context("Missing live connection")?
        .1
        .connection_epoch;
    drop(initial_proxy);
    wait(&worker, |s| matches!(s.connection, Connection::Offline(_))).await?;
    let reconnect = Instant::now();
    let _replacement_proxy = proxy(socket.into(), delay)?;
    let state = wait_until(&worker, true, |s| {
        s.connection_epoch != old_epoch
            && matches!(s.connection, Connection::Online(_))
            && s.selected.as_ref() == Some(target)
            && s.frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains(&expected))
    })
    .await?;
    println!(
        "terminal-recovered: {:.1}ms delay-per-direction={delay}ms",
        reconnect.elapsed().as_secs_f64() * 1000.0
    );
    ensure!(!state.interactive, "Reconnect automatically took control");
    worker.send_for(old_epoch, Command::Close(target.clone()))?;
    let paste = |text| json!({"type":"paste","payload":{"text":text}}).into();
    worker.send_for(
        old_epoch,
        Command::Input(
            target.clone(),
            paste("STALE_RECONNECT"),
            old_epoch,
            InputRequirement::Frame,
        ),
    )?;
    worker.send_for(
        state.connection_epoch,
        Command::Input(
            target.clone(),
            paste("RECOVERED_INPUT"),
            state.connection_epoch,
            InputRequirement::Frame,
        ),
    )?;
    let recovered = wait(&worker, |s| {
        s.frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("RECOVERED_INPUT"))
    })
    .await?;
    let contents = recovered
        .frame
        .context("Missing recovered output")?
        .contents();
    ensure!(
        !contents.contains("STALE_RECONNECT") && contents.matches("RECOVERED_INPUT").count() == 1,
        "Input from an earlier connection was applied after reconnect"
    );
    println!(
        "PASS: automatic reconnect restored the same terminal and dropped stale input and close actions"
    );
    Ok(samples)
}
