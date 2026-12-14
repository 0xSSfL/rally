//! `rally usage`: recorded usage of every connected provider in one table.
//!
//! The numbers come from rally's own database, so they work offline. A live remaining allowance is shown only
//! for the OpenCode Console sign-in (the `usage.limits` endpoint); every other provider shows `-` in the
//! `limit` column. A provider error is an unknown limit, never a failed command.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Local;
use rally_core::provider_usage::{self, ProviderQuota, QuotaSource, UsageReport};
use rally_util::Global;

use super::{pretty, report, stats};
use crate::cli::parse::Input;
use crate::term::{EOL, write_stdout};

/// Best-effort live quota refresh: a slow or broken provider must never block `rally usage`.
const QUOTA_TIMEOUT: Duration = Duration::from_secs(6);

pub async fn run(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let inner = async {
        let path = global.database(rally_util::version::CHANNEL);
        let db = rally_storage::Database::open(&path, &global.data)?;
        let since = input.int("since").filter(|d| *d > 0);
        let now = Local::now().timestamp_millis();
        let from = since.map(|d| now.saturating_sub(d.saturating_mul(86_400_000)));
        let filter = input.str("provider").map(|s| s.to_ascii_lowercase());

        let mut accounts = provider_usage::query_accounts(&db)?;
        let data = provider_usage::query_usage_filtered(&db, from, now, filter.as_deref())?;
        if let Some(id) = &filter {
            accounts.retain(|a| &a.provider_id.to_ascii_lowercase() == id);
        }

        // Live limits are optional: build the source once, give it a bounded time, and keep the report even
        // when the Console is signed out, unreachable or returns an error.
        let user_agent = format!("opencode/{}/{}/{}", rally_util::version::CHANNEL, rally_util::version::VERSION, rally_util::version::ARTIFACT);
        let console: Arc<dyn QuotaSource> = Arc::new(provider_usage::OpenCodeConsoleQuota::new(db.clone(), user_agent));
        let mut quotas: HashMap<String, ProviderQuota> = HashMap::new();
        if let Ok(Some(q)) = tokio::time::timeout(QUOTA_TIMEOUT, console.quota()).await {
            quotas.insert(console.provider_id().to_string(), q);
        }

        let usage = provider_usage::aggregate(data.records.clone(), &accounts, &quotas);
        let output = if input.flag("json") {
            // HO-37/HO-38: the per-request accounting records ride alongside the usage report, with
            // the rollup of anything evicted so a trimmed history is visible, never silent.
            let accounting =
                rally_core::publisher::request_accounting_records(&db, from.map(|f| f.max(0) as u64), filter.as_deref())?;
            let accounting_rollup = rally_core::publisher::request_accounting_rollup(&db, None)?;
            let auxiliary_rollup = db.with(|c| {
                rally_storage::projector::evicted_rollup(c, rally_storage::projector::AUX_USAGE_ROLLUP_KEY)
            })?;
            pretty(&usage_json(&usage, accounting, &data.sources, &data.cache, accounting_rollup, auxiliary_rollup)?)
        } else {
            let mut text = render(&usage, since.map(|d| format!("last {d} days")).unwrap_or_else(|| "all time".into()), filter.as_deref());
            // Primary is always present; the block is only useful (and only kept script-stable)
            // when an auxiliary source exists.
            if data.sources.iter().any(|s| s.source != "primary") {
                text.push_str(&format!("{EOL}{}", source_lines(&data.sources)));
            }
            // Raw cache fields beside the ratio; nothing at all when no cache token was reported.
            if data.cache.reported() {
                text.push_str(&format!("{EOL}{}", cache_line(&data.cache.overall)));
            }
            if rally_core::publisher::request_accounting_rollup(&db, None)?.is_some() {
                text.push_str(&format!("{EOL}request-accounting history trimmed; evicted totals are in --json"));
            }
            text
        };
        write_stdout(&format!("{output}{EOL}"));
        Ok::<(), anyhow::Error>(())
    };
    Ok(match inner.await {
        Ok(()) => 0,
        Err(e) => report(e),
    })
}

/// Plain-text table. Shared number formatting with `rally stats` keeps the two commands consistent.
pub fn render(usage: &UsageReport, range: String, provider: Option<&str>) -> String {
    let scope = match provider {
        Some(p) => format!("provider {p} · {range}"),
        None => range,
    };
    let mut lines = vec![format!("rally usage · {scope}"), String::new()];
    if usage.providers.is_empty() {
        lines.push("No connected providers and no recorded usage. Connect one with /connect.".into());
    } else {
        lines.push(format!(
            "{:<18} {:<22} {:>9} {:>12} {:>11}  {}",
            "PROVIDER", "ACCOUNT", "SESSIONS", "TOKENS", "COST", "LIMIT"
        ));
        for p in &usage.providers {
            let account = if p.provider_id == provider_usage::UNATTRIBUTED_PROVIDER {
                "unattributed".to_string()
            } else if p.account_labels.is_empty() {
                if p.connected { "connected" } else { "local" }.to_string()
            } else {
                p.account_labels.join(", ")
            };
            lines.push(format!(
                "{:<18} {:<22} {:>9} {:>12} {:>11}  {}",
                truncate(&p.name, 18),
                truncate(&account, 22),
                stats::grouped(p.sessions as i64),
                stats::format_number(p.tokens.total() as f64),
                format!("${:.2}", p.cost),
                p.quota.as_ref().map(|q| q.label.clone()).unwrap_or_else(|| "-".into()),
            ));
        }
    }
    lines.push(String::new());
    lines.push(format!(
        "{} {} · {} tokens · {} recorded across all providers",
        stats::grouped(usage.sessions as i64),
        if usage.sessions == 1 { "session" } else { "sessions" },
        stats::format_number(usage.tokens.total() as f64),
        format!("${:.2}", usage.cost),
    ));
    lines.join(EOL)
}

fn truncate(s: &str, w: usize) -> String {
    if s.chars().count() <= w {
        return s.to_string();
    }
    let mut out: String = s.chars().take(w.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The source buckets under the provider table: which part of the spend came from the agent's own
/// steps and which from auxiliary requests (compaction, precompute, warming/generate, title).
fn source_lines(sources: &[provider_usage::SourceTotals]) -> String {
    let mut lines = vec!["By source".to_string()];
    for s in sources {
        lines.push(format!(
            "  {:<12} {:>5} requests {:>11} {:>12} tokens",
            s.source,
            s.requests,
            format!("${:.2}", s.cost),
            stats::format_number(s.tokens.total() as f64)
        ));
    }
    lines.join(EOL)
}

/// The usage report as JSON with the HO-37 request-accounting records, the HO-38 source buckets and
/// the HO-10 cache accounting alongside it. Existing fields keep their shape; all are added keys.
#[allow(clippy::too_many_arguments)]
fn usage_json(
    usage: &UsageReport,
    accounting: Vec<rally_core::publisher::RequestAccounting>,
    sources: &[provider_usage::SourceTotals],
    cache: &provider_usage::CacheReport,
    accounting_rollup: Option<rally_storage::projector::Evicted>,
    auxiliary_rollup: Option<rally_storage::projector::Evicted>,
) -> anyhow::Result<serde_json::Value> {
    let mut value = serde_json::to_value(usage)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("requestAccounting".into(), serde_json::to_value(accounting)?);
        object.insert("sources".into(), serde_json::to_value(sources)?);
        // Raw cache fields plus the hit ratio, grouped by session/provider/model/day; a provider
        // that reported no cache token has no group and no ratio (never a zero).
        object.insert("cache".into(), serde_json::to_value(cache)?);
        // A rollup exists only when history was trimmed: its totals are not in the arrays above,
        // so a reader can add them instead of seeing a silently smaller number.
        object.insert("requestAccountingTruncated".into(), serde_json::json!(accounting_rollup.is_some()));
        object.insert("requestAccountingRollup".into(), serde_json::to_value(accounting_rollup)?);
        object.insert("auxiliaryUsageTruncated".into(), serde_json::json!(auxiliary_rollup.is_some()));
        object.insert("auxiliaryUsageRollup".into(), serde_json::to_value(auxiliary_rollup)?);
    }
    Ok(value)
}

/// Raw cache fields with the hit ratio, printed only when a cache token was reported.
fn cache_line(c: &provider_usage::CacheTotals) -> String {
    let ratio = c.hit_ratio.map(|r| format!("{:.1}%", r * 100.0)).unwrap_or_else(|| "-".into());
    format!(
        "Cache hit {ratio} · read {} · write {} · uncached {} · est. savings {}",
        stats::format_number(c.read as f64),
        stats::format_number(c.write as f64),
        stats::format_number(c.uncached_input as f64),
        c.estimated_savings.map(|s| format!("${s:.2}")).unwrap_or_else(|| "-".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_core::provider_usage::{ProviderUsage, TokenTotals};

    #[test]
    fn table_lists_a_provider_without_usage_and_a_live_limit() {
        let report = UsageReport {
            providers: vec![
                ProviderUsage {
                    provider_id: "opencode".into(),
                    name: "OpenCode Console".into(),
                    account_labels: vec!["Acme".into()],
                    sessions: 12,
                    requests: 45,
                    tokens: TokenTotals { input: 1_000_000, output: 100_000, reasoning: 0, cache_read: 50_000, cache_write: 0 },
                    cost: 12.34,
                    connected: true,
                    quota: Some(ProviderQuota {
                        source: "opencode-console".into(),
                        label: "$6.00 left".into(),
                        detail: None,
                        remaining: Some(6.0),
                        limit: Some(50.0),
                        resets_at: None,
                    }),
                    models: vec![],
                },
                ProviderUsage {
                    provider_id: "anthropic".into(),
                    name: "Anthropic".into(),
                    account_labels: vec!["personal".into()],
                    sessions: 0,
                    requests: 0,
                    tokens: TokenTotals::default(),
                    cost: 0.0,
                    connected: true,
                    quota: None,
                    models: vec![],
                },
            ],
            sessions: 12,
            tokens: TokenTotals::default(),
            cost: 12.34,
            cache_savings: None,
        };
        let text = render(&report, "all time".into(), None);
        assert!(text.contains("OpenCode Console"));
        assert!(text.contains("$6.00 left"));
        assert!(text.contains("Anthropic"));
        assert!(text.contains("rally usage · all time"));
    }

    /// HO-37/HO-38: the JSON report keeps its existing fields and adds the accounting records and
    /// source buckets, present (as empty arrays) even when there are none.
    #[test]
    fn json_keeps_the_report_and_adds_request_accounting() {
        let report = UsageReport { providers: vec![], sessions: 1, tokens: TokenTotals::default(), cost: 0.5, cache_savings: None };
        let cache = provider_usage::CacheReport {
            overall: provider_usage::CacheTotals { read: 300, write: 0, uncached_input: 100, hit_ratio: Some(0.75), estimated_savings: Some(0.00081) },
            by_provider: vec![provider_usage::CacheGroup {
                key: "openai".into(),
                cache: provider_usage::CacheTotals { read: 300, write: 0, uncached_input: 100, hit_ratio: Some(0.75), estimated_savings: None },
            }],
            ..Default::default()
        };
        let empty = usage_json(&report, vec![], &[], &cache, None, None).unwrap();
        assert_eq!(empty["sessions"], 1);
        assert_eq!(empty["cost"], 0.5);
        assert_eq!(empty["requestAccounting"], serde_json::json!([]));
        assert_eq!(empty["sources"], serde_json::json!([]));
        // HO-10: the cache report rides along under its camelCase wire names.
        assert_eq!(empty["cache"]["overall"]["read"], 300);
        assert_eq!(empty["cache"]["overall"]["hitRatio"], 0.75);
        assert_eq!(empty["cache"]["byProvider"][0]["key"], "openai");
        assert_eq!(empty["cache"]["byProvider"][0]["cache"]["uncachedInput"], 100);
        // A provider that reports no cache token has no group and no ratio, never a zero ratio.
        assert_eq!(empty["cache"]["byDay"], serde_json::json!([]));
        let record = rally_core::publisher::RequestAccounting::new(
            "primary:msg_1:1",
            "ses_a",
            None,
            rally_core::publisher::RequestPurpose::Primary,
            "openai",
            "gpt-x",
            None,
            7,
        );
        let sources = vec![provider_usage::SourceTotals { source: "compaction".into(), requests: 2, tokens: TokenTotals { input: 30, ..Default::default() }, cost: 0.25 }];
        let with = usage_json(&report, vec![record], &sources, &cache, None, None).unwrap();
        assert_eq!(with["requestAccounting"][0]["request_id"], "primary:msg_1:1");
        assert_eq!(with["requestAccounting"][0]["provider"], "openai");
        // No prompt text or credential value exists in the record shape.
        assert!(with["requestAccounting"][0].get("prompt").is_none());
        assert_eq!(with["sources"][0]["source"], "compaction");
        assert_eq!(with["sources"][0]["requests"], 2);
        // Nothing was evicted: the truncation markers are false and the rollups null.
        assert_eq!(with["requestAccountingTruncated"], false);
        assert_eq!(with["requestAccountingRollup"], serde_json::Value::Null);
        assert_eq!(with["auxiliaryUsageTruncated"], false);
        // An eviction is reported, never silently dropped from the JSON.
        let rollup = rally_storage::projector::Evicted { rows: 3, cost: 1.5, ..Default::default() };
        let trimmed = usage_json(&report, vec![], &[], &cache, Some(rollup.clone()), Some(rollup)).unwrap();
        assert_eq!(trimmed["requestAccountingTruncated"], true);
        assert_eq!(trimmed["requestAccountingRollup"]["rows"], 3);
        assert_eq!(trimmed["auxiliaryUsageTruncated"], true);
        assert_eq!(trimmed["auxiliaryUsageRollup"]["cost"], 1.5);
    }

    /// HO-10: the text line pairs the ratio with the raw fields; a reported miss is 0.0 %, and a
    /// provider with no cache tokens is never printed at all (the caller checks `reported`).
    #[test]
    fn the_cache_line_shows_the_ratio_and_raw_fields() {
        let hit = provider_usage::CacheTotals {
            read: 31_104,
            write: 0,
            uncached_input: 15_425,
            hit_ratio: Some(31_104.0 / 46_529.0),
            estimated_savings: Some(0.5),
        };
        let line = cache_line(&hit);
        assert!(line.starts_with("Cache hit 66.8%"), "{line}");
        assert!(line.contains(&format!("read {}", stats::format_number(31_104.0))), "{line}");
        assert!(line.contains("write 0"), "{line}");
        assert!(line.contains(&format!("uncached {}", stats::format_number(15_425.0))), "{line}");
        assert!(line.contains("est. savings $0.50"), "{line}");
        let miss = provider_usage::CacheTotals { read: 0, write: 10, uncached_input: 90, hit_ratio: Some(0.0), estimated_savings: None };
        let line = cache_line(&miss);
        assert!(line.starts_with("Cache hit 0.0%"), "{line}");
        assert!(line.contains("est. savings -"), "{line}");
        assert!(!provider_usage::CacheTotals::default().reported());
    }

    /// HO-38: the source block names every bucket and its own cost and tokens.
    #[test]
    fn the_source_block_lists_each_bucket() {
        let text = source_lines(&[
            provider_usage::SourceTotals { source: "primary".into(), requests: 4, tokens: TokenTotals { input: 1_000, output: 20, ..Default::default() }, cost: 1.5 },
            provider_usage::SourceTotals { source: "title".into(), requests: 1, tokens: TokenTotals { input: 10, ..Default::default() }, cost: 0.01 },
        ]);
        assert!(text.contains("By source"), "{text}");
        assert!(text.contains("primary"), "{text}");
        assert!(text.contains("$1.50"), "{text}");
        assert!(text.contains("title"), "{text}");
    }

    /// HO-38: an unattributed provider row says so instead of being labelled "local".
    #[test]
    fn an_unattributed_provider_is_labelled_unattributed() {
        let report = UsageReport {
            providers: vec![ProviderUsage {
                provider_id: provider_usage::UNATTRIBUTED_PROVIDER.into(),
                name: "Unattributed".into(),
                account_labels: vec![],
                sessions: 1,
                requests: 1,
                tokens: TokenTotals { input: 10, ..Default::default() },
                cost: 0.1,
                connected: false,
                quota: None,
                models: vec![],
            }],
            sessions: 1,
            tokens: TokenTotals::default(),
            cost: 0.1,
            cache_savings: None,
        };
        let text = render(&report, "all time".into(), None);
        assert!(text.contains("unattributed"), "{text}");
        assert!(!text.contains("local "), "{text}");
    }
}
