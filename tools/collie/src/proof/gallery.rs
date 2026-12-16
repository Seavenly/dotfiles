//! Deterministic specimens built with the same controls as the client.
use super::*;
use crate::theme::{self, Theme};
use crate::ui::{color, controls::*, type_scale};
use rune::{Cx, El, TextEdit, Tx, col, row, text};

fn noop(_: &mut State, _: &mut Tx) {}

fn sheet<const ZOOM: u8>(_: &State, cx: &mut Cx<State>) -> El {
    cx.zoom(f32::from(ZOOM) / 100.0);
    cx.reduced_motion(true);
    cx.foreground(color(theme::TEXT));
    cx.focus_ring(1.0, -1.0, color(theme::LINK));
    let touch = cx.touch_controls();
    let width = if touch {
        cx.window_size().0 - 44.0
    } else {
        360.0
    };
    let h = target_size(touch, 28.0);
    let panel = |name: &str| {
        col()
            .grow(1.0)
            .min_w(0.)
            .padding(10.0)
            .gap(10.)
            .fill(color(theme::PANEL))
            .radius(8.)
            .child(text(name.to_owned()).font(type_scale::title()))
    };
    let result = |key: &str, title: &str, active| {
        search_result(active, target_size(touch, 36.))
            .key(key)
            .label(title)
            .child(
                text(title.to_owned())
                    .font(type_scale::result_title())
                    .color(color(theme::TEXT)),
            )
    };
    let search = panel("Search")
        .child(search_bar(
            search_input(
                &TextEdit::new("review"),
                "query",
                "Search",
                "results",
                "Find a task",
            ),
            None,
            ui::chrome_button("commands", "Commands", false, noop),
            ui::chrome_button("close", "Close", false, noop),
            touch,
            width,
        ))
        .child(
            col()
                .key("results")
                .role("listbox")
                .w_full()
                .gap(4.)
                .child(result("first", "Review changes", true))
                .child(result("second", "Open review notes", false))
                .child(result("third", "Request a review", false)),
        );
    let actions = panel("Navigation and actions")
        .child(
            row()
                .w_full()
                .gap(4.)
                .child(pane_tab("today", "Today", true, noop).h(h))
                .child(pane_tab("tasks", "Tasks", false, noop).h(h)),
        )
        .child(
            row()
                .gap(8.)
                .child(ui::primary_button("save", "Save", noop).h(h))
                .child(ui::chrome_button("cancel", "Cancel", false, noop).h(h))
                .child(ui::danger_button("delete", "Delete", noop).h(h))
                .child(ui::with_availability(
                    ui::chrome_button("unavailable", "Disabled", false, noop).h(h),
                    false,
                )),
        )
        .child(ui::label("Preferences"))
        .child(
            setting_switch("enabled", "Notifications", true, noop)
                .h(h)
                .justify_between(),
        )
        .child(
            setting_switch("disabled", "Sound", false, noop)
                .h(h)
                .justify_between(),
        );
    let examples = [
        ("reading", Feedback::Loading, "Reading the inbox…"),
        ("empty", Feedback::Empty, "No matching epics"),
        ("saved", Feedback::Success, "Draft saved"),
        ("error", Feedback::Error, "Couldn’t load reviews"),
    ];
    let messages = (if touch { col() } else { row() })
        .w_full()
        .gap(8.0)
        .children(examples.map(|(key, kind, label)| {
            let message = kind.row(label).key(key);
            if touch {
                message
            } else {
                message.w(0.0).grow(1.0)
            }
        }));
    col()
        .gap(12.)
        .w_full()
        .h_full()
        .padding(12.)
        .fill(color(theme::CANVAS))
        .child(
            (if touch { col() } else { row() })
                .w_full()
                .grow(1.0)
                .gap(12.0)
                .child(search)
                .child(actions),
        )
        .child(panel("Feedback").grow(0.0).w_full().child(messages))
}

fn capture<const ZOOM: u8>(
    dir: &Path,
    frames: &mut Vec<serde_json::Value>,
    layout: &str,
    width: u32,
    height: u32,
    touch: bool,
) -> Result<()> {
    for appearance in Theme::ALL {
        let mut rt = Runtime::with_text(
            init(),
            sheet::<ZOOM>,
            (width as f32, height as f32),
            Env {
                system_dark: appearance.is_dark(),
                scale: 1.0,
            },
            TextSystem::new(&[], ("Inter", "ui-monospace")),
        );
        rt.set_touch_controls(touch);
        rt.set_font_smoothing(rune::FontSmoothing::Off);
        cpu_boot::attach_text(&mut rt.text.atlas);
        rt.set_srgb_blend(true);
        theme::install(appearance);
        rt.frame(1.0 / 60.0);
        rt.update(|_, tx| tx.focus("cancel", true));
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        // Hold an actual press in the 100% specimens. The larger specimens keep
        // keyboard focus on Cancel, independent of the selected Today tab.
        if ZOOM == 100 {
            let (x, y) = rt.find("save").context("Missing primary action")?;
            if touch {
                rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
            } else {
                rt.pointer_down(x, y);
            }
            for _ in 0..10 {
                rt.frame(1.0 / 60.0);
            }
        }
        let id = format!("{layout}-{ZOOM}-{}", appearance.key());
        capture_presented(&mut rt, &dir.join(format!("{id}.png")))?;
        visible_controls(
            &rt,
            &[
                "query",
                "commands",
                "close",
                "first",
                "second",
                "third",
                "today",
                "tasks",
                "save",
                "cancel",
                "delete",
                "unavailable",
                "enabled",
                "disabled",
                "reading",
                "empty",
                "saved",
                "error",
            ],
        )
        .context(id.clone())?;
        frames.push(json!({"id":id,"theme":appearance.name(),"layout":layout,"zoom":ZOOM,"width":width,"height":height}));
    }
    Ok(())
}

/// Exercise the same transition under a static root as the workspace host.
/// Both modes must keep the control focused and its hit box stationary.
fn check_motion<const REDUCED: bool>() -> Result<()> {
    let mut state = init();
    state.compact_layout = false;
    let mut rt = Runtime::with_text(
        state,
        |s: &State, cx: &mut Cx<State>| {
            cx.reduced_motion(REDUCED);
            let page = if s.compact_layout {
                "second-page"
            } else {
                "first-page"
            };
            col()
                .instant_changes()
                .w_full()
                .h_full()
                .child(pane_tab("switch", "Tasks", s.compact_layout, |s, tx| {
                    s.compact_layout = true;
                    tx.focus("switch", true);
                    tx.instant();
                }))
                .child(ui::motion::workspace(
                    page,
                    col().key("body").w_full().grow(1.0),
                    REDUCED,
                ))
        },
        (390.0, 300.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
        TextSystem::new(&[], ("Inter", "ui-monospace")),
    );
    let step = 1.0 / 60.0;
    rt.frame(step);
    let (x, y) = rt.find("switch").context("Missing navigation switch")?;
    let rect = rt
        .presented("first-page")
        .context("Initial workspace missing")?
        .0;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    let mut intermediate = false;
    for _ in 0..15 {
        rt.frame(step);
        let (frame, opacity) = rt.presented("second-page").context("Destination missing")?;
        ensure!(
            frame == rect && rt.presented_focus_key() == Some("switch"),
            "Workspace moved or lost focus during navigation"
        );
        intermediate |= opacity < 0.999;
    }
    ensure!(
        intermediate != REDUCED && rt.presented("second-page").unwrap().1 >= 0.999,
        "Workspace fade did not honor reduced motion = {REDUCED}"
    );
    Ok(())
}

pub(super) fn run(dir: &Path) -> Result<()> {
    check_motion::<true>()?;
    check_motion::<false>()?;
    let mut frames = Vec::new();
    capture::<100>(dir, &mut frames, "Desktop", 800, 375, false)?;
    capture::<125>(dir, &mut frames, "Desktop", 1000, 470, false)?;
    capture::<100>(dir, &mut frames, "Phone", 390, 720, true)?;
    capture::<125>(dir, &mut frames, "Phone", 390, 900, true)?;
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&frames)?,
    )?;
    Ok(())
}
