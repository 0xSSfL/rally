//! `/usage`: a provider-wide analytics dashboard. The top-level dialog is a large custom body
//! ([`crate::ui::usage_view`]) with a total figure, provider legend, daily token chart, totals strip,
//! token split and a selectable model/day breakdown. OpenCode Console is one provider in the legend and in
//! the `Limits` view, not a separate screen. The per-model limits view, prompt label, sidebar block, warnings,
//! `usage.show` command id and `PURPOSE` / `MODEL_PURPOSE` constants all keep working.
//!
//! The recorded usage it sums is fetched from the server (`GET /api/rally/usage/records`), not from the TUI's
//! cached sessions: a session's `tokens` is its whole lifetime, so a range built from it reported everything the
//! session ever spent. Only the server can read the per-message rows behind the range.

use std::collections::HashMap;

use super::{App, Route, Toast};
use crate::api::types::ModelInfo;
use crate::store::Catalog;
use crate::ui::dialog::{Body, DIALOG_INSET, Dialog, Opt, Select, Size, TextDialog};
use crate::ui::text::*;
use crate::ui::usage_view::{self, Metric, UsageView};
use crate::util::usage_limits::{self as ul, Info, Level, ModelUsage};
use rally_core::provider_usage::{ProviderAccount, ProviderQuota, TokenTotals, UsageRecord};
use serde_json::{Value, json};

pub const PURPOSE: &str = "usage";
pub const MODEL_PURPOSE: &str = "usage-model";
/// The old per-model limits view, still reachable from the breakdown and the provider's model list.
pub const MODEL_LIMIT_PURPOSE: &str = "usage-model-limit";
pub const SIDEBAR_ID: &str = "opencode.sidebar.limit";

/// The recorded usage the dashboard draws, fetched from the server (`GET /api/rally/usage/records`).
///
/// One fetch covers every range: the rows are per message and carry their own timestamp, so a range is a filter of
/// `rows`, not a request. `loaded` is set even when the fetch failed, so a peer without the endpoint is not asked
/// again on every tick (the same rule a failed limits load follows).
#[derive(Clone, Debug, Default)]
pub struct UsageRecords {
    pub rows: Vec<crate::api::types::UsageRecord>,
    pub loading: bool,
    pub loaded: bool,
}

/// `limitLabel`: how a model's limits read where they are short on space; nothing while there's plenty.
pub fn limit_label(usage: Option<&ModelUsage>, model: &ModelInfo) -> Option<(String, bool)> {
    let usage = usage?;
    match ul::usage_level(usage, model) {
        Level::Plenty => None,
        Level::Reached => Some(("Limit reached".into(), true)),
        level => Some((format!("{} left", ul::format_dollars(usage.left)), level == Level::Out)),
    }
}

impl App {
    /// `limits.info()`: `None` until loaded, `Some(None)` when the location isn't signed in.
    pub fn usage_state(&self) -> Option<Option<&Info>> {
        self.loc().and_then(|l| l.usage_limits.as_ref()).map(|v| v.as_ref())
    }

    /// The loaded limits of a signed-in location.
    pub fn usage_info(&self) -> Option<&Info> {
        self.usage_state().flatten()
    }

    /// `limits.load(refresh)`: load once, or again with `refresh`.
    pub fn usage_load(&mut self, refresh: bool) {
        let dir = self.loc_dir();
        if refresh || !self.store.catalog_active(&dir, Catalog::UsageLimits) {
            self.fetch_catalog(&dir, Catalog::UsageLimits);
        }
    }

    /// The directory the location data is read from (`loc()`).
    fn loc_dir(&self) -> String {
        let d = self.location_dir();
        if self.store.locations.contains_key(&d) || !self.store.locations.contains_key(&self.opts.directory) { d } else { self.opts.directory.clone() }
    }

    /// `/usage` also needs the saved accounts and the integration names.
    fn usage_catalog_load(&mut self) {
        let dir = self.loc_dir();
        for cat in [Catalog::Credentials, Catalog::Integrations] {
            if !self.store.catalog_active(&dir, cat) {
                self.fetch_catalog(&dir, cat);
            }
        }
    }

    /// `limits.served(providerID)`.
    pub fn served_by_console(&self, provider: &str) -> bool {
        let providers = self.loc().and_then(|l| l.providers.as_deref()).unwrap_or(&[]);
        ul::served_by_console(providers.iter().find(|p| p.id == provider))
    }

    /// The first shortcut of `model.list`, or `/models` when it has none.
    pub fn models_key(&self) -> String {
        let k = self.keybinds.shortcut("model.list");
        if k.is_empty() { "/models".into() } else { k }
    }

    fn selected_model_info(&self) -> Option<ModelInfo> {
        let m = self.current_model()?;
        self.models_ref().iter().find(|x| x.provider_id == m.provider_id && x.id == m.id).cloned()
    }

    /// The prompt's limit label for the selected model.
    pub fn prompt_limit(&self) -> Option<(String, bool)> {
        let model = self.selected_model_info()?;
        limit_label(self.model_usage(&model).as_ref(), &model)
    }

    /// `limits.served(model)`: `model_usage` of the selected model.
    pub fn model_usage(&self, model: &ModelInfo) -> Option<ModelUsage> {
        let info = self.usage_info()?;
        let providers = self.loc().and_then(|l| l.providers.as_deref()).unwrap_or(&[]);
        ul::model_usage(info, model, providers.iter().find(|p| p.id == model.provider_id))
    }

    /// The `opencode.sidebar.limit` block: what the limits leave for the selected model.
    pub fn sidebar_limit_lines(&self, t: &crate::theme::Theme) -> Vec<SLine> {
        if !self.builtin_active(SIDEBAR_ID) {
            return vec![];
        }
        let Some(model) = self.selected_model_info() else { return vec![] };
        let Some(usage) = self.model_usage(&model) else { return vec![] };
        let danger = matches!(ul::usage_level(&usage, &model), Level::Out | Level::Reached);
        vec![
            SLine::new(vec![Seg::new("Limit", bold(fg(t.text.base)))]),
            SLine::new(vec![seg(format!("{} remaining", ul::format_dollars(usage.left)), fg(if danger { t.text.feedback.error.base } else { t.text.muted }))]),
            SLine::blank(),
        ]
    }

    /// Periodic work: the prompt loads the limits once for a Console-served model, the session route
    /// warns as the selected model runs low, and the open usage dialogs follow the data.
    pub(super) fn usage_tick(&mut self) {
        if let Some(m) = self.current_model()
            && self.served_by_console(&m.provider_id)
            && self.usage_state().is_none()
            && !self.store.catalog_active(&self.loc_dir(), Catalog::UsageLimits)
        {
            self.usage_load(false);
        }
        // A dashboard open with no rows yet (a switch of environment clears them) asks once, like the limits do.
        if self.dialogs.iter().any(|d| d.purpose == PURPOSE) {
            self.usage_records_load(false);
        }
        if matches!(self.route, Route::Session(..)) {
            self.usage_alerts();
        }
    }

    /// `useUsageAlerts`: warn once as the selected model runs low and once at its limit.
    fn usage_alerts(&mut self) {
        let Some(model) = self.selected_model_info() else { return };
        let Some(usage) = self.model_usage(&model) else { return };
        let level = ul::usage_level(&usage, &model);
        if level == Level::Plenty {
            return;
        }
        let key = format!("{}/{}:{}", model.provider_id, model.id, if level == Level::Reached { "reached" } else { "low" });
        if !self.usage_warned.insert(key) {
            return;
        }
        let mut toast = if level == Level::Reached {
            let mut t = Toast::new("error", format!("Resets {}", ul::format_reset(usage.resets_at))).title(format!("{} limit reached", model.name));
            t.action = Some(("Switch model".into(), "model.list".into()));
            t
        } else {
            let mut t = Toast::new("warning", format!("{} left · resets {}", ul::format_dollars(usage.left), ul::format_reset(usage.resets_at)))
                .title(format!("Running low on {}", model.name));
            t.action = Some(("View usage".into(), "usage.show".into()));
            t
        };
        toast.duration = 5000;
        self.toast(toast);
    }

    /// New limits arrived: the open dialogs follow them.
    pub(super) fn usage_limits_changed(&mut self) {
        self.refresh_usage_dialog();
    }

    /// `session.execution.succeeded` of the routed session: spend moved, so loaded limits reload.
    pub(super) fn usage_turn_ended(&mut self, sid: &str) {
        if self.session_id() == Some(sid) && self.usage_info().is_some() {
            self.usage_load(true);
        }
        // A turn just added message rows, so an open dashboard's range would be one turn stale. Only an open
        // dashboard pays for the refetch; the next `open_usage` fetches anyway.
        if self.usage.loaded && self.dialogs.iter().any(|d| d.purpose == PURPOSE) {
            self.usage_records_load(true);
        }
    }

    // ---- dashboard data -----------------------------------------------------------------------

    /// `/usage`: open the large dashboard and reload its inputs.
    pub fn open_usage(&mut self) {
        self.usage_load(true);
        self.usage_catalog_load();
        self.usage_records_load(true);
        let view = self.build_usage_view(usage_view::RANGES[0].1);
        let mut d = Dialog::new(PURPOSE, Body::Usage(Box::new(view)));
        d.size = Size::XLarge;
        d.data = json!({});
        self.open_dialog(d);
        self.refresh_usage_dialog();
    }

    /// The widest dashboard range, in days. One fetch covers every range: each row carries its own timestamp, so a
    /// narrower range is a filter of these rows rather than a second round trip.
    fn usage_window_days() -> i64 {
        usage_view::RANGES.iter().filter_map(|(_, days)| *days).max().unwrap_or(90)
    }

    /// Load the recorded usage the dashboard draws (`GET /api/rally/usage/records`).
    ///
    /// This has to come from the server: the TUI cannot open the database (it may be talking to another machine),
    /// and a session's own `tokens` is its whole lifetime, not the selected range. A failed fetch keeps whatever was
    /// loaded before and is not retried until the next refresh — the same rule a failed limits load follows, so a
    /// peer too old for the endpoint leaves the dashboard empty instead of retrying it every tick.
    fn usage_records_load(&mut self, refresh: bool) {
        if self.usage.loading || (self.usage.loaded && !refresh) {
            return;
        }
        // Without a runtime nothing would ever deliver the answer, so do not leave `loading` stuck on (headless
        // tests construct an `App` outside tokio).
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let now = chrono::Local::now().timestamp_millis();
        let from = now.saturating_sub(Self::usage_window_days().saturating_mul(86_400_000));
        self.usage.loading = true;
        let c = self.client.clone();
        self.spawn(async move { c.usage_records(Some(from), now).await }, |app, r| {
            app.usage.loading = false;
            app.usage.loaded = true;
            if let Ok(rows) = r {
                app.usage.rows = rows;
                app.refresh_usage_dialog();
                app.dirty = true;
            }
        });
    }

    /// Same local-timezone convention as `rally-backend::stats` / `rally stats`: TZ, `/etc/localtime`, then UTC.
    fn usage_timezone(&self) -> chrono_tz::Tz {
        let name = std::env::var("TZ")
            .ok()
            .map(|s| s.trim_start_matches(':').to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::fs::read_link("/etc/localtime").ok().and_then(|p| {
                    let s = p.display().to_string();
                    s.find("zoneinfo/").map(|i| s[i + 9..].to_string())
                })
            })
            .or_else(|| std::fs::read_to_string("/etc/timezone").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "UTC".into());
        name.parse::<chrono_tz::Tz>()
            .ok()
            .or_else(|| chrono_tz::Tz::from_str_insensitive(&name).ok())
            .unwrap_or(chrono_tz::Tz::UTC)
    }

    /// A connected provider is an integration with at least one saved credential, as listed by `credential.list`.
    fn usage_accounts(&self) -> Vec<ProviderAccount> {
        let loc = self.loc();
        let credentials = loc.and_then(|l| l.credentials.as_ref()).or_else(|| self.store.locations.values().find_map(|l| l.credentials.as_ref()));
        let integrations = loc.and_then(|l| l.integrations.as_ref()).or_else(|| self.store.locations.values().find_map(|l| l.integrations.as_ref()));
        let Some(credentials) = credentials else { return vec![] };
        let mut accounts: Vec<ProviderAccount> = Vec::new();
        for c in credentials {
            let Some(id) = c.get("integrationID").and_then(Value::as_str).filter(|id| !id.is_empty()) else { continue };
            let label = c.get("label").and_then(Value::as_str).unwrap_or("default").to_string();
            let active = c.get("active").and_then(Value::as_bool).unwrap_or(false);
            let name = integrations
                .into_iter()
                .flatten()
                .find(|i| i.get("id").and_then(Value::as_str) == Some(id))
                .and_then(|i| i.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .unwrap_or_else(|| rally_core::provider_usage::display_name(id));
            let account = accounts.iter_mut().find(|a| a.provider_id == id);
            let account = if let Some(a) = account {
                a
            } else {
                accounts.push(ProviderAccount { provider_id: id.to_string(), name, labels: Vec::new(), active_label: None });
                accounts.last_mut().unwrap()
            };
            if !account.labels.contains(&label) {
                account.labels.push(label.clone());
            }
            if active || account.active_label.is_none() {
                account.active_label = Some(label);
            }
        }
        accounts.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.provider_id.cmp(&b.provider_id)));
        accounts
    }

    /// Only providers that really expose one get a quota (today: OpenCode Console's `usage.limits`).
    fn usage_quotas(&self) -> HashMap<String, ProviderQuota> {
        let mut out = HashMap::new();
        if let Some(info) = self.usage_info()
            && let Ok(value) = serde_json::to_value(info)
            && let Some(quota) = rally_core::provider_usage::console_quota(&value)
        {
            out.insert("opencode".into(), quota);
        }
        out
    }

    /// Locally recorded usage of the selected range, read from the rows the server sent.
    ///
    /// The rows are per assistant message (`GET /api/rally/usage/records`), not per session: a session's own
    /// token total is its whole lifetime, so attributing it to `time.updated` reported all of a session's history
    /// in whatever range it was last touched — a range total inflated by everything the session ever did, and a
    /// chart that put a whole history on one day.
    ///
    /// A message row does not record which credential served it, so a label is only set when the provider has
    /// exactly one saved account — the same attribution [`rally_core::provider_usage::aggregate`] applies to its
    /// model rows, which keeps the account filter consistent with them.
    fn usage_records(&self, since: i64) -> Vec<UsageRecord> {
        let single: HashMap<String, String> = self
            .usage_accounts()
            .into_iter()
            .filter(|a| a.labels.len() == 1)
            .map(|a| (a.provider_id, a.labels[0].clone()))
            .collect();
        self.usage
            .rows
            .iter()
            .filter(|r| r.time_created >= since)
            .map(|r| UsageRecord {
                provider_id: r.provider_id.clone(),
                model_id: r.model_id.clone(),
                session_id: r.session_id.clone(),
                time_created: r.time_created,
                credential_label: single.get(&r.provider_id).cloned(),
                tokens: rally_core::provider_usage::TokenTotals {
                    input: r.tokens.input.max(0.0) as u64,
                    output: r.tokens.output.max(0.0) as u64,
                    reasoning: r.tokens.reasoning.max(0.0) as u64,
                    cache_read: r.tokens.cache.read.max(0.0) as u64,
                    cache_write: r.tokens.cache.write.max(0.0) as u64,
                },
                cost: r.cost,
            })
            .collect()
    }

    /// Per-model prices for the cache-savings figure.
    ///
    /// The compact API model type carries `cost[].input`/`output` only: `cost[].cache.read` is dropped on
    /// decode, so a cache price is only usable when it really arrives (in `extra`). Rather than treat a
    /// missing cache price as `0`, which would claim the whole input price as saved, this function is
    /// explicit about what it knows:
    ///
    /// - a model with no `cost` entry at all is omitted, so the figure is unknown (`—`);
    /// - a free model (a declared zero price) is kept, so it honestly saves `$0.00`;
    /// - a paid model with no readable cache price is omitted as well (`—`), never priced at `input − 0`.
    pub(super) fn usage_prices(&self) -> HashMap<String, rally_core::usage::Cost> {
        self.models_ref()
            .iter()
            .filter_map(|m| {
                let cost = m.cost.first()?;
                if m.free() {
                    return Some((format!("{}/{}", m.provider_id, m.id), rally_core::usage::Cost::default()));
                }
                let cache_read = m
                    .extra
                    .get("cost")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(|tier| tier.get("cache"))
                    .and_then(|c| c.get("read"))
                    .and_then(Value::as_f64)?;
                Some((format!("{}/{}", m.provider_id, m.id), rally_core::usage::Cost { input: cost.input, cache_read, ..Default::default() }))
            })
            .collect()
    }

    fn build_usage_view(&self, days: Option<i64>) -> UsageView {
        let now = chrono::Local::now().timestamp_millis();
        let range = days.unwrap_or(30);
        let since = now.saturating_sub(range.saturating_mul(86_400_000));
        let records = self.usage_records(since);
        let prices = self.usage_prices();
        let mut report = rally_core::provider_usage::aggregate(records.clone(), &self.usage_accounts(), &self.usage_quotas());
        report.cache_savings = rally_core::provider_usage::cache_savings(&records, &prices);
        // A single day is "Past 24h": a daily series would cut that window at local midnight and show a
        // two-day slab, so the short range is bucketed per hour instead. Longer ranges stay daily.
        let hourly = range <= 1;
        let tz = self.usage_timezone();
        let buckets = if hourly {
            rally_core::provider_usage::hourly(&records, since, now + 1, tz)
        } else {
            rally_core::provider_usage::daily(&records, since, now + 1, tz)
        };
        UsageView::new(report, buckets, hourly, records, prices)
    }

    fn dialog_width(&self) -> usize {
        (Size::Medium.width().min(self.size.0.saturating_sub(2)).max(10) as usize).saturating_sub(DIALOG_INSET * 2).max(1)
    }

    /// Rebuild whichever usage dialog is open from the current data, preserving its view state.
    pub(super) fn refresh_usage_dialog(&mut self) {
        let Some(top) = self.dialogs.last() else { return };
        if top.purpose == PURPOSE {
            if !matches!(&top.body, Body::Usage(_)) {
                return;
            }
            let (range, metric, by_day, selected) = match &top.body {
                Body::Usage(v) => (v.range, v.metric, v.by_day, v.selected),
                _ => (0, Metric::Tokens, false, 0),
            };
            let (provider, account) = match &top.body {
                Body::Usage(v) => (v.provider.clone(), v.account.clone()),
                _ => (None, None),
            };
            let mut view = self.build_usage_view(usage_view::RANGES[range].1);
            view.range = range;
            view.metric = metric;
            view.by_day = by_day;
            view.provider = provider;
            view.account = account;
            // The data may have moved out from under a selection (a provider disconnected, a range
            // that no longer reaches its rows); reconciling drops a filter nothing can satisfy.
            view.reconcile_filters();
            view.selected = selected.min(view.rows_len().saturating_sub(1));
            if let Some(d) = self.dialogs.last_mut() {
                d.body = Body::Usage(Box::new(view));
            }
            return;
        }
        if top.purpose == MODEL_LIMIT_PURPOSE {
            let key = top.data.as_str().unwrap_or("").to_string();
            let td = self.usage_model_body(&key);
            if let Some(d) = self.dialogs.last_mut() {
                let scroll = match &d.body {
                    Body::Text(old) => old.scroll,
                    _ => 0,
                };
                let mut td = td;
                td.scroll = scroll;
                d.body = Body::Text(Box::new(td));
            }
            return;
        }
        if top.purpose == MODEL_PURPOSE {
            self.refresh_usage_models();
        }
    }

    /// Enter on a model row: the old per-model limits view (Console models only).
    pub(super) fn open_usage_model(&mut self, key: &str) {
        let mut d = Dialog::text(MODEL_LIMIT_PURPOSE, TextDialog::new("Usage", vec![]));
        d.data = json!(key);
        self.open_dialog(d);
        self.refresh_usage_dialog();
    }

    /// Enter on a provider row in the Limits view: its models, with their recorded cost and tokens.
    pub(super) fn open_usage_provider(&mut self, provider_id: &str) {
        let opts: Vec<Opt> = self
            .usage_report_models(provider_id)
            .into_iter()
            .map(|(id, description)| Opt::new(id.clone(), id).desc(description))
            .collect();
        let mut sel = Select::new(format!("Usage › {provider_id}"), opts);
        sel.placeholder = "Search models".into();
        sel.empty = Some("No recorded usage for this provider.".into());
        self.open_dialog(Dialog::select(MODEL_PURPOSE, sel, Size::Large));
        self.refresh_usage_dialog();
    }

    fn usage_report_models(&self, provider_id: &str) -> Vec<(String, String)> {
        let now = chrono::Local::now().timestamp_millis();
        let records = self.usage_records(now.saturating_sub(90 * 86_400_000));
        let mut out: Vec<(String, String)> = Vec::new();
        for r in records.iter().filter(|r| r.provider_id == provider_id) {
            let key = format!("{}/{}", r.provider_id, r.model_id);
            if !out.iter().any(|(k, _)| *k == key) {
                out.push((key, format!("{} tokens · ${:.2}", compact(r.tokens.total()), r.cost)));
            }
        }
        if provider_id == rally_core::usage_limits::INTEGRATION_ID {
            for (m, _, _) in self.usage_rows() {
                let key = format!("{}/{}", m.provider_id, m.id);
                if !out.iter().any(|(k, _)| *k == key) {
                    out.push((key, "No recorded usage in this range".into()));
                }
            }
        }
        out
    }

    fn refresh_usage_models(&mut self) {
        let key = self.dialogs.last().map(|d| d.data.as_str().unwrap_or("").to_string()).unwrap_or_default();
        let opts: Vec<Opt> = self
            .usage_report_models(&key)
            .into_iter()
            .map(|(id, description)| Opt::new(id.clone(), id).desc(description))
            .collect();
        let Some(d) = self.dialogs.last_mut() else { return };
        let sel = match d.sel() {
            Some(sel) => sel,
            None => return,
        };
        let current = sel.selected_value();
        sel.options = opts;
        if let Some(v) = current
            && let Some(i) = sel.visible().iter().position(|i| sel.options[*i].value == v)
        {
            sel.selected = i;
        }
    }

    /// Models a Console workspace has limits on, kept reachable from the provider's model list.
    fn usage_rows(&self) -> Vec<(ModelInfo, ModelUsage, Level)> {
        let mut rows: Vec<(ModelInfo, ModelUsage, Level)> = self
            .models_ref()
            .iter()
            .filter_map(|m| {
                let u = self.model_usage(m)?;
                let level = ul::usage_level(&u, m);
                Some((m.clone(), u, level))
            })
            .collect();
        rows.sort_by(|a, b| crate::util::locale::compare(&a.0.name, &b.0.name));
        rows
    }

    /// Handle a click/key action emitted by the dashboard body.
    pub(super) fn usage_view_action(&mut self, id: &str) {
        if let Some(key) = id.strip_prefix("row:") {
            if key.contains('/') {
                self.open_usage_model(key);
            } else {
                self.open_usage_provider(key);
            }
            return;
        }
        match id {
            "refresh" => {
                self.usage_load(true);
                self.usage_catalog_load();
                self.usage_records_load(true);
            }
            _ if id.starts_with("range:") => {
                if let Some(n) = id[6..].parse::<usize>().ok()
                    && let Some(Body::Usage(v)) = self.dialogs.last_mut().map(|d| &mut d.body)
                {
                    v.range = n.min(usage_view::RANGES.len() - 1);
                }
            }
            _ if id.starts_with("metric:") => {
                if let Some(n) = id[7..].parse::<usize>().ok()
                    && let Some(Body::Usage(v)) = self.dialogs.last_mut().map(|d| &mut d.body)
                {
                    v.metric = match n {
                        0 => Metric::Cost,
                        1 => Metric::Tokens,
                        _ => Metric::Limits,
                    };
                }
            }
            _ if id.starts_with("by:") => {
                if let Some(Body::Usage(v)) = self.dialogs.last_mut().map(|d| &mut d.body) {
                    v.by_day = id.ends_with('1');
                    v.selected = 0;
                }
            }
            _ => {}
        }
        self.refresh_usage_dialog();
    }

    /// `DialogUsageModel` (kept for Console): every limit on one model, the one setting what's left marked.
    /// Recorded usage of one model across every provider, for the breakdown's detail dialog.
    /// The dashboard aggregates rows by model id, so the detail must too — a model can appear
    /// under more than one provider (or account) and the row the user clicked is the sum.
    fn recorded_model_usage(&self, model_id: &str, days: Option<i64>) -> Option<(TokenTotals, u64, f64, Vec<String>)> {
        // The detail dialog only stores the model key; the selected range lives in the dashboard
        // underneath it, so read it from the stack rather than silently defaulting to 30 days.
        let days = match days {
            Some(days) => Some(days),
            None => self
                .dialogs
                .iter()
                .rev()
                .find_map(|d| match &d.body {
                    Body::Usage(v) => Some(usage_view::RANGES[v.range].1),
                    _ => None,
                })
                .flatten(),
        };
        let now = chrono::Local::now().timestamp_millis();
        let range = days.unwrap_or(30);
        let since = now.saturating_sub(range.saturating_mul(86_400_000));
        let report = rally_core::provider_usage::aggregate(
            self.usage_records(since),
            &self.usage_accounts(),
            &self.usage_quotas(),
        );
        let mut tokens = TokenTotals::default();
        let mut sessions = 0u64;
        let mut cost = 0.0;
        let mut accounts: Vec<String> = Vec::new();
        let mut found = false;
        for provider in &report.providers {
            for row in provider.models.iter().filter(|r| r.model_id == model_id) {
                found = true;
                tokens.add(&row.tokens);
                sessions += row.sessions;
                cost += row.cost;
                let account = row
                    .credential_label
                    .clone()
                    .unwrap_or_else(|| provider.name.clone());
                if !accounts.contains(&account) {
                    accounts.push(account);
                }
            }
        }
        found.then_some((tokens, sessions, cost, accounts))
    }

    fn usage_model_body(&self, key: &str) -> TextDialog {
        let t = self.theme().dialog().clone();
        let model = self.models_ref().iter().find(|m| format!("{}/{}", m.provider_id, m.id) == key).cloned();
        let name = model.as_ref().map(|m| m.name.clone()).unwrap_or_default();
        let w = self.dialog_width();
        let usage = model.as_ref().and_then(|m| self.model_usage(m));
        // The breakdown row is the sum over every provider, so the detail reports that even when
        // no provider limit applies — otherwise clicking a model showed nothing at all.
        let recorded = self.recorded_model_usage(
            model.as_ref().map(|m| m.id.as_str()).unwrap_or_else(|| key.rsplit('/').next().unwrap_or(key)),
            self.dialogs.last().and_then(|d| d.data.as_i64()),
        );
        let mut lines = Vec::new();
        if let Some((tokens, sessions, cost, accounts)) = &recorded {
            let spent = if *cost > 0.0 { format!("${cost:.2}") } else { "unpriced".to_string() };
            for l in wrap(
                &[Seg::new(format!("{} tokens", compact(tokens.total())), bold(fg(t.text.base)))],
                w,
                Wrap::Word,
            ) {
                lines.push(SLine::new(l));
            }
            for l in wrap(
                &[seg(
                    format!(
                        "{sessions} sessions · in {} · out {} · cache {} · {spent}",
                        compact(tokens.input),
                        compact(tokens.output),
                        compact(tokens.cache_read)
                    ),
                    fg(t.text.muted),
                )],
                w,
                Wrap::Word,
            ) {
                lines.push(SLine::new(l));
            }
            if !accounts.is_empty() {
                for l in wrap(&[seg(format!("Account: {}", accounts.join(", ")), fg(t.text.muted))], w, Wrap::Word) {
                    lines.push(SLine::new(l));
                }
            }
            lines.push(SLine::blank());
        }
        match (&model, &usage) {
            (Some(model), Some(u)) => {
                let short = matches!(ul::usage_level(u, model), Level::Out | Level::Reached);
                let workspace = self.usage_info().and_then(|i| i.workspace.name.clone());
                for l in wrap(&[Seg::new(format!("{} remaining", ul::format_dollars(u.left)), bold(fg(if short { t.text.feedback.error.base } else { t.text.base })))], w, Wrap::Word) {
                    lines.push(SLine::new(l));
                }
                for l in wrap(&[seg(format!("Resets {}", ul::format_reset(u.resets_at)), fg(t.text.muted))], w, Wrap::Word) {
                    lines.push(SLine::new(l));
                }
                lines.push(SLine::blank());
                lines.push(SLine::new(vec![seg("Limits", fg(t.text.muted))]));
                for (i, item) in u.limits.iter().enumerate() {
                    let mark = if i > 0 {
                        t.text.muted
                    } else if u.reached {
                        t.text.feedback.error.base
                    } else {
                        t.text.feedback.warning.base
                    };
                    let row = [
                        seg(format!("{} ", if i == 0 { "•" } else { "-" }), fg(mark)),
                        seg(format!("{} used of {}", ul::format_dollars(item.spent), ul::format_dollars(item.budget.limit)), fg(t.text.base)),
                    ];
                    for l in wrap(&row, w, Wrap::Word) {
                        lines.push(SLine::new(l));
                    }
                    for l in wrap(&[seg(ul::limit_scope(&item.budget, workspace.as_deref()), fg(t.text.muted))], w.saturating_sub(2).max(1), Wrap::Word) {
                        lines.push(SLine::new(l).prefixed(&[seg("  ", fg(t.text.muted))]));
                    }
                }
            }
            _ if recorded.is_some() => {
                for l in wrap(&[seg("No remaining allowance reported by this provider.", fg(t.text.muted))], w, Wrap::Word) {
                    lines.push(SLine::new(l));
                }
            }
            _ => {
                for l in wrap(&[seg(format!("No limits apply to {name}."), fg(t.text.muted))], w, Wrap::Word) {
                    lines.push(SLine::new(l));
                }
            }
        }
        let mut td = TextDialog::new(format!("Usage › {name}"), lines);
        td.title_view = Some(vec![seg("Usage › ", fg(t.text.muted)), seg(name, fg(t.text.base))]);
        td
    }
}

fn compact(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}
