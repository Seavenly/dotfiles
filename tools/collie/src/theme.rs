//! Semantic colors for Collie's interface. Terminal defaults share these roles.

use std::cell::Cell;

use serde::{Deserialize, Deserializer, Serialize};

pub const DIFF_INLINE_OPACITY: f32 = 0.28;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    Moon,
    Graphite,
    Warm,
    Paper,
    Rex,
    Moshi,
    Kanagawa,
    Midnight,
    Ember,
    Porcelain,
}

impl Theme {
    pub const ALL: [Self; 10] = [
        Self::Moon,
        Self::Graphite,
        Self::Warm,
        Self::Paper,
        Self::Rex,
        Self::Moshi,
        Self::Kanagawa,
        Self::Midnight,
        Self::Ember,
        Self::Porcelain,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Moon => "moon",
            Self::Graphite => "graphite",
            Self::Warm => "warm",
            Self::Paper => "paper",
            Self::Rex => "rex",
            Self::Moshi => "moshi",
            Self::Kanagawa => "kanagawa",
            Self::Midnight => "midnight",
            Self::Ember => "ember",
            Self::Porcelain => "porcelain",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Moon => "Rosé Pine Moon",
            Self::Graphite => "Graphite",
            Self::Warm => "Warm Charcoal",
            Self::Paper => "Paper",
            Self::Rex => "Rex Dark",
            Self::Moshi => "Moshi Dark",
            Self::Kanagawa => "Kanagawa Wave",
            Self::Midnight => "Midnight",
            Self::Ember => "Ember",
            Self::Porcelain => "Porcelain",
        }
    }

    pub fn is_dark(self) -> bool {
        !matches!(self, Self::Paper | Self::Porcelain)
    }
}

impl<'de> Deserialize<'de> for Theme {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // An unfamiliar value must not discard the rest of an existing Command profile.
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(value
            .as_str()
            .and_then(|value| Self::ALL.into_iter().find(|theme| theme.key() == value))
            .unwrap_or_default())
    }
}

thread_local! {
    static ACTIVE: Cell<Theme> = const { Cell::new(Theme::Moon) };
}

/// Each desktop process hosts one Rune window. Deferred rows use the palette installed by
/// that window's view even when Rune materializes them later during scrolling.
pub fn install(theme: Theme) {
    ACTIVE.set(theme);
}

pub fn active() -> Theme {
    ACTIVE.get()
}

pub trait ColorSource {
    fn hex(&self) -> &str;
}

impl ColorSource for &str {
    fn hex(&self) -> &str {
        self
    }
}

impl ColorSource for &String {
    fn hex(&self) -> &str {
        self.as_str()
    }
}

impl ColorSource for Role {
    fn hex(&self) -> &str {
        self.in_theme(active())
    }
}

// Each role names one semantic position, even when two positions share a palette value.
macro_rules! palette {
    ($($constant:ident: $role:ident = [$($hex:literal),+];)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Role {
            $($role,)+
        }

        $(pub const $constant: Role = Role::$role;)+

        impl Role {
            pub fn in_theme(self, theme: Theme) -> &'static str {
                match self {
                    $(Self::$role => {
                        const COLORS: [&str; Theme::ALL.len()] = [$($hex),+];
                        COLORS[theme as usize]
                    },)+
                }
            }
        }
    };
}

palette! {
    // Rosé Pine Moon, Graphite, Warm Charcoal, Paper, Rex, Moshi, Kanagawa, Midnight, Ember, Porcelain.
    // Rex and Moshi adapt their dark chrome to Collie. Kanagawa uses Wave's core hues.
    CANVAS: Canvas = ["#1d1b2e", "#171c1e", "#211c1b", "#e8e5e1", "#181819", "#101210", "#16161d", "#080e1b", "#1a101a", "#e1e9f1"];
    PANEL: Panel = ["#232136", "#1c2325", "#292321", "#f7f5f1", "#222223", "#191a19", "#1f1f28", "#0f182a", "#241824", "#f5f9fe"];
    CHROME: Chrome = ["#2a273f", "#232c2e", "#322925", "#eeece8", "#2b2b2d", "#222522", "#2a2a37", "#152139", "#302030", "#ebf1f8"];
    FIELD: Field = ["#1f1d30", "#171f21", "#241e1c", "#fffdf9", "#1a1a1b", "#121512", "#181820", "#0b1425", "#20131e", "#ffffff"];
    BORDER: Border = ["#393552", "#354346", "#483c36", "#d3cdd4", "#3b3b3e", "#343b34", "#414154", "#2b3b57", "#493242", "#c4d2e0"];
    OPTION_HOVER: OptionHover = ["#343149", "#2b3739", "#3d312c", "#e6e2e7", "#333335", "#29302a", "#30303e", "#1d2c48", "#3c293a", "#e0eaf4"];
    SELECTED: Selected = ["#44415a", "#334648", "#4c3c36", "#ded8e2", "#38383d", "#263928", "#35364a", "#243958", "#4c3041", "#d0e2f2"];
    PRIMARY: Primary = ["#514663", "#31524a", "#5d4438", "#ded2e7", "#3d4150", "#2c4831", "#354764", "#184660", "#663643", "#c4dff4"];
    PRIMARY_HOVER: PrimaryHover = ["#5e5273", "#3b6258", "#6e4e3f", "#d3c4e0", "#4a5064", "#365539", "#415779", "#215573", "#7c3e48", "#b5d3ed"];
    DANGER: Danger = ["#71384b", "#6e3844", "#713b43", "#f0cbd2", "#63353c", "#603337", "#653444", "#662e47", "#71293e", "#fad8df"];
    DANGER_HOVER: DangerHover = ["#834458", "#804453", "#84454e", "#e7bac4", "#754048", "#753d43", "#774052", "#79344d", "#862f43", "#f3c2ce"];
    ERROR_PANEL: ErrorPanel = ["#3b272e", "#35272d", "#3b2a2c", "#f4dce0", "#35282b", "#312424", "#34242d", "#361f34", "#401c2b", "#ffe9ee"];
    TEXT: Text = ["#e0def4", "#e6efea", "#f1e8dc", "#302b35", "#f1f0ef", "#e9efe7", "#dcd7ba", "#e3eeff", "#ffece2", "#172d43"];
    PROSE: Prose = ["#c9c6de", "#cbdad3", "#e2d0c3", "#4e4651", "#cececf", "#c6d0c4", "#c8c093", "#c6d9f4", "#ebd1c9", "#354b61"];
    MUTED: Muted = ["#a7a3bf", "#a6b8b5", "#bda9a0", "#605865", "#a9a9af", "#a0ad9e", "#a6a295", "#9eb4d3", "#c8aaa9", "#4e6276"];
    QUIET: Quiet = ["#6e6a86", "#708b88", "#8a756b", "#817785", "#86868c", "#788677", "#83808e", "#667da0", "#966c78", "#73889c"];
    ACCENT: Accent = ["#ea9a97", "#91cfb9", "#eab497", "#995244", "#9daff4", "#75fb4c", "#7e9cd8", "#58dcf4", "#ff946a", "#006c87"];
    ACCENT_TEXT: AccentText = ["#efa7a3", "#9ad3bf", "#f1c3aa", "#834238", "#b2bfff", "#a5e48c", "#9cabca", "#83e9fc", "#ffb795", "#005674"];
    WORKING: Working = ["#f6c177", "#e6bd79", "#f0ca93", "#784d1d", "#ebc278", "#e8c887", "#e6c384", "#f6c77a", "#ffd089", "#804807"];
    BLOCKED: Blocked = ["#eb6f92", "#f38a97", "#f18f9a", "#8e3346", "#f38e93", "#ef9294", "#ff969a", "#ff8799", "#ff8196", "#a12547"];
    ERROR_TEXT: ErrorText = ["#e8a3b8", "#ffacb1", "#f5b1b6", "#842d42", "#f4abae", "#f7a9ac", "#f4a9af", "#ffafbb", "#ffb1bd", "#902039"];
    DONE: Done = ["#9ccfd8", "#a4c8e3", "#a7c9b2", "#2a6267", "#9fcab8", "#8cd7a1", "#a8c681", "#83dcbc", "#b6daa1", "#006253"];
    LINK: Link = ["#c6b7ff", "#a9e6ce", "#ffcfaf", "#5e4279", "#b1c1ff", "#9be6bd", "#a3bdf1", "#a7caff", "#f3b9e2", "#234e9e"];
    PANE_EDGE: PaneEdge = ["#302c44", "#2b3537", "#3c322d", "#dedad7", "#2d2d30", "#262c26", "#30303f", "#20314d", "#392535", "#d5e1ed"];
    PANE_FOCUS: PaneFocus = ["#8776b5", "#6f9e96", "#967865", "#796888", "#788dbf", "#6ca478", "#7e9cd8", "#4facd4", "#d47e74", "#31739b"];
    INFO: Info = ["#b7c9f4", "#b4d4ed", "#b6c9e8", "#435a83", "#b9c6ea", "#a5c8ed", "#aec5eb", "#95cfff", "#bdcafb", "#23558c"];
    PINE: Pine = ["#3e8fb0", "#66a8ab", "#75a99d", "#246374", "#82adba", "#70b7a0", "#7fb4ca", "#65c8dc", "#81cbbe", "#086576"];
    IRIS: Iris = ["#c4a7e7", "#c0bbed", "#d1b4d7", "#714c86", "#c9b7e9", "#c8b7e1", "#c0afd9", "#cab5ff", "#e7aeec", "#6c4096"];
    HIGHLIGHT_HIGH: HighlightHigh = ["#56526e", "#516362", "#63534b", "#a69aae", "#56565e", "#4e6450", "#54546d", "#496187", "#714956", "#8faabd"];
    SUBTLE: Subtle = ["#908caa", "#829894", "#a18d82", "#64596b", "#9b9ca5", "#92a18f", "#9a96a6", "#8ba3c5", "#b7989c", "#536982"];
    WAITING: Waiting = ["#97c5d3", "#a0c9dc", "#a7c0bb", "#43616c", "#a9c8de", "#a5cbd7", "#9dc3d7", "#9bdfed", "#98d7d4", "#185b72"];
    DIFF_ADDED: DiffAdded = ["#203638", "#21352e", "#2c392c", "#e8f0e4", "#23352e", "#142b20", "#2b3328", "#112e31", "#253329", "#e0f3ec"];
    DIFF_ADDED_FOCUS: DiffAddedFocus = ["#263f40", "#2b4338", "#31452d", "#d5e8d5", "#2b3e34", "#1b3728", "#333f30", "#163937", "#2d3c2d", "#cce9dd"];
    DIFF_ADDED_INLINE: DiffAddedInline = ["#426f65", "#497460", "#586d4c", "#93bc9a", "#4a7360", "#3e7856", "#526747", "#387467", "#637c50", "#7dbca3"];
    DIFF_REMOVED: DiffRemoved = ["#3c293f", "#37282d", "#432e32", "#f4e6e9", "#39282c", "#352324", "#43242b", "#322036", "#401e2a", "#fbe7eb"];
    DIFF_REMOVED_FOCUS: DiffRemovedFocus = ["#593a54", "#573946", "#613d40", "#efdae0", "#493239", "#452b30", "#52313a", "#46263b", "#502534", "#f5d5dc"];
    DIFF_REMOVED_INLINE: DiffRemovedInline = ["#793f58", "#784b57", "#804953", "#d893a3", "#79464d", "#7a4248", "#784653", "#894559", "#983d58", "#e991a3"];
    GREEN: Green = ["#a3cfb5", "#91cfb9", "#a7c9b2", "#356337", "#95cb99", "#75dc62", "#98bb6c", "#83dcbc", "#b6daa1", "#006253"];
    SCRIM: Scrim = ["#0b0914", "#040909", "#100807", "#201929", "#060609", "#030803", "#090912", "#010511", "#10040d", "#081b32"];
    TERMINAL_CURSOR: TerminalCursor = ["#c6b7ff", "#91cfb9", "#eab497", "#834238", "#9daff4", "#75fb4c", "#7e9cd8", "#58dcf4", "#ff946a", "#006c87"];
    TERMINAL_SELECTION: TerminalSelection = ["#544969", "#28554e", "#62443a", "#d7cee6", "#3a496b", "#284f30", "#344e77", "#194969", "#713547", "#b9dced"];
    ANSI_BLUE: AnsiBlue = ["#93b4f6", "#8fbade", "#91b7db", "#335d91", "#92acf6", "#84b6eb", "#7e9cd8", "#78acff", "#99b5f1", "#245cb4"];
    ANSI_BRIGHT_GREEN: AnsiBrightGreen = ["#bde8c6", "#b4e4c9", "#c6e4b4", "#1b542f", "#b7e6ba", "#a4f58d", "#b7d98f", "#a1f4d2", "#d5efb4", "#004b40"];
    ANSI_BRIGHT_YELLOW: AnsiBrightYellow = ["#ffdaa5", "#ffdb9e", "#ffdbb3", "#643711", "#ffe19b", "#f8e495", "#ffe2a0", "#ffe1ab", "#ffe5b2", "#663708"];
    ANSI_BRIGHT_MAGENTA: AnsiBrightMagenta = ["#e6c8ff", "#e0ceff", "#f6d0fa", "#592d72", "#e1c6ff", "#eacaf6", "#dfbcf5", "#e0caff", "#fcd0ff", "#562e7a"];
    ANSI_BRIGHT_CYAN: AnsiBrightCyan = ["#a4e5ef", "#a1e1df", "#a7e0d7", "#135869", "#b3e6f5", "#97e9d1", "#a0dfe9", "#9cf0ff", "#a8ede0", "#004f67"];
    SYNTAX_COMMENT: SyntaxComment = ["#c9c6de", "#cbdad3", "#e2d0c3", "#4e4651", "#cececf", "#c6d0c4", "#c8c093", "#c6d9f4", "#ebd1c9", "#354b61"];
    SYNTAX_STRING: SyntaxString = ["#a3cfb5", "#91cfb9", "#a7c9b2", "#356337", "#95cb99", "#75dc62", "#a4c882", "#83dcbc", "#b6daa1", "#006253"];
    SYNTAX_LITERAL: SyntaxLiteral = ["#f6c177", "#e6bd79", "#f0ca93", "#784d1d", "#ebc278", "#e8c887", "#e6c384", "#f6c77a", "#ffd089", "#804807"];
    SYNTAX_KEYWORD: SyntaxKeyword = ["#d1b2f4", "#c0bbed", "#d1b4d7", "#69467c", "#c9b7e9", "#c8b7e1", "#c5b4dc", "#cab5ff", "#e7aeec", "#6c4096"];
    SYNTAX_NAME: SyntaxName = ["#b7c9f4", "#b4d4ed", "#b6c9e8", "#435a83", "#b9c6ea", "#a5c8ed", "#aec5eb", "#95cfff", "#bdcafb", "#23558c"];
}

// VT indices 0-7 followed by their bright counterparts. Keep semantic
// hues consistent with the rest of the workspace.
pub const ANSI: [Role; 16] = [
    FIELD, BLOCKED, GREEN, WORKING, ANSI_BLUE, IRIS, PINE, PROSE,
    MUTED, ERROR_TEXT, ANSI_BRIGHT_GREEN, ANSI_BRIGHT_YELLOW, INFO,
    ANSI_BRIGHT_MAGENTA, ANSI_BRIGHT_CYAN, TEXT,
];

pub fn secondary_text(on_selected_background: bool) -> Role {
    if on_selected_background { PROSE } else { MUTED }
}

pub fn option_hover(selected: bool) -> Role {
    if selected { SELECTED } else { OPTION_HOVER }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: &str) -> f64 {
        let (channels, rest) = color.as_bytes()[1..].as_chunks::<2>();
        assert!(channels.len() == 3 && rest.is_empty());
        [0.2126, 0.7152, 0.0722]
            .into_iter()
            .zip(channels)
            .map(|(weight, channel)| {
                let value = u8::from_str_radix(std::str::from_utf8(channel).unwrap(), 16).unwrap();
                let value = f64::from(value) / 255.0;
                weight
                    * if value <= 0.04045 {
                        value / 12.92
                    } else {
                        ((value + 0.055) / 1.055).powf(2.4)
                    }
            })
            .sum()
    }

    fn check(ink: Role, background: Role, threshold: f64) {
        for theme in Theme::ALL {
            let foreground = luminance(ink.in_theme(theme));
            let surface = luminance(background.in_theme(theme));
            let contrast = contrast(foreground, surface);
            assert!(
                contrast >= threshold,
                "{theme:?}: {ink:?} on {background:?} is {contrast:.2}:1, expected {threshold:.1}:1"
            );
        }
    }

    fn contrast(foreground: f64, background: f64) -> f64 {
        (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
    }

    #[test]
    fn palettes_round_trip_and_keep_terminal_controls_visible() {
        for (index, theme) in Theme::ALL.into_iter().enumerate() {
            assert_eq!(index, theme as usize);
            let saved = serde_json::to_value(theme).unwrap();
            assert_eq!(saved, theme.key());
            assert_eq!(serde_json::from_value::<Theme>(saved).unwrap(), theme);
            assert_eq!(theme.is_dark(), luminance(PANEL.in_theme(theme)) < 0.5);
        }
        check(TEXT, TERMINAL_SELECTION, 4.5);
        check(TERMINAL_CURSOR, PANEL, 4.5);
        check(WORKING, PANEL, 4.5);
    }

    #[test]
    fn task_metadata_is_legible_on_standard_hover_and_selected_rows() {
        for (tone, background) in [
            (secondary_text(false), PANEL),
            (secondary_text(false), CHROME),
            (secondary_text(false), OPTION_HOVER),
            (secondary_text(true), SELECTED),
        ] {
            check(tone, background, 4.5);
        }
    }

    #[test]
    fn action_and_review_status_text_remains_legible_on_interactive_surfaces() {
        for (ink, backgrounds) in [
            (TEXT, [PRIMARY, PRIMARY_HOVER, DANGER, DANGER_HOVER]),
            (ERROR_TEXT, [PANEL, CHROME, SELECTED, FIELD]),
            (ACCENT_TEXT, [PANEL, CHROME, SELECTED, FIELD]),
            (LINK, [PANEL, CHROME, SELECTED, FIELD]),
        ] {
            for background in backgrounds {
                check(ink, background, 4.5);
            }
        }
        check(ERROR_TEXT, ERROR_PANEL, 4.5);
        check(PROSE, ERROR_PANEL, 4.5);
        check(PANE_FOCUS, PANEL, 3.0);
    }

    #[test]
    fn reference_labels_remain_legible_when_hovered_or_focused() {
        for ink in [PROSE, ACCENT_TEXT, IRIS, DONE, WAITING, WORKING, LINK, INFO] {
            check(ink, CHROME, 4.5);
            check(ink, SELECTED, 4.5);
        }
    }

    #[test]
    fn diff_syntax_is_legible_over_a_highlighted_inline_change() {
        let opacity = f64::from(DIFF_INLINE_OPACITY);
        for theme in Theme::ALL {
            for (row, inline) in [
                (DIFF_ADDED_FOCUS, DIFF_ADDED_INLINE),
                (DIFF_REMOVED_FOCUS, DIFF_REMOVED_INLINE),
            ] {
                let background = luminance(row.in_theme(theme)) * (1.0 - opacity)
                    + luminance(inline.in_theme(theme)) * opacity;
                for ink in [TEXT, PROSE, DONE, WORKING, LINK, INFO, SYNTAX_COMMENT, SYNTAX_STRING, SYNTAX_LITERAL, SYNTAX_KEYWORD, SYNTAX_NAME] {
                    let ratio = contrast(luminance(ink.in_theme(theme)), background);
                    assert!(
                        ratio >= 4.5,
                        "{theme:?}: {ink:?} above {inline:?} is {ratio:.2}:1"
                    );
                }
            }
        }
    }
}
