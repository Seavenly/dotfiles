use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use time::{Date, Duration, Month, PrimitiveDateTime, Time};

use crate::{
    State, theme,
    ui::{chrome_button, color, font, label},
};

#[derive(Default)]
pub(crate) struct Calendar {
    pub(crate) expanded: bool,
    month: Option<(String, Date)>,
    picked: Option<PrimitiveDateTime>,
}

fn expression(picked: PrimitiveDateTime) -> String {
    format!(
        "{} {:02}:{:02}",
        picked.date(),
        picked.hour(),
        picked.minute()
    )
}

fn selected(s: &State) -> Option<PrimitiveDateTime> {
    s.wait_calendar
        .picked
        .filter(|picked| expression(*picked) == s.wait_time.text().trim())
        .or_else(|| s.wait_clock.preview_time(s))
}

fn month_start(date: Date) -> Date {
    Date::from_calendar_date(date.year(), date.month(), 1)
        .expect("An existing month has a first day")
}

fn shift_month(date: Date, next: bool) -> Option<Date> {
    let month = date.month();
    let (year, month) = if next {
        (
            date.year() + i32::from(month == Month::December),
            month.next(),
        )
    } else {
        (
            date.year() - i32::from(month == Month::January),
            month.previous(),
        )
    };
    Date::from_calendar_date(year, month, date.day().min(month.length(year))).ok()
}

fn preferred_time(now: PrimitiveDateTime) -> PrimitiveDateTime {
    let extra = 60 - i64::from(now.minute());
    let next_hour = now + Duration::minutes(extra + if extra < 15 { 60 } else { 0 });
    match next_hour.hour() {
        7..=21 => next_hour,
        hour => {
            let date = if hour > 21 {
                next_hour.date().next_day().unwrap_or(next_hour.date())
            } else {
                next_hour.date()
            };
            date.with_time(Time::from_hms(9, 0, 0).expect("Fixed preset time"))
        }
    }
}

fn choose(s: &mut State, value: PrimitiveDateTime) {
    if s.wait_pending.is_some() {
        return;
    }
    s.wait_time.replace(expression(value));
    s.wait_calendar.picked = Some(value);
    s.wait_calendar.month = None;
    s.wait_error = None;
}

fn key(date: Date) -> String {
    format!("wait-day/{date}")
}

fn move_day(
    s: &mut State,
    date: Date,
    today: Date,
    clock: Time,
    event: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if event.mods != Default::default() || s.wait_pending.is_some() {
        return false;
    }
    let candidate = match &event.key {
        Key::Left => date.previous_day(),
        Key::Right => date.next_day(),
        Key::Up => date.checked_sub(Duration::days(7)),
        Key::Down => date.checked_add(Duration::days(7)),
        Key::Text(text) if text == "[" => shift_month(date, false),
        Key::Text(text) if text == "]" => shift_month(date, true),
        _ => return false,
    };
    if let Some(next) = candidate.filter(|next| *next >= today) {
        choose(s, next.with_time(clock));
        tx.focus_when_shown(key(next), true);
    }
    true
}

fn date_grid(s: &State, today: Date, focused_time: Time, month: Date, touch: bool) -> El {
    let previous = shift_month(month, false).filter(|date| *date >= month_start(today));
    let next = shift_month(month, true);
    let nav = |key, glyph, title, date: Option<Date>| {
        chrome_button(key, glyph, false, move |s, _| {
            if let Some(date) = date {
                s.wait_calendar.month = Some((s.wait_time.text().to_owned(), date));
            }
        })
        .press_on_return()
        .w(if touch { 44.0 } else { 25.0 })
        .h(if touch { 44.0 } else { 28.0 })
        .px(4.0)
        .label(title)
        .disabled(date.is_none() || s.wait_pending.is_some())
    };
    let month_header = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(label(format!("{} {}", month.month(), month.year())).grow(1.0))
        .child(nav(
            "wait-calendar-previous",
            "‹",
            "Previous month",
            previous,
        ))
        .child(nav("wait-calendar-next", "›", "Next month", next));
    let size_day = |cell: El| {
        if touch {
            cell.grow(1.0).min_w(0.0)
        } else {
            cell.w(28.0)
        }
    };
    let weekday = |day| {
        size_day(row())
            .center()
            .child(text(day).font(font(10.0, 550.0)).color(color(theme::MUTED)))
    };
    let gap = if touch { 2.0 } else { 4.0 };
    let day_height = if touch { 44.0 } else { 24.0 };
    let mut grid = col()
        .key("wait-calendar-grid")
        .gap(3.0)
        .child(month_header)
        .child(
            row().w_full().gap(gap).children(
                ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
                    .into_iter()
                    .map(weekday),
            ),
        );
    grid = if touch {
        grid.w_full().max_w(320.0)
    } else {
        grid.w(220.0)
    };
    let selected = selected(s).map(|time| time.date());
    let leading = i64::from(month.weekday().number_days_from_sunday());
    for week in 0..6 {
        let mut days = row().w_full().gap(gap);
        for column in 0..7 {
            let Some(date) = month.checked_add(Duration::days(week * 7 + column - leading)) else {
                days = days.child(size_day(el().h(day_height)));
                continue;
            };
            let current = selected == Some(date);
            let title = format!(
                "{} {} {}, {}",
                date.weekday(),
                date.month(),
                date.day(),
                date.year()
            );
            let mut day =
                chrome_button(&key(date), &date.day().to_string(), current, move |s, _| {
                    choose(s, date.with_time(focused_time));
                })
                .press_on_return()
                .h(day_height)
                .px(2.0)
                .label(title)
                .checked(current)
                .disabled(date < today || s.wait_pending.is_some())
                .on_key(move |s, event, tx| move_day(s, date, today, focused_time, event, tx));
            if date == today {
                day = day.border(1.0, color(theme::ACCENT));
            } else if date < today {
                day = day.opacity(0.4);
            } else if date.month() != month.month() && !current {
                day = day.opacity(0.55);
            }
            days = days.child(size_day(day));
        }
        grid = grid.child(days);
    }
    grid
}

fn quarter(value: PrimitiveDateTime, next: bool) -> PrimitiveDateTime {
    let offset = i64::from(value.minute() % 15);
    let delta = if next {
        15 - offset
    } else if offset == 0 {
        -15
    } else {
        -offset
    };
    value.replace_time(value.time() + Duration::minutes(delta))
}

fn time_choice(s: &State, value: PrimitiveDateTime, touch: bool) -> El {
    let formatted = format!(
        "{}:{:02} {}",
        (value.hour() + 11) % 12 + 1,
        value.minute(),
        if value.hour() < 12 { "AM" } else { "PM" },
    );
    let time_button = |key, glyph, title, next| {
        chrome_button(key, glyph, false, move |s, _| {
            choose(s, quarter(value, next))
        })
        .press_on_return()
        .min_w(if touch { 44.0 } else { 0.0 })
        .h(if touch { 44.0 } else { 28.0 })
        .label(title)
        .disabled(s.wait_pending.is_some())
    };
    let time_label = text(formatted)
        .key("wait-calendar-time")
        .font(font(17.0, 600.0))
        .color(color(theme::TEXT))
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .on_key(move |s: &mut State, event, _| {
            match event.key {
                Key::Up if event.mods == Default::default() => choose(s, quarter(value, true)),
                Key::Down if event.mods == Default::default() => choose(s, quarter(value, false)),
                _ => return false,
            }
            true
        });
    let mut presets = row().gap(4.0).flex_wrap();
    for (key, caption, hour) in [
        ("wait-calendar-09", "9:00", 9),
        ("wait-calendar-12", "12:00", 12),
        ("wait-calendar-15", "15:00", 15),
        ("wait-calendar-17", "17:00", 17),
    ] {
        let time = Time::from_hms(hour, 0, 0).expect("Fixed preset time");
        presets = presets.child(
            chrome_button(key, caption, value.time() == time, move |s, _| {
                choose(s, value.replace_time(time));
            })
            .press_on_return()
            .h(if touch { 44.0 } else { 28.0 })
            .disabled(s.wait_pending.is_some()),
        );
    }
    col()
        .w(220.0)
        .gap(8.0)
        .child(label("Time"))
        .child(
            row()
                .gap(4.0)
                .items_center()
                .child(time_button(
                    "wait-calendar-earlier",
                    "−",
                    "Earlier quarter hour",
                    false,
                ))
                .child(time_label)
                .child(time_button(
                    "wait-calendar-later",
                    "+",
                    "Later quarter hour",
                    true,
                )),
        )
        .child(presets)
}

pub(super) fn trigger(s: &State) -> El {
    super::chip(
        s,
        "wait-calendar-toggle",
        "Calendar…",
        s.wait_calendar.expanded,
        |s, _| {
            s.wait_calendar.expanded = !s.wait_calendar.expanded;
        },
    )
    .expanded(s.wait_calendar.expanded)
}

pub(super) fn view(s: &State, touch: bool) -> Option<El> {
    if !s.wait_calendar.expanded {
        return None;
    }
    let Some(now) = s.wait_clock.host_time() else {
        return Some(
            label(s.wait_clock.calendar_status())
                .key("wait-calendar-status")
                .role("status")
                .wrap(),
        );
    };
    let at = selected(s).unwrap_or_else(|| preferred_time(now));
    let month = s
        .wait_calendar
        .month
        .as_ref()
        .filter(|(text, _)| text == s.wait_time.text())
        .map_or_else(|| month_start(at.date().max(now.date())), |(_, date)| *date);
    Some(
        row()
            .key("wait-calendar")
            .w_full()
            .items_start()
            .gap(15.0)
            .flex_wrap()
            .child(date_grid(s, now.date(), at.time(), month, touch))
            .child(time_choice(s, at, touch)),
    )
}
