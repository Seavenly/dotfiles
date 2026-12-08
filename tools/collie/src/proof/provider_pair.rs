use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use collie::{
    backend::Target,
    hq::{AgentPhase, Provider},
};
use rune::{Key, Runtime};
use serde::Deserialize;

use crate::State;

use super::{laptop_scale, screenshot, step, tap, wait};

#[derive(Deserialize)]
struct ProviderFixture {
    target: Target,
    prompt: String,
    reply: String,
}

#[derive(Deserialize)]
struct Fixture {
    claude: ProviderFixture,
    codex: ProviderFixture,
    hq_restart: Option<PathBuf>,
    #[serde(default)]
    compact: bool,
}

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let fixture: Fixture = serde_json::from_str(fixture)?;
    let claude = fixture.claude;
    let codex = fixture.codex;
    let question = |s: &State, fixture: &ProviderFixture, kind, provider| {
        let agent = s.attention.agents.iter().find(|agent| {
            agent.provider == provider
                && agent.target == fixture.target
                && agent.archived_at.is_none()
        })?;
        s.attention
            .questions
            .iter()
            .find(|request| {
                request.agent.as_deref() == Some(agent.id.as_str())
                    && request.target == fixture.target
                    && request.kind == kind
                    && request.body == fixture.prompt
            })
            .map(|question| question.id.clone())
    };
    let ask = |s: &State| question(s, &claude, "question", Provider::Claude);
    let approval = |s: &State| question(s, &codex, "approval", Provider::Codex);
    wait(rt, |s| ask(s).is_some() && approval(s).is_some())
        .context("The installed providers did not publish both exact outstanding requests")?;
    let ask_id = ask(&rt.state).context("Claude request")?;
    let approval_id = approval(&rt.state).context("Codex approval")?;
    ensure!(
        ask_id != approval_id,
        "Two providers shared the same request identity"
    );
    if fixture.compact {
        rt.set_viewport((390.0, 800.0), 1.0);
    } else {
        laptop_scale(rt, true);
        rt.set_viewport((1280.0, 800.0), 1.0);
    }
    step(rt);
    open_sessions(rt)?;
    screenshot(rt, &dir.join("claude-codex-live-requests.png"))?;
    if let Some(root) = fixture.hq_restart {
        let epoch = rt.state.snapshot.connection_epoch;
        let terminal = rt
            .state
            .snapshot
            .selected
            .clone()
            .context("Selected live provider")?;
        let last_read = rt.state.last_attention_read();
        let same_requests = |s: &State| {
            ask(s).as_deref() == Some(ask_id.as_str())
                && approval(s).as_deref() == Some(approval_id.as_str())
                && s.snapshot.selected.as_ref() == Some(&terminal)
                && s.snapshot.connection_epoch == epoch
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.target == terminal)
        };
        std::fs::write(root.join("hq-restart-ready"), b"ready")?;
        wait(rt, |s| s.hq_error.is_some() && same_requests(s)).context(
            "An HQ restart must preserve both cached provider requests and the live terminal",
        )?;
        screenshot(rt, &dir.join("claude-codex-hq-recovering.png"))?;
        std::fs::write(root.join("hq-restart-offline"), b"offline")?;
        wait(rt, |s| {
            s.hq_error.is_none() && s.last_attention_read() > last_read && same_requests(s)
        })
        .context("Both exact provider requests should survive HQ reopening on the same socket")?;
        println!(
            "PASS a real HQ restart preserves both pending provider requests and their exact terminals"
        );
    }
    answer(
        rt,
        &claude,
        &ask_id,
        "Keep the existing patch?",
        Some(&approval_id),
    )
    .context("Answering the live Claude question through Collie")?;
    wait(rt, |s| {
        s.active_terminal_agent(&claude.target)
            .is_some_and(|agent| agent.phase == AgentPhase::Done)
            && ask(s).is_none()
            && approval(s).as_deref() == Some(&approval_id)
    })
    .context("The Claude reply must be unread while Codex still needs approval")?;
    open_sessions(rt)?;
    screenshot(rt, &dir.join("claude-reply-before-codex-approval.png"))?;
    let entries = rt.elements();
    let claude_signal = format!("task-attention/{}", claude.target.block);
    ensure!(
        entries.iter().any(|node| {
            node.key.as_deref() == Some(&claude_signal)
                && node.text.as_deref() == Some("New reply")
                && node.visible[3] > 0.0
        }),
        "The Claude terminal should visibly show its own unread reply. Rex reports: {:?}, HQ closed requests: {:?}",
        crate::ui::terminal_for(&rt.state, &claude.target).map(|block| &block.statuses),
        rt.state.active_terminal_agent(&claude.target).map(|agent| &agent.closed_requests),
    );
    let top = |caption: &str| {
        entries
            .iter()
            .find(|node| node.text.as_deref() == Some(caption) && node.visible[3] > 0.0)
            .map(|node| node.rect[1])
    };
    ensure!(
        top("Done")
            .zip(top("Needs you"))
            .is_some_and(|(done, blocked)| done < blocked),
        "The sidebar should list unread replies before open approvals"
    );
    println!("PASS unread Claude replies appear above open Codex approvals in Command");
    answer(rt, &codex, &approval_id, "Yes, proceed", None)
        .context("Approving the live Codex command through Collie")?;
    wait(rt, |s| {
        s.active_terminal_agent(&codex.target).is_some_and(|agent| {
            agent.phase == AgentPhase::Done
                && agent
                    .closed_requests
                    .iter()
                    .any(|request| request.id == approval_id)
        })
    })
    .context("HQ did not record the finished Codex turn and closed approval")?;
    open_sessions(rt)?;
    let signal = format!("task-attention/{}", codex.target.block);
    let status = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(&signal))
        .and_then(|node| node.text)
        .context("Completed Codex sidebar state")?;
    ensure!(
        status == "New reply",
        "The completed Codex approval left the sidebar asking for input: {status}"
    );
    screenshot(rt, &dir.join("codex-after-approval.png"))?;
    if fixture.compact {
        press(rt, "close-compact-drawer")?;
        press(rt, "mobile-details")?;
    }
    inspect_completed_task(rt, dir, &codex.target)?;
    if fixture.compact {
        press(rt, "close-compact-drawer")?;
        open_sessions(rt)?;
    }
    preview_unread_reply(rt, dir, &claude)?;
    println!("PASS Collie answers Claude and approves Codex through two exact live Rex terminals");
    Ok(())
}

fn press(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if !rt.state.compact_layout {
        return tap(rt, key);
    }
    let (x, y) = rt.find(key).with_context(|| format!("Missing touch control {key}"))?;
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.05);
    step(rt);
    Ok(())
}

fn open_sessions(rt: &mut Runtime<State>) -> Result<()> {
    if rt.state.compact_layout && rt.state.compact_drawer != Some(crate::ui::Drawer::Sessions) {
        press(rt, "mobile-sessions")?;
        ensure!(rt.state.compact_drawer == Some(crate::ui::Drawer::Sessions));
    }
    Ok(())
}

fn preview_unread_reply(
    rt: &mut Runtime<State>,
    dir: &Path,
    fixture: &ProviderFixture,
) -> Result<()> {
    let phase = |s: &State| {
        s.active_terminal_agent(&fixture.target)
            .map(|agent| agent.phase)
    };
    ensure!(
        phase(&rt.state) == Some(AgentPhase::Done),
        "Claude must have an unread reply"
    );
    let row = format!("block/{}", fixture.target.block);
    rt.update(|_, tx| tx.focus(&row, true));
    step(rt);
    rt.key(Key::Right.into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == fixture.target && frame.contents().contains(&fixture.reply)
        })
    })
    .context("Right did not show the actual Claude reply")?;
    let previous_read = rt.state.last_attention_read();
    wait(rt, |s| s.last_attention_read() > previous_read)?;
    ensure!(phase(&rt.state) == Some(AgentPhase::Done), "Previewing cleared the unread reply");
    if rt.state.compact_layout {
        ensure!(
            rt.state.compact_drawer == Some(crate::ui::Drawer::Sessions),
            "Previewing should keep the compact Sessions drawer open"
        );
    }
    ensure!(super::focused(rt, &row), "Previewing moved focus away from the session row");
    screenshot(rt, &dir.join("claude-unread-preview.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| phase(s) == Some(AgentPhase::Idle))
        .context("Entering the previewed agent did not acknowledge the reply")?;
    ensure!(rt.state.compact_drawer.is_none() && super::focused(rt, "terminal"));
    println!("PASS previewing a real Claude reply keeps it unread until the terminal is focused");
    Ok(())
}

fn inspect_completed_task(rt: &mut Runtime<State>, dir: &Path, target: &Target) -> Result<()> {
    let tree = rt.elements();
    ensure!(
        tree.iter()
            .any(|node| node.text.as_deref() == Some("Last reply")),
        "The completed Codex reply should remain visible in Activity"
    );
    ensure!(
        !tree
            .iter()
            .any(|node| node.text.as_deref() == Some("No open questions or waits.")),
        "The Activity panel added an empty-state message above a real reply"
    );
    let reports = "terminal-program-reports";
    ensure!(
        rt.find(reports).is_none(),
        "Raw provider reports should be in Terminal details"
    );
    let details = "inspector-terminal-details";
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", details));
    step(rt);
    press(rt, details)?;
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", reports));
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(reports)
                && node.path.contains("/inspector-terminal-detail-body/")
        }) && rt.state.snapshot.selected.as_ref() == Some(target),
        "Terminal details lost the raw reports or changed the active terminal"
    );
    screenshot(rt, &dir.join("codex-terminal-details.png"))?;
    Ok(())
}

fn answer(
    rt: &mut Runtime<State>,
    fixture: &ProviderFixture,
    id: &str,
    terminal_prompt: &str,
    still_pending: Option<&str>,
) -> Result<()> {
    let question = rt
        .state
        .attention
        .questions
        .iter()
        .find(|question| question.id == id && question.target == fixture.target)
        .context("Missing the provider's pending request")?;
    let cue = if question.kind == "approval" {
        "task-attention"
    } else {
        "task-questions"
    };
    open_sessions(rt)?;
    press(rt, &format!("{cue}/{}", fixture.target.block))?;
    if rt.state.compact_layout {
        ensure!(rt.state.compact_drawer == Some(crate::ui::Drawer::Details));
    }
    let showing = |s: &State, marker: &str| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == fixture.target && frame.contents().contains(marker)
        })
    };
    wait(rt, |s| showing(s, terminal_prompt))
        .context("Open request did not show its actual prompt")?;
    let action = format!("question-go/{id}");
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", &action));
    step(rt);
    press(rt, &action)?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
        "The prompt action did not give keyboard focus to the selected terminal"
    );
    let draft = "Unsent composer note";
    if rt.state.compact_layout {
        ensure!(rt.state.compact_drawer.is_none());
        press(rt, "compact-terminal-input")?;
        rt.paste(draft);
        step(rt);
        match rt.state.compact_terminal_keys {
            crate::ui::TerminalKeys::Closed => press(rt, "compact-terminal-keys")?,
            crate::ui::TerminalKeys::Control => press(rt, "compact-terminal-control-keys")?,
            crate::ui::TerminalKeys::Navigation => press(rt, "compact-terminal-navigation-keys")?,
            crate::ui::TerminalKeys::Basic => {}
        }
        press(rt, "compact-special-key/enter")?;
    } else {
        rt.key(Key::Enter.into());
    }
    wait(rt, |s| {
        let pending = |id| {
            s.attention
                .questions
                .iter()
                .any(|question| question.id == id)
        };
        !pending(id) && still_pending.is_none_or(pending) && showing(s, &fixture.reply)
    })
    .context("The provider did not complete the requested action on its own terminal")?;
    if rt.state.compact_layout {
        ensure!(
            rt.state.compact_drafts.get(&fixture.target).is_some_and(|note| note.text == draft)
                && !showing(&rt.state, draft),
            "Touch Enter should keep the composer draft out of the provider prompt"
        );
    }
    Ok(())
}
