use std::time::Duration;

use rune::{El, Tx, text};
use rune_rex_prototype::{
    backend::Target,
    hq::{WaitUntil, wait_clock},
};
use time::{Date, PrimitiveDateTime, Time};

use crate::{
    State, WaitMode, theme,
    ui::{color, font, label},
};

const DEBOUNCE: Duration = Duration::from_millis(180);

pub(super) fn input(value: &str) -> Result<WaitUntil, &'static str> {
    let value = value.trim();
    match value.parse::<u64>() {
        Ok(minutes @ 1..=44_640) => Ok(WaitUntil::Seconds(minutes * 60)),
        Ok(_) => Err("Enter a duration in minutes, up to 31 days."),
        Err(_) if !value.is_empty() && value.chars().count() <= 128 => {
            Ok(WaitUntil::When(value.into()))
        }
        Err(_) => Err("Enter minutes or a time like Friday 3pm."),
    }
}

#[derive(Default)]
pub(super) struct View {
    reader: Option<wait_clock::Worker>,
    draft: Option<(Target, String)>,
    request: u64,
    due: Option<f64>,
    input_error: Option<&'static str>,
    preview: Option<Result<wait_clock::Preview, String>>,
    host: Option<PrimitiveDateTime>,
}

impl View {
    pub(super) fn preview_label(&self) -> Option<&str> {
        self.preview
            .as_ref()?
            .as_ref()
            .ok()
            .and_then(|preview| preview.deadline_label.as_deref())
    }

    pub(super) fn preview_error(&self) -> Option<&str> {
        self.input_error.or_else(|| match self.preview.as_ref()? {
            Ok(preview) => preview.message.as_deref(),
            Err(error) => Some(error.as_str()),
        })
    }

    pub(super) fn host_time(&self) -> Option<PrimitiveDateTime> {
        self.host
    }

    pub(super) fn preview_time(&self, s: &State) -> Option<PrimitiveDateTime> {
        if !self.matches_draft(s) {
            return None;
        }
        wall_time(self.preview.as_ref()?.as_ref().ok()?.deadline_time?)
    }

    pub(super) fn calendar_status(&self) -> &'static str {
        if self.reader.is_none() {
            "Calendar needs the HQ connection."
        } else if self.preview.is_some() {
            "Calendar unavailable from this HQ connection."
        } else {
            "Reading the Rex host’s calendar…"
        }
    }

    fn matches_draft(&self, s: &State) -> bool {
        self.draft.as_ref().is_some_and(|(target, value)| {
            s.wait_target.as_ref() == Some(target) && s.wait_time.text().trim() == value
        })
    }

    pub(super) fn set_reader(&mut self, reader: Option<wait_clock::Worker>) {
        *self = Self {
            reader,
            ..Self::default()
        };
    }
}

fn wall_time(value: wait_clock::WallTime) -> Option<PrimitiveDateTime> {
    let date =
        Date::from_calendar_date(value.year, value.month.try_into().ok()?, value.day).ok()?;
    Some(date.with_time(Time::from_hms(value.hour, value.minute, 0).ok()?))
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let view = &mut s.wait_clock;
    let Some(reader) = &view.reader else {
        return false;
    };
    let active = s
        .wait_target
        .as_ref()
        .filter(|_| s.wait_mode == WaitMode::Timer)
        .map(|target| (target, s.wait_time.text().trim()))
        .filter(|(_, value)| !value.is_empty() || s.wait_calendar.expanded);
    let previous = view
        .draft
        .as_ref()
        .map(|(target, value)| (target, value.as_str()));
    let now = tx.clock();
    let mut changed = active != previous;
    if changed {
        view.draft = active.map(|(target, value)| (target.clone(), value.into()));
        view.request = view.request.wrapping_add(1);
        view.input_error = None;
        view.preview = None;
        view.due = active.map(|_| now + DEBOUNCE.as_secs_f64());
        if let Some(due) = view.due {
            tx.wake_at(due);
        }
        if active.is_some() && s.wait_pending.is_none() {
            s.wait_error = None;
        }
    }
    for update in reader.updates() {
        if active.is_some() && update.request == view.request {
            view.preview = match update.result {
                Ok(Some(preview)) => {
                    if let Some(host) = preview.host_time.and_then(wall_time) {
                        view.host = Some(host);
                    }
                    Some(Ok(preview))
                }
                Ok(None) => Some(Err("The HQ service does not provide wait previews.".into())),
                Err(error) => Some(Err(error)),
            };
            changed = true;
        }
    }
    if view.due.is_some_and(|due| now >= due)
        && let Some((_, value)) = &view.draft
    {
        view.due = None;
        let until = if value.is_empty() {
            None
        } else {
            match input(value) {
                Ok(until) => Some(until),
                Err(error) => {
                    view.input_error = Some(error);
                    changed = true;
                    None
                }
            }
        };
        if let Err(error) = reader.preview(view.request, until) {
            view.preview = Some(Err(error.to_string()));
            changed = true;
        }
    }
    changed
}

pub(super) fn view(s: &State) -> El {
    let clock = &s.wait_clock;
    let original = s
        .wait_time
        .keeps_deadline()
        .then(|| {
            s.attention.waits.iter().find(|wait| {
                s.wait_target.as_ref() == Some(&wait.target)
                    && s.wait_edit_id.as_deref() == Some(&wait.id)
            })
        })
        .flatten();
    if let Some(original) = original.and_then(|wait| wait.deadline_label.as_deref()) {
        return shown_deadline(original);
    }
    if !clock.matches_draft(s) || s.wait_time.text().trim().is_empty() {
        return label("Clock times use the Rex host's timezone.").wrap();
    }
    if let Some(preview) = clock.preview_label() {
        shown_deadline(preview)
    } else if s.wait_error.is_none()
        && let Some(error) = clock.preview_error()
    {
        text(error)
            .key("wait-clock-error")
            .font(font(12.0, 500.0))
            .color(color(theme::WORKING))
            .wrap()
    } else {
        label("Clock times use the Rex host's timezone.").wrap()
    }
}

fn shown_deadline(value: &str) -> El {
    text(format!("Returns {value}"))
        .key("wait-clock-preview")
        .role("status")
        .font(font(12.0, 550.0))
        .color(color(theme::DONE))
        .wrap()
}
