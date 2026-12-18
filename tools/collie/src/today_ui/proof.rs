//! Exercise Today through Rune's native controls with isolated host fixtures.
use crate::{
    State,
    proof::{
        app_chord, command, discover_shortcut, resident_kib, return_on, screenshot, step, tap,
        terminal_prefix_chord, wait,
    },
};
use anyhow::{Context, Result, ensure};
use collie::today::Format;
use rune::{Key, Runtime};
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn brief_ready(s: &State, format: Format) -> bool {
    s.today.open
        && !s.today.pending
        && s.today
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.brief.as_ref())
            .is_some_and(|brief| brief.format == format)
}

fn tap_brief_action(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    tap(rt, "today-brief-actions")?;
    tap(rt, key)
}

fn triage_count(s: &State, handled: usize) -> bool {
    !s.today.pending
        && s.today
            .snapshot
            .as_ref()
            .and_then(|s| s.triage.as_ref())
            .is_some_and(|t| t.handled == handled && t.items.len() == 7 - handled)
}

fn drawn_triage_hints(rt: &Runtime<State>) -> Result<usize> {
    let nodes = rt.elements();
    let mut hints = nodes
        .iter()
        .filter_map(|node| {
            let index = node
                .key
                .as_deref()?
                .strip_prefix("today-key-hints/")?
                .parse::<usize>()
                .ok()?;
            Some((index, node))
        })
        .collect::<Vec<_>>();
    hints.sort_by_key(|(index, _)| *index);
    let mut shown = 0;
    for (index, node) in hints {
        if node.visible[2] <= 0.5 || node.visible[3] <= 0.5 {
            continue;
        }
        ensure!(
            index == shown
                && node.visible[2] >= node.rect[2] - 0.5
                && node.visible[3] >= node.rect[3] - 0.5,
            "Partial or out-of-order Triage hint {index}. Visible {:?}, layout {:?}",
            node.visible,
            node.rect
        );
        shown += 1;
    }
    Ok(shown)
}

fn tab_to(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    for _ in 0..48 {
        if rt
            .elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
        {
            return Ok(());
        }
        rt.key(Key::Tab.into());
        step(rt);
    }
    anyhow::bail!("Tab navigation did not reach {key}");
}

fn scroll_tap(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    let (_, y) = rt
        .find(key)
        .with_context(|| format!("Missing Triage element {key}"))?;
    let queue = rt
        .elements()
        .into_iter()
        .find(|item| item.key.as_deref() == Some("today-triage-scroll"))
        .context("Missing Triage scroll area")?;
    let [x, top, _, height] = queue.rect;
    ensure!(
        height > 40.0,
        "Triage scroll area is too short ({height} points)"
    );
    let visible = y.clamp(top + 20.0, top + height - 20.0);
    if (y - visible).abs() > 1.0 {
        rt.wheel(x + 2.0, top + height / 2.0, visible - y);
        step(rt);
    }
    tap(rt, key)
}

pub(crate) fn archived(rt: &mut Runtime<State>) -> Result<()> {
    wait(rt, |s| !s.archive.agents.is_empty())?;
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json))?;
    if std::env::var_os("COLLIE_TODAY_SAVED_WIDTH").is_some() {
        ensure!(
            super::rail_width(&rt.state) == f32::from(super::DEFAULT_RAIL_WIDTH + 12),
            "A new window did not restore the Today reading width",
        );
        ensure!(
            rt.find("today-key-hints").is_none(),
            "A new window should remember the panel hint preference",
        );
    }
    tap(rt, "brief/did/0/ref/0")?;
    wait(rt, |s| {
        s.today.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("TODAY_CODEX_RESUMED"))
    })
    .with_context(|| {
        format!("The archived Codex fixture did not resume. Today error {:?}", rt.state.today.error)
    })
}

pub(crate) fn conversations(rt: &mut Runtime<State>, dir: &Path, ids: &str) -> Result<()> {
    let ids: std::collections::HashMap<String, String> = serde_json::from_str(ids)?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    tap(rt, "show-today")?;
    wait(rt, |s| {
        brief_ready(s, Format::Json) && s.hq_worker.is_some()
    })
    .context("Today did not load the conversation reference fixture")?;
    let panels = rt.elements();
    let left = |key: &str| {
        panels
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .map(|node| node.rect[0])
    };
    ensure!(
        left("brief/did/0/ref/0").is_some_and(|inset| inset >= 12.0),
        "The Brief focus frame replaced its content padding"
    );
    let original = rt.state.snapshot.selected.clone();
    tap(rt, "brief/did/0/ref/2")?;
    wait(rt, |s| {
        s.today
            .error
            .as_ref()
            .is_some_and(|error| error.contains("No matching Claude or Codex transcript"))
    })
    .with_context(|| {
        format!(
            "A missing transcript did not produce a brief error: {:?}",
            rt.state.today.error
        )
    })?;
    ensure!(
        rt.state.snapshot.selected == original,
        "An unresolved brief link moved away from the active terminal"
    );
    let mut before = original;
    for (index, provider) in [(3, "claude"), (4, "codex")] {
        let chip = format!("brief/did/0/ref/{index}");
        tap(rt, &chip)?;
        let expected = format!("TODAY_IMPORTED_{}", provider.to_uppercase());
        wait(rt, |s| {
            s.today.open
                && s.snapshot.selected != before
                && s.snapshot.frame.as_ref().is_some_and(|frame| {
                    s.snapshot.selected.as_ref() == Some(&frame.target)
                        && frame.contents().contains(&expected)
                        && frame.contents().contains(&ids[provider])
                        && s.attention.agents.iter().any(|agent| {
                            agent.target == frame.target && agent.archived_at.is_none()
                        })
                })
        })
        .with_context(|| {
            format!(
                "The {provider} brief link did not open its exact terminal: {:?}",
                rt.state.today.error
            )
        })?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
            "Opening the brief link should focus its terminal"
        );
        before = rt.state.snapshot.selected.clone();
    }
    screenshot(rt, &dir.join("today-reopen-conversation.png"))?;
    let gate = std::path::PathBuf::from(std::env::var("TODAY_CONVERSATION_GATE")?);
    let first = "brief/did/1/ref/0";
    let latest = "brief/did/1/ref/1";
    for key in [first, latest, latest] {
        rt.update(|_, tx| tx.scroll_into_view_in("today-brief-scroll", key));
        step(rt);
        tap(rt, key)?;
        if key == first {
            wait(rt, |_| gate.join("rapid-started").is_file())
                .context("HQ did not receive the first of the two brief links")?;
        }
    }
    ensure!(
        rt.state.snapshot.selected == before,
        "A pending link changed the terminal before HQ replied"
    );
    std::fs::write(gate.join("rapid-released"), "")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            let contents = frame.contents();
            contents.contains(&ids["rapid_first"]) || contents.contains(&ids["rapid_second"])
        })
    })
    .context("Neither of the two pending links opened")?;
    let latest_target = rt.state.snapshot.selected.clone();
    ensure!(
        rt.state.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.contents().contains(&ids["rapid_second"])
                && latest_target.as_ref() == Some(&frame.target)
        }),
        "The first pending session stole the terminal after a different brief link"
    );
    let (pane, _) = rt
        .presented("workspace-terminal-pane")
        .context("Today's terminal pane")?;
    let (feedback, _) = rt
        .presented("navigation-feedback")
        .context("Conversation confirmation")?;
    ensure!(
        feedback[0] >= pane[0]
            && feedback[0] + feedback[2] <= pane[0] + pane[2]
            && feedback[1] >= pane[1] + pane[3] - 30.0,
        "Conversation feedback covered the brief or terminal header. Feedback {feedback:?}; terminal {pane:?}"
    );
    let read = rt.state.last_attention_read();
    wait(rt, |s| s.last_attention_read() > read)?;
    ensure!(
        rt.state.snapshot.selected == latest_target
            && rt
                .elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
        "The latest brief link did not retain terminal focus"
    );
    screenshot(rt, &dir.join("today-latest-conversation.png"))?;
    println!(
        "PASS the latest brief session link owns focus and repeats only resume one conversation"
    );
    before = latest_target;
    tap(rt, "brief/did/0/ref/6")?;
    wait(rt, |s| {
        s.today.open
            && s.snapshot.selected != before
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                s.snapshot.selected.as_ref() == Some(&frame.target)
                    && frame.contents().contains("TODAY_ATTACHED_CLAUDE")
                    && frame.contents().contains(&ids["background"])
                    && s.attention
                        .agents
                        .iter()
                        .any(|agent| agent.target == frame.target && agent.archived_at.is_none())
            })
    })
    .context("The brief did not open the exact running Claude background session")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
        "Opening the background viewer should focus its live terminal"
    );
    ensure!(
        rt.find("terminal-location").is_none()
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("terminal-task-title")
                    && node.text.as_deref() == Some("Existing background Claude")
                    && node.visible[2] >= 160.0
            }),
        "Today should make room for the full agent name at laptop widths"
    );
    screenshot(rt, &dir.join("today-claude-background.png"))?;
    before = rt.state.snapshot.selected.clone();
    crate::proof::tap_terminal_action(rt, "close-terminal")?;
    ensure!(
        rt.find("inspect-close").is_none(),
        "Closing a viewer should not require a checkout check"
    );
    ensure!(
        rt.elements().iter().any(|node| {
            node.text.as_deref()
                == Some("Claude keeps this job running. Reopen the viewer from Archive.")
                && node.visible[2] > 0.0
        }),
        "Closing a viewer should explain what happens to the active Claude job"
    );
    screenshot(rt, &dir.join("today-claude-background-close.png"))?;
    tap(rt, "cancel-close")?;
    ensure!(
        rt.state.snapshot.selected == before && rt.state.confirm_close.is_none(),
        "Canceling Close viewer should keep the same terminal"
    );
    let background = before.clone().context("Selected background viewer")?;
    tap(rt, "today-command")?;
    wait(rt, |s| {
        s.snapshot.selected.as_ref() == Some(&background)
            && s.attention.agents.iter().any(|agent| {
                agent.target == background
                    && agent.background_phase == Some(collie::hq::BackgroundPhase::Blocked)
            })
    })
    .context("Command did not receive the selected background job's blocked status")?;
    let row = format!("task-attention/{}", background.block);
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(&row)
                && node.text.as_deref() == Some("Claude needs input")
                && node.visible[2] > 0.0
        }),
        "The matching background task should appear in Command's attention list"
    );
    screenshot(rt, &dir.join("command-claude-background.png"))?;
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json))?;
    let keep_typing = std::env::var("COLLIE_TEST_TODAY_CONVERSATIONS").as_deref() == Ok("typing");
    if keep_typing {
        let target = collie::backend::Target {
            session: ids["typing_session"].clone(),
            block: ids["typing_block"].clone(),
        };
        rt.update(|s, tx| s.open_terminal(&target, tx));
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == target && frame.contents().contains("TODAY_CODEX_TERMINAL")
            })
        })
        .context("Today did not attach to the independent typing fixture")?;
        before = Some(target);
    }
    tap(rt, "brief/did/0/ref/5")?;
    wait(rt, |_| gate.join("started").is_file()).context("HQ did not receive the delayed link")?;
    if keep_typing {
        command(rt, "INPUT_DURING_CONVERSATION_OPEN")?;
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame
                    .contents()
                    .replace('\n', "")
                    .contains("INPUT_DURING_CONVERSATION_OPEN")
            })
        })
        .context("The live terminal did not receive input while HQ was blocked")?;
    } else {
        tap(rt, "today-command")?;
    }
    std::fs::write(gate.join("released"), "")?;
    wait(rt, |s| {
        (!keep_typing || s.today.opening_conversation.is_none())
            && s.attention
                .agents
                .iter()
                .any(|agent| agent.title == "Delayed reference fixture")
    })
    .context("HQ did not finish the authorized open after leaving Today")?;
    ensure!(
        rt.state.today.open == keep_typing && rt.state.snapshot.selected == before,
        "The delayed brief link sent focus away from the user's current workspace and terminal"
    );
    println!(
        "PASS Today makes an unknown transcript actionable and opens both exact conversations in the live terminal"
    );
    prove_leader_agent_navigation(rt, &background)?;
    Ok(())
}

fn prove_leader_agent_navigation(
    rt: &mut Runtime<State>,
    origin: &collie::backend::Target,
) -> Result<()> {
    if rt.state.today.open {
        tap(rt, "today-command")?;
    }
    tap(rt, "show-shortcuts")?;
    crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    rt.update(|s, tx| s.open_terminal(origin, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == origin)
    })?;
    tap(rt, "terminal")?;
    let direct = |letter| {
        let mut key = app_chord(letter);
        key.mods.alt = true;
        key
    };
    rt.key(direct('n'));
    wait(rt, |s| s.snapshot.selected.as_ref() != Some(origin))?;
    let next = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Direct next agent")?;
    rt.key(direct('b'));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(origin))?;
    rt.key(direct('b'));
    wait(rt, |s| s.snapshot.selected.as_ref() != Some(origin))?;
    let previous = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Direct previous agent")?;
    ensure!(
        previous != next,
        "Agent shortcut test requires three visible agents"
    );
    rt.key(direct('n'));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(origin))?;

    let leader = |rt: &mut Runtime<State>, letter: &str| {
        rt.key(terminal_prefix_chord());
        rt.key(Key::Text(letter.into()).into());
        step(rt);
    };
    for (letter, target) in [("n", &next), ("p", origin), ("p", &previous), ("n", origin)] {
        leader(rt, letter);
        wait(rt, |s| {
            s.snapshot.selected.as_ref() == Some(target)
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| &frame.target == target)
        })
        .with_context(|| {
            format!("Ctrl-A then {letter} did not select the same agent as the direct shortcut")
        })?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
            "Leader agent navigation should focus the target terminal"
        );
        let interaction = rt.state.terminal_interaction_revision;
        rt.repeat_key(Key::Text(letter.into()).into());
        step(rt);
        ensure!(
            rt.state.terminal_interaction_revision == interaction
                && rt.state.snapshot.selected.as_ref() == Some(target),
            "A held leader key typed into the newly selected agent or selected another agent"
        );
    }
    let interaction = rt.state.terminal_interaction_revision;
    rt.key(Key::Text("n".into()).into());
    wait(rt, |s| s.terminal_interaction_revision > interaction)
        .context("A fresh n outside the leader did not reach the terminal")?;
    if std::env::var_os("COLLIE_TEST_LEADER_MAIN").is_some() {
        let agent = format!("block/{}", origin.block);
        let space = format!("space/{}", origin.session);
        tap(rt, "toggle-sidebar")?;
        tap(rt, "terminal")?;
        let selected = rt.state.selection_request;
        let focused = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some(key))
        };
        for key in [&agent, &space, &agent] {
            leader(rt, "o");
            ensure!(
                focused(rt, key) && rt.state.selection_request == selected,
                "Ctrl-A O did not focus {key} in the sidebar while keeping the active terminal"
            );
        }
        rt.update(|_, tx| tx.focus_when_shown("terminal", true));
        step(rt);
        ensure!(
            focused(rt, "terminal"),
            "The fixture needs actual terminal focus to arm the prefix"
        );
        rt.key(terminal_prefix_chord());
        step(rt);
        rt.update(|_, tx| {
            tx.scroll_into_view_in("command-agents-scroll", &agent);
            tx.focus_when_shown(&agent, true);
        });
        step(rt);
        let focus_key = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|node| node.focused)
                .and_then(|node| node.key)
        };
        ensure!(
            focused(rt, &agent),
            "The fixture could not move focus away from the armed terminal. Focus {:?}",
            focus_key(rt)
        );
        rt.key(Key::Text("o".into()).into());
        step(rt);
        ensure!(
            focused(rt, &agent),
            "A prefix armed in the terminal survived moving focus to the sidebar. Focus {:?}",
            focus_key(rt)
        );
        println!(
            "PASS Ctrl-A O reveals the Command sidebar, cycles its two sections, and discards an old prefix after a focus change"
        );
    }
    println!(
        "PASS the leader navigates forward and backward through the same live agents as direct shortcuts"
    );
    Ok(())
}

fn prove_terminal_tabs(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::command_ui::tabs::key_for;

    let original = rt
        .state
        .snapshot
        .selected
        .as_ref()
        .context("The Codex tab is not selected")?
        .clone();
    let space = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id == original.session)
        .context("Missing active space")?;
    let scratch = space
        .blocks
        .iter()
        .find(|block| block.label == "Today scratch")
        .context("Missing same-space scratch tab")?;
    let scratch = collie::backend::Target {
        session: original.session.clone(),
        block: scratch.block_id.clone(),
    };
    let peer = space
        .blocks
        .iter()
        .find(|block| block.label == "Today peer")
        .context("Missing peer in the Rex split tab")?;
    let peer = collie::backend::Target {
        session: original.session.clone(),
        block: peer.block_id.clone(),
    };
    let scratch_tab = key_for(&rt.state, &scratch);
    let agent_tab = key_for(&rt.state, &original);
    ensure!(
        rt.find(&agent_tab).is_none() && rt.find(&scratch_tab).is_some(),
        "Today should list the shell split while keeping the agent in its own workspace",
    );
    rt.key(app_chord('1'));
    wait(rt, |s| {
        s.today.open
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == scratch && frame.contents().contains("TODAY_SCRATCH_READY")
            })
    })?;
    command(rt, "TYPING_IN_TODAY_SCRATCH")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == scratch
                && frame.contents().matches("TYPING_IN_TODAY_SCRATCH").count() >= 2
        })
    })?;
    wait(rt, |s| {
        s.snapshot
            .split_panes
            .get(&peer)
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|frame| frame.contents().contains("TODAY_PEER_READY"))
    })?;
    tap(rt, &format!("split-focus/{}", peer.block))?;
    wait(rt, |s| {
        s.today.open
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == peer && frame.contents().contains("TODAY_PEER_READY")
            })
    })?;
    command(rt, "TYPING_IN_TODAY_SPLIT")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == peer && frame.contents().matches("TYPING_IN_TODAY_SPLIT").count() >= 2
        })
    })?;
    ensure!(
        rt.find("today-brief").is_some()
            && rt.find("today-triage").is_some()
            && rt.find(&format!("split-pane/{}", scratch.block)).is_some(),
        "Focusing a Rex split should retain the other pane and the daily panels",
    );
    screenshot(rt, &dir.join("today-split.png"))?;
    let last_view = |rt: &mut Runtime<State>| {
        let mut key = app_chord('l');
        key.mods.alt = true;
        rt.key(key);
        step(rt);
    };
    last_view(rt);
    ensure!(
        rt.state.today.open && rt.state.snapshot.selected.as_ref() == Some(&original),
        "Last view treated the other half of a Rex split as a separate tab"
    );
    last_view(rt);
    ensure!(
        rt.state.today.open && rt.state.snapshot.selected.as_ref() == Some(&peer),
        "Last view did not restore the most recent pane of the Today tab"
    );
    rt.update(|s, tx| s.show_task(&original, tx));
    step(rt);
    last_view(rt);
    ensure!(
        rt.state.today.open && rt.state.snapshot.selected.as_ref() == Some(&peer),
        "Last view did not restore the Today layout and its terminal together"
    );
    last_view(rt);
    ensure!(
        !rt.state.today.open && rt.state.snapshot.selected.as_ref() == Some(&original),
        "Last view did not return to Command and its terminal together"
    );
    last_view(rt);
    wait(rt, |s| {
        s.today.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == peer)
    })?;
    let prior: Vec<_> = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id == original.session)
        .context("Missing selected split's Rex session")?
        .blocks
        .iter()
        .map(|block| block.block_id.clone())
        .collect();
    rt.key(app_chord('d'));
    wait(rt, |s| {
        s.today.open
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target.session == original.session
                    && !prior.contains(&frame.target.block)
                    && s.snapshot.selected.as_ref() == Some(&frame.target)
            })
    })
    .context("The shared split shortcut did not create and focus a Rex pane in Today")?;
    let new_pane = rt.state.snapshot.selected.clone().context("New pane")?;
    rt.update(|s, tx| s.show_task(&original, tx));
    step(rt);
    rt.update(|s, _| {
        s.send(collie::worker::Command::Close(new_pane.clone()));
    });
    wait(rt, |s| crate::ui::terminal_for(s, &new_pane).is_none())
        .context("The disposable pane did not close")?;
    last_view(rt);
    wait(rt, |s| {
        s.today.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == peer || frame.target == scratch)
    })
    .context("Last view did not open a surviving pane in the saved Rex tab")?;
    tap(rt, "brief/did/0/ref/0")?;
    wait(rt, |s| {
        s.today.open
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == original && frame.contents().contains("TODAY_CODEX_TERMINAL")
            })
    })
    .context("The brief link should reopen Codex without leaving Today")?;
    println!(
        "PASS Today switches and types in real Rex panes, and Last view restores the tab and layout"
    );
    Ok(())
}

fn prove_panel_focus(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-shortcuts")?;
    crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;
    let triage = if rt
        .state
        .today
        .snapshot
        .as_ref()
        .is_some_and(|day| day.day != day.today)
    {
        "Triage today"
    } else {
        "Triage"
    };
    for key in ["today-triage", "today-brief"] {
        rt.key(terminal_prefix_chord());
        rt.key(Key::Text("o".into()).into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|item| item.key.as_deref() == Some(key) && item.focused),
            "The Today shortcut did not focus {key}",
        );
        step(rt);
        let (active, other) = if key == "today-triage" {
            (triage, "Morning")
        } else {
            ("Morning", triage)
        };
        ensure!(
            crate::proof::heading_tone(rt, active, true)
                && crate::proof::heading_tone(rt, other, false),
            "Today should emphasize only the focused {active} heading"
        );
        let (shown, hidden) = if key == "today-triage" {
            ("today-key-hints/escape", "today-brief-key-hints")
        } else {
            ("today-brief-key-hints/escape", "today-key-hints")
        };
        crate::proof::visible_controls(rt, &[shown])
            .with_context(|| format!("Show the focused {active} footer"))?;
        ensure!(
            rt.find(hidden).is_none(),
            "Keep the other Today panel quiet"
        );
        screenshot(rt, &dir.join(format!("{key}-keyboard-heading.png")))?;
    }
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some("terminal") && item.focused),
        "Escape did not return focus from Brief to the Rex terminal",
    );
    step(rt);
    ensure!(
        crate::proof::heading_tone(rt, "Morning", false)
            && crate::proof::heading_tone(rt, triage, false)
            && rt.find("today-key-hints").is_none()
            && rt.find("today-brief-key-hints").is_none()
    );
    println!(
        "PASS the optional Ctrl-A prefix cycles Today panels and Esc restores the live terminal"
    );
    Ok(())
}

fn prove_workspace_cycle(rt: &mut Runtime<State>) -> Result<()> {
    use crate::command_ui::navigation::Layout;
    let mut cycle = app_chord('l');
    if cfg!(target_os = "macos") {
        cycle.mods.shift = true;
    } else {
        cycle.key = Key::PageDown;
    }
    let chosen = rt.state.snapshot.selected.clone();
    let selection = rt.state.selection_request;
    for (expected, name) in [
        (Layout::Review, "Review"),
        (Layout::Epic, "Epic"),
        (Layout::Command, "Command"),
        (Layout::Today, "Today"),
    ] {
        rt.key(cycle.clone());
        step(rt);
        ensure!(
            Layout::shown(&rt.state) == expected,
            "The Next workspace shortcut did not open {name} in toolbar order"
        );
        rt.repeat_key(cycle.clone());
        step(rt);
        ensure!(
            Layout::shown(&rt.state) == expected
                && rt.state.snapshot.selected == chosen
                && rt.state.selection_request == selection,
            "Holding Next workspace cycled again or reselected the live Rex terminal"
        );
    }
    tap(rt, "show-notifications")?;
    rt.key(cycle.clone());
    step(rt);
    ensure!(
        Layout::shown(&rt.state) == Layout::Today && rt.state.show_notifications,
        "Next workspace should respect the open Notifications dialog"
    );
    rt.key(Key::Escape.into());
    step(rt);

    let mut review = None;
    rt.update(|s, _| review = s.review.worker.take());
    rt.key(cycle.clone());
    step(rt);
    rt.update(|s, _| s.review.worker = review.take());
    ensure!(
        Layout::shown(&rt.state) == Layout::Epic,
        "Next workspace stopped at an unavailable Review workspace"
    );
    rt.key(cycle.clone());
    step(rt);
    rt.key(cycle);
    step(rt);
    ensure!(Layout::shown(&rt.state) == Layout::Today);
    rt.update(|_, tx| tx.focus_when_shown("show-today", true));
    step(rt);
    for (key, target) in [
        (Key::Right, "show-review"),
        (Key::Right, "show-epic"),
        (Key::Home, "today-command"),
        (Key::End, "show-epic"),
        (Key::Left, "show-review"),
    ] {
        rt.key(key.into());
        step(rt);
        ensure!(
            crate::proof::focused(rt, target) && Layout::shown(&rt.state) == Layout::Today,
            "Workspace arrows should move focus to {target} without switching layouts"
        );
    }
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        Layout::shown(&rt.state) == Layout::Review && rt.state.snapshot.selected == chosen,
        "Return on a focused workspace should switch views and keep the same live terminal"
    );
    return_on(rt, "show-today")?;
    tap(rt, "terminal")?;
    println!(
        "PASS Next workspace preserves the live tab, skips unavailable layouts, and respects modal focus"
    );
    Ok(())
}

fn prove_rail_width(rt: &mut Runtime<State>) -> Result<()> {
    use super::{DEFAULT_RAIL_WIDTH, rail_width};
    use crate::proof::drag_terminal;

    let expanded = DEFAULT_RAIL_WIDTH + 132;
    let (x, y) = rt
        .find("resize-today-rail")
        .context("Today resize handle")?;
    drag_terminal(rt, (x, y), (x + 132.0, y));
    wait(rt, |s| {
        s.command.today_rail_width() == expanded && rail_width(s) == f32::from(expanded)
    })?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| {
        s.command.today_rail_width() == expanded && rail_width(s) == 575.0
    })?;
    let [_, _, terminal_width, _] = rt
        .elements()
        .iter()
        .find(|entry| entry.key.as_deref() == Some("terminal"))
        .context("Today terminal should stay visible at the minimum window size")?
        .rect;
    ensure!(
        terminal_width > 390.0,
        "The reading rail displaced the terminal"
    );
    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| rail_width(s) == f32::from(expanded))?;
    rt.update(|_, tx| tx.focus("resize-today-rail", true));
    step(rt);
    rt.key(Key::Home.into());
    wait(rt, |s| rail_width(s) == f32::from(DEFAULT_RAIL_WIDTH))?;
    rt.key(Key::Right.into());
    wait(rt, |s| rail_width(s) == f32::from(DEFAULT_RAIL_WIDTH + 12))?;
    println!("PASS the Today reading pane resizes without losing terminal room or the saved width");
    Ok(())
}

fn prove_triage_height(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use super::triage_height;

    let selected = rt.state.snapshot.selected.clone();
    let original = triage_height(&rt.state);
    let grip = rt
        .find("resize-today-triage")
        .context("Brief and Triage divider")?;
    crate::proof::drag_terminal(rt, grip, (grip.0, grip.1 - 134.0));
    wait(rt, |s| triage_height(s) == original + 134.0)?;
    let saved = rt.state.command.today_triage_height();
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| triage_height(s) < original + 134.0)?;
    ensure!(
        rt.state.command.today_triage_height() == saved
            && rt.state.snapshot.selected == selected
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("today-brief") && node.rect[3] >= 120.0
            }),
        "A smaller window should clamp the displayed split while keeping the brief and live terminal",
    );
    screenshot(rt, &dir.join("today-triage-room.png"))?;
    rt.update(|_, tx| tx.focus_when_shown("today-triage", true));
    step(rt);
    rt.set_viewport((680.0, 360.0), 1.0);
    screenshot(rt, &dir.join("today-landscape-brief-and-triage.png"))?;
    let ([x, y, width, height], _) = rt.presented("today-triage").context("Landscape Triage")?;
    ensure!(
        x >= 300.0
            && width >= 300.0
            && y + height <= 360.5
            && crate::proof::focused(rt, "today-triage")
            && rt.state.command.today_triage_height() == saved
            && rt.state.snapshot.selected == selected,
        "Rotating to landscape should keep Triage focused inside the window and preserve the saved split"
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| node.focused
            && node
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("triage/"))),
        "The first action should stay reachable with the keyboard in landscape"
    );
    let focus = rt.elements().into_iter().find(|node| node.focused)
        .and_then(|node| node.key).context("Focused landscape triage action")?;
    for key in [
        focus.as_str(), "today-previous", "today-brief-actions",
        "today-history", if rt.find("today-toast-undo").is_some() { "today-toast-undo" } else { "today-undo" },
        "today-skim", "brief/did/0/ref/1",
    ] {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Today touch target {key}"))?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "Today control {key} should have a full touch target, got {bounds:?}"
        );
    }
    rt.set_keyboard_inset(180.0);
    step(rt);
    ensure!(
        crate::proof::focused(rt, &focus) && rt.find("today-brief").is_none(),
        "Shrinking Today for the keyboard should keep focus on the same triage action"
    );
    crate::proof::visible_controls(rt, &[&focus, "compact-today-triage", "compact-today-terminal"])?;
    screenshot(rt, &dir.join("today-landscape-triage-above-keyboard.png"))?;
    rt.set_keyboard_inset(0.0);
    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| triage_height(s) == original + 134.0)?;
    rt.update(|_, tx| tx.focus("resize-today-triage", true));
    step(rt);
    rt.key(Key::Home.into());
    wait(rt, |s| {
        triage_height(s) == original && s.command.today_triage_height().is_none()
    })?;
    rt.key(Key::Up.into());
    wait(rt, |s| triage_height(s) == original + 12.0)?;
    rt.key(Key::Home.into());
    wait(rt, |s| {
        triage_height(s) == original && s.command.today_triage_height().is_none()
    })?;
    println!(
        "PASS Today adjusts the Brief and Triage heights with drag and keyboard while preserving the live terminal"
    );
    Ok(())
}

fn prove_delayed_editor(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let gate = std::path::PathBuf::from(std::env::var("TODAY_EDITOR_GATE")?);
    let begin = |rt: &mut Runtime<State>| -> Result<()> {
        for signal in ["started", "released"] {
            if gate.join(signal).exists() {
                std::fs::remove_file(gate.join(signal))?;
            }
        }
        std::fs::write(gate.join("armed"), "")?;
        tap_brief_action(rt, "today-edit-brief")?;
        wait(rt, |_| gate.join("started").is_file()).context("HQ did not receive edit brief")
    };
    let target = |rt: &Runtime<State>, provider| -> Result<_> {
        Ok(rt
            .state
            .attention
            .agents
            .iter()
            .find(|agent| agent.provider == provider && agent.archived_at.is_none())
            .context("Live provider fixture")?
            .target
            .clone())
    };
    use collie::hq::Provider;
    let a = target(rt, Provider::Claude)?;
    let b = target(rt, Provider::Codex)?;
    for (first, next, provider) in [(a.clone(), b.clone(), "Codex"), (b, a, "Claude")] {
        rt.update(|s, tx| s.open_terminal(&first, tx));
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == first)
        })
        .with_context(|| format!("Opening the terminal before switching to {provider}"))?;
        begin(rt)?;
        rt.update(|s, tx| s.open_terminal(&next, tx));
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == next)
        })
        .with_context(|| format!("Switching to {provider} while the editor is opening"))?;
        let during = format!("INPUT_DURING_EDITOR_OPEN_{provider}");
        command(rt, &during)?;
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == next && frame.contents().replace('\n', "").contains(&during)
            })
        })
        .with_context(|| format!("{provider} did not echo input while the editor was opening"))?;
        std::fs::write(gate.join("released"), "")?;
        wait(rt, |s| s.today.editing.is_none())
            .with_context(|| format!("The edit request did not finish while using {provider}"))?;
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(&next)
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
            "The delayed Today editor took input focus away from the terminal the user was typing in"
        );
        let after = format!("INPUT_AFTER_EDITOR_OPEN_{provider}");
        command(rt, &after)?;
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == next && frame.contents().replace('\n', "").contains(&after)
            })
        })
        .with_context(|| format!("{provider} did not echo input after the editor opened"))?;
    }
    screenshot(rt, &dir.join("today-delayed-editor-preserves-terminal.png"))?;
    println!("PASS delayed Today editor keeps input in the selected Claude or Codex terminal");
    let selected = rt.state.snapshot.selected.clone();
    let earlier = rt.state.today.adjacent(false).context("Earlier brief")?;
    for return_to_today in [false, true] {
        begin(rt)?;
        tap(rt, "today-previous")?;
        wait(rt, |s| {
            !s.today.pending
                && s.today.editing.is_some()
                && s.today
                    .snapshot
                    .as_ref()
                    .is_some_and(|day| day.day == earlier)
        })
        .context("Reading an earlier date was blocked by an unrelated editor launch")?;
        let current = |s: &State| {
            !s.today.pending
                && s.today
                    .snapshot
                    .as_ref()
                    .is_some_and(|day| day.day == day.today)
        };
        if return_to_today {
            tap(rt, "today-current")?;
            wait(rt, |s| current(s) && s.today.editing.is_some())
                .context("Returning to the current brief was blocked by an editor launch")?;
        }
        std::fs::write(gate.join("released"), "")?;
        wait(rt, |s| s.today.editing.is_none())?;
        ensure!(
            rt.state.snapshot.selected == selected && current(&rt.state) == return_to_today,
            "A delayed editor changed focus after the user browsed other brief dates"
        );
        if !return_to_today {
            tap(rt, "today-current")?;
            wait(rt, current)?;
        }
    }
    println!(
        "PASS Today can browse dates during an editor launch and keeps its terminal after a date round trip"
    );
    Ok(())
}

fn prove_editors(rt: &mut Runtime<State>, dir: &Path, item: &str) -> Result<()> {
    let main = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Live notes terminal")?;
    let today = rt.state.today.snapshot.as_ref().context("Today snapshot")?;
    let items = &today.triage.as_ref().context("Triage fixture")?.items;
    let index = items
        .iter()
        .position(|entry| entry.id == item)
        .context("Inbox item")?;
    let (peer, direction) = if let Some(peer) = items.get(index + 1) {
        (peer, Key::Up)
    } else {
        (
            &items[index.checked_sub(1).context("Second inbox item")?],
            Key::Down,
        )
    };
    let line = peer.line.context("Other inbox line")?;
    let peer = format!("triage/{}", peer.id);
    ensure!(today.notes_editor);
    scroll_tap(rt, &format!("triage/{item}"))?;
    scroll_tap(rt, &format!("triage/{item}/inbox-line"))?;
    wait(rt, |s| {
        s.today
            .source
            .as_ref()
            .is_some_and(|source| matches!(source.result, Some(Ok(_))))
    })?;
    ensure!(
        rt.find("today-source-edit").is_some(),
        "The source preview lost its editor action"
    );
    tap(rt, "today-source-back")?;
    let is_focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    };
    scroll_tap(rt, &peer)?;
    ensure!(
        is_focused(rt, &peer),
        "The pointer should focus the other inbox item"
    );
    rt.key(direction.into());
    step(rt);
    ensure!(
        rt.state.today.selected.as_deref() == Some(item)
            && is_focused(rt, &format!("triage/{item}")),
        "Moving from a clicked item should focus the new selected row before Return"
    );
    tab_to(rt, &peer)?;
    ensure!(
        rt.state.today.selected.as_deref() == Some(item),
        "Tab should reach the other row while keeping the reading expansion"
    );
    rt.key(Key::Enter.into());
    let line_mark = format!("TODAY_EDITOR {line}");
    wait(rt, |s| {
        s.today.open
            && s.today.source.is_none()
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                let screen = frame.contents();
                frame.target != main
                    && frame.target.session == main.session
                    && screen.contains(&line_mark)
                    && screen.contains("inbox.md")
            })
    })
    .context("Opening the exact inbox line in the live notes split")?;
    ensure!(
        crate::ui::terminal_for(&rt.state, &main).is_some(),
        "Editing replaced the original notes terminal"
    );
    screenshot(rt, &dir.join("today-edit-inbox-terminal.png"))?;

    tap(rt, "today-previous")?;
    wait(rt, |s| {
        brief_ready(s, Format::Missing)
            && s.today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.brief.as_ref())
                .is_some_and(|brief| brief.issue.is_some())
    })
    .context("Selecting the broken JSON brief without a Markdown fallback")?;
    tap(rt, "today-brief-actions")?;
    ensure!(
        rt.find("today-edit-brief").is_some()
            && rt.find("today-copy").is_none()
            && !rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("No brief for this day.")),
        "A malformed brief should show its read error and offer Edit"
    );
    rt.key(Key::Escape.into());
    step(rt);
    screenshot(rt, &dir.join("today-broken-json-brief.png"))?;
    let day = rt
        .state
        .today
        .snapshot
        .as_ref()
        .context("Malformed brief")?
        .day
        .clone();
    let previous_editor = rt.state.snapshot.selected.clone();
    rt.update(|_, tx| tx.focus("today-brief", false));
    step(rt);
    rt.key(Key::Text("e".into()).into());
    let expected = format!("{day}.json");
    wait(rt, |s| {
        s.today.open
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                let screen = frame.contents();
                Some(&frame.target) != previous_editor.as_ref()
                    && frame.target.session == main.session
                    && screen.contains("TODAY_EDITOR 1")
                    && screen.contains(&expected)
            })
    })
    .context("The Brief editor needs to open the original invalid JSON document")?;
    wait(rt, |s| s.snapshot.interactive).context("The notes editor did not accept input")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("terminal") && node.focused),
        "Opening the editor should focus it for immediate typing"
    );
    rt.paste("EDITOR_LIVE");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().replace('\n', "").contains("EDITOR_LIVE"))
    })
    .context("Typing into the selected notes editor")?;
    screenshot(rt, &dir.join("today-edit-brief-terminal.png"))?;
    println!(
        "PASS Today follows pointer and arrow selection into the exact inbox editor, and E opens the broken JSON brief without Markdown"
    );
    Ok(())
}

fn prove_inbox_commits(rt: &mut Runtime<State>, dir: &Path, item: &str) -> Result<()> {
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Live Today terminal")?;
    let wrote = |s: &State, action: &str| {
        !s.today.pending
            && s.today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.inbox_receipt.as_ref())
                .is_some_and(|receipt| receipt.action == action && receipt.commit.len() >= 40)
    };
    scroll_tap(rt, &format!("triage/{item}"))?;
    let done = format!("triage/{item}/done");
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(done.as_str())
                && node.label.as_deref() == Some("Done & commit")
        }),
        "The inbox action did not disclose the Git write",
    );
    if let Some(hook) = std::env::var_os("COLLIE_TODAY_INBOX_HOOK") {
        scroll_tap(rt, &done)?;
        let reason = "Review the inbox wording before saving";
        wait(rt, |s| {
            s.today
                .decision_error
                .as_ref()
                .is_some_and(|error| error.contains(reason))
                && !s.today.pending
        })
        .context("Today should report the Git hook's actual reason")?;
        ensure!(
            triage_count(&rt.state, 0)
                && rt
                    .state
                    .today
                    .visible_items()
                    .iter()
                    .any(|row| row.id == item)
                && rt.state.snapshot.selected.as_ref() == Some(&target),
            "A rejected commit changed triage or its live terminal"
        );
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.text.as_ref().is_some_and(|text| text.contains(reason))),
            "Git's rejection reason must be shown in Today"
        );
        screenshot(rt, &dir.join("today-inbox-hook-rejected.png"))?;
        let issue = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|node| node.text.as_ref().is_some_and(|text| text.contains(reason)))
        };
        let rendered = issue(rt).context("The rejected action needs a visible explanation")?;
        ensure!(
            rendered.key.as_deref() == Some("today-triage-error") && rendered.visible[3] >= 10.0,
            "The Git rejection belongs below Triage, beside the action that failed"
        );
        crate::proof::laptop_scale(rt, true);
        step(rt);
        ensure!(
            issue(rt).is_some_and(|node| node.visible[3] >= 24.0),
            "Two lines of the rejection should be visible at laptop scale"
        );
        let nodes = rt.elements();
        let hints = nodes
            .iter()
            .find(|node| node.key.as_deref() == Some("today-key-hints"))
            .context("Triage key hints at laptop scale")?;
        let skim = nodes
            .iter()
            .find(|node| node.key.as_deref() == Some("today-skim"))
            .context("Skim control at laptop scale")?;
        let escape = nodes
            .iter()
            .find(|node| node.key.as_deref() == Some("today-key-hints/escape"))
            .context("Escape hint at laptop scale")?;
        ensure!(
            drawn_triage_hints(rt)? >= 3
                && escape.text.as_deref() == Some("Esc")
                && hints.visible[2] + 0.5 >= hints.rect[2]
                && escape.visible[2] + 0.5 >= escape.rect[2]
                && escape.rect[0] + escape.rect[2] <= skim.rect[0]
                && (hints.rect[1] + hints.rect[3] / 2.0 - skim.rect[1] - skim.rect[3] / 2.0).abs()
                    < 2.0,
            "The Edit and snooze hints should fit beside Skim at laptop scale"
        );
        screenshot(rt, &dir.join("today-inbox-hook-error-125.png"))?;
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport((1360.0, 840.0), 1.0);
        step(rt);
        std::fs::remove_file(hook)?;
        println!(
            "PASS Today shows the configured hook's rejection and retains the same item for retry"
        );
    }
    let gate = std::path::PathBuf::from(
        std::env::var_os("TODAY_INBOX_WRITE_GATE").context("Inbox write fixture")?,
    );
    std::fs::write(&gate, "")?;
    rt.update(|_, tx| tx.scroll_into_view_in("today-triage-scroll", &done));
    step(rt);
    crate::proof::return_on(rt, &done)?;
    ensure!(
        rt.state.today.pending
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some(&format!("triage/{item}/saving"))
                    && node.role == "status"
                    && node.opacity > 0.99
            })
            && crate::proof::focused(rt, &done),
        "The exact inbox item should show readable Saving status and keep focus while Git writes",
    );
    screenshot(rt, &dir.join("today-inbox-saving.png"))?;
    std::fs::remove_file(gate)?;
    wait(rt, |s| wrote(s, "done_git")).context("Committed Done action")?;
    ensure!(rt.find("today-inbox-commit").is_some());
    ensure!(
        rt.find("today-triage-error").is_none(),
        "A successful retry kept the old rejection"
    );
    screenshot(rt, &dir.join("today-inbox-done-commit.png"))?;
    tap(rt, "today-command")?;
    ensure!(
        rt.find("today-toast-undo").is_some(),
        "Leaving Today removed the inbox Undo offer"
    );
    screenshot(rt, &dir.join("command-inbox-undo.png"))?;
    let reader = rt.state.today.worker.take().context("Today reader")?;
    rt.update(|s, _| s.today.replace_worker(None));
    step(rt);
    ensure!(
        rt.find("today-toast-undo").is_some(),
        "Losing HQ removed the inbox Undo offer before its deadline",
    );
    tap(rt, "today-toast-undo")?;
    ensure!(
        wrote(&rt.state, "done_git"),
        "Undo ran while the Today connection was unavailable"
    );
    rt.update(move |s, _| s.today.replace_worker(Some(reader)));
    step(rt);
    tap(rt, "today-toast-undo")?;
    wait(rt, |s| {
        wrote(s, "undo")
            && !s.today.open
            && s.today.selected.as_deref() == Some(item)
            && s.snapshot.selected.as_ref() == Some(&target)
    })
    .context(
        "Undoing the exact inbox commit in Command after reconnecting without moving its terminal",
    )?;
    ensure!(
        rt.find("today-toast-undo").is_none(),
        "Undo remained available after consumption"
    );
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json))?;

    let brief = rt
        .state
        .today
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.triage.as_ref())
        .and_then(|triage| triage.brief.first())
        .context("Brief item for Keep")?
        .id
        .clone();
    scroll_tap(rt, &format!("triage/{brief}"))?;
    ensure!(
        rt.find(&format!("triage/{brief}/keep")).is_some(),
        "Keep control missing"
    );
    let mut keep = rune::KeyEvent::from(Key::Text("k".into()));
    keep.mods.shift = true;
    rt.key(keep);
    wait(rt, |s| wrote(s, "keep")).context("Shift-K committed the selected item")?;
    screenshot(rt, &dir.join("today-inbox-kept-commit.png"))?;
    tap(rt, "today-undo")?;
    wait(rt, |s| {
        wrote(s, "undo") && s.today.selected.as_deref() == Some(&brief)
    })?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&target),
        "Editing the notes replaced the live terminal"
    );
    tap(rt, "terminal")?;
    rt.paste("TODAY_INBOX_COMMITS_KEEP_TERMINAL");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == target
                && frame
                    .contents()
                    .contains("TODAY_INBOX_COMMITS_KEEP_TERMINAL")
        })
    })?;
    println!(
        "PASS Today commits Done and Shift-K, and its exact Undo works from Command with the same live terminal"
    );
    Ok(())
}

fn prove_brief_rewrite(rt: &mut Runtime<State>, dir: &Path, path: &Path) -> Result<()> {
    rt.key(Key::Right.into());
    step(rt);
    ensure!(crate::proof::focused(rt, "brief/did/0/ref/0"));
    crate::proof::visible_controls(rt, &["brief/did/0/ref/0"])?;
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.open)
        .context("Opening the historical reference before a brief rewrite")?;
    let mut doc: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let publish = |doc: &serde_json::Value| -> Result<()> {
        let replacement = path.with_extension("next-fixture.json");
        std::fs::write(&replacement, serde_json::to_vec(doc)?)?;
        std::fs::rename(replacement, path)?;
        Ok(())
    };
    let did = doc["did"]
        .as_array_mut()
        .context("The test Brief's Did rows")?;
    did.insert(0, serde_json::json!({
        "title": "An unrelated review was added above the original",
        "text": "This PR is different.",
        "refs": [{"kind": "pr", "label": "Different pull request", "repo": "Fixture/Today", "number": 73}],
    }));
    publish(&doc)?;
    tap(rt, "review-back-to-today")?;
    wait(rt, |s| {
        brief_ready(s, Format::Json)
            && s.today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.brief.as_ref())
                .is_some_and(|brief| brief.did.len() == 2)
    })
    .context("Loading the brief with the relocated reference")?;
    const MOVED: &str = "brief/did/1/ref/0";
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.focused && node.key.as_deref() == Some(MOVED) }),
        "Regenerating the brief lost focus on the original PR after it moved"
    );
    crate::proof::visible_controls(rt, &[MOVED])?;
    screenshot(rt, &dir.join("today-keeps-moved-brief-reference-125.png"))?;
    println!(
        "PASS a rewritten Brief keeps the same focused PR even when another link takes its old position"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.open).context("Reopening the relocated reference")?;
    let moved = doc["did"]
        .as_array_mut()
        .context("Rewritten Brief rows")?
        .remove(1);
    let mut duplicate = moved.clone();
    duplicate["title"] = "Another row cites the same PR".into();
    doc["outlook"]["next"] = serde_json::json!([moved, duplicate]);
    publish(&doc)?;
    tap(rt, "review-back-to-today")?;
    wait(rt, |s| {
        brief_ready(s, Format::Json)
            && s.today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.brief.as_ref())
                .is_some_and(|brief| brief.next.len() == 2)
    })
    .context("Loading the brief with two matching references")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("today-brief")),
        "An ambiguous duplicate reference should leave focus at the Brief panel"
    );
    println!("PASS a duplicated reference returns focus to Brief without choosing between rows");
    Ok(())
}

fn prove_review_return(rt: &mut Runtime<State>, dir: &Path, date: &str) -> Result<()> {
    wait(rt, |s| {
        s.snapshot.frame.is_some() && s.today.worker.is_some() && s.review.worker.is_some()
    })?;
    let terminal = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Initial Rex terminal")?;
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json))?;
    let viewport = rt.window_viewport();
    rt.set_touch_controls(true);
    rt.set_viewport((880.0, 680.0), 1.0);
    screenshot(rt, &dir.join("today-unfolded-touch.png"))?;
    for key in ["today-previous", "today-brief-actions"] {
        let (bounds, _) = rt.presented(key).context("Unfolded Brief action")?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target: {bounds:?}"
        );
    }
    let elements = rt.elements();
    let shell = elements
        .iter()
        .find(|item| {
            item.key.as_deref().is_some_and(|key| {
                key.starts_with("terminal-window/") || key.starts_with("terminal-tab/")
            }) && item.visible[3] > 0.0
        })
        .context("Unfolded terminal tab")?;
    ensure!(
        shell.visible[3] >= 44.0,
        "An unfolded terminal tab needs a full touch target: {:?}",
        shell.visible
    );
    let (new_terminal, _) = rt.presented("new-terminal").context("Unfolded new-terminal control")?;
    ensure!(new_terminal[2] >= 44.0 && new_terminal[3] >= 44.0);
    let item = rt.state.today.triage()
        .and_then(|triage| triage.items.first().or_else(|| triage.brief.first()))
        .context("Fixture Triage item")?;
    let (bounds, _) = rt.presented(&format!("triage/{}", item.id)).context("Unfolded Triage row")?;
    ensure!(bounds[3] >= 44.0, "Triage needs a full touch target after unfolding: {bounds:?}");
    let (x, y) = rt.find("today-brief-actions").context("Touch Brief actions")?;
    rt.touch(62, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(62, rune::TouchPhase::Ended, x, y, 0.05);
    step(rt);
    for key in ["today-refresh", "today-copy"] {
        let (bounds, _) = rt.presented(key).context("Unfolded Brief menu action")?;
        ensure!(bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
    }
    crate::proof::android_back(rt);
    ensure!(rt.state.today.open && rt.find("today-brief-actions-menu").is_none());
    rt.set_touch_controls(false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    tap(rt, "today-previous")?;
    wait(rt, |s| brief_ready(s, Format::Markdown))?;
    tap(rt, "today-previous")?;
    wait(rt, |s| {
        brief_ready(s, Format::Json)
            && s.today
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.day == date)
    })?;

    const REFERENCE: &str = "brief/did/0/ref/0";
    let focused = |rt: &Runtime<State>, key| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    };
    crate::proof::laptop_scale(rt, true);
    rt.update(|_, tx| tx.focus_when_shown(REFERENCE, true));
    step(rt);
    ensure!(
        focused(rt, REFERENCE),
        "Historical PR reference should be focused"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        !s.today.open && s.review.open && s.review_agent_route().is_some()
    })
    .context("The historical PR must open Review with its linked agent")?;
    crate::proof::visible_controls(rt, &["review-back-to-today"])?;
    screenshot(rt, &dir.join("review-back-to-today-125.png"))?;
    crate::proof::return_on(rt, "review-back-to-today")?;
    wait(rt, |s| {
        brief_ready(s, Format::Json)
            && s.today
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.day == date)
    })
    .context("Return on Back to Today should reopen the historical brief")?;
    ensure!(
        focused(rt, REFERENCE) && rt.state.snapshot.selected.as_ref() == Some(&terminal),
        "Back to Today should restore the exact historical reference and Command terminal"
    );
    crate::proof::visible_controls(rt, &[REFERENCE])?;
    screenshot(rt, &dir.join("today-back-to-historical-brief-125.png"))?;

    tap(rt, REFERENCE)?;
    wait(rt, |s| s.review.open)?;
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json))?;
    ensure!(
        focused(rt, REFERENCE),
        "Choosing Today should also restore the reference that opened Review"
    );

    tap(rt, REFERENCE)?;
    wait(rt, |s| s.review.open)?;
    tap(rt, "review-back")?;
    wait(rt, |s| {
        !s.review.open && !s.today.open && s.snapshot.selected.as_ref() == Some(&terminal)
    })?;
    tap(rt, "show-review")?;
    ensure!(
        rt.find("review-back-to-today").is_none(),
        "A separate Review visit should not inherit the previous brief"
    );
    println!(
        "PASS Today returns from Review to the exact older brief reference without changing the live terminal"
    );

    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json)).context("Reopen the historical brief")?;
    if let Some(path) = std::env::var_os("COLLIE_TODAY_REWRITE_FILE") {
        prove_brief_rewrite(rt, dir, Path::new(&path))?;
    }
    tap(rt, "today-current")?;
    wait(rt, |s| {
        brief_ready(s, Format::Json)
            && s.today
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.day == snapshot.today)
    })
    .context("Return to the current brief before opening Triage")?;
    let item = rt
        .state
        .today
        .triage()
        .and_then(|triage| {
            triage
                .brief
                .iter()
                .find(|item| item.title == "Resolve the brief follow-up")
        })
        .context("Today's action item")?
        .id
        .clone();
    scroll_tap(rt, &format!("triage/{item}"))?;
    let triage_link = format!("triage/{item}/ref/0");
    rt.update(|_, tx| {
        tx.scroll_into_view_in("today-triage-scroll", &triage_link);
        tx.focus_when_shown(&triage_link, true);
    });
    step(rt);
    ensure!(
        focused(rt, &triage_link),
        "Enter should reach the linked Triage PR"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.open && s.review_agent_route().is_some())
        .context("Open Review from the Triage PR")?;
    tap(rt, "review-back-to-today")?;
    wait(rt, |s| brief_ready(s, Format::Json)).context("Return directly to Triage")?;
    ensure!(
        focused(rt, &triage_link),
        "Review should return to the exact Triage reference"
    );
    println!("PASS Return opens the focused Triage PR and restores its exact row and reference");

    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.open && s.review_agent_route().is_some())
        .context("Reopen Review before detouring to Epic")?;
    let agent = rt
        .state
        .review_agent_route()
        .context("Linked Triage review agent")?
        .target
        .clone();
    tap(rt, "show-epic")?;
    wait(rt, |s| s.epic.open).context("Open Epic from Review")?;
    rt.key(Key::Escape.into());
    wait(rt, |s| {
        s.review.open
            && s.review_agent_route()
                .is_some_and(|route| route.target == agent)
    })
    .context("Restore Review and its linked agent after Epic")?;
    ensure!(
        rt.find("review-back-to-today").is_some(),
        "A detour to Epic removed the original Triage return link"
    );
    rt.key(app_chord('y'));
    wait(rt, |s| brief_ready(s, Format::Json))?;
    ensure!(focused(rt, &triage_link) && rt.state.snapshot.selected.as_ref() == Some(&terminal));
    crate::proof::visible_controls(
        rt,
        &[&triage_link, "today-history", "today-undo", "today-skim"],
    )?;
    let nodes = rt.elements();
    let hints = nodes
        .iter()
        .find(|node| node.key.as_deref() == Some("today-key-hints"))
        .context("Triage keyboard shortcuts")?;
    let escape = nodes
        .iter()
        .find(|node| node.key.as_deref() == Some("today-key-hints/escape"))
        .context("Escape hint in the Triage footer")?;
    let history = nodes
        .iter()
        .find(|node| node.key.as_deref() == Some("today-history"))
        .context("Recent actions in the Triage footer")?;
    let first_hint = nodes
        .iter()
        .find(|node| node.key.as_deref() == Some("today-key-hints/0"))
        .context("Triage should show whole shortcuts at compact widths")?;
    ensure!(
        drawn_triage_hints(rt)? == 2
            && first_hint.visible[2] >= first_hint.rect[2] - 0.5
            && first_hint.visible[3] >= first_hint.rect[3] - 0.5
            && escape.text.as_deref() == Some("Esc")
            && escape.visible[2] + 0.5 >= escape.rect[2]
            && escape.rect[0] + escape.rect[2] <= history.rect[0]
            && (hints.rect[1] + hints.rect[3] / 2.0 - history.rect[1] - history.rect[3] / 2.0)
                .abs()
                < 2.0
            && hints.visible[2] + 0.5 >= hints.rect[2],
        "Triage shortcuts should remain readable alongside history, Undo, and Skim"
    );
    screenshot(rt, &dir.join("today-back-to-triage-125.png"))?;
    println!("PASS Today restores the exact Triage reference after a Review and Epic visit");
    Ok(())
}

pub(crate) fn run(rt: &mut Runtime<State>, dir: &Path, item: &str) -> Result<()> {
    if item == "phone" {
        return prove_phone(rt, dir);
    }
    if let Some(date) = item.strip_prefix("review-return:") {
        return prove_review_return(rt, dir, date);
    }
    if let Some(date) = item.strip_prefix("copy:") {
        return prove_copy(rt, date);
    }
    if let Some(more) = item.strip_prefix("complete:") {
        let more: usize = more.parse().context("Completed Today backlog count")?;
        tap(rt, "show-today")?;
        wait(rt, |s| {
            s.today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.triage.as_ref())
                .is_some_and(|triage| {
                    triage.items.is_empty()
                        && triage.brief.is_empty()
                        && triage.had_items
                        && triage.more == more
                })
        })?;
        crate::proof::laptop_scale(rt, true);
        let remainder = if more == 1 {
            "item remains"
        } else {
            "items remain"
        };
        let message = format!("Today's list is complete. {more} {remainder} in the inbox.");
        screenshot(rt, &dir.join("today-finished-inbox-backlog-125.png"))?;
        ensure!(
            rt.elements().iter().any(|node| {
                node.text.as_deref() == Some(&message) && node.visible[3] >= node.rect[3] - 1.0
            }),
            "The completed list should explain where the additional inbox items remain"
        );
        ensure!(
            rt.elements().iter().all(|node| {
                node.text.as_deref() != Some("0 to look at")
                    && node.text.as_deref() != Some("New afternoon work")
            }),
            "Afternoon arrivals should leave a single completion message for today's fixed list"
        );
        println!("PASS Today keeps its completed list separate from later inbox arrivals");
        return Ok(());
    }
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && s.attention.agents.len() == 2
            && s.attention
                .today_counts
                .as_ref()
                .is_some_and(|counts| counts.slice >= 7)
    })?;
    let pending = rt.state.attention.today_counts.as_ref().unwrap().slice;
    let badge = |rt: &Runtime<State>, pending: u32| {
        let pending = pending.to_string();
        rt.elements().iter().any(|entry| {
            entry.key.as_deref() == Some("today-remaining-count")
                && entry.text.as_deref() == Some(&pending)
                && entry.visible[2] >= 5.0
        })
    };
    ensure!(
        badge(rt, pending),
        "Command missed the cached Today count before opening Today"
    );
    let editor_case = std::env::var("COLLIE_TODAY_EDITOR_PROOF").ok();
    screenshot(rt, &dir.join("command-today-count.png"))?;
    let selected = rt.state.snapshot.selected.clone();
    tap(rt, "terminal-actions")?;
    ensure!(rt.find("terminal-action-strip").is_some());
    tap(rt, "show-today")?;
    ensure!(
        rt.state.today.open
            && rt.state.snapshot.selected == selected
            && rt.find("terminal-action-strip").is_none(),
        "Today should retain the selected terminal without carrying over Command's menu"
    );
    for workspace in ["show-review", "show-epic"] {
        tap(rt, "terminal-actions")?;
        ensure!(rt.find("terminal-action-strip").is_some());
        tap(rt, workspace)?;
        tap(rt, "show-today")?;
        ensure!(
            rt.state.today.open
                && rt.state.snapshot.selected == selected
                && rt.find("terminal-action-strip").is_none(),
            "Returning from {workspace} should restore the terminal and leave Actions closed"
        );
    }
    if editor_case.as_deref() == Some("missing") {
        wait(rt, |s| {
            brief_ready(s, Format::Missing)
                && s.today.snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot.notes_editor
                        && snapshot
                            .brief
                            .as_ref()
                            .is_some_and(|brief| brief.issue.is_none())
                })
        })?;
        let previous = rt.state.snapshot.selected.clone();
        tap(rt, "today-brief-actions")?;
        ensure!(
            rt.find("today-edit-brief").is_none(),
            "An absent brief should not offer an editor"
        );
        rt.key(Key::Escape.into());
        step(rt);
        rt.key(Key::Text("e".into()).into());
        step(rt);
        ensure!(
            rt.state.today.editing.is_none() && rt.state.snapshot.selected == previous,
            "An absent brief should ignore E and preserve the selected terminal"
        );
        println!("PASS Today leaves the current terminal alone when no brief document exists");
        return Ok(());
    }
    wait(rt, |s| brief_ready(s, Format::Json)).context("Loading current Today brief")?;
    // The tab keeps its count while Today is open, so selecting it doesn't resize the
    // tab and move the ones after it.
    ensure!(
        rt.find("today-remaining-count").is_some(),
        "Today's tab dropped its triage count while selected"
    );
    if let Some(more) = rt
        .state
        .today
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.triage.as_ref())
        .map(|triage| triage.more)
        .filter(|&more| more > 0)
    {
        let caption = format!("{more} more in inbox");
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.text.as_deref() == Some(&caption)),
            "The triage header should identify where items outside today's list remain"
        );
    }
    if editor_case.as_deref() == Some("focus") {
        return prove_delayed_editor(rt, dir);
    }
    if editor_case.is_some() {
        return prove_editors(rt, dir, item);
    }
    if std::env::var_os("COLLIE_TODAY_INBOX_COMMIT_PROOF").is_some() {
        return prove_inbox_commits(rt, dir, item);
    }
    let now = rt
        .state
        .today
        .snapshot
        .as_ref()
        .context("Current Today snapshot missing")?;
    ensure!(
        now.today == now.day && now.days.len() == 3,
        "Wrong set of available brief days"
    );
    let days = now.days.clone();
    ensure!(
        rt.elements().iter().any(|node| {
            node.text.as_deref()
                == Some("2. The agent left terminal notes with cache key and test results.")
        }),
        "Brief prose should render inline Markdown without showing its delimiters"
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap_brief_action(rt, "today-copy")?;
    ensure!(
        clipboard
            .text()
            .is_some_and(|text| text.contains("Finished a cache pass")
                && text.contains("Continue checking")
                && text.contains(
                    "2. The agent left **terminal notes** with `cache key` and *test results*"
                )),
        "Copy brief omitted content"
    );
    ensure!(
        clipboard.text().is_some_and(
            |text| text.starts_with("# Standup, ") && text.contains("(chat: Codex notes")
        ),
        "Copy as Markdown did not preserve the heading and citations"
    );
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|entry| entry.focused && entry.key.as_deref() == Some(key))
    };
    let selected = rt.state.snapshot.selected.clone();
    for key in ["terminal", "today-triage", "today-brief"] {
        rt.key(app_chord('\\'));
        step(rt);
        ensure!(focused(rt, key), "Today focus cycle did not reach {key}");
        ensure!(
            rt.state.snapshot.selected == selected,
            "Today focus switched Rex terminals"
        );
    }
    println!("PASS Today cycles Brief, Triage, and its live Rex terminal with one shortcut");
    rt.update(|_, tx| tx.focus("today-brief", false));
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt, "brief/did/0"),
        "Down did not focus the first work row"
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt, "brief/meeting/0"),
        "Moving down skipped the first meeting"
    );
    let (_, earlier) = rt
        .find("brief/meeting/0")
        .context("Earlier meeting missing")?;
    let (_, now_y) = rt.find("brief-now").context("Current time line missing")?;
    let (_, upcoming) = rt
        .find("brief/meeting/1")
        .context("Upcoming meeting missing")?;
    ensure!(
        earlier < now_y && now_y < upcoming,
        "Current time line is not between past and future meetings"
    );
    screenshot(rt, &dir.join("today-timeline-focus.png"))?;
    rt.key(Key::Home.into());
    step(rt);
    ensure!(
        focused(rt, "brief/did/0"),
        "Home did not return to the start of the brief"
    );
    rt.key(Key::Text("c".into()).into());
    step(rt);
    ensure!(
        clipboard
            .text()
            .is_some_and(|text| text.contains("Upcoming meeting")),
        "Copy from a focused row did not include the complete brief"
    );
    rt.key(crate::proof::palette_chord());
    step(rt);
    rt.paste("copy brief");
    step(rt);
    tap(rt, "palette-command/today-copy")?;
    step(rt);
    ensure!(
        clipboard
            .text()
            .is_some_and(|text| text.contains("Upcoming meeting")),
        "The palette should copy the displayed brief"
    );
    screenshot(rt, &dir.join("today-current.png"))?;
    crate::proof::return_on(rt, "today-brief-actions")?;
    ensure!(
        focused(rt, "today-refresh") && rt.find("today-brief-actions-menu").is_some(),
        "Return should open Brief actions with Refresh focused"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(focused(rt, "today-brief-actions"));
    crate::proof::prove_notifications_from_menu(
        rt,
        "today-brief-actions",
        "today-copy",
        "today-brief-actions-menu",
    )?;
    let header_controls = [
        "today-brief-date",
        "today-brief-generated",
        "today-previous",
        "today-brief-actions",
    ];
    crate::proof::visible_controls(rt, &header_controls)?;
    let header_centers: Vec<_> = rt
        .elements()
        .iter()
        .filter(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| header_controls.contains(&key))
        })
        .map(|node| node.rect[1] + node.rect[3] / 2.0)
        .collect();
    ensure!(
        header_centers.len() == header_controls.len()
            && header_centers
                .iter()
                .all(|y| (y - header_centers[0]).abs() <= 1.0),
        "Brief navigation and document actions should share the desktop toolbar"
    );
    ensure!(rt.find("today-copy").is_none() && rt.find("today-edit-brief").is_none());
    if std::env::var_os("COLLIE_LAPTOP_SCALE_PROOF").is_some() {
        let viewport = rt.window_viewport();
        crate::proof::laptop_scale(rt, true);
        screenshot(rt, &dir.join("today-laptop-125.png"))?;
        crate::proof::visible_controls(rt, &["today-brief-key-hints/escape"])?;
        ensure!(
            rt.find("today-key-hints").is_none(),
            "On a laptop, Brief should own the hints while the other panel keeps its items"
        );
        rt.update(|_, tx| tx.focus("today-triage", true));
        step(rt);
        step(rt);
        crate::proof::visible_controls(
            rt,
            &[
                "today-brief-date",
                "today-brief-generated",
                "today-previous",
                "today-brief-actions",
                "today-skim",
            ],
        )?;
        let elements = rt.elements();
        let center = |key: &str| {
            elements
                .iter()
                .find(|node| node.key.as_deref() == Some(key))
                .map(|node| node.rect[1] + node.rect[3] / 2.0)
        };
        let actions = center("today-brief-actions").context("Brief actions")?;
        ensure!(
            [
                "today-brief-date",
                "today-brief-generated",
                "today-previous",
            ]
            .into_iter()
            .all(|key| center(key).is_some_and(|y| (y - actions).abs() <= 1.0)),
            "The Brief date, generation time, navigation, and actions should share one line at laptop scale"
        );
        let aligned = center("today-skim")
            .zip(center("today-key-hints"))
            .is_some_and(|(skim, hints)| (skim - hints).abs() <= 1.0);
        let complete_rows = elements
            .iter()
            .filter(|node| {
                node.key
                    .as_deref()
                    .and_then(|key| key.strip_prefix("triage/"))
                    .is_some_and(|id| !id.contains('/'))
                    && node.rect[3] > 20.0
                    && node.visible[3] + 0.5 >= node.rect[3]
            })
            .count();
        ensure!(
            aligned && complete_rows >= 4,
            "Triage should combine its controls into one line and keep at least four complete items visible, found {complete_rows}"
        );
        let height = rt.state.command.today_triage_height();
        rt.update(|s, tx| {
            crate::command_ui::CommandView::save_today_triage_height(s, Some(295));
            tx.focus("today-brief", true);
        });
        step(rt);
        rt.key(Key::End.into());
        step(rt);
        for _ in 0..2 {
            rt.key(Key::Up.into());
            step(rt);
        }
        ensure!(
            focused(rt, "brief/meeting/1"),
            "Focus the upcoming meeting from below"
        );
        crate::proof::visible_controls(rt, &["brief-now", "brief/meeting/1"]).context(
            "Today's current-time marker should come into view with the upcoming meeting",
        )?;
        screenshot(rt, &dir.join("today-upcoming-meeting-focus-125.png"))?;
        rt.key(Key::Up.into());
        step(rt);
        ensure!(focused(rt, "brief/meeting/0"));
        ensure!(
            rt.elements().iter().any(|node| {
                node.text.as_deref() == Some("Meetings") && node.visible[3] >= node.rect[3] - 0.5
            }),
            "The first meeting should reveal its section heading"
        );
        rt.update(|s, _| crate::command_ui::CommandView::save_today_triage_height(s, height));
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport(viewport, 1.0);
        step(rt);
    }
    rt.key(Key::Text("p".to_owned()).into());
    wait(rt, |s| {
        brief_ready(s, Format::Markdown)
            && s.today.snapshot.as_ref().is_some_and(|d| d.day == days[1])
    })
    .context("Keyboard previous date or Markdown fallback failed")?;
    ensure!(
        rt.state
            .today
            .snapshot
            .as_ref()
            .and_then(|s| s.brief.as_ref())
            .is_some_and(|b| b.issue.is_some() && b.markdown.contains("The Markdown copy")),
        "Malformed JSON warning was missing from Markdown fallback"
    );
    rt.frame(0.35);
    screenshot(rt, &dir.join("today-fallback.png"))?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("Triage today")),
        "Browsing a historical brief should identify the active triage as today's list"
    );
    let historical_date = |rt: &Runtime<State>| {
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("today-brief-date")
                && node.text_color == Some(crate::ui::color(crate::theme::WORKING))
                && node
                    .label
                    .as_deref()
                    .is_some_and(|label| label.starts_with("Earlier brief"))
        })
    };
    ensure!(
        historical_date(rt),
        "The earlier brief date should show its historical context"
    );
    if std::env::var_os("COLLIE_LAPTOP_SCALE_PROOF").is_some() {
        let viewport = rt.window_viewport();
        crate::proof::laptop_scale(rt, true);
        screenshot(rt, &dir.join("today-history-laptop-125.png"))?;
        crate::proof::visible_controls(
            rt,
            &[
                "today-previous",
                "today-next",
                "today-current",
                "today-brief-actions",
                "today-brief-date",
            ],
        )?;
        ensure!(
            historical_date(rt),
            "The earlier date should remain distinct at 125%"
        );
        let elements = rt.elements();
        let center = |key: &str| {
            elements
                .iter()
                .find(|node| node.key.as_deref() == Some(key))
                .map(|node| node.rect[1] + node.rect[3] / 2.0)
        };
        let previous = center("today-previous").context("Earlier brief")?;
        ensure!(
            ["today-next", "today-current", "today-brief-actions"]
                .into_iter()
                .all(|key| center(key).is_some_and(|y| (y - previous).abs() <= 1.0)),
            "Earlier briefs should keep date navigation and document actions on the same line"
        );
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport(viewport, 1.0);
        step(rt);
    }
    crate::proof::return_on(rt, "today-previous")?;
    wait(rt, |s| {
        brief_ready(s, Format::Markdown)
            && s.today.snapshot.as_ref().is_some_and(|d| d.day == days[0])
    })
    .context("Reading older Markdown")?;
    if std::env::var_os("COLLIE_LAPTOP_SCALE_PROOF").is_some() {
        let viewport = rt.window_viewport();
        crate::proof::laptop_scale(rt, true);
        let revision = rt.state.terminal_interaction_revision;
        let terminal = rt.state.snapshot.selected.clone();
        let viewport_key = "today-brief-scroll";
        let panel = "today-brief";
        let block = "brief/markdown/4";
        let geometry = |rt: &Runtime<State>, key: &str| -> Result<[f32; 4]> {
            rt.elements()
                .into_iter()
                .find(|node| node.key.as_deref() == Some(key))
                .map(|node| node.rect)
                .with_context(|| format!("Missing Brief geometry for {key}"))
        };
        rt.update(|_, tx| {
            tx.focus_when_shown(panel, true);
            tx.scroll_to_instant(viewport_key, 0.0, 0.0);
        });
        step(rt);
        let start = geometry(rt, block)?;
        let height = geometry(rt, viewport_key)?[3];
        ensure!(
            start[3] > height * 2.0,
            "The archived code block should span several pages"
        );
        let (x, y) = rt
            .find("today-triage-scroll")
            .context("Triage scroll area")?;
        rt.pointer_move(x, y);
        step(rt);
        rt.key(Key::PageDown.into());
        for _ in 0..8 {
            step(rt);
        }
        ensure!(
            geometry(rt, block)?[1] < start[1] - height * 0.5 && focused(rt, panel),
            "PageDown should stay in the focused Brief when the pointer is over Triage"
        );
        screenshot(rt, &dir.join("today-brief-page-down-125.png"))?;
        rt.key(Key::PageUp.into());
        for _ in 0..8 {
            step(rt);
        }
        ensure!(
            (geometry(rt, block)?[1] - start[1]).abs() <= 1.0
                && rt.state.snapshot.selected == terminal
                && rt.state.terminal_interaction_revision == revision,
            "Reading Brief should move only its viewport and leave the terminal alone"
        );
        println!("PASS Today pages the focused Brief while the pointer is over Triage");
        let split = rt.state.command.today_triage_height();
        let triage = "today-triage";
        let triage_scroll = "today-triage-scroll";
        let row = format!("triage/{item}");
        rt.update(|s, tx| {
            crate::command_ui::CommandView::save_today_triage_height(s, Some(160));
            tx.focus_when_shown(triage, true);
            tx.scroll_to_instant(triage_scroll, 0.0, 0.0);
        });
        step(rt);
        let (x, y) = rt.find(viewport_key).context("Brief scroll area")?;
        rt.pointer_move(x, y);
        step(rt);
        let brief_before = geometry(rt, block)?;
        let triage_before = geometry(rt, &row)?;
        rt.key(Key::PageDown.into());
        for _ in 0..8 {
            step(rt);
        }
        ensure!(
            geometry(rt, &row)?[1] < triage_before[1] - 10.0
                && geometry(rt, block)? == brief_before
                && focused(rt, triage),
            "PageDown should stay in the focused Triage pane when the pointer is over Brief"
        );
        rt.key(Key::PageUp.into());
        for _ in 0..8 {
            step(rt);
        }
        ensure!(
            (geometry(rt, &row)?[1] - triage_before[1]).abs() <= 1.0
                && rt.state.snapshot.selected == terminal
                && rt.state.terminal_interaction_revision == revision,
            "Paging Triage should keep the exact Rex terminal in place"
        );
        println!("PASS Today pages the focused Triage while the pointer is over Brief");
        rt.update(|s, tx| {
            crate::command_ui::CommandView::save_today_triage_height(s, split);
            tx.focus_when_shown(panel, true);
        });
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport(viewport, 1.0);
        step(rt);
    }
    rt.key(Key::End.into());
    step(rt);
    ensure!(
        focused(rt, "brief/markdown/4"),
        "End did not focus the fenced code as a single block"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        focused(rt, "brief/markdown/3"),
        "Up did not return to the prior Markdown list item"
    );
    screenshot(rt, &dir.join("today-markdown-focus.png"))?;
    crate::proof::return_on(rt, "today-next")?;
    wait(rt, |s| {
        brief_ready(s, Format::Markdown)
            && s.today.snapshot.as_ref().is_some_and(|d| d.day == days[1])
    })?;
    crate::proof::return_on(rt, "today-current")?;
    wait(rt, |s| brief_ready(s, Format::Json)).context("Returning to current day")?;
    tap(rt, "brief/did/0/ref/0")?;
    wait(rt, |s| {
        s.today.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|f| f.contents().contains("TODAY_CODEX_TERMINAL"))
    })
    .context("Opening linked Codex terminal in Today")?;
    if !rt.state.snapshot.interactive {
        tap(rt, "terminal")?;
        wait(rt, |s| s.snapshot.interactive)?;
    }
    command(rt, "TYPING_IN_TODAY")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().matches("TYPING_IN_TODAY").count() >= 2)
    })
    .context("Typing in the selected Today terminal")?;
    prove_terminal_tabs(rt, dir)?;
    prove_panel_focus(rt, dir)?;
    prove_workspace_cycle(rt)?;
    println!("PASS Today date controls, malformed brief fallback, and interactive Codex terminal");
    if let Some(marker) = std::env::var_os("TODAY_SLOW_FIXTURE") {
        slow_read(rt, Path::new(&marker), &days[2])?;
    }

    let original_viewport = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    let item_row = format!("triage/{item}");
    scroll_tap(rt, &item_row)?;
    let key = format!("{item_row}/updates");
    let toggle = format!("{item_row}/update-history");
    let preview = format!("{item_row}/update-preview");
    screenshot(rt, &dir.join("today-update-preview-125.png"))?;
    let elements = rt.elements();
    let preview_node = elements
        .iter()
        .find(|node| node.key.as_deref() == Some(&preview));
    ensure!(
        rt.find(&key).is_none()
            && preview_node.is_some_and(|node| {
                node.text
                    .as_deref()
                    .is_some_and(|text| text.starts_with("History update 8"))
                    && node.visible[3] >= 15.0
            }),
        "The collapsed history should show the latest update in the selected row. Selected {:?}, preview {:?}",
        rt.state.today.selected,
        preview_node.map(|node| (&node.text, node.rect, node.visible))
    );
    let selected = elements
        .iter()
        .find(|node| node.key.as_deref() == Some(&item_row))
        .context("The expanded item should remain in the Triage list")?;
    ensure!(
        rt.state.today.visible_items().into_iter().any(|candidate| {
            let row = format!("triage/{}", candidate.id);
            candidate.id != item
                && elements.iter().any(|node| {
                    node.key.as_deref() == Some(&row)
                        && node.rect[1] > selected.rect[1]
                        && node.visible[3] >= node.rect[3] - 1.0
                        && node.rect[3] > 0.0
                })
        }),
        "The latest update should leave room for a following item at 125%"
    );
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(original_viewport, 1.0);
    step(rt);
    crate::proof::return_on(rt, &toggle)?;
    let updates = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(&key))
        .context("Inbox update history did not mount in the selected row")?;
    let last_update_shown = |rt: &Runtime<State>| {
        rt.elements().iter().any(|node| {
            node.text
                .as_ref()
                .is_some_and(|text| text.starts_with("History update 8"))
                && node.visible[3] > 4.0
        })
    };
    ensure!(
        updates.rect[3] <= 120.0 && updates.visible[3] > 20.0 && !last_update_shown(rt),
        "Inline history should keep the expanded row compact",
    );
    let done = format!("triage/{item}/done");
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(&done) && node.rect[1] + node.rect[3] <= updates.rect[1]
        }),
        "The expanded item's main action should come before its scrollable history"
    );
    let [x, y, w, h] = updates.visible;
    rt.wheel(x + w / 2.0, y + h / 2.0, -270.0);
    step(rt);
    ensure!(
        last_update_shown(rt),
        "Scrolling within the expanded row should reach its last update"
    );
    screenshot(rt, &dir.join("today-triage-detail.png"))?;
    rt.update(|_, tx| tx.focus(&key, true));
    step(rt);
    ensure!(crate::proof::focused(rt, &key));
    let commits = rt.stats.commits;
    rt.key(Key::PageUp.into());
    rt.frame(0.0);
    ensure!(
        rt.stats.commits == commits && !last_update_shown(rt),
        "Paging update history should scroll without rebuilding Today ({} view commits, last update visible: {})",
        rt.stats.commits.saturating_sub(commits),
        last_update_shown(rt)
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find(&key).is_none()
            && rt.find(&preview).is_some()
            && crate::proof::focused(rt, &toggle),
        "Escape should close update history and focus its disclosure"
    );
    crate::proof::return_on(rt, &toggle)?;
    ensure!(
        rt.find(&key).is_some() && crate::proof::focused(rt, &toggle),
        "The update disclosure should keep focus while opening history"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find(&key).is_none() && crate::proof::focused(rt, &toggle),
        "Escape on the update disclosure should close the history in place"
    );
    return_on(rt, &toggle)?;
    rt.update(|_, tx| tx.focus_when_shown(format!("triage/{item}/done"), true));
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find(&key).is_none() && focused(rt, &toggle),
        "Escape within the selected item should close its history first"
    );
    let terminal = rt.state.snapshot.selected.clone();
    let draft_item = rt
        .state
        .today
        .visible_items()
        .into_iter()
        .find(|entry| entry.id == item)
        .context("The fixture inbox item is missing")?;
    let title = draft_item.title.clone();
    let line = draft_item.line.context("The fixture has no inbox line")?;
    let draft_key = format!("triage/{item}/draft-task");
    let connected = rt.find(&draft_key);
    let hq = rt.state.hq_worker.take();
    rt.update(|_, tx| tx.instant());
    step(rt);
    ensure!(
        connected.is_some() && rt.find(&draft_key) == connected,
        "An HQ interruption should keep the selected inbox item's action row in place",
    );
    rt.state.hq_worker = hq;
    rt.update(|_, tx| tx.instant());
    step(rt);
    scroll_tap(rt, &draft_key)?;
    ensure!(
        rt.state.launch.open
            && !rt.state.launch.pending
            && rt.state.launch.from_triage
            && title.starts_with(&rt.state.launch.title.text)
            && rt.state.launch.prompt.text.contains(&title)
            && rt
                .state
                .launch
                .prompt
                .text
                .contains(&format!("wiki/inbox.md, line {line}"))
            && rt
                .state
                .today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.notes_cwd.as_deref())
                == Some(rt.state.launch.cwd.text.as_str())
            && rt.find("choose-claude").is_some()
            && rt.find("choose-codex").is_some()
            && rt.state.snapshot.selected == terminal,
        "An inbox handoff should draft its own context in the notes workspace and leave the existing terminal alone",
    );
    screenshot(rt, &dir.join("today-triage-task-draft.png"))?;
    tap(rt, "launch-cancel")?;
    rt.key(Key::Text("a".into()).into());
    step(rt);
    ensure!(
        rt.state.launch.open && rt.state.launch.from_triage,
        "Cancel should restore triage keyboard focus for the same item",
    );
    tap(rt, "launch-cancel")?;
    println!(
        "PASS Today drafts the exact inbox item for either provider with editable notes context"
    );
    let line_button = format!("triage/{item}/inbox-line");
    rt.update(|_, tx| tx.scroll_into_view_in("today-triage-scroll", &line_button));
    step(rt);
    return_on(rt, &line_button)?;
    let exact_context = |s: &State| {
        s.today
            .source
            .as_ref()
            .and_then(|source| source.result.as_ref()?.as_ref().ok()?.inbox.as_ref())
            .is_some_and(|context| {
                context.focus == line
                    && context
                        .lines
                        .get(line.saturating_sub(context.first) as usize)
                        .is_some_and(|raw| raw.contains(&title))
            })
    };
    wait(rt, exact_context).context("Loading the exact line and adjacent inbox items")?;
    ensure!(
        rt.find(&super::inbox_line_key(line)).is_some() && rt.state.snapshot.selected == terminal,
        "The inbox context should show the source line without moving the active terminal",
    );
    screenshot(rt, &dir.join("today-inbox-context.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.today.source.is_none() && focused(rt, &line_button),
        "Escape should restore the exact inbox line control"
    );
    let source_viewport = rt.window_viewport();
    let source_split = rt.state.command.today_triage_height();
    crate::proof::laptop_scale(rt, true);
    rt.update(|s, _| crate::command_ui::CommandView::save_today_triage_height(s, Some(400)));
    step(rt);
    let (x, y) = rt
        .find("today-triage-scroll")
        .context("Triage scroll area")?;
    rt.pointer_move(x, y);
    rt.key(Key::Text("e".into()).into());
    wait(rt, exact_context)
        .context("Opening the same inbox line after returning the keyboard to triage")?;
    let number = super::inbox_line_key(line);
    let body = format!("today-inbox-line-text/{line}");
    let note_button = format!("triage/{item}/source");
    screenshot(rt, &dir.join("today-source-line-125.png"))?;
    let elements = rt.elements();
    crate::proof::visible_controls(rt, &[&line_button, &note_button])?;
    let line_label = format!("Inbox line {line}");
    for (key, title) in [
        (&line_button, line_label.as_str()),
        (&note_button, "Source note"),
    ] {
        ensure!(
            elements.iter().any(
                |node| node.key.as_deref() == Some(key) && node.label.as_deref() == Some(title)
            ),
            "The triage action {key} should identify its destination as {title}",
        );
    }
    let body_node = elements
        .iter()
        .find(|node| node.key.as_deref() == Some(&body))
        .context("The source text should be mounted")?;
    let first_line = crate::proof::visible_controls(rt, &[&number]).is_ok()
        && body_node.visible[3] >= 12.0
        && (body_node.rect[1] - body_node.visible[1]).abs() < 1.0;
    let triage_y = rt
        .presented(&line_button)
        .context("Triage action position")?
        .0[1];
    let source_y = rt.presented(&body).context("Source line position")?.0[1];
    rt.key(Key::PageDown.into());
    for _ in 0..18 {
        rt.frame(1.0 / 60.0);
    }
    let source_after = rt.presented(&body).context("Source line after paging")?.0[1];
    let triage_after = rt
        .presented(&line_button)
        .context("Triage action after paging")?
        .0[1];
    ensure!(
        first_line && source_y - source_after > 20.0 && (triage_y - triage_after).abs() < 1.0,
        "A long source line at the minimum Brief height should open at its first line and page only the source. First line visible {first_line}, source moved {} points, Triage moved {} points",
        source_y - source_after,
        triage_y - triage_after,
    );
    rt.key(Key::PageUp.into());
    for _ in 0..18 {
        rt.frame(1.0 / 60.0);
    }
    crate::proof::visible_controls(rt, &[&number])?;
    ensure!(
        focused(rt, "today-source-back") && rt.state.snapshot.selected == terminal,
        "Paging the source should preserve its keyboard target and linked terminal"
    );
    tap(rt, "today-source-back")?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(source_viewport, 1.0);
    rt.update(|s, _| crate::command_ui::CommandView::save_today_triage_height(s, source_split));
    step(rt);
    println!(
        "PASS Today opens a selected item's original inbox line and returns to the same triage focus"
    );
    rt.update(|_, tx| tx.focus_when_shown(format!("triage/{item}"), true));
    step(rt);
    let next_item = rt
        .state
        .today
        .visible_items()
        .into_iter()
        .find(|row| row.id != item)
        .context("An unrelated triage item")?
        .id
        .clone();
    rt.key(Key::Text("d".into()).into());
    wait(rt, |s| triage_count(s, 1)).context("The first Done key press")?;
    ensure!(
        focused(rt, &format!("triage/{next_item}")),
        "Done did not advance focus to the other item"
    );
    rt.repeat_key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        triage_count(&rt.state, 1),
        "A held Done key acted on the next inbox item"
    );
    rt.key(Key::Text("u".into()).into());
    wait(rt, |s| {
        triage_count(s, 0) && s.today.selected.as_deref() == Some(item)
    })
    .context("Undoing the first Done should restore the original item")?;
    let date_format = time::format_description::parse_borrowed::<2>("[year]-[month]-[day]")?;
    let day = time::Date::parse(
        &rt.state
            .today
            .snapshot
            .as_ref()
            .context("Today snapshot")?
            .today,
        &date_format,
    )?;
    let tomorrow = day.next_day().context("Fixture tomorrow")?.to_string();
    let monday =
        (day + time::Duration::days(8 - i64::from(day.weekday().number_from_monday()))).to_string();
    let snoozed_to = |s: &State, date: &str| {
        triage_count(s, 1)
            && s.today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.triage.as_ref())
                .is_some_and(|triage| {
                    triage.history.iter().any(|entry| {
                        entry.item == item && entry.snooze_until.as_deref() == Some(date)
                    })
                })
    };
    let snooze: rune::KeyEvent = Key::Text("s".into()).into();
    rt.key(snooze.clone());
    wait(rt, |s| snoozed_to(s, &tomorrow)).context("S snoozes the restored item to tomorrow")?;
    rt.repeat_key(snooze);
    step(rt);
    ensure!(
        snoozed_to(&rt.state, &tomorrow),
        "A held S began another action on the next inbox item"
    );
    let remaining = rt.state.today.visible_items();
    ensure!(
        remaining.iter().all(|row| row.id != item)
            && remaining.iter().any(|row| row.id == next_item),
        "Done, Undo, then Tomorrow did not snooze the restored item and leave its neighbor alone"
    );
    let next_key = format!("triage/{next_item}");
    rt.update(|_, tx| {
        tx.focus_when_shown(&next_key, true);
        tx.scroll_into_view_in("today-triage-scroll", &next_key);
    });
    for _ in 0..12 {
        step(rt);
    }
    wait(rt, |s| !s.today.pending)?;
    ensure!(
        focused(rt, &next_key),
        "The next row did not have keyboard focus"
    );
    let can_undo = rt
        .state
        .today
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.triage.as_ref())
        .is_some_and(|triage| triage.undo.is_some());
    ensure!(
        can_undo,
        "The snooze response did not include an Undo token"
    );
    rt.key(Key::Text("u".into()).into());
    step(rt);
    ensure!(
        rt.state.today.pending,
        "The snooze Undo did not submit from the next triage row: {:?}",
        rt.state.today.error,
    );
    let (x, y) = rt.find("terminal").context("Today's live terminal")?;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    // Present the pointer-driven focus change before polling the completed decision.
    rt.frame(1.0 / 60.0);
    ensure!(
        focused(rt, "terminal"),
        "The terminal click did not receive focus"
    );
    wait(rt, |s| {
        triage_count(s, 0) && s.today.selected.as_deref() == Some(item)
    })
    .with_context(|| {
        format!(
            "Completing the snooze Undo after moving focus. Selected {:?}, pending {}, error {:?}",
            rt.state.today.selected, rt.state.today.pending, rt.state.today.error,
        )
    })?;
    ensure!(
        focused(rt, "terminal"),
        "A completed Undo stole focus after leaving Triage"
    );
    rt.update(|_, tx| tx.focus_when_shown(format!("triage/{item}"), true));
    step(rt);
    let mut snooze: rune::KeyEvent = Key::Text("s".into()).into();
    snooze.mods.shift = true;
    rt.key(snooze.clone());
    wait(rt, |s| snoozed_to(s, &monday)).context("Shift-S snoozes until next Monday")?;
    rt.repeat_key(snooze);
    step(rt);
    ensure!(
        snoozed_to(&rt.state, &monday),
        "A held Shift-S began another action on the next inbox item"
    );
    rt.key(Key::Text("u".into()).into());
    wait(rt, |s| {
        triage_count(s, 0) && s.today.selected.as_deref() == Some(item)
    })
    .context("Undoing the next-Monday snooze should restore the exact item")?;
    println!("PASS S and Shift-S snooze only the focused item to the exact date and support Undo");
    println!(
        "PASS Today keyboard Undo returns the next action to the restored item and respects later focus"
    );
    screenshot(rt, &dir.join("today-restored-keyboard-focus.png"))?;
    let source_button = format!("triage/{item}/source");
    let viewport = rt.window_viewport();
    for (size, screenshot_name) in [
        (viewport, "today-source.png"),
        ((390.0, 342.0), "today-short-source.png"),
    ] {
        rt.set_viewport(size, 1.0);
        step(rt);
        let more = format!("triage/{item}/more");
        if size.0 == 390.0 {
            ensure!(rt.find(&source_button).is_none(), "Source should be under More");
            scroll_tap(rt, &more)?;
            for action in [&source_button, &line_button, &draft_key] {
                let (bounds, _) = rt.presented(action).with_context(|| format!("More action {action}"))?;
                ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{action}: {bounds:?}");
            }
            screenshot(rt, &dir.join("today-short-more.png"))?;
        }
        scroll_tap(rt, &source_button)?;
        wait(rt, |s| {
            s.today
                .source
                .as_ref()
                .and_then(|source| source.result.as_ref())
                .is_some_and(|result| {
                    result
                        .as_ref()
                        .is_ok_and(|note| note.markdown.contains("Trace the scheduler evidence"))
                })
        })
        .context("Reading the selected inbox source in Today")?;
        screenshot(rt, &dir.join(screenshot_name))?;
        return_on(rt, "today-source-back")?;
        ensure!(
            rt.state.today.source.is_none()
                && rt.state.today.selected.as_deref() == Some(item)
                && focused(rt, &source_button),
            "Back to triage should restore the exact source control at {size:?}"
        );
        if size.0 == 390.0 {
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(focused(rt, &more) && rt.find(&source_button).is_none(),
                "Escape should fold the actions and focus More");
        }
    }
    rt.set_viewport(viewport, 1.0);
    step(rt);
    println!("PASS Today returns from the inbox source to its exact triage item on a short phone layout");
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state.today.selected.as_deref() != Some(item),
        "Keyboard Down did not move selection"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        rt.state.today.selected.as_deref() == Some(item),
        "Keyboard Up did not restore selection"
    );
    discover_shortcut(rt, "tomorrow", "Snooze the item until tomorrow")?;
    rt.key(Key::Text("d".into()).into());
    step(rt);
    wait(rt, |s| triage_count(s, 1)).context("Done did not retain a slot")?;
    let next = rt
        .state
        .today
        .selected
        .as_deref()
        .context("The item after Done")?;
    ensure!(
        next != item && focused(rt, &format!("triage/{next}")),
        "Finishing the focused item should move keyboard focus to the next active row"
    );
    wait(rt, |s| {
        s.attention
            .today_counts
            .as_ref()
            .is_some_and(|counts| counts.slice == pending - 1)
    })
    .context("Command's Today count did not update after Done")?;
    return_on(rt, "today-undo")?;
    wait(rt, |s| triage_count(s, 0)).context("Undo did not restore original slot")?;
    ensure!(
        focused(rt, &format!("triage/{item}")),
        "Keyboard Undo should focus the restored item"
    );
    wait(rt, |s| {
        s.attention
            .today_counts
            .as_ref()
            .is_some_and(|counts| counts.slice == pending)
    })
    .context("Command's Today count did not update after Undo")?;
    let title_key = format!("triage/{item}/title");
    ensure!(
        rt.state.today.selected.as_deref() == Some(item)
            && rt
                .elements()
                .iter()
                .any(|info| info.key.as_deref() == Some(&title_key)
                    && info.rect[3] > 24.0
                    && info
                        .text
                        .as_ref()
                        .is_some_and(|title| title.ends_with("Today panel"))),
        "Undo should restore selection and show the complete long title",
    );
    let peer = rt.state.today.visible_items()[1].id.clone();
    let peer_key = format!("triage/{peer}");
    rt.update(|_, tx| tx.focus_when_shown(format!("triage/{item}"), true));
    step(rt);
    tab_to(rt, &peer_key)?;
    ensure!(
        focused(rt, &peer_key) && rt.state.today.selected.as_deref() == Some(item),
        "The proof requires the focused inbox row to differ from the expanded row"
    );
    screenshot(rt, &dir.join("today-keyboard-focused-item.png"))?;
    rt.key(Key::Text("d".into()).into());
    step(rt);
    wait(rt, |s| triage_count(s, 1)).context("Marking the second item done")?;
    // Inspect the five-second offer immediately, before the navigation and resize checks.
    let viewport = rt.window_viewport();
    prove_compact_undo(rt, dir)?;
    rt.set_viewport(viewport, 1.0);
    step(rt);
    let remaining = rt.state.today.visible_items();
    ensure!(
        remaining.iter().any(|entry| entry.id == item)
            && !remaining.iter().any(|entry| entry.id == peer),
        "D must act on the focused inbox row even when another row is expanded"
    );
    println!("PASS Today acts on the focused inbox row while a different row is expanded");
    if rt.state.today.selected.as_deref() != Some(item) {
        scroll_tap(rt, &format!("triage/{item}"))?;
    }
    let hint_caption = |rt: &Runtime<State>, expected: &str| {
        rt.elements().iter().any(|node| {
            node.path.contains("today-key-hints/")
                && node.text.as_deref() == Some(expected)
                && node.visible[2] > 0.0
        })
    };
    let tomorrow = format!("triage/{item}/tomorrow");
    rt.update(|_, tx| tx.focus_when_shown(&tomorrow, true));
    step(rt);
    step(rt);
    ensure!(focused(rt, &tomorrow));
    ensure!(
        hint_caption(rt, "Snooze") && !hint_caption(rt, "Edit"),
        "Triage should stop advertising Return to edit when Tomorrow has focus"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| triage_count(s, 2)).context("Snooze did not preserve both slots")?;
    return_on(rt, "today-history")?;
    ensure!(
        rt.find("today-recent-actions").is_some()
            && rt.find(&format!("today-history/{item}")).is_some(),
        "Recent actions should show both the snooze and earlier Done",
    );
    ensure!(
        hint_caption(rt, "Hide history") && !hint_caption(rt, "Done"),
        "The focused history toggle should describe the disclosure it activates"
    );
    rt.update(|_, tx| tx.focus_when_shown(format!("today-history/{peer}"), true));
    step(rt);
    screenshot(rt, &dir.join("today-recent-actions.png"))?;
    ensure!(
        hint_caption(rt, "Undo")
            && !hint_caption(rt, "Done")
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("today-key-hints/escape")
                    && node.label.as_deref() == Some("Escape. Close recent actions")
            }),
        "The focused historical decision should advertise its exact Undo and Escape"
    );
    discover_shortcut(rt, "focused decision", "Undo the focused decision")?;
    rt.key(Key::Escape.into());
    step(rt);
    rt.repeat_key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("today-recent-actions").is_none()
            && focused(rt, "today-history")
            && triage_count(&rt.state, 2),
        "Escape should close recent actions and leave the decision history intact"
    );
    return_on(rt, "today-history")?;
    return_on(rt, &format!("today-history/{peer}"))?;
    wait(rt, |s| {
        triage_count(s, 1) && s.today.selected.as_deref() == Some(&peer)
    })
    .context("Undoing the older decision should select just that item")?;
    step(rt);
    ensure!(
        focused(rt, &peer_key) && hint_caption(rt, "Done"),
        "The older Undo button should focus the restored item while keeping the newer decision"
    );
    rt.repeat_key(Key::Text("u".into()).into());
    step(rt);
    ensure!(
        triage_count(&rt.state, 1),
        "A held Undo key acted on a second decision"
    );
    return_on(rt, "today-history")?;
    ensure!(rt.find("today-recent-actions").is_none());
    tap(rt, "today-skim")?;
    ensure!(
        rt.elements()
            .iter()
            .filter(|element| element
                .label
                .as_deref()
                .is_some_and(|title| title.starts_with("FYI fixture")))
            .count()
            == 10,
        "Skim should show the 10 newest informational rows"
    );
    tap(rt, "today-skim")?;
    let triage = rt
        .state
        .today
        .snapshot
        .as_ref()
        .and_then(|s| s.triage.as_ref())
        .context("Triage")?;
    let last = triage
        .brief
        .last()
        .or_else(|| triage.items.last())
        .context("Last action item")?
        .id
        .clone();
    let first_fyi = triage
        .skim
        .first()
        .context("First informational item")?
        .id
        .clone();
    if rt.state.today.selected.as_ref() != Some(&last) {
        scroll_tap(rt, &format!("triage/{last}"))?;
    }
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state.today.selected.is_none() && focused(rt, "today-skim"),
        "Down from the final action item should focus the Skim disclosure"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.today.show_skim && focused(rt, "today-skim"),
        "Return should open Skim"
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state.today.selected.as_ref() == Some(&first_fyi)
            && focused(rt, &format!("triage/{first_fyi}")),
        "Down from Skim should focus its first item"
    );
    rt.key(Key::Text("f".into()).into());
    step(rt);
    ensure!(
        !rt.state.today.show_skim && rt.state.today.selected.is_none() && focused(rt, "today-skim"),
        "Closing Skim from one of its items should focus the disclosure"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        rt.state.today.selected.as_ref() == Some(&last) && focused(rt, &format!("triage/{last}")),
        "Up from Skim should return to the final action item"
    );
    rt.key(Key::Down.into());
    step(rt);
    rt.key(Key::Text("d".into()).into());
    rt.key(Key::Text("u".into()).into());
    step(rt);
    ensure!(
        triage_count(&rt.state, 1) && rt.state.today.pending_decision.is_none(),
        "Browsing Skim must leave the triage decision unchanged"
    );
    println!(
        "PASS Today keyboard navigation crosses the Skim disclosure and returns from a closed list"
    );
    ensure!(
        rt.find("today-key-hints").is_some(),
        "Today needs its default key hints"
    );
    tap(rt, "show-shortcuts")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("Today · Triage")),
        "Clicking Shortcuts should show the pane that had focus before the click",
    );
    screenshot(rt, &dir.join("today-triage-shortcuts.png"))?;
    crate::proof::tap_shortcut_setting(rt, "panel-key-hints")?;
    tap(rt, "close-shortcuts")?;
    ensure!(
        rt.find("today-key-hints").is_none() && focused(rt, "today-skim"),
        "The shared setting should hide Today hints and restore the Triage control",
    );
    rt.update(|_, tx| tx.focus("today-brief", false));
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        focused(rt, "brief/did/0/ref/1"),
        "Right did not pick the second available reference"
    );
    rt.key(Key::Enter.into());
    step(rt);
    wait(rt, |s| {
        !s.today.open
            && s.review.open
            && s.snapshot.review.agent.as_ref().is_some_and(|agent| {
                agent
                    .as_ref()
                    .is_ok_and(|frame| frame.contents().contains("TODAY_CLAUDE_TERMINAL"))
            })
    })
    .context("Brief PR link did not open Review with the linked Claude preview")?;
    ensure!(
        rt.find("review-list").is_some() && rt.find("review-key-hints").is_none(),
        "Turning off panel hints should also apply when opening Review",
    );
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json) && triage_count(s, 1))?;
    prove_rail_width(rt)?;
    prove_triage_height(rt, dir)?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    screenshot(rt, &dir.join("today-narrow.png"))?;
    for key in ["today-brief", "today-triage", "terminal"] {
        let (x, y) = rt
            .find(key)
            .with_context(|| format!("Missing {key} at minimum size"))?;
        ensure!(
            (0.0..1040.0).contains(&x) && (0.0..640.0).contains(&y),
            "{key} clipped at minimum size"
        );
    }
    tap(rt, "today-command")?;
    wait(rt, |s| {
        !s.today.open
            && !s.review.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|f| f.contents().contains("TYPING_IN_TODAY"))
    })?;
    println!(
        "PASS Today wraps selected titles, scrolls update history, undoes individual actions, and routes PRs to Review"
    );
    if let Ok(seconds) = std::env::var("COLLIE_TODAY_SOAK_SECONDS") {
        let duration = Duration::from_secs(seconds.parse().context("Today soak duration")?);
        rt.set_viewport((1360.0, 840.0), 1.0);
        step(rt);
        soak(rt, duration)?;
    }
    Ok(())
}

fn prove_compact_undo(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::proof::{focused, visible_controls};

    for (width, height, inset, name) in [
        (680., 360., 180., "today-landscape-undo"),
        (320., 400., 0., "today-narrow-undo"),
        (256., 400., 0., "today-small-undo"),
    ] {
        rt.set_viewport((width, height), 1.);
        rt.set_keyboard_inset(inset);
        step(rt);
        let ([_, top, _, h], _) = rt.presented("today-decision-toast").context("Undo offer")?;
        let ([_, list, _, _], _) = rt.presented("today-triage-scroll").context("Triage list")?;
        ensure!(
            top + h <= height - inset + 0.5,
            "Undo is behind the keyboard"
        );
        ensure!(
            top + h <= list + 0.5,
            "Undo covers Triage rows at {width}pt"
        );
        let buttons = ["today-toast-undo", "today-toast-dismiss"];
        for key in buttons {
            let (bounds, _) = rt.presented(key).context("Touch Undo action")?;
            ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key}: {bounds:?}");
        }
        visible_controls(rt, &buttons)?;
        screenshot(rt, &dir.join(format!("{name}.png")))?;
    }

    // Switching out of Triage should move the same offer into the toast stack.
    tap(rt, "compact-today-brief")?;
    visible_controls(rt, &["today-toast-undo", "today-toast-dismiss"])?;
    tap(rt, "compact-today-triage")?;
    let row = format!(
        "triage/{}",
        rt.state.today.selected.as_deref().context("Next item")?
    );
    let list = rt
        .presented("today-triage-scroll")
        .context("List before dismissal")?
        .0;
    return_on(rt, "today-toast-dismiss")?;
    ensure!(
        focused(rt, &row),
        "Dismissing Undo should focus the selected row"
    );
    ensure!(rt.find("today-toast-undo").is_none() && rt.find("today-undo").is_some());
    ensure!(
        rt.presented("today-triage-scroll")
            .context("List after dismissal")?
            .0
            == list,
        "Dismissing Undo moved the Triage list"
    );
    println!("PASS compact Undo leaves the list clear and returns keyboard focus on dismissal");
    Ok(())
}

fn prove_copy(rt: &mut Runtime<State>, date: &str) -> Result<()> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json))?;
    let handled = |s: &State| {
        s.today
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.triage.as_ref())
            .is_some_and(|triage| triage.handled == 1 && triage.brief.is_empty())
    };
    ensure!(
        handled(&rt.state),
        "The current commitment needs to have been handled"
    );
    tap_brief_action(rt, "today-copy")?;
    ensure!(
        clipboard.text().is_some_and(|text| {
            text.contains("- [ ] #mine Resolve the brief follow-up (standup)")
                && text
                    .contains("[Review pull request](<https://github.com/fixture/today/pull/42>)")
                && text.contains("chat: Codex notes")
                && text.contains("Sources: Local fixture sources")
        }),
        "Copy should preserve the original commitment and clickable references: {:?}",
        clipboard.text()
    );
    tap(rt, "today-previous")?;
    wait(rt, |s| {
        brief_ready(s, Format::Json)
            && s.today
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.day == date)
    })?;
    tap_brief_action(rt, "today-copy")?;
    ensure!(
        handled(&rt.state)
            && clipboard.text().is_some_and(|text| {
                text.contains(&format!(
                    "# Standup, {} {date}",
                    rt.state.today.snapshot.as_ref().unwrap().weekday
                )) && text.contains("- [ ] #waiting Check yesterday's decision (retro)")
                    && text.contains(
                        r"[Planning note \[phase 2\]](<https://example.invalid/notes/(phase2)>)",
                    )
                    && !text.contains("Resolve the brief follow-up")
            }),
        "A historical copy needs its own commitments, date, and links: {:?}",
        clipboard.text()
    );
    tap(rt, "today-previous")?;
    wait(rt, |s| brief_ready(s, Format::Markdown))?;
    tap_brief_action(rt, "today-copy")?;
    let source = &rt
        .state
        .today
        .snapshot
        .as_ref()
        .unwrap()
        .brief
        .as_ref()
        .unwrap()
        .markdown;
    ensure!(
        clipboard.text().is_some_and(|text| text.as_str() == source),
        "Legacy Markdown copy changed the source bytes"
    );
    println!(
        "PASS Today copies the selected brief with its own commitments, sources, and clickable links, and copies legacy Markdown verbatim"
    );
    Ok(())
}

fn slow_read(rt: &mut Runtime<State>, marker: &Path, today: &str) -> Result<()> {
    std::fs::write(marker, "")?;
    tap(rt, "today-previous")?;
    ensure!(rt.state.today.pending, "Delayed brief did not start");
    let triage_caption = |rt: &Runtime<State>, name: &str| {
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(name))
    };
    tap(rt, "today-brief-actions")?;
    ensure!(
        triage_caption(rt, "Triage today") && rt.find("today-copy").is_none(),
        "Triage should identify today's list as soon as an earlier brief is requested"
    );
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "today-current")?;
    ensure!(
        triage_caption(rt, "Triage") && !triage_caption(rt, "Triage today"),
        "Returning to Today should immediately restore the current layout's headings"
    );
    command(rt, "TYPING_DURING_BRIEF_READ")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().matches("TYPING_DURING_BRIEF_READ").count() >= 2)
    })?;
    ensure!(rt.state.today.pending, "Typing waited for a brief read");
    let started = Instant::now();
    loop {
        step(rt);
        ensure!(
            rt.state
                .today
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.day == today),
            "An older read replaced the current brief after navigation"
        );
        if !rt.state.today.pending {
            break;
        }
        ensure!(
            started.elapsed() < Duration::from_secs(8),
            "Current brief never finished loading"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    println!(
        "PASS slow Today reads leave terminal input responsive and cannot replace a later requested date"
    );
    Ok(())
}

fn soak(rt: &mut Runtime<State>, duration: Duration) -> Result<()> {
    let started = Instant::now();
    let day = rt
        .state
        .today
        .snapshot
        .as_ref()
        .context("Today soak date")?
        .today
        .clone();
    let rolled_over = |s: &State| {
        s.today
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.today != day)
    };
    let codex = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Selected Codex terminal")?;
    let epoch = rt.state.snapshot.connection_epoch;
    let mut claude = None;
    let mut cycles = 0;
    let mut peak = resident_kib().unwrap_or(0);
    let mut recovery_samples = 0;
    while started.elapsed() < duration {
        tap(rt, "show-today")?;
        wait(rt, |s| {
            rolled_over(s) || (brief_ready(s, Format::Json) && triage_count(s, 1))
        })?;
        if rolled_over(&rt.state) {
            break;
        }
        tap(rt, "today-previous")?;
        wait(rt, |s| rolled_over(s) || brief_ready(s, Format::Markdown))?;
        if rolled_over(&rt.state) {
            break;
        }
        tap(rt, "today-current")?;
        wait(rt, |s| rolled_over(s) || brief_ready(s, Format::Json))?;
        if rolled_over(&rt.state) {
            break;
        }

        let codex_marker = format!("SOAK_CODEX_{cycles:06}");
        command(rt, &codex_marker)?;
        wait(rt, |s| {
            s.today.open
                && s.snapshot.frame.as_ref().is_some_and(|frame| {
                    frame.target == codex && frame.contents().matches(&codex_marker).count() >= 2
                })
        })
        .context("Today terminal must echo the live Codex input in its exact block")?;

        let idle_until = (Instant::now() + Duration::from_secs(20)).min(started + duration);
        while Instant::now() < idle_until && !rolled_over(&rt.state) {
            step(rt);
            recovery_samples += usize::from(rt.state.hq_error.is_some());
            std::thread::sleep(Duration::from_millis(100));
        }
        if rolled_over(&rt.state) {
            break;
        }
        ensure!(
            triage_count(&rt.state, 1),
            "Background Today refresh lost a triage choice"
        );
        tap(rt, "brief/did/0/ref/1")?;
        wait(rt, |s| !s.today.open && s.review_agent_route().is_some())?;
        let route = rt
            .state
            .review_agent_route()
            .context("Linked Claude terminal")?
            .clone();
        if let Some(expected) = &claude {
            ensure!(
                &route.target == expected,
                "Review selected a different Claude terminal"
            );
        } else {
            let frame = rt
                .state
                .snapshot
                .review
                .agent
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .context("Missing linked Claude view")?;
            ensure!(route.target != codex && frame.contents().contains("TODAY_CLAUDE_TERMINAL"));
            claude = Some(route.target.clone());
        }
        tap(rt, "review-agent-input")?;
        let claude_marker = format!("SOAK_CLAUDE_{cycles:06}");
        rt.paste(&claude_marker);
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            s.review_agent_route() == Some(&route)
                && s.snapshot.review.agent.as_ref().is_some_and(|result| {
                    result.as_ref().is_ok_and(|frame| {
                        frame.target == route.target
                            && frame.contents().matches(&claude_marker).count() >= 2
                    })
                })
        })
        .context("Review companion must echo the live Claude input in its exact block")?;
        tap(rt, "review-back")?;
        wait(rt, |s| {
            !s.today.open
                && !s.review.open
                && s.snapshot.frame.as_ref().is_some_and(|frame| {
                    frame.target == codex
                        && frame.contents().contains(&codex_marker)
                        && !frame.contents().contains(&claude_marker)
                })
        })
        .context("Returning to Command must recover the same Codex terminal")?;
        ensure!(
            rt.state.snapshot.connection_epoch == epoch,
            "Rex connection recovered during the healthy soak"
        );
        cycles += 1;
        peak = peak.max(resident_kib().unwrap_or(0));
        if cycles == 1 || cycles % 10 == 0 {
            println!(
                "Today soak {cycles} cycles in {} seconds, peak RSS {peak} KiB, {recovery_samples} HQ recovery samples",
                started.elapsed().as_secs()
            );
        }
    }
    if rolled_over(&rt.state) {
        ensure!(
            rt.state
                .today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.triage.as_ref())
                .is_some_and(|triage| triage.handled == 0)
                && rt.state.snapshot.connection_epoch == epoch
                && rt.state.snapshot.selected.as_ref() == Some(&codex),
            "A new host date should reset daily handling and preserve the live terminal"
        );
        println!(
            "PASS Today reached a new host date after {cycles} cycles in {} seconds, reset daily handling, and kept the live terminal",
            started.elapsed().as_secs(),
        );
        return Ok(());
    }
    println!(
        "PASS {cycles} Today, Review and terminal cycles across {} seconds. Confirmed {} live deliveries, zero Rex recoveries, {recovery_samples} HQ recovery samples, peak RSS {peak} KiB",
        started.elapsed().as_secs(),
        2 * cycles,
    );
    Ok(())
}

pub(crate) fn generate(rt: &mut Runtime<State>, dir: &Path, json: &str) -> Result<()> {
    use collie::today::RunStatus;

    #[derive(serde::Deserialize)]
    struct Fixture {
        ask: std::path::PathBuf,
        publish: std::path::PathBuf,
        initial: String,
        focus_delay: Option<String>,
    }
    let fixture: Fixture = serde_json::from_str(json)?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == fixture.initial)
    })?;
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Missing))?;
    ensure!(
        rt.find("today-generate").is_none() && crate::proof::focused(rt, "today-brief"),
        "Today should start on the brief with standup generation available from the keyboard"
    );
    let root = fixture
        .ask
        .parent()
        .context("Missing standup fixture directory")?;
    let catalog_delay = fixture.focus_delay.as_deref() == Some("catalog");
    let catalog_fault = root.join("catalog-fault");
    if catalog_delay {
        std::fs::write(&catalog_fault, "shell-focus")?;
        wait(rt, |_| root.join("catalog-interrupted").is_file())?;
    }
    rt.key(Key::Text("g".into()).into());
    step(rt);
    if let Some(delay) = fixture.focus_delay.as_deref() {
        let run_target = |s: &State| {
            s.today
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.brief_run.as_ref())
                .filter(|run| run.status == RunStatus::Writing)
                .and_then(|run| run.target.clone())
        };
        if catalog_delay {
            wait(rt, |s| {
                run_target(s).is_some_and(|target| crate::ui::terminal_for(s, &target).is_none())
            })?;
            crate::proof::return_on(rt, "today-generate")
                .context("Show the standup terminal while its catalog is held")?;
        } else {
            wait(rt, |_| root.join("launch-held").is_file())?;
        }
        let origin = rt
            .state
            .snapshot
            .selected
            .clone()
            .context("Missing original shell")?;
        ensure!(origin.block == fixture.initial);
        tap(rt, "terminal")?;
        rt.paste("STANDUP_ORIGINAL_BEFORE");
        let seen = |s: &State, marker| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == origin && frame.contents().contains(marker))
        };
        wait(rt, |s| seen(s, "STANDUP_ORIGINAL_BEFORE"))?;
        if catalog_delay {
            std::fs::remove_file(&catalog_fault)?;
        } else {
            std::fs::write(root.join("launch-released"), b"")?;
        }
        wait(rt, |s| {
            run_target(s).is_some_and(|target| crate::ui::terminal_for(s, &target).is_some())
        })?;
        for _ in 0..12 {
            step(rt);
            std::thread::sleep(Duration::from_millis(16));
        }
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(&origin),
            "Standup {delay} took focus after typing in the same terminal"
        );
        rt.paste("STANDUP_ORIGINAL_AFTER");
        wait(rt, |s| seen(s, "STANDUP_ORIGINAL_AFTER"))?;
        crate::proof::return_on(rt, "today-generate")
            .context("Open the ready standup terminal explicitly")?;
        println!(
            "PASS delayed standup {delay} preserves input and the terminal can still be shown"
        );
    }
    wait(rt, |s| {
        s.today
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.brief_run.as_ref())
            .is_some_and(|run| run.status == RunStatus::Writing)
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("STANDUP_AGENT_READY"))
    })?;
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("No standup terminal")?;
    ensure!(
        target.block != fixture.initial,
        "The new brief used the active shell"
    );
    screenshot(rt, &dir.join("today-brief-writing.png"))?;

    std::fs::write(&fixture.ask, "")?;
    wait(rt, |s| {
        s.attention
            .questions
            .iter()
            .any(|question| question.target == target)
    })?;
    tap_brief_action(rt, "today-refresh")?;
    wait(rt, |s| {
        s.today
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.brief_run.as_ref())
            .is_some_and(|run| run.status == RunStatus::Blocked)
    })?;
    screenshot(rt, &dir.join("today-brief-blocked.png"))?;
    crate::proof::return_on(rt, "today-generate")?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&target),
        "Show opened a different terminal"
    );
    tap(rt, "today-command")?;
    std::fs::write(&fixture.publish, "")?;
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| event.title == "Morning brief ready")
    })?;
    let notice = rt
        .state
        .attention
        .notifications
        .iter()
        .find(|event| event.title == "Morning brief ready")
        .context("No brief notification")?
        .id
        .clone();
    tap(rt, &format!("toast-open/{notice}"))?;
    wait(rt, |s| brief_ready(s, Format::Json))?;
    ensure!(
        rt.elements()
            .iter()
            .any(|element| { element.text.as_deref() == Some("Standup rendered from Rex") }),
        "The published brief did not render in native Today"
    );
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&target),
        "Opening the brief switched terminals"
    );
    screenshot(rt, &dir.join("today-brief-published.png"))?;
    println!(
        "PASS Today starts a standup agent, routes a blocked run, and opens its atomically published brief"
    );
    Ok(())
}


fn prove_phone(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::proof::visible_controls;
    let mut clock = 0.;
    let mut press = |rt: &mut Runtime<State>, key: &str| -> Result<()> {
        let (x, y) = rt
            .find(key)
            .with_context(|| format!("Missing Today control {key}"))?;
        rt.touch(1, rune::TouchPhase::Started, x, y, clock);
        step(rt);
        rt.touch(1, rune::TouchPhase::Ended, x, y, clock + 0.06);
        clock += 0.3;
        for _ in 0..12 {
            step(rt);
        }
        Ok(())
    };
    wait(rt, |s| {
        s.today.worker.is_some() && s.snapshot.frame.is_some()
    })?;
    tap(rt, "show-today")?;
    wait(rt, |s| brief_ready(s, Format::Json))?;
    let triage = rt.state.today.triage().context("Today's triage")?;
    let count = triage.items.len() + triage.brief.len();
    let key = format!(
        "triage/{}",
        triage.items.first().context("First triage item")?.id
    );
    let last = format!(
        "triage/{}",
        triage.brief.last().context("Last triage item")?.id
    );
    let title = format!("{key}/title");
    for width in [412, 320, 280, 360, 390] {
        rt.set_viewport((width as f32, 800.), 1.);
        screenshot(rt, &dir.join(format!("today-cover-brief-{width}.png")))?;
        visible_controls(
            rt,
            &[
                "today-cover-brief",
                "today-cover-triage",
                "mobile-sessions",
                "mobile-details",
                "show-finder",
            ],
        )?;
        ensure!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("workspace-title") && !el.text_cut),
            "Today title truncated at {width}"
        );
        let tree = rt.accessibility_json();
        let tab =
            crate::proof::accessibility_node(&tree, "today-cover-triage").context("Triage tab")?;
        ensure!(tab["role"] == "tab" && tab["name"] == format!("Triage, {count} to look at"));
        let before = rt.presented("today-cover-triage").unwrap().0;
        rt.update(|s, tx| {
            crate::command_ui::navigation::set_confirmation(s, "Copied", "Brief copied", tx)
        });
        for _ in 0..5 {
            step(rt);
        }
        ensure!(rt.presented("today-cover-triage").unwrap().0 == before);
        rt.update(|s, tx| {
            crate::command_ui::navigation::poll_feedback(
                s,
                Instant::now() + Duration::from_secs(20),
                tx,
            );
        });
        press(rt, "today-cover-triage")?;
        screenshot(rt, &dir.join(format!("today-cover-triage-{width}.png")))?;
        ensure!(rt.find("today-triage-pane").is_some() && rt.find("today-brief").is_none());
        ensure!(rt.find("today-key-hints").is_none());
        let row = rt.presented(&key).context("Today row")?.0;
        let text = rt.presented(&title).context("Today row title")?.0;
        ensure!(
            text[2] >= row[2] - 17. && row[3] >= 44.,
            "Title must span the row on a touch display"
        );
        press(rt, &key)?;
        screenshot(rt, &dir.join(format!("today-cover-selected-{width}.png")))?;
        visible_controls(
            rt,
            &[
                &format!("{key}/done"),
                &format!("{key}/tomorrow"),
                &format!("{key}/week"),
            ],
        )?;
        press(rt, &key)?;
        if width >= 360 {
            visible_controls(rt, &["today-cover-terminal"])?;
            ensure!(
                rt.elements()
                    .iter()
                    .all(|el| !el.path.contains("today-cover-tabs") || !el.text_cut),
                "A Today tab label was cut at {width}"
            );
            press(rt, "today-cover-terminal")?;
            screenshot(rt, &dir.join(format!("today-cover-terminal-{width}.png")))?;
            ensure!(rt.state.compact_today_terminal && rt.find("terminal-viewport").is_some());
        }
        press(rt, "today-cover-brief")?;
        ensure!(rt.find("today-brief").is_some() && !rt.state.compact_today_terminal);
        ensure!(rt.find("today-brief-key-hints").is_none());
    }
    for width in [520, 390, 350, 320, 280, 256, 205] {
        rt.set_viewport((width as f32, 400.), 1.);
        step(rt);
        let previous = rt.presented("today-previous").context("Earlier brief")?.0;
        press(rt, "today-previous")?;
        wait(rt, |s| brief_ready(s, Format::Markdown))?;
        screenshot(rt, &dir.join(format!("today-cover-earlier-{width}.png")))?;
        let date = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("today-brief-date"))
            .context("Date")?;
        ensure!(!date.text_cut, "Historical date clipped at {width}");
        visible_controls(
            rt,
            &[
                "today-brief-date",
                "today-current",
                "today-previous",
                "today-next",
                "today-brief-actions",
            ],
        )?;
        let after = rt.presented("today-previous").context("Previous date")?.0;
        ensure!(
            after == previous,
            "Earlier moved under the finger at {width}: {previous:?} to {after:?}"
        );
        press(rt, "today-current")?;
        wait(rt, |s| brief_ready(s, Format::Json))?;
    }
    rt.set_viewport((390., 800.), 1.);
    step(rt);
    press(rt, "today-cover-triage")?;
    press(rt, &key)?;
    press(rt, &format!("{key}/more"))?;
    press(rt, &format!("{key}/source"))?;
    wait(rt, |s| {
        s.today
            .source
            .as_ref()
            .is_some_and(|source| matches!(source.result, Some(Ok(_))))
    })?;
    for width in [390, 320, 280, 256, 205] {
        rt.set_viewport((width as f32, 400.), 1.);
        rt.set_keyboard_inset(220.);
        screenshot(rt, &dir.join(format!("today-cover-source-{width}.png")))?;
        visible_controls(rt, &["today-source-edit", "today-source-back"])?;
        let body = rt
            .presented("today-source-scroll")
            .context("Note contents")?
            .0;
        ensure!(
            body[3] >= 60. && body[1] + body[3] <= 180.5,
            "Source note hidden above the keyboard at {width}: {body:?}"
        );
    }
    rt.set_keyboard_inset(0.);
    rt.set_viewport((390., 800.), 1.);
    step(rt);
    press(rt, "today-source-back")?;
    press(rt, &key)?;
    press(rt, "today-cover-brief")?;
    rt.set_viewport((390., 430.), 1.);
    step(rt);
    press(rt, "today-cover-triage")?;
    rt.update(|_, tx| tx.scroll_to_bottom_instant("today-triage-scroll"));
    step(rt);
    press(rt, &last)?;
    screenshot(rt, &dir.join("today-cover-bottom-action.png"))?;
    visible_controls(
        rt,
        &[&last, &format!("{last}/done"), &format!("{last}/week")],
    )?;
    press(rt, &format!("{last}/done"))?;
    wait(rt, |s| {
        !s.today.pending && s.today.triage().is_some_and(|t| t.brief.is_empty())
    })?;
    visible_controls(rt, &["today-toast-undo", "today-toast-dismiss"])?;
    screenshot(rt, &dir.join("today-cover-undo.png"))?;
    ensure!(
        rt.find("today-undo").is_none(),
        "Duplicate Undo on the cover"
    );
    ensure!(
        rt.find("today-key-hints").is_none(),
        "Touch Done switched to keyboard navigation"
    );
    press(rt, "today-toast-undo")?;
    wait(rt, |s| {
        !s.today.pending && s.today.triage().is_some_and(|t| t.brief.len() == 1)
    })?;
    ensure!(rt.find("today-toast-undo").is_none());
    let done = format!("{last}/done");
    rt.update(|_, tx| tx.scroll_into_view_in("today-triage-scroll", &done));
    step(rt);
    return_on(rt, &done)?;
    wait(rt, |s| {
        !s.today.pending && s.today.triage().is_some_and(|t| t.brief.is_empty())
    })?;
    return_on(rt, "today-toast-undo")?;
    wait(rt, |s| {
        !s.today.pending && s.today.triage().is_some_and(|t| t.brief.len() == 1)
    })?;
    screenshot(rt, &dir.join("today-cover-keyboard-undo.png"))?;
    ensure!(
        crate::proof::focused(rt, &last),
        "Keyboard Undo must put the next shortcut on the restored item"
    );
    press(rt, "today-cover-brief")?;
    press(rt, "today-cover-triage")?;
    visible_controls(rt, &[&last])?;
    ensure!(rt.find(&format!("{last}/done")).is_some());
    rt.update(|_, tx| tx.focus("today-triage", true));
    for _ in 0..4 {
        step(rt);
    }
    ensure!(
        rt.find("today-key-hints").is_some(),
        "Hardware keyboard hints should return with keyboard focus"
    );
    println!(
        "PASS folded Today switches reading panes in one tap, preserves the selected item and opens its terminal"
    );
    Ok(())
}

pub(crate) fn engineering(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let hq = collie::hq::Worker::from_environment(|| {})?.context("Fixture HQ")?;
    let worker = hq.today(|| {})?;
    rt.update(|s, _| {
        s.today.worker = Some(worker);
        s.hq_worker = Some(hq);
    });
    rt.set_touch_controls(true);
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    rt.key(crate::proof::palette_chord());
    step(rt);
    rt.paste("engineering brief");
    step(rt);
    tap(rt, "palette-command/engineering/open")?;
    wait(rt, |s| s.today.open && s.today.engineering.page.is_some())?;
    ensure!(rt.state.today.engineering.page.as_ref().is_some_and(|page| {
        page.run.is_empty() && !page.running && page.stories.is_empty()
    }), "Opening Engineering from Command started research");
    tap(rt, "engineering/back")?;
    tap(rt, "engineering/switch")?;
    screenshot(rt, &dir.join("engineering-chooser.png"))?;
    tap(rt, "engineering/choose")?;
    let loaded = |s: &State| s.today.engineering.page.is_some();
    wait(rt, loaded)?;
    screenshot(rt, &dir.join("engineering-empty.png"))?;
    for width in [205., 256., 320., 390.] {
        rt.set_viewport((width, 800.), 1.0);
        step(rt);
        crate::proof::visible_controls(rt, &[
            "engineering/back", "engineering/edition", "engineering/saved",
            "engineering/ideas", "engineering/generate",
        ])?;
    }
    tap(rt, "engineering/generate")?;
    wait(rt, |s| s.today.engineering.page.as_ref().is_some_and(|page| page.running))?;
    tap(rt, "compact-today-terminal")?;
    rt.update(|s, _| s.today.engineering.check = Some(std::time::Instant::now()));
    step(rt);
    ensure!(rt.state.today.engineering.check.is_some(),
        "Today checked Engineering progress behind the mobile terminal");
    tap(rt, "compact-today-triage")?;
    step(rt);
    ensure!(rt.state.today.engineering.check.is_some(),
        "Today checked Engineering progress behind mobile Triage");
    tap(rt, "compact-today-brief")?;
    step(rt);
    ensure!(rt.state.today.engineering.check.is_none_or(|at| at > std::time::Instant::now()),
        "Returning to Engineering did not resume the overdue check");
    tap(rt, "engineering/back")?;
    step(rt);
    tap(rt, "engineering/switch")?;
    tap(rt, "engineering/choose")?;
    wait_for_edition(rt)?;
    screenshot(rt, &dir.join("engineering-phone.png"))?;
    crate::proof::visible_controls(rt, &["engineering/1/pick", "engineering/recommendations"])?;
    tap(rt, "engineering/recommendations")?;
    screenshot(rt, &dir.join("engineering-actions.png"))?;
    crate::proof::visible_controls(rt, &["engineering/1/evidence-0", "engineering/1/evidence-1", "engineering/1/prepare"])?;
    ensure!(rt.find("engineering/2/recommendation").is_none());
    tap(rt, "engineering/1/prepare")?;
    let launch = &rt.state.launch;
    ensure!(launch.open && !launch.pending && launch.cwd.text == "/work/collie"
        && launch.prompt.text.contains("ten patches")
        && launch.prompt.text.contains("missed defects")
        && launch.prompt.text.contains("https://example.org/releases/1")
        && launch.prompt.text.contains("https://example.org/releases/2"));
    screenshot(rt, &dir.join("engineering-prepare.png"))?;
    tap(rt, "launch-cancel")?;
    tap(rt, "engineering/recommendations")?;
    for width in [205., 256., 320., 390.] {
        rt.set_viewport((width, 800.), 1.0);
        step(rt);
        if width == 205. {
            screenshot(rt, &dir.join("engineering-narrow.png"))?;
        }
        crate::proof::visible_controls(rt, &[
            "engineering/generate", "engineering/1/source", "engineering/1/Save", "engineering/1/expand",
        ])?;
    }
    rt.set_viewport((320., 420.), 1.);
    rt.update(|_, tx| tx.focus("today-brief", true));
    step(rt);
    rt.key(Key::End.into());
    step(rt);
    crate::proof::visible_controls(rt, &["engineering/2/Save"])?;
    tap(rt, "engineering/2/Save")?;
    wait(rt, |s| s.today.engineering.pending.is_none())?;
    screenshot(rt, &dir.join("engineering-save-error.png"))?;
    crate::proof::visible_controls(rt, &["engineering/error", "engineering/reload"])?;
    tap(rt, "engineering/reload")?;
    wait(rt, |s| s.today.engineering.pending.is_none())?;
    ensure!(rt.find("engineering/reload").is_none());
    crate::proof::visible_controls(rt, &["engineering/2/Save"])?;
    rt.set_viewport((390., 800.), 1.);
    rt.update(|_, tx| tx.focus("today-brief", true));
    step(rt);
    rt.key(Key::Home.into());
    step(rt);
    tap(rt, "engineering/1/Save")?;
    wait(rt, |s| s.today.engineering.page.as_ref().is_some_and(|p| p.stories[0].saved))?;
    tap(rt, "engineering/1/expand")?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    crate::proof::visible_controls(rt, &["engineering/1/copy-link"])?;
    ensure!(rt.elements().iter().any(|e| e.text.as_deref() == Some("example.org")));
    screenshot(rt, &dir.join("engineering-expanded.png"))?;
    tap(rt, "engineering/1/copy-link")?;
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some("https://example.org/releases/1"));
    ensure!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Copied")));
    tap(rt, "engineering/1/Save idea")?;
    wait(rt, |s| s.today.engineering.page.as_ref().is_some_and(|p| p.stories[0].idea_saved))?;
    tap(rt, "engineering/1/More like this")?;
    wait(rt, |s| s.today.engineering.page.as_ref().is_some_and(|p| p.stories[0].rating == 1))?;
    tap(rt, "engineering/ideas")?;
    wait_for_edition(rt)?;
    screenshot(rt, &dir.join("engineering-ideas.png"))?;
    tap(rt, "engineering/saved")?;
    wait_for_edition(rt)?;
    rt.set_viewport((1440.0, 900.0), 1.0);
    rt.set_touch_controls(false);
    step(rt);
    screenshot(rt, &dir.join("engineering-saved-desktop.png"))?;
    tap(rt, "engineering/1/Saved")?;
    wait(rt, |s| s.today.engineering.page.as_ref().is_some_and(|p| p.stories.is_empty()))?;
    ensure!(rt.find("engineering/1/card").is_none(), "Removed story remained on the saved page");
    tap(rt, "engineering/back")?;
    ensure!(rt.find("engineering/switch").is_some());
    tap(rt, "engineering/switch")?;
    tap(rt, "engineering/choose")?;
    wait_for_edition(rt)?;
    tap(rt, "engineering/Earlier")?;
    wait_for_edition(rt)?;
    tap(rt, "engineering/Later")?;
    wait_for_edition(rt)?;
    crate::proof::visible_controls(rt, &["engineering/generate"])?;
    tap(rt, "engineering/Earlier")?;
    wait_for_edition(rt)?;
    tap(rt, "engineering/1/expand")?;
    tap(rt, "engineering/1/discuss")?;
    ensure!(rt.state.launch.open && !rt.state.launch.pending
        && rt.state.launch.prompt.text.contains("https://example.org/releases/1"),
        "Discuss must prepare an editable prompt with the source");
    println!("PASS manual generation, return, saved stories, ideas, feedback and discussion draft");
    Ok(())
}

fn wait_for_edition(rt: &mut Runtime<State>) -> Result<()> {
    wait(rt, |s| s.today.engineering.page.as_ref().is_some_and(|p| !p.stories.is_empty()))
}
