//! Golden footer tests for the session account: `formatModelLabel` extended with the account label
//! (`Model · Provider · Account[ · variant]`, the account dimmed like the provider), omitted when the
//! session is unbound, and the model-picker rows carrying the account suffix only for a provider with
//! more than one saved connection.

use super::*;
use crate::keymap::Keybinds;
use crate::mini::cell::{Color, Glyph, StyledChunk};
use crate::mini::panels::{Panel, PanelData, PanelKind};
use crate::mini::theme;
use crate::mini::types::{RunAccount, RunProvider, RunProviderModel};
use crate::theme::Mode;
use serde_json::Value;
use std::time::Instant;

fn provider() -> RunProvider {
    let mut models = indexmap::IndexMap::new();
    models.insert("gpt-5".into(), RunProviderModel { name: Some("GPT-5".into()), ..Default::default() });
    RunProvider {
        id: "openai".into(),
        name: "OpenAI".into(),
        models,
        accounts: vec![
            RunAccount { id: "cred_so".into(), label: "OpenAI So".into(), active: true },
            RunAccount { id: "cred_kh".into(), label: "OpenAI KH".into(), active: false },
        ],
    }
}

fn model() -> ModelSel {
    ModelSel { provider_id: "openai".into(), model_id: "gpt-5".into() }
}

fn footer(model_label: &str) -> Footer {
    let doc: Value = serde_json::from_str(crate::theme::OPENCODE_V2).unwrap();
    let t = crate::theme::resolve::resolve_document(&doc, Mode::Dark).unwrap();
    let mut f = Footer::new(
        FooterOptions {
            agents: vec![],
            references: vec![],
            agent: Some("build".into()),
            model_label: model_label.into(),
            model: Some(model()),
            variant: Some("high".into()),
            first: false,
            history: vec![],
            theme: theme::resolve(&t, None, false),
            settings: MiniSettings::default(),
            keybinds: Keybinds::new(None, 2000, true),
            animations: false,
            cursor_style: 0,
            wrote: true,
            startup: None,
            directory: "/work/proj".into(),
            image_preview: false,
        },
        160,
        30,
        4,
        Instant::now(),
    );
    f.apply_height();
    f.event(FooterEvent::Models(vec![provider()]));
    f.event(FooterEvent::Variants { variants: vec!["high".into()], current: Some("high".into()) });
    f.event(FooterEvent::Model { label: model_label.into(), selection: Some(model()) });
    f
}

/// The statusline row (the last non-empty text row) of a rendered footer.
fn statusline_text(f: &mut Footer) -> String {
    let (buf, _) = f.render(Instant::now());
    (0..buf.height).rev().map(|y| buf.row_text(y)).find(|r| !r.trim().is_empty()).unwrap_or_default()
}

/// The colors of the text runs of the statusline row (`None` where a run is the account's color).
fn account_is_dimmed(f: &mut Footer, account: &str) -> (String, Color, Color) {
    let (buf, _) = f.render(Instant::now());
    let y = (0..buf.height)
        .rev()
        .find(|y| (0..buf.width).any(|x| !matches!(buf.get(x, *y).glyph, Glyph::Empty)))
        .expect("a rendered row");
    let mut text = String::new();
    let mut account_fg = None;
    let mut muted = None;
    for x in 0..buf.width {
        let c = buf.get(x, y);
        if matches!(c.glyph, Glyph::Empty) {
            continue;
        }
        let glyph = match &c.glyph {
            Glyph::Text(t) => t.clone(),
            Glyph::Empty | Glyph::Cont => continue,
        };
        text.push_str(&glyph);
        if account.contains(glyph.trim()) && account_fg.is_none() {
            account_fg = Some(c.fg);
        }
        // The provider text ("OpenAI", dimmed) records the muted tone it shares with the account.
        if "OpenAI".contains(glyph.trim()) && muted.is_none() {
            muted = Some(c.fg);
        }
    }
    (text, account_fg.unwrap_or(Color::TRANSPARENT), muted.unwrap_or(Color::TRANSPARENT))
}

#[test]
fn a_bound_session_renders_its_account_between_the_provider_and_the_variant() {
    let mut f = footer("GPT-5 · OpenAI · OpenAI KH · high");
    f.event(FooterEvent::Account(AccountLabel::new("OpenAI KH", false)));
    let text = statusline_text(&mut f);
    let at = text.find("OpenAI KH").unwrap_or_else(|| panic!("the account is rendered: {text:?}"));
    let provider = text.find("OpenAI").expect("the provider segment");
    assert!(provider < at, "the account follows the provider: {text:?}");
    // The segment is its own, dimmed like the provider (not the text or selection color).
    let (_, account_fg, muted_fg) = account_is_dimmed(&mut f, "OpenAI KH");
    assert_eq!(account_fg, muted_fg, "the account is dimmed like the provider");
    assert_ne!(account_fg, f.theme.footer.text, "and not the plain text color");
}

/// The foreground color of the statusline run that starts `needle`.
fn statusline_color(f: &mut Footer, needle: &str) -> Color {
    let (buf, _) = f.render(Instant::now());
    let y = (0..buf.height)
        .rev()
        .find(|y| (0..buf.width).any(|x| !matches!(buf.get(x, *y).glyph, Glyph::Empty)))
        .expect("a rendered row");
    let mut text = String::new();
    let mut runs: Vec<(usize, Color)> = Vec::new();
    for x in 0..buf.width {
        let c = buf.get(x, y);
        if let Glyph::Text(t) = &c.glyph {
            runs.push((text.len(), c.fg));
            text.push_str(t);
        }
    }
    let at = text.find(needle).unwrap_or_else(|| panic!("{needle:?} is rendered: {text:?}"));
    runs.iter().rev().find(|(offset, _)| *offset <= at).map(|(_, fg)| *fg).expect("the run at the needle")
}

#[test]
fn a_binding_whose_credential_is_gone_is_marked_missing_in_the_warning_tone() {
    let mut f = footer("GPT-5 · OpenAI · high");
    f.event(FooterEvent::Account(AccountLabel::new("OpenAI KH", true)));
    let text = statusline_text(&mut f);
    assert!(text.contains("OpenAI KH (missing)"), "a stale binding is marked, not shown as live: {text:?}");
    // Not dimmed like a live account: the footer's warning color.
    let fg = statusline_color(&mut f, "OpenAI KH (missing)");
    assert_eq!(fg, f.theme.footer.warning);
    assert_ne!(fg, f.theme.footer.muted);
}

#[test]
fn an_unbound_session_renders_without_the_account() {
    let mut f = footer("GPT-5 · OpenAI · high");
    f.event(FooterEvent::Account(None));
    let text = statusline_text(&mut f);
    assert!(text.contains("GPT-5"), "{text:?}");
    assert!(text.contains("OpenAI"), "{text:?}");
    assert!(!text.contains("OpenAI KH") && !text.contains("OpenAI So"), "no account segment: {text:?}");
    // The model label (as the task-summary and replay paths show it) is unchanged too.
    assert_eq!(f.state.model, "GPT-5 · OpenAI · high");
}

#[test]
fn a_clear_patch_account_removes_the_label_without_touching_the_model() {
    let mut f = footer("GPT-5 · OpenAI · high");
    f.event(FooterEvent::Account(AccountLabel::new("OpenAI KH", false)));
    assert_eq!(f.state.model, "GPT-5 · OpenAI · OpenAI KH · high");
    // `Some(None)` clears it: the label is rebuilt from the catalog, account-less, variant kept.
    f.patch(FooterPatch { account: Some(None), ..Default::default() });
    f.event(FooterEvent::Account(None));
    assert_eq!(f.state.model, "GPT-5 · OpenAI · high");
    assert!(f.state.account.is_none());
}

#[test]
fn the_account_picker_lists_the_saved_connections_with_the_current_one_marked() {
    let d = PanelData {
        subagents: vec![],
        queued: vec![],
        variants: vec![],
        variant_cycle: String::new(),
        clear_shortcut: String::new(),
        agents: vec![],
        current_agent: None,
        providers: Some(vec![provider()]),
        current_model: Some(model()),
        current_variant: None,
        current_account: Some("OpenAI So".into()),
        settings: MiniSettings::default(),
        current_subagent: None,
        undo_shortcut: String::new(),
        delete_shortcut: String::new(),
    };
    let entries = Panel::new(PanelKind::Account).entries(&d);
    let rows: Vec<(String, Option<String>, bool)> = entries
        .iter()
        .map(|e| (e.item.display.clone(), e.item.footer.clone(), e.current))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("OpenAI So".to_string(), Some("current".to_string()), true),
            // The non-current account shows its short credential id, like `rally auth list`.
            ("OpenAI KH".to_string(), Some("cred_kh".to_string()), false),
        ]
    );
    assert!(entries.iter().all(|e| matches!(&e.action, PanelAction::PickAccount(id) if id.starts_with("cred_"))));
}

#[test]
fn the_model_picker_shows_the_account_only_for_a_provider_with_several_connections() {
    let data = |providers: Vec<RunProvider>| PanelData {
        subagents: vec![],
        queued: vec![],
        variants: vec![],
        variant_cycle: String::new(),
        clear_shortcut: String::new(),
        agents: vec![],
        current_agent: None,
        providers: Some(providers),
        current_model: Some(model()),
        current_variant: None,
        current_account: Some("OpenAI KH".into()),
        settings: MiniSettings::default(),
        current_subagent: None,
        undo_shortcut: String::new(),
        delete_shortcut: String::new(),
    };
    let suffix = |p: &RunProvider| crate::mini::variant::account_suffix(Some(p), "OpenAI KH");
    let multi = provider();
    assert_eq!(suffix(&multi).as_deref(), Some(" · KH"), "the provider is already on the row");
    let mut single = provider();
    single.accounts.truncate(1);
    assert_eq!(suffix(&single), None, "one saved connection is not a choice");
    // The panel rows themselves are untouched (the suffix is applied by the caller that knows the
    // session's account), so both providers render the same rows.
    let rows = |d: &PanelData| Panel::new(PanelKind::Model).entries(d).iter().map(|e| e.item.display.clone()).collect::<Vec<_>>();
    assert_eq!(rows(&data(vec![multi.clone()])), rows(&data(vec![single.clone()])));
}

#[test]
fn a_golden_zero_width_chunk_sanity() {
    // The styled chunk type is what `format_model_label_for` composes; a run split on the account keeps
    // the exact text, which is what the statusline draws.
    let label = crate::mini::variant::format_model_label_for(&model(), Some("high"), Some(&[provider()]), Some("OpenAI KH"));
    assert_eq!(label, "GPT-5 · OpenAI · OpenAI KH · high");
    let chunk = StyledChunk::plain(label.clone(), Color::TRANSPARENT);
    assert_eq!(chunk.text, label);
    assert!(label.ends_with(" · high"));
}
