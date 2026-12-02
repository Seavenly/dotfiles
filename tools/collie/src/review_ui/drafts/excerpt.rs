use std::collections::BTreeMap;

use collie::{
    report_link::ReportLink,
    review::pull_url,
    review_diff::{Diff, FileDiff, Kind, Line, escaped_path},
};
use rune::{TextSelection, Tx};
use serde::{Deserialize, Serialize};

use super::{
    Anchor, ask,
    quote::{CodeRange, MAX_SEGMENTS},
};
use crate::{
    State,
    reports::{MAX_PATCH_REFERENCES, PatchLine},
    review_ui::ReviewState,
};

pub(super) const MAX_EXCERPT: usize = 6 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "source", rename_all = "kebab-case")]
pub(crate) enum Excerpt {
    Code {
        text: String,
        end: Option<LineCitation>,
        bytes: [usize; 2],
        files: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        segments: BTreeMap<String, Vec<CodeRange>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_revision: Option<String>,
    },
    Report {
        text: String,
        id: String,
        modified: Option<u64>,
        revision: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_revision: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        span: Option<crate::reports::Span>,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct LineCitation {
    path: String,
    number: u32,
    old: bool,
}

impl LineCitation {
    fn location(&self) -> String {
        let side = if self.old { "old" } else { "new" };
        format!("{}:{} ({side})", escaped_path(&self.path), self.number)
    }
}

impl Excerpt {
    pub(super) fn text(&self) -> &str {
        match self {
            Self::Code { text, .. } | Self::Report { text, .. } => text,
        }
    }

    pub(super) fn location(&self, anchor: &Anchor) -> String {
        match self {
            Self::Code { end: Some(end), .. } => {
                format!("{} to {}", anchor.code_location(), end.location())
            }
            Self::Code { .. } => anchor.code_location(),
            Self::Report { .. } => {
                let path = percent_encoding::percent_decode_str(&anchor.path)
                    .decode_utf8()
                    .unwrap_or_else(|_| std::borrow::Cow::Borrowed(&anchor.path));
                format!("Report · {}", escaped_path(&path))
            }
        }
    }

    pub(in crate::review_ui) fn context(&self, anchor: &Anchor) -> String {
        let source = match self {
            Self::Code { .. } => {
                pull_url(&anchor.pr).unwrap_or_else(|| "Local Git patch".to_owned())
            }
            Self::Report { id, .. } => ReportLink::for_document(id, Some(&anchor.path))
                .map_or_else(|| "Task report".to_owned(), ReportLink::address),
        };
        format!("{source}\n{}\n\n{}", self.location(anchor), self.text())
    }

    pub(super) fn report_id(&self) -> Option<&str> {
        match self {
            Self::Code { .. } => None,
            Self::Report { id, .. } => Some(id),
        }
    }

    pub(super) fn current_code(&self, patch: &Diff, revision: Option<&str>) -> bool {
        let Self::Code {
            files,
            context_revision,
            ..
        } = self
        else {
            return false;
        };
        context_revision
            .as_deref()
            .is_none_or(|saved| Some(saved) == revision)
            && files.iter().all(|(path, signature)| {
                patch
                    .files
                    .iter()
                    .any(|file| &file.path == path && &file.signature == signature)
            })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn current_report(&self, s: &State, path: &str) -> bool {
        self.report_binding(s, path).is_some()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn latest_report(&self, s: &State) -> Option<crate::reports::Binding> {
        let id = self.report_id()?;
        let binding = crate::reports::Binding {
            target: crate::reports::live_report_target(s, id)?.clone(),
            id: id.to_owned(),
        };
        (s.owns_review_report(&binding) || s.html.shows_in_command(&binding)).then_some(binding)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn report_binding(&self, s: &State, path: &str) -> Option<crate::reports::Binding> {
        let Self::Report {
            modified,
            revision,
            page_revision,
            ..
        } = self
        else {
            return None;
        };
        let binding = self.latest_report(s)?;
        (crate::reports::published(s, &binding.target)
            .is_some_and(|report| report.modified == *modified && report.revision == *revision)
            && page_revision.as_ref().is_none_or(|saved| {
                crate::local_html::displayed_report_page_revision(&binding, path)
                    .is_none_or(|shown| &shown == saved)
            }))
        .then_some(binding)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn reveal(&self, s: &mut State, path: &str) -> bool {
        if let Self::Report {
            span: Some(span),
            page_revision,
            text,
            ..
        } = self
        {
            crate::local_html::reveal_report_selection(
                s,
                path,
                span,
                text,
                page_revision.as_deref(),
            )
        } else {
            crate::local_html::visit_review_report_page(s, path)
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn current_report(&self, _: &State, _: &str) -> bool {
        false
    }
}

fn bounded(text: &str, truncated: bool) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    let end = text.floor_char_boundary(MAX_EXCERPT);
    let mut result = text[..end].to_owned();
    if end < text.len() || truncated {
        result.push('…');
    }
    Some(result)
}

#[derive(Clone, Copy)]
enum CodeRow {
    Patch(usize),
    Expanded { gap: usize, number: u32 },
}

struct CodeKey {
    revision: u64,
    file: usize,
    row: CodeRow,
    old: bool,
}

impl CodeKey {
    fn parse(key: &str) -> Option<Self> {
        let mut fields = key.split('/');
        let kind = fields.next()?;
        let revision = fields.next()?.parse().ok()?;
        let file = fields.next()?.parse().ok()?;
        let position = fields.next()?.parse().ok()?;
        let row = match kind {
            "diff-code" => CodeRow::Patch(position),
            "diff-context-code" => CodeRow::Expanded {
                gap: position,
                number: fields.next()?.parse().ok()?,
            },
            _ => return None,
        };
        let old = match fields.next()? {
            "old" => true,
            "new" => false,
            _ => return None,
        };
        fields.next().is_none().then_some(Self {
            revision,
            file,
            row,
            old,
        })
    }

    fn line<'a>(&self, review: &'a ReviewState) -> Option<(&'a FileDiff, &'a Line, u32)> {
        if self.revision != review.patch_revision || !review.includes_patch_file(self.file) {
            return None;
        }
        let patch = review.patch_file(self.file)?;
        let line = match self.row {
            CodeRow::Patch(index) if review.includes_patch_line(self.file, index) => {
                patch.lines.get(index)?
            }
            CodeRow::Expanded { gap, number } if review.shows_patch_context(self.file) => {
                review.gaps.line_by_number(self.file, gap, number)?
            }
            _ => return None,
        };
        let number = if self.old { line.old? } else { line.new? };
        Some((patch, line, number))
    }

    fn path<'a>(&self, patch: &'a FileDiff) -> &'a str {
        if self.old {
            patch.old_path.as_deref().unwrap_or(&patch.path)
        } else {
            &patch.path
        }
    }
}

fn citation<'a>(s: &'a State, key: &str) -> Option<(LineCitation, &'a FileDiff, &'a Line)> {
    let address = CodeKey::parse(key)?;
    let (patch, line, number) = address.line(&s.review)?;
    let path = address.path(patch).to_owned();
    Some((
        LineCitation {
            path,
            number,
            old: address.old,
        },
        patch,
        line,
    ))
}

pub(in crate::review_ui) fn selected_patch_hunks<'a>(
    s: &'a State,
    selection: &TextSelection,
) -> Option<Vec<PatchLine<'a>>> {
    let review = &s.review;
    if !review.open || review.pending || selection.truncated() {
        return None;
    }
    let mut chosen = Vec::new();
    for part in selection.texts().iter().filter(|part| part.is_selected()) {
        let Some(address) = part.key().and_then(CodeKey::parse) else {
            continue;
        };
        let CodeRow::Patch(index) = address.row else {
            continue;
        };
        if matches!(
            review.patch_file(address.file)?.lines.get(index)?.kind,
            Kind::Hunk | Kind::Note
        ) {
            continue;
        }
        let (file, line, number) = address.line(review)?;
        let hunk = file.hunk_at(index)?;
        let identity = (address.file, hunk.start);
        if chosen.iter().any(|(previous, _)| *previous == identity) {
            continue;
        }
        if chosen.len() == MAX_PATCH_REFERENCES {
            return None;
        }
        chosen.push((
            identity,
            PatchLine {
                file: address.path(file),
                number,
                old: address.old,
                source: line.source_text(),
            },
        ));
    }
    (!chosen.is_empty()).then(|| chosen.into_iter().map(|(_, line)| line).collect())
}

pub(in crate::review_ui) fn code_at<'a>(s: &'a State, key: &str) -> Option<&'a str> {
    citation(s, key).map(|(_, _, line)| line.source_text())
}

pub(in crate::review_ui) fn context_line(s: &State, key: &str) -> Option<Anchor> {
    if s.review.pending || !key.starts_with("diff-context-code/") {
        return None;
    }
    let (first, file, line) = citation(s, key)?;
    let text = bounded(&line.text, false).unwrap_or_default();
    let mut segments = BTreeMap::new();
    if !text.is_empty() && text == line.text && text.len() <= 8192 {
        segments.insert(
            file.path.clone(),
            vec![CodeRange::new(
                first.old,
                first.number,
                0..text.len(),
                &text,
            )],
        );
    }
    let bytes = [0, text.len()];
    Some(Anchor {
        pr: s.review.draft_scope()?.key.into_owned(),
        signature: file.signature.clone(),
        path: first.path,
        left: first.old,
        line: first.number,
        hunk: false,
        excerpt: Some(Excerpt::Code {
            text,
            end: None,
            bytes,
            files: BTreeMap::from([(file.path.clone(), file.signature.clone())]),
            segments,
            context_revision: s.review.gaps.source_revision().map(str::to_owned),
        }),
    })
}

pub(in crate::review_ui) fn code_selection(s: &State, selection: &TextSelection) -> Option<Anchor> {
    let r = &s.review;
    if !r.open || r.pending {
        return None;
    }
    let mut excerpts = selection
        .texts()
        .iter()
        .filter(|text| text.is_selected())
        .filter_map(|text| {
            let key = text.key()?;
            let (line, file, _) = citation(s, key)?;
            Some((
                line,
                file,
                text.range(),
                text.text(),
                key.starts_with("diff-context-code/"),
            ))
        });
    let (first, file, first_range, text, mut includes_context) = excerpts.next()?;
    let signature = file.signature.clone();
    let mut files = BTreeMap::from([(file.path.clone(), signature.clone())]);
    let mut quote = text.to_owned();
    let mut segments = BTreeMap::from([(
        file.path.clone(),
        vec![CodeRange::new(
            first.old,
            first.number,
            first_range.clone(),
            text,
        )],
    )]);
    let mut line_count = 1;
    let mut end = None;
    let mut last_byte = first_range.end;
    let mut truncated = selection.truncated();
    for (line, file, range, text, context) in excerpts {
        if quote.len() > MAX_EXCERPT {
            truncated = true;
            break;
        }
        includes_context |= context;
        files
            .entry(file.path.clone())
            .or_insert_with(|| file.signature.clone());
        quote.push('\n');
        quote.push_str(text);
        if line_count < MAX_SEGMENTS {
            segments
                .entry(file.path.clone())
                .or_default()
                .push(CodeRange::new(line.old, line.number, range.clone(), text));
        }
        line_count += 1;
        end = (line != first).then_some(line);
        last_byte = range.end;
    }
    let text = bounded(&quote, truncated)?;
    if truncated || text != quote || line_count > MAX_SEGMENTS {
        segments.clear();
    }
    Some(Anchor {
        pr: r.draft_scope()?.key.into_owned(),
        signature,
        path: first.path,
        left: first.old,
        line: first.number,
        hunk: false,
        excerpt: Some(Excerpt::Code {
            text,
            end,
            bytes: [first_range.start, last_byte],
            files,
            segments,
            context_revision: includes_context
                .then(|| r.gaps.source_revision())
                .flatten()
                .map(str::to_owned),
        }),
    })
}

pub(in crate::review_ui) fn open_excerpt(s: &mut State, anchor: Anchor, tx: &mut Tx) {
    let Some(excerpt) = anchor.excerpt.as_ref() else {
        return;
    };
    let context = excerpt.context(&anchor);
    ask(s, anchor, context, tx);
}

#[cfg(target_os = "macos")]
pub(crate) fn report_selection(
    s: &mut State,
    binding: &crate::reports::Binding,
    page: &str,
    selection: crate::local_html::ReportSelection,
    page_revision: Option<String>,
    area: Option<[f32; 4]>,
    tx: &mut Tx,
) -> bool {
    if s.html.shown_report() != Some(binding) || !binding.current(s) {
        return false;
    }
    let Some(report) = crate::reports::published(s, &binding.target) else {
        return false;
    };
    let Some(text) = bounded(&selection.text, false) else {
        return false;
    };
    let span = selection
        .span
        .filter(|span| span.bounded() && text == selection.text);
    let excerpt = Excerpt::Report {
        text,
        id: binding.id.clone(),
        modified: report.modified,
        revision: report.revision.clone(),
        page_revision,
        span,
    };
    let anchor = Anchor {
        pr: super::report_scope(&binding.id),
        signature: format!("report/{}", binding.id),
        path: page.to_owned(),
        left: false,
        line: 0,
        hunk: false,
        excerpt: Some(excerpt),
    };
    open_excerpt(s, anchor, tx);
    let Some(panel) = &mut s.review.draft_panel else {
        return false;
    };
    if s.html.shows_in_command(binding) {
        panel.in_place = Some(super::InPlace {
            report: binding.id.clone(),
            area,
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_question_cites_its_original_page_and_quote() {
        let id = "a".repeat(48);
        let report = Excerpt::Report {
            text: "The café parser has one entry point.".into(),
            id: id.clone(),
            modified: None,
            revision: None,
            page_revision: None,
            span: None,
        };
        let mut anchor = Anchor {
            pr: format!("report/{id}"),
            signature: format!("report/{id}"),
            path: "appendix/route%20notes.html".into(),
            left: false,
            line: 0,
            hunk: false,
            excerpt: None,
        };
        assert_eq!(
            report.context(&anchor),
            format!(
                "collie://report/{id}/appendix/route%20notes.html\n\
                 Report · appendix/route notes.html\n\nThe café parser has one entry point."
            )
        );
        anchor.path = "index.html".into();
        assert!(
            report
                .context(&anchor)
                .starts_with(&format!("collie://report/{id}\n"))
        );
    }
}
