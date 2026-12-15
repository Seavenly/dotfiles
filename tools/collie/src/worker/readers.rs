//! Read-only connections keep terminal output and metadata off the input lane.
use super::{
    SearchAction, SelectionAction, ViewportChange, Wake,
    catalog::{self, Read},
};
use crate::{
    backend::{Backend, Session, Target, catalog::Reader},
    protocol::Endpoint,
    terminal_screen::{TerminalFrame, TerminalScreen},
    terminal_stream::TerminalStream,
};
use anyhow::Result;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::Instant,
};

type Catalog = Option<(u64, Read, Result<Arc<[Session]>, String>)>;
type Preview = Option<(u64, Result<TerminalFrame, String>)>;

const OUTPUT_FRAME_INTERVAL: Duration = Duration::from_millis(16);
const SCROLL_FRAME_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Clone, Default)]
struct Request {
    epoch: u64,
    target: Option<Target>,
    scroll: isize,
    scroll_reset: u64,
    scroll_row: Option<usize>,
    search: Option<SearchRequest>,
}

#[derive(Clone)]
struct SearchRequest {
    revision: u64,
    text: Arc<str>,
    movement: isize,
}

pub(super) struct Readers {
    pub catalog: watch::Receiver<Catalog>,
    pub preview: PreviewReader,
    catalog_request: watch::Sender<u64>,
    task: JoinHandle<()>,
}
impl Drop for Readers {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Readers {
    pub fn start(endpoint: &Endpoint, wake: Wake) -> Self {
        let (catalog_request, requests) = watch::channel(0);
        let (catalog_output, catalog) = watch::channel(None);
        let catalog_task = tokio::spawn(catalog_loop(endpoint.clone(), requests, catalog_output));
        Self {
            catalog,
            preview: PreviewReader::start_with_scroll_edge(endpoint, wake, true),
            catalog_request,
            task: catalog_task,
        }
    }
    pub fn catalog_epoch(&self) -> u64 {
        *self.catalog_request.borrow()
    }
    pub fn refresh_catalog(&self) {
        self.catalog_request.send_modify(|r| *r += 1);
    }

    pub fn catalog_refresher(&self) -> impl Fn() + Send + Sync + 'static {
        let requests = self.catalog_request.clone();
        move || requests.send_modify(|r| *r += 1)
    }
}

pub(super) struct PreviewReader {
    pub frames: watch::Receiver<Preview>,
    request: watch::Sender<Request>,
    selection: mpsc::Sender<(u64, SelectionAction)>,
    task: JoinHandle<()>,
}

impl Drop for PreviewReader {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl PreviewReader {
    pub fn start(endpoint: &Endpoint, wake: Wake) -> Self {
        Self::start_with_scroll_edge(endpoint, wake, false)
    }

    fn start_with_scroll_edge(endpoint: &Endpoint, wake: Wake, scroll_edge: bool) -> Self {
        let (request, requests) = watch::channel(Request::default());
        let (output, frames) = watch::channel(None);
        let (selection, actions) = mpsc::channel(64);
        let task = tokio::task::spawn_local(preview_loop(
            endpoint.clone(),
            requests,
            output,
            actions,
            wake,
            scroll_edge,
        ));
        Self {
            frames,
            request,
            selection,
            task,
        }
    }

    pub fn select(&self, target: Option<Target>) {
        let epoch = self.request.borrow().epoch + 1;
        self.request.send_replace(Request {
            epoch,
            target,
            ..Request::default()
        });
    }
    pub fn viewport(&self, change: ViewportChange) {
        match change {
            ViewportChange::Scroll(delta) => self.scroll(delta),
            ViewportChange::Live => self.scroll_to_bottom(),
            ViewportChange::Row(row) => self.scroll_to(Some(row)),
        }
    }
    pub fn scroll(&self, delta: isize) {
        self.request
            .send_modify(|r| r.scroll = r.scroll.saturating_add(delta));
    }
    pub fn selection(&self, action: SelectionAction) {
        let _ = self.selection.try_send((self.epoch(), action));
    }

    pub fn search(&self, action: SearchAction) {
        self.request.send_modify(|request| match action {
            SearchAction::Query { revision, text } => {
                request.search = (!text.is_empty()).then_some(SearchRequest {
                    revision,
                    text: text.into(),
                    movement: 0,
                });
            }
            SearchAction::Move(delta) => {
                if let Some(query) = &mut request.search {
                    query.movement = query.movement.saturating_add(delta);
                }
            }
            SearchAction::Close => request.search = None,
        });
    }

    pub fn scroll_to_bottom(&self) {
        self.scroll_to(None);
    }
    fn scroll_to(&self, row: Option<usize>) {
        self.request.send_modify(|r| {
            r.scroll_reset = r.scroll_reset.wrapping_add(1);
            r.scroll_row = row;
            r.scroll = 0;
        });
    }
    pub fn epoch(&self) -> u64 {
        self.request.borrow().epoch
    }

    pub async fn with_live_frames<F: Future>(
        &self,
        target: &Target,
        operation: F,
        mut show: impl FnMut(TerminalFrame),
    ) -> F::Output {
        let epoch = self.epoch();
        // Successful PTY output can precede a delayed control reply. Leave errors
        // and recovery to the main receiver, which can also update Rex control.
        let mut frames = self.frames.clone();
        tokio::pin!(operation);
        loop {
            tokio::select! {
                biased;
                result = &mut operation => return result,
                Ok(()) = frames.changed() => {
                    let update = frames.borrow_and_update().clone();
                    if let Some((current, Ok(frame))) = update
                        && current == epoch && frame.target == *target
                    {
                        show(frame);
                    }
                }
            }
        }
    }
}

async fn catalog_loop(
    endpoint: Endpoint,
    mut requests: watch::Receiver<u64>,
    output: watch::Sender<Catalog>,
) {
    let mut backend = None;
    let initial_retry = Duration::from_millis(450);
    let mut retry = initial_retry;
    #[cfg(all(target_os = "android", collie_webview))]
    let mut interest = crate::android_host::catalog_interest();
    #[cfg(not(all(target_os = "android", collie_webview)))]
    let (_foreground, mut interest) = watch::channel(crate::polling::Interest {
        visible: true,
        alerts: false,
    });
    let mut delay = Duration::ZERO;
    while let Some(scope) = catalog::next(&mut requests, &mut interest, delay).await {
        // Do not consume a mutation arriving after the timer won the race.
        // Leaving it unseen lets the cancellation branch below supersede us.
        let epoch = *requests.borrow();
        let result = tokio::select! {
            result = async {
                if backend.is_none() {
                    backend = Some(Reader::new(Backend::connect_endpoint(&endpoint).await?));
                }
                let reader = backend.as_mut().expect("connected catalog");
                let read = if !cfg!(target_os = "android") && scope == Read::Poll {
                    Read::Workspace
                } else {
                    scope
                };
                reader.read(read).await
            } => result,
            changed = requests.changed() => {
                if changed.is_err() {
                    return;
                }
                // A mutation has superseded this read. The abandoned socket
                // could still contain replies from the cancelled request.
                backend = None;
                // changed() consumed the request. Preserve the full refresh
                // even if the Activity stopped during the cancelled read.
                requests.mark_changed();
                continue;
            }
        }
        .map_err(|e: anyhow::Error| format!("{e:#}"));
        let failed = result.is_err();
        if output.send(Some((epoch, scope, result))).is_err() {
            return;
        }
        delay = if failed {
            backend = None;
            let delay = retry;
            retry = (retry * 2).min(Duration::from_secs(8));
            delay
        } else {
            retry = initial_retry;
            crate::polling::current().catalog()
        };
    }
}

async fn preview_loop(
    endpoint: Endpoint,
    mut requests: watch::Receiver<Request>,
    output: watch::Sender<Preview>,
    mut actions: mpsc::Receiver<(u64, SelectionAction)>,
    wake: Wake,
    scroll_edge: bool,
) {
    loop {
        let request = requests.borrow_and_update().clone();
        let mut selection = requests.clone();
        if let Some(target) = &request.target {
            let result = tokio::select! {
                result = preview(&endpoint, &request, target, &mut requests, &output, &mut actions, &wake, scroll_edge) => result,
                _ = selection.wait_for(|next| next.epoch != request.epoch) => continue,
            };
            if let Err(error) = result
                && output
                    .send(Some((request.epoch, Err(format!("{error:#}")))))
                    .is_err()
            {
                return;
            }
        }
        if requests
            .wait_for(|next| next.epoch != request.epoch)
            .await
            .is_err()
        {
            return;
        }
    }
}

async fn preview(
    endpoint: &Endpoint,
    initial: &Request,
    target: &Target,
    requests: &mut watch::Receiver<Request>,
    output: &watch::Sender<Preview>,
    actions: &mut mpsc::Receiver<(u64, SelectionAction)>,
    wake: &Wake,
    scroll_edge: bool,
) -> Result<()> {
    let mut backend = Backend::connect_endpoint(endpoint).await?;
    let mut stream = TerminalStream::connect_endpoint(endpoint, &mut backend, target).await?;
    // session.attach keeps delivering events on the preview control socket.
    // A full russh channel can block every channel on this SSH connection.
    let snapshot = {
        let pending = stream.initial_snapshot();
        tokio::pin!(pending);
        loop {
            tokio::select! {
                result = &mut pending => break result?,
                event = backend.control.service_idle() => event?,
            }
        }
    };
    let mut screen = TerminalScreen::restore(snapshot, stream.nonce)?;
    screen.set_scroll_edge(scroll_edge);
    let mut last_request = initial.clone();
    let mut frame = screen.frame(target)?;
    output.send(Some((initial.epoch, Ok(frame.clone()))))?;
    let mut next_frame = Instant::now() + OUTPUT_FRAME_INTERVAL;
    let mut dirty = false;
    loop {
        tokio::select! {
            event = backend.control.service_idle() => event?,
            bytes = stream.read() => {
                screen.feed(&bytes?)?;
                dirty = true;
            }
            changed = requests.changed() => {
                changed?;
                let request = requests.borrow_and_update().clone();
                if request.epoch != initial.epoch {
                    return Ok(());
                }
                let mut scrolled = false;
                let previous_scroll = if last_request.scroll_reset != request.scroll_reset {
                    if let Some(row) = request.scroll_row {
                        screen.scroll_to_row(row);
                        scrolled = true;
                    } else {
                        // An ordinary key requests live output, even when the
                        // viewport is already there. Keep its frame interval
                        // available for the PTY's actual response.
                        dirty |= screen.follow_live()?;
                    }
                    0
                } else {
                    last_request.scroll
                };
                let scroll = request.scroll.saturating_sub(previous_scroll);
                if scroll != 0 {
                    screen.scroll(scroll);
                    scrolled = true;
                }
                if scrolled {
                    // Publish local viewport changes before the next display frame.
                    // Leave a short window to combine batched touch samples.
                    next_frame = next_frame.min(Instant::now() + SCROLL_FRAME_INTERVAL);
                    dirty = true;
                }
                let search_revision = |request: &Request| request.search.as_ref().map(|query| query.revision);
                if search_revision(&request) != search_revision(&last_request) {
                    screen.set_search(request.search.as_ref().map(|query| (query.revision, query.text.as_ref())));
                    dirty = true;
                }
                if let Some(query) = &request.search {
                    let previous_movement = last_request.search.as_ref()
                        .filter(|old| old.revision == query.revision)
                        .map_or(0, |same_query| same_query.movement);
                    let movement = query.movement.saturating_sub(previous_movement);
                    if movement != 0 {
                        screen.navigate_search(movement);
                        dirty = true;
                    }
                }
                last_request = request;
            }
            action = actions.recv() => {
                let Some((epoch, action)) = action else { return Ok(()) };
                if epoch == initial.epoch {
                    match action {
                        SelectionAction::Pointer(event) => {
                            if screen.select(event).is_err() {
                                screen.cancel_selection();
                            }
                            dirty = true;
                        }
                        SelectionAction::Copy(reply) => {
                            let result = screen.copy_selection().map_err(|error| format!("{error:#}"));
                            if reply.send(result).is_ok() {
                                wake();
                            }
                        }
                    }
                }
            }
            _ = tokio::time::sleep_until(next_frame), if dirty || screen.search_pending() => {
                screen.update_search();
                let next = screen.frame(target)?;
                if next != frame {
                    frame = next;
                    output.send(Some((initial.epoch, Ok(frame.clone()))))?;
                }
                next_frame = Instant::now() + OUTPUT_FRAME_INTERVAL;
                dirty = false;
            }
        }
    }
}
