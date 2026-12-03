use std::rc::Rc;

use rune::{El, Key, Tx, col, el, row, text};

use crate::{
    State, theme,
    ui::{chrome_button, color, font, keycap, menu_control},
};

type Activate = Rc<dyn Fn(&mut State, &mut Tx)>;

pub(super) struct Item {
    pub key: &'static str,
    pub title: String,
    selected: bool,
    pub disabled: bool,
    pub help: Option<&'static str>,
    pub shortcut: Option<String>,
    action: Activate,
}

pub(super) fn item(
    key: &'static str,
    title: impl Into<String>,
    selected: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> Item {
    Item {
        key,
        title: title.into(),
        selected,
        disabled: false,
        help: None,
        shortcut: None,
        action: Rc::new(action),
    }
}

impl Item {
    pub(super) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(super) fn help(mut self, help: &'static str) -> Self {
        self.help = Some(help);
        self
    }

    pub(super) fn run(&self, s: &mut State, tx: &mut Tx) {
        if !self.disabled {
            (self.action)(s, tx);
        }
    }

    pub(super) fn row(&self, key: &str, title: &str) -> El {
        let action = self.action.clone();
        let mut button = menu_control(key, title, self.selected, move |s, tx| action(s, tx))
            .w_full()
            .min_w(0.0)
            .h(24.0)
            .px(7.0)
            .gap(6.0)
            .disabled(self.disabled);
        if let Some(help) = self.help {
            button = button.help(help);
        }
        if let Some(shortcut) = &self.shortcut {
            button = button.shortcut_hint(shortcut).child(el().grow(1.0)).child(
                text(shortcut)
                    .font(font(10.5, 550.0).mono())
                    .color(color(theme::secondary_text(true))),
            );
        }
        button
    }

    fn radio(&self) -> El {
        let action = self.action.clone();
        let button = chrome_button(self.key, &self.title, self.selected, move |s, tx| {
            action(s, tx)
        })
        .role("menuitemradio")
        .checked(self.selected)
        .focus_selected(self.selected)
        .h(24.0)
        .w(0.0)
        .min_w(0.0)
        .grow(1.0)
        .px(2.0)
        .fill(color(if self.selected {
            theme::SELECTED
        } else {
            theme::FIELD
        }));
        if let Some(help) = self.help {
            button.help(help)
        } else {
            button
        }
    }
}

pub(super) enum Control {
    Row(Item),
    Choices(&'static str, Box<[Item; 3]>),
}

pub(super) fn option(mut item: Item, shortcut: Option<&str>) -> Control {
    item.shortcut = shortcut.map(|shortcut| keycap(shortcut).into_owned());
    Control::Row(item)
}

impl Control {
    pub(super) fn view(&self) -> El {
        match self {
            Self::Row(item) => item.row(item.key, &item.title),
            Self::Choices(title, items) => choice_row(title, items),
        }
    }

    pub(super) fn candidates(&self) -> impl Iterator<Item = (&Item, Option<&'static str>)> {
        let (items, group): (&[Item], _) = match self {
            Self::Row(item) => (std::slice::from_ref(item), None),
            Self::Choices(title, items) => (items.as_slice(), Some(*title)),
        };
        items.iter().map(move |item| (item, group))
    }
}

pub(super) struct Section {
    title: &'static str,
    pub controls: Vec<Control>,
}

pub(super) fn section(title: &'static str, controls: impl IntoIterator<Item = Control>) -> Section {
    Section {
        title,
        controls: controls.into_iter().collect(),
    }
}

impl Section {
    pub(super) fn view(&self, header_control: Option<El>) -> El {
        col()
            .w_full()
            .min_w(0.0)
            .gap(1.0)
            .child(
                row()
                    .min_w(0.0)
                    .min_h(20.0)
                    .items_center()
                    .px(7.0)
                    .child(
                        text(self.title)
                            .font(font(10.5, 650.0))
                            .color(color(theme::MUTED))
                            .grow(1.0),
                    )
                    .children(header_control),
            )
            .children(self.controls.iter().map(Control::view))
    }
}

fn choice_row(title: &str, items: &[Item; 3]) -> El {
    let keys = items.each_ref().map(|item| item.key);
    col()
        .role("group")
        .label(title)
        .on_key(move |_: &mut State, event, tx| {
            if event.mods != Default::default() {
                return false;
            }
            let Some(index) = keys.iter().position(|&key| tx.focused() == Some(key)) else {
                return false;
            };
            let next = match event.key {
                Key::Left => index.checked_sub(1).and_then(|index| keys.get(index)),
                Key::Right => keys.get(index + 1),
                _ => return false,
            };
            if let Some(key) = next {
                tx.focus(*key, true);
            }
            tx.live_only();
            true
        })
        .w_full()
        .min_w(0.0)
        .gap(3.0)
        .px(6.0)
        .py(2.0)
        .child(
            text(title)
                .font(font(10.5, 550.0))
                .color(color(theme::MUTED)),
        )
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(3.0)
                .children(items.iter().map(Item::radio)),
        )
}
