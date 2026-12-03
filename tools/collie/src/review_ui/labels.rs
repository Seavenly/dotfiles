use rune::{El, text};

use crate::{
    theme,
    ui::{color, font, readable_ink},
};

pub(super) fn badge(name: &str, hex: Option<&str>, small: bool) -> El {
    let base = hex
        .filter(|hex| hex.len() == 6 && hex.bytes().all(|ch| ch.is_ascii_hexdigit()))
        .and_then(|hex| rune::color::hex(&format!("#{hex}")))
        .unwrap_or_else(|| color(theme::MUTED));
    let fill = color(theme::CHROME).mix(base, 0.14);
    let foreground = readable_ink(base, fill, 4.5);
    text(name)
        .font(font(if small { 10.0 } else { 11.0 }, 550.0))
        .color(foreground)
        .fill(fill)
        .border(1.0, foreground.alpha(0.30))
        .radius(7.0)
        .px(if small { 5.0 } else { 7.0 })
        .py(if small { 1.0 } else { 2.0 })
        .help_when_truncated(name)
        .truncate()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_ink_has_contrast_on_light_and_dark_surfaces() {
        for appearance in theme::Theme::ALL {
            let surface = color(theme::CHROME.in_theme(appearance));
            for input in [
                None,
                Some("#ffffff"),
                Some("#fff5ad"),
                Some("#808080"),
                Some("#101010"),
            ] {
                let source = color(input.unwrap_or_else(|| theme::MUTED.in_theme(appearance)));
                let fill = surface.mix(source, 0.14);
                let ink = readable_ink(source, fill, 4.5);
                let a = fill.luminance();
                let b = ink.luminance();
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(
                    contrast >= 4.499,
                    "{appearance:?} with {input:?}: {contrast}"
                );
                assert!(
                    [ink.r, ink.g, ink.b]
                        .into_iter()
                        .all(|channel| (0.0..=1.0).contains(&channel))
                );
            }
        }
    }
}
