//! Conservative provenance for a fetched source.
//!
//! Only values the document itself declares are recorded. An edition is never
//! inferred from a title, a filename or a guess: when the page does not say,
//! the field stays absent and the listing simply omits it.

use std::sync::LazyLock;

use regex::Regex;

static META_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<meta\b[^>]*>").expect("static regex"));
static LINK_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<link\b[^>]*>").expect("static regex"));
static TITLE_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<title\b[^>]*>(.*?)</title\s*>").expect("static regex"));
static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)([a-zA-Z:_-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).expect("static regex")
});

const MAX_FIELD_CHARS: usize = 200;

/// Edition/provenance fields, all optional because most pages declare none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Provenance {
    pub title: Option<String>,
    pub edition: Option<String>,
    pub author: Option<String>,
    pub published: Option<String>,
    pub language: Option<String>,
    pub canonical_url: Option<String>,
}

fn clean(value: &str) -> Option<String> {
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(collapsed.chars().take(MAX_FIELD_CHARS).collect())
}

fn unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

fn attributes(tag: &str) -> Vec<(String, String)> {
    ATTRIBUTE
        .captures_iter(tag)
        .map(|capture| {
            let name = capture[1].to_lowercase();
            let value = capture
                .get(2)
                .or_else(|| capture.get(3))
                .or_else(|| capture.get(4))
                .map(|m| unescape(m.as_str()))
                .unwrap_or_default();
            (name, value)
        })
        .collect()
}

fn attribute(tag: &str, wanted: &str) -> Option<String> {
    attributes(tag).into_iter().find(|(name, _)| name == wanted).map(|(_, value)| value)
}

fn pick(pairs: &[(String, String)], keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|wanted| pairs.iter().find(|(name, _)| name.as_str() == *wanted).map(|(_, value)| value.clone()))
        .and_then(|value| clean(&value))
}

/// Title/author/date/language/edition/canonical URL from HTML head metadata.
pub fn from_html(html: &str) -> Provenance {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for tag in META_TAG.find_iter(html).map(|m| m.as_str()) {
        let Some(content) = attribute(tag, "content") else { continue };
        let name = attribute(tag, "name").or_else(|| attribute(tag, "property")).or_else(|| attribute(tag, "itemprop"));
        if let Some(name) = name {
            pairs.push((name.to_lowercase(), content));
        }
    }
    let mut canonical_url = None;
    for tag in LINK_TAG.find_iter(html).map(|m| m.as_str()) {
        if attribute(tag, "rel").is_some_and(|rel| rel.eq_ignore_ascii_case("canonical")) {
            canonical_url = attribute(tag, "href").and_then(|href| clean(&href));
        }
    }
    let title = pick(&pairs, &["citation_title", "dc.title", "og:title", "twitter:title"]).or_else(|| {
        TITLE_TAG
            .captures(html)
            .and_then(|capture| capture.get(1))
            .and_then(|m| clean(&unescape(m.as_str())))
    });
    Provenance {
        title,
        edition: pick(&pairs, &["citation_edition", "dc.edition", "book:edition", "product:edition", "edition"]),
        author: pick(&pairs, &["citation_author", "dc.creator", "author"]),
        published: pick(&pairs, &["citation_publication_date", "citation_date", "dc.date", "article:published_time"]),
        language: pick(&pairs, &["citation_language", "dc.language", "content-language", "language"]),
        canonical_url,
    }
}

/// Provenance for already-converted text: a leading Markdown heading is a
/// declared title; nothing else is assumed.
pub fn from_text(text: &str) -> Provenance {
    let title = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .and_then(|line| {
            let rest = line.strip_prefix('#')?;
            let level = 1 + rest.chars().take_while(|c| *c == '#').count();
            if level > 6 {
                return None;
            }
            let after = &rest[level - 1..];
            if !after.is_empty() && !after.starts_with(' ') {
                return None;
            }
            let title = after.trim();
            if title.is_empty() { None } else { clean(title) }
        });
    Provenance { title, ..Provenance::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_tags_are_used_only_when_present() {
        let html = r#"<html><head><title>Fallback</title>
            <meta name="citation_title" content="The Joyful Wisdom">
            <meta name="citation_author" content="Nietzsche">
            <meta name="citation_publication_date" content="1910">
            <link rel="canonical" href="https://example.com/book">
            </head><body>text</body></html>"#;
        let provenance = from_html(html);
        assert_eq!(provenance.title.as_deref(), Some("The Joyful Wisdom"));
        assert_eq!(provenance.author.as_deref(), Some("Nietzsche"));
        assert_eq!(provenance.published.as_deref(), Some("1910"));
        assert_eq!(provenance.edition, None, "an unknown edition is never invented");
        assert_eq!(provenance.canonical_url.as_deref(), Some("https://example.com/book"));

        let plain = from_html("<html><head><title>Only a title</title></head></html>");
        assert_eq!(plain.title.as_deref(), Some("Only a title"));
        assert_eq!(plain.edition, None);
    }

    #[test]
    fn text_provenance_only_reads_a_heading() {
        assert_eq!(from_text("# Chapter One\nbody").title.as_deref(), Some("Chapter One"));
        assert_eq!(from_text("plain first line\nbody").title, None);
    }
}
