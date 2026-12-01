use std::fmt::Write as _;

use collie::hq::{Question, QuestionDetails};
use rune::{El, col, row, text};

use super::{color, font, label};
use crate::theme;

pub(crate) fn groups_are_body(details: &QuestionDetails, body: &str) -> bool {
    !details.groups.is_empty()
        && details
            .groups
            .iter()
            .flat_map(|group| group.heading.split('\n'))
            .eq(body.split('\n'))
}

pub(crate) fn clipboard_text(question: &Question) -> String {
    let Some(details) = &question.details else {
        return question.body.clone();
    };
    let mut sections = Vec::new();
    if !groups_are_body(details, &question.body) {
        sections.push(question.body.clone());
    }
    if !details.context.is_empty() {
        sections.push(details.context.clone());
    }
    for group in &details.groups {
        let mut section = group.heading.clone();
        for option in &group.options {
            if !section.is_empty() {
                section.push('\n');
            }
            let _ = write!(section, "- {}", option.label);
            if option.recommended {
                section.push_str(" (recommended)");
            }
            if !option.text.is_empty() {
                let _ = write!(section, " - {}", option.text);
            }
        }
        if !section.is_empty() {
            sections.push(section);
        }
    }
    if let Some(recommendation) = &details.recommendation {
        sections.push(format!("Recommended - {recommendation}"));
    }
    sections.join("\n\n")
}

/// Options short enough to read on one line, as `a Push now · b Hold until later`.
const INLINE_OPTION: usize = 28;

pub(crate) fn view(details: &QuestionDetails, id: &str, expanded: bool) -> El {
    let recommendation = details.recommendation.as_ref().map(|value| {
        let text =
            label(format!("Recommends · {value}")).key(format!("question-recommendation/{id}"));
        if expanded {
            text.wrap()
        } else {
            text.truncate()
        }
    });
    let mut content = col()
        .key(format!("question-details/{id}"))
        .w_full()
        .min_w(0.0)
        .gap(4.0);
    if !expanded {
        let choices = details
            .groups
            .iter()
            .flat_map(|group| group.options.iter())
            .take(8);
        let mut summary = choices
            .clone()
            .map(|option| option.label.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        if let Some(recommended) = choices.clone().find(|option| option.recommended) {
            summary.push_str(" · recommends ");
            summary.push_str(&recommended.label);
        }
        return content
            .children(if summary.is_empty() {
                (!details.context.is_empty()).then(|| label(&details.context).truncate())
            } else {
                Some(label(summary).truncate())
            })
            .children(recommendation);
    }
    if !details.context.is_empty() {
        content = content.child(label(&details.context).wrap());
    }
    for (group_index, group) in details.groups.iter().enumerate() {
        if !group.heading.is_empty() {
            content = content.child(label(&group.heading).wrap());
        }
        let inline = group.options.len() <= 4
            && group
                .options
                .iter()
                .all(|option| option.text.chars().count() <= INLINE_OPTION);
        let mut options = if inline {
            row().w_full().min_w(0.0).flex_wrap().gap(10.0)
        } else {
            col().w_full().min_w(0.0).gap(3.0)
        };
        for (option_index, option) in group.options.iter().enumerate() {
            let words = if option.text.is_empty() {
                None
            } else {
                let words = text(&option.text)
                    .font(font(12.0, 400.0))
                    .color(color(theme::TEXT));
                Some(if inline {
                    words
                } else {
                    words.grow(1.0).min_w(0.0).wrap()
                })
            };
            let accessible = if option.recommended {
                format!("{} {} · recommended", option.label, option.text)
            } else {
                format!("{} {}", option.label, option.text)
            };
            options = options.child(
                row()
                    .key(format!("question-option/{id}/{group_index}/{option_index}"))
                    .label(accessible.trim())
                    .min_w(0.0)
                    .gap(5.0)
                    .items_start()
                    .child(
                        text(&option.label)
                            .font(font(11.0, 500.0).mono())
                            .color(color(theme::MUTED)),
                    )
                    .children(words)
                    .children(option.recommended.then(|| label("recommended"))),
            );
        }
        content = content.child(options);
    }
    content.children(recommendation)
}
