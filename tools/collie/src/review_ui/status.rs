use std::borrow::Cow;

use collie::review::{Lane, Pull, PullChecks};
use rune::{El, el, row, text};

use crate::{
    theme,
    ui::{color, font},
};

pub(crate) struct Part {
    pub(crate) text: Cow<'static, str>,
    pub(crate) tone: &'static str,
}

impl Part {
    fn new(text: impl Into<Cow<'static, str>>, tone: &'static str) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

#[derive(Clone, Copy)]
enum News {
    Conflict,
    Failing,
    Comments(usize),
    Running,
    None,
}

impl News {
    fn tone(self) -> &'static str {
        match self {
            Self::Conflict | Self::Failing => theme::BLOCKED,
            Self::Comments(_) => theme::WORKING,
            Self::Running => theme::SUBTLE,
            Self::None => theme::HIGHLIGHT_HIGH,
        }
    }

    fn part(self) -> Option<Part> {
        let text = match self {
            Self::Conflict => Cow::Borrowed("Conflict"),
            Self::Failing => Cow::Borrowed("Checks failing"),
            Self::Comments(count) => {
                let suffix = if count == 1 { "comment" } else { "comments" };
                Cow::Owned(format!("{count} new {suffix}"))
            }
            Self::Running => Cow::Borrowed("Checks running"),
            Self::None => return None,
        };
        Some(Part::new(text, self.tone()))
    }
}

#[derive(Clone, Copy)]
enum Verdict {
    ChangesRequested,
    Draft,
    YourReview,
    Approved,
    ShadowApproved,
    /// GitHub counts the PR approved, but only bots approved it.
    BotApproved,
    Open,
}

impl Verdict {
    fn tone(self) -> &'static str {
        match self {
            Self::ChangesRequested => theme::BLOCKED,
            // The same colours as Herdr's marks, state for state.
            Self::Draft => theme::HIGHLIGHT_HIGH,
            Self::YourReview => theme::ACCENT,
            Self::Approved => theme::DONE,
            Self::ShadowApproved => theme::IRIS,
            // Herdr colours any approval GitHub counts as approved; its words say a bot
            // gave it, so a human approval still reads differently.
            Self::BotApproved => theme::DONE,
            Self::Open => theme::PINE,
        }
    }

    fn summary(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::ChangesRequested => ("Changes requested", "! ", self.tone()),
            Self::Draft => ("Draft", "Draft ", theme::MUTED),
            Self::Approved => ("Approved", "✓ ", self.tone()),
            Self::ShadowApproved => ("Shadow approved", "", self.tone()),
            Self::BotApproved => ("Bot approved", "", self.tone()),
            Self::YourReview => ("Needs review", "", self.tone()),
            Self::Open => ("In review", "", self.tone()),
        }
    }

    fn part(self) -> Option<Part> {
        if matches!(self, Self::YourReview | Self::Open) {
            return None;
        }
        let (text, _, tone) = self.summary();
        Some(Part::new(text, tone))
    }
}

pub(crate) struct PullStatus {
    news: News,
    verdict: Verdict,
}

impl PullStatus {
    pub(crate) fn new(pull: &Pull) -> Self {
        let news = if pull.signals.conflicts {
            News::Conflict
        } else if pull.signals.checks == Some(PullChecks::Failing) {
            News::Failing
        } else if let Some(count @ 1..) = pull.unanswered {
            News::Comments(count)
        } else if pull.signals.checks == Some(PullChecks::Running) {
            News::Running
        } else {
            News::None
        };
        let verdict = if pull.decision == "CHANGES_REQUESTED" {
            Verdict::ChangesRequested
        } else if pull.draft {
            Verdict::Draft
        } else if pull.lane == Lane::Team {
            Verdict::YourReview
        } else if pull.decision == "APPROVED" && pull.signals.human_approval == Some(true) {
            Verdict::Approved
        } else if pull.labels.names.iter().any(|label| shadow_approved(label)) {
            Verdict::ShadowApproved
        } else if pull.decision == "APPROVED" {
            Verdict::BotApproved
        } else {
            Verdict::Open
        };
        Self { news, verdict }
    }

    pub(super) fn described(&self) -> bool {
        !matches!(self.news, News::None)
            || !matches!(self.verdict, Verdict::YourReview | Verdict::Open)
    }

    pub(crate) fn attention_priority(&self) -> u8 {
        self.command_attention().map_or(0, |(_, priority)| priority)
    }

    pub(crate) fn command_attention(&self) -> Option<(&'static str, u8)> {
        match (self.verdict, self.news) {
            (Verdict::ChangesRequested, _) => Some(("Changes requested", 3)),
            (_, News::Conflict) => Some(("Merge conflict", 2)),
            (_, News::Failing) => Some(("Checks failing", 2)),
            (_, News::Comments(_)) => Some(("New PR feedback", 1)),
            _ => None,
        }
    }

    pub(crate) fn compact_verdict(&self) -> (&'static str, &'static str, &'static str) {
        self.verdict.summary()
    }

    pub(crate) fn parts(&self) -> [Option<Part>; 2] {
        [self.news.part(), self.verdict.part()]
    }

    pub(crate) fn mark(&self, key: &str, dimmed: bool) -> El {
        if dimmed {
            Self::quiet_mark(key)
        } else {
            split_mark(key, self.news.tone(), self.verdict.tone())
        }
    }

    /// The state in words, Herdr's way: each part in its own colour with a dot between
    /// ("2 new comments · approved"), or "in review" when there's nothing to say.
    pub(crate) fn words(&self, size: f32) -> El {
        let parts: Vec<Part> = self.parts().into_iter().flatten().collect();
        let word = |value: &str, tone: &str| {
            let mut letters = value.chars();
            let lower = letters.next().map_or_else(String::new, |first| {
                first.to_lowercase().chain(letters).collect()
            });
            text(lower).font(font(size, 400.0)).color(color(tone))
        };
        if parts.is_empty() {
            return row().child(word("In review", theme::SUBTLE));
        }
        row()
            .gap(4.0)
            .items_center()
            .children(parts.iter().enumerate().flat_map(|(index, part)| {
                (index > 0)
                    .then(|| text("·").font(font(size, 400.0)).color(color(theme::QUIET)))
                    .into_iter()
                    .chain([word(&part.text, part.tone)])
            }))
    }

    pub(crate) fn quiet_mark(key: &str) -> El {
        split_mark(key, theme::HIGHLIGHT_HIGH, theme::SUBTLE)
    }
}

/// One dot in two half circles with a clear gap between, as Herdr draws it: the left
/// half is the latest news, the right half the review, so two pale colours this small
/// don't run together. Each half is a whole circle with one side's border as thick as
/// its radius: a corner can round by at most half a box's shorter side, so a box half
/// the dot's width could never draw a round half.
fn split_mark(key: &str, news: &str, verdict: &str) -> El {
    const HALF: f32 = 5.5;
    const GAP: f32 = 2.0;
    let side = |part: &str, tone: &str, left: bool| {
        let widths = if left {
            [0.0, 0.0, 0.0, HALF]
        } else {
            [0.0, HALF, 0.0, 0.0]
        };
        el().key(format!("{key}/{part}"))
            .pin(Some(if left { 0.0 } else { GAP }), Some(0.0), None, None)
            .size(HALF * 2.0, HALF * 2.0)
            .radius(HALF)
            .border_sides(widths, color(tone))
    };
    el().size(HALF * 2.0 + GAP, HALF * 2.0)
        .child(side("news", news, true))
        .child(side("verdict", verdict, false))
}

fn shadow_approved(label: &str) -> bool {
    let mut parts = label.split([' ', '_', '-']).filter(|part| !part.is_empty());
    parts
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case("shadow"))
        && parts
            .next()
            .is_some_and(|part| part.eq_ignore_ascii_case("approved"))
        && parts.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull() -> Pull {
        serde_json::from_value(serde_json::json!({
            "key": "sample/repo#1", "repository": "sample/repo", "number": 1,
            "title": "Review fixture", "author": "dev", "draft": false,
            "decision": "APPROVED", "updated": "", "lane": "mine",
        }))
        .expect("review feed record")
    }

    #[test]
    fn conflicts_outrank_check_failures_while_human_approval_stays_visible() {
        let mut pull = pull();
        pull.signals.human_approval = Some(true);
        pull.signals.conflicts = true;
        pull.signals.checks = Some(PullChecks::Failing);
        pull.unanswered = Some(2);
        let [news, verdict] = PullStatus::new(&pull).parts();
        assert_eq!(news.unwrap().text, "Conflict");
        assert_eq!(verdict.unwrap().text, "Approved");

        pull.signals.conflicts = false;
        pull.signals.checks = Some(PullChecks::Running);
        assert_eq!(
            PullStatus::new(&pull).parts()[0].as_ref().unwrap().text,
            "2 new comments"
        );
    }

    #[test]
    fn a_bot_approval_does_not_show_as_a_human_verdict() {
        let mut pull = pull();
        pull.signals.human_approval = Some(false);
        pull.labels.names.push("Shadow Approval Pending".into());
        assert_eq!(
            PullStatus::new(&pull).parts()[1].as_ref().unwrap().text,
            "Bot approved"
        );
        pull.labels.names.push("ShAdOw-approved".into());
        assert_eq!(
            PullStatus::new(&pull).parts()[1].as_ref().unwrap().text,
            "Shadow approved"
        );
        pull.decision = "CHANGES_REQUESTED".into();
        assert_eq!(
            PullStatus::new(&pull).parts()[1].as_ref().unwrap().text,
            "Changes requested"
        );
    }
}
