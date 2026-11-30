#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatchContext {
    #[default]
    GitDefault,
    More,
    Wide,
}

impl PatchContext {
    pub(super) fn lines(self) -> Option<u8> {
        match self {
            Self::GitDefault => None,
            Self::More => Some(12),
            Self::Wide => Some(40),
        }
    }

    pub(super) fn next(self) -> Self {
        match self {
            Self::GitDefault => Self::More,
            Self::More => Self::Wide,
            Self::Wide => Self::GitDefault,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::GitDefault => "Context",
            Self::More => "Context · 12",
            Self::Wide => "Context · 40",
        }
    }

    pub(super) fn help(self) -> &'static str {
        match self {
            Self::GitDefault => "Show 12 unchanged lines around each change",
            Self::More => "Show 40 unchanged lines around each change",
            Self::Wide => "Restore Git's default number of unchanged lines",
        }
    }
}
