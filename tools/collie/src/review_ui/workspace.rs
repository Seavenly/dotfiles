use collie::worker::Connection;
use rune::{El, col, row};

use super::{Detail, agent, diff, empty, overview, questions, sizing, tuicr, vertical_rule};
use crate::{
    State, theme,
    ui::{color, divider},
};

pub(super) fn view(
    s: &State,
    key: Option<&str>,
    local: bool,
    linked: bool,
    touch_controls: bool,
    header: diff::Header,
) -> El {
    let r = &s.review;
    let body = col().grow(1.0).min_h(0.0).min_w(0.0);
    #[cfg(collie_webview)]
    if s.html.in_review() {
        return patch_panes(
            s,
            body,
            crate::local_html::view(s, touch_controls).key("review-report-pane"),
            linked,
        );
    }
    match &r.detail {
        Detail::Overview => body.child(overview_panes(s, key, local, linked, touch_controls)),
        Detail::Diff(diff) => patch_panes(
            s,
            body,
            diff::view(s, diff, touch_controls, header),
            linked,
        ),
        Detail::Tuicr(target) => {
            let review = tuicr::pane(s, target);
            if linked {
                body.child(
                    horizontal()
                        .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
                            if !s.review.tuicr_split.layout(width) {
                                tx.live_only();
                            }
                        })
                        .child(
                            col()
                                .w(sizing::tuicr_width(s))
                                .min_h(0.0)
                                .child(review.w_full()),
                        )
                        .child(sizing::tuicr_handle())
                        .child(agent::view(s, None)),
                )
            } else {
                body.child(horizontal().child(review))
            }
        }
    }
}

fn patch_panes(s: &State, body: El, patch: El, linked: bool) -> El {
    let body = body.on_layout_tx(|s: &mut State, [_, _, width, height], tx| {
        let was_beside = sizing::agent_beside_patch(s);
        let width_changed = s.review.agent_split.layout(width);
        let height_changed = s.review.companion_size.layout(height);
        let beside = sizing::agent_beside_patch(s);
        if was_beside != beside {
            s.review.reveal(tx);
        } else if (beside && !width_changed) || (!beside && !height_changed) {
            tx.live_only();
        }
    });
    let beside = linked && sizing::agent_beside_patch(s);
    let mut layout = if beside {
        horizontal().child(patch.w(0.0).min_w(0.0))
    } else {
        col()
            .w_full()
            .grow(1.0)
            .min_w(0.0)
            .min_h(0.0)
            .child(if linked { patch.min_h(90.0) } else { patch })
    };
    if linked {
        // These parents keep their keys in both orientations so the same terminal stays focused.
        let mut companion = if beside {
            col()
                .w(sizing::agent_width(s))
                .h_full()
                .min_h(0.0)
                .child(agent::view(s, None).w_full().h(0.0))
        } else {
            row()
                .w_full()
                .h(sizing::companion_height(s))
                .min_h(0.0)
                .shrink()
                .child(agent::view(s, None))
        };
        if let Some(view) = questions::view(s) {
            companion = if beside {
                companion
                    .child(divider())
                    .child(col().w_full().h(142.0).child(view.w_full().grow(1.0)))
            } else {
                companion.child(vertical_rule()).child(view)
            };
        }
        let handle = if beside {
            sizing::agent_handle()
        } else {
            sizing::companion_handle()
        };
        layout = layout
            .child(handle)
            .child(companion.key("review-diff-agent"));
    }
    body.child(layout.key("review-patch-and-agent"))
}

fn horizontal() -> El {
    row().w_full().grow(1.0).min_w(0.0).min_h(0.0)
}

fn overview_panes(s: &State, key: Option<&str>, local: bool, linked: bool, touch: bool) -> El {
    let r = &s.review;
    if local {
        return if r.pending {
            crate::ui::controls::Feedback::Loading.panel("Reading the local patch…")
        } else {
            empty("Refresh to read local changes.")
        };
    }
    let Some(key) = key else {
        return if r.show_agent {
            horizontal().child(agent::view(s, None))
        } else {
            empty("Open this saved review in tuicr.")
        };
    };
    let context = || {
        overview::view(
            r,
            key,
            s.hq_worker.is_some() && matches!(s.snapshot.connection, Connection::Online(_)),
            touch,
        )
        .padding(1.0)
        .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS))
    };
    if !linked {
        return horizontal().child(context());
    }
    let primary = horizontal().child(agent::view(s, None));
    if r.show_pr_context {
        primary.child(vertical_rule()).child(context().grow(0.65))
    } else {
        primary
    }
}
