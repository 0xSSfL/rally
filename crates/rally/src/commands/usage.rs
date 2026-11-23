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
        let records = provider_usage::query_records(&db, from, now)?;
        if let Some(id) = &filter {
            accounts.retain(|a| &a.provider_id.to_ascii_lowercase() == id);
        }
        let records = records.into_iter().filter(|r| filter.as_ref().is_none_or(|id| &r.provider_id.to_ascii_lowercase() == id));

        // Live limits are optional: build the source once, give it a bounded time, and keep the report even
        // when the Console is signed out, unreachable or returns an error.
        let user_agent = format!("opencode/{}/{}/{}", rally_util::version::CHANNEL, rally_util::version::VERSION, rally_util::version::ARTIFACT);
        let console: Arc<dyn QuotaSource> = Arc::new(provider_usage::OpenCodeConsoleQuota::new(db.clone(), user_agent));
        let mut quotas: HashMap<String, ProviderQuota> = HashMap::new();
        if let Ok(Some(q)) = tokio::time::timeout(QUOTA_TIMEOUT, console.quota()).await {
            quotas.insert(console.provider_id().to_string(), q);
        }

        let usage = provider_usage::aggregate(records, &accounts, &quotas);
        let output = if input.flag("json") {
            pretty(&serde_json::to_value(&usage)?)
        } else {
            render(&usage, since.map(|d| format!("last {d} days")).unwrap_or_else(|| "all time".into()), filter.as_deref())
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
            let account = if p.account_labels.is_empty() {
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
}
