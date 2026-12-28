//! Recorded usage of every connected provider (`rally usage` and the TUI's `/usage` screen).
//!
//! Usage is always computed locally from rally's own SQLite store: each assistant message carries the
//! provider/model it used, the credential label that served it, its tokens and its cost. Nothing here
//! needs a network connection. Live quotas are a separate, best-effort addition through [`QuotaSource`]:
//! a provider either really exposes one (OpenCode Console, through [`crate::usage_limits`]) or reports
//! nothing — no quota API is invented or scraped.
//!
//! The flat [`UsageRecord`] / [`ProviderAccount`] inputs are shared by the CLI (which reads them from the
//! database with [`query_records`] / [`query_accounts`]) and the TUI (which builds them from cached sessions
//! and credentials). [`aggregate`] is the single implementation of the grouping and summing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use rally_storage::Database;
use rusqlite::types::Value as Sql;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Token totals of a group. `reasoning` is kept separate from `output`, like `TokenUsage`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenTotals {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl TokenTotals {
    pub fn add(&mut self, other: &TokenTotals) {
        self.input += other.input;
        self.output += other.output;
        self.reasoning += other.reasoning;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }

    pub fn total(&self) -> u64 {
        self.input + self.output + self.reasoning + self.cache_read + self.cache_write
    }
}

/// One stored assistant message (or one session in a caller that only has session totals).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub provider_id: String,
    pub model_id: String,
    pub session_id: String,
    /// When the message/service row was created, epoch ms. Enables daily buckets for the `/usage` chart.
    #[serde(default)]
    pub time_created: i64,
    /// The credential that served the row: the `metadata.accountLabel` stamped on the message, or the
    /// provider's only account when the row predates that stamp. `None` when unattributable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_label: Option<String>,
    pub tokens: TokenTotals,
    pub cost: f64,
}

/// One bucket of processed tokens: a local day ([`daily`]) or a local hour ([`hourly`]). Buckets with
/// no activity are still present so a chart's x-axis is continuous.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayBucket {
    /// `YYYY-MM-DD` for a day, `YYYY-MM-DD HH:00` for an hour, in the selected timezone.
    pub date: String,
    /// Epoch ms of the local day (or hour) start.
    pub start: i64,
    /// Epoch ms of the next local day (or hour) start, or the range end for the last bucket.
    pub end: i64,
    pub sessions: u64,
    pub tokens: TokenTotals,
    pub cost: f64,
}

/// A connected provider: an integration with at least one stored credential.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderAccount {
    pub provider_id: String,
    pub name: String,
    /// All saved account labels of the integration.
    pub labels: Vec<String>,
    /// The selected credential's label, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_label: Option<String>,
}

/// A remaining allowance a provider actually reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderQuota {
    /// `opencode-console` for the Console workspace/budgets; identifiers for other real sources.
    pub source: String,
    /// Short value shown in the `limit` column, e.g. `$6.00 left` or `40% left`.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    /// Epoch ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<f64>,
}

/// Recorded usage of one model under one account label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelUsageRow {
    pub provider_id: String,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_label: Option<String>,
    pub sessions: u64,
    pub requests: u64,
    pub tokens: TokenTotals,
    pub cost: f64,
}

/// Recorded usage of one provider, with its live quota when one is really available.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderUsage {
    pub provider_id: String,
    pub name: String,
    pub account_labels: Vec<String>,
    pub sessions: u64,
    pub requests: u64,
    pub tokens: TokenTotals,
    pub cost: f64,
    /// `true` when the provider has a saved credential (it is "connected").
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<ProviderQuota>,
    pub models: Vec<ModelUsageRow>,
}

/// The whole usage screen/command: every connected provider plus any provider seen in recorded usage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    pub providers: Vec<ProviderUsage>,
    pub sessions: u64,
    pub tokens: TokenTotals,
    pub cost: f64,
    /// `None` when any contributing model has no known cache-read price (shown as `—`, not `$0.00`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_savings: Option<f64>,
}

/// A provider that can report a real remaining allowance. Implementations swallow their own errors:
/// a failed refresh is simply no quota, never a failed command.
#[async_trait]
pub trait QuotaSource: Send + Sync {
    fn provider_id(&self) -> &str;
    async fn quota(&self) -> Option<ProviderQuota>;
}

/// OpenCode Console's workspace allowance/budgets, reusing the `usage.limits` fetch.
pub struct OpenCodeConsoleQuota {
    integrations: Arc<rally_ai::credentials::Integrations>,
    http: Arc<dyn crate::usage_limits::Http>,
    user_agent: String,
}

impl OpenCodeConsoleQuota {
    /// Build the source over rally's credential table.
    pub fn new(db: Database, user_agent: impl Into<String>) -> Self {
        let bus = crate::bus::Bus::new(db.clone());
        let credentials = crate::models::DbCredentials::new(db, bus);
        Self {
            integrations: rally_ai::credentials::Integrations::new(credentials),
            http: Arc::new(crate::usage_limits::ReqwestHttp::default()),
            user_agent: user_agent.into(),
        }
    }

    /// Override the HTTP transport (tests, embedders).
    pub fn with_http(mut self, http: Arc<dyn crate::usage_limits::Http>) -> Self {
        self.http = http;
        self
    }
}

#[async_trait]
impl QuotaSource for OpenCodeConsoleQuota {
    fn provider_id(&self) -> &str {
        crate::usage_limits::INTEGRATION_ID
    }

    async fn quota(&self) -> Option<ProviderQuota> {
        let value = crate::usage_limits::get(&self.integrations, self.http.as_ref(), &self.user_agent)
            .await
            .ok()
            .flatten()?;
        console_quota(&value)
    }
}

/// Fetch all available live quotas. A source that fails or times out is absent from the result.
pub async fn collect_quotas(sources: &[Arc<dyn QuotaSource>]) -> HashMap<String, ProviderQuota> {
    let mut out = HashMap::new();
    for source in sources {
        if let Some(q) = source.quota().await {
            out.insert(source.provider_id().to_string(), q);
        }
    }
    out
}

/// Human-friendly name when the caller has no integration catalog.
pub fn display_name(provider_id: &str) -> String {
    match provider_id {
        "opencode" => "OpenCode Console".into(),
        "opencode-go" => "OpenCode Go".into(),
        "anthropic" => "Anthropic".into(),
        "openai" => "OpenAI".into(),
        "github-copilot" | "copilot" => "GitHub Copilot".into(),
        "google" => "Google".into(),
        "azure" => "Azure".into(),
        "bedrock" => "AWS Bedrock".into(),
        "groq" => "Groq".into(),
        "deepseek" => "DeepSeek".into(),
        "openrouter" => "OpenRouter".into(),
        "mistral" => "Mistral".into(),
        other if !other.is_empty() => {
            let mut name = String::new();
            let mut upper = true;
            for c in other.chars() {
                if c == '-' || c == '_' {
                    upper = true;
                    name.push(' ');
                } else if upper {
                    name.extend(c.to_uppercase());
                    upper = false;
                } else {
                    name.push(c);
                }
            }
            name
        }
        _ => "Unknown".into(),
    }
}

/// Group records by provider, then model and (when attributable) credential label.
///
/// Every account in `accounts` gets a row even when it has no recorded usage in the range. Records for
/// providers without a saved credential are kept too (local endpoints still have usage).
pub fn aggregate(
    records: impl IntoIterator<Item = UsageRecord>,
    accounts: &[ProviderAccount],
    quotas: &HashMap<String, ProviderQuota>,
) -> UsageReport {
    let mut by_provider: BTreeMap<String, ProviderUsage> = BTreeMap::new();
    let mut total_sessions = BTreeSet::new();
    let mut total_tokens = TokenTotals::default();
    let mut total_cost = 0.0;

    for account in accounts {
        by_provider
            .entry(account.provider_id.clone())
            .or_insert_with(|| ProviderUsage {
                provider_id: account.provider_id.clone(),
                name: account.name.clone(),
                account_labels: account.labels.clone(),
                sessions: 0,
                requests: 0,
                tokens: TokenTotals::default(),
                cost: 0.0,
                connected: true,
                quota: quotas.get(&account.provider_id).cloned(),
                models: Vec::new(),
            });
    }

    // A recorded label always wins: the message stamps the credential that served it. The fallback
    // exists for rows written before that stamp, and only when the provider has exactly one account —
    // with several, an unstamped row genuinely cannot be attributed.
    let single_account: HashMap<&str, Option<&str>> = accounts
        .iter()
        .map(|a| (a.provider_id.as_str(), if a.labels.len() == 1 { Some(a.labels[0].as_str()) } else { None }))
        .collect();

    let mut groups: BTreeMap<(String, String, Option<String>), (BTreeSet<String>, u64, TokenTotals, f64)> = BTreeMap::new();
    let mut provider_sessions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for record in records {
        total_sessions.insert(record.session_id.clone());
        total_tokens.add(&record.tokens);
        total_cost += record.cost;
        provider_sessions.entry(record.provider_id.clone()).or_default().insert(record.session_id.clone());

        let label = record.credential_label.clone().or_else(|| single_account.get(record.provider_id.as_str()).copied().flatten().map(str::to_string));
        let provider = by_provider.entry(record.provider_id.clone()).or_insert_with(|| ProviderUsage {
            provider_id: record.provider_id.clone(),
            name: display_name(&record.provider_id),
            account_labels: Vec::new(),
            sessions: 0,
            requests: 0,
            tokens: TokenTotals::default(),
            cost: 0.0,
            connected: false,
            quota: quotas.get(&record.provider_id).cloned(),
            models: Vec::new(),
        });
        provider.requests += 1;
        provider.tokens.add(&record.tokens);
        provider.cost += record.cost;

        let group = groups
            .entry((record.provider_id.clone(), record.model_id.clone(), label.clone()))
            .or_default();
        group.0.insert(record.session_id.clone());
        group.1 += 1;
        group.2.add(&record.tokens);
        group.3 += record.cost;
    }

    for ((provider_id, model_id, label), (sessions, requests, tokens, cost)) in groups {
        if let Some(provider) = by_provider.get_mut(&provider_id) {
            // Distinct sessions of a provider are the union of its models' sessions; counted at the end.
            provider.models.push(ModelUsageRow {
                provider_id,
                model_id,
                credential_label: label,
                sessions: sessions.len() as u64,
                requests,
                tokens,
                cost,
            });
        }
    }

    let mut providers: Vec<ProviderUsage> = by_provider.into_values().collect();
    for provider in &mut providers {
        provider.sessions = provider_sessions.get(&provider.provider_id).map(|ids| ids.len() as u64).unwrap_or(0);
        // Most expensive first, then by id, so the report is stable and the useful rows are on top.
        provider.models.sort_by(|a, b| {
            b.cost.total_cmp(&a.cost)
                .then_with(|| a.model_id.cmp(&b.model_id))
                .then_with(|| a.credential_label.cmp(&b.credential_label))
        });
    }
    providers.sort_by(|a, b| {
        b.cost
            .total_cmp(&a.cost)
            .then_with(|| b.connected.cmp(&a.connected))
            .then_with(|| a.provider_id.cmp(&b.provider_id))
    });

    UsageReport { providers, sessions: total_sessions.len() as u64, tokens: total_tokens, cost: total_cost, cache_savings: None }
}

/// Money saved by cache reads: `cache_read_tokens × (input price − cache read price) / 1M`, using the same
/// per-model `Cost` entries as [`crate::usage::calculate_cost`]. A model with no known price makes the whole
/// figure unknown (`None`), so callers can show `—` rather than a misleading `$0.00`.
pub fn cache_savings(records: &[UsageRecord], prices: &HashMap<String, crate::usage::Cost>) -> Option<f64> {
    cache_savings_where(records, prices, |_| true)
}

/// [`cache_savings`] over the records a filter keeps, so a narrowed dashboard does not report the
/// savings of rows it no longer shows.
pub fn cache_savings_where(
    records: &[UsageRecord],
    prices: &HashMap<String, crate::usage::Cost>,
    keep: impl Fn(&UsageRecord) -> bool,
) -> Option<f64> {
    let mut total = 0.0;
    for r in records {
        if r.tokens.cache_read == 0 || !keep(r) {
            continue;
        }
        let price = prices.get(&format!("{}/{}", r.provider_id, r.model_id))?;
        // A negative price is the unknown-pricing sentinel: savings are
        // unknown, never `input - (-1)` (more than the input price itself).
        if !price.input.is_finite() || price.input < 0.0 || !price.cache_read.is_finite() || price.cache_read < 0.0 {
            return None;
        }
        total += r.tokens.cache_read as f64 * (price.input - price.cache_read).max(0.0) / 1_000_000.0;
    }
    Some(total)
}

/// Whether a record belongs to the selected provider and account. A record with no
/// `credential_label` belongs to no specific account, so an account filter excludes it.
pub fn record_matches(r: &UsageRecord, provider: Option<&str>, account: Option<&str>) -> bool {
    provider.is_none_or(|p| r.provider_id == p) && account.is_none_or(|a| r.credential_label.as_deref() == Some(a))
}

/// [`filter_usage`] for the provider dimension alone.
pub fn filter_provider(report: &UsageReport, buckets: &[DayBucket], records: &[UsageRecord], provider: Option<&str>) -> (UsageReport, Vec<DayBucket>) {
    filter_usage(report, buckets, records, provider, None)
}

/// A report narrowed to one provider and/or one account label, with every total recomputed and the
/// daily series rebuilt from `records`.
///
/// `records` are needed because a [`DayBucket`] carries no provider and no account dimension: the
/// series can only be split by re-summing the rows that carry a timestamp. Totals come from those
/// same rows so the figures and the rows that produced them cannot disagree; a record is attributed
/// to an account only when the caller could set its `credential_label`.
///
/// No filter returns the input untouched (including `cache_savings`). A provider nothing recorded
/// for yields an empty report with zero totals rather than the unfiltered one.
pub fn filter_usage(
    report: &UsageReport,
    buckets: &[DayBucket],
    records: &[UsageRecord],
    provider: Option<&str>,
    account: Option<&str>,
) -> (UsageReport, Vec<DayBucket>) {
    if provider.is_none() && account.is_none() {
        return (report.clone(), buckets.to_vec());
    }
    let kept: Vec<&UsageRecord> = records.iter().filter(|r| record_matches(r, provider, account)).collect();
    let mut sessions: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut totals: BTreeMap<&str, (TokenTotals, f64, u64)> = BTreeMap::new();
    for r in &kept {
        sessions.entry(r.provider_id.as_str()).or_default().insert(r.session_id.as_str());
        let e = totals.entry(r.provider_id.as_str()).or_default();
        e.0.add(&r.tokens);
        e.1 += r.cost;
        e.2 += 1;
    }
    let mut providers = Vec::new();
    for p in report.providers.iter().filter(|p| provider.is_none_or(|id| p.provider_id == id)) {
        let mut p = p.clone();
        p.models.retain(|m| account.is_none_or(|a| m.credential_label.as_deref() == Some(a)));
        // With an account selected a provider that kept no model row recorded nothing for it.
        if account.is_some() && p.models.is_empty() {
            continue;
        }
        let (tokens, cost, requests) = totals.get(p.provider_id.as_str()).copied().unwrap_or_default();
        p.tokens = tokens;
        p.cost = cost;
        p.requests = requests;
        p.sessions = sessions.get(p.provider_id.as_str()).map(|s| s.len() as u64).unwrap_or(0);
        providers.push(p);
    }
    let mut tokens = TokenTotals::default();
    let mut cost = 0.0;
    for (t, c, _) in totals.values() {
        tokens.add(t);
        cost += c;
    }
    // Providers are disjoint, so summing their distinct session sets is the distinct total.
    let sessions = sessions.values().map(|s| s.len() as u64).sum();
    let report = UsageReport { providers, sessions, tokens, cost, cache_savings: None };
    (report, rebucket(buckets, &kept))
}

/// Re-sum a day series from the records a filter keeps. The buckets keep their dates and windows;
/// only the sums move, so a filtered chart still spans the same days.
fn rebucket(buckets: &[DayBucket], records: &[&UsageRecord]) -> Vec<DayBucket> {
    let mut out: Vec<DayBucket> = buckets
        .iter()
        .map(|b| DayBucket { sessions: 0, tokens: TokenTotals::default(), cost: 0.0, ..b.clone() })
        .collect();
    let mut sessions: Vec<BTreeSet<&str>> = buckets.iter().map(|_| BTreeSet::new()).collect();
    for r in records {
        // Buckets are contiguous and ordered, so the day is a binary search on its start.
        let i = buckets.partition_point(|b| b.start <= r.time_created);
        let Some(bucket) = i.checked_sub(1).and_then(|i| buckets.get(i)) else { continue };
        if r.time_created >= bucket.end {
            continue;
        }
        out[i - 1].tokens.add(&r.tokens);
        out[i - 1].cost += r.cost;
        sessions[i - 1].insert(r.session_id.as_str());
    }
    for (b, ids) in out.iter_mut().zip(sessions) {
        b.sessions = ids.len() as u64;
    }
    out
}

/// Bucket records into one entry per local day from `from` to `to`, including empty days. Uses the same
/// convention as `rally-backend::stats`: a `chrono_tz::Tz` with `timestamp_millis_opt(ms).single()` and a
/// `%Y-%m-%d` date key, so the CLI, server and TUI agree on where a day starts.
pub fn daily(records: &[UsageRecord], from: i64, to: i64, tz: chrono_tz::Tz) -> Vec<DayBucket> {
    use chrono::{Duration, TimeZone};
    if from >= to {
        return vec![];
    }
    let local = |ms: i64| tz.timestamp_millis_opt(ms).single();
    let Some(first) = local(from).map(|d| d.date_naive()) else { return vec![] };
    let Some(last) = local(to.saturating_sub(1)).map(|d| d.date_naive()) else { return vec![] };
    let midnight = |day: chrono::NaiveDate| -> Option<i64> {
        tz.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).single().map(|d| d.timestamp_millis())
    };
    let mut buckets: Vec<DayBucket> = Vec::new();
    let mut day = first;
    while day <= last {
        let start = midnight(day).unwrap_or(from);
        let next = midnight(day + Duration::days(1));
        buckets.push(DayBucket {
            date: day.format("%Y-%m-%d").to_string(),
            start,
            end: next.unwrap_or(to).min(to),
            sessions: 0,
            tokens: TokenTotals::default(),
            cost: 0.0,
        });
        day += Duration::days(1);
    }
    fill(&mut buckets, records, from, to);
    buckets
}

/// Bucket records into one entry per local hour, including empty hours, for a short range (the TUI's
/// "Past 24h"). Same timezone convention as [`daily`]: the window is floored to a local hour boundary and
/// every bucket covers one wall-clock hour, keyed `YYYY-MM-DD HH:00`, so the axis reads `14:00`. Days with a
/// DST change simply hold 23 or 25 buckets; the labels stay local.
pub fn hourly(records: &[UsageRecord], from: i64, to: i64, tz: chrono_tz::Tz) -> Vec<DayBucket> {
    use chrono::{Datelike, TimeZone, Timelike};
    const HOUR: i64 = 3_600_000;
    if from >= to {
        return vec![];
    }
    // Floor `from` to the start of its local hour; when the local hour does not exist (a DST jump), keep
    // the raw instant so the series still starts at `from`.
    let start = tz
        .timestamp_millis_opt(from)
        .single()
        .and_then(|d| d.with_minute(0)?.with_second(0)?.with_nanosecond(0))
        .and_then(|d| tz.from_local_datetime(&d.naive_local()).single())
        .map(|d| d.timestamp_millis())
        .unwrap_or(from);
    let mut buckets: Vec<DayBucket> = Vec::new();
    let mut at = start;
    while at < to {
        let end = (at + HOUR).min(to);
        let label = tz
            .timestamp_millis_opt(at)
            .single()
            .map(|d| format!("{:04}-{:02}-{:02} {:02}:00", d.year(), d.month(), d.day(), d.hour()))
            .unwrap_or_else(|| at.to_string());
        buckets.push(DayBucket { date: label, start: at, end, sessions: 0, tokens: TokenTotals::default(), cost: 0.0 });
        at += HOUR;
    }
    fill(&mut buckets, records, from, to);
    buckets
}

/// Sum `records` into contiguous, ordered `buckets` (a binary search on `start`); a record outside every
/// bucket is dropped. Shared by [`daily`] and [`hourly`] so both count sessions the same way.
fn fill(buckets: &mut [DayBucket], records: &[UsageRecord], from: i64, to: i64) {
    use std::collections::HashSet;
    let mut sessions: Vec<HashSet<&str>> = buckets.iter().map(|_| HashSet::new()).collect();
    for r in records {
        if r.time_created < from || r.time_created >= to {
            continue;
        }
        let i = buckets.partition_point(|b| b.start <= r.time_created);
        let Some(bucket) = i.checked_sub(1).and_then(|i| buckets.get_mut(i)) else { continue };
        if r.time_created >= bucket.end {
            continue;
        }
        bucket.tokens.add(&r.tokens);
        bucket.cost += r.cost;
        sessions[i - 1].insert(r.session_id.as_str());
    }
    for (b, ids) in buckets.iter_mut().zip(sessions) {
        b.sessions = ids.len() as u64;
    }
}

/// The tightest Console budget that still has money left, else the Go allowance with the least remaining.
/// Accepts the JSON shape returned by [`crate::usage_limits::get`], which is also what the TUI caches.
pub fn console_quota(info: &Value) -> Option<ProviderQuota> {
    let mut best: Option<(f64, f64, Option<f64>)> = None;
    if let Some(budgets) = info.get("budgets").and_then(Value::as_array) {
        for b in budgets {
            let (Some(limit), Some(spent)) = (b.get("limit").and_then(Value::as_f64), b.get("spent").and_then(Value::as_f64)) else {
                continue;
            };
            let remaining = (limit - spent).max(0.0);
            if best.is_none_or(|(r, _, _)| remaining < r) {
                best = Some((remaining, limit, b.get("resetsAt").and_then(Value::as_f64)));
            }
        }
    }
    if let Some((remaining, limit, resets_at)) = best {
        return Some(ProviderQuota {
            source: "opencode-console".into(),
            label: format!("${remaining:.2} left"),
            detail: Some(format!("of ${limit:.2} workspace budget")),
            remaining: Some(remaining),
            limit: Some(limit),
            resets_at,
        });
    }
    let go = info.get("go")?.as_object()?;
    let mut meters: Vec<(String, f64, Option<f64>)> = Vec::new();
    for name in ["rolling", "weekly", "monthly"] {
        if let Some(m) = go.get(name) {
            let percent = m.get("percent").and_then(Value::as_f64).unwrap_or(100.0);
            meters.push((name.into(), percent, m.get("resetsAt").and_then(Value::as_f64)));
        }
    }
    meters.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (name, percent, resets_at) = meters.into_iter().next()?;
    let left = (100.0 - percent).max(0.0);
    Some(ProviderQuota {
        source: "opencode-console-go".into(),
        label: format!("{left:.0}% left"),
        detail: Some(format!("Go {name} allowance")),
        remaining: Some(left),
        limit: Some(100.0),
        resets_at,
    })
}

// ---- database reads ---------------------------------------------------------------------------

const FORK_FILTER: &str = "(session.fork_session_id IS NULL OR message.time_created >= session.time_created)";

/// Assistant-message usage rows from `session_message`, plus the auxiliary
/// `session.usage.recorded` rows (compaction, title, generate) from the event
/// log — the same spend the session totals include, so a range total here can
/// reconcile with them. Auxiliary rows carry no provider/model (the event
/// does not record one), so they aggregate under an empty provider rather
/// than being misattributed to the session's current model. Optionally
/// limited to `time_created >= from`. Mirrors the message query behind
/// `experimental.session.stats` in `rally-backend::stats`.
pub fn query_records(db: &Database, from: Option<i64>, to: i64) -> anyhow::Result<Vec<UsageRecord>> {
    let sql = format!(
        "SELECT message.session_id, message.time_created,
                json_extract(message.data, '$.model.providerID'), json_extract(message.data, '$.model.id'),
                json_extract(message.data, '$.tokens.input'), json_extract(message.data, '$.tokens.output'),
                json_extract(message.data, '$.tokens.reasoning'), json_extract(message.data, '$.tokens.cache.read'),
                json_extract(message.data, '$.tokens.cache.write'), json_extract(message.data, '$.cost'),
                json_extract(message.data, '$.metadata.accountLabel')
         FROM session_message AS message JOIN session_v2 AS session ON session.id = message.session_id
         WHERE message.type = 'assistant' AND message.time_created < ? AND {FORK_FILTER}
           AND (? IS NULL OR message.time_created >= ?)
         UNION ALL
         SELECT event.aggregate_id, event.created,
                NULL, NULL,
                json_extract(event.data, '$.tokens.input'), json_extract(event.data, '$.tokens.output'),
                json_extract(event.data, '$.tokens.reasoning'), json_extract(event.data, '$.tokens.cache.read'),
                json_extract(event.data, '$.tokens.cache.write'), json_extract(event.data, '$.cost'),
                NULL
         FROM event JOIN session_v2 AS session ON session.id = event.aggregate_id
         WHERE event.type = 'session.usage.recorded.1' AND event.created < ?
           AND (session.fork_session_id IS NULL OR event.created >= session.time_created)
           AND (? IS NULL OR event.created >= ?)"
    );
    let from_sql = || from.map(Sql::Integer).unwrap_or(Sql::Null);
    let args: Vec<Sql> = vec![Sql::Integer(to), from_sql(), from_sql(), Sql::Integer(to), from_sql(), from_sql()];
    db.with(|c| {
        let mut s = c.prepare(&sql)?;
        s.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            let num = |i: usize| -> Option<f64> { r.get(i).ok() };
            let count = |i: usize| -> u64 {
                num(i).filter(|v| v.is_finite() && *v > 0.0).map(|v| v as u64).unwrap_or(0)
            };
            Ok(UsageRecord {
                session_id: r.get(0)?,
                time_created: r.get(1)?,
                provider_id: r.get::<_, Option<String>>(2)?.filter(|s| !s.is_empty()).unwrap_or_default(),
                model_id: r.get::<_, Option<String>>(3)?.filter(|s| !s.is_empty()).unwrap_or_default(),
                tokens: TokenTotals { input: count(4), output: count(5), reasoning: count(6), cache_read: count(7), cache_write: count(8) },
                cost: num(9).unwrap_or(0.0),
                // The credential that served the step, stamped on the message by `session.step.started`
                // (see `publisher::Publisher::start_assistant`). Rows recorded before that carry none.
                credential_label: r.get::<_, Option<String>>(10)?.filter(|s| !s.is_empty()),
            })
        })?
        .collect()
    })
}

/// Integrations that have at least one stored credential — the connected providers of the screen.
pub fn query_accounts(db: &Database) -> anyhow::Result<Vec<ProviderAccount>> {
    let rows: Vec<(String, String, Option<i64>)> = db.with(|c| {
        let mut s = c.prepare(
            "SELECT integration_id, label, active FROM credential
             WHERE integration_id IS NOT NULL AND integration_id != ''
             ORDER BY integration_id ASC, active DESC, time_created ASC, label ASC",
        )?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
    })?;
    let mut accounts: BTreeMap<String, ProviderAccount> = BTreeMap::new();
    for (id, label, active) in rows {
        let a = accounts.entry(id.clone()).or_insert_with(|| ProviderAccount {
            name: display_name(&id),
            provider_id: id,
            labels: Vec::new(),
            active_label: None,
        });
        if a.active_label.is_none() && active == Some(1) {
            a.active_label = Some(label.clone());
        }
        if !a.labels.contains(&label) {
            a.labels.push(label);
        }
    }
    Ok(accounts.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(id: &str, labels: &[&str]) -> ProviderAccount {
        ProviderAccount {
            provider_id: id.into(),
            name: display_name(id),
            labels: labels.iter().map(|s| s.to_string()).collect(),
            active_label: labels.first().map(|s| s.to_string()),
        }
    }

    fn rec(provider: &str, model: &str, session: &str, input: u64, output: u64, cost: f64) -> UsageRecord {
        UsageRecord {
            provider_id: provider.into(),
            model_id: model.into(),
            session_id: session.into(),
            tokens: TokenTotals { input, output, cache_read: 10, ..Default::default() },
            cost,
            ..Default::default()
        }
    }

    #[test]
    fn aggregates_two_providers_several_models_and_ordering() {
        let accounts = vec![account("opencode", &["Acme"]), account("anthropic", &["personal"])];
        let records = vec![
            rec("opencode", "sol", "s1", 100, 10, 2.0),
            rec("opencode", "sol", "s1", 200, 20, 3.0),
            rec("opencode", "opus", "s2", 50, 5, 1.0),
            rec("anthropic", "sonnet", "s3", 10, 1, 0.5),
        ];
        let report = aggregate(records, &accounts, &HashMap::new());
        assert_eq!(report.sessions, 3);
        assert!((report.cost - 6.5).abs() < 1e-12);
        assert_eq!(report.tokens.input, 360);
        assert_eq!(report.tokens.output, 36);
        assert_eq!(report.tokens.cache_read, 40);
        // Highest cost first.
        assert_eq!(report.providers.iter().map(|p| p.provider_id.as_str()).collect::<Vec<_>>(), ["opencode", "anthropic"]);
        let console = &report.providers[0];
        assert_eq!(console.sessions, 2);
        assert_eq!(console.requests, 3);
        assert_eq!(console.account_labels, ["Acme"]);
        assert_eq!(console.models.iter().map(|m| m.model_id.as_str()).collect::<Vec<_>>(), ["sol", "opus"]);
        assert_eq!(console.models[0].sessions, 1);
        assert_eq!(console.models[0].requests, 2);
        assert_eq!(console.models[0].tokens.input, 300);
        assert_eq!(console.models[0].credential_label.as_deref(), Some("Acme"));
        assert!((console.models[0].cost - 5.0).abs() < 1e-12);
    }

    #[test]
    fn a_connected_provider_with_no_recorded_usage_still_appears() {
        let accounts = vec![account("opencode", &["Acme"]), account("anthropic", &["personal"])];
        let report = aggregate(vec![rec("opencode", "sol", "s1", 1, 1, 0.25)], &accounts, &HashMap::new());
        assert_eq!(report.providers.len(), 2);
        let unused = report.providers.iter().find(|p| p.provider_id == "anthropic").unwrap();
        assert!(unused.connected);
        assert_eq!(unused.sessions, 0);
        assert_eq!(unused.requests, 0);
        assert_eq!(unused.tokens.total(), 0);
        assert!(unused.models.is_empty());
        assert_eq!(unused.account_labels, ["personal"]);
        // Providers seen in usage but with no credential are kept as well.
        let report = aggregate(vec![rec("groq", "llama", "s9", 5, 5, 0.01)], &[], &HashMap::new());
        assert_eq!(report.providers[0].provider_id, "groq");
        assert!(!report.providers[0].connected);
    }

    #[test]
    fn quotas_are_attached_only_to_the_provider_that_exposes_one() {
        let accounts = vec![account("opencode", &["Acme"]), account("openai", &["work"])];
        let quota = ProviderQuota {
            source: "opencode-console".into(),
            label: "$6.00 left".into(),
            detail: None,
            remaining: Some(6.0),
            limit: Some(50.0),
            resets_at: None,
        };
        let mut quotas = HashMap::new();
        quotas.insert("opencode".to_string(), quota.clone());
        let report = aggregate(vec![rec("openai", "gpt", "s1", 1, 1, 0.1)], &accounts, &quotas);
        let console = report.providers.iter().find(|p| p.provider_id == "opencode").unwrap();
        assert_eq!(console.quota, Some(quota));
        let openai = report.providers.iter().find(|p| p.provider_id == "openai").unwrap();
        assert_eq!(openai.quota, None);
    }

    #[test]
    fn filter_provider_recomputes_totals_and_keeps_the_series_shape() {
        let accounts = vec![account("opencode", &["Acme"]), account("anthropic", &["personal"])];
        let mut a = rec("opencode", "sol", "s1", 100, 10, 2.0);
        a.time_created = 1_000;
        let mut b = rec("anthropic", "sonnet", "s2", 50, 5, 0.5);
        b.time_created = 2_000;
        let report = aggregate(vec![a.clone(), b.clone()], &accounts, &HashMap::new());
        let buckets = vec![
            DayBucket { date: "2026-11-20".into(), start: 0, end: 1_500, sessions: 1, tokens: a.tokens, cost: a.cost },
            DayBucket { date: "2026-11-21".into(), start: 1_500, end: 3_000, sessions: 1, tokens: b.tokens, cost: b.cost },
        ];
        let records = vec![a, b];
        let (filtered, days) = filter_provider(&report, &buckets, &records, Some("opencode"));
        assert_eq!(filtered.providers.iter().map(|p| p.provider_id.as_str()).collect::<Vec<_>>(), ["opencode"]);
        assert_eq!(filtered.sessions, 1);
        assert_eq!(filtered.tokens.input, 100);
        assert_eq!(filtered.tokens.output, 10);
        assert!((filtered.cost - 2.0).abs() < 1e-12);
        assert_eq!(days.len(), 2, "the chart keeps its days");
        assert_eq!(days[0].tokens.input, 100);
        assert_eq!(days[1].tokens.total(), 0);
        assert_eq!(days[1].sessions, 0);
        assert_eq!(days[0].sessions, 1);
    }

    #[test]
    fn filter_provider_without_a_filter_returns_the_input_unchanged() {
        let report = aggregate(vec![rec("opencode", "sol", "s1", 100, 10, 2.0)], &[account("opencode", &["Acme"])], &HashMap::new());
        let buckets = vec![DayBucket { date: "2026-11-20".into(), start: 0, end: 1, sessions: 1, tokens: TokenTotals::default(), cost: 1.0 }];
        let (filtered, days) = filter_provider(&report, &buckets, &[], None);
        assert_eq!(filtered, report);
        assert_eq!(days, buckets);
    }

    #[test]
    fn an_unknown_provider_yields_an_empty_report_with_zero_totals() {
        let report = aggregate(vec![rec("opencode", "sol", "s1", 100, 10, 2.0)], &[account("opencode", &["Acme"])], &HashMap::new());
        let (filtered, days) = filter_provider(&report, &[], &[], Some("nope"));
        assert!(filtered.providers.is_empty());
        assert_eq!(filtered.sessions, 0);
        assert_eq!(filtered.tokens.total(), 0);
        assert_eq!(filtered.cost, 0.0);
        assert!(days.is_empty());
    }

    #[test]
    fn an_account_filter_drops_rows_that_belong_to_no_account() {
        let accounts = vec![account("opencode", &["Acme", "Work"])];
        let mut labelled = rec("opencode", "sol", "s1", 100, 10, 2.0);
        labelled.credential_label = Some("Acme".into());
        let unlabelled = rec("opencode", "sol", "s2", 7, 1, 0.1);
        let mut other = rec("opencode", "opus", "s3", 5, 1, 0.05);
        other.credential_label = Some("Work".into());
        let report = aggregate(vec![labelled.clone(), unlabelled.clone(), other.clone()], &accounts, &HashMap::new());
        let (filtered, _) = filter_usage(&report, &[], &[labelled, unlabelled, other], Some("opencode"), Some("Acme"));
        assert_eq!(filtered.sessions, 1);
        assert_eq!(filtered.tokens.input, 100);
        let models: Vec<_> = filtered.providers[0].models.iter().map(|m| m.model_id.as_str()).collect();
        assert_eq!(models, ["sol"], "only the Acme row survives");
        assert_eq!(filtered.providers[0].requests, 1);
    }

    #[test]
    fn a_recorded_label_wins_over_the_single_account_fallback() {
        let accounts = vec![account("opencode", &["Acme", "Work"])];
        let mut recorded = rec("opencode", "sol", "s1", 100, 10, 2.0);
        recorded.credential_label = Some("Work".into());
        let report = aggregate(vec![recorded], &accounts, &HashMap::new());
        let row = &report.providers[0].models[0];
        assert_eq!(row.credential_label.as_deref(), Some("Work"), "the stamped account is kept");
    }

    #[test]
    fn an_unstamped_record_still_falls_back_to_the_only_account() {
        // Rows written before the label was stamped: one account means the only possible answer.
        let accounts = vec![account("opencode", &["Acme"])];
        let report = aggregate(vec![rec("opencode", "sol", "s1", 100, 10, 2.0)], &accounts, &HashMap::new());
        assert_eq!(report.providers[0].models[0].credential_label.as_deref(), Some("Acme"));
    }

    #[test]
    fn an_unstamped_record_stays_unattributed_when_the_provider_has_several_accounts() {
        let accounts = vec![account("opencode", &["Acme", "Work"])];
        let report = aggregate(vec![rec("opencode", "sol", "s1", 100, 10, 2.0)], &accounts, &HashMap::new());
        assert_eq!(report.providers[0].models[0].credential_label, None);
    }

    #[test]
    fn query_records_reads_the_stamped_account_label() {
        let db = Database::memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global', '/', 0, 0, '[]');
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('ses_u', 'global', 's', '/u', '2.3.0', 0, 0);",
            )?;
            let data = json!({
                "time": {"created": 10, "completed": 11},
                "agent": "build",
                "model": {"id": "m", "providerID": "p"},
                "metadata": {"accountLabel": "work"},
                "content": [{"type": "text", "text": "hi"}],
                "tokens": {"input": 3, "output": 1},
                "cost": 0.5
            });
            c.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('msg_u', 'ses_u', 'assistant', 1, 10, 11, ?)",
                rusqlite::params![data.to_string()],
            )
        })
        .unwrap();
        let records = query_records(&db, None, i64::MAX).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].credential_label.as_deref(), Some("work"));
        assert_eq!(records[0].provider_id, "p");
        assert_eq!(records[0].model_id, "m");
    }

    #[test]
    fn cache_savings_where_only_counts_the_kept_records() {
        let mut kept = rec("opencode", "sol", "s1", 0, 0, 0.0);
        kept.tokens.cache_read = 1_000_000;
        let mut dropped = rec("anthropic", "sonnet", "s2", 0, 0, 0.0);
        dropped.tokens.cache_read = 1_000_000;
        let mut prices = HashMap::new();
        prices.insert("opencode/sol".to_string(), crate::usage::Cost { input: 3.0, cache_read: 0.3, ..Default::default() });
        prices.insert("anthropic/sonnet".to_string(), crate::usage::Cost { input: 5.0, cache_read: 0.5, ..Default::default() });
        let all = [kept, dropped];
        assert_eq!(cache_savings(&all, &prices), Some(2.7 + 4.5));
        assert_eq!(cache_savings_where(&all, &prices, |r| r.provider_id == "opencode"), Some(2.7));
    }

    #[test]
    fn daily_buckets_include_empty_days_and_use_the_given_timezone() {
        use chrono::TimeZone;
        let tz: chrono_tz::Tz = "UTC".parse().unwrap();
        let day0 = tz.with_ymd_and_hms(2026, 11, 20, 0, 0, 0).unwrap().timestamp_millis();
        let day = 86_400_000;
        let mut first = rec("opencode", "sol", "s1", 100, 10, 1.0);
        first.time_created = day0 + 1000;
        let mut last = rec("anthropic", "sonnet", "s2", 50, 5, 0.5);
        last.time_created = day0 + 2 * day + 1000;
        let buckets = daily(&[first, last], day0, day0 + 3 * day, tz);
        assert_eq!(buckets.iter().map(|b| b.date.as_str()).collect::<Vec<_>>(), ["2026-11-20", "2026-11-21", "2026-11-22"]);
        assert_eq!(buckets[1].tokens.total(), 0, "empty day stays in the series");
        assert_eq!(buckets[0].sessions, 1);
        assert_eq!(buckets[2].tokens.input, 50);
        assert!((buckets[2].cost - 0.5).abs() < 1e-12);
        assert_eq!(buckets[0].end, buckets[1].start);
    }

    #[test]
    fn hourly_buckets_cover_each_hour_contiguously_and_label_the_clock() {
        use chrono::TimeZone;
        let tz: chrono_tz::Tz = "UTC".parse().unwrap();
        let hour = 3_600_000;
        // 24 whole hours ending at 2026-11-23 12:00 UTC, floored to 11-22 12:00.
        let to = tz.with_ymd_and_hms(2026, 11, 23, 12, 0, 0).unwrap().timestamp_millis();
        let from = to - 24 * hour;
        let mut hit = rec("hms3", "deepseek-v4.1-flash-free", "s1", 100, 10, 0.0);
        hit.time_created = from + 3 * hour + 60_000;
        let mut later = rec("hms3", "deepseek-v4.1-flash-free", "s1", 50, 5, 0.0);
        later.time_created = from + 3 * hour + 120_000;
        let buckets = hourly(&[hit, later], from, to, tz);
        assert_eq!(buckets.len(), 24, "one bucket per hour of the window");
        assert_eq!(buckets.first().unwrap().date, "2026-11-22 12:00");
        assert_eq!(buckets[3].date, "2026-11-22 15:00", "labels read as a clock time");
        assert_eq!(buckets.last().unwrap().date, "2026-11-23 11:00");
        // Contiguous: every end is the next start, and the last end is the range end.
        for pair in buckets.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
        assert_eq!(buckets.last().unwrap().end, to);
        assert_eq!(buckets[3].tokens.input, 150, "both rows land in their local hour");
        assert_eq!(buckets[3].sessions, 1, "one session counted once");
        assert!(buckets[2].tokens.total() == 0 && buckets[4].tokens.total() == 0, "empty hours stay in the series");
        // A window shorter than a day is still cut at the hour, never at local midnight.
        assert!(hourly(&[], from, from, tz).is_empty());
    }

    #[test]
    fn hourly_buckets_use_the_local_clock_in_a_non_utc_timezone() {
        use chrono::TimeZone;
        let tz: chrono_tz::Tz = "Europe/Berlin".parse().unwrap();
        let hour = 3_600_000;
        let to = tz.with_ymd_and_hms(2026, 11, 23, 12, 0, 0).unwrap().timestamp_millis();
        let from = to - 6 * hour;
        let buckets = hourly(&[], from, to, tz);
        assert_eq!(buckets.len(), 6);
        assert_eq!(buckets[0].date, "2026-11-23 06:00", "local hour, not UTC");
        assert_eq!(buckets[5].date, "2026-11-23 11:00");
    }

    #[test]
    fn filter_provider_rebuckets_an_hourly_series_too() {
        let accounts = vec![account("hms1", &["Acme"]), account("hms3", &["personal"])];
        let mut a = rec("hms1", "deepseek-v4.1-flash-free", "s1", 100, 0, 0.0);
        a.time_created = 1_000;
        let mut b = rec("hms3", "deepseek-v4.1-flash-free", "s2", 50, 0, 0.0);
        b.time_created = 2_000;
        let report = aggregate(vec![a.clone(), b.clone()], &accounts, &HashMap::new());
        let buckets = vec![
            DayBucket { date: "2026-11-22 23:00".into(), start: 0, end: 1_500, sessions: 1, tokens: a.tokens, cost: a.cost },
            DayBucket { date: "2026-11-23 00:00".into(), start: 1_500, end: 3_000, sessions: 1, tokens: b.tokens, cost: b.cost },
        ];
        let (filtered, hours) = filter_usage(&report, &buckets, &[a, b], Some("hms1"), None);
        assert_eq!(filtered.tokens.input, 100);
        assert_eq!(hours.len(), 2, "an hourly series keeps its hours");
        assert_eq!(hours[0].tokens.input, 100);
        assert_eq!(hours[1].tokens.total(), 0);
        assert_eq!(hours[0].date, "2026-11-22 23:00");
    }

    #[test]
    fn cache_savings_uses_model_prices_and_is_unknown_when_unpriced() {
        let mut r = rec("opencode", "sol", "s1", 100, 10, 1.0);
        r.tokens.cache_read = 1_000_000;
        let mut prices = HashMap::new();
        prices.insert("opencode/sol".to_string(), crate::usage::Cost { input: 3.0, cache_read: 0.3, ..Default::default() });
        assert_eq!(cache_savings(&[r.clone()], &prices), Some(2.7));
        assert_eq!(cache_savings(&[r.clone()], &HashMap::new()), None);
        // Unknown cache price (-1 sentinel): unknown, not $4.00 of "savings"
        // on a $3.00 input price.
        prices.insert("opencode/sol".to_string(), crate::usage::Cost { input: 3.0, cache_read: -1.0, ..Default::default() });
        assert_eq!(cache_savings(&[r], &prices), None);
    }

    #[test]
    fn query_records_includes_auxiliary_usage_events() {
        let db = Database::memory().unwrap();
        let created: i64 = 1_767_348_000_000;
        let assistant = serde_json::json!({"model": {"id": "m", "providerID": "p"},
            "tokens": {"input": 100, "output": 10, "reasoning": 0, "cache": {"read": 0, "write": 0}}, "cost": 5.0});
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('proj', '/p', 0, 0, '[]');
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('ses_1', 'proj', 's', '/p', 'test', 0, 0);
                 INSERT INTO event_sequence (aggregate_id, seq) VALUES ('ses_1', 3);",
            )?;
            c.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('msg_1', 'ses_1', 'assistant', 1, ?1, ?1, ?2)",
                rusqlite::params![created, assistant.to_string()],
            )?;
            // Title + compaction spend: in the session totals, on no assistant message.
            for (seq, source, cost) in [(2, "title", 0.30), (3, "compaction", 0.70)] {
                let data = serde_json::json!({"sessionID": "ses_1", "source": source, "cost": cost,
                    "tokens": {"input": 10, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}}});
                c.execute(
                    "INSERT INTO event (id, aggregate_id, seq, created, type, data) VALUES (?1, 'ses_1', ?2, ?3, 'session.usage.recorded.1', ?4)",
                    rusqlite::params![format!("evt_{seq}"), seq, created, data.to_string()],
                )?;
            }
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
        let records = query_records(&db, Some(created - 1), created + 1).unwrap();
        assert_eq!(records.len(), 3);
        let total: f64 = records.iter().map(|r| r.cost).sum();
        assert!((total - 6.0).abs() < 1e-12, "steps $5 + title $0.30 + compaction $0.70, got {total}");
        assert_eq!(records.iter().filter(|r| r.provider_id.is_empty()).count(), 2);
        // Outside the window the auxiliary rows drop out with the steps.
        assert!(query_records(&db, Some(created + 1), created + 2).unwrap().is_empty());
    }

    #[test]
    fn console_quota_reads_budgets_and_go_meters() {
        let info: Value = serde_json::from_str(
            r#"{"workspace":{"id":"w"},"budgets":[{"id":"b","limit":50,"spent":44,"resetsAt":1793491200000.0}],"go":{"rolling":{"percent":80,"resetsAt":1.0},"weekly":{"percent":60,"resetsAt":2.0}}}"#,
        )
        .unwrap();
        let q = console_quota(&info).unwrap();
        assert_eq!(q.label, "$6.00 left");
        assert_eq!(q.remaining, Some(6.0));
        assert_eq!(q.resets_at, Some(1_793_491_200_000.0));
        let mut no_budget = info.clone();
        no_budget.as_object_mut().unwrap().remove("budgets");
        let q = console_quota(&no_budget).unwrap();
        assert_eq!(q.label, "40% left");
        assert_eq!(q.detail.as_deref(), Some("Go weekly allowance"));
    }
}
