//! Android WebView adapter for Collie's shared Browser and report surfaces.
#![allow(unsafe_code)]

pub(super) use super::platform::{FindStatus, MarkedDraft, Shortcut, Status};
use super::{Cover, outline::Heading, platform::ReportSelection};
use crate::command_ui::navigation::{Layout, ReportReadingPosition, WorkspaceShortcut};
use jni::{
    JNIEnv,
    objects::{JByteArray, JObject, JString},
};
use rune::Waker;
use serde_json::{Value, json};
use std::{path::Path, sync::Mutex};

const REPORT_SCRIPT: &str = include_str!("../../native/report_selection.js");
const REPORT_DRAFT_CHANNEL: &str = include_str!("../../native/report_draft_channel.js");

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Page {
    status: String,
    url: Option<String>,
    title: Option<String>,
    revision: Option<String>,
    reading: Option<ReportReadingPosition>,
    epoch: u64,
    back: bool,
    subpage: bool,
}

#[derive(serde::Deserialize)]
struct ReadingUpdate {
    document: String,
    epoch: u64,
    reading: Option<ReportReadingPosition>,
}

#[derive(serde::Deserialize)]
struct FindResult {
    query: String,
    active: u32,
    total: u32,
}

#[derive(Default)]
struct Inbox {
    wake: Option<Waker>,
    page: Page,
    shortcut: Option<Shortcut>,
    link: Option<String>,
    document: Option<String>,
    selection: Option<ReportSelection>,
    outline: Option<Vec<Heading>>,
    mark: Option<(MarkedDraft, Option<[f32; 4]>)>,
    cover: Option<(u32, u32, Vec<u8>)>,
    find: FindStatus,
    find_query: String,
    layout: Option<[f64; 4]>,
    cover_mode: Cover,
    review_keys: Option<(bool, bool)>,
}

static INBOX: Mutex<Option<Inbox>> = Mutex::new(None);

fn inbox<R>(f: impl FnOnce(&mut Inbox) -> R) -> R {
    f(INBOX.lock().unwrap().get_or_insert_with(Inbox::default))
}

fn send(command: Value) -> bool {
    crate::android_host::dispatch("dispatchCollieWebCommand", &command.to_string()).unwrap_or(false)
}

fn action(op: &str) -> bool {
    send(json!({ "op": op }))
}

fn script(action: &str, args: Value) -> bool {
    send(json!({ "op": "script", "action": action, "args": args }))
}

pub(super) fn setup(wake: Waker) {
    inbox(|inbox| {
        *inbox = Inbox {
            wake: Some(wake),
            document: inbox.document.take(),
            ..Inbox::default()
        }
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_onCollieWebEvent(
    mut env: JNIEnv<'_>,
    _activity: JObject<'_>,
    message: JString<'_>,
) {
    let Ok(message) = env.get_string(&message) else {
        return;
    };
    let message: String = message.into();
    if message.len() > 2 * 1024 * 1024 {
        return;
    }
    let Ok(mut message) = serde_json::from_str::<Value>(&message) else {
        return;
    };
    let data = message["data"].take();
    let wake = inbox(|inbox| {
        match message["event"].as_str() {
            Some("page") => {
                if let Ok(page) = serde_json::from_value::<Page>(data) {
                    if page.epoch != inbox.page.epoch || page.status != "ready" {
                        inbox.mark = None;
                        inbox.find = FindStatus::Idle;
                    }
                    inbox.page = page;
                }
            }
            Some("reading") => {
                if let Ok(update) = serde_json::from_value::<ReadingUpdate>(data)
                    && inbox.page.status == "ready"
                    && inbox.page.epoch == update.epoch
                    && inbox.page.url.as_deref().is_some_and(|url| {
                        url.split('#').next() == Some(update.document.as_str())
                    })
                {
                    inbox.page.reading = update.reading;
                }
            }
            Some("selection") => {
                inbox.selection = data
                    .as_str()
                    .and_then(|value| serde_json::from_str(value).ok())
                    .or_else(|| {
                        Some(ReportSelection {
                            text: String::new(),
                            span: None,
                            rect: None,
                        })
                    });
            }
            Some("outline") => {
                let mut headings: Vec<Heading> = data
                    .as_str()
                    .and_then(|value| serde_json::from_str(value).ok())
                    .unwrap_or_default();
                headings.retain(Heading::valid);
                inbox.outline = Some(headings);
            }
            Some("link") if !inbox.cover_mode.covered() => inbox.link = data.as_str().map(str::to_owned),
            Some("picked") => inbox.document = data.as_str().map(str::to_owned),
            Some("shortcut") if !inbox.cover_mode.covered() => {
                inbox.shortcut = match data.as_str() {
                    Some("back") => Some(Shortcut::Back),
                    Some("close") => Some(Shortcut::Close),
                    Some("escape") => Some(Shortcut::Escape),
                    Some("find") => Some(Shortcut::Find),
                    Some("reload") => Some(Shortcut::Reload),
                    Some("comment") => Some(Shortcut::ReviewComment),
                    Some("diff") => Some(Shortcut::ReviewDiff),
                    Some("file") => Some(Shortcut::ReviewFile),
                    Some("shortcuts") => Some(Shortcut::Shortcuts),
                    Some("palette") => Some(Shortcut::Palette),
                    Some("drafts") => Some(Shortcut::ReportDrafts),
                    Some("outline") => Some(Shortcut::ReportOutline),
                    Some("nextComment") => Some(Shortcut::NextComment),
                    Some("previousComment") => Some(Shortcut::PreviousComment),
                    Some("nextWorkspace") => Some(Shortcut::Workspace(WorkspaceShortcut::Next)),
                    Some("command") => Some(Shortcut::Workspace(WorkspaceShortcut::Show(Layout::Command))),
                    Some("today") => Some(Shortcut::Workspace(WorkspaceShortcut::Show(Layout::Today))),
                    Some("review") => Some(Shortcut::Workspace(WorkspaceShortcut::Show(Layout::Review))),
                    Some("epic") => Some(Shortcut::Workspace(WorkspaceShortcut::Show(Layout::Epic))),
                    Some("finder") => Some(Shortcut::Workspace(WorkspaceShortcut::Finder)),
                    _ => None,
                }
            }
            Some("find") => {
                if data.as_str() == Some("idle") {
                    inbox.find = FindStatus::Idle;
                } else if let Ok(result) = serde_json::from_value::<FindResult>(data)
                    && !inbox.find_query.is_empty()
                    && result.query == inbox.find_query
                {
                    inbox.find = if result.total == 0 {
                        FindStatus::Missing
                    } else {
                        let position = (1..=result.total).contains(&result.active);
                        FindStatus::Found(position.then_some((result.active, result.total)))
                    };
                }
            }
            Some("mark") => {
                let mark = match data.get("index") {
                    Some(Value::Null) => Some(MarkedDraft::Overlap),
                    Some(index) => index
                        .as_u64()
                        .filter(|index| *index < 128)
                        .map(|index| MarkedDraft::One(index as usize)),
                    _ => None,
                };
                let rect: Option<[f32; 4]> = serde_json::from_value(data["rect"].clone()).ok();
                inbox.mark = mark.map(|mark| (mark, rect));
            }
            _ => {}
        }
        inbox.wake.clone()
    });
    if let Some(wake) = wake {
        wake();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_onCollieWebCover(
    env: JNIEnv<'_>,
    _activity: JObject<'_>,
    width: i32,
    height: i32,
    rgba: JByteArray<'_>,
) {
    if !(1..=2048).contains(&width) || !(1..=2048).contains(&height) {
        return;
    }
    let Ok(rgba) = env.convert_byte_array(rgba) else {
        return;
    };
    if rgba.len() != width as usize * height as usize * 4 {
        return;
    }
    let wake = inbox(|inbox| {
        inbox.cover = Some((width as u32, height as u32, rgba));
        inbox.wake.clone()
    });
    if let Some(wake) = wake {
        wake();
    }
}

pub(super) fn status() -> Status {
    inbox(|inbox| match inbox.page.status.as_str() {
        "loading" => Status::Loading,
        "ready" => Status::Ready,
        "failed" => Status::Failed,
        "missing" => Status::Missing,
        "timeout" => Status::TimedOut,
        _ => Status::Empty,
    })
}
pub(super) fn shortcut() -> Option<Shortcut> {
    inbox(|inbox| inbox.shortcut.take())
}
pub(super) fn page_url() -> Option<String> {
    inbox(|inbox| inbox.page.url.clone())
}
pub(super) fn page_title() -> Option<String> {
    inbox(|inbox| inbox.page.title.clone())
}
pub(super) fn page_epoch() -> u64 {
    inbox(|inbox| inbox.page.epoch)
}
pub(super) fn page_revision() -> Option<String> {
    inbox(|inbox| inbox.page.revision.clone())
}
pub(super) fn reading_position(url: &str) -> Option<ReportReadingPosition> {
    inbox(|inbox| {
        let page = &inbox.page;
        (page.url.as_deref() == Some(url)).then(|| page.reading.clone()).flatten()
    })
}
pub(super) fn take_review_link() -> Option<String> {
    inbox(|inbox| inbox.link.take())
}
pub(super) fn take_document() -> Option<String> {
    inbox(|inbox| inbox.document.take())
}
pub(super) fn open_document(uri: &str) {
    send(json!({ "op": "openFile", "url": uri }));
}

pub(super) fn open_example() {
    send(json!({
        "op": "openExample",
        "html": include_str!("../../examples/pr-overview.html"),
    }));
}

pub(super) fn open_local(_path: &Path) {
    choose_file();
}

pub(super) fn open_report(url: &str) {
    send(json!({
        "op": "open",
        "url": url,
        "report": true,
        "source": REPORT_SCRIPT,
        "draftChannel": REPORT_DRAFT_CHANNEL,
    }));
}

pub(super) fn open_web(url: &str) -> bool {
    send(json!({ "op": "open", "url": url, "report": false }))
}

pub(super) fn layout(bounds @ [x, y, width, height]: [f64; 4]) {
    let changed = inbox(|inbox| inbox.layout.replace(bounds) != Some(bounds));
    if changed {
        send(json!({ "op": "layout", "x": x, "y": y, "width": width, "height": height }));
    }
}

pub(super) fn set_covered(mode: Cover) {
    let previous = inbox(|inbox| {
        if mode.covered() {
            // The Activity can already have sent an input event as the Rune overlay opens.
            inbox.shortcut = None;
            inbox.link = None;
        }
        std::mem::replace(&mut inbox.cover_mode, mode)
    });
    if previous != mode {
        send(json!({
            "op": "cover",
            "visible": mode.covered(),
            "snapshot": mode == Cover::Still,
        }));
    }
}

pub(super) fn take_cover() -> Option<(u32, u32, Vec<u8>)> {
    inbox(|inbox| inbox.cover.take())
}
pub(super) fn review_keys(active: bool, prefix: bool) {
    let keys = Some((active, active && prefix));
    if inbox(|inbox| inbox.review_keys) != keys
        && send(json!({ "op": "reviewKeys", "active": active, "prefix": active && prefix }))
    {
        inbox(|inbox| inbox.review_keys = keys);
    }
}
pub(super) fn capture_selection() -> bool {
    status() == Status::Ready && script("capture", json!({}))
}
pub(super) fn request_outline() -> bool {
    status() == Status::Ready && script("outline", json!({}))
}
pub(super) fn take_outline() -> Option<Vec<Heading>> {
    inbox(|inbox| inbox.outline.take())
}
pub(super) fn show_section(heading: &Heading) {
    script("section", json!({ "heading": heading }));
}
pub(super) fn take_selection() -> Option<ReportSelection> {
    inbox(|inbox| inbox.selection.take())
}

pub(super) fn reveal_selection(span: &crate::reports::Span, quote: &str) {
    if span.bounded() {
        script("reveal", json!({ "span": span, "quote": quote }));
    }
}

pub(super) fn step_comments(forward: bool) -> bool {
    script("step", json!({ "direction": if forward { 1 } else { -1 } }))
}
pub(super) fn take_marked_draft() -> Option<(MarkedDraft, Option<[f32; 4]>)> {
    inbox(|inbox| inbox.mark.take())
}
pub(super) fn mark_drafts(marks: &[crate::reports::DraftMark<'_>]) {
    script("mark", json!({ "marks": marks }));
}

pub(super) fn hide() {
    inbox(|inbox| inbox.layout = None);
    action("hide");
}
pub(super) fn park() {
    hide();
}
pub(super) fn clear() {
    action("clear");
}
pub(super) fn show_local() {
    action("show");
}
pub(super) fn choose_file() {
    action("chooseFile");
}
pub(super) fn reload() {
    action("reload");
}
pub(super) fn showing_subpage() -> bool {
    inbox(|inbox| inbox.page.subpage)
}
pub(super) fn visit_report_page(path: &str) -> bool {
    send(json!({ "op": "visit", "path": path }))
}
pub(super) fn visit_report_reading(path: &str, reading: &ReportReadingPosition) -> bool {
    send(json!({ "op": "visit", "path": path, "reading": reading }))
}
pub(super) fn restore_current_reading(reading: &ReportReadingPosition) {
    send(json!({ "op": "restoreReading", "reading": reading }));
}
pub(super) fn show_overview() {
    action("overview");
}
pub(super) fn focus_page() -> bool {
    status() == Status::Ready && action("focus")
}
pub(super) fn can_go_back() -> bool {
    inbox(|inbox| inbox.page.back)
}
pub(super) fn go_back() {
    action("back");
}

pub(super) fn find(query: &str, backwards: bool) -> FindStatus {
    if query.len() > 4096 {
        return inbox(|inbox| {
            inbox.find_query.clear();
            inbox.find = FindStatus::Unavailable;
            inbox.find
        });
    }
    let pending_status = inbox(|inbox| {
        // Reserve the first search while the Activity schedules it on its UI thread.
        if inbox.find == FindStatus::Idle || query != inbox.find_query {
            inbox.find = FindStatus::Searching;
            query.clone_into(&mut inbox.find_query);
        }
        inbox.find
    });
    if !send(json!({ "op": "find", "query": query, "backwards": backwards })) {
        inbox(|inbox| inbox.find = FindStatus::Unavailable);
        FindStatus::Unavailable
    } else {
        pending_status
    }
}
pub(super) fn find_status() -> FindStatus {
    inbox(|inbox| inbox.find)
}
pub(super) fn cancel_find() {
    inbox(|inbox| {
        inbox.find = FindStatus::Idle;
        inbox.find_query.clear();
    });
    action("cancelFind");
}
