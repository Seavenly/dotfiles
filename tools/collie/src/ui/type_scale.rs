//! Shared text styles for workspace chrome. Terminal glyphs use their own cell metrics.
use rune::tok::TextStyle;

pub(crate) fn title() -> TextStyle {
    super::font(14.0, 650.0)
}

pub(crate) fn search() -> TextStyle {
    super::font(15.0, 500.0)
}

pub(crate) fn control() -> TextStyle {
    super::font(12.0, 500.0)
}

pub(crate) fn metadata() -> TextStyle {
    super::font(11.0, 500.0)
}

pub(crate) fn result_title() -> TextStyle {
    super::font(13.0, 550.0)
}

pub(crate) fn heading() -> TextStyle {
    super::font(15.0, 650.0)
}

pub(crate) fn section() -> TextStyle {
    super::font(13.0, 650.0)
}

pub(crate) fn body() -> TextStyle {
    super::font(13.0, 500.0)
}

pub(crate) fn emphasis() -> TextStyle {
    super::font(12.0, 650.0)
}

pub(crate) fn caption() -> TextStyle {
    super::font(11.0, 650.0)
}
