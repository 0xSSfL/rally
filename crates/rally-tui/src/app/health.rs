//! `/health`: the provider health registry (`~/.local/state/rally/health.json`) as a read-only view.
//!
//! The router keeps one record per provider/account/model in `rally_core::health`: what it last saw
//! (`ok`, `rate_limited`, …), until when it will skip that key, how many failures it took and the
//! error kind behind the last one. This dialog renders that file so the question "what does rally
//! think is available right now, and why" has an answer in the TUI.
//!
//! The view never calls a provider and never writes the registry — it loads the same file the
//! router loads and draws it. It is only meaningful on the machine that recorded it, so a remote
//! location shows `unknown (remote)` rather than reading this machine's file and presenting it as
//! the peer's state (`AGENTS.md`: rally owns its data; a peer's file is not ours to speak for).

use super::App;
use crate::theme::Theme;
use crate::ui::dialog::{DIALOG_INSET, Dialog, Footer, FooterItem, Size, TextDialog};
use crate::ui::text::*;
use crate::util::locale;
use rally_core::health::{FailoverEvent, Health, Record, State};

/// The dialog's purpose id, `health.show`'s command id and the `/health` slashed name.
pub const PURPOSE: &str = "health";

// Column widths of the table (the last column takes whatever is left, so it alone is unpadded).
const INDENT: usize = 2;
/// Blank cells between two columns, so a full-width value never touches its neighbour.
const GAP: usize = 2;
const ACCOUNT_W: usize = 10;
const MODEL_W: usize = 20;
const STATE_W: usize = 15;
const RETRY_W: usize = 10;
const FAILURES_W: usize = 8;

/// How long until `at_ms`, relative to `now_ms`: `now`, `in 45s`, `in 3m`, `in 2h 5m`, `in 3d 4h`.
///
/// A retry that is due already (or an instant in the past) reads as `now`: the caller is looking at
/// a cooldown that will not hold the next request back any longer.
pub fn format_until(at_ms: f64, now_ms: f64) -> String {
    let ms = at_ms - now_ms;
    if !ms.is_finite() || ms <= 0.0 {
        return "now".into();
    }
    // Round up, so a positive remainder never reads as `in 0s`.
    let secs = (ms / 1000.0).ceil() as u64;
    if secs < 60 {
        return format!("in {secs}s");
    }
    if secs < 3_600 {
        return format!("in {}m", secs / 60);
    }
    let hours = secs / 3_600;
    let mins = (secs % 3_600) / 60;
    if secs < 86_400 {
        return if mins == 0 { format!("in {hours}h") } else { format!("in {hours}h {mins}m") };
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    if hours == 0 { format!("in {days}d") } else { format!("in {days}d {hours}h") }
}

/// One rendered row: a record plus its cooldown resolved against the view's clock.
#[derive(Clone, Debug, PartialEq)]
pub struct HealthRow {
    pub provider: String,
    pub account: Option<String>,
    pub model: String,
    pub state: State,
    /// Milliseconds until this key may be retried; `None` when it is available now.
    pub remaining_ms: Option<f64>,
    pub failures: u32,
    pub kind: String,
}

impl HealthRow {
    fn new(record: &Record, now_ms: f64) -> HealthRow {
        HealthRow {
            provider: record.provider.clone(),
            account: record.account.clone().filter(|a| !a.is_empty()),
            model: record.model.clone(),
            state: record.state,
            remaining_ms: (record.retry_at > now_ms).then(|| record.retry_at - now_ms),
            failures: record.failures,
            kind: record.kind.clone(),
        }
    }

    /// Cooling down: a cooldown the router still honours.
    pub fn cooling(&self) -> bool {
        self.remaining_ms.is_some()
    }

    /// The retry column: `in 45s` while cooling, `-` otherwise.
    fn retry(&self) -> String {
        match self.remaining_ms {
            Some(ms) => format_until(ms, 0.0),
            None => "-".into(),
        }
    }

    /// The last-error column: the recorded kind, `-` when the last observation succeeded.
    fn kind(&self) -> String {
        if self.kind.is_empty() { "-".to_string() } else { self.kind.clone() }
    }
}

/// The whole panel: rows in a deterministic order plus the counts the header states.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HealthView {
    /// The location runs elsewhere, so nothing here describes it: the panel says so instead of
    /// drawing a local file as another machine's state.
    pub remote: bool,
    pub available: usize,
    pub cooling: usize,
    /// Earliest instant a cooling key may be retried, when nothing is available at all.
    pub next_change_ms: Option<f64>,
    /// The clock the cooldowns were resolved against (needed to render `next_change_ms`).
    pub now_ms: f64,
    pub rows_in: Vec<HealthRow>,
    /// Last structured failover switch, same registry the desktop reads.
    pub last_failover: Option<FailoverEvent>,
}

impl HealthView {
    /// Build the view from the registry's records. Sorting is by provider, then account (`-` first:
    /// no account), then model, case-insensitively like every other list in the TUI — the file's
    /// `BTreeMap` order is already stable, this makes the panel's own order explicit.
    pub fn new<'a>(
        records: impl IntoIterator<Item = &'a Record>,
        now_ms: f64,
        remote: bool,
        last_failover: Option<&FailoverEvent>,
    ) -> HealthView {
        let mut rows_in: Vec<HealthRow> = records.into_iter().map(|r| HealthRow::new(r, now_ms)).collect();
        rows_in.sort_by(|a, b| {
            locale::compare(&a.provider, &b.provider)
                .then_with(|| locale::compare(a.account.as_deref().unwrap_or(""), b.account.as_deref().unwrap_or("")))
                .then_with(|| locale::compare(&a.model, &b.model))
        });
        let cooling = rows_in.iter().filter(|r| r.cooling()).count();
        let available = rows_in.len() - cooling;
        let next_change_ms = rows_in.iter().filter_map(|r| r.remaining_ms).reduce(f64::min).map(|ms| now_ms + ms);
        HealthView { remote, available, cooling, next_change_ms, now_ms, rows_in, last_failover: last_failover.cloned() }
    }

    /// The panel's body. `width` is the text width inside the dialog's side padding.
    pub fn lines(&self, t: &Theme, width: usize) -> Vec<SLine> {
        if self.remote {
            let mut out = vec![SLine::new(vec![Seg::new("unknown (remote)", bold(fg(t.text.base)))])];
            out.push(SLine::blank());
            out.extend(wrap_lines(
                &[seg(
                    "Provider health is recorded by the machine that runs the session, so this machine's file does not describe it.",
                    fg(t.text.muted),
                )],
                width,
                Wrap::Word,
                &[],
            ));
            return out;
        }
        if self.rows_in.is_empty() {
            let mut out = Vec::new();
            out.extend(wrap_lines(
                &[seg("No health data recorded yet.", fg(t.text.base))],
                width,
                Wrap::Word,
                &[],
            ));
            out.push(SLine::blank());
            out.extend(wrap_lines(
                &[seg(
                    "A provider's state is recorded here once a request to it fails: rate limits, quotas, auth, overload and transport errors.",
                    fg(t.text.muted),
                )],
                width,
                Wrap::Word,
                &[],
            ));
            if let Some(event) = &self.last_failover {
                out.push(SLine::blank());
                out.extend(wrap_lines(
                    &[seg(
                        format!(
                            "Last failover: {}/{} -> {}/{} ({})",
                            event.from_provider,
                            event.from_model,
                            event.to_provider,
                            event.to_model,
                            event.reason.replace('_', " ")
                        ),
                        fg(t.text.muted),
                    )],
                    width,
                    Wrap::Word,
                    &[],
                ));
            }
            return out;
        }

        let mut out = vec![self.summary(t)];
        out.push(SLine::blank());
        out.push(columns(t));
        let mut provider = None::<&str>;
        for row in &self.rows_in {
            if provider != Some(row.provider.as_str()) {
                if provider.is_some() {
                    out.push(SLine::blank());
                }
                out.push(SLine::new(vec![Seg::new(row.provider.clone(), bold(fg(t.text.base)))]));
                provider = Some(row.provider.as_str());
            }
            out.push(self.row(t, row));
        }
        if let Some(event) = &self.last_failover {
            out.push(SLine::blank());
            out.extend(wrap_lines(
                &[seg(
                    format!(
                        "Last failover: {}/{} -> {}/{} ({})",
                        event.from_provider, event.from_model, event.to_provider, event.to_model, event.reason
                    ),
                    fg(t.text.muted),
                )],
                width,
                Wrap::Word,
                &[],
            ));
        }
        out
    }

    /// `2 available · 1 cooling down`, plus the earliest retry when nothing is available.
    fn summary(&self, t: &Theme) -> SLine {
        let mut segs = vec![
            Seg::new(format!("{} available", self.available), bold(fg(t.text.base))),
            seg(" · ", fg(t.text.muted)),
        ];
        let cooling = format!("{} cooling down", self.cooling);
        segs.push(if self.cooling > 0 { seg(cooling, fg(t.text.feedback.warning.base)) } else { seg(cooling, fg(t.text.muted)) });
        if self.available == 0
            && let Some(at) = self.next_change_ms
        {
            segs.push(seg(format!(" · next retry {}", format_until(at, self.now_ms)), fg(t.text.muted)));
        }
        SLine::new(segs)
    }

    fn row(&self, t: &Theme, row: &HealthRow) -> SLine {
        let account = row.account.clone().unwrap_or_else(|| "-".into());
        let failures = if row.failures == 0 { "-".to_string() } else { row.failures.to_string() };
        SLine::new(vec![
            pad(INDENT),
            column(&account, ACCOUNT_W, t.text.base),
            pad(GAP),
            column(&row.model, MODEL_W, t.text.base),
            pad(GAP),
            // The label is the signal; colour only reinforces it.
            column(row.state.as_str(), STATE_W, state_color(t, row.state)),
            pad(GAP),
            column(&row.retry(), RETRY_W, if row.cooling() { t.text.feedback.warning.base } else { t.text.muted }),
            pad(GAP),
            column(&failures, FAILURES_W, if row.failures == 0 { t.text.muted } else { t.text.base }),
            pad(GAP),
            seg(row.kind(), fg(if row.kind.is_empty() { t.text.muted } else { t.text.base })),
        ])
    }
}

/// The table's column labels, at the rows' indentation.
fn columns(t: &Theme) -> SLine {
    let c = t.text.muted;
    SLine::new(vec![
        pad(INDENT),
        column("ACCOUNT", ACCOUNT_W, c),
        pad(GAP),
        column("MODEL", MODEL_W, c),
        pad(GAP),
        column("STATE", STATE_W, c),
        pad(GAP),
        column("RETRY", RETRY_W, c),
        pad(GAP),
        column("FAILURES", FAILURES_W, c),
        pad(GAP),
        seg("LAST ERROR", fg(c)),
    ])
}

/// One cell: clipped and padded to `w` cells so the columns line up.
fn column(text: &str, w: usize, color: crate::theme::Rgba) -> Seg {
    let text = locale::take_width(text, w);
    let used = locale::width(&text);
    seg(format!("{text}{}", " ".repeat(w.saturating_sub(used))), fg(color))
}

fn pad(n: usize) -> Seg {
    Seg::new(" ".repeat(n), Default::default())
}

/// `State` as a colour; the text label is drawn either way.
fn state_color(t: &Theme, state: State) -> crate::theme::Rgba {
    match state {
        State::Ok => t.text.feedback.success.base,
        State::RateLimited | State::Overloaded => t.text.feedback.warning.base,
        State::QuotaExhausted | State::AuthFailed | State::Unreachable => t.text.feedback.error.base,
    }
}

impl App {
    /// `/health`: open the read-only provider health view, loaded from disk.
    pub fn open_health(&mut self) {
        self.show_health(self.health_snapshot());
    }

    /// This machine's registry, or `None` when the location is not this machine (see
    /// [`App::health_remote`]): a peer's health is not in our file, so we must not draw one.
    pub fn health_snapshot(&self) -> Option<Health> {
        if self.health_remote() {
            return None;
        }
        Some(Health::load(&rally_util::Global::resolve()))
    }

    /// Whether the current location may run on another machine: an explicit `--server` (which can
    /// be remote, `TuiOptions::local_server`) or a fleet switch to a peer (`fleet.env`).
    pub fn health_remote(&self) -> bool {
        !self.opts.local_server || self.fleet.env.is_some() || self.fleet.env_id.is_some()
    }

    /// Draw the panel from `health`, or from nothing at all when the location is remote.
    pub fn show_health(&mut self, health: Option<Health>) {
        let now = self.now() as f64;
        let view = match &health {
            Some(health) => HealthView::new(health.records(), now, false, health.last_failover()),
            None => HealthView::new(std::iter::empty::<&Record>(), now, true, None),
        };
        let base = self.theme().clone();
        let t = base.dialog().clone();
        let width = (Size::XLarge.width().min(self.size.0.saturating_sub(2)).max(10) as usize)
            .saturating_sub(DIALOG_INSET * 2)
            .max(1);
        let lines = view.lines(&t, width);
        let mut td = TextDialog::new("Provider health", lines);
        td.close_label = "esc close".into();
        td.footer = Some(Footer { secondary: vec![FooterItem::new("refresh", "ctrl+r")], ..Default::default() });
        let mut d = Dialog::text(PURPOSE, td);
        d.size = Size::XLarge;
        self.open_dialog(d);
    }

    /// `ctrl+r`: reload the registry from disk (no timer, no polling), keeping the scroll position.
    pub(super) fn refresh_health(&mut self) {
        let scroll = match self.dialogs.last().map(|d| &d.body) {
            Some(crate::ui::dialog::Body::Text(td)) if self.dialogs.last().is_some_and(|d| d.purpose == PURPOSE) => td.scroll,
            _ => return,
        };
        self.show_health(self.health_snapshot());
        if let Some(td) = self.dialogs.last_mut().and_then(|d| d.text_body()) {
            td.scroll = scroll;
        }
        self.dirty = true;
    }
}
