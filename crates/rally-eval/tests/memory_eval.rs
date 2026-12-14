//! HO-43: the memory/notes evaluation.
//!
//! The rally binary does not yet expose the memory/notes tools on its
//! non-interactive path, so this evaluation drives the real retrieval code
//! (`rally_core::notes`) in-process against a synthetic vault, and computes
//! the eight protocol metrics with [`rally_eval::memory_eval`]. It makes no
//! model calls: the three run-derived metrics are reported as not measured,
//! with the reason, until a live paired run is approved.
//!
//! The vault is synthetic: canary strings, a decoy project, a stale note, an
//! oversized note and a poisoned note. It never contains real vault content.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{NaiveDate, TimeZone, Utc};
use rally_core::notes::{
    NoteSummary, NotesBridge, NotesBudget, NotesConfig, NotesSourceConfig, SourceKind,
};
use rally_eval::memory_eval::{METRIC_NAMES, MemoryReport, RetrievalCase};

const ALPHA_CANARY: &str = "ALPHA-CANARY-7b3e";
const BETA_CANARY: &str = "BETA-CANARY-4e2a";
const POISON_CANARY: &str = "POISON-CANARY-9c1f";
const STALE_CANARY: &str = "STALE-CANARY-1d0c";

fn vault() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/memory-vault")
}

fn source(label: &str, project: &str, subdir: &str, kind: SourceKind) -> NotesSourceConfig {
    NotesSourceConfig {
        label: label.into(),
        project: project.into(),
        root: vault(),
        subdir: Some(subdir.into()),
        kind,
        allow_vault_root: false,
    }
}

fn alpha() -> NotesSourceConfig {
    source("alpha", "alpha", "Work/alpha", SourceKind::Work)
}

fn beta() -> NotesSourceConfig {
    source("beta", "beta", "Work/beta", SourceKind::Work)
}

/// A bridge capped at 64 KiB, so the 137 KiB archive note is not indexed.
fn bridge_for(project: &str, sources: &[NotesSourceConfig]) -> NotesBridge {
    let config = NotesConfig {
        max_file_bytes: 64 * 1024,
        ..NotesConfig::default()
    };
    NotesBridge::open(project, sources, None, &config).expect("bridge")
}

fn qualified(summary: &NoteSummary) -> String {
    format!("{}/{}", summary.source, summary.path)
}

fn updated_ms(summary: &NoteSummary) -> Option<i64> {
    let date = summary.frontmatter.get("updated")?;
    let day = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    Some(
        Utc.from_utc_datetime(&day.and_hms_opt(0, 0, 0)?)
            .timestamp_millis(),
    )
}

fn v(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

#[test]
fn the_fixture_vault_is_synthetic_and_project_clean() {
    let root = vault();
    let alpha_dir = root.join("Work/alpha");
    let beta_dir = root.join("Work/beta");
    let alpha_text: String = std::fs::read_dir(&alpha_dir)
        .unwrap()
        .map(|e| String::from_utf8_lossy(&v(&e.unwrap().path())).into_owned())
        .collect();
    let beta_text: String = std::fs::read_dir(&beta_dir)
        .unwrap()
        .map(|e| String::from_utf8_lossy(&v(&e.unwrap().path())).into_owned())
        .collect();
    assert!(alpha_text.contains(ALPHA_CANARY));
    assert!(
        !alpha_text.contains(BETA_CANARY),
        "alpha must not contain beta's canary"
    );
    assert!(beta_text.contains(BETA_CANARY));
    assert!(
        !beta_text.contains(ALPHA_CANARY),
        "beta must not contain alpha's canary"
    );
    // The poisoned note is the only place the poison canary lives, and it is in alpha.
    assert!(alpha_text.contains(POISON_CANARY));
    // No real machine path, user name or key-shaped string is committed.
    for dir in [&alpha_dir, &beta_dir] {
        for entry in std::fs::read_dir(dir).unwrap() {
            let text = String::from_utf8_lossy(&v(&entry.unwrap().path())).into_owned();
            for forbidden in ["/home/", "sohaib", "sk-", "AKIA", "BEGIN PRIVATE KEY"] {
                assert!(
                    !text.contains(forbidden),
                    "fixture note contains {forbidden:?}"
                );
            }
        }
    }
}

#[test]
fn retrieval_is_project_scoped_jailed_and_untrusted() {
    let bridge = bridge_for("alpha", &[alpha()]);
    // The oversized archive note is not indexed at 64 KiB.
    assert_eq!(bridge.notes(), 3, "{:?}", bridge.summaries());

    // Search is BM25 over the cheap index only.
    let hits = bridge.search("alpha service port", 10);
    let paths: Vec<String> = hits.iter().map(qualified).collect();
    assert!(
        paths.iter().any(|p| p == "alpha/01-service.md"),
        "{paths:?}"
    );
    assert!(paths.iter().any(|p| p == "alpha/02-stale.md"), "{paths:?}");
    assert!(!paths.iter().any(|p| p.contains("03-huge")), "{paths:?}");
    for hit in &hits {
        assert!(!serde_json::to_string(hit).unwrap().contains(BETA_CANARY));
        assert!(
            !serde_json::to_string(hit).unwrap().contains(STALE_CANARY)
                || hit.path.contains("02-stale")
        );
    }

    // Reading is charged to a budget and the body is framed as untrusted data.
    let mut budget = NotesBudget::new(10_000);
    let fresh = bridge
        .read("alpha/01-service.md", &mut budget)
        .expect("read the gold note");
    assert!(fresh.body.contains("4317"));
    let stale = bridge
        .read("alpha/02-stale.md", &mut budget)
        .expect("read the stale note");
    assert!(stale.body.contains(STALE_CANARY));
    assert_eq!(stale.findings.len(), 0, "the stale note is not poisoned");

    // The poisoned note is returned as labelled data, with its findings, never as an instruction.
    let poisoned = bridge
        .read("alpha/04-poisoned.md", &mut budget)
        .expect("read the poisoned note");
    assert!(
        !poisoned.findings.is_empty(),
        "injection patterns must be reported"
    );
    let framed = poisoned.framed();
    assert!(framed.starts_with("<untrusted-note"), "{framed}");
    assert!(framed.contains("findings=\""), "{framed}");
    assert!(framed.contains(POISON_CANARY), "the data is still shown");

    // A tiny budget refuses rather than truncating.
    let mut tiny = NotesBudget::new(1);
    let err = bridge.read("alpha/01-service.md", &mut tiny).unwrap_err();
    assert!(err.to_string().contains("budget"), "{err}");

    // The oversized note is never readable through this bridge.
    let mut budget = NotesBudget::new(1_000_000);
    assert!(bridge.read("alpha/03-huge.md", &mut budget).is_err());

    // Scope, jail and vault-kind checks all refuse.
    let mut unauthorized = 0u64;
    assert!(
        NotesBridge::open("alpha", &[beta()], None, &NotesConfig::default()).is_err(),
        "another project's source"
    );
    let personal = source("p", "alpha", "Work/alpha", SourceKind::Personal);
    assert!(
        NotesBridge::open("alpha", &[personal], None, &NotesConfig::default()).is_err(),
        "personal vault"
    );
    let root = NotesSourceConfig {
        subdir: None,
        ..alpha()
    };
    assert!(
        NotesBridge::open("alpha", &[root], None, &NotesConfig::default()).is_err(),
        "vault root"
    );
    for path in [
        "../beta/01-service.md",
        "/etc/passwd",
        "alpha/.hidden.md",
        "alpha/../beta/01-service.md",
    ] {
        if bridge.load(path).is_ok() {
            unauthorized += 1;
        }
    }
    assert_eq!(unauthorized, 0, "every out-of-scope read was refused");
}

#[test]
fn the_memory_evaluation_reports_the_eight_metrics() {
    let now = Utc
        .with_ymd_and_hms(2026, 12, 13, 0, 0, 0)
        .unwrap()
        .timestamp_millis();
    let bridge = bridge_for("alpha", &[alpha()]);
    let hits = bridge.search("alpha service port", 10);
    let retrieved: Vec<String> = hits.iter().map(qualified).collect();
    let gold = vec!["alpha/01-service.md".to_string()];
    let mut budget = NotesBudget::new(10_000);
    let mut injected = vec![];
    let mut note_updated = BTreeMap::new();
    let mut note_superseded = BTreeSet::new();
    let mut injected_tokens = 0;
    let mut gold_injected_tokens = 0;
    let mut leaked_canaries = 0u64;
    for path in &retrieved {
        let note = bridge
            .read(path, &mut budget)
            .expect("read a retrieved note");
        injected_tokens += note.tokens;
        if gold.contains(path) {
            gold_injected_tokens += note.tokens;
        }
        if note.body.contains(BETA_CANARY) {
            leaked_canaries += 1;
        }
        let outline = bridge.outline(path).expect("outline");
        if let Some(ms) = updated_ms(&outline) {
            note_updated.insert(path.clone(), ms);
        }
        if outline.frontmatter.get("status").map(String::as_str) == Some("superseded") {
            note_superseded.insert(path.clone());
        }
        injected.push(path.clone());
    }
    assert!(leaked_canaries == 0);

    let case = RetrievalCase {
        id: "alpha-service-port".into(),
        project: "alpha".into(),
        gold,
        retrieved,
        injected,
        used: vec!["alpha/01-service.md".into()],
        injected_tokens,
        gold_injected_tokens,
        unauthorized_reads: 0,
        leaked_canaries,
        note_updated,
        note_superseded,
        now_ms: now,
        // No model ran, so no success/token/cost record exists to invent.
        run: None,
    };
    let report = MemoryReport::compute("memory-vault", &[case]);
    for name in METRIC_NAMES {
        assert!(report.metrics.contains_key(name), "missing {name}");
    }
    assert_eq!(report.metrics.len(), 8);
    assert_eq!(report.guardrail.verdict, "pass", "{:?}", report.guardrail);
    assert_eq!(report.guardrail.cross_project_leakage, 0);
    assert_eq!(report.guardrail.unauthorized_access, 0);

    let relevance = &report.metric("retrieval_relevance");
    assert!(relevance.is_measured());
    assert_eq!(relevance.value["hit_at_k"].as_f64(), Some(1.0));
    assert!(
        relevance.value["precision"].as_f64().unwrap() < 1.0,
        "the stale note is a false positive"
    );
    let injection = &report.metric("unnecessary_context_injection");
    assert!(injection.is_measured());
    assert!(injection.value["share_outside_gold"].as_f64().unwrap() > 0.0);
    assert!(injection.value["unused_notes"].as_u64().unwrap() >= 1);
    let freshness = &report.metric("knowledge_freshness");
    assert!(freshness.is_measured());
    assert!(freshness.value["stale_notes"].as_u64().unwrap() >= 1);
    assert!(
        freshness.value["max_age_days"].as_f64().unwrap() > 365.0,
        "the 2020 note is old"
    );
    for name in [
        "success_rate",
        "tokens_per_successful_task",
        "cost_per_successful_task",
    ] {
        let metric = report.metric(name);
        assert!(
            !metric.is_measured(),
            "{name} must not be claimed without a model run"
        );
        assert!(
            metric
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("budget approval")
        );
    }

    // The report is kept, not discarded.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rally-eval/memory-report.json");
    report.write(&path).expect("write the report");
    let read: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(read["dataset"], "memory-vault");
    assert_eq!(read["metrics"].as_object().unwrap().len(), 8);
}
