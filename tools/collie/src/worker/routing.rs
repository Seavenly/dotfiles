//! A single wire boundary for Rex IDs. Only snapshots and successful replies
//! carry server-qualified IDs. Commands never cross the boundary partially.
use super::*;
use crate::{
    backend::{Layout, PanePlacement},
    server_id::{local, qualify, server_of},
};
use anyhow::ensure;

pub(super) fn qualify_target(server: &str, mut target: Target) -> Target {
    if !server.is_empty() {
        tag(server, &mut target);
    }
    target
}

fn tag(server: &str, target: &mut Target) {
    target.session = qualify(server, &target.session);
    target.block = qualify(server, &target.block);
}

fn tag_layout(server: &str, layout: &mut Layout) {
    if let Some(block) = &mut layout.block_id {
        *block = qualify(server, block);
    }
    if let Some(split) = &mut layout.split {
        split.split_id = qualify(server, &split.split_id);
        tag_layout(server, &mut split.before);
        tag_layout(server, &mut split.after);
    }
}

pub(super) fn tag_sessions(server: &str, sessions: &mut [Session]) {
    if server.is_empty() {
        return;
    }
    for session in sessions {
        session.session_id = qualify(server, &session.session_id);
        for block in &mut session.blocks {
            block.block_id = qualify(server, &block.block_id);
            if let Some(window) = &mut block.window_id {
                *window = qualify(server, window);
            }
        }
        for window in &mut session.windows {
            window.window_id = qualify(server, &window.window_id);
            if let Some(block) = &mut window.focused_block_id {
                *block = qualify(server, block);
            }
            for layer in &mut window.layers {
                layer.layer_id = qualify(server, &layer.layer_id);
                if let Some(layout) = &mut layer.layout {
                    tag_layout(server, layout);
                }
            }
        }
    }
}

pub(super) fn tag_views(server: &str, state: &mut Snapshot) {
    if server.is_empty() {
        return;
    }
    if let Some(target) = &mut state.selected {
        tag(server, target);
    }
    if let Some(frame) = &mut state.frame {
        tag(server, &mut frame.target);
    }
    if let Some(route) = &mut state.review.agent_route {
        tag(server, &mut route.target);
    }
    if let Some(Ok(frame)) = &mut state.review.agent {
        tag(server, &mut frame.target);
    }
    if let Some(Ok(frame)) = &mut state.review.tuicr {
        tag(server, &mut frame.target);
    }
    if let Some(companion) = &mut state.companion {
        tag(server, &mut companion.target);
        if let Ok(frame) = &mut companion.output {
            tag(server, &mut frame.target);
        }
    }
    state.split_panes = std::mem::take(&mut state.split_panes)
        .into_iter()
        .map(|(target, mut output)| {
            if let Ok(frame) = &mut output {
                tag(server, &mut frame.target);
            }
            (qualify_target(server, target), output)
        })
        .collect();
    if let Some(cached) = &mut state.cached_sessions {
        tag_sessions(server, Arc::make_mut(cached));
    }
}

fn strip(server: &str, id: &mut String) -> Result<()> {
    ensure!(
        server_of(id) == server && !local(id).is_empty(),
        "Choose a destination on the active Rex server."
    );
    if !server.is_empty() {
        *id = local(id).to_owned();
    }
    Ok(())
}

pub(super) fn strip_target(server: &str, target: &mut Target) -> Result<()> {
    strip(server, &mut target.session)?;
    strip(server, &mut target.block)
}

fn strip_layout(server: &str, change: &mut LayoutChange) -> Result<()> {
    let id = |value: &mut String| strip(server, value);
    match change {
        LayoutChange::ResizeSplit { boundary, .. } => {
            id(&mut boundary.session)?;
            id(&mut boundary.id)?;
            id(&mut boundary.before)?;
            id(&mut boundary.after)
        }
        LayoutChange::ResizeFloating {
            session,
            window,
            layer,
            ..
        } => {
            id(session)?;
            id(window)?;
            id(layer)
        }
        LayoutChange::SetFloatingMinimized { session, layer, .. } => {
            id(session)?;
            id(layer)
        }
        LayoutChange::MovePane {
            target,
            window,
            placement,
        } => {
            strip_target(server, target)?;
            id(window)?;
            match placement {
                PanePlacement::Dock { anchor, .. } | PanePlacement::Beside(anchor) => id(anchor),
                PanePlacement::Float => Ok(()),
            }
        }
        LayoutChange::SwapPanes {
            target,
            window,
            other,
        } => {
            strip_target(server, target)?;
            id(window)?;
            id(other)
        }
        LayoutChange::ReorderTab {
            session,
            window,
            before,
        } => {
            id(session)?;
            id(window)?;
            if let Some(before) = before {
                id(before)?;
            }
            Ok(())
        }
    }
}

// These actions use only an explicit address. Never include terminal input,
// preview, ownership, shell creation, or an implicit per-server undo here.
pub(super) fn catalog_owner(command: &Command) -> Option<&str> {
    let session = match command {
        Command::Close(t)
        | Command::CloseWithUndo(t)
        | Command::TransferWindow { source: t, .. }
        | Command::SetLabel {
            target: LabelTarget::Block(t),
            ..
        } => &t.session,
        Command::SetLabel {
            target: LabelTarget::Window { session, .. } | LabelTarget::Session(session),
            ..
        }
        | Command::Layout(LayoutChange::ReorderTab { session, .. }, _)
        | Command::MoveSession { session, .. } => session,
        _ => return None,
    };
    Some(server_of(session))
}

pub(super) fn localize(server: &str, command: &mut Command) -> Result<()> {
    use Command::*;
    let target = |value: &mut Target| strip_target(server, value);
    let id = |value: &mut String| strip(server, value);
    match command {
        QueuedMotion(_) => anyhow::bail!("Motion samples must be routed before queuing"),
        Reconnect
        | UndoClose(_)
        | CreateShell {
            place: ShellPlace::NewSpace(_),
            ..
        }
        | Companion(None)
        | ReviewTuicr(None)
        | ReviewAgent(None) => Ok(()),
        #[cfg(feature = "client")]
        UploadFile { target: t, .. } | Forward { target: t, .. } | Download { target: t, .. } => {
            target(t)
        }
        Inspect { target: t, .. }
        | Select(t, _)
        | Close(t)
        | CloseWithUndo(t)
        | Resize(t, ..)
        | TakeTerminalSize { target: t, .. }
        | RequestTerminalSize(t, ..)
        | CreateShell {
            place: ShellPlace::Split { anchor: t, .. },
            ..
        }
        | SetLabel {
            target: LabelTarget::Block(t),
            ..
        }
        | TerminalViewport { target: t, .. }
        | PassiveViewport { target: t, .. }
        | Input(t, ..)
        | Selection(t, ..)
        | TerminalSearch(t, ..)
        | Companion(Some(t))
        | ReviewTuicr(Some(t))
        | ReviewTuicrControl { target: t, .. }
        | ReviewTuicrInput(t, ..)
        | ReviewTuicrViewport(t, ..)
        | ReviewTuicrSelection(t, ..)
        | ReviewTuicrSearch(t, ..)
        | ReviewTuicrResize(t, ..)
        | ReviewTuicrRelease(t)
        | PrepareReviewQuestion {
            destination: ReviewQuestionDestination::Terminal { target: t, .. },
            ..
        } => target(t),
        ReviewAgent(Some(route))
        | ReviewAgentInput(route, ..)
        | ReviewAgentResize(route, ..)
        | ReviewAgentViewport(route, ..)
        | ReviewAgentSelection(route, ..)
        | ReviewAgentSearch(route, ..)
        | PrepareReviewQuestion {
            destination: ReviewQuestionDestination::Review(route),
            ..
        } => target(&mut route.target),
        ShowPanes { active, targets } => {
            if let Some(active) = active {
                target(active)?;
            }
            targets.iter_mut().try_for_each(target)
        }
        CreateShell {
            place: ShellPlace::Session(session),
            ..
        }
        | SetLabel {
            target: LabelTarget::Session(session),
            ..
        } => id(session),
        SetLabel {
            target: LabelTarget::Window { session, window },
            ..
        } => {
            id(session)?;
            id(window)
        }
        TransferWindow {
            source,
            window,
            destination,
            ..
        } => {
            target(source)?;
            id(window)?;
            id(destination)
        }
        MoveSession {
            session, neighbor, ..
        } => {
            id(session)?;
            id(neighbor)
        }
        Layout(change, _) => strip_layout(server, change),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_window_addresses_round_trip_without_touching_display_text() {
        let mut sessions:Vec<Session> = serde_json::from_value(json!([{
            "session_id":"space", "label":"space",
            "blocks":[{"block_id":"left","window_id":"window","title":"left"}],
            "windows":[{"window_id":"window","focused_block_id":"left","layers":[
                {"layer_id":"layer","kind":"tiled","layout":{
                    "rect":[0,0,1,1],"split":{"split_id":"divider","direction":"horizontal","ratio":0.5,
                        "before":{"rect":[0,0,0.5,1],"block_id":"left"},
                        "after":{"rect":[0.5,0,0.5,1],"block_id":"right"}
                    }
                }}
            ]}]
        }])).unwrap();
        let original = sessions[0].clone();
        tag_sessions("work", &mut sessions);
        let session = &sessions[0];
        assert_eq!(session.label, "space");
        let window = &session.windows[0];
        assert_eq!(
            session.blocks[0].window_id.as_deref(),
            Some(window.window_id.as_str())
        );
        assert_eq!(session.blocks[0].title, "left");
        assert_eq!(
            window.focused_block_id.as_deref(),
            Some(session.blocks[0].block_id.as_str())
        );
        assert_eq!(window.layers[0].layer_id, qualify("work", "layer"));
        let boundary = window
            .tiled()
            .unwrap()
            .split
            .as_ref()
            .unwrap()
            .boundary(&session.session_id)
            .unwrap();
        assert_eq!(boundary.after, qualify("work", "right"));
        let mut change = LayoutChange::ResizeSplit {
            boundary,
            ratio: 0.6,
        };
        strip_layout("work", &mut change).unwrap();
        let LayoutChange::ResizeSplit { boundary, .. } = change else {
            unreachable!()
        };
        assert_eq!(
            Some(boundary),
            original.windows[0]
                .tiled()
                .unwrap()
                .split
                .as_ref()
                .unwrap()
                .boundary(&original.session_id)
        );
    }

    #[test]
    fn mixed_server_moves_selects_and_input_are_rejected() {
        let target = Target {
            session: qualify("work", "space"),
            block: "other".to_owned(),
        };
        let mut select = Command::Select(target.clone(), 1);
        assert!(localize("work", &mut select).is_err());
        let mut input = Command::Input(target, json!({}).into(), 1, InputRequirement::Frame);
        assert!(localize("", &mut input).is_err());
        let (reply, _) = oneshot::channel();
        let mut reorder = Command::MoveSession {
            session: qualify("work", "space"),
            neighbor: qualify("home", "other"),
            after: false,
            reply,
        };
        assert!(localize("work", &mut reorder).is_err());
        let mut change = LayoutChange::ReorderTab {
            session: qualify("work", "space"),
            window: qualify("work", "window"),
            before: Some("other".to_owned()),
        };
        assert!(strip_layout("work", &mut change).is_err());
    }
}
