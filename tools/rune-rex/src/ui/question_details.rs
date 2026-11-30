use std::fmt::Write as _;

use rune::{El, col, text};
use rune_rex_prototype::hq::{Question, QuestionDetails};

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

pub(crate) fn view(details: &QuestionDetails, id: &str, expanded: bool) -> El {
    let recommendation = details.recommendation.as_ref().map(|value| {
        let text = label(format!("Recommended · {value}"))
            .key(format!("question-recommendation/{id}"))
            .color(color(theme::DONE));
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
        for (option_index, option) in group.options.iter().enumerate() {
            let tone = if option.recommended {
                theme::DONE
            } else {
                theme::TEXT
            };
            let title = if option.recommended {
                format!("{} · recommended", option.label)
            } else {
                option.label.clone()
            };
            content = content.child(
                col()
                    .key(format!("question-option/{id}/{group_index}/{option_index}"))
                    .w_full()
                    .min_w(0.0)
                    .gap(2.0)
                    .pl(7.0)
                    .child(
                        text(title)
                            .font(font(11.0, 600.0))
                            .color(color(tone))
                            .wrap(),
                    )
                    .children((!option.text.is_empty()).then(|| label(&option.text).wrap())),
            );
        }
    }
    content.children(recommendation)
}
