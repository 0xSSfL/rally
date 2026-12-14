//! The `/usage` analytics dashboard body: a large custom dialog with a total figure, provider legend,
//! daily area chart, totals strip, token split and a selectable breakdown table. It draws into the dialog's
//! Buffer (like `go_upsell`) because `Body::Text`'s `SLine`s cannot express a chart or stacked bar.

use std::collections::BTreeMap;

use crate::keymap::Stroke;
use crate::theme::Theme;
use crate::ui::chart;
use crate::ui::dialog::DialogHit;
use crate::ui::text::{fill, put};
use crate::util::locale::width as sw;
use rally_core::provider_usage::{DayBucket, TokenTotals, UNATTRIBUTED_PROVIDER, UsageRecord, UsageReport, filter_usage, record_matches};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

pub const RANGES: [(&str, Option<i64>); 4] = [("Past 24h", Some(1)), ("7 days", Some(7)), ("30 days", Some(30)), ("90 days", Some(90))];

/// 113 cells at the 116-wide panel, so it never needs truncating on a 120-column terminal.
const FOOTER_HINT: &str = "↑↓ select · enter open · p provider · c account · 1-4 range · tab view · d model/day · ctrl+r refresh · esc close";
const LIMITS_HINT: &str = "p provider · c account · tab view · ctrl+r refresh · esc close";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    Cost,
    Tokens,
    Limits,
}

impl Metric {
    fn label(self) -> &'static str {
        match self {
            Metric::Cost => "Cost",
            Metric::Tokens => "Tokens",
            Metric::Limits => "Limits",
        }
    }
}

#[derive(Clone, Debug)]
pub struct UsageView {
    pub range: usize,
    pub metric: Metric,
    pub by_day: bool,
    pub selected: usize,
    /// The whole report; [`UsageView::filtered`] narrows it to the selected provider/account.
    pub report: UsageReport,
    pub buckets: Vec<DayBucket>,
    /// `true` when `buckets` are hours (the 24h range), `false` when they are days.
    pub hourly: bool,
    /// The rows `report` and `buckets` were built from. A day bucket carries no provider and no
    /// account, so narrowing either dimension can only re-sum these rows.
    pub records: Vec<UsageRecord>,
    /// Per-model prices, so a filter can recompute cache savings for the rows it keeps.
    pub prices: std::collections::HashMap<String, rally_core::usage::Cost>,
    /// `None` = every provider. Set by `p`.
    pub provider: Option<String>,
    /// `None` = every account label. Set by `c`.
    pub account: Option<String>,
}

impl UsageView {
    pub fn new(
        report: UsageReport,
        buckets: Vec<DayBucket>,
        hourly: bool,
        records: Vec<UsageRecord>,
        prices: std::collections::HashMap<String, rally_core::usage::Cost>,
    ) -> Self {
        UsageView { range: 0, metric: Metric::Tokens, by_day: false, selected: 0, report, buckets, hourly, records, prices, provider: None, account: None }
    }

    /// The report and series the dashboard shows: the whole data set when nothing is selected.
    pub fn filtered(&self) -> (UsageReport, Vec<DayBucket>) {
        filter_usage(&self.report, &self.buckets, &self.records, self.provider.as_deref(), self.account.as_deref())
    }

    /// Cache savings of the rows on screen, so a narrowed dashboard cannot quote the full figure.
    pub fn savings(&self) -> Option<f64> {
        rally_core::provider_usage::cache_savings_where(&self.records, &self.prices, |r| {
            record_matches(r, self.provider.as_deref(), self.account.as_deref())
        })
    }

    /// Cache accounting of the rows on screen: raw read/write/uncached input with the hit ratio,
    /// grouped by session/provider/model/day. Savings are priced from the models the dashboard
    /// knows; an unpriced cache-reading model leaves them unknown, never zero.
    pub fn cache(&self) -> rally_core::provider_usage::CacheReport {
        let rows: Vec<UsageRecord> = self
            .records
            .iter()
            .filter(|r| record_matches(r, self.provider.as_deref(), self.account.as_deref()))
            .cloned()
            .collect();
        rally_core::provider_usage::cache_report(&rows, Some(&self.prices))
    }

    /// Provider ids in report order (most expensive first).
    fn provider_options(&self) -> Vec<String> {
        self.report.providers.iter().map(|p| p.provider_id.clone()).collect()
    }

    /// Account labels the data can actually attribute rows to under the current provider filter.
    /// Built from the records, not `account_labels`/model rows: a label no record carries would
    /// filter every row away and blank the page, so `c` must never offer one. Sorted so the cycle
    /// order does not follow the record iteration order.
    fn account_options(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in self.records.iter().filter(|r| self.provider.as_deref().is_none_or(|id| r.provider_id == id)) {
            if let Some(label) = &r.credential_label
                && !out.contains(label)
            {
                out.push(label.clone());
            }
        }
        out.sort();
        out
    }

    pub fn provider_label(&self) -> String {
        self.provider
            .as_ref()
            .and_then(|id| self.report.providers.iter().find(|p| &p.provider_id == id).map(|p| p.name.clone()))
            .unwrap_or_else(|| "All providers".into())
    }

    pub fn account_label(&self) -> String {
        self.account.clone().unwrap_or_else(|| "All accounts".into())
    }

    /// Drop a provider/account the current data does not offer. An account label is scoped to a
    /// provider, so it never survives a provider change.
    pub fn reconcile_filters(&mut self) {
        if let Some(p) = &self.provider
            && !self.report.providers.iter().any(|x| &x.provider_id == p)
        {
            self.provider = None;
            self.account = None;
        }
        if let Some(a) = &self.account
            && !self.account_options().contains(a)
        {
            self.account = None;
        }
    }

    fn cycle_provider(&mut self) {
        let options = self.provider_options();
        self.provider = next_in_cycle(&self.provider, &options);
        // Account labels belong to one provider; keeping one would blank the page.
        self.account = None;
        self.selected = 0;
    }

    fn cycle_account(&mut self) {
        let options = self.account_options();
        if options.is_empty() {
            return;
        }
        self.account = next_in_cycle(&self.account, &options);
        self.selected = 0;
    }

    pub fn rows_len(&self) -> usize {
        self.rows().len()
    }

    fn rows(&self) -> Vec<Row> {
        let (report, buckets) = self.filtered();
        rows_of(&report, &buckets, self.metric, self.by_day)
    }
}

/// All -> each option -> All.
fn next_in_cycle(current: &Option<String>, options: &[String]) -> Option<String> {
    match current.as_ref().and_then(|c| options.iter().position(|o| o == c)) {
        None => options.first().cloned(),
        Some(i) => options.get(i + 1).cloned(),
    }
}

/// One line of the breakdown table. The metric only decides the sort order and the share basis; the
/// table always prints the row's real cost and its real tokens, so a Tokens view cannot put a token
/// count in the `$` column.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The hit/action key (`provider/model` for a model row, the bucket label for a day row).
    pub key: String,
    /// What the table prints in the name column.
    pub label: String,
    pub cost: f64,
    pub tokens: u64,
}

impl Row {
    /// The metric's own value for the row: what the share and the sort are computed from.
    fn value(&self, metric: Metric) -> f64 {
        if metric == Metric::Cost { self.cost } else { self.tokens as f64 }
    }
}

fn rows_of(report: &UsageReport, buckets: &[DayBucket], metric: Metric, by_day: bool) -> Vec<Row> {
    if by_day {
        // Newest first: a day series reads as a timeline, so the metric only moves the share basis.
        return buckets
            .iter()
            .rev()
            .map(|b| Row { key: b.date.clone(), label: b.date.clone(), cost: b.cost, tokens: b.tokens.total() })
            .collect();
    }
    let mut by_model: BTreeMap<String, (String, TokenTotals, f64)> = BTreeMap::new();
    for p in &report.providers {
        for m in &p.models {
            let e = by_model.entry(m.model_id.clone()).or_insert_with(|| (format!("{}/{}", p.provider_id, m.model_id), TokenTotals::default(), 0.0));
            e.1.add(&m.tokens);
            e.2 += m.cost;
        }
    }
    let mut rows: Vec<Row> = by_model
        .into_values()
        .map(|(key, tokens, cost)| Row { label: key.rsplit('/').next().unwrap_or(&key).to_string(), key, cost, tokens: tokens.total() })
        .collect();
    rows.sort_by(|a, b| b.value(metric).total_cmp(&a.value(metric)));
    rows
}

/// What a key means to the app (the app owns navigation between dialogs).
#[derive(Debug, PartialEq)]
pub enum Key {
    None,
    Close,
    Refresh,
    Run(String),
}

pub fn handle_key(v: &mut UsageView, s: &Stroke) -> Key {
    let rows = v.rows().len();
    match s.name.as_str() {
        "escape" => Key::Close,
        "r" if s.ctrl => Key::Refresh,
        "up" | "k" => {
            v.selected = v.selected.saturating_sub(1);
            Key::None
        }
        "down" | "j" => {
            v.selected = (v.selected + 1).min(rows.saturating_sub(1));
            Key::None
        }
        "tab" => {
            v.metric = match v.metric {
                Metric::Cost => Metric::Tokens,
                Metric::Tokens => Metric::Limits,
                Metric::Limits => Metric::Cost,
            };
            Key::None
        }
        "d" => {
            v.by_day = !v.by_day;
            v.selected = 0;
            Key::None
        }
        "p" => {
            v.cycle_provider();
            Key::None
        }
        "c" => {
            v.cycle_account();
            Key::None
        }
        "1" | "2" | "3" | "4" => {
            v.range = s.name.parse::<usize>().unwrap_or(1).saturating_sub(1);
            Key::Refresh
        }
        "return" if v.metric != Metric::Limits => {
            v.rows().get(v.selected).map(|r| Key::Run(format!("row:{}", r.key))).unwrap_or(Key::None)
        }
        _ => Key::None,
    }
}

fn write(buf: &mut Buffer, panel: Rect, x: i32, y: i32, text: &str, style: Style) {
    for (i, ch) in text.chars().enumerate() {
        let (px, py) = (x + i as i32, y);
        if px < panel.x as i32 || px >= panel.right() as i32 || py < panel.y as i32 || py >= panel.bottom() as i32 {
            continue;
        }
        buf[(px as u16, py as u16)].reset();
        put(buf, px as u16, py as u16, &ch.to_string(), style, 1);
    }
}

fn compact(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

fn money(n: f64) -> String {
    format!("${n:.2}")
}

/// The x-axis tick for a bucket label: `11-22` for a day (`YYYY-MM-DD`), `14:00` for an hour
/// (`YYYY-MM-DD HH:00`). Falls back to the whole label when it has no date prefix.
fn x_label(date: &str) -> &str {
    match date.len() {
        16 => &date[11..],
        10 => &date[5..],
        _ => date,
    }
}

/// Draw the dashboard. Returns the panel and clickable toggles/rows as dialog actions.
pub fn render(buf: &mut Buffer, area: Rect, v: &UsageView, base: &Theme) -> (Rect, Vec<(Rect, DialogHit)>) {
    let t = base.dialog();
    let w = 116u16.min(area.width.saturating_sub(2)).max(60);
    let h = 38u16.min(area.height.saturating_sub(2)).max(14);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 4;
    let panel = Rect::new(x, y, w, h);
    fill(buf, panel, t.background.base.tui());
    let mut hits = Vec::new();
    let left = x + 2;
    let inner = (w as usize).saturating_sub(4);
    let base_style = Style::default().fg(t.text.base.tui());
    let muted = Style::default().fg(t.text.muted.tui());
    let title = Style::default().fg(t.text.base.tui()).add_modifier(Modifier::BOLD);
    let accent = t.background.action.primary.focused;
    let active = Style::default().fg(accent.tui()).add_modifier(Modifier::BOLD);
    let row0 = y + 1;

    // ---- header --------------------------------------------------------------------------------
    write(buf, panel, left as i32, row0 as i32, "Usage", title);
    // The header states the filters that are actually applied; both carets are keys `p` / `c`.
    let header = format!("·  {} ▾ / {} ▾", v.provider_label(), v.account_label());
    write(buf, panel, left as i32 + 7, row0 as i32, &header, muted);
    // Right-hand toggles: ranges, then metric. Exactly one of each group is active.
    let mut rx = x + w - 2;
    for (i, m) in [Metric::Cost, Metric::Tokens, Metric::Limits].into_iter().enumerate().rev() {
        let label = m.label();
        let width = sw(label) as u16 + 3;
        rx = rx.saturating_sub(width);
        let style = if v.metric == m { active } else { muted };
        write(buf, panel, rx as i32, (row0 + 1) as i32, &format!("[ {label} ]"), style);
        hits.push((Rect::new(rx, row0 + 1, width, 1), DialogHit::Action(format!("metric:{}", i))));
        rx = rx.saturating_sub(1);
    }
    for (i, (label, _)) in RANGES.iter().enumerate().rev() {
        let width = sw(label) as u16 + 3;
        rx = rx.saturating_sub(width);
        let style = if v.range == i { active } else { muted };
        write(buf, panel, rx as i32, (row0 + 1) as i32, &format!("[ {label} ]"), style);
        hits.push((Rect::new(rx, row0 + 1, width, 1), DialogHit::Action(format!("range:{i}"))));
        rx = rx.saturating_sub(1);
    }
    write(buf, panel, left as i32, (row0 + 2) as i32, &"─".repeat(inner), muted);

    if v.metric == Metric::Limits {
        render_limits(buf, panel, v, left, row0 + 4, base_style, muted, active, &mut hits);
        write(buf, panel, left as i32, (panel.bottom() - 2) as i32, LIMITS_HINT, muted);
        return (panel, hits);
    }

    // ---- two columns ---------------------------------------------------------------------------
    let (report, buckets) = v.filtered();
    let cache = v.cache();
    let body_y = row0 + 4;
    let left_w = (inner as u16 * 40 / 100).max(28);
    let right_x = left + left_w + 2;
    let right_w = w.saturating_sub(left_w + 6);
    let big = if v.metric == Metric::Cost { money(report.cost) } else { compact(report.tokens.total()) };
    write(buf, panel, left as i32, body_y as i32, &big, title);
    write(buf, panel, left as i32, (body_y + 2) as i32, &format!("{} sessions", report.sessions), muted);
    for (i, p) in report.providers.iter().take(6).enumerate() {
        let y = body_y + 4 + i as u16 * 3;
        if y + 2 >= panel.bottom() - 12 {
            break;
        }
        write(buf, panel, left as i32, y as i32, &format!("• {}", p.name), base_style);
        let ratio = cache.by_provider.iter().find(|g| g.key == p.provider_id).and_then(|g| g.cache.hit_ratio);
        let cache_note = ratio.map(|r| format!(" · {:.0}% cache", r * 100.0)).unwrap_or_default();
        write(buf, panel, left as i32 + 2, (y + 1) as i32, &format!("{} sessions · {}{cache_note}", p.sessions, compact(p.tokens.total())), muted);
        let share = if report.tokens.total() == 0 { 0.0 } else { p.tokens.total() as f64 / report.tokens.total() as f64 * 100.0 };
        write(buf, panel, left as i32 + 2, (y + 2) as i32, &format!("{share:.0}% of tokens · {}", money(p.cost)), muted);
    }

    write(buf, panel, right_x as i32, body_y as i32, if v.hourly { "Hourly processed tokens" } else { "Daily processed tokens" }, title);
    let series: Vec<(String, f64)> = buckets.iter().map(|b| (b.date.clone(), b.tokens.total() as f64)).collect();
    let max = chart::axis_max(series.iter().map(|(_, n)| *n).fold(0.0, f64::max));
    let chart_top = body_y + 2;
    let chart_h = 9u16.min(panel.bottom().saturating_sub(chart_top + 4));
    // Y axis: top value, half and 0, next to the plot so the labels never overlap it. Tick labels are
    // offset from the plot's own column so a 60-wide plot still gets readable numbers.
    let axis_w = compact(max as u64).len().max(1) as u16;
    let plot_x = right_x + axis_w + 1;
    let plot = Rect::new(plot_x, chart_top, right_w.saturating_sub(axis_w + 1), chart_h);
    for (frac, value) in [(0.0f64, max), (0.5, max / 2.0), (1.0, 0.0)] {
        let ry = chart_top + (chart_h.saturating_sub(1) as f64 * frac).round() as u16;
        let label = compact(value.round() as u64);
        write(buf, panel, right_x as i32, ry as i32, &label, muted);
    }
    chart::draw(buf, plot, &series, max, t.text.action.primary.focused, t.background.action.primary.focused);
    if !series.is_empty() {
        // Four evenly spaced x ticks at most, deduped: the bucket's own label, clipped to the tick's room.
        // A day reads `11-22` (`get(5..)`), an hour `14:00`, so both stay readable.
        let span = plot.width as usize;
        let mut ticks: Vec<usize> = Vec::new();
        for i in 0..3 {
            let idx = if i == 2 { series.len() - 1 } else { i * series.len() / 2 };
            if !ticks.contains(&idx) {
                ticks.push(idx);
            }
        }
        let tick_w = (span / ticks.len().max(1)) as u16;
        for (i, idx) in ticks.iter().enumerate() {
            let raw = &series[*idx].0;
            let label = x_label(raw);
            let tx = plot.x + (i as u16 * tick_w);
            write(buf, panel, tx as i32, (chart_top + chart_h) as i32, &truncate(label, tick_w.max(1) as usize), muted);
        }
    }

    // ---- totals strip --------------------------------------------------------------------------
    let strip_y = body_y + 15;
    // A cache field is only shown when a cache token was reported: a provider that reports none
    // must read as nothing, never as a zero.
    let cached_input = if cache.reported() {
        format!("{}r {}w", compact(cache.overall.read), compact(cache.overall.write))
    } else {
        "—".into()
    };
    let cache_savings = match (cache.overall.hit_ratio, v.savings()) {
        (Some(ratio), Some(savings)) => format!("{:.0}% · {}", ratio * 100.0, money(savings)),
        (Some(ratio), None) => format!("{:.0}% · —", ratio * 100.0),
        (None, _) => "—".into(),
    };
    let cols = [
        ("Processed tokens", compact(report.tokens.total())),
        ("Cached input", cached_input),
        ("Uncached input", compact(report.tokens.input)),
        ("Output", compact(report.tokens.output + report.tokens.reasoning)),
        ("Cache savings", cache_savings),
    ];
    let col_w = inner / cols.len();
    for (i, (label, value)) in cols.iter().enumerate() {
        let cx = left + i as u16 * col_w as u16;
        write(buf, panel, cx as i32, strip_y as i32, label, muted);
        write(buf, panel, cx as i32, (strip_y + 1) as i32, value, base_style);
    }
    write(buf, panel, left as i32, (strip_y + 3) as i32, "Tokens by type", title);
    let bar_y = strip_y + 5;
    let parts = [
        (report.tokens.input, t.text.feedback.warning.base),
        (report.tokens.cache_read, t.text.feedback.success.base),
        (report.tokens.output + report.tokens.reasoning, t.background.action.primary.focused),
    ];
    let sum: u64 = parts.iter().map(|(n, _)| *n).sum();
    let mut bx = left;
    for (n, color) in parts {
        let cells = if sum == 0 { 0 } else { (n as usize * inner) / sum as usize };
        for i in 0..cells {
            let px = bx + i as u16;
            buf[(px, bar_y)].reset();
            put(buf, px, bar_y, "▄", Style::default().fg(color.tui()), 1);
        }
        bx += cells as u16;
    }
    let legend = [("Input", t.text.feedback.warning.base), ("Cache read", t.text.feedback.success.base), ("Output", t.background.action.primary.focused)];
    let mut lx = left;
    for (label, color) in legend {
        buf[(lx, bar_y + 2)].reset();
        put(buf, lx, bar_y + 2, "■", Style::default().fg(color.tui()), 1);
        write(buf, panel, (lx + 2) as i32, (bar_y + 2) as i32, label, muted);
        lx += sw(label) as u16 + 5;
    }

    // ---- breakdown -----------------------------------------------------------------------------
    let table_y = bar_y + 4;
    write(buf, panel, left as i32, table_y as i32, "Breakdown", title);
    let toggle_x = x + w - 2 - 16;
    // The day toggle follows the series: the 24h range is bucketed per hour, so it breaks down by hour.
    let day_label = if v.hourly { "Hour" } else { "Day" };
    for (i, label) in ["Model", day_label].iter().enumerate() {
        let style = if v.by_day == (i == 1) { active } else { muted };
        write(buf, panel, (toggle_x + i as u16 * 9) as i32, table_y as i32, &format!("[ {label} ]"), style);
        hits.push((Rect::new(toggle_x + i as u16 * 9, table_y, 8, 1), DialogHit::Action(format!("by:{}", i))));
    }
    let head = if !v.by_day {
        "MODEL"
    } else if v.hourly {
        "HOUR"
    } else {
        "DAY"
    };
    let header = format!("{:<3} {:<38} {:>10} {:>9} {:>10}", "#", head, "COST", "SHARE", "TOKENS");
    write(buf, panel, left as i32, (table_y + 2) as i32, &header, muted);
    let rows = rows_of(&report, &buckets, v.metric, v.by_day);
    let basis = if v.metric == Metric::Cost { report.cost } else { report.tokens.total() as f64 };
    for (i, row) in rows.iter().enumerate().take((panel.bottom().saturating_sub(table_y + 4)) as usize) {
        let ry = table_y + 3 + i as u16;
        // The share follows the selected metric; the two value columns never do, so `COST` is always
        // money and `TOKENS` always tokens whatever is being sorted by.
        let share = if basis == 0.0 { 0.0 } else { row.value(v.metric) / basis * 100.0 };
        let line = format!("{:<3} {:<38} {:>10} {:>8.1}% {:>10}", i + 1, truncate(&row.label, 38), money(row.cost), share, compact(row.tokens));
        let style = if i == v.selected { active } else { base_style };
        write(buf, panel, left as i32, ry as i32, &line, style);
        if i == v.selected {
            hits.push((Rect::new(left, ry, w.saturating_sub(4), 1), DialogHit::Action(format!("row:{}", row.key))));
        }
    }
    write(buf, panel, left as i32, (panel.bottom() - 2) as i32, FOOTER_HINT, muted);
    (panel, hits)
}

fn render_limits(
    buf: &mut Buffer,
    panel: Rect,
    v: &UsageView,
    left: u16,
    top: u16,
    normal: Style,
    muted: Style,
    active: Style,
    hits: &mut Vec<(Rect, DialogHit)>,
) {
    write(buf, panel, left as i32, top as i32, "Connected providers", active);
    // The same provider/account filter as the analytics columns: a legend that ignores it would
    // list providers the header says are excluded.
    let (report, _) = v.filtered();
    for (i, p) in report.providers.iter().enumerate() {
        let y = top + 2 + i as u16 * 3;
        if y + 2 >= panel.bottom() - 3 {
            break;
        }
        write(buf, panel, left as i32, y as i32, &format!("• {}", p.name), normal);
        let account = if p.provider_id == UNATTRIBUTED_PROVIDER {
            "unattributed".to_string()
        } else if p.account_labels.is_empty() {
            "connected".to_string()
        } else {
            p.account_labels.join(", ")
        };
        write(buf, panel, (left + 2) as i32, (y + 1) as i32, &format!("{account} · {} sessions · {} tokens · {}", p.sessions, compact(p.tokens.total()), money(p.cost)), muted);
        let quota = p
            .quota
            .as_ref()
            .map(|q| format!("{} — {}", q.label, q.detail.clone().unwrap_or_default()))
            .unwrap_or_else(|| "no quota reported by this provider · recorded usage only".into());
        write(buf, panel, (left + 2) as i32, (y + 2) as i32, &quota, if p.quota.is_some() { active } else { muted });
        hits.push((Rect::new(left, y, panel.width.saturating_sub(4), 1), DialogHit::Action(format!("row:{}", p.provider_id))));
    }
}

fn truncate(s: &str, w: usize) -> String {
    if sw(s) <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = sw(&c.to_string());
        if used + cw > w.saturating_sub(1) {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn view() -> UsageView {
        let report: UsageReport = serde_json::from_value(serde_json::json!({
            "providers": [{
                "provider_id": "opencode", "name": "OpenCode Console", "account_labels": ["Acme"],
                "sessions": 12, "requests": 45, "tokens": {"input": 1000, "output": 200, "reasoning": 0, "cacheRead": 300, "cacheWrite": 0},
                "cost": 12.34, "connected": true, "models": [{
                    "provider_id": "opencode", "model_id": "sol", "sessions": 12, "requests": 45,
                    "tokens": {"input": 1000, "output": 200, "reasoning": 0, "cacheRead": 300, "cacheWrite": 0}, "cost": 12.34
                }]
            }],
            "sessions": 12, "tokens": {"input": 1000, "output": 200, "reasoning": 0, "cacheRead": 300, "cacheWrite": 0},
            "cost": 12.34, "cache_savings": 0.75
        }))
        .unwrap();
        let buckets: Vec<DayBucket> = serde_json::from_value(serde_json::json!([
            {"date":"2026-11-18","start":0,"end":1,"sessions":2,"tokens":{"input":100,"output":20,"reasoning":0,"cacheRead":10,"cacheWrite":0},"cost":1.0},
            {"date":"2026-11-19","start":1,"end":2,"sessions":0,"tokens":{"input":0,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":0.0},
            {"date":"2026-11-20","start":2,"end":3,"sessions":10,"tokens":{"input":900,"output":180,"reasoning":0,"cacheRead":290,"cacheWrite":0},"cost":11.34}
        ]))
        .unwrap();
        let records = vec![UsageRecord {
            provider_id: "opencode".into(),
            model_id: "sol".into(),
            session_id: "s1".into(),
            time_created: 2,
            credential_label: Some("Acme".into()),
            tokens: TokenTotals { input: 1000, output: 200, cache_read: 300, ..Default::default() },
            cost: 12.34,
        }];
        UsageView::new(report, buckets, false, records, std::collections::HashMap::new())
    }

    /// The rendered grid at 120x40, one string per row.
    fn grid(v: &UsageView) -> Vec<String> {
        let theme = crate::theme::Theme::default();
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|f| {
            let area = f.area();
            render(f.buffer_mut(), area, v, &theme);
        })
        .unwrap();
        let buf = term.backend().buffer();
        (0..40).map(|y| (0..120).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect()
    }

    #[test]
    fn the_header_names_the_active_provider_and_account() {
        let mut v = view();
        let text = grid(&v).join("\n");
        assert!(text.contains("All providers ▾ / All accounts ▾"), "{text}");
        assert!(!text.contains("All environments"), "{text}");
        let _ = handle_key(&mut v, &Stroke::key("p"));
        let text = grid(&v).join("\n");
        assert!(text.contains("OpenCode Console ▾ / All accounts ▾"), "{text}");
        let _ = handle_key(&mut v, &Stroke::key("c"));
        let text = grid(&v).join("\n");
        assert!(text.contains("OpenCode Console ▾ / Acme ▾"), "{text}");
    }

    #[test]
    fn the_provider_filter_narrows_the_totals_and_the_legend() {
        let report: UsageReport = serde_json::from_value(serde_json::json!({
            "providers": [
                {"provider_id":"opencode","name":"OpenCode Console","account_labels":["Acme"],
                 "sessions":1,"requests":1,"tokens":{"input":1000,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},
                 "cost":10.0,"connected":true,
                 "models":[{"provider_id":"opencode","model_id":"sol","credential_label":"Acme","sessions":1,"requests":1,
                            "tokens":{"input":1000,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":10.0}]},
                {"provider_id":"anthropic","name":"Anthropic","account_labels":["personal"],
                 "sessions":1,"requests":1,"tokens":{"input":500,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},
                 "cost":2.0,"connected":true,
                 "models":[{"provider_id":"anthropic","model_id":"sonnet","credential_label":"personal","sessions":1,"requests":1,
                            "tokens":{"input":500,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":2.0}]}
            ],
            "sessions":2,"tokens":{"input":1500,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":12.0
        }))
        .unwrap();
        let rec = |provider: &str, model: &str, label: &str, input: u64, cost: f64| UsageRecord {
            provider_id: provider.into(),
            model_id: model.into(),
            session_id: format!("{provider}-s"),
            time_created: 1,
            credential_label: Some(label.into()),
            tokens: TokenTotals { input, ..Default::default() },
            cost,
        };
        let records = vec![rec("opencode", "sol", "Acme", 1000, 10.0), rec("anthropic", "sonnet", "personal", 500, 2.0)];
        let mut v = UsageView::new(report, vec![], false, records, std::collections::HashMap::new());
        let _ = handle_key(&mut v, &Stroke::key("p"));
        let text = grid(&v).join("\n");
        assert!(text.contains("OpenCode Console"), "{text}");
        assert!(!text.contains("Anthropic"), "the legend only lists the filtered provider: {text}");
        // The big total is the filtered one, not the $12.00 of both providers.
        assert!((v.filtered().0.cost - 10.0).abs() < 1e-9);
        assert_eq!(v.filtered().0.tokens.total(), 1000);
        assert_eq!(v.filtered().0.sessions, 1);
        assert_eq!(v.rows().len(), 1);
        // Cycling again reaches the next provider, then All.
        let _ = handle_key(&mut v, &Stroke::key("p"));
        assert_eq!(v.provider.as_deref(), Some("anthropic"));
        assert_eq!(v.filtered().0.sessions, 1);
        let _ = handle_key(&mut v, &Stroke::key("p"));
        assert!(v.provider.is_none());
        assert_eq!(v.filtered().0.sessions, 2);
    }

    #[test]
    fn the_account_filter_drops_rows_with_no_credential_label() {
        let report: UsageReport = serde_json::from_value(serde_json::json!({
            "providers": [{"provider_id":"opencode","name":"OpenCode Console","account_labels":["Acme","Work"],
                "sessions":3,"requests":3,"tokens":{"input":1500,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},
                "cost":3.0,"connected":true,
                "models":[
                    {"provider_id":"opencode","model_id":"sol","credential_label":"Acme","sessions":1,"requests":1,
                     "tokens":{"input":1000,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":2.0},
                    {"provider_id":"opencode","model_id":"opus","credential_label":"Work","sessions":1,"requests":1,
                     "tokens":{"input":400,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":0.9},
                    {"provider_id":"opencode","model_id":"sonnet","sessions":1,"requests":1,
                     "tokens":{"input":100,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":0.1}
                ]}],
            "sessions":3,"tokens":{"input":1500,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":3.0
        }))
        .unwrap();
        let labelled = UsageRecord {
            provider_id: "opencode".into(),
            model_id: "sol".into(),
            session_id: "s1".into(),
            time_created: 1,
            credential_label: Some("Acme".into()),
            tokens: TokenTotals { input: 1000, ..Default::default() },
            cost: 2.0,
        };
        let unlabelled = UsageRecord {
            model_id: "sonnet".into(),
            session_id: "s3".into(),
            credential_label: None,
            tokens: TokenTotals { input: 100, ..Default::default() },
            cost: 0.1,
            ..labelled.clone()
        };
        let mut v = UsageView::new(report, vec![], false, vec![labelled, unlabelled], std::collections::HashMap::new());
        // All -> Acme.
        let _ = handle_key(&mut v, &Stroke::key("c"));
        assert_eq!(v.account.as_deref(), Some("Acme"));
        let (report, _) = v.filtered();
        assert_eq!(report.tokens.input, 1000, "the unlabelled row is excluded");
        assert_eq!(report.sessions, 1);
        assert_eq!(v.rows().len(), 1);
        let text = grid(&v).join("\n");
        assert!(text.contains("Acme ▾"), "{text}");
        assert!(!text.contains("sonnet"), "the unlabelled model is gone: {text}");
    }

    #[test]
    fn a_provider_without_labelled_records_leaves_the_account_filter_alone() {
        let report: UsageReport = serde_json::from_value(serde_json::json!({
            "providers": [{"provider_id":"groq","name":"Groq","account_labels":[],
                "sessions":1,"requests":1,"tokens":{"input":10,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},
                "cost":0.1,"connected":false,
                "models":[{"provider_id":"groq","model_id":"llama","sessions":1,"requests":1,
                           "tokens":{"input":10,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":0.1}]}],
            "sessions":1,"tokens":{"input":10,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":0.1
        }))
        .unwrap();
        let records = vec![UsageRecord {
            provider_id: "groq".into(),
            model_id: "llama".into(),
            session_id: "s1".into(),
            time_created: 1,
            credential_label: None,
            tokens: TokenTotals { input: 10, ..Default::default() },
            cost: 0.1,
        }];
        let mut v = UsageView::new(report, vec![], false, records, std::collections::HashMap::new());
        let _ = handle_key(&mut v, &Stroke::key("c"));
        assert!(v.account.is_none(), "no labelled account to cycle to");
        assert_eq!(v.rows().len(), 1, "the page is not blanked");
        let text = grid(&v).join("\n");
        assert!(text.contains("All accounts ▾"), "{text}");
        assert!(text.contains("Groq"), "{text}");
    }

    /// HO-38: auxiliary spend that could not be attributed is labelled as such in the Limits view,
    /// not shown as a connected account.
    #[test]
    fn an_unattributed_provider_is_labelled_in_the_limits_view() {
        let report: UsageReport = serde_json::from_value(serde_json::json!({
            "providers": [{
                "provider_id": "unattributed", "name": "Unattributed", "account_labels": [],
                "sessions": 1, "requests": 2,
                "tokens": {"input": 100, "output": 0, "reasoning": 0, "cacheRead": 0, "cacheWrite": 0},
                "cost": 0.3, "connected": false, "models": []
            }],
            "sessions": 1,
            "tokens": {"input": 100, "output": 0, "reasoning": 0, "cacheRead": 0, "cacheWrite": 0},
            "cost": 0.3
        }))
        .unwrap();
        let records = vec![UsageRecord {
            provider_id: "unattributed".into(),
            model_id: String::new(),
            session_id: "s1".into(),
            time_created: 1,
            credential_label: None,
            tokens: TokenTotals { input: 100, ..Default::default() },
            cost: 0.3,
        }];
        let mut v = UsageView::new(report, vec![], false, records, std::collections::HashMap::new());
        v.metric = Metric::Limits;
        let text = grid(&v).join("\n");
        assert!(text.contains("unattributed"), "{text}");
        assert!(!text.contains("connected ·"), "the bucket is not an account: {text}");
    }

    /// HO-10: the strip shows the raw cache fields beside the hit ratio, and a provider that
    /// reported no cache token shows nothing rather than a zero.
    #[test]
    fn the_cache_ratio_is_shown_with_its_raw_fields() {
        let report = UsageReport {
            providers: vec![],
            sessions: 1,
            tokens: TokenTotals { input: 131, cache_read: 384, ..Default::default() },
            cost: 0.0,
            cache_savings: None,
        };
        let records = vec![UsageRecord {
            provider_id: "p".into(),
            model_id: "m".into(),
            session_id: "s1".into(),
            time_created: 1,
            credential_label: None,
            tokens: TokenTotals { input: 131, cache_read: 384, ..Default::default() },
            cost: 0.0,
        }];
        let v = UsageView::new(report, vec![], false, records, std::collections::HashMap::new());
        assert_eq!(v.cache().overall.hit_ratio, Some(384.0 / 515.0));
        let text = grid(&v).join("\n");
        assert!(text.contains("384r 0w"), "{text}");
        assert!(text.contains("75%"), "{text}");

        let bare = UsageView::new(
            UsageReport { providers: vec![], sessions: 1, tokens: TokenTotals { input: 500, ..Default::default() }, cost: 0.0, cache_savings: None },
            vec![],
            false,
            vec![UsageRecord {
                provider_id: "q".into(),
                model_id: "n".into(),
                session_id: "s2".into(),
                time_created: 1,
                credential_label: None,
                tokens: TokenTotals { input: 500, ..Default::default() },
                cost: 0.0,
            }],
            std::collections::HashMap::new(),
        );
        assert_eq!(bare.cache().overall.hit_ratio, None, "nothing reported is not a zero ratio");
        let text = grid(&bare).join("\n");
        assert!(!text.contains("0r 0w"), "{text}");
    }

    #[test]
    fn renders_a_dashboard_into_a_buffer() {        let theme = crate::theme::Theme::default();
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let v = view();
        let mut hits = Vec::new();
        term.draw(|f| {
            let area = f.area();
            let (panel, h) = render(f.buffer_mut(), area, &v, &theme);
            assert_eq!(panel.width, 116);
            hits = h;
        })
        .unwrap();
        let text = term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>();
        assert!(text.contains("Daily processed tokens"));
        assert!(text.contains("Processed tokens"));
        assert!(text.contains("Cache savings"));
        assert!(text.contains("Breakdown"));
        assert!(text.contains("OpenCode Console"));
        assert!(hits.iter().any(|(_, h)| matches!(h, DialogHit::Action(a) if a == "row:opencode/sol")));
    }

    /// Prints the real rendered grid at 120x40 for the handoff report (`cargo test ... -- --nocapture`).
    #[test]
    fn dump_dashboard_at_120x40() {
        let theme = crate::theme::Theme::default();
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let v = view();
        term.draw(|f| {
            let area = f.area();
            render(f.buffer_mut(), area, &v, &theme);
        })
        .unwrap();
        let buf = term.backend().buffer();
        for y in 0..40 {
            let row: String = (0..120).map(|x| buf[(x, y)].symbol().to_string()).collect();
            println!("{:02}|{}|", y, row.trim_end());
        }
    }

    #[test]
    fn keys_change_view_state() {
        let mut v = view();
        let _ = handle_key(&mut v, &Stroke::key("tab"));
        assert_eq!(v.metric, Metric::Limits);
        let _ = handle_key(&mut v, &Stroke::key("tab"));
        assert_eq!(v.metric, Metric::Cost);
        let _ = handle_key(&mut v, &Stroke::key("tab"));
        assert_eq!(v.metric, Metric::Tokens);
        let _ = handle_key(&mut v, &Stroke::key("3"));
        assert_eq!(v.range, 2);
        let _ = handle_key(&mut v, &Stroke::key("d"));
        assert!(v.by_day);
        match handle_key(&mut v, &Stroke::key("return")) {
            Key::Run(a) => assert!(a.starts_with("row:")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn p_cycles_through_every_provider_and_back_to_all() {
        let report: UsageReport = serde_json::from_value(serde_json::json!({
            "providers": [
                {"provider_id":"opencode","name":"OpenCode Console","account_labels":[],
                 "sessions":1,"requests":1,"tokens":{"input":100,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},
                 "cost":2.0,"connected":true,
                 "models":[{"provider_id":"opencode","model_id":"sol","sessions":1,"requests":1,
                            "tokens":{"input":100,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":2.0}]},
                {"provider_id":"anthropic","name":"Anthropic","account_labels":[],
                 "sessions":1,"requests":1,"tokens":{"input":50,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},
                 "cost":1.0,"connected":true,
                 "models":[{"provider_id":"anthropic","model_id":"sonnet","sessions":1,"requests":1,
                            "tokens":{"input":50,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":1.0}]}
            ],
            "sessions":2,"tokens":{"input":150,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0},"cost":3.0
        }))
        .unwrap();
        let mut v = UsageView::new(report, vec![], false, vec![], std::collections::HashMap::new());
        assert_eq!(v.rows().len(), 2);
        assert_eq!(v.provider_label(), "All providers");
        let _ = handle_key(&mut v, &Stroke::key("p"));
        assert_eq!(v.provider.as_deref(), Some("opencode"));
        assert_eq!(v.rows().len(), 1);
        assert_eq!(v.provider_label(), "OpenCode Console");
        let _ = handle_key(&mut v, &Stroke::key("p"));
        assert_eq!(v.provider.as_deref(), Some("anthropic"));
        assert_eq!(v.rows().len(), 1);
        let _ = handle_key(&mut v, &Stroke::key("p"));
        assert!(v.provider.is_none(), "back to All providers");
        assert_eq!(v.rows().len(), 2);
    }

    #[test]
    fn changing_the_provider_clears_an_account_selection() {
        let mut v = view();
        let _ = handle_key(&mut v, &Stroke::key("c"));
        assert_eq!(v.account.as_deref(), Some("Acme"));
        // `p` moves to a provider whose rows are not Acme's; keeping the label would blank the page.
        let _ = handle_key(&mut v, &Stroke::key("p"));
        assert!(v.account.is_none());
        assert!(!v.rows().is_empty());
    }

    #[test]
    fn a_breakdown_row_keeps_its_own_cost_and_tokens_under_every_metric() {
        let mut v = view();
        // The model row: cost 12.34, 1500 tokens. The metric must not swap the two columns.
        for metric in [Metric::Tokens, Metric::Cost] {
            v.metric = metric;
            let rows = v.rows();
            let row = rows.iter().find(|r| r.label == "sol").unwrap_or_else(|| panic!("{rows:?}"));
            assert_eq!(row.label, "sol");
            assert_eq!(row.key, "opencode/sol");
            assert!((row.cost - 12.34).abs() < 1e-9, "{metric:?}");
            assert_eq!(row.tokens, 1500, "{metric:?}");
        }
        // The tokens metric sorts by tokens and shares by tokens; the cost metric uses cost.
        v.metric = Metric::Tokens;
        assert_eq!(v.rows()[0].tokens, 1500);
        // Day view: same rule, with the buckets' real cost.
        v.by_day = true;
        let rows = v.rows();
        assert_eq!(rows.len(), 3);
        let day = rows.iter().find(|r| r.label == "2026-11-20").expect("the expensive day");
        assert!((day.cost - 11.34).abs() < 1e-9);
        assert_eq!(day.tokens, 900 + 180 + 290);
        // Newest day first, so the table reads as a timeline.
        assert_eq!(rows.first().map(|r| r.label.as_str()), Some("2026-11-20"));
    }



    #[test]
    fn an_hourly_series_renders_clock_ticks_and_hourly_day_rows() {
        let mut v = view();
        v.hourly = true;
        v.buckets = vec![
            DayBucket { date: "2026-11-23 13:00".into(), start: 0, end: 1, sessions: 1, tokens: TokenTotals { input: 100, ..Default::default() }, cost: 1.0 },
            DayBucket { date: "2026-11-23 14:00".into(), start: 1, end: 2, sessions: 1, tokens: TokenTotals { input: 200, ..Default::default() }, cost: 2.0 },
        ];
        let text = grid(&v).join("\n");
        assert!(text.contains("Hourly processed tokens"), "{text}");
        assert!(!text.contains("Daily processed tokens"), "{text}");
        assert!(text.contains(":00"), "the axis ticks read as a clock time: {text}");
        // The breakdown's day view prints an hour label, and both values stay in their own columns.
        v.by_day = true;
        let text = grid(&v).join("\n");
        assert!(text.contains("2026-11-23 14:00"), "{text}");
        assert!(text.contains("$2.00"), "the hour's cost, not its token count: {text}");
        assert_eq!(x_label("2026-11-23"), "11-23");
        assert_eq!(x_label("2026-11-23 14:00"), "14:00");
    }
}
