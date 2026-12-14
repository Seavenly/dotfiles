use jni::{JNIEnv, objects::JObject};
use rune::{Drag, FileHandle, Tx};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fmt::{Arguments, Write as _},
    time::{Duration, Instant},
};

use super::super::{file_upload, input_target};
use crate::{State, command_ui::navigation};

const TRACE_DURATION: Duration = Duration::from_secs(15);
const TRACE_MAX_LINES: usize = 3000;

struct Capture {
    started: Instant,
    text: String,
    lines: usize,
}

struct Release {
    start: [f32; 2],
    end: [f32; 2],
    velocity: f32,
    received: Instant,
}

thread_local! {
    static RELEASES: RefCell<VecDeque<Release>> = const { RefCell::new(VecDeque::new()) };
    static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

pub(crate) fn has_trace() -> bool {
    CAPTURE.with_borrow(Option::is_some)
}

pub(super) fn trace(event: Arguments<'_>) {
    CAPTURE.with_borrow_mut(|capture| {
        let Some(capture) = capture.as_mut() else {
            return;
        };
        let elapsed = capture.started.elapsed();
        if elapsed >= TRACE_DURATION || capture.lines > TRACE_MAX_LINES {
            return;
        }
        if capture.lines == TRACE_MAX_LINES {
            capture.text.push_str("sample limit reached\n");
        } else {
            let _ = writeln!(
                capture.text,
                "{:>8.3} {event}",
                elapsed.as_secs_f64() * 1000.0
            );
        }
        capture.lines += 1;
    });
}

pub(crate) fn trace_action(s: &mut State, tx: &mut Tx) {
    if has_trace() {
        let Some(target) = input_target(s) else {
            navigation::set_feedback(s, "Connect to Rex to attach the scroll trace.".into(), tx);
            return;
        };
        if file_upload::uploading(s) {
            navigation::set_feedback(
                s,
                "Wait for the current file upload before attaching the trace.".into(),
                tx,
            );
            return;
        }
        let _ = crate::android_host::dispatch("setCollieScrollTracing", "stop");
        let bytes = CAPTURE.with_borrow(|capture| {
            capture
                .as_ref()
                .expect("Active scroll trace")
                .text
                .as_bytes()
                .to_vec()
        });
        let file = FileHandle::from_bytes("collie-scroll-trace.txt", bytes);
        if file_upload::upload(s, target, file, tx) {
            CAPTURE.with_borrow_mut(|capture| *capture = None);
        }
        return;
    }
    if crate::android_host::dispatch("setCollieScrollTracing", "start").unwrap_or(false) {
        CAPTURE.with_borrow_mut(|capture| {
            *capture = Some(Capture {
                started: Instant::now(),
                text: format!("Collie {} scroll trace\nElapsed ms, vertical movement in pixels or points, viewport in rows\n", crate::CLIENT_VERSION),
                lines: 0,
            });
        });
        navigation::set_feedback(
            s,
            "Recording for 15 seconds. Flick, then choose Attach scroll trace.".into(),
            tx,
        );
    } else {
        navigation::set_feedback(s, "Could not start the Android scroll trace.".into(), tx);
    }
}

pub(super) fn take_velocity(drag: &Drag, scale: f32) -> Option<f32> {
    // Rune may handle more than one release in a frame. Match the native sample to this drag.
    let [x, y] = drag.window_point();
    let start = [(x - drag.dx) * scale, (y - drag.dy) * scale];
    let end = [x * scale, y * scale];
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() <= 2.0 && (a[1] - b[1]).abs() <= 2.0;
    RELEASES.with_borrow_mut(|releases| {
        releases.retain(|release| release.received.elapsed() < Duration::from_millis(250));
        let index = releases
            .iter()
            .position(|release| near(release.start, start) && near(release.end, end))?;
        releases
            .remove(index)
            .map(|release| release.velocity / scale)
    })
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_onCollieScrollSample(
    _env: JNIEnv<'_>,
    _activity: JObject<'_>,
    phase: i32,
    gesture_ms: i64,
    travel_y: f32,
) {
    trace(format_args!(
        "android phase={phase} gesture_ms={gesture_ms} travel_px={travel_y:.2}"
    ));
}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_onCollieScrollRelease(
    _env: JNIEnv<'_>,
    _activity: JObject<'_>,
    start_x: f32,
    start_y: f32,
    end_x: f32,
    end_y: f32,
    velocity: f32,
) {
    if !velocity.is_finite() {
        return;
    }
    trace(format_args!("android release velocity_px_s={velocity:.1}"));
    RELEASES.with_borrow_mut(|releases| {
        if releases.len() >= 8 {
            releases.pop_front();
        }
        releases.push_back(Release {
            start: [start_x, start_y],
            end: [end_x, end_y],
            velocity,
            received: Instant::now(),
        });
    });
}
