use rune::{Color, El, text};

use crate::{
    theme,
    ui::{color, font},
};

pub(super) fn badge(name: &str, hex: Option<&str>, small: bool) -> El {
    let base = hex
        .filter(|hex| hex.len() == 6 && hex.bytes().all(|ch| ch.is_ascii_hexdigit()))
        .and_then(|hex| rune::color::hex(&format!("#{hex}")))
        .unwrap_or_else(|| color(theme::MUTED));
    let fill = color(theme::CHROME).mix(base, 0.14);
    let luminance = base.luminance();
    let floor = (fill.luminance() + 0.05) * 4.5 - 0.05;
    let foreground = if luminance < floor {
        base.mix(Color::WHITE, (floor - luminance) / (1.0 - luminance))
    } else {
        base
    };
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
