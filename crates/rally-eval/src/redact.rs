//! Secret hygiene for everything the framework records.
//!
//! The rule is: record decisions and shapes, never credentials. Environment
//! variables are never recorded at all, provider headers are never recorded,
//! and any key-shaped string in captured text is replaced before it reaches
//! disk. Captured streams are also bounded, so a runaway tool output cannot
//! fill the artifact directory.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

static PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        // Authorization headers that leaked into a body or a log line.
        (Regex::new(r"(?i)bearer\s+[A-Za-z0-9._\-]{6,}").expect("valid"), "Bearer <REDACTED>"),
        // Common API key shapes: sk-…, pk-…, rk-…
        (Regex::new(r"\b(?:sk|pk|rk)-[A-Za-z0-9._\-]{8,}").expect("valid"), "<REDACTED>"),
        // key=value assignments.
        (
            Regex::new(r#"(?i)\b(api[_-]?key|secret|token|password)\b\s*[:=]\s*['"]?[A-Za-z0-9._\-]{8,}['"]?"#)
                .expect("valid"),
            "$1=<REDACTED>",
        ),
        // x-api-key style headers.
        (Regex::new(r#"(?i)x-api-key['"]?\s*[:=]\s*['"]?[A-Za-z0-9._\-]{6,}"#).expect("valid"), "x-api-key=<REDACTED>"),
        // Cloud provider identifiers.
        (
            Regex::new(r"\b(?:AKIA|ASIA|AGPA|AIDA|AROA|ANPA|ANVA|ABIA)[0-9A-Z]{16}\b").expect("valid"),
            "<REDACTED-AWS-KEY>",
        ),
        (Regex::new(r"\bAIza[0-9A-Za-z_\-]{35}\b").expect("valid"), "<REDACTED-GCP-KEY>"),
        // Source-host tokens.
        (
            Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{20,})\b").expect("valid"),
            "<REDACTED-GITHUB-TOKEN>",
        ),
        // PEM private key blocks, which span lines.
        (
            Regex::new(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
                .expect("valid"),
            "<REDACTED PRIVATE KEY>",
        ),
    ]
});

/// Replace key-shaped strings in free text.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    for (pattern, replacement) in PATTERNS.iter() {
        out = pattern.replace_all(&out, *replacement).into_owned();
    }
    out
}

/// Redact every string in a JSON value (keys are left alone: they are field names).
pub fn redact_json(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact(s)),
        Value::Array(items) => Value::Array(items.iter().map(redact_json).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), redact_json(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Redact a captured stream and bound it before it is written to disk.
///
/// Each line is redacted and cut at `max_line` bytes; the whole artifact stops
/// at `max_total` bytes with an explicit marker. This is the only form in which
/// provider or tool output is persisted.
pub fn redact_stream(text: &str, max_line: usize, max_total: usize) -> String {
    let mut out = String::new();
    let mut truncated = false;
    for line in text.lines() {
        let line = redact(line);
        let line = cut(&line, max_line);
        if out.len() + line.len() + 1 > max_total {
            truncated = true;
            break;
        }
        out.push_str(&line);
        out.push('\n');
    }
    if truncated {
        out.push_str("[artifact truncated]\n");
    }
    out
}

fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…[line truncated]", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_common_key_shapes() {
        assert_eq!(
            redact("Authorization: Bearer abcdef123456"),
            "Authorization: Bearer <REDACTED>"
        );
        assert!(redact("key sk-abcdef1234567890").contains("<REDACTED>"));
        assert!(redact("api_key=supersecretvalue").contains("<REDACTED>"));
        assert_eq!(redact("hello world"), "hello world");
    }

    #[test]
    fn redacts_cloud_and_source_host_shapes() {
        let aws = "AKIAIOSFODNN7EXAMPLE";
        let gcp = format!("AIza{}", "a".repeat(35));
        let github = format!("ghp_{}", "b".repeat(36));
        let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEow\n-----END RSA PRIVATE KEY-----";
        let text = format!("aws={aws} gcp={gcp} gh={github}\n{pem}");
        let redacted = redact(&text);
        for secret in [aws, gcp.as_str(), github.as_str(), "MIIEow"] {
            assert!(!redacted.contains(secret), "{secret} leaked: {redacted}");
        }
        assert!(redacted.contains("<REDACTED-AWS-KEY>"));
        assert!(redacted.contains("<REDACTED-GCP-KEY>"));
        assert!(redacted.contains("<REDACTED-GITHUB-TOKEN>"));
        assert!(redacted.contains("<REDACTED PRIVATE KEY>"));
    }

    #[test]
    fn redacts_nested_json_strings_only() {
        let v = serde_json::json!({"api_key": "sk-abcdef1234567890", "note": "fine", "n": 3});
        let r = redact_json(&v);
        assert_eq!(r["api_key"], "<REDACTED>");
        assert_eq!(r["note"], "fine");
        assert_eq!(r["n"], 3);
    }

    #[test]
    fn bounds_each_line_and_the_whole_stream() {
        let long = "x".repeat(100);
        let out = redact_stream(&format!("{long}\nshort\n{long}\n{long}\n"), 20, 60);
        assert!(out.len() <= 60 + "[artifact truncated]\n".len());
        assert!(out.contains("[artifact truncated]"));
        assert!(
            out.lines()
                .all(|l| l.len() <= 20 + "…[line truncated]".len())
        );
    }

    #[test]
    fn a_stream_with_no_secrets_is_unchanged_below_the_bound() {
        let text = "line one\nline two\n";
        assert_eq!(redact_stream(text, 100, 1000), text);
    }
}
