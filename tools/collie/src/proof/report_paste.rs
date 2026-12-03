use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use collie::{
    backend::Target,
    worker::{Command, ReviewQuestionDestination},
};
use rune::{Key, Runtime};
use tokio::sync::oneshot;

use super::{step, tap, wait};
use crate::{State, command_ui::navigation};

fn select(rt: &mut Runtime<State>, block: &str) -> Result<Target> {
    tap(rt, &format!("block/{block}"))?;
    wait(rt, |s| {
        s.snapshot.selection_ack == s.selection_request
            && s.snapshot.interactive
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target.block == block)
    })?;
    rt.state
        .snapshot
        .selected
        .clone()
        .context("No selected fixture terminal")
}

fn attempt(
    rt: &mut Runtime<State>,
    target: &Target,
    connection: u64,
    selection: u64,
    text: &str,
) -> Result<Result<(), &'static str>> {
    let worker = rt.state.worker.as_ref().context("No Rex worker")?;
    let (reply, mut receipt) = oneshot::channel();
    worker.send_for(
        connection,
        Command::PrepareReviewQuestion {
            destination: ReviewQuestionDestination::Terminal {
                target: target.clone(),
                selection,
            },
            text: text.to_owned(),
            reply,
        },
    )?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        step(rt);
        match receipt.try_recv() {
            Ok(result) => return Ok(result),
            Err(oneshot::error::TryRecvError::Closed) => anyhow::bail!("The worker lost its reply"),
            Err(oneshot::error::TryRecvError::Empty) => {}
        }
        ensure!(
            Instant::now() < deadline,
            "The worker should answer the paste request"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

pub(super) fn prove(rt: &mut Runtime<State>, fixture: &str) -> Result<()> {
    let [(original, original_trace), (other, other_trace)]: [(String, PathBuf); 2] =
        serde_json::from_str(fixture)?;
    let original_target = select(rt, &original)?;
    let old_selection = rt.state.snapshot.selection_ack;
    let other_target = select(rt, &other)?;
    ensure!(select(rt, &original)? == original_target);
    let selection = rt.state.snapshot.selection_ack;
    let connection = rt.state.snapshot.connection_epoch;
    ensure!(old_selection != selection);

    for (target, epoch, serial) in [
        (&original_target, connection, old_selection),
        (&original_target, connection.wrapping_sub(1), selection),
        (&other_target, connection, selection),
    ] {
        ensure!(
            attempt(rt, target, epoch, serial, "STALE_REPORT_PROMPT")?.is_err(),
            "A stale Command visit should receive a rejection"
        );
    }
    ensure!(fs::read(&original_trace)?.is_empty() && fs::read(&other_trace)?.is_empty());
    rt.update(|s, tx| {
        navigation::set_command_handoff(s, original_target.clone(), old_selection, tx)
    });
    step(rt);
    ensure!(
        rt.find("command-handoff-ready").is_none(),
        "Returning to the same terminal should fence an older visit's ready hint"
    );
    let prompt = "EXACT_REPORT_PROMPT";
    ensure!(
        attempt(rt, &original_target, connection, selection, prompt)?.is_ok(),
        "The current Command visit should receive Rex's acknowledgement"
    );
    wait(rt, |_| {
        fs::read(&original_trace).is_ok_and(|bytes| bytes.len() >= prompt.len())
    })?;
    ensure!(
        fs::read(&original_trace)? == prompt.as_bytes() && fs::read(&other_trace)?.is_empty(),
        "Only the intended terminal should receive the paste, with no Return"
    );
    rt.update(|s, tx| {
        navigation::set_command_handoff(s, original_target.clone(), selection, tx);
        tx.focus("terminal", true);
    });
    step(rt);
    super::visible_controls(rt, &["command-handoff-ready"])?;
    rt.key(Key::Enter.into());
    let submitted = format!("{prompt}\r");
    wait(rt, |_| {
        fs::read(&original_trace).is_ok_and(|bytes| bytes.len() >= submitted.len())
    })?;
    ensure!(fs::read(original_trace)? == submitted.as_bytes() && fs::read(other_trace)?.is_empty());
    ensure!(rt.find("command-handoff-ready").is_none());
    println!(
        "PASS one acknowledged Command paste reaches only the current selection and requires Return"
    );
    Ok(())
}
