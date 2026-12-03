//! Shared colors for the desktop chrome. Live terminal programs keep their own palette.

pub const CANVAS: &str = "#1d1b2e";
pub const PANEL: &str = "#232136";
pub const CHROME: &str = "#2a273f";
pub const FIELD: &str = "#1f1d30";
pub const BORDER: &str = "#393552";
pub const SELECTED: &str = "#44415a";
pub const PRIMARY: &str = "#514663";
pub const PRIMARY_HOVER: &str = "#5e5273";
pub const DANGER: &str = "#71384b";
pub const DANGER_HOVER: &str = "#834458";
pub const TEXT: &str = "#e0def4";
// Running prose under a TEXT title: a step softer, so the title reads first.
pub const PROSE: &str = "#c9c6de";
pub const MUTED: &str = "#a7a3bf";
pub const QUIET: &str = "#6e6a86";
pub const ACCENT: &str = "#ea9a97";
pub const ACCENT_TEXT: &str = "#efa7a3";
pub const WORKING: &str = "#f6c177";
pub const BLOCKED: &str = "#eb6f92";
pub const ERROR_TEXT: &str = "#e8a3b8";
pub const DONE: &str = "#9ccfd8";
pub const LINK: &str = "#c6b7ff";
pub const PANE_FOCUS: &str = "#8776b5";
pub const INFO: &str = "#b7c9f4";
// Brief reference kinds and PR review states, from the same Rose Pine Moon palette.
pub const PINE: &str = "#3e8fb0";
pub const IRIS: &str = "#c4a7e7";
// PR mark halves Herdr draws from the same palette: a quiet half with no news or a
// draft, and checks still running.
pub const HIGHLIGHT_HIGH: &str = "#56526e";
pub const SUBTLE: &str = "#908caa";

pub fn secondary_text(on_selected_background: bool) -> &'static str {
    if on_selected_background { PROSE } else { MUTED }
}

pub const DIFF_ADDED: &str = "#203638";
pub const DIFF_ADDED_FOCUS: &str = "#315758";
pub const DIFF_ADDED_INLINE: &str = "#426f65";
pub const DIFF_REMOVED: &str = "#3c293f";
pub const DIFF_REMOVED_FOCUS: &str = "#593a54";
pub const DIFF_REMOVED_INLINE: &str = "#793f58";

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

    #[test]
    fn task_metadata_is_legible_on_standard_hover_and_selected_rows() {
        for (tone, background) in [
            (secondary_text(false), PANEL),
            (secondary_text(false), CHROME),
            (secondary_text(true), SELECTED),
        ] {
            let contrast = (luminance(tone) + 0.05) / (luminance(background) + 0.05);
            assert!(contrast >= 4.5, "{tone} on {background} is {contrast:.2}:1");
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
                let contrast = (luminance(ink) + 0.05) / (luminance(background) + 0.05);
                assert!(contrast >= 4.5, "{ink} on {background} is {contrast:.2}:1");
            }
        }
    }
}
