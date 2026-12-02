//! Portable links into published task reports without a host name or tunnel port.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

const PREFIX: &str = "collie://report/";
const LEGACY_PREFIX: &str = "rune-rex://report/";
const ID_LENGTH: usize = 48;
const MAX_LINK_BYTES: usize = 4096;
const PORTABLE_PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'/')
    .remove(b'%');

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReportLink<'a> {
    pub id: &'a str,
    /// An already URL-encoded path relative to the report directory.
    pub page: Option<&'a str>,
}

impl<'a> ReportLink<'a> {
    pub fn new(id: &'a str, page: Option<&'a str>) -> Option<Self> {
        if id.len() != ID_LENGTH
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || page.is_some_and(|path| !valid_page(path))
        {
            return None;
        }
        Some(Self { id, page })
    }

    /// Address the current document, falling back to the report entry when necessary.
    pub fn for_document(id: &'a str, page: Option<&'a str>) -> Option<Self> {
        Self::new(id, page.filter(|page| *page != "index.html")).or_else(|| Self::new(id, None))
    }

    pub fn parse(address: &'a str) -> Option<Self> {
        if address.len() > MAX_LINK_BYTES {
            return None;
        }
        let suffix = address
            .strip_prefix(PREFIX)
            .or_else(|| address.strip_prefix(LEGACY_PREFIX))?;
        let (id, page) = suffix
            .split_once('/')
            .map_or((suffix, None), |(id, page)| (id, Some(page)));
        Self::new(id, page)
    }

    pub fn address(self) -> String {
        match self.page {
            Some(page) => format!(
                "{PREFIX}{}/{}",
                self.id,
                utf8_percent_encode(page, PORTABLE_PATH)
            ),
            None => format!("{PREFIX}{}", self.id),
        }
    }
}

fn valid_page(path: &str) -> bool {
    let maximum = MAX_LINK_BYTES - PREFIX.len() - ID_LENGTH - 1;
    if path.len() > maximum
        || utf8_percent_encode(path, PORTABLE_PATH)
            .map(str::len)
            .sum::<usize>()
            > maximum
    {
        return false;
    }
    let mut segments = path.rsplit('/');
    let Some(file) = segments.next().and_then(decode_segment) else {
        return false;
    };
    file.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
    }) && segments.all(|segment| decode_segment(segment).is_some())
}

fn decode_segment(segment: &str) -> Option<std::borrow::Cow<'_, str>> {
    let bytes = segment.as_bytes();
    if bytes.is_empty()
        || !bytes.iter().enumerate().all(|(index, &byte)| {
            if byte == b'%' {
                bytes
                    .get(index + 1..index + 3)
                    .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
            } else {
                byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&byte)
            }
        })
    {
        return None;
    }
    let value = percent_decode_str(segment).decode_utf8().ok()?;
    (!matches!(value.as_ref(), "." | "..")
        && !value
            .bytes()
            .any(|byte| byte.is_ascii_control() || matches!(byte, b'/' | b'\\')))
    .then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_preserve_encoded_report_pages_and_legacy_report_ids() {
        let id = "a".repeat(48);
        let path = "appendix/notes%20for%20caf%C3%A9.HtMl";
        let saved = ReportLink::new(&id, Some(path)).unwrap();
        assert_eq!(ReportLink::parse(&saved.address()), Some(saved));
        assert_eq!(
            ReportLink::parse(&format!("{LEGACY_PREFIX}{id}"))
                .unwrap()
                .page,
            None
        );
        assert_eq!(
            ReportLink::parse(&format!("{LEGACY_PREFIX}{id}/{path}")),
            Some(saved)
        );
    }

    #[test]
    fn report_pages_are_html_inside_the_bound_report() {
        let id = "b".repeat(48);
        for path in [
            "",
            "appendix//index.html",
            "/index.html",
            "../index.html",
            "%2E%2e/index.html",
            "appendix%2Findex.html",
            "appendix%5cindex.html",
            "notes%0a.html",
            "notes%ff.html",
            "notes%.html",
            "notes.html?x=1",
            "notes.html#heading",
            "notes.js",
        ] {
            assert!(ReportLink::new(&id, Some(path)).is_none(), "{path}");
        }
    }
}
