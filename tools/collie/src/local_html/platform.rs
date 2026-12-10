#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Status {
    #[default]
    Empty,
    Loading,
    Ready,
    Failed,
    Missing,
    #[cfg(target_os = "android")]
    TimedOut,
}

pub(super) enum Shortcut {
    Close,
    #[cfg(target_os = "android")]
    Escape,
    #[cfg(target_os = "android")]
    Workspace(crate::command_ui::navigation::WorkspaceShortcut),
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

#[derive(serde::Deserialize)]
pub(crate) struct ReportSelection {
    pub(crate) text: String,
    pub(crate) span: Option<crate::reports::Span>,
    /// The selection's box in page points.
    #[serde(default)]
    pub(crate) rect: Option<[f32; 4]>,
}

pub(super) enum MarkedDraft {
    One(usize),
    Overlap,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum FindStatus {
    #[default]
    Idle,
    Searching,
    Found(Option<(u32, u32)>),
    Missing,
    Unavailable,
}
