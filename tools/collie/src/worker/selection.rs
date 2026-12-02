use crate::backend::{Block, Session, Target, Window};

pub(super) fn locate<'a>(
    sessions: &'a [Session],
    target: &Target,
) -> Option<(&'a Session, &'a Block)> {
    let session = sessions
        .iter()
        .find(|session| session.session_id == target.session)?;
    let block = session
        .blocks
        .iter()
        .find(|block| block.block_id == target.block && block.terminal())?;
    Some((session, block))
}

pub(super) fn replacement(
    previous: &[Session],
    current: &[Session],
    origin: Option<&Target>,
) -> Option<Target> {
    if let Some(origin) = origin {
        // Rex keeps a block's identity when its window moves between spaces.
        if let Some(target) = exact_block(current, &origin.block) {
            return Some(target);
        }
        if let Some(session) = current
            .iter()
            .find(|session| session.session_id == origin.session)
            && let Some(block) = nearby(previous, session, origin)
        {
            return Some(address(session, block));
        }
    }
    current.iter().find_map(|session| {
        session
            .blocks
            .iter()
            .find(|block| block.terminal())
            .map(|block| address(session, block))
    })
}

fn exact_block(sessions: &[Session], id: &str) -> Option<Target> {
    let mut matches = sessions
        .iter()
        .flat_map(|session| session.blocks.iter().map(move |block| (session, block)))
        .filter(|(_, block)| block.block_id == id && block.terminal());
    let (session, block) = matches.next()?;
    matches.next().is_none().then(|| address(session, block))
}

fn address(session: &Session, block: &Block) -> Target {
    Target {
        session: session.session_id.clone(),
        block: block.block_id.clone(),
    }
}

fn nearby<'a>(previous: &[Session], current: &'a Session, origin: &Target) -> Option<&'a Block> {
    let terminal = |block: &&Block| block.terminal();
    let neighbor = locate(previous, origin).and_then(|(session, old)| {
        let window = old.window_id.as_ref()?;
        let index = session
            .windows
            .iter()
            .position(|candidate| &candidate.window_id == window);
        let peers = || {
            current
                .blocks
                .iter()
                .filter(terminal)
                .filter(|block| block.window_id.as_ref() == Some(window))
        };
        if let Some(old_window) = index.and_then(|index| session.windows.get(index))
            && let Some(layout) = old_window.visible_layout_for(&origin.block)
            && let Some(id) = layout.nearest_sibling(&origin.block, |id| {
                peers().any(|block| block.block_id == id)
            })
        {
            return peers().find(|block| block.block_id == id);
        }
        peers().next().or_else(|| {
            let index = index?;
            session.windows[index + 1..]
                .iter()
                .chain(session.windows[..index].iter().rev())
                .filter_map(|previous| {
                    current
                        .windows
                        .iter()
                        .find(|window| window.window_id == previous.window_id)
                })
                .find_map(|window| window_terminal(current, window))
        })
    });
    neighbor.or_else(|| current.blocks.iter().find(terminal))
}

fn window_terminal<'a>(session: &'a Session, window: &Window) -> Option<&'a Block> {
    let mut blocks = session
        .blocks
        .iter()
        .filter(|block| block.terminal() && block.window_id.as_ref() == Some(&window.window_id));
    blocks
        .clone()
        .find(|block| window.focused_block_id.as_ref() == Some(&block.block_id))
        .or_else(|| blocks.next())
}
