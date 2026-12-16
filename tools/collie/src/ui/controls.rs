//! Layout can be wide and still need touch targets, for example on an unfolded phone.
use rune::{El, Tx};

use super::chrome_button;
use crate::State;

pub(crate) fn target_size(touch: bool, desktop: f32) -> f32 {
    if touch { desktop.max(44.0) } else { desktop }
}

/// The scroll viewport can change without rebuilding the search field
/// (keyboard, fold, pane resize). Read it at the time of the key press.
#[derive(Default)]
pub(crate) struct ListViewport(std::rc::Rc<std::cell::Cell<rune::ScrollPos>>);

impl ListViewport {
    pub fn observe(&self) -> impl Fn(rune::ScrollPos) + 'static {
        let position = self.0.clone();
        move |pos| position.set(pos)
    }

    pub fn offset(&self) -> f32 {
        self.0.get().offset[1]
    }

    pub fn page(&self, count: usize) -> usize {
        let pos = self.0.get();
        let height = pos.viewport[1];
        let extent = (height + pos.max[1]).max(1.0);
        ((height * count as f32 / extent).floor() as usize).max(1)
    }

    /// Arrow keys cycle through matches. Page keys stop at the ends.
    pub fn next(&self, key: &rune::Key, down: bool, current: usize, count: usize) -> usize {
        debug_assert!(current < count);
        match key {
            rune::Key::PageDown => current.saturating_add(self.page(count)).min(count - 1),
            rune::Key::PageUp => current.saturating_sub(self.page(count)),
            _ if down => (current + 1) % count,
            _ => (current + count - 1) % count,
        }
    }
}

/// Open a related page within Settings.
pub(crate) fn settings_link(
    key: &str,
    title: &str,
    detail: &str,
    height: f32,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let name = if detail.is_empty() {
        title.into()
    } else {
        format!("{title}, {detail}")
    };
    chrome_button(key, title, false, action)
        .label(name)
        .w_full()
        .h(height)
        .justify_start()
        .gap(6.)
        .px(5.)
        .child(rune::el().grow(1.))
        .children((!detail.is_empty()).then(|| super::label(detail).min_w(0.).truncate()))
        .child(super::label("›"))
}

/// The active pane stays selected as keyboard focus moves between tabs.
pub(crate) fn pane_tab(
    key: &str,
    title: &str,
    active: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    chrome_button(key, title, active, action)
        .role("tab")
        .focus_selected(active)
        .h(44.0)
        .min_w(44.0)
        .child(
            rune::el()
                .key(format!("{key}/underline"))
                .pin(Some(6.0), None, Some(6.0), Some(0.0))
                .h(2.0)
                .radius(1.0)
                .a11y_hidden()
                .fill(super::color(crate::theme::ACCENT))
                .animated_changes()
                .frame_motion(rune::Anim::INSTANT)
                .opacity(if active { 1.0 } else { 0.0 })
                .opacity_motion(super::motion::indicator(active)),
        )
}

pub(crate) fn clear_search(
    key: &'static str,
    input: &'static str,
    touch: bool,
    reset: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let size = target_size(touch, 28.);
    chrome_button(key, "×", false, move |s, tx| {
        reset(s, tx);
        tx.focus(input, tx.by_keys());
    })
    .size(size, size)
    .preserve_focus_on_press(true)
    .label("Clear search")
    .help("Clear search")
    .press_on_return()
}

/// Pin the clear action inside the field so typing the first character
/// cannot resize the field or move its neighbours.
pub(crate) fn search_field(query: El, clear: Option<El>, height: f32, touch: bool) -> El {
    let size = target_size(touch, 28.);
    let Some(button) = clear else {
        return query.h(height);
    };
    rune::row()
        .grow(1.)
        .min_w(0.)
        .h(height)
        .child(query.h(height).pr(size + 2.))
        .child(button.pin(None, Some((height - size) / 2.), Some(0.), None))
}

/// Keep the editable field and dismiss action in place between search modes.
pub(crate) fn search_bar(
    query: El,
    clear: Option<El>,
    switch: El,
    close: El,
    touch: bool,
    width: f32,
) -> El {
    let compact = width < 360.0;
    let action = |control: El| {
        control
            .h(target_size(touch, 28.0))
            .min_w(if touch { 44.0 } else { 0.0 })
            .px(if compact { 5.0 } else { 8.0 })
            .preserve_focus_on_press(true)
    };
    rune::row()
        .w_full()
        .h(50.0)
        .px(if compact { 6.0 } else { 12.0 })
        .items_center()
        .gap(if compact { 3.0 } else { 8.0 })
        .children((!compact).then(|| super::search_icon().a11y_hidden()))
        .child(search_field(
            query.tab_index(1).align_y(rune::Align::Center),
            clear,
            target_size(touch, 22.),
            touch,
        ))
        .child(action(switch))
        .child(action(close))
}

/// The whole label is actionable. Only the thumb moves when a preference changes.
pub(crate) fn setting_switch(
    key: &str,
    title: &str,
    enabled: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    use super::color;
    use crate::theme;
    use rune::el;

    let track = rune::row()
        .a11y_hidden()
        .size(28.0, 16.0)
        .items_center()
        .px(2.0)
        .radius(8.0)
        .fill(color(if enabled { theme::IRIS } else { theme::BORDER }))
        .child(
            el().key(format!("{key}/thumb"))
                .size(12.0, 12.0)
                .radius(6.0)
                .fill(color(if enabled { theme::PANEL } else { theme::TEXT }))
                .animated_changes()
                .offset(if enabled { 12.0 } else { 0.0 }, 0.0)
                .offset_motion(super::motion::response()),
        );
    chrome_button(key, title, false, action)
        .role("switch")
        .checked(enabled)
        .gap(8.0)
        .child(track)
}

/// Search hosts own their query and navigation. Selection and hover stay independent.
pub(crate) fn search_result(selected: bool, height: f32) -> El {
    use crate::theme;
    list_item(rune::row(), selected, theme::CHROME)
        .role("option")
        .focus_selected(selected)
        .tab_index(if selected { 2 } else { 0 })
        .press_on_return()
        .w_full()
        .min_w(0.0)
        .h(height)
        .px(9.0)
        .gap(10.0)
        .radius(5.0)
        .items_center()
        .children(selected.then(super::selection_edge))
}

pub(crate) fn search_input(
    query: &rune::TextEdit,
    key: &str,
    label: &str,
    results: &str,
    placeholder: &str,
) -> El {
    rune::text_input(query, super::type_scale::search())
        .key(key)
        .role("searchbox")
        .label(label)
        .controls(results)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(super::color(crate::theme::TEXT))
        .placeholder(placeholder, super::color(crate::theme::MUTED))
}

/// Apply the same selection and hover hierarchy across task lists and search.
/// The host retains its own role, activation, focus and keyboard navigation.
pub(crate) fn list_item(item: El, selected: bool, surface: crate::theme::Role) -> El {
    use crate::theme;
    super::motion::press(item)
        .focusable(true)
        .focus_ring(1.0, 0.0, super::color(theme::LINK))
        .radius(4.0)
        .fill(super::color(if selected {
            theme::SELECTED
        } else {
            surface
        }))
        .hover(super::color(theme::option_hover(selected)))
}

/// Handle plain navigation keys inside a dialog without moving focus off its actions.
pub(crate) fn scroll_key(target: &str, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    match event.key {
        rune::Key::Home => tx.scroll_to_instant(target, 0., 0.),
        rune::Key::End => tx.scroll_to_bottom_instant(target),
        rune::Key::PageUp => tx.scroll_page(target, -1),
        rune::Key::PageDown => tx.scroll_page(target, 1),
        _ => return false,
    }
    true
}

pub(crate) fn dialog(key: &str, title: impl Into<String>, surface: crate::theme::Role) -> El {
    rune::col()
        .key(key)
        .role("dialog")
        .label(title)
        .min_h(0.0)
        .min_w(0.0)
        .radius(8.0)
        .border(1.0, super::color(crate::theme::BORDER))
        .fill(super::color(surface))
}

#[derive(Clone, Copy)]
pub(crate) enum Feedback {
    Loading,
    Empty,
    Warning,
    Error,
    Success,
}

impl Feedback {
    fn tone(self) -> crate::theme::Role {
        use crate::theme;
        match self {
            Self::Loading | Self::Empty => theme::MUTED,
            Self::Warning => theme::WORKING,
            Self::Error => theme::ERROR_TEXT,
            Self::Success => theme::DONE,
        }
    }

    fn role(self) -> &'static str {
        if matches!(self, Self::Error) {
            "alert"
        } else {
            "status"
        }
    }

    pub(crate) fn mark(self) -> El {
        let tone = super::color(self.tone());
        let circle = rune::el().size(14.0, 14.0).radius(7.0).center();
        match self {
            Self::Loading => activity_ring(13.0, tone, None),
            Self::Empty => circle
                .border(1.0, tone)
                .child(rune::el().size(6.0, 1.0).fill(tone)),
            Self::Warning | Self::Error => circle.border(1.0, tone).child(
                rune::text("!")
                    .font(super::type_scale::caption())
                    .color(tone),
            ),
            Self::Success => circle.fill(tone.alpha(0.16)).child(
                rune::text("✓")
                    .font(super::type_scale::caption())
                    .color(tone),
            ),
        }
        .a11y_hidden()
    }

    /// Fixed-height places such as action headers need a label without a leading icon.
    pub(crate) fn text(self, message: &str) -> El {
        super::label(message)
            .role(self.role())
            .color(super::color(self.tone()))
    }

    pub(crate) fn row(self, message: &str) -> El {
        rune::row()
            .role(self.role())
            .label(message)
            .w_full()
            .min_w(0.0)
            .gap(7.0)
            .items_center()
            .child(self.mark())
            .child(
                super::label(message)
                    .a11y_hidden()
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap()
                    .color(super::color(self.tone())),
            )
    }

    pub(crate) fn panel(self, message: &str) -> El {
        rune::col()
            .role(self.role())
            .label(message)
            .grow(1.0)
            .w_full()
            .min_h(0.0)
            .center()
            .padding(18.0)
            .gap(8.0)
            .child(self.mark())
            .child(
                rune::text(message)
                    .a11y_hidden()
                    .font(super::type_scale::body())
                    .color(super::color(self.tone()))
                    .align(rune::Align::Center)
                    .wrap(),
            )
    }
}

/// A quarter arc shared with the agent status mark. Rune holds it still when
/// the user requests reduced motion.
pub(crate) fn activity_ring(diameter: f32, tone: rune::Color, center: Option<El>) -> El {
    const TURN: &[rune::Beat] = &[
        rune::Beat::new(0.0).rotate(0.0),
        rune::Beat::new(1.0)
            .rotate(std::f32::consts::TAU)
            .easing(rune::Easing::LINEAR),
    ];
    let ring = || rune::el().size(diameter, diameter).radius(diameter / 2.0);
    ring().border(2.0, tone.alpha(0.3)).child(
        ring()
            .border_sides([2.0, 0.0, 0.0, 0.0], tone)
            .sequence(rune::Sequence::new(TURN).repeating())
            .center()
            .children(center),
    )
}
