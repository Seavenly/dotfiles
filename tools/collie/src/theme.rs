//! Semantic colors for Collie's interface. Terminal ANSI and authored report colors are separate.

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
}

impl Theme {
    pub fn name(self) -> &'static str {
        match self {
            Self::Moon => "Rosé Pine Moon",
            Self::Graphite => "Graphite",
            Self::Warm => "Warm Charcoal",
        }
    }
}

impl<'de> Deserialize<'de> for Theme {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // An unfamiliar value must not discard the rest of an existing Command profile.
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(match value.as_str() {
            Some("graphite") => Self::Graphite,
            Some("warm") => Self::Warm,
            _ => Self::Moon,
        })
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
        self.in_theme(ACTIVE.get())
    }
}

// Each role names one semantic position, even when two positions share a palette value.
macro_rules! palette {
    ($($constant:ident: $role:ident = [$moon:literal, $graphite:literal, $warm:literal];)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Role {
            $($role,)+
        }

        $(pub const $constant: Role = Role::$role;)+

        impl Role {
            pub fn in_theme(self, theme: Theme) -> &'static str {
                match self {
                    $(Self::$role => match theme {
                        Theme::Moon => $moon,
                        Theme::Graphite => $graphite,
                        Theme::Warm => $warm,
                    },)+
                }
            }
        }
    };
}

palette! {
    // Rosé Pine Moon, Graphite, Warm Charcoal.
    CANVAS: Canvas = ["#1d1b2e", "#171c1e", "#211c1b"];
    PANEL: Panel = ["#232136", "#1c2325", "#292321"];
    CHROME: Chrome = ["#2a273f", "#232c2e", "#322925"];
    FIELD: Field = ["#1f1d30", "#171f21", "#241e1c"];
    BORDER: Border = ["#393552", "#354346", "#483c36"];
    SELECTED: Selected = ["#44415a", "#334648", "#4c3c36"];
    PRIMARY: Primary = ["#514663", "#31524a", "#5d4438"];
    PRIMARY_HOVER: PrimaryHover = ["#5e5273", "#3b6258", "#6e4e3f"];
    DANGER: Danger = ["#71384b", "#6e3844", "#713b43"];
    DANGER_HOVER: DangerHover = ["#834458", "#804453", "#84454e"];
    ERROR_PANEL: ErrorPanel = ["#3b272e", "#35272d", "#3b2a2c"];
    TEXT: Text = ["#e0def4", "#e6efea", "#f1e8dc"];
    PROSE: Prose = ["#c9c6de", "#cbdad3", "#e2d0c3"];
    MUTED: Muted = ["#a7a3bf", "#a6b8b5", "#bda9a0"];
    QUIET: Quiet = ["#6e6a86", "#708b88", "#8a756b"];
    ACCENT: Accent = ["#ea9a97", "#91cfb9", "#eab497"];
    ACCENT_TEXT: AccentText = ["#efa7a3", "#9ad3bf", "#f1c3aa"];
    WORKING: Working = ["#f6c177", "#e6bd79", "#f0ca93"];
    BLOCKED: Blocked = ["#eb6f92", "#f38a97", "#f18f9a"];
    ERROR_TEXT: ErrorText = ["#e8a3b8", "#ffacb1", "#f5b1b6"];
    DONE: Done = ["#9ccfd8", "#a4c8e3", "#a7c9b2"];
    LINK: Link = ["#c6b7ff", "#a9e6ce", "#ffcfaf"];
    PANE_FOCUS: PaneFocus = ["#8776b5", "#6f9e96", "#967865"];
    INFO: Info = ["#b7c9f4", "#b4d4ed", "#b6c9e8"];
    PINE: Pine = ["#3e8fb0", "#66a8ab", "#75a99d"];
    IRIS: Iris = ["#c4a7e7", "#c0bbed", "#d1b4d7"];
    HIGHLIGHT_HIGH: HighlightHigh = ["#56526e", "#516362", "#63534b"];
    SUBTLE: Subtle = ["#908caa", "#829894", "#a18d82"];
    WAITING: Waiting = ["#97c5d3", "#a0c9dc", "#a7c0bb"];
    DIFF_ADDED: DiffAdded = ["#203638", "#21352e", "#2c392c"];
    DIFF_ADDED_FOCUS: DiffAddedFocus = ["#263f40", "#2b4338", "#31452d"];
    DIFF_ADDED_INLINE: DiffAddedInline = ["#426f65", "#497460", "#586d4c"];
    DIFF_REMOVED: DiffRemoved = ["#3c293f", "#37282d", "#432e32"];
    DIFF_REMOVED_FOCUS: DiffRemovedFocus = ["#593a54", "#573946", "#613d40"];
    DIFF_REMOVED_INLINE: DiffRemovedInline = ["#793f58", "#784b57", "#804953"];
}

pub fn secondary_text(on_selected_background: bool) -> Role {
    if on_selected_background { PROSE } else { MUTED }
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
        for theme in [Theme::Moon, Theme::Graphite, Theme::Warm] {
            let foreground = luminance(ink.in_theme(theme));
            let surface = luminance(background.in_theme(theme));
            let contrast = (foreground.max(surface) + 0.05) / (foreground.min(surface) + 0.05);
            assert!(
                contrast >= threshold,
                "{theme:?}: {ink:?} on {background:?} is {contrast:.2}:1, expected {threshold:.1}:1"
            );
        }
    }

    #[test]
    fn task_metadata_is_legible_on_standard_hover_and_selected_rows() {
        for (tone, background) in [
            (secondary_text(false), PANEL),
            (secondary_text(false), CHROME),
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
    }

    #[test]
    fn diff_syntax_is_legible_over_a_highlighted_inline_change() {
        let opacity = f64::from(DIFF_INLINE_OPACITY);
        for theme in [Theme::Moon, Theme::Graphite, Theme::Warm] {
            for (row, inline) in [
                (DIFF_ADDED_FOCUS, DIFF_ADDED_INLINE),
                (DIFF_REMOVED_FOCUS, DIFF_REMOVED_INLINE),
            ] {
                let background = luminance(row.in_theme(theme)) * (1.0 - opacity)
                    + luminance(inline.in_theme(theme)) * opacity;
                for ink in [TEXT, PROSE, DONE, WORKING, LINK, INFO] {
                    let ratio = (luminance(ink.in_theme(theme)) + 0.05) / (background + 0.05);
                    assert!(
                        ratio >= 4.5,
                        "{theme:?}: {ink:?} above {inline:?} is {ratio:.2}:1"
                    );
                }
            }
        }
    }
}
