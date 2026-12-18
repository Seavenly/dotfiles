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
use std::{cell::RefCell, collections::VecDeque, rc::Rc, sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, watch},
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
    recovering: bool,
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
    pub fn start(endpoint: &Endpoint, wake: Wake, retry: Arc<Notify>) -> Self {
        let (catalog_request, requests) = watch::channel(0);
        let (catalog_output, catalog) = watch::channel(None);
        let catalog_task = tokio::spawn(catalog_loop(
            endpoint.clone(),
            requests,
            catalog_output,
            retry,
        ));
        Self {
            catalog,
            preview: PreviewReader::start_for(endpoint, wake, Role::Command),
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Command,
    Auxiliary,
}

// The worker can drain input faster than the local preview can render it.
// Only an adjacent drag within the same visit may replace a queued position.
// Keep Copy, Release and Cancel in order even during a long pointer gesture.
#[derive(Default)]
struct Selections {
    pending: RefCell<VecDeque<(u64, SelectionAction)>>,
    ready: Notify,
}

impl Selections {
    fn push(&self, epoch: u64, action: SelectionAction) {
        use super::SelectionEvent::{Cancel, Drag};
        use SelectionAction::Pointer;
        let mut queue = self.pending.borrow_mut();
        if matches!(&action, Pointer(Drag(_)))
            && matches!(queue.back(), Some((_, Pointer(Drag(_)))))
        {
            queue.pop_back();
        }
        if queue.len() >= 64 {
            // A backlog of distinct gestures cannot be merged safely.
            // Cancel rather than copying an earlier, incomplete selection.
            queue.clear();
            queue.push_back((epoch, Pointer(Cancel)));
        } else {
            queue.push_back((epoch, action));
        }
        self.ready.notify_one();
    }

    async fn recv(&self) -> (u64, SelectionAction) {
        loop {
            if let Some(action) = self.pending.borrow_mut().pop_front() {
                return action;
            }
            self.ready.notified().await;
        }
    }
}

pub(super) struct PreviewReader {
    pub frames: watch::Receiver<Preview>,
    request: watch::Sender<Request>,
    selection: Rc<Selections>,
    task: JoinHandle<()>,
}

impl Drop for PreviewReader {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl PreviewReader {
    pub fn start(endpoint: &Endpoint, wake: Wake) -> Self {
        Self::start_for(endpoint, wake, Role::Auxiliary)
    }

    fn start_for(endpoint: &Endpoint, wake: Wake, role: Role) -> Self {
        #[cfg(all(target_os = "android", collie_webview))]
        let activity = Some(PreviewActivity {
            interest: crate::android_host::preview_interest(),
            grace: Duration::from_secs(15),
            command: role == Role::Command,
        });
        #[cfg(not(all(target_os = "android", collie_webview)))]
        let activity = None;
        Self::spawn(endpoint, wake, role, activity)
    }

    #[cfg(test)]
    pub(super) fn start_observing(
        endpoint: &Endpoint,
        wake: Wake,
        interest: watch::Receiver<crate::polling::PreviewInterest>,
        grace: Duration,
        command: bool,
    ) -> Self {
        Self::spawn(
            endpoint,
            wake,
            if command {
                Role::Command
            } else {
                Role::Auxiliary
            },
            Some(PreviewActivity {
                interest,
                grace,
                command,
            }),
        )
    }

    fn spawn(
        endpoint: &Endpoint,
        wake: Wake,
        role: Role,
        activity: Option<PreviewActivity>,
    ) -> Self {
        let (request, requests) = watch::channel(Request::default());
        let (output, frames) = watch::channel(None);
        let selection = Rc::new(Selections::default());
        let task = tokio::task::spawn_local(
            PreviewTask {
                endpoint: endpoint.clone(),
                requests,
                output,
                actions: Rc::clone(&selection),
                wake,
                role,
                activity,
            }
            .run(),
        );
        Self {
            frames,
            request,
            selection,
            task,
        }
    }

    pub fn select(&self, target: Option<Target>) {
        self.start_request(target, false);
    }
    pub(super) fn recover(&self, target: Target) {
        self.start_request(Some(target), true);
    }
    fn start_request(&self, target: Option<Target>, recovering: bool) {
        self.selection.pending.borrow_mut().clear();
        let epoch = self.request.borrow().epoch + 1;
        self.request.send_replace(Request {
            epoch,
            target,
            recovering,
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
        self.selection.push(self.epoch(), action);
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

    // The pause can arrive while the control task is awaiting an RPC.
    // Check the newest frame before consuming any further queued input.
    pub(super) fn paused(&self) -> bool {
        matches!(&*self.frames.borrow(), Some((epoch, Ok(frame)))
            if *epoch == self.epoch() && frame.paused)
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
    manual_retry: Arc<Notify>,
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
    let mut next = catalog::next(&mut requests, &mut interest, Duration::ZERO).await;
    while let Some(scope) = next {
        // Do not consume a mutation arriving after the timer won the race.
        // Leaving it unseen lets the cancellation branch below supersede us.
        let epoch = *requests.borrow();
        let result = tokio::select! {
            result = async {
                if backend.is_none() {
                    backend = Some(Reader::new(Backend::connect_reader(&endpoint).await?));
                }
                let reader = backend.as_mut().expect("connected catalog");
                // Reader validates the event stream and server revision before
                // reusing any snapshot, including desktop SSH forwards.
                reader.read(scope).await
            } => result,
            changed = requests.changed() => {
                if changed.is_err() {
                    return;
                }
                // A mutation has superseded this read. The abandoned socket
                // could still contain replies from the cancelled request.
                backend = None;
                // changed() consumed the explicit full refresh.
                next = Some(Read::Workspace);
                continue;
            }
        }
        .map_err(|e: anyhow::Error| format!("{e:#}"));
        let failed = result.is_err();
        // Subscribe before publishing a failure. A busy control socket must
        // never prevent the independent reader from hearing a manual retry.
        let manual = manual_retry.notified();
        if output.send(Some((epoch, scope, result))).is_err() {
            return;
        }
        let delay = if failed {
            backend = None;
            let delay = retry;
            retry = (retry * 2).min(Duration::from_secs(8));
            delay
        } else {
            retry = initial_retry;
            crate::polling::current().catalog()
        };
        next = tokio::select! {
            biased;
            scope = catalog::next(&mut requests, &mut interest, delay) => scope,
            _ = manual, if failed => Some(Read::Workspace),
        };
    }
}

// Allow a quick switch to another app without paying for another terminal
// snapshot. Alert interest is independent of the visible terminal surface.
struct PreviewActivity {
    interest: watch::Receiver<crate::polling::PreviewInterest>,
    grace: Duration,
    command: bool,
}

// A quiet socket is cheaper than fetching its scrollback again. Compare
// uncompressed Rex bytes on both sides and never pause for tiny bursts.
#[derive(Default)]
struct HiddenOutput {
    start: Option<Instant>,
    bytes: usize,
}

impl HiddenOutput {
    // Start the grace period when the view disappears, even if a command
    // spends minutes thinking before it produces its first burst of output.
    // No timer or network probe is needed while the terminal is quiet.
    async fn visibility_change(activity: &mut Option<PreviewActivity>) -> Self {
        let Some(activity) = activity else {
            return std::future::pending().await;
        };
        if activity.interest.changed().await.is_err() {
            return std::future::pending().await;
        }
        let live = activity.interest.borrow_and_update().live(activity.command);
        Self {
            start: (!live).then(Instant::now),
            bytes: 0,
        }
    }

    fn pause(&mut self, activity: &mut PreviewActivity, snapshot: usize, bytes: usize) -> bool {
        let state = activity.interest.borrow_and_update();
        if state.has_changed() {
            *self = Self::default();
        }
        if state.live(activity.command) {
            return false;
        }
        let since = self.start.get_or_insert_with(Instant::now);
        self.bytes = self.bytes.saturating_add(bytes);
        // Give quick app switches a grace period, but don't stream an
        // unlimited build log to a hidden terminal. Early suspension must
        // justify at least two copies of the previous screen and history.
        let threshold = if since.elapsed() >= activity.grace {
            snapshot.max(64 * 1024)
        } else {
            snapshot.saturating_mul(2).max(1024 * 1024)
        };
        self.bytes >= threshold
    }
}

enum PreviewEnd {
    Changed,
    Paused,
}

struct PreviewTask {
    endpoint: Endpoint,
    requests: watch::Receiver<Request>,
    output: watch::Sender<Preview>,
    actions: Rc<Selections>,
    wake: Wake,
    role: Role,
    activity: Option<PreviewActivity>,
}

impl PreviewTask {
    async fn run(mut self) {
        loop {
            let epoch = self.requests.borrow_and_update().epoch;
            let mut selection = self.requests.clone();
            let changed = selection.wait_for(|next| next.epoch != epoch);
            tokio::pin!(changed);
            let mut retry = 0;
            let mut history = None;
            loop {
                let request = self.requests.borrow_and_update().clone();
                let Some(target) = &request.target else { break };
                if request.epoch != epoch {
                    break;
                }
                if let Some(activity) = &mut self.activity
                    && !activity.interest.borrow().live(activity.command)
                {
                    tokio::select! {
                        result = activity.interest.wait_for(|state| state.live(activity.command)) => {
                            if result.is_err() { return; }
                        }
                        _ = &mut changed => break,
                    }
                    // Reread the selection and search after a long pause.
                    continue;
                }
                let started = Instant::now();
                let result = tokio::select! {
                    result = self.preview(&request,target,history) => result,
                    _ = &mut changed => break,
                };
                if matches!(result, Ok(PreviewEnd::Changed)) {
                    break;
                }
                let mut received_frame = false;
                if let Some((current, Ok(frame))) = &*self.output.borrow()
                    && *current == epoch
                {
                    received_frame = true;
                    history = frame
                        .scrollback
                        .as_ref()
                        .filter(|_| frame.reading_history)
                        .map(|bar| bar.top);
                    if started.elapsed() >= Duration::from_secs(30) {
                        retry = 0;
                    }
                }
                // Suspension only drops the read socket pair. Preserve the last
                // frame, scroll position and query without publishing an error.
                let Err(error) = result else {
                    retry = 0;
                    continue;
                };
                // Command must reconcile a lost stream against the catalog first.
                // Once the catalog confirms the target, retry only failed attaches.
                // A live stream ending always goes back through reconciliation.
                let attaching = request.recovering && !received_frame;
                let delay = match retry {
                    0 => Some(Duration::from_millis(450)),
                    1 => Some(Duration::from_secs(2)),
                    _ => None,
                };
                if (!attaching || delay.is_none())
                    && self
                        .output
                        .send(Some((epoch, Err(format!("{error:#}")))))
                        .is_err()
                {
                    return;
                }
                if self.role == Role::Command && !attaching {
                    break;
                }
                let Some(delay) = delay else { break };
                retry += 1;
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = &mut changed => break,
                }
            }
            if self
                .requests
                .wait_for(|next| next.epoch != epoch)
                .await
                .is_err()
            {
                return;
            }
        }
    }

    async fn preview(
        &mut self,
        initial: &Request,
        target: &Target,
        history: Option<usize>,
    ) -> Result<PreviewEnd> {
        let Self {
            endpoint,
            requests,
            output,
            actions,
            wake,
            role,
            activity,
        } = self;
        let mut backend = Backend::connect_reader(endpoint).await?;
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
        let snapshot_size = snapshot.snapshot.len();
        let mut hidden = HiddenOutput::default();
        let mut screen = TerminalScreen::restore(snapshot, stream.nonce)?;
        screen.set_scroll_edge(*role == Role::Command);
        if let Some(row) = history {
            screen.scroll_to_row(row);
        }
        if let Some(query) = &initial.search {
            screen.set_search(Some((query.revision, query.text.as_ref())));
            screen.navigate_search(query.movement);
            screen.update_search();
        }
        let mut last_request = initial.clone();
        let mut frame = screen.frame(target)?;
        output.send(Some((initial.epoch, Ok(frame.clone()))))?;
        let mut next_frame = Instant::now() + OUTPUT_FRAME_INTERVAL;
        let mut dirty = false;
        let mut edge = None;
        let mut edge_tick = Instant::now();
        const EDGE_INTERVAL: Duration = Duration::from_millis(65);
        loop {
            tokio::select! {
                event = backend.control.service_idle() => event?,
                updated = HiddenOutput::visibility_change(activity) => {
                    hidden = updated;
                    edge = None;
                }
                _ = tokio::time::sleep_until(edge_tick), if edge.is_some() => {
                    if let Some(pointer) = &edge && screen.extend_drag(pointer, &frame) {
                        dirty = true;
                        edge_tick = Instant::now() + EDGE_INTERVAL;
                    } else {
                        edge = None;
                    }
                }
                bytes = stream.read() => {
                    let bytes = bytes?;
                    if let Some(activity) = activity.as_mut()
                        && hidden.pause(activity, snapshot_size, bytes.len())
                    {
                        frame.paused = true;
                        output.send(Some((initial.epoch, Ok(frame))))?;
                        return Ok(PreviewEnd::Paused);
                    }
                    screen.feed(&bytes)?;
                    dirty = true;
                }
                changed = requests.changed() => {
                    changed?;
                    let request = requests.borrow_and_update().clone();
                    if request.epoch != initial.epoch {
                        return Ok(PreviewEnd::Changed);
                    }
                    edge = None;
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
                (epoch, action) = actions.recv() => {
                    if epoch == initial.epoch {
                        match action {
                            SelectionAction::Pointer(event) => {
                                if let super::SelectionEvent::Drag(pointer) = &event {
                                    if edge.is_none() {
                                        edge_tick = Instant::now() + EDGE_INTERVAL;
                                    }
                                    edge = Some(pointer.clone());
                                } else {
                                    edge = None;
                                }
                                if screen.select(event).is_err() {
                                    edge = None;
                                    screen.cancel_selection();
                                }
                                dirty = true;
                            }
                            SelectionAction::Copy(reply) => {
                                edge = None;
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
}

#[test]
fn quiet_or_visible_previews_never_pay_for_another_snapshot() {
    use crate::polling::PreviewInterest;
    let hidden = PreviewInterest {
        saver: true,
        ..Default::default()
    };
    let visible = PreviewInterest {
        visible: true,
        ..hidden
    };
    let (tx, interest) = watch::channel(PreviewInterest::default());
    let mut activity = PreviewActivity {
        interest,
        grace: Duration::ZERO,
        command: true,
    };
    let mut output = HiddenOutput::default();
    let large = 1024 * 1024;
    assert!(!output.pause(&mut activity, 0, large));
    tx.send_replace(hidden);
    assert!(!output.pause(&mut activity, large, large - 1));
    tx.send_replace(visible);
    tx.send_replace(hidden);
    assert!(!output.pause(&mut activity, large, 1));
    assert!(output.pause(&mut activity, large, large - 1));
    tx.send_replace(visible);
    assert!(!output.pause(&mut activity, 0, large));
    tx.send_replace(hidden);
    assert!(!output.pause(&mut activity, 0, 65535));
    assert!(output.pause(&mut activity, 0, 1));

    activity.grace = Duration::from_secs(15);
    tx.send_replace(visible);
    assert!(!output.pause(&mut activity, 0, 3 * large));
    tx.send_replace(hidden);
    assert!(!output.pause(&mut activity, large, 2 * large - 1));
    assert!(output.pause(&mut activity, large, 1));
    tx.send_replace(visible);
    tx.send_replace(hidden);
    assert!(!output.pause(&mut activity, 0, large - 1));
    assert!(output.pause(&mut activity, 0, 1));
}

#[cfg(all(test, unix, not(target_os = "android")))]
#[tokio::test]
async fn catalog_retry_works_without_a_control_loop_waiter() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::Unix(
        dir.path()
            .join("missing.sock")
            .to_string_lossy()
            .into_owned(),
    );
    let retry = Arc::new(tokio::sync::Notify::new());
    let (_request, requests) = watch::channel(0);
    let (output, mut updates) = watch::channel(None);
    let task = tokio::spawn(catalog_loop(endpoint, requests, output, retry.clone()));
    updates.changed().await.unwrap();
    assert!(updates.borrow_and_update().as_ref().unwrap().2.is_err());
    retry.notify_waiters();
    tokio::time::timeout(Duration::from_millis(200), updates.changed())
        .await
        .expect("Retry waited for automatic backoff")
        .unwrap();
    assert_eq!(
        updates.borrow_and_update().as_ref().unwrap().1,
        Read::Workspace
    );
    task.abort();
}


#[tokio::test]
async fn overloaded_selection_discards_partial_gestures_before_copy() {
    use super::SelectionEvent::{Cancel, Release};
    let actions = Selections::default();
    for _ in 0..65 {
        actions.push(1, SelectionAction::Pointer(Release));
    }
    assert!(matches!(
        actions.recv().await,
        (1, SelectionAction::Pointer(Cancel))
    ));
    assert!(actions.pending.borrow().is_empty());
}
