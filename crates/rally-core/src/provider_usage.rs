//! Recorded usage of every connected provider (`rally usage` and the TUI's `/usage` screen).
//!
//! Usage is always computed locally from rally's own SQLite store: each assistant message carries the
//! provider/model it used, the credential label that served it, its tokens and its cost. Auxiliary
//! requests (compaction, warming/generate, title) are read from the projector's ledger and attributed
//! to the provider/model their writer recorded; spend with no attribution stays in an explicit
//! [`UNATTRIBUTED_PROVIDER`] bucket. Nothing here needs a network connection. Live quotas are a
//! separate, best-effort addition through [`QuotaSource`]: a provider either really exposes one
//! (OpenCode Console, through [`crate::usage_limits`]) or reports nothing — no quota API is invented
//! or scraped.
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
///
/// Serialized under camelCase names (`cacheRead`, `cacheWrite`): consumers that read the
/// `rally usage --json` document directly must use those keys, not the Rust field names.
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

/// The provider id of spend that cannot be attributed to a real provider: auxiliary requests
/// recorded before attribution existed, or whose writer did not know the model. It is a bucket, not
/// a provider, and nothing is ever silently assigned to a real provider instead.
pub const UNATTRIBUTED_PROVIDER: &str = "unattributed";

/// One source bucket of recorded spend (`primary`, `compaction`, `precompute`, `generate`, `title`,
/// `unattributed`, or any other source string a writer used).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceTotals {
    pub source: String,
    pub requests: u64,
    pub tokens: TokenTotals,
    pub cost: f64,
}

/// Everything the usage surfaces read: the per-request rows and their source buckets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageData {
    pub records: Vec<UsageRecord>,
    pub sources: Vec<SourceTotals>,
    pub cache: CacheReport,
}

/// The cache fields of one group (a request, a session, a provider, a model or a day) with the
/// hit ratio derived from them.
///
/// `hit_ratio` is `cache_read / (cache_read + non_cached_input)`. It is absent - never zero -
/// when no cache token was reported at all, so a provider without cache fields shows nothing; a
/// reported miss (a cache write with no read) is a real `0.0`. A zero denominator (nothing to
/// divide by) is absent too. `estimated_savings` is absent when prices are unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheTotals {
    pub read: u64,
    pub write: u64,
    pub uncached_input: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_savings: Option<f64>,
}

impl CacheTotals {
    /// Whether any cache token was reported: the ratio is only meaningful then.
    pub fn reported(&self) -> bool {
        self.read > 0 || self.write > 0
    }
}

/// One keyed [`CacheTotals`] entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheGroup {
    pub key: String,
    pub cache: CacheTotals,
}

/// Cache accounting of one usage read: the whole set and its groups by session, provider, model
/// and day. Only groups that reported a cache token are listed; days with no activity between the
/// first and last day stay in the series with no ratio, mirroring [`daily`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheReport {
    pub overall: CacheTotals,
    pub by_session: Vec<CacheGroup>,
    pub by_provider: Vec<CacheGroup>,
    pub by_model: Vec<CacheGroup>,
    pub by_day: Vec<CacheGroup>,
}

impl CacheReport {
    /// Whether any cache token was reported at all.
    pub fn reported(&self) -> bool {
        self.overall.reported()
    }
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
        // Time 0 is the explicit "unknown" of a lifetime remainder: totals only, no day.
        if r.time_created <= 0 || r.time_created < from || r.time_created >= to {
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

/// Usage rows from `session_message` (assistant steps) plus the auxiliary requests the projector
/// persisted, optionally limited to `time_created >= from`. Mirrors the message query behind
/// `experimental.session.stats` in `rally-backend::stats`.
pub fn query_records(db: &Database, from: Option<i64>, to: i64) -> anyhow::Result<Vec<UsageRecord>> {
    Ok(query_usage(db, from, to)?.records)
}

/// The records plus their source buckets: assistant steps (`primary`) and every auxiliary
/// `UsageRecorded` request (`compaction`, `precompute`, `generate`, `title`, …). Spend that cannot
/// be attributed stays in the explicit [`UNATTRIBUTED_PROVIDER`] bucket.
pub fn query_usage(db: &Database, from: Option<i64>, to: i64) -> anyhow::Result<UsageData> {
    query_usage_filtered(db, from, to, None)
}

/// [`query_usage`] narrowed to one provider (case-insensitive; `unattributed` is a valid value).
/// Both the records and the source buckets are filtered by the same rule, so they cannot disagree.
pub fn query_usage_filtered(db: &Database, from: Option<i64>, to: i64, provider: Option<&str>) -> anyhow::Result<UsageData> {
    let keep = |id: &str| provider.is_none_or(|p| id.eq_ignore_ascii_case(p));
    let mut primary = query_primary(db, from, to)?;
    primary.retain(|r| keep(&r.provider_id));
    let mut auxiliary = query_auxiliary(db, from, to)?;
    auxiliary.retain(|(r, _)| keep(&r.provider_id));
    let mut records = primary.clone();
    records.extend(auxiliary.iter().map(|(r, _)| r.clone()));
    // Auxiliary spend recorded before the ledger existed has no row of its own. Its only trace is
    // the difference between a session's lifetime totals and the rows attributable to it, which a
    // range read cannot split. All-time reads report it as an explicit unattributed bucket.
    let mut remainder = if from.is_none() { query_unattributed(db, &records)? } else { Vec::new() };
    remainder.retain(|r| keep(&r.provider_id));
    records.extend(remainder.iter().cloned());
    records.sort_by(|a, b| {
        a.time_created
            .cmp(&b.time_created)
            .then_with(|| a.provider_id.cmp(&b.provider_id))
            .then_with(|| a.model_id.cmp(&b.model_id))
    });

    let mut sources: BTreeMap<String, SourceTotals> = BTreeMap::new();
    for r in &primary {
        add_source(&mut sources, "primary", r);
    }
    for (r, source) in &auxiliary {
        add_source(&mut sources, source, r);
    }
    for r in &remainder {
        add_source(&mut sources, UNATTRIBUTED_PROVIDER, r);
    }
    let mut sources: Vec<SourceTotals> = sources.into_values().collect();
    sources.sort_by(|a, b| source_rank(&a.source).cmp(&source_rank(&b.source)).then_with(|| a.source.cmp(&b.source)));
    let cache = cache_report(&records, None);
    Ok(UsageData { records, sources, cache })
}

/// The cache accounting of `records`: raw read/write/uncached input plus the hit ratio, grouped by
/// session, provider, model and (UTC) day.
///
/// `prices` is keyed `provider/model`. When it is given, a group's estimated savings are the cache
/// read priced at `input - cache_read`; a group that reads cache for a model with no price gets no
/// savings (absent, never zero). The CLI has no catalog prices and passes `None`; the TUI has them.
pub fn cache_report(records: &[UsageRecord], prices: Option<&HashMap<String, crate::usage::Cost>>) -> CacheReport {
    let overall = cache_totals(records.iter(), prices);
    let mut days = cache_groups(records.iter().filter(|r| r.time_created > 0), |r| utc_date(r.time_created), prices);
    if overall.reported() {
        expand_empty_days(&mut days);
    } else {
        days.clear();
    }
    CacheReport {
        overall,
        by_session: reported_groups(cache_groups(records.iter(), |r| r.session_id.clone(), prices)),
        by_provider: reported_groups(cache_groups(records.iter(), |r| r.provider_id.clone(), prices)),
        by_model: reported_groups(cache_groups(records.iter(), |r| format!("{}/{}", r.provider_id, r.model_id), prices)),
        by_day: days.into_iter().map(|(key, cache)| CacheGroup { key, cache }).collect(),
    }
}

fn cache_groups<'a>(
    rows: impl Iterator<Item = &'a UsageRecord>,
    key: impl Fn(&UsageRecord) -> String,
    prices: Option<&HashMap<String, crate::usage::Cost>>,
) -> BTreeMap<String, CacheTotals> {
    let mut groups: BTreeMap<String, Vec<&UsageRecord>> = BTreeMap::new();
    for r in rows {
        groups.entry(key(r)).or_default().push(r);
    }
    groups.into_iter().map(|(key, rows)| (key, cache_totals(rows.into_iter(), prices))).collect()
}

fn reported_groups(groups: BTreeMap<String, CacheTotals>) -> Vec<CacheGroup> {
    groups.into_iter().filter(|(_, cache)| cache.reported()).map(|(key, cache)| CacheGroup { key, cache }).collect()
}

/// One group's totals. The ratio comes from [`crate::usage::cache_hit_ratio`], so a group with no
/// cache token has none; savings are only summed when every cache-reading model is priced.
fn cache_totals<'a>(rows: impl Iterator<Item = &'a UsageRecord>, prices: Option<&HashMap<String, crate::usage::Cost>>) -> CacheTotals {
    let mut out = CacheTotals::default();
    let mut savings = prices.map(|_| 0.0f64);
    for r in rows {
        // A row that reported no cache token contributes nothing: its input is not part of the
        // cache denominator, and a provider without cache fields must not read as a miss.
        if r.tokens.cache_read == 0 && r.tokens.cache_write == 0 {
            continue;
        }
        out.read += r.tokens.cache_read;
        out.write += r.tokens.cache_write;
        out.uncached_input += r.tokens.input;
        if r.tokens.cache_read == 0 {
            continue;
        }
        match (savings.as_mut(), prices.and_then(|p| p.get(&format!("{}/{}", r.provider_id, r.model_id)))) {
            (Some(total), Some(price)) => *total += r.tokens.cache_read as f64 * (price.input - price.cache_read).max(0.0) / 1_000_000.0,
            _ => savings = None,
        }
    }
    out.hit_ratio = crate::usage::cache_hit_ratio(out.read, out.write, out.uncached_input);
    out.estimated_savings = savings;
    out
}

/// `YYYY-MM-DD` of a timestamp in UTC. The usage JSON has no timezone input, so its day groups
/// are UTC; the chart's own buckets keep the caller's zone.
fn utc_date(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Utc.timestamp_millis_opt(ms).single().map(|t| t.date_naive().format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// Every day between the first and the last key, missing ones with no ratio (like [`daily`]).
fn expand_empty_days(days: &mut BTreeMap<String, CacheTotals>) {
    use chrono::NaiveDate;
    let first = days.keys().next().and_then(|k| NaiveDate::parse_from_str(k, "%Y-%m-%d").ok());
    let last = days.keys().next_back().and_then(|k| NaiveDate::parse_from_str(k, "%Y-%m-%d").ok());
    let (Some(first), Some(last)) = (first, last) else { return };
    let mut day = first;
    loop {
        days.entry(day.format("%Y-%m-%d").to_string()).or_default();
        if day >= last {
            break;
        }
        let Some(next) = day.succ_opt() else { break };
        day = next;
    }
}

fn add_source(sources: &mut BTreeMap<String, SourceTotals>, source: &str, r: &UsageRecord) {
    let e = sources.entry(source.to_string()).or_insert_with(|| SourceTotals { source: source.to_string(), ..Default::default() });
    e.requests += 1;
    e.tokens.add(&r.tokens);
    e.cost += r.cost;
}

/// Display order of the source buckets; unknown sources sort together before `unattributed`.
fn source_rank(source: &str) -> (u8, &str) {
    match source {
        "primary" => (0, source),
        "compaction" => (1, source),
        "precompute" => (2, source),
        "generate" => (3, source),
        "title" => (4, source),
        UNATTRIBUTED_PROVIDER => (8, source),
        _ => (5, source),
    }
}

fn query_primary(db: &Database, from: Option<i64>, to: i64) -> anyhow::Result<Vec<UsageRecord>> {
    let sql = format!(
        "SELECT message.session_id, message.time_created,
                json_extract(message.data, '$.model.providerID'), json_extract(message.data, '$.model.id'),
                json_extract(message.data, '$.tokens.input'), json_extract(message.data, '$.tokens.output'),
                json_extract(message.data, '$.tokens.reasoning'), json_extract(message.data, '$.tokens.cache.read'),
                json_extract(message.data, '$.tokens.cache.write'), json_extract(message.data, '$.cost'),
                json_extract(message.data, '$.metadata.accountLabel')
         FROM session_message AS message JOIN session_v2 AS session ON session.id = message.session_id
         WHERE message.type = 'assistant' AND message.time_created < ? AND {FORK_FILTER}
           AND (? IS NULL OR message.time_created >= ?)"
    );
    let args: Vec<Sql> = vec![Sql::Integer(to), from.map(Sql::Integer).unwrap_or(Sql::Null), from.map(Sql::Integer).unwrap_or(Sql::Null)];
    db.with(|c| {
        let mut s = c.prepare(&sql)?;
        s.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            let num = |i: usize| -> Option<f64> { r.get(i).ok() };
            let count = |i: usize| {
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

/// Auxiliary `UsageRecorded` rows, persisted by the projector as `kv` entries under
/// [`rally_storage::projector::AUX_USAGE_PREFIX`], paired with their source. A row with no recorded
/// provider is returned under [`UNATTRIBUTED_PROVIDER`], never under a guessed one.
fn query_auxiliary(db: &Database, from: Option<i64>, to: i64) -> anyhow::Result<Vec<(UsageRecord, String)>> {
    let prefix = rally_storage::projector::AUX_USAGE_PREFIX;
    let end = format!("{prefix}\u{10FFFF}");
    let rows: Vec<String> = db.with(|c| {
        let mut s = c.prepare(
            "SELECT value FROM kv WHERE key >= ?1 AND key < ?2
               AND json_extract(value, '$.created') < ?3
               AND (?4 IS NULL OR json_extract(value, '$.created') >= ?4)",
        )?;
        s.query_map(rusqlite::params![prefix, end, to, from], |r| r.get(0))?.collect()
    })?;
    let mut out = Vec::new();
    for raw in rows {
        let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
        // A row without a time, a cost or tokens is malformed: skip it rather than report zeros.
        let Some(created) = v.get("created").and_then(Value::as_i64) else { continue };
        let Some(cost) = v.get("cost").and_then(Value::as_f64) else { continue };
        let Some(tokens) = v.get("tokens") else { continue };
        // Every component must be present: a malformed row is skipped, never reported as zero
        // usage. Its spend still shows up in the all-time unattributed remainder below.
        let n = |ptr: &str| tokens.pointer(ptr).and_then(Value::as_u64);
        let (Some(input), Some(output), Some(reasoning), Some(cache_read), Some(cache_write)) =
            (n("/input"), n("/output"), n("/reasoning"), n("/cache/read"), n("/cache/write"))
        else {
            tracing::debug!(key = %v.get("sessionID").and_then(|s| s.as_str()).unwrap_or(""), "skipping malformed auxiliary usage row");
            continue;
        };
        let provider = v.get("providerID").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(UNATTRIBUTED_PROVIDER);
        out.push((
            UsageRecord {
                provider_id: provider.to_string(),
                model_id: v.get("modelID").and_then(Value::as_str).unwrap_or_default().to_string(),
                session_id: v.get("sessionID").and_then(Value::as_str).unwrap_or_default().to_string(),
                time_created: created,
                credential_label: v.get("accountLabel").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
                tokens: TokenTotals {
                    input,
                    output,
                    reasoning,
                    cache_read,
                    cache_write,
                },
                cost,
            },
            v.get("source").and_then(Value::as_str).unwrap_or("unknown").to_string(),
        ));
    }
    Ok(out)
}

/// Spend in `session_v2` totals that no attributable row explains: the historical auxiliary spend,
/// reported as [`UNATTRIBUTED_PROVIDER`]. Only valid for an all-time read (no `from`), because a
/// session total is a lifetime figure. Per-field negatives (a session whose rows exceed its total)
/// are clamped and contribute nothing.
fn query_unattributed(db: &Database, known: &[UsageRecord]) -> anyhow::Result<Vec<UsageRecord>> {
    let mut seen: HashMap<&str, (TokenTotals, f64)> = HashMap::new();
    for r in known {
        let e = seen.entry(r.session_id.as_str()).or_default();
        e.0.add(&r.tokens);
        e.1 += r.cost;
    }
    #[allow(clippy::type_complexity)]
    let totals: Vec<(String, f64, i64, i64, i64, i64, i64)> = db.with(|c| {
        let mut s = c.prepare(
            "SELECT id, cost, tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, tokens_cache_write FROM session_v2",
        )?;
        s.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        })?
        .collect()
    })?;
    let mut out = Vec::new();
    for (id, cost, input, output, reasoning, cache_read, cache_write) in totals {
        let (spent_tokens, spent_cost) = seen.get(id.as_str()).copied().unwrap_or_default();
        let total = TokenTotals {
            input: input.max(0) as u64,
            output: output.max(0) as u64,
            reasoning: reasoning.max(0) as u64,
            cache_read: cache_read.max(0) as u64,
            cache_write: cache_write.max(0) as u64,
        };
        let left = TokenTotals {
            input: total.input.saturating_sub(spent_tokens.input),
            output: total.output.saturating_sub(spent_tokens.output),
            reasoning: total.reasoning.saturating_sub(spent_tokens.reasoning),
            cache_read: total.cache_read.saturating_sub(spent_tokens.cache_read),
            cache_write: total.cache_write.saturating_sub(spent_tokens.cache_write),
        };
        let cost = (cost - spent_cost).max(0.0);
        if cost > 1e-12 || left.total() > 0 {
            out.push(UsageRecord {
                provider_id: UNATTRIBUTED_PROVIDER.into(),
                model_id: String::new(),
                session_id: id,
                // An explicit unknown time: a lifetime remainder cannot be placed on a day, so it
                // stays in the totals and out of every time bucket.
                time_created: 0,
                credential_label: None,
                tokens: left,
                cost,
            });
        }
    }
    Ok(out)
}

/// One model's measured record on one task kind, aggregated from rally's own rows.
///
/// This is the phase-one (logging only) outcome ledger of H-AO4: it reads what rally already
/// stores and changes no selection. Task kind is the agent that produced the work
/// (`assistant.agent`) - the only per-task label stored today. `attempts` sums the retry numbers
/// recorded on the rows (`1` when none was), `duration_ms` sums the wall time of completed rows,
/// and `reviewer_defects` counts the findings of the latest review of team tasks owned by the same
/// sessions. A field the store does not carry stays zero and is listed as a limit in the module
/// docs rather than estimated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOutcome {
    pub task_kind: String,
    pub provider_id: String,
    pub model_id: String,
    pub requests: u64,
    pub successes: u64,
    pub attempts: u64,
    pub tokens: TokenTotals,
    pub cost: f64,
    pub duration_ms: u64,
    pub reviewer_defects: u64,
}

impl ModelOutcome {
    /// Successful requests over all requests. Zero requests cannot occur in a group, but a
    /// hand-built value returns 0 rather than dividing by zero.
    pub fn success_rate(&self) -> f64 {
        if self.requests == 0 { 0.0 } else { self.successes as f64 / self.requests as f64 }
    }

    /// Processed tokens per successful request, when anything succeeded: the efficiency number a
    /// later policy would minimise.
    pub fn tokens_per_success(&self) -> Option<f64> {
        let total = self.tokens.total();
        (self.successes > 0).then(|| total as f64 / self.successes as f64)
    }
}

/// Read per-model outcomes by task kind from rally's own store: assistant rows for success,
/// attempts, tokens, cost and duration, plus team board rows for reviewer findings.
///
/// No row is invented: a model with no assistant message has no entry, an agent field that is
/// absent reads as `unknown`, and a session without a team task has zero reviewer defects.
pub fn query_model_outcomes(db: &Database, from: Option<i64>, to: i64) -> anyhow::Result<Vec<ModelOutcome>> {
    let defects = reviewer_defects_by_session(db)?;
    let rows: Vec<(String, String)> = db.with(|c| {
        let mut s = c.prepare(
            "SELECT session_id, data FROM session_message
             WHERE type = 'assistant' AND time_created < ?1 AND (?2 IS NULL OR time_created >= ?2)
             ORDER BY time_created, seq",
        )?;
        s.query_map(rusqlite::params![to, from], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()
    })?;
    let mut groups: BTreeMap<(String, String, String), ModelOutcome> = BTreeMap::new();
    // Requests each session ran per model group, so its findings land on the model that did most
    // of its work - not on every model it ever touched, and not once per request.
    let mut served: HashMap<String, BTreeMap<(String, String, String), u64>> = HashMap::new();
    for (session, raw) in rows {
        let Ok(value) = serde_json::from_str::<Value>(&raw) else { continue };
        let task_kind = value.get("agent").and_then(Value::as_str).unwrap_or("unknown").to_string();
        let provider_id = value.pointer("/model/providerID").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(UNATTRIBUTED_PROVIDER).to_string();
        let model_id = value.pointer("/model/id").and_then(Value::as_str).unwrap_or_default().to_string();
        let entry = groups.entry((task_kind.clone(), provider_id.clone(), model_id.clone())).or_insert_with(|| ModelOutcome {
            task_kind,
            provider_id,
            model_id,
            requests: 0,
            successes: 0,
            attempts: 0,
            tokens: TokenTotals::default(),
            cost: 0.0,
            duration_ms: 0,
            reviewer_defects: 0,
        });
        entry.requests += 1;
        // An absent error is a success; a null one is the same field, empty.
        if value.get("error").is_none_or(Value::is_null) {
            entry.successes += 1;
        }
        entry.attempts += value.pointer("/retry/attempt").and_then(Value::as_u64).unwrap_or(1).max(1);
        entry.tokens.add(&token_totals(&value["tokens"]));
        entry.cost += value.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
        if let (Some(created), Some(completed)) = (
            value.pointer("/time/created").and_then(Value::as_u64),
            value.pointer("/time/completed").and_then(Value::as_u64),
        ) {
            entry.duration_ms += completed.saturating_sub(created);
        }
        *served.entry(session).or_default().entry((entry.task_kind.clone(), entry.provider_id.clone(), entry.model_id.clone())).or_default() += 1;
    }
    for (session, findings) in defects {
        let Some(models) = served.get(&session) else { continue };
        let Some((key, _)) = models.iter().max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0))) else { continue };
        if let Some(group) = groups.get_mut(key) {
            group.reviewer_defects += findings;
        }
    }
    Ok(groups.into_values().collect())
}

/// The token fields of a stored message, read as the store wrote them (missing = zero here,
/// because this is a sum over durable rows, not a provenance record).
fn token_totals(value: &Value) -> TokenTotals {
    let n = |ptr: &str| value.pointer(ptr).and_then(Value::as_u64).unwrap_or(0);
    TokenTotals {
        input: n("/input"),
        output: n("/output"),
        reasoning: n("/reasoning"),
        cache_read: n("/cache/read"),
        cache_write: n("/cache/write"),
    }
}

/// Open review findings per owning session: the latest review of every team task, joined by
/// `ownerSession`. Findings are only ever written with status `open` (a new review round replaces
/// the row), so every stored finding counts once.
fn reviewer_defects_by_session(db: &Database) -> anyhow::Result<HashMap<String, u64>> {
    let mut out: HashMap<String, u64> = HashMap::new();
    for (key, value) in db.kv_scan_all("team:", 200, 2_000)? {
        let Some(rest) = key.strip_prefix("team:") else { continue };
        let Some((_, suffix)) = rest.split_once(':') else { continue };
        if !suffix.starts_with("task:") {
            continue;
        }
        let Some(owner) = value.get("ownerSession").and_then(Value::as_str) else { continue };
        let findings = value
            .get("review")
            .and_then(|review| review.get("findings"))
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0) as u64;
        if findings > 0 {
            *out.entry(owner.to_string()).or_insert(0) += findings;
        }
    }
    Ok(out)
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

    /// HO-38: every `UsageRecorded` request is persisted with its attribution, so the provider
    /// rows (primary + auxiliary + unattributed) sum back to the session's own totals.
    #[test]
    fn auxiliary_usage_reconciles_with_session_totals() {
        use rally_schema::event::SessionEvent;
        use rally_schema::types::{CacheUsage, TokenUsage};
        use rally_storage::projector::{AUX_USAGE_PREFIX, Committing};

        let db = Database::memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global', '/', 0, 0, '[]');
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('ses_r', 'global', 's', '/r', '2.3.0', 0, 0);",
            )
        })
        .unwrap();
        // A primary step: projected through the real event path, so the assistant row and the
        // session totals are exactly what a live step writes (StepStarted creates the message and
        // stamps the envelope's account label; StepEnded adds the usage).
        let model = rally_schema::types::ModelRef { id: "m".into(), provider_id: "p".into(), variant: None };
        let started = SessionEvent::StepStarted {
            session_id: "ses_r".into(),
            assistant_message_id: "msg_r".into(),
            agent: "build".into(),
            model: model.clone(),
            snapshot: None,
            started: 10,
        };
        let mut metadata = serde_json::Map::new();
        metadata.insert("accountLabel".into(), Value::String("work".into()));
        db.commit_session_event(Committing { id: "evt_start", created: 10, metadata: Some(&metadata), event: &started, media: false, part_rows: false })
            .unwrap();
        let ended = SessionEvent::StepEnded {
            session_id: "ses_r".into(),
            assistant_message_id: "msg_r".into(),
            finish: rally_schema::types::FinishReason::Stop,
            raw_finish: None,
            native: None,
            cost: 0.5,
            tokens: TokenUsage { input: 100, output: 10, reasoning: 2, cache: CacheUsage { read: 5, write: 1 } },
            snapshot: None,
            files: None,
        };
        db.commit_session_event(Committing { id: "evt_end", created: 11, metadata: None, event: &ended, media: false, part_rows: false })
            .unwrap();
        // Two auxiliary requests: one attributed, one written before attribution existed.
        let attributed = SessionEvent::UsageRecorded {
            session_id: "ses_r".into(),
            source: "compaction".into(),
            cost: 0.25,
            tokens: TokenUsage { input: 20, output: 3, reasoning: 1, cache: CacheUsage { read: 2, write: 0 } },
            provider_id: Some("p".into()),
            model_id: Some("m".into()),
            credential_label: None,
        };
        let historical = SessionEvent::UsageRecorded {
            session_id: "ses_r".into(),
            source: "title".into(),
            cost: 0.05,
            tokens: TokenUsage { input: 4, ..Default::default() },
            provider_id: None,
            model_id: None,
            credential_label: None,
        };
        for (id, created, event) in [("evt_1", 20u64, &attributed), ("evt_2", 30u64, &historical)] {
            db.commit_session_event(Committing { id, created, metadata: None, event, media: false, part_rows: false }).unwrap();
        }

        let data = query_usage(&db, None, i64::MAX).unwrap();
        let mut summed = TokenTotals::default();
        let mut cost = 0.0;
        for r in &data.records {
            summed.add(&r.tokens);
            cost += r.cost;
        }
        assert!((cost - 0.8).abs() < 1e-12, "{cost}");
        assert_eq!(summed.input, 124);
        assert_eq!(summed.output, 13);
        assert_eq!(summed.reasoning, 3);
        assert_eq!(summed.cache_read, 7);
        assert_eq!(summed.cache_write, 1);
        // The attributed row carries its provider; the historical one is explicit, never guessed.
        assert!(data.records.iter().any(|r| r.provider_id == "p" && (r.cost - 0.25).abs() < 1e-12));
        assert!(data.records.iter().any(|r| r.provider_id == UNATTRIBUTED_PROVIDER && (r.cost - 0.05).abs() < 1e-12));

        // The acceptance criterion: session totals equal the summed provider rows, auxiliary included.
        let (session_cost, session_tokens) = db.session_usage("ses_r").unwrap().unwrap();
        assert!((session_cost - cost).abs() < 1e-12);
        assert_eq!(session_tokens.input, summed.input);
        assert_eq!(session_tokens.output, summed.output);
        assert_eq!(session_tokens.reasoning, summed.reasoning);
        assert_eq!(session_tokens.cache.read, summed.cache_read);
        assert_eq!(session_tokens.cache.write, summed.cache_write);

        // Each source bucket appears once, and each request is in exactly one ledger row.
        assert_eq!(data.sources.iter().map(|s| s.source.as_str()).collect::<Vec<_>>(), ["primary", "compaction", "title"]);
        let ledger = db.kv_scan_all(AUX_USAGE_PREFIX, 100, 100).unwrap();
        assert_eq!(ledger.len(), 2);
        // One row per request: the primary step message plus the two auxiliary events, no duplicates.
        assert_eq!(data.records.len(), 3, "{:?}", data.records);
        let unique: std::collections::HashSet<String> = ledger.into_iter().map(|(k, _)| k).collect();
        assert_eq!(unique.len(), 2);

        // Spend with no ledger row at all (a total written before HO-38 existed) is the only thing
        // the unattributed bucket can hold, and only an all-time read can report it.
        db.with(|c| c.execute("UPDATE session_v2 SET cost = cost + 0.4, tokens_input = tokens_input + 7 WHERE id = 'ses_r'", [])).unwrap();
        let data = query_usage(&db, None, i64::MAX).unwrap();
        assert!(data.sources.iter().any(|s| s.source == UNATTRIBUTED_PROVIDER && (s.cost - 0.4).abs() < 1e-12));
        assert!(data.records.iter().any(|r| r.provider_id == UNATTRIBUTED_PROVIDER && (r.cost - 0.4).abs() < 1e-12));
        // The lifetime remainder has no time, so a historical spend cannot chart on today's day.
        let remainder = data
            .records
            .iter()
            .find(|r| r.provider_id == UNATTRIBUTED_PROVIDER && (r.cost - 0.4).abs() < 1e-12)
            .unwrap();
        assert_eq!(remainder.time_created, 0);
        let mut summed = TokenTotals::default();
        let mut cost = 0.0;
        for r in &data.records {
            summed.add(&r.tokens);
            cost += r.cost;
        }
        let (session_cost, _) = db.session_usage("ses_r").unwrap().unwrap();
        assert!((session_cost - cost).abs() < 1e-12, "the remainder keeps the totals reconciled");
        // A ranged read cannot split a lifetime remainder, so it does not invent one.
        let ranged = query_usage(&db, Some(0), i64::MAX).unwrap();
        assert!(!ranged.sources.iter().any(|s| s.source == UNATTRIBUTED_PROVIDER));
    }

    #[test]
    fn query_records_reads_the_stamped_account_label() {        let db = Database::memory().unwrap();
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

    /// The token fields of `rally usage --json` are the `TokenTotals` wire names (`cacheRead`,
    /// `cacheWrite`). A consumer that looks for the Rust field name `cache_read` reads a silent
    /// zero, which is exactly how the Phase 0 pilot's cache-read delta was misreported.
    #[test]
    fn usage_report_token_fields_are_camel_case_on_the_wire() {
        let tokens = TokenTotals { input: 1, output: 2, reasoning: 3, cache_read: 4, cache_write: 5 };
        let value = serde_json::to_value(tokens).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"input": 1, "output": 2, "reasoning": 3, "cacheRead": 4, "cacheWrite": 5})
        );
        // The struct accepts exactly what it writes.
        assert_eq!(serde_json::from_value::<TokenTotals>(value).unwrap(), tokens);
    }

    /// HO-10: the cache report aggregates per session, provider, model and day; a provider that
    /// reported no cache fields has no entry, and empty days keep their place without a ratio.
    #[test]
    fn cache_report_aggregates_and_keeps_absence() {
        let mut hit = rec("p", "m", "s1", 100, 0, 0.0);
        hit.time_created = 1_000;
        hit.tokens.cache_read = 300;
        let mut miss = rec("p", "m", "s1", 50, 0, 0.0);
        miss.time_created = 4 * 86_400_000;
        miss.tokens.cache_read = 0;
        miss.tokens.cache_write = 20;
        let mut nocache = rec("q", "n", "s2", 500, 0, 0.0);
        nocache.time_created = 1_000;
        nocache.tokens.cache_read = 0;

        let report = cache_report(&[hit, miss, nocache], None);
        // Only the cache-reporting rows are in the denominator: 300 / (300 + 150).
        assert_eq!(report.overall.read, 300);
        assert_eq!(report.overall.write, 20);
        assert_eq!(report.overall.uncached_input, 150);
        assert!((report.overall.hit_ratio.unwrap() - 300.0 / 450.0).abs() < 1e-12);
        assert_eq!(report.overall.estimated_savings, None, "no prices: absent, not zero");
        // The provider that reported nothing has no entry at all.
        assert_eq!(report.by_provider.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(), ["p"]);
        assert_eq!(report.by_session.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(), ["s1"]);
        assert_eq!(report.by_model.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(), ["p/m"]);
        // Days: 01-01 (hit), 01-02..01-04 empty, 01-05 (a reported miss = 0 %).
        let days: Vec<(&str, Option<f64>)> = report.by_day.iter().map(|g| (g.key.as_str(), g.cache.hit_ratio)).collect();
        assert_eq!(days.len(), 5, "{days:?}");
        assert!((days[0].1.unwrap() - 0.75).abs() < 1e-12);
        assert_eq!(days[1..4].iter().map(|d| d.1).collect::<Vec<_>>(), vec![None, None, None]);
        assert_eq!(days[4].1, Some(0.0), "a write-only request is a real miss");

        // Nothing reported: no ratio anywhere, and no day series.
        let mut plain = rec("q", "n", "s2", 500, 0, 0.0);
        plain.tokens.cache_read = 0;
        let none = cache_report(&[plain], None);
        assert_eq!(none, CacheReport::default());
    }

    /// HO-10: savings are priced where the model has a price and stay absent otherwise; a zero
    /// cache price is a known zero, not a missing one.
    #[test]
    fn cache_report_prices_savings_only_when_known() {
        let mut r = rec("p", "m", "s1", 100, 0, 0.0);
        r.tokens.cache_read = 1_000_000;
        let mut prices = HashMap::new();
        prices.insert("p/m".to_string(), crate::usage::Cost { input: 3.0, cache_read: 0.3, ..Default::default() });
        let report = cache_report(&[r.clone()], Some(&prices));
        assert_eq!(report.overall.estimated_savings, Some(2.7));
        // An unpriced model that reads cache makes the figure unknown.
        let unpriced = cache_report(&[r], Some(&HashMap::new()));
        assert_eq!(unpriced.overall.estimated_savings, None);
    }

    /// HO-33/H-AO4: the outcome ledger groups by task kind and model, sums attempts, tokens,
    /// cost and duration, and joins reviewer findings by the task's owning session once.
    #[test]
    fn model_outcomes_group_by_task_kind_and_model() {
        let db = Database::memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global','/',0,0,'[]');
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('ses_o','global','s','/o','v',0,0);",
            )
        })
        .unwrap();
        let assistant = |agent: &str, model: &str, input: u64, cache: u64, cost: f64, created: u64, completed: u64, error: Option<&str>, retry: Option<u64>| {
            json!({
                "agent": agent,
                "model": {"providerID": "p", "id": model},
                "tokens": {"input": input, "output": 2, "reasoning": 1, "cache": {"read": cache, "write": 0}},
                "cost": cost,
                "time": {"created": created, "completed": completed},
                "error": error,
                "retry": retry.map(|attempt| json!({"attempt": attempt, "at": 0, "error": {"type":"provider", "message":"x"}})),
            })
            .to_string()
        };
        let rows = [
            assistant("build", "m1", 10, 5, 0.5, 100, 250, None, None),
            assistant("build", "m1", 3, 0, 0.1, 300, 400, Some("boom"), Some(2)),
            assistant("plan", "m2", 7, 0, 0.2, 500, 550, None, None),
        ];
        for (i, row) in rows.into_iter().enumerate() {
            db.with(|c| {
                c.execute(
                    "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES (?1,'ses_o','assistant',?2,?3,?3,?4)",
                    rusqlite::params![format!("msg_{i}"), i as i64 + 1, 10 * (i as i64 + 1), row],
                )
            })
            .unwrap();
        }
        // One team task owned by the session, with two findings.
        db.kv_set(
            "team:ses_root:task:7",
            &json!({
                "id": 7, "generationID": "team_1", "ownerSession": "ses_o", "status": "in_progress",
                "review": {"status": "changes_requested", "findings": [{"id":"f1","status":"open"},{"id":"f2","status":"open"}]}
            }),
        )
        .unwrap();
        let outcomes = query_model_outcomes(&db, None, i64::MAX).unwrap();
        let build = outcomes.iter().find(|o| o.task_kind == "build" && o.model_id == "m1").unwrap();
        assert_eq!((build.requests, build.successes, build.attempts), (2, 1, 3));
        assert_eq!(build.tokens, TokenTotals { input: 13, output: 4, reasoning: 2, cache_read: 5, cache_write: 0 });
        assert!((build.cost - 0.6).abs() < 1e-12);
        assert_eq!(build.duration_ms, 250);
        // The two findings are counted once for the model, not once per request.
        assert_eq!(build.reviewer_defects, 2);
        assert!((build.success_rate() - 0.5).abs() < 1e-12);
        assert!((build.tokens_per_success().unwrap() - 24.0).abs() < 1e-12);
        let plan = outcomes.iter().find(|o| o.task_kind == "plan").unwrap();
        assert_eq!((plan.requests, plan.successes, plan.reviewer_defects), (1, 1, 0));
        // A ranged read keeps only rows in range.
        let ranged = query_model_outcomes(&db, Some(20), i64::MAX).unwrap();
        assert_eq!(ranged.iter().map(|o| o.requests).sum::<u64>(), 2);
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
        assert_eq!(cache_savings(&[r], &HashMap::new()), None);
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
