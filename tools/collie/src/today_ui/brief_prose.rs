use pulldown_cmark::{CowStr, Event, Parser, Tag, TagEnd};
use rune::{El, Span, text};

use crate::{
    theme,
    ui::{color, font},
};

fn inline(source: &str) -> (String, Vec<Span>) {
    // A Brief row is prose, so leading list and quote markers belong to its text.
    const PARAGRAPH_PREFIX: &str = "text ";
    let paragraph = format!("{PARAGRAPH_PREFIX}{source}");
    let mut prefix = Some(PARAGRAPH_PREFIX);
    let mut output = String::with_capacity(source.len());
    let mut spans = Vec::new();
    let (mut strong, mut emphasis) = (0_u32, 0_u32);
    for event in Parser::new(&paragraph) {
        let (fragment, code) = match event {
            Event::Text(value) | Event::Html(value) | Event::InlineHtml(value) => (value, false),
            Event::Code(value) => (value, true),
            Event::SoftBreak => (CowStr::Borrowed(" "), false),
            Event::HardBreak | Event::End(TagEnd::Paragraph) => (CowStr::Borrowed("\n"), false),
            Event::Start(Tag::Strong) => {
                strong += 1;
                continue;
            }
            Event::End(TagEnd::Strong) => {
                strong -= 1;
                continue;
            }
            Event::Start(Tag::Emphasis) => {
                emphasis += 1;
                continue;
            }
            Event::End(TagEnd::Emphasis) => {
                emphasis -= 1;
                continue;
            }
            _ => continue,
        };
        let fragment = prefix
            .take()
            .and_then(|prefix| fragment.strip_prefix(prefix))
            .unwrap_or(&fragment);
        let start = output.len();
        output.push_str(fragment);
        if start < output.len() && (code || strong > 0 || emphasis > 0) {
            let mut span = Span::new(start, output.len());
            if code {
                span = span.mono();
            }
            if strong > 0 {
                span = span.bold();
            }
            if emphasis > 0 {
                span = span.italic();
            }
            spans.push(span);
        }
    }
    let end = output.trim_end_matches('\n').len();
    output.truncate(end);
    if output.is_empty() {
        return (source.to_owned(), Vec::new());
    }
    spans.retain_mut(|span| {
        span.end = span.end.min(end as u32);
        span.start < span.end
    });
    (output, spans)
}

pub(super) fn view(source: &str, past: bool) -> El {
    let (body, spans) = if source.bytes().any(|byte| b"`*_[\\<>&\n".contains(&byte)) {
        inline(source)
    } else {
        (source.to_owned(), Vec::new())
    };
    text(body)
        .font(font(12.5, 460.0).lh(18.5))
        .color(color(if past { theme::MUTED } else { theme::PROSE }))
        .spans(spans)
        .wrap()
        .selectable(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn inline_markup_retains_text_and_unicode_byte_ranges() {
        let (body, spans) = super::inline("**Café** and *résumé* use `clé()`.");
        assert_eq!(body, "Café and résumé use clé().");
        assert_eq!(spans.len(), 3);
        let contents = |index: usize| {
            let span = &spans[index];
            &body[span.start as usize..span.end as usize]
        };
        assert_eq!(contents(0), "Café");
        assert!(spans[0].weight.is_some());
        assert_eq!(contents(1), "résumé");
        assert!(spans[1].italic);
        assert_eq!(contents(2), "clé()");
        assert!(spans[2].mono);
    }
}
