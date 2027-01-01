//! Redact secret values from a CLI argv (and error text) before logging.
//!
//! The startup/failure log lines record the full argv for debugging;
//! a `--api-key …` flag or a secret pasted into a prompt argument must
//! not turn the log file into a secret store. Only the logged copy is
//! redacted — the real argv is untouched. Coverage mirrors the
//! websearch scrubber (`rally-tools` `redact_secrets`): bearer and
//! authorization/API-key headers, JWTs, URL userinfo and secret query
//! parameters, plus secret flag values and known key shapes.

use std::sync::LazyLock;

use regex::Regex;

const MASK: &str = "[redacted]";

static BEARER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(\bbearer\s+)([A-Za-z0-9._~+/=-]+)").unwrap());
static AUTH_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(\bauthorization["']?\s*[:=]\s*["']?(?:bearer\s+)?)([^"'\s,;)]+)"#).unwrap()
});
static API_KEY_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(\b(?:x-)?(?:api[_-]?key|auth[_-]?token)["']?\s*[:=]\s*["']?)([^"'\s,;)&]+)"#)
        .unwrap()
});
static SECRET_QUERY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)([?&](?:exaapikey|api[_-]?key|apikey|key|token|access[_-]?token|auth|authorization|secret|password|sig|signature)=)([^&\s#]+)",
    )
    .unwrap()
});
static USERINFO_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"://([^/@\s]+)@").unwrap());
static JWT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+").unwrap());
/// `NAME=value` where NAME looks secret-bearing (env-style, any case).
static SECRET_ASSIGN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(\b[A-Za-z0-9_-]*(?:api[_-]?key|token|auth|secret|password|passwd|credential|private[_-]?key)[A-Za-z0-9_-]*\s*=\s*["']?)([^"'\s,;)&]+)"#,
    )
    .unwrap()
});
/// Prefixed API keys. The leading boundary keeps prose like
/// `task-20261229` intact (`sk-` inside a word is not a key).
static KEY_SHAPE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:sk-(?:live-|ant-)?[A-Za-z0-9_-]{8,}|sk_live_[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9_-]{8,}|gho_[A-Za-z0-9_-]{8,}|github_pat_[A-Za-z0-9_-]{8,}|xox[baprs]-[A-Za-z0-9_-]{8,}|xai-[A-Za-z0-9_-]{8,}|AIza[A-Za-z0-9_-]{8,}|AKIA[A-Z0-9]{12,})",
    )
    .unwrap()
});

/// Hide secrets embedded in free text (a prompt argument, an error).
pub fn redact_text(input: &str) -> String {
    let out = AUTH_HEADER_RE.replace_all(input, "${1}[redacted]");
    let out = API_KEY_HEADER_RE.replace_all(&out, "${1}[redacted]");
    let out = BEARER_RE.replace_all(&out, "${1}[redacted]");
    let out = JWT_RE.replace_all(&out, MASK);
    let out = SECRET_QUERY_RE.replace_all(&out, "${1}[redacted]");
    let out = USERINFO_RE.replace_all(&out, "://[redacted]@");
    let out = SECRET_ASSIGN_RE.replace_all(&out, "${1}[redacted]");
    KEY_SHAPE_RE.replace_all(&out, MASK).into_owned()
}

/// Flag names whose value is a secret, matched after lowercasing and
/// removing `-`/`_` (so `--api-key`, `--github-token`, `--secret-key`
/// all match by suffix).
fn is_secret_flag(name: &str) -> bool {
    let normalized: String = name
        .trim_start_matches('-')
        .chars()
        .filter(|c| *c != '-' && *c != '_')
        .flat_map(char::to_lowercase)
        .collect();
    ["apikey", "secretkey", "accesskey", "authkey", "signingkey", "encryptionkey", "token", "secret", "password", "passwd", "credential", "credentials", "authorization", "privatekey", "auth", "bearer"]
        .iter()
        .any(|suffix| normalized == *suffix || normalized.ends_with(suffix))
        || normalized == "key"
}

/// A copy of `argv` safe to log: secret flag values and embedded
/// secrets are masked; everything else is byte-identical. Arguments
/// after `--` are positional text, not flags (still text-scrubbed).
pub fn redact_argv(argv: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());
    let mut mask_next = false;
    let mut positional = false;
    for arg in argv {
        if mask_next {
            mask_next = false;
            // A following flag means the value was missing; do not eat it.
            if !arg.starts_with("--") {
                out.push(MASK.to_string());
                continue;
            }
        }
        if !positional && arg == "--" {
            positional = true;
            out.push(arg.clone());
            continue;
        }
        if !positional {
            if let Some((flag, _value)) = arg.split_once('=') {
                if flag.starts_with('-') && is_secret_flag(flag) {
                    out.push(format!("{flag}={MASK}"));
                    continue;
                }
            }
            if arg.starts_with('-') && is_secret_flag(arg) {
                mask_next = true;
                out.push(arg.clone());
                continue;
            }
        }
        out.push(redact_text(arg));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn masks_secret_flag_values_in_both_forms() {
        for parts in [
            vec!["run", "--api-key", "sk-fakefakefake123"],
            vec!["run", "--token=ghp_fakefakefake123"],
            vec!["serve", "--password", "hunter2hunter2"],
            vec!["run", "--openai-api-key", "whatever123"],
            vec!["run", "--secret-key", "whatever123"],
            vec!["run", "--github-token", "whatever123"],
            vec!["run", "--session-token=whatever123"],
        ] {
            let redacted = redact_argv(&argv(&parts));
            assert!(
                redacted.iter().any(|a| a.contains(MASK)),
                "not masked: {parts:?} -> {redacted:?}"
            );
            assert!(
                !redacted.iter().any(|a| a.contains("whatever123")
                    || a.contains("hunter2hunter2")
                    || a.contains("fakefakefake")),
                "leaked: {parts:?} -> {redacted:?}"
            );
        }
    }

    #[test]
    fn masks_embedded_secrets() {
        for (input, secret) in [
            ("https://user:p4ssw0rdValue@host.example/x", "p4ssw0rdValue"),
            ("https://a:one@h1/x https://b:two@h2/y", "two"),
            ("https://h/x?api_key=querysecret123&y=1", "querysecret123"),
            ("API_KEY=envsecret123 run it", "envsecret123"),
            ("GITHUB_TOKEN=envsecret123", "envsecret123"),
            ("SESSION_TOKEN=envsecret123", "envsecret123"),
            ("TOKEN=envsecret123", "envsecret123"),
            ("MY_SECRET_KEY=envsecret123", "envsecret123"),
            ("AWS_SECRET_ACCESS_KEY=envsecret123", "envsecret123"),
            ("Authorization: Bearer abcdef1234567890SECRET", "abcdef1234567890SECRET"),
            ("bearer\ttabsecret123 and Bearer  doublesecret123", "doublesecret123"),
            ("use key sk-fakefakefake123 please", "sk-fakefakefake123"),
            ("stripe sk_live_fakefakefake123", "sk_live_fakefakefake123"),
            ("xai-fakefakefake123", "xai-fakefakefake123"),
            ("AIzaFakeFakeFake123456", "AIzaFakeFakeFake123456"),
            (
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signaturepart",
                "eyJhbGciOiJIUzI1NiJ9",
            ),
        ] {
            let redacted = redact_text(input);
            assert!(!redacted.contains(secret), "leaked {secret:?} in {redacted:?}");
        }
    }

    #[test]
    fn leaves_benign_argv_byte_identical() {
        let benign = argv(&[
            "run",
            "--model",
            "deepseek/deepseek-v4",
            "--port",
            "4096",
            "fix the token bucket bug in src/auth.rs",
            "task-20261229 is done",
            "https://host.example/path?x=1",
            "--",
            "--token",
            "benignword",
        ]);
        assert_eq!(redact_argv(&benign), benign);
        // Missing flag value: the next flag is not eaten.
        assert_eq!(
            redact_argv(&argv(&["run", "--api-key", "--verbose"])),
            argv(&["run", "--api-key", "--verbose"])
        );
    }
}
