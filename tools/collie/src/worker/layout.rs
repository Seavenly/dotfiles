use super::Wake;
use crate::backend::{Backend, PanePlacement, SplitBoundary, Target};
use anyhow::Result;
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

#[derive(Debug)]
pub enum Change {
    ResizeSplit {
        boundary: SplitBoundary,
        ratio: f32,
    },
    ResizeFloating {
        session: String,
        window: String,
        layer: String,
        previous: [f32; 4],
        bounds: [f32; 4],
    },
    SetFloatingMinimized {
        session: String,
        layer: String,
        minimized: bool,
    },
    MovePane {
        target: Target,
        window: String,
        placement: PanePlacement,
    },
    SwapPanes {
        target: Target,
        window: String,
        other: String,
    },
    ReorderTab {
        session: String,
        window: String,
        before: Option<String>,
    },
}

impl Change {
    async fn apply(self, socket: &str) -> Result<u64> {
        let mut client = Backend::connect(socket).await?;
        match self {
            Self::ResizeSplit { boundary, ratio } => client.resize_split(&boundary, ratio).await,
            Self::ResizeFloating {
                session,
                window,
                layer,
                previous,
                bounds,
            } => {
                client
                    .resize_floating(&session, &window, &layer, previous, bounds)
                    .await
            }
            Self::SetFloatingMinimized {
                session,
                layer,
                minimized,
            } => {
                client
                    .set_floating_minimized(&session, &layer, minimized)
                    .await
            }
            Self::MovePane {
                target,
                window,
                placement,
            } => client.move_pane(&target, &window, placement).await,
            Self::SwapPanes {
                target,
                window,
                other,
            } => client.swap_panes(&target, &window, &other).await,
            Self::ReorderTab {
                session,
                window,
                before,
            } => {
                client
                    .move_window(&session, &window, before.as_deref())
                    .await
            }
        }
    }
}

type Reply = oneshot::Sender<Result<u64, String>>;

pub(super) struct Worker {
    requests: mpsc::Sender<(Change, Reply)>,
    task: JoinHandle<()>,
    wake: Wake,
}

impl Worker {
    pub fn start(socket: &str, refresh_catalog: impl Fn() + Send + 'static, wake: Wake) -> Self {
        let socket = socket.to_owned();
        let (requests, mut jobs) = mpsc::channel::<(Change, Reply)>(4);
        let on_result = wake.clone();
        // Apply pane and tab changes in order without holding the PTY input
        // connection. Dropping this worker ends both the active and queued jobs.
        let task = tokio::spawn(async move {
            while let Some((change, reply)) = jobs.recv().await {
                if reply.is_closed() {
                    continue;
                }
                let result = change
                    .apply(&socket)
                    .await
                    .map_err(|error| format!("{error:#}"));
                refresh_catalog();
                if reply.send(result).is_ok() {
                    on_result();
                }
            }
        });
        Self {
            requests,
            task,
            wake,
        }
    }

    pub fn submit(&self, change: Change, reply: Reply) {
        let (reply, message) = match self.requests.try_send((change, reply)) {
            Ok(()) => return,
            Err(mpsc::error::TrySendError::Full((_, reply))) => {
                (reply, "Rex is finishing other layout changes. Try again.")
            }
            Err(mpsc::error::TrySendError::Closed((_, reply))) => (
                reply,
                "Rex could not start the layout change. Reconnect and try again.",
            ),
        };
        if reply.send(Err(message.into())).is_ok() {
            (self.wake)();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}
