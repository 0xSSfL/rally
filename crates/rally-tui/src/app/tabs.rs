//! Session tabs: horizontal strip, vertical rail (normal + compact), tab context menu and rail
//! resizing (`src/component/session-tabs.tsx`, `src/context/session-tabs-model.ts`).

use super::fleet::{FleetRow, FLEET_RAIL_MIN_WIDTH, fleet_content_width, fleet_rows, selectable_rows};
use super::{App, Host, Route, Tab, Toast};
use crate::api::types::SessionInfo;
use crate::store::Store;
use crate::theme::{Rgba, Theme, tint};
use crate::ui::text::*;
use crate::util::locale::{self, width as sw};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

pub const SESSION_SIDEBAR_WIDTH: u16 = 30;
pub const SESSION_TABS_COMPACT_WIDTH: u16 = 5;
pub const SESSION_SIDEBAR_MAX_WIDTH: u16 = 72;
pub const SESSION_CONTENT_MIN_WIDTH: u16 = 44;
pub const SESSION_TABS_COMPACT_BREAKPOINT: u16 = 12;
pub const NEW_SESSION_TAB_TITLE: &str = "New session";

#[derive(Clone, Debug, PartialEq)]
pub struct TabMenu {
    pub x: u16,
    pub y: u16,
    pub session: Option<String>,
    pub selected: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resizing {
    Rail,
    Pane,
}

#[derive(Clone, Debug, Default)]
pub struct TabStatus {
    pub attention: Option<&'static str>,
    pub busy: bool,
    pub unread: Option<&'static str>,
}

/// Does the persisted timestamps pair say a turn is running right now?
///
/// A turn runs while its last start (`time_busy`) is newer than its last finish (`time_idle`) —
/// the same rule the server itself uses. It is one function so the places that decide "busy"
/// cannot drift: an open tab ([`App::tab_status`]), this machine's rail row (`App::local_chat`)
/// and another machine's chat (`fleet::remote_status`).
///
/// This matters after an environment switch: `Store::active` — the live source — is filled only by
/// `session.execution.*` events and the `server.connected` active sync, and the switch replaces the
/// whole store, so that map is empty until the new server's first sync lands. The persisted pair is
/// what keeps a genuinely running chat showing its spinner in between.
pub fn is_turn_running(s: &SessionInfo) -> bool {
    s.time.busy.is_some_and(|busy| busy > s.time.idle.unwrap_or(0))
}

/// `sessionTabDetail(project, current, default, worktree)`.
pub fn session_tab_detail(project: &str, current: Option<&str>, default: Option<&str>, worktree: bool) -> String {
    let branch = if worktree && current != default { current } else { None };
    match branch {
        Some(b) if !project.is_empty() => format!("{project} ⎇ {b}"),
        Some(b) => b.to_string(),
        None => project.to_string(),
    }
}

/// `clampVerticalTabsWidth`: `max(5, min(w, 72, termW - 44))`.
pub fn clamp_rail(w: u16, term_w: u16) -> u16 {
    SESSION_TABS_COMPACT_WIDTH.max(w.min(SESSION_SIDEBAR_MAX_WIDTH).min(term_w.saturating_sub(SESSION_CONTENT_MIN_WIDTH)))
}

/// `adaptiveSessionTabLayout`: (start index, widths of visible tabs).
pub fn tab_layout(n: usize, active: usize, avail: usize) -> (usize, Vec<usize>) {
    const TAB: usize = 22;
    const MAX: usize = 32;
    const MIN: usize = 8;
    if n == 0 {
        return (0, vec![]);
    }
    let mut visible = if avail >= TAB { 1 + (avail - TAB) / MIN } else { 1 }.clamp(1, n);
    let mut start = 0;
    let mut content = avail;
    for _ in 0..3 {
        start = if active + 1 > visible { active + 1 - visible } else { 0 };
        start = start.min(n - visible);
        let before = start;
        let after = n - start - visible;
        let markers = if before > 0 { before.to_string().len() + 2 } else { 0 } + if after > 0 { after.to_string().len() + 2 } else { 0 };
        content = avail.saturating_sub(markers);
        let next = if content >= TAB { 1 + (content - TAB) / MIN } else { 1 }.clamp(1, n);
        if next == visible {
            break;
        }
        visible = next;
    }
    let mut widths = vec![0; visible];
    if content >= TAB * visible {
        let total = content.min(MAX * visible);
        let each = total / visible;
        let rem = total % visible;
        for (i, w) in widths.iter_mut().enumerate() {
            *w = each + usize::from(i < rem);
        }
    } else if visible == 1 {
        widths[0] = content;
    } else {
        let total = content;
        let inactive = ((total - TAB.min(total)) / (visible - 1)).clamp(MIN, TAB);
        for (i, w) in widths.iter_mut().enumerate() {
            *w = inactive;
            if start + i == active {
                *w = total.saturating_sub(inactive * (visible - 1));
            }
        }
    }
    (start, widths)
}

impl App {
    /// The rail's width this frame: its content width while the rail auto-sizes (the fleet rail's
    /// default), or the width the user dragged (`rail_pref`) once they have touched the handle.
    /// Either way it is clamped to the terminal, so content always keeps
    /// [`SESSION_CONTENT_MIN_WIDTH`]. The plain tab rail (no fleet) keeps the user's width: only
    /// the fleet rail fits itself to its content.
    pub fn rail_width(&self) -> u16 {
        if self.rail_auto
            && self.fleet_rail()
            && let Some(w) = self.fleet_auto_width()
        {
            return w;
        }
        clamp_rail(self.rail_pref, self.size.0)
    }

    /// The width the fleet rail's content asks for, clamped: the longest visible line (machine
    /// names, section headings, chat titles, model sublines) raised to [`FLEET_RAIL_MIN_WIDTH`] so
    /// a quiet fleet does not collapse, and capped by [`clamp_rail`] so the transcript keeps
    /// [`SESSION_CONTENT_MIN_WIDTH`]. `None` when there is no fleet rail to size (the tab rail keeps
    /// its own width). Computed from the content, never from the last frame's drawn geometry, so
    /// two consecutive frames cannot disagree and the rail cannot oscillate.
    pub fn fleet_auto_width(&self) -> Option<u16> {
        if !self.fleet_enabled() {
            return None;
        }
        let groups = self.fleet_groups();
        if groups.is_empty() {
            return None;
        }
        let rows = fleet_rows(&groups);
        let natural = fleet_content_width(&groups, &rows).max(FLEET_RAIL_MIN_WIDTH);
        Some(clamp_rail(natural, self.size.0))
    }

    /// Whether the *tab* rail is shown (`tabs.layout == vertical` and it fits). The fleet rail has
    /// its own gate (`fleet_rail`), so this one keeps requiring the vertical layout.
    pub fn vertical_tabs(&self) -> bool {
        self.vertical_tabs_fit() && self.tabs_available()
    }

    /// `tabs.layout == vertical` and the rail fits beside the session's preferred width. This is the
    /// *tab* rail's gate only; the fleet rail does not depend on the tab layout.
    pub fn vertical_tabs_fit(&self) -> bool {
        self.config.tabs_layout() == "vertical" && self.size.0 >= self.rail_width() + 64
    }

    /// Whether a left rail takes columns: the fleet list, or the vertical tab rail. Measured even
    /// while a full-screen panel hides it, so the panel's split decision stays honest.
    pub fn rail_fits(&self) -> bool {
        self.tabs_available_base() && (self.vertical_tabs_fit() || self.fleet_rail())
    }

    /// The rail is on screen this frame (a full-screen panel covers it).
    pub fn rail_drawn(&self) -> bool {
        self.tabs_available() && (self.vertical_tabs_fit() || self.fleet_rail())
    }

    /// Tabs are shown (`tabsVisible`): available, and no full-screen panel covers them.
    pub fn tabs_available(&self) -> bool {
        self.tabs_available_base() && !self.panel_fullscreen()
    }

    /// `tabsAvailable`: tabs enabled with at least one tab, outside plugin routes.
    pub fn tabs_available_base(&self) -> bool {
        // The fleet rail is worth showing with no tab open (it lists other machines and offers the
        // new-session slot); the single-machine rail still hides itself when it has nothing to list.
        self.config.tabs_enabled() && (!self.tabs.is_empty() || self.fleet_rail()) && !matches!(self.route, Route::Plugin(_))
    }

    /// Is this one session — a tab's root, or a member of its family — working right now?
    ///
    /// Three sources decide, OR'd so that any one saying "running" wins and none can make a running
    /// session look idle:
    /// - the in-memory `Store::active` map, fed only by live `session.execution.*` events and the
    ///   `server.connected` active sync,
    /// - pending work that is not synthetic (a turn about to run; parked context such as user
    ///   shells or plan reminders is not work),
    /// - the persisted `time_busy > time_idle` pair, via [`is_turn_running`].
    ///
    /// The third one is what survives an environment switch: the switch replaces the whole store, so
    /// `active` starts empty and stays empty until that server's first active sync lands. Without it
    /// a genuinely running tab in the new environment would draw the idle dot forever.
    fn is_session_busy(&self, id: &str) -> bool {
        Self::session_busy_in(&self.store, id)
    }

    /// The busy half of a tab's status, against one machine's store.
    fn session_busy_in(store: &Store, id: &str) -> bool {
        store.is_running(id)
            || store.pending.get(id).is_some_and(|p| p.iter().any(|i| i.kind != "synthetic"))
            || store.session(id).is_some_and(is_turn_running)
    }

    pub fn tab_status(&self, root: &str) -> TabStatus {
        let current = self.session_id().map(|s| self.store.root(s));
        Self::tab_status_in(&self.store, root, current.as_deref())
    }

    /// One machine's tab status, read from **its** store. `None` when that machine has no store
    /// yet: its ids cannot be resolved here, and falling back to the focused store would report
    /// another machine's state as its own.
    pub fn tab_status_on(&self, host: &Host, root: &str) -> Option<TabStatus> {
        let store = self.store_for(host)?;
        // Only the focused machine can be "the session you are in": a route always names the
        // focused host, so a tab elsewhere is never current.
        let current = if host.key() == self.host.key() { self.session_id().map(|s| store.root(s)) } else { None };
        Some(Self::tab_status_in(store, root, current.as_deref()))
    }

    fn tab_status_in(store: &Store, root: &str, current: Option<&str>) -> TabStatus {
        let mut fam = store.family_of(root);
        if !fam.iter().any(|f| f == root) {
            fam.push(root.to_string());
        }
        let attention = if fam.iter().any(|id| store.permissions.get(id).is_some_and(|p| !p.is_empty())) {
            Some("permission")
        } else if fam.iter().any(|id| store.forms.get(id).is_some_and(|p| !p.is_empty())) {
            Some("question")
        } else {
            None
        };
        // Parked synthetic context (user shells, plan reminders) stays pending without execution; only work counts as busy.
        let busy = fam.iter().any(|id| Self::session_busy_in(store, id));
        let unread = store.session(root).and_then(|s| {
            let idle = s.time.idle?;
            if current == Some(root) || idle <= s.time.viewed.unwrap_or(0) {
                return None;
            }
            Some(if s.outcome.as_deref() == Some("failed") { "error" } else { "activity" })
        });
        TabStatus { attention, busy, unread }
    }

    /// Indicator label + color for a tab (`TabIndicator`).
    fn tab_indicator(&self, t: &Theme, id: Option<&str>, index: usize, bg: Rgba, selected: bool) -> (String, Rgba) {
        let numbers = self.config.tabs_indicators() == "numbers";
        let st = id.map(|i| self.tab_status(i)).unwrap_or_default();
        let unread_color = t.accent(200);
        let idle = tint(t.text.formfield.base, bg, 0.55);
        let feedback = if st.attention.is_some() {
            Some(t.accent(200))
        } else if st.unread == Some("error") {
            Some(t.text.feedback.error.base)
        } else {
            None
        };
        let color = if st.busy && st.attention.is_none() {
            t.interactive(200)
        } else if let Some(f) = feedback {
            f
        } else if st.unread.is_some() {
            unread_color
        } else {
            idle
        };
        let _ = selected;
        let label = if numbers {
            (index + 1).to_string()
        } else if st.attention == Some("permission") {
            "!".into()
        } else if st.attention == Some("question") {
            "?".into()
        } else if st.busy {
            if self.config.animations() { SPINNER_GLYPH.to_string() } else { "⠋".into() }
        } else if id.is_none() {
            "+".into()
        } else if st.unread.is_some() {
            "•".into()
        } else {
            String::new()
        };
        (label, color)
    }

    /// The title of a tab, read from **that tab's** store: a `scraping` tab shows scraping's
    /// session title even while `work` is focused (its id may mean something else, or nothing, in
    /// the focused store).
    pub(super) fn tab_title(&self, tab: &Tab) -> String {
        self.store_for(&tab.host)
            .and_then(|s| s.session(&tab.id))
            .and_then(|s| s.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| NEW_SESSION_TAB_TITLE.into())
    }

    /// The detail line under a tab's title (project and branch), from that tab's own store.
    fn tab_detail(&self, tab: &Tab) -> String {
        let Some(store) = self.store_for(&tab.host) else { return String::new() };
        let Some(s) = store.session(&tab.id) else { return String::new() };
        let dir = s.location.directory.clone();
        let loc = store.locations.get(&dir);
        let project = loc.and_then(|l| l.info.as_ref()).map(|i| locale::basename(&i.project.canonical).to_string()).unwrap_or_else(|| locale::basename(&dir).to_string());
        let vcs = loc.and_then(|l| l.vcs.as_ref());
        let current = vcs.and_then(|v| v.pointer("/branch/current")).and_then(|b| b.as_str());
        let default = vcs.and_then(|v| v.pointer("/branch/default")).and_then(|b| b.as_str());
        let worktree = loc.and_then(|l| l.info.as_ref()).is_some_and(|i| i.project.directory != i.project.canonical);
        session_tab_detail(&project, current, default, worktree)
    }

    /// What a tab is called in the renderers: the plain title on the focused machine, and
    /// `{machine} · {title}` for one that lives elsewhere, because two tabs with the same id can
    /// now be open at once and the title alone would not say which is which.
    pub(super) fn tab_label(&self, tab: &Tab) -> String {
        let title = self.tab_title(tab);
        if tab.host.key() == self.host.key() { title } else { format!("{} · {}", tab.host.name, title) }
    }

    /// The address of the tab in front, if any: the focused machine and the routed session's root.
    /// A tab is active only when **both** halves match, so the same id open on two machines
    /// highlights exactly the focused one.
    fn active_address(&self) -> Option<(crate::api::HostKey, String)> {
        self.session_id().map(|s| (self.host.key(), self.store.root(s)))
    }

    fn tab_matches(tab: &Tab, active: &(crate::api::HostKey, String)) -> bool {
        tab.host.key() == active.0 && tab.id == active.1
    }

    fn is_active_tab(tab: &Tab, active: &Option<(crate::api::HostKey, String)>) -> bool {
        active.as_ref().is_some_and(|a| Self::tab_matches(tab, a))
    }

    /// Index in the fleet-wide list of the tab in front, if any. The renderers take their active
    /// position from here, so "which tab is active" has one owner and one test.
    pub(super) fn active_tab_index(&self) -> Option<usize> {
        let active = self.active_address()?;
        self.tabs.iter().position(|tab| Self::tab_matches(tab, &active))
    }

    /// Draw tabs (strip or rail) and return the remaining content area.
    pub fn draw_tabs_frame(&mut self, buf: &mut Buffer, area: Rect, t: &Theme) -> Rect {
        self.tab_hits.clear();
        self.fleet_hits.clear();
        let delta = self.fx_step();
        if !self.tabs_available() {
            self.rail_fx.clear();
            self.strip_fx.clear();
            self.rail_shimmer.clear();
            self.strip_shimmer.clear();
            return area;
        }
        if self.rail_drawn() {
            self.strip_fx.clear();
            self.strip_shimmer.clear();
            let w = self.rail_width();
            let rail = Rect::new(area.x, area.y, w, area.height);
            // `tabs.fleet` turns the rail into the machine list; without it this is the old rail,
            // and the old rail still needs `tabs.layout == vertical` (`vertical_tabs_fit`).
            if self.fleet_rail() {
                self.draw_fleet_rail(buf, rail, t, delta);
            } else {
                self.draw_rail(buf, rail, t, delta);
            }
            return Rect::new(area.x + w, area.y, area.width - w, area.height);
        }
        self.rail_fx.clear();
        self.rail_shimmer.clear();
        if area.height <= 4 {
            self.strip_fx.clear();
            self.strip_shimmer.clear();
            return area;
        }
        self.draw_strip(buf, Rect::new(area.x, area.y, area.width, 1), t, delta);
        Rect::new(area.x, area.y + 1, area.width, area.height - 1)
    }

    fn draw_strip(&mut self, buf: &mut Buffer, area: Rect, t: &Theme, delta: f64) {
        let current = self.active_address();
        let mut items: Vec<(Option<Tab>, String)> = self.tabs.iter().map(|tab| (Some(tab.clone()), self.tab_label(tab))).collect();
        let new_tab = current.is_none();
        if new_tab {
            items.push((None, "+".into()));
        }
        let n = items.len();
        let active = self.active_tab_index().unwrap_or(n - 1);        let show_plus = !new_tab;
        let avail = (area.width as usize).saturating_sub(if show_plus { 3 } else { 0 });
        let (start, widths) = tab_layout(n, active, avail);
        let num_w = 2.max(n.to_string().len());
        // Only the visible tabs are mounted.
        let shown: Vec<String> = items[start..start + widths.len()].iter().filter_map(|(tab, _)| tab.as_ref().map(|t| self.fx_key(&t.host, &t.id))).collect();
        self.strip_fx.retain(|id, _| shown.contains(id));
        self.strip_shimmer.retain(|id, _| shown.contains(id));
        let mut x = area.x;
        if start > 0 {
            let m = format!("‹{start} ");
            put(buf, x, area.y, &m, fg(t.text.muted), sw(&m));
            x += sw(&m) as u16;
        }
        for (k, wdt) in widths.iter().enumerate() {
            let i = start + k;
            let (target, title) = &items[i];
            let selected = i == active;
            let bgc = if selected { t.dec(t.background.raised.base) } else { t.background.base };
            let fgc = if selected { t.text.base } else { t.text.muted };
            let rect = Rect::new(x, area.y, *wdt as u16, 1);
            fill(buf, rect, bgc.tui());
            let (label, mut num_c) = self.tab_indicator(t, target.as_ref().map(|tab| tab.id.as_str()), i, bgc, selected);
            let mut glow = None;
            if let Some(tab) = target.as_ref() {
                let id = tab.id.as_str();
                // The pulse paints under the tab's text (`zIndex` 0); the number brightens with its sweep.
                let look = self.strip_tab_fx(buf, t, x, area.y, *wdt as u16, &tab.host, id, selected, bgc, delta);
                if !self.shows_unread_color(id, selected) {
                    num_c = look.number;
                }
                glow = self.strip_glow_color(t, &tab.host, id, selected, bgc);
            }
            let ind = format!("{label:>num_w$} ");
            put(buf, x, area.y, &ind, fg(num_c), *wdt);
            let tw = wdt.saturating_sub(1 + num_w);
            let mut st = fg(fgc);
            if selected {
                st = st.add_modifier(Modifier::BOLD);
            }
            // A title being generated is dimmed instead of shimmering when animations are off.
            if target.as_ref().is_some_and(|tab| self.title_generating.contains(&self.fx_key(&tab.host, &tab.id))) && !self.config.animations() {
                st = fg(fgc).add_modifier(Modifier::DIM);
            }
            let title = if target.is_none() { NEW_SESSION_TAB_TITLE.to_string() } else { title.clone() };
            let shown = title_fade(&title, tw);
            match glow {
                // Title characters over the glow tinge toward it (`glowTextColor`).
                Some(g) => {
                    let mut cx = x + (num_w + 1) as u16;
                    for (k, gph) in locale::graphemes(&shown).into_iter().enumerate() {
                        let c = super::tab_fx::glow_text_color(fgc, g, 1 + num_w + k, *wdt, 1.0);
                        cx += put(buf, cx, area.y, gph, st.fg(c.tui()), (x + *wdt as u16).saturating_sub(cx) as usize) as u16;
                    }
                }
                None => {
                    put(buf, x + (num_w + 1) as u16, area.y, &shown, st, tw);
                }
            }
            if let Some(tab) = target.as_ref() {
                self.tab_title_shimmer(buf, false, &tab.host, &tab.id, x + (num_w + 1) as u16, area.y, tw, bgc, delta);
            }
            self.tab_hits.push((rect, target.clone()));
            x += *wdt as u16;
        }
        let shown_end = start + widths.len();
        if shown_end < n {
            let m = format!(" {}›", n - shown_end);
            put(buf, x, area.y, &m, fg(t.text.muted), sw(&m));
            x += sw(&m) as u16;
        }
        if show_plus {
            put(buf, x, area.y, " + ", fg(t.text.muted), 3);
            self.tab_hits.push((Rect::new(x, area.y, 3, 1), None));
        }
    }

    /// `TabIndicator`'s color: an unread, idle tab that is not selected shows the unread color; otherwise the
    /// number color (`props.color`).
    fn shows_unread_color(&self, id: &str, selected: bool) -> bool {
        let st = self.tab_status(id);
        !selected && st.unread.is_some() && !st.busy && st.attention.is_none()
    }

    fn draw_rail(&mut self, buf: &mut Buffer, area: Rect, t: &Theme, delta: f64) {
        let bg = t.background.raised.base;
        fill(buf, area, bg.tui());
        let w = area.width;
        let compact = w < SESSION_TABS_COMPACT_BREAKPOINT;
        let current = self.active_address();
        let new_tab = current.is_none();
        let n = self.tabs.len();
        let num_w = 2.max(n.to_string().len());
        let selected_bg = t.background.action.primary.selected;
        let stride: u16 = if compact { 2 } else { 3 };
        let mut y = area.y + 1;
        if compact {
            let x = area.x + (w.saturating_sub(1)) / 2;
            put(buf, x, y, "⌕", fg(t.text.action.secondary.base).bg(bg.tui()), 1);
            // The search row is not a tab, but it keeps the sentinel id the click handler knows.
            self.tab_hits.push((Rect::new(area.x, y, w, 1), Some(Tab::new(self.host.clone(), "__search__"))));
            y += 2;
        }
        // Keep the active tab in view.
        let active = if new_tab { n } else { self.active_tab_index().unwrap_or(0) };
        let visible_rows = area.bottom().saturating_sub(y);
        let height = if compact { 1 } else { 2 };
        let top = active as u16 * stride;
        if top < self.rail_scroll {
            self.rail_scroll = top;
        }
        if top + height > self.rail_scroll + visible_rows {
            self.rail_scroll = top + height - visible_rows.min(top + height);
        }
        let scroll = self.rail_scroll;
        let tabs = self.tabs.clone();
        // Every tab of the rail is mounted (the compact rail has no pulses).
        if compact {
            self.rail_fx.clear();
            self.rail_shimmer.clear();
        } else {
            // Animation state is keyed by machine and session (`fx_key`), so the same id on two
            // machines keeps two entries; drop only keys no open tab has any more.
            let keys: std::collections::HashSet<String> = tabs.iter().map(|t| self.fx_key(&t.host, &t.id)).collect();
            self.rail_fx.retain(|id, _| keys.contains(id));
            self.rail_shimmer.retain(|id, _| keys.contains(id));
        }
        // Pulses stay inside the scrollbox (from the first tab row down).
        let clip = (y, area.bottom());
        for (i, tab) in tabs.iter().enumerate() {
            let id = &tab.id;
            let ty = (i as u16 * stride).checked_sub(scroll).map(|o| y + o);
            let Some(ty) = ty else { continue };
            if ty + height > area.bottom() {
                break;
            }
            let selected = Self::is_active_tab(tab, &current);
            let rowbg = if selected { selected_bg } else { bg };
            let rect = Rect::new(area.x, ty, w, height);
            if rowbg.a > 0 {
                fill(buf, rect, rowbg.tui());
            }
            let effective_bg = if rowbg.a > 0 { rowbg } else { bg };
            let (label, num_c) = self.tab_indicator(t, Some(id), i, effective_bg, selected);
            if compact {
                let label = if label.is_empty() {
                    // The compact rail has one cell for a name: the tab's own title, from its
                    // own store (never the focused store's session with the same id).
                    locale::graphemes(&self.tab_title(tab)).first().map(|g| g.to_string()).unwrap_or_else(|| "U".into())
                } else {
                    label
                };
                let x = area.x + (w.saturating_sub(sw(&label) as u16)) / 2;
                put(buf, x, ty, &label, fg(if selected { t.text.base } else { num_c }).bg(effective_bg.tui()), sw(&label));
                if selected {
                    put(buf, area.x, ty.saturating_sub(1), &"▄".repeat(w as usize), Style::default().fg(selected_bg.tui_or_reset()).bg(bg.tui()), w as usize);
                    if ty + 1 < area.bottom() {
                        put(buf, area.x, ty + 1, &"▀".repeat(w as usize), Style::default().fg(selected_bg.tui_or_reset()).bg(bg.tui()), w as usize);
                    }
                }
            } else {
                // The pulses paint under the tab's text (`zIndex` 0), over its background.
                let prev = i.checked_sub(1).map(|p| tabs[p].clone());
                let look = self.rail_tab_fx(buf, t, area.x, ty, w, &tab.host, id, prev.as_ref(), i + 1 == n, selected, rowbg, delta, clip);
                let num_c = if self.shows_unread_color(id, selected) { num_c } else { look.number };
                // `TabIndicator` (`numberWidth + 1` wide: the label right-aligned before a 1-cell padding), then the title
                // up to 1 cell before the edge; the detail row starts at the same column (`prefixWidth`).
                let ind = format!("{label:>num_w$} ");
                put(buf, area.x, ty, &ind, fg(num_c), ind.chars().count());
                let tx = area.x + (num_w + 1) as u16;
                let tw = (w as usize).saturating_sub(num_w + 1 + 1);
                // `foreground()`: the selected tab's title in `text.base`, the others muted.
                let title_fg = if selected { t.text.base } else { t.text.muted };
                let mut st = fg(title_fg);
                if selected {
                    st = st.add_modifier(Modifier::BOLD);
                }
                if self.title_generating.contains(&self.fx_key(&tab.host, id)) && !self.config.animations() {
                    st = fg(title_fg).add_modifier(Modifier::DIM);
                }
                let shown = title_fade(&self.tab_label(tab), tw);
                let (level, glow) = look.title_glow;
                if level > 0.0 {
                    let mut cx = tx;
                    for (k, gph) in locale::graphemes(&shown).into_iter().enumerate() {
                        let c = super::tab_fx::glow_text_color(title_fg, glow, 1 + num_w + k, w as usize, level);
                        cx += put(buf, cx, ty, gph, st.fg(c.tui()), (tx as usize + tw).saturating_sub(cx as usize)) as u16;
                    }
                } else {
                    put(buf, tx, ty, &shown, st, tw);
                }
                let backdrop = tint(t.background.raised.base, rowbg, rowbg.a as f64 / 255.0);
                self.tab_title_shimmer(buf, true, &tab.host, id, tx, ty, tw, backdrop, delta);
                let detail = self.tab_detail(tab);
                let dw = (w as usize).saturating_sub(num_w + 1 + 2);
                put(buf, tx, ty + 1, &locale::take_width(&detail, dw), fg(tint(t.text.muted, effective_bg, 0.35)), dw);
            }
            self.tab_hits.push((rect, Some(tab.clone())));
        }
        // Add slot.
        let ay = (n as u16 * stride).checked_sub(scroll).map(|o| y + o);
        if let Some(ay) = ay
            && ay < area.bottom()
        {
            let rect = Rect::new(area.x, ay, w, 1);
            if new_tab && selected_bg.a > 0 {
                fill(buf, rect, selected_bg.tui());
            }
            let rbg = if new_tab && selected_bg.a > 0 { selected_bg } else { bg };
            let plus_c = if new_tab { t.text.base } else { tint(t.text.formfield.base, rbg, 0.55) };
            if compact {
                put(buf, area.x + (w.saturating_sub(1)) / 2, ay, "+", fg(plus_c).bg(rbg.tui()), 1);
            } else {
                put(buf, area.x + 1, ay, "+ ", fg(plus_c).bg(rbg.tui()), 2);
                let mut st = fg(if new_tab { t.text.base } else { t.text.muted }).bg(rbg.tui());
                if new_tab {
                    st = st.add_modifier(Modifier::BOLD);
                }
                put(buf, area.x + 3, ay, NEW_SESSION_TAB_TITLE, st, (w as usize).saturating_sub(4));
            }
            self.tab_hits.push((rect, None));
        }
        // Resize handle highlight while resizing.
        if self.resizing == Some(Resizing::Rail) {
            for yy in area.top()..area.bottom() {
                buf[(area.right() - 1, yy)].set_bg(t.background.raised.high.tui());
            }
        }
    }

    // ---- context menu ------------------------------------------------------

    /// Menu rows: (title, actionable).
    pub fn tab_menu_items(&self, m: &TabMenu) -> Vec<(String, bool)> {
        match &m.session {
            Some(_) => vec![
                (NEW_SESSION_TAB_TITLE.into(), true),
                ("Rename".into(), true),
                ("Copy session ID".into(), true),
                ("Close".into(), true),
            ],
            None => {
                let mut v = vec![("Recently closed tabs".to_string(), false)];
                let closed: Vec<(String, bool)> = self
                    .closed_tabs
                    .iter()
                    .rev()
                    .take(10)
                    .map(|t| (self.store.session(&t.id).and_then(|s| s.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Untitled session".into()), true))
                    .collect();
                if closed.is_empty() {
                    v.push(("No recently closed tabs".into(), false));
                }
                v.extend(closed);
                v
            }
        }
    }

    fn tab_menu_rect(&self, m: &TabMenu) -> Rect {
        let items = self.tab_menu_items(m);
        let (tw, th) = self.size;
        let w = (items.iter().map(|(t, _)| 50.min(sw(t) + 2)).max().unwrap_or(0).max(20) as u16).min(tw);
        let h = (items.len() as u16).min(th);
        let top = (m.y + 1).min(th.saturating_sub(h));
        let left = m.x.min(tw.saturating_sub(w));
        Rect::new(left, top, w, h)
    }

    pub fn draw_tab_menu(&mut self, buf: &mut Buffer, _area: Rect, t: &Theme) {
        let Some(m) = self.tab_menu.clone() else { return };
        let rect = self.tab_menu_rect(&m);
        fill(buf, rect, t.background.raised.base.tui());
        for (i, (title, actionable)) in self.tab_menu_items(&m).iter().enumerate() {
            let y = rect.y + i as u16;
            if y >= rect.bottom() {
                break;
            }
            let hovered = *actionable && m.selected == Some(i);
            let bg = if hovered { t.background.raised.high } else { t.background.raised.base };
            fill(buf, Rect::new(rect.x, y, rect.width, 1), bg.tui());
            let c = if *actionable { t.text.base } else { t.text.muted };
            put(buf, rect.x + 1, y, &locale::truncate_width(title, rect.width.saturating_sub(2) as usize), fg(c).bg(bg.tui()), rect.width.saturating_sub(2) as usize);
        }
    }

    pub fn open_tab_menu(&mut self, x: u16, y: u16, session: Option<String>) {
        self.tab_menu = Some(TabMenu { x, y, session, selected: None });
        self.dirty = true;
    }

    /// Run a menu row.
    pub fn tab_menu_run(&mut self, index: usize) {
        let Some(m) = self.tab_menu.take() else { return };
        let items = self.tab_menu_items(&m);
        if !items.get(index).is_some_and(|(_, a)| *a) {
            self.tab_menu = Some(m);
            return;
        }
        match &m.session {
            Some(id) => match index {
                0 => {
                    self.navigate(Route::Home);
                }
                1 => {
                    let title = self.store.session(id).map(|s| s.display_title()).unwrap_or_default();
                    let mut d = crate::ui::dialog::Dialog::new("rename", crate::ui::dialog::Body::Prompt(crate::ui::dialog::PromptDialog::new("Rename session", "Session title", &title)));
                    d.data = serde_json::json!(id);
                    self.open_dialog(d);
                }
                2 => {
                    crate::clipboard::write(id);
                    self.toast(Toast::new("info", "Session ID copied to clipboard"));
                }
                _ => {
                    let id = id.clone();
                    self.close_tab(&id);
                }
            },
            None => {
                let closed: Vec<Tab> = self.closed_tabs.iter().rev().take(10).cloned().collect();
                if let Some(tab) = closed.get(index.saturating_sub(1)).cloned() {
                    self.closed_tabs.retain(|c| *c != tab);
                    self.navigate(Route::Session(tab.host, tab.id));
                }
            }
        }
        self.dirty = true;
    }

    /// Keys while the tab menu is open (`menu` mode).
    pub fn tab_menu_key(&mut self, name: &str, ctrl: bool) -> bool {
        let Some(m) = self.tab_menu.clone() else { return false };
        let items = self.tab_menu_items(&m);
        let actionable: Vec<usize> = items.iter().enumerate().filter(|(_, (_, a))| *a).map(|(i, _)| i).collect();
        match (name, ctrl) {
            ("escape", _) | ("c", true) => self.tab_menu = None,
            ("down", false) | ("up", false) => {
                if actionable.is_empty() {
                    return true;
                }
                let cur = m.selected.and_then(|s| actionable.iter().position(|x| *x == s));
                let next = match (cur, name) {
                    (None, "down") => 0,
                    (None, _) => actionable.len() - 1,
                    (Some(c), "down") => (c + 1) % actionable.len(),
                    (Some(c), _) => (c + actionable.len() - 1) % actionable.len(),
                };
                if let Some(menu) = self.tab_menu.as_mut() {
                    menu.selected = Some(actionable[next]);
                }
            }
            ("return", false) => {
                if let Some(s) = m.selected {
                    self.tab_menu_run(s);
                }
            }
            _ => {}
        }
        self.dirty = true;
        true
    }

    /// Mouse handling for tabs/menu; returns true when consumed.
    pub fn tab_mouse(&mut self, kind: crossterm::event::MouseEventKind, x: u16, y: u16) -> bool {
        use crossterm::event::{MouseButton, MouseEventKind};
        let inside = |r: &Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        if let Some(m) = self.tab_menu.clone() {
            let rect = self.tab_menu_rect(&m);
            match kind {
                MouseEventKind::Moved => {
                    let row = if inside(&rect) { Some((y - rect.y) as usize) } else { None };
                    let items = self.tab_menu_items(&m);
                    if let Some(menu) = self.tab_menu.as_mut() {
                        menu.selected = row.filter(|r| items.get(*r).is_some_and(|(_, a)| *a));
                    }
                }
                MouseEventKind::Down(MouseButton::Left) if !inside(&rect) => self.tab_menu = None,
                MouseEventKind::Down(MouseButton::Right) => self.tab_menu = None,
                MouseEventKind::Up(MouseButton::Left) if inside(&rect) => self.tab_menu_run((y - rect.y) as usize),
                _ => {}
            }
            self.dirty = true;
            return true;
        }
        // Rail resize: the fleet rail is resizable whatever the tab layout.
        if self.rail_drawn() {
            let w = self.rail_width();
            match kind {
                MouseEventKind::Down(MouseButton::Left) if x + 1 >= w && x <= w => {
                    let now = std::time::Instant::now();
                    if self.last_handle_click.is_some_and(|t| now.duration_since(t).as_millis() < 300) {
                        // Double-click: back to auto-sizing from the content.
                        self.rail_auto = true;
                        self.rail_pref = SESSION_SIDEBAR_WIDTH;
                        self.save_rail_width();
                        self.last_handle_click = None;
                    } else {
                        self.last_handle_click = Some(now);
                        self.resizing = Some(Resizing::Rail);
                    }
                    self.dirty = true;
                    return true;
                }
                MouseEventKind::Drag(MouseButton::Left) if self.resizing == Some(Resizing::Rail) => {
                    // A dragged width is a manual preference: auto-sizing stops until the handle
                    // is double-clicked again.
                    self.rail_auto = false;
                    self.rail_pref = clamp_rail(x + 1, self.size.0);
                    self.dirty = true;
                    return true;
                }
                MouseEventKind::Up(MouseButton::Left) if self.resizing == Some(Resizing::Rail) => {
                    self.resizing = None;
                    self.save_rail_width();
                    self.dirty = true;
                    return true;
                }
                _ => {}
            }
        }
        let hit = self.tab_hits.iter().find(|(r, _)| inside(r)).cloned();
        let Some((rect, target)) = hit else {
            // Nothing with a tab under the pointer. A remote chat, whose id belongs to another
            // server and so has no `tab_hits` entry, is still a row `enter` acts on, so a left
            // click takes the same path — move the rail's cursor to it and run `fleet_switch`,
            // which switches the environment *and* opens the chat in one action. Never
            // `Route::Session`: a remote id would show the wrong session, or nothing.
            //
            // Only the left button is consumed, and only when a rail target is actually under it;
            // anywhere else — a wheel, a right click, or the transcript, which has no entry here —
            // returns `false` untouched so the drag-select below handles it as before.
            let target = self.fleet_hits.iter().find(|(r, _, _)| inside(r)).cloned();
            let Some((_, row, id)) = target else { return false };
            match kind {
                MouseEventKind::Up(MouseButton::Left) => {
                    // The target comes from the frame that drew the rail, and a fleet poll may have
                    // landed since. Resolve it to **one** row index and use that row for both the
                    // cursor and the action, so the row clicked is the row opened and the row the
                    // next `enter` acts on. A target that can no longer be resolved opens nothing:
                    // a wrong row chosen silently is worse than a no-op.
                    let groups = self.fleet_groups();
                    let rows = fleet_rows(&groups);
                    let selectable = selectable_rows(&rows);
                    // `enter` moved between the two frames too: re-derive where this row sits now,
                    // so the cursor and the activation are the same row (`fleet_switch` reads
                    // `selectable[fleet.selected]`).
                    let Some(pos) = selectable.iter().position(|&r| r == row) else {
                        self.fleet_hits.clear();
                        return true;
                    };
                    // The id records which chat was drawn there: if the rail no longer has it at
                    // this position (it dropped off and its neighbour slid up), the click is
                    // ambiguous and does nothing — clicking the neighbour silently is the bug.
                    let still_the_same = matches!(rows[row], FleetRow::Chat(g, c) if groups[g].chats[c].id == id);
                    if !still_the_same {
                        self.fleet_hits.clear();
                        return true;
                    }
                    self.fleet.selected = pos;
                    self.fleet_activate(&groups, &rows, row);
                }
                // Swallowed so a press on a rail row does not start a transcript selection
                // underneath it; the action itself happens on release, like a tab.
                MouseEventKind::Down(MouseButton::Left) => {}
                _ => return false,
            }
            self.dirty = true;
            return true;
        };
        match kind {
            MouseEventKind::Down(MouseButton::Right) => {
                if target.as_ref().is_none_or(|tab| tab.id != "__search__") {
                    self.open_tab_menu(x, y, target.map(|tab| tab.id));
                }
            }
            MouseEventKind::Down(MouseButton::Middle) => {
                if let Some(tab) = target.filter(|tab| tab.id != "__search__") {
                    // The tab may be another machine's: close it where it lives.
                    self.close_tab_on(&tab.host, &tab.id);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => match target {
                Some(tab) if tab.id == "__search__" => {
                    self.run_command("session.list", None);
                }
                Some(tab) => {
                    // A tab names its machine: navigating to it focuses that machine first.
                    self.navigate(Route::Session(tab.host, tab.id));
                }
                None => {
                    self.run_command("session.new", None);
                }
            },
            _ => return inside(&rect) && matches!(kind, MouseEventKind::Down(_)),
        }
        self.dirty = true;
        true
    }

    pub fn save_rail_width(&self) {
        let w = self.rail_pref;
        let auto = self.rail_auto;
        self.keyed.update("layout", move |v| {
            if !v.is_object() {
                *v = serde_json::json!({});
            }
            v["verticalTabsWidth"] = serde_json::json!(w);
            // `true` means "size to the content"; a stored `false` keeps the dragged width.
            v["verticalTabsWidthAuto"] = serde_json::json!(auto);
        });
    }
}

/// Title fade: when a title overflows, the last 4 cells are cut with an ellipsis-free fade
/// (approximated by a hard cut).
fn title_fade(title: &str, w: usize) -> String {
    locale::take_width(title, w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_fit() {
        let (start, w) = tab_layout(3, 0, 100);
        assert_eq!(start, 0);
        assert_eq!(w.iter().sum::<usize>(), 96);
        let (start, w) = tab_layout(20, 19, 80);
        assert!(start > 0);
        assert!(w.iter().all(|x| *x >= 8));
    }

    #[test]
    fn detail_and_clamp() {
        assert_eq!(session_tab_detail("proj", Some("feat"), Some("main"), true), "proj ⎇ feat");
        assert_eq!(session_tab_detail("proj", Some("main"), Some("main"), true), "proj");
        assert_eq!(session_tab_detail("proj", Some("feat"), Some("main"), false), "proj");
        assert_eq!(clamp_rail(42, 200), 42);
        assert_eq!(clamp_rail(100, 200), 72);
        assert_eq!(clamp_rail(42, 60), 16);
        assert_eq!(clamp_rail(1, 200), 5);
    }
}
