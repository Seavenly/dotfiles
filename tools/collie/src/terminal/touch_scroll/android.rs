use jni::{JNIEnv, objects::JObject};
use rune::Drag;
use std::{
    cell::RefCell,
    collections::VecDeque,
    time::{Duration, Instant},
};

struct Release {
    start: [f32; 2],
    end: [f32; 2],
    velocity: f32,
    received: Instant,
}

thread_local! {
    static RELEASES: RefCell<VecDeque<Release>> = const { RefCell::new(VecDeque::new()) };
}

pub(super) fn take_velocity(drag: &Drag, scale: f32) -> Option<f32> {
    // Rune may handle more than one release in a frame. Match the native sample to this drag.
    let [x, y] = drag.window_point();
    let start = [(x - drag.dx) * scale, (y - drag.dy) * scale];
    let end = [x * scale, y * scale];
    let near = |a: [f32; 2], b: [f32; 2]| {
        (a[0] - b[0]).abs() <= 2.0 && (a[1] - b[1]).abs() <= 2.0
    };
    RELEASES.with_borrow_mut(|releases| {
        releases.retain(|release| release.received.elapsed() < Duration::from_millis(250));
        let index = releases.iter().position(|release| {
            near(release.start, start) && near(release.end, end)
        })?;
        releases.remove(index).map(|release| release.velocity / scale)
    })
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
