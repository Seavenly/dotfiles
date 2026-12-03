//! The AppKit and WebKit bridge. Callers stay on Rune's window thread.
#![allow(unsafe_code)]

use rune::{Waker, WindowHandle, raw_window_handle::RawWindowHandle};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::OnceLock,
};

unsafe extern "C" {
    fn collie_html_attach(view: *mut c_void);
    fn collie_html_layout(x: f64, y: f64, width: f64, height: f64);
    fn collie_html_hide();
    fn collie_html_set_covered(covered: c_int);
    fn collie_html_review_keys(active: c_int);
    fn collie_html_request_outline(script: *const c_char) -> c_int;
    fn collie_html_outline_ready() -> c_int;
    fn collie_html_take_outline(buffer: *mut u8, capacity: usize) -> usize;
    fn collie_html_show_section(script: *const c_char, heading: *const c_char);
    fn collie_html_capture_selection(script: *const c_char) -> c_int;
    fn collie_html_set_selection_script(script: *const c_char);
    fn collie_html_cover_ready(width: *mut u32, height: *mut u32) -> c_int;
    fn collie_html_take_cover(buffer: *mut u8, capacity: usize) -> usize;
    fn collie_html_reveal_selection(
        script: *const c_char,
        span: *const c_char,
        quote: *const c_char,
    );
    fn collie_html_mark_drafts(script: *const c_char, marks: *const c_char);
    fn collie_html_take_marked_draft(rect: *mut f64) -> c_int;
    fn collie_html_step_comments(direction: c_int) -> c_int;
    fn collie_html_selection_ready() -> c_int;
    fn collie_html_take_selection(buffer: *mut u8, capacity: usize) -> c_int;
    fn collie_html_park();
    fn collie_html_clear();
    fn collie_html_status() -> c_int;
    fn collie_html_take_review_link(buffer: *mut u8, capacity: usize) -> usize;
    fn collie_html_take_shortcut() -> c_int;
    fn collie_html_focus_page() -> c_int;
    fn collie_html_page_url(buffer: *mut u8, capacity: usize) -> usize;
    fn collie_html_page_revision(buffer: *mut u8, capacity: usize) -> usize;
    fn collie_html_page_epoch() -> u64;
    fn collie_html_page_title(buffer: *mut u8, capacity: usize) -> usize;
    fn collie_html_set_wake(wake: extern "C" fn());
    fn collie_html_show_local();
    fn collie_html_open(path: *const c_char);
    fn collie_html_open_url(url: *const c_char);
    fn collie_html_open_web(url: *const c_char);
    fn collie_html_choose();
    fn collie_html_reload();
    fn collie_html_showing_subpage() -> c_int;
    fn collie_html_visit_report_page(path: *const c_char) -> c_int;
    fn collie_html_show_overview();
    fn collie_html_can_go_back() -> c_int;
    fn collie_html_go_back();
    fn collie_html_find(query: *const c_char, backwards: c_int) -> c_int;
    fn collie_html_find_status() -> c_int;
    fn collie_html_cancel_find();
}

static WAKE: OnceLock<Waker> = OnceLock::new();

extern "C" fn wake_collie() {
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

pub(super) fn setup(wake: Waker) {
    let _ = WAKE.set(wake);
    unsafe {
        collie_html_set_wake(wake_collie);
        collie_html_set_selection_script(selection_script().as_ptr());
    }
}

pub(super) fn attach(window: &WindowHandle) -> bool {
    window
        .with_raw_handle(|handle| {
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                return false;
            };
            // AppKit keeps only a weak reference to the view Rune lends here.
            unsafe { collie_html_attach(handle.ns_view.as_ptr()) };
            true
        })
        .unwrap_or(false)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Status {
    #[default]
    Empty,
    Loading,
    Ready,
    Failed,
    Missing,
}

pub(super) fn status() -> Status {
    match unsafe { collie_html_status() } {
        0 => Status::Empty,
        1 => Status::Loading,
        2 => Status::Ready,
        4 => Status::Missing,
        _ => Status::Failed,
    }
}

pub(super) enum Shortcut {
    Close,
    Back,
    Palette,
    Reload,
    Find,
    ReviewDiff,
    ReviewComment,
    ReviewFile,
    Shortcuts,
    ReportDrafts,
    ReportOutline,
    NextComment,
    PreviousComment,
}

pub(super) fn shortcut() -> Option<Shortcut> {
    match unsafe { collie_html_take_shortcut() } {
        1 => Some(Shortcut::Close),
        2 => Some(Shortcut::Back),
        3 => Some(Shortcut::Palette),
        4 => Some(Shortcut::Reload),
        5 => Some(Shortcut::Find),
        6 => Some(Shortcut::ReviewDiff),
        7 => Some(Shortcut::ReviewComment),
        8 => Some(Shortcut::ReviewFile),
        9 => Some(Shortcut::Shortcuts),
        10 => Some(Shortcut::ReportDrafts),
        11 => Some(Shortcut::ReportOutline),
        12 => Some(Shortcut::NextComment),
        13 => Some(Shortcut::PreviousComment),
        _ => None,
    }
}

fn read_text<const CAPACITY: usize>(
    read: unsafe extern "C" fn(*mut u8, usize) -> usize,
) -> Option<String> {
    let mut buffer = [0; CAPACITY];
    let length = unsafe { read(buffer.as_mut_ptr(), buffer.len()) };
    if length == 0 {
        return None;
    }
    std::str::from_utf8(buffer.get(..length)?)
        .ok()
        .map(str::to_owned)
}

pub(super) fn page_url() -> Option<String> {
    read_text::<4096>(collie_html_page_url)
}

pub(super) fn page_title() -> Option<String> {
    read_text::<384>(collie_html_page_title)
}

pub(super) fn page_epoch() -> u64 {
    unsafe { collie_html_page_epoch() }
}

pub(super) fn page_revision() -> Option<String> {
    let value = read_text::<26>(collie_html_page_revision)?;
    let tag = value.strip_prefix('"')?.strip_suffix('"')?;
    (tag.len() == 24 && tag.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| tag.to_owned())
}

pub(super) fn take_review_link() -> Option<String> {
    read_text::<{ crate::reports::PATCH_LINK_LIMIT }>(collie_html_take_review_link)
}

fn open_address(bytes: &[u8], open: unsafe extern "C" fn(*const c_char)) -> bool {
    let Ok(address) = CString::new(bytes) else {
        return false;
    };
    unsafe { open(address.as_ptr()) };
    true
}

pub(super) fn open_local(path: &Path) {
    open_address(path.as_os_str().as_bytes(), collie_html_open);
}

pub(super) fn open_report(url: &str) {
    open_address(url.as_bytes(), collie_html_open_url);
}

pub(super) fn open_web(url: &str) -> bool {
    open_address(url.as_bytes(), collie_html_open_web)
}

pub(super) fn layout([x, y, width, height]: [f64; 4]) {
    unsafe { collie_html_layout(x, y, width, height) };
}

pub(super) fn set_covered(covered: bool) {
    unsafe { collie_html_set_covered(c_int::from(covered)) };
}

/// The still of the page taken as a dialog covered it: its width, height and RGBA rows.
pub(super) fn take_cover() -> Option<(u32, u32, Vec<u8>)> {
    let (mut width, mut height) = (0, 0);
    if unsafe { collie_html_cover_ready(&raw mut width, &raw mut height) } == 0 {
        return None;
    }
    let mut pixels = vec![0; usize::try_from(width).ok()? * usize::try_from(height).ok()? * 4];
    let length = unsafe { collie_html_take_cover(pixels.as_mut_ptr(), pixels.len()) };
    (length == pixels.len() && length > 0).then_some((width, height, pixels))
}

pub(super) fn review_keys(active: bool, prefix: bool) {
    let flags = c_int::from(active) | (c_int::from(active && prefix) << 1);
    unsafe { collie_html_review_keys(flags) };
}

#[derive(serde::Deserialize)]
pub(crate) struct ReportSelection {
    pub(crate) text: String,
    pub(crate) span: Option<crate::reports::Span>,
    /// The selection's box on the page: left, top, width and height in the page's points.
    #[serde(default)]
    pub(crate) rect: Option<[f32; 4]>,
}

fn selection_script() -> &'static CStr {
    CStr::from_bytes_with_nul(
        concat!(include_str!("../../native/report_selection.js"), "\0").as_bytes(),
    )
    .expect("The bundled report selection script contains no null bytes")
}

pub(super) fn capture_selection() -> bool {
    unsafe { collie_html_capture_selection(selection_script().as_ptr()) != 0 }
}

pub(super) fn request_outline() -> bool {
    unsafe { collie_html_request_outline(selection_script().as_ptr()) != 0 }
}

pub(super) fn take_outline() -> Option<Vec<super::outline::Heading>> {
    if unsafe { collie_html_outline_ready() } == 0 {
        return None;
    }
    // Enough for 2,048 bounded titles even when JSON must escape each character.
    let mut bytes = vec![0; 2 * 1024 * 1024];
    let length = unsafe { collie_html_take_outline(bytes.as_mut_ptr(), bytes.len()) };
    let mut headings: Vec<super::outline::Heading> =
        serde_json::from_slice(bytes.get(..length)?).unwrap_or_default();
    headings.retain(super::outline::Heading::valid);
    Some(headings)
}

pub(super) fn show_section(heading: &super::outline::Heading) {
    if let Ok(json) = serde_json::to_vec(heading)
        && let Ok(json) = CString::new(json)
    {
        unsafe { collie_html_show_section(selection_script().as_ptr(), json.as_ptr()) };
    }
}

pub(super) fn take_selection() -> Option<ReportSelection> {
    if unsafe { collie_html_selection_ready() } == 0 {
        return None;
    }
    let mut bytes = vec![0; 64 * 1024];
    let length =
        usize::try_from(unsafe { collie_html_take_selection(bytes.as_mut_ptr(), bytes.len()) })
            .ok()?;
    Some(
        serde_json::from_slice(bytes.get(..length)?).unwrap_or(ReportSelection {
            text: String::new(),
            span: None,
            rect: None,
        }),
    )
}

pub(super) fn reveal_selection(span: &crate::reports::Span, quote: &str) {
    if span.bounded()
        && let Ok(span) = serde_json::to_vec(span)
        && let (Ok(span), Ok(quote)) = (CString::new(span), CString::new(quote))
    {
        unsafe {
            collie_html_reveal_selection(selection_script().as_ptr(), span.as_ptr(), quote.as_ptr())
        };
    }
}

pub(super) enum MarkedDraft {
    One(usize),
    Overlap,
}

/// Brings the next saved comment on the page into view, or the previous one.
pub(super) fn step_comments(forward: bool) -> bool {
    unsafe { collie_html_step_comments(if forward { 1 } else { -1 }) != 0 }
}

/// A clicked comment mark, with its box in page points when the page gave one.
pub(super) fn take_marked_draft() -> Option<(MarkedDraft, Option<[f32; 4]>)> {
    let mut rect = [f64::NAN; 4];
    let mark = match unsafe { collie_html_take_marked_draft(rect.as_mut_ptr()) } {
        -2 => MarkedDraft::Overlap,
        index @ 0..=127 => MarkedDraft::One(index as usize),
        _ => return None,
    };
    let rect = rect
        .iter()
        .all(|side| side.is_finite())
        .then(|| rect.map(|side| side as f32));
    Some((mark, rect))
}

pub(super) fn mark_drafts(marks: &[crate::reports::DraftMark<'_>]) {
    if let Ok(marks) = serde_json::to_vec(marks)
        && let Ok(marks) = CString::new(marks)
    {
        unsafe { collie_html_mark_drafts(selection_script().as_ptr(), marks.as_ptr()) };
    }
}

pub(super) fn hide() {
    unsafe { collie_html_hide() };
}

pub(super) fn park() {
    unsafe { collie_html_park() };
}

pub(super) fn clear() {
    unsafe { collie_html_clear() };
}

pub(super) fn show_local() {
    unsafe { collie_html_show_local() };
}

pub(super) fn choose_file() {
    unsafe { collie_html_choose() };
}

pub(super) fn reload() {
    unsafe { collie_html_reload() };
}

pub(super) fn showing_subpage() -> bool {
    unsafe { collie_html_showing_subpage() != 0 }
}

pub(super) fn visit_report_page(path: &str) -> bool {
    CString::new(path)
        .ok()
        .is_some_and(|path| unsafe { collie_html_visit_report_page(path.as_ptr()) != 0 })
}

pub(super) fn show_overview() {
    unsafe { collie_html_show_overview() };
}

pub(super) fn focus_page() -> bool {
    unsafe { collie_html_focus_page() != 0 }
}

pub(super) fn can_go_back() -> bool {
    unsafe { collie_html_can_go_back() != 0 }
}

pub(super) fn go_back() {
    unsafe { collie_html_go_back() };
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum FindStatus {
    #[default]
    Idle,
    Searching,
    Found,
    Missing,
    Unavailable,
}

impl FindStatus {
    fn from_raw(status: c_int) -> Self {
        match status {
            0 => Self::Idle,
            1 => Self::Searching,
            2 => Self::Found,
            3 => Self::Missing,
            _ => Self::Unavailable,
        }
    }
}

pub(super) fn find(query: &str, backwards: bool) -> FindStatus {
    const MAX_QUERY_BYTES: usize = 4096;
    let query = (query.len() <= MAX_QUERY_BYTES)
        .then(|| CString::new(query).ok())
        .flatten();
    let ptr = query
        .as_ref()
        .map_or(std::ptr::null(), |text| text.as_ptr());
    FindStatus::from_raw(unsafe { collie_html_find(ptr, c_int::from(backwards)) })
}

pub(super) fn find_status() -> FindStatus {
    FindStatus::from_raw(unsafe { collie_html_find_status() })
}

pub(super) fn cancel_find() {
    unsafe { collie_html_cancel_find() };
}
