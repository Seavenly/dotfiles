use rune::TextEdit;
use rune_rex_prototype::hq::Wait;

#[derive(Default)]
pub(crate) struct TimerDraft {
    value: TextEdit,
    original: Option<String>,
}

impl TimerDraft {
    pub(crate) fn open(wait: Option<&Wait>) -> Self {
        let Some(wait) = wait.filter(|wait| wait.until > 0) else {
            return Self::default();
        };
        let text = wait
            .local_time
            .clone()
            .or_else(|| wait.calendar_time.clone())
            .unwrap_or_else(|| {
                wait.until
                    .saturating_sub(crate::ui::unix_time())
                    .div_ceil(60)
                    .max(1)
                    .to_string()
            });
        Self {
            value: TextEdit::new(&text),
            original: Some(text),
        }
    }

    pub(crate) fn keeps_deadline(&self) -> bool {
        self.original.as_deref() == Some(self.text()) && self.value.is_pristine()
    }

    pub(crate) fn text(&self) -> &str {
        &self.value.text
    }

    pub(super) fn field(&self) -> &TextEdit {
        &self.value
    }

    pub(super) fn edit(&mut self) -> &mut TextEdit {
        &mut self.value
    }

    pub(super) fn replace(&mut self, text: impl Into<String>) {
        self.original = None;
        self.value.replace_text(text);
    }
}
