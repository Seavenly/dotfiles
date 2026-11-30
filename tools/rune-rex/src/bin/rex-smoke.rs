//! Exercises the same backend as the desktop using only a disposable session.
use anyhow::{Context, Result, ensure};
use rune_rex_prototype::backend::{Backend, Target};
use rune_rex_prototype::terminal_screen::TerminalScreen;
use rune_rex_prototype::terminal_stream::TerminalStream;
use serde_json::json;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let path = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("RUNE_REX_SOCKET").ok())
        .context("Usage: rex-smoke /path/to/rex/server.sock")?;
    let mut backend = Backend::connect(&path).await?;
    println!(
        "PASS: native WebSocket handshake, Rex {}",
        backend.control.version
    );
    let label = format!(
        "rune-rex-smoke-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
    );
    let target = backend.create_session(Some(&label)).await?;
    let result = exercise(&path, &mut backend, &target).await;
    // Destroy exactly the session created above, even when verification fails.
    // Use a new connection in case the tested connection timed out.
    let cleanup = async {
        let mut cleanup = Backend::connect(&path).await?;
        cleanup.attach(&target.session).await?;
        cleanup
            .control
            .call("session.destroy", json!({"session_id":target.session}))
            .await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    cleanup.context("Could not remove disposable smoke session")?;
    result?;
    println!("PASS: disposable session removed");
    Ok(())
}

async fn wait_for(backend: &mut Backend, target: &Target, expected: &str) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let frame = backend.capture(target).await?;
            if frame.parse().screen().contents().contains(expected) {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .with_context(|| format!("Terminal never displayed {expected:?}"))??;
    Ok(())
}

async fn exercise(path: &str, backend: &mut Backend, target: &Target) -> Result<()> {
    backend.attach(&target.session).await?;
    backend.resize(target, 96, 30).await?;
    let frame = backend.capture(target).await?;
    ensure!(
        frame.columns == 96 && frame.rows == 30,
        "Resize did not take effect"
    );
    println!("PASS: create, attach, claim and resize terminal");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut observer = Backend::connect(path).await?;
    let mut stream = TerminalStream::connect(path, &mut observer, target).await?;
    let initial = stream.initial_snapshot().await?;
    let mut screen = TerminalScreen::restore(initial, stream.nonce)?;
    println!("PASS: live terminal data handshake and snapshot framing");

    backend.event(target, json!({"type":"paste","payload":{"text":"printf '\\033[32mRUNE_REX_%s\\033[0m\\n' 'CONNECTED'"}})).await?;
    backend.event(target, json!({"type":"key","payload":{"key":"enter","mods":"","consumed_mods":"","text":"\r","unshifted_codepoint":13,"composing":false,"action":"press"}})).await?;
    wait_for_output(&mut stream, &mut screen, target, "RUNE_REX_CONNECTED").await?;
    backend.resize(target, 91, 19).await?;
    backend
        .terminal_call(
            target,
            "write",
            json!({"data":"printf 'HISTORY_%04d\\n' {1..100}; printf 'RUNE_%s\\n' 'SCROLL_END'\n"}),
        )
        .await?;
    wait_for_output(&mut stream, &mut screen, target, "RUNE_SCROLL_END").await?;
    let viewport = screen.frame(target)?;
    ensure!(
        viewport.columns == 91 && viewport.rows.len() == 19,
        "Stream resize did not take effect"
    );
    screen.scroll(-200);
    ensure!(
        screen
            .frame(target)?
            .contents()
            .contains("RUNE_REX_CONNECTED"),
        "The live stream did not retain scrollback"
    );
    drop(stream);
    drop(observer);
    println!("PASS: paste, Enter key, live terminal output, ordered resize and scrollback");
    // Output a real program-status report. The split string avoids matching typed command text.
    backend.event(target, json!({"type":"paste","payload":{"text":"printf '\\033]7501;app=rune-demo:state=working:progress=42\\007'; sleep 10\n"}})).await?;
    backend.event(target, json!({"type":"key","payload":{"key":"enter","mods":"","consumed_mods":"","text":"\r","unshifted_codepoint":13,"composing":false,"action":"press"}})).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let catalog = backend.catalog().await?;
    let block = catalog
        .iter()
        .find(|s| s.session_id == target.session)
        .context("Created session not listed")?
        .blocks
        .iter()
        .find(|b| b.block_id == target.block)
        .context("Created terminal not listed")?;
    ensure!(
        block
            .statuses
            .iter()
            .any(|s| s.app == "rune-demo" && s.state == "working" && s.progress == Some(42)),
        "Program status was not reported: {:?}",
        block.statuses
    );
    println!("PASS: structured agent status and progress");
    let second = backend.new_terminal(&target.session).await?;
    backend.resize(&second, 88, 24).await?;
    backend
        .event(
            &second,
            json!({"type":"paste","payload":{"text":"printf 'SECOND_%s\\n' 'TERMINAL'\n"}}),
        )
        .await?;
    backend.event(&second, json!({"type":"key","payload":{"key":"enter","mods":"","consumed_mods":"","text":"\r","unshifted_codepoint":13,"composing":false,"action":"press"}})).await?;
    wait_for(backend, &second, "SECOND_TERMINAL").await?;
    backend.resize(target, 96, 30).await?;
    wait_for(backend, target, "RUNE_SCROLL_END").await?;
    println!("PASS: create second terminal and switch between blocks");
    backend.release().await?;
    backend
        .control
        .call("session.detach", json!({"session_id":target.session}))
        .await?;
    let mut reconnected = Backend::connect(path).await?;
    reconnected.attach(&target.session).await?;
    let mut restored_stream = TerminalStream::connect(path, &mut reconnected, target).await?;
    let mut restored = TerminalScreen::restore(
        restored_stream.initial_snapshot().await?,
        restored_stream.nonce,
    )?;
    ensure!(
        restored
            .frame(target)?
            .contents()
            .contains("RUNE_SCROLL_END"),
        "Reconnect lost the active screen"
    );
    restored.scroll(-200);
    ensure!(
        restored
            .frame(target)?
            .contents()
            .contains("RUNE_REX_CONNECTED"),
        "Reconnect lost the terminal's scrollback"
    );
    reconnected.close(&second).await?;
    println!("PASS: detach, reconnect, restore terminal and close second block");
    Ok(())
}

async fn wait_for_output(
    stream: &mut TerminalStream,
    screen: &mut TerminalScreen,
    target: &Target,
    marker: &str,
) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !screen.frame(target)?.contents().contains(marker) {
            screen.feed(&stream.read().await?)?;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .with_context(|| format!("Expected marker {marker:?} never appeared on the live stream"))?
}
