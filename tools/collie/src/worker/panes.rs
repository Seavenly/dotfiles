use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use tokio::{sync::Notify, task::JoinHandle};

use crate::protocol::Endpoint;
use crate::{backend::Target, terminal_screen::TerminalFrame};

use super::{ViewportChange, readers::PreviewReader};

pub(super) type Frames = HashMap<Target, Result<TerminalFrame, String>>;

struct WatchedPane {
    reader: PreviewReader,
    watcher: JoinHandle<()>,
}

impl Drop for WatchedPane {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

pub(super) struct PaneReaders {
    endpoint: Endpoint,
    changed: Arc<Notify>,
    panes: HashMap<Target, WatchedPane>,
}

impl PaneReaders {
    pub(super) fn new(endpoint: &Endpoint, changed: Arc<Notify>) -> Self {
        Self {
            endpoint: endpoint.clone(),
            changed,
            panes: HashMap::new(),
        }
    }

    pub(super) fn set(&mut self, targets: Vec<Target>, frames: &mut Frames) {
        let targets: HashSet<_> = targets.into_iter().take(super::MAX_PASSIVE_PANES).collect();
        self.panes.retain(|target, _| targets.contains(target));
        frames.retain(|target, _| targets.contains(target));
        for target in targets {
            self.panes.entry(target.clone()).or_insert_with(|| {
                let notice = self.changed.clone();
                let copy_notice = notice.clone();
                let reader = PreviewReader::start(
                    &self.endpoint,
                    Arc::new(move || copy_notice.notify_one()),
                );
                let mut watched = reader.frames.clone();
                let watcher = tokio::task::spawn_local(async move {
                    while watched.changed().await.is_ok() {
                        notice.notify_one();
                    }
                });
                reader.select(Some(target));
                WatchedPane { reader, watcher }
            });
        }
    }

    pub(super) fn read(&mut self, frames: &mut Frames) {
        for (target, pane) in &mut self.panes {
            if pane.reader.frames.has_changed().unwrap_or(false) {
                let update = pane.reader.frames.borrow_and_update().clone();
                if let Some((epoch, output)) = update
                    && epoch == pane.reader.epoch()
                    && !output.as_ref().is_ok_and(|frame| &frame.target != target)
                {
                    frames.insert(target.clone(), output);
                }
            }
        }
    }

    pub(super) fn viewport(&self, target: &Target, change: ViewportChange) {
        if let Some(pane) = self.panes.get(target) {
            pane.reader.viewport(change);
        }
    }
}
