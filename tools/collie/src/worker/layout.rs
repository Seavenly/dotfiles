use super::Wake;
use crate::backend::{Backend, PanePlacement, SplitBoundary, Target};
use crate::protocol::Endpoint;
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
    async fn apply(self, client: &mut Backend) -> Result<u64> {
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

pub(super) enum Job {
    Revision(Change, Reply),
    ReorderSpace {
        session: String,
        neighbor: String,
        after: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    TransferTab {
        server: String,
        source: Target,
        window: String,
        destination: String,
        reply: oneshot::Sender<Result<Target, String>>,
    },
}

impl Job {
    fn is_closed(&self) -> bool {
        match self {
            Self::Revision(_, reply) => reply.is_closed(),
            Self::ReorderSpace { reply, .. } => reply.is_closed(),
            Self::TransferTab { reply, .. } => reply.is_closed(),
        }
    }

    fn reject(self, message: String) -> bool {
        match self {
            Self::Revision(_, reply) => reply.send(Err(message)).is_ok(),
            Self::ReorderSpace { reply, .. } => reply.send(Err(message)).is_ok(),
            Self::TransferTab { reply, .. } => reply.send(Err(message)).is_ok(),
        }
    }

    async fn apply(self, endpoint: &Endpoint, refresh_catalog: &(impl Fn() + Sync)) -> bool {
        let mut client = match Backend::connect_endpoint(endpoint).await {
            Ok(client) => client,
            Err(error) => {
                refresh_catalog();
                return self.reject(format!("{error:#}"));
            }
        };
        match self {
            Self::Revision(change, reply) => {
                let result = change.apply(&mut client).await;
                finish(reply, result, refresh_catalog)
            }
            Self::ReorderSpace {
                session,
                neighbor,
                after,
                reply,
            } => {
                let result = client.move_session(&session, &neighbor, after).await;
                finish(reply, result, refresh_catalog)
            }
            Self::TransferTab {
                server,
                source,
                window,
                destination,
                reply,
            } => {
                let result = client
                    .transfer_window(&source, &window, destination)
                    .await
                    .map(|target| super::routing::qualify_target(&server, target));
                finish(reply, result, refresh_catalog)
            }
        }
    }
}

fn finish<T>(
    reply: oneshot::Sender<Result<T, String>>,
    result: Result<T>,
    refresh_catalog: &impl Fn(),
) -> bool {
    refresh_catalog();
    reply
        .send(result.map_err(|error| format!("{error:#}")))
        .is_ok()
}

pub(super) struct Worker {
    requests: mpsc::Sender<Job>,
    task: JoinHandle<()>,
    wake: Wake,
}

impl Worker {
    pub fn start(
        endpoint: &Endpoint,
        refresh_catalog: impl Fn() + Send + Sync + 'static,
        wake: Wake,
    ) -> Self {
        let endpoint = endpoint.clone();
        let (requests, mut jobs) = mpsc::channel::<Job>(4);
        let on_result = wake.clone();
        // Apply layout changes in order without holding the PTY input
        // connection. Dropping this worker ends both the active and queued jobs.
        let task = tokio::spawn(async move {
            while let Some(job) = jobs.recv().await {
                if !job.is_closed() && job.apply(&endpoint, &refresh_catalog).await {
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

    pub fn submit(&self, job: Job) {
        let (job, message) = match self.requests.try_send(job) {
            Ok(()) => return,
            Err(mpsc::error::TrySendError::Full(job)) => {
                (job, "Rex is finishing other layout changes. Try again.")
            }
            Err(mpsc::error::TrySendError::Closed(job)) => (
                job,
                "Rex could not start the layout change. Reconnect and try again.",
            ),
        };
        if job.reject(message.into()) {
            (self.wake)();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}
