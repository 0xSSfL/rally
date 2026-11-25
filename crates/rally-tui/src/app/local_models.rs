//! This PC's own model catalog, for the picker while the TUI is on another machine.
//!
//! The picker reads its list from the server the TUI is pointed at ([`super::App::model_list`],
//! `GET /api/model`). After an environment switch every request — that one included — goes to the
//! peer, so a provider that only this PC has cannot be picked for a remote chat at all.
//!
//! The TUI cannot read this PC's providers itself: that is `rally-core`'s catalog, built from the
//! config, the credentials and the model-dev snapshots in the server process. So the `rally` crate
//! injects a hook that asks the server running here for its own catalog
//! ([`LocalModels`]), exactly as it injects the fleet source (`TuiOptions::fleet`) to keep the relay
//! transport out of the TUI. The hook is read on demand — never cached across a switch — because a
//! provider added or signed in while the TUI sits on a peer must show up the next time the picker
//! opens.

use super::App;
use crate::api::types::ModelInfo;
use futures::future::BoxFuture;
use std::sync::Arc;

/// The injected hook (`TuiOptions::local_models`), supplied by the `rally` crate.
#[derive(Clone)]
pub struct LocalModels(Arc<dyn Fn() -> BoxFuture<'static, anyhow::Result<Vec<ModelInfo>>> + Send + Sync>);

impl LocalModels {
    pub fn new(f: impl Fn() -> BoxFuture<'static, anyhow::Result<Vec<ModelInfo>>> + Send + Sync + 'static) -> LocalModels {
        LocalModels(Arc::new(f))
    }

    /// This machine's models, as its own server reports them.
    pub fn fetch(&self) -> BoxFuture<'static, anyhow::Result<Vec<ModelInfo>>> {
        (self.0)()
    }
}

impl std::fmt::Debug for LocalModels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalModels")
    }
}

/// The hook and the last catalog it returned.
#[derive(Clone, Debug, Default)]
pub struct LocalCatalog {
    pub hook: Option<LocalModels>,
    /// This PC's models as last fetched; `None` until a fetch succeeds (and after a failed one, the
    /// picker simply shows the environment's list, which is what it showed before this existed).
    pub models: Option<Vec<ModelInfo>>,
    /// A fetch is in flight. The picker shows what it has meanwhile; the result rebuilds it in place.
    pub loading: bool,
}

/// Key in [`ModelInfo::extra`] saying where a model came from when the picker merged two catalogs.
///
/// `None`/absent: the environment's own model. [`FROM_THIS_PC`]: a model only this machine has.
pub const PROVENANCE: &str = "rallyProvenance";
/// [`PROVENANCE`]'s value for a model that exists only on this PC.
pub const FROM_THIS_PC: &str = "this-pc";

/// The picker's merged list: `env`, then the models of `local` that `env` does not have.
///
/// The key is `(provider_id, model_id)` — an id is only meaningful within its provider. When both
/// sides have a model the env's entry is kept whole (cost, status, limits), because the peer is
/// what executes a turn for a remote session; only the provenance differs, and for a shared model
/// that means no marker at all (there is nothing to tell apart).
pub fn merge_models(env: Vec<ModelInfo>, local: Vec<ModelInfo>) -> Vec<ModelInfo> {
    let mut seen: std::collections::HashSet<(String, String)> = env.iter().map(|m| (m.provider_id.clone(), m.id.clone())).collect();
    let mut out = env;
    for mut m in local {
        if !seen.insert((m.provider_id.clone(), m.id.clone())) {
            continue;
        }
        m.extra.insert(PROVENANCE.to_string(), serde_json::Value::String(FROM_THIS_PC.to_string()));
        out.push(m);
    }
    out
}

/// Does this model come from this PC rather than from the environment's server?
pub fn is_from_this_pc(m: &ModelInfo) -> bool {
    m.extra.get(PROVENANCE).and_then(|v| v.as_str()) == Some(FROM_THIS_PC)
}

impl App {
    /// Ask this PC for its catalog. Only meaningful while the session runs on another machine: on
    /// this machine the environment's list *is* this PC's list, so there is nothing to merge and no
    /// request to make.
    pub fn local_models_refresh(&mut self) {
        if self.on_this_machine() || self.local_models.loading {
            return;
        }
        let Some(hook) = self.local_models.hook.clone() else { return };
        // No runtime (a headless test): leave `loading` clear so a later refresh still works.
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        self.local_models.loading = true;
        self.spawn(async move { hook.fetch().await }, |app, r| {
            app.local_models.loading = false;
            match r {
                Ok(models) => app.adopt_local_models(models),
                // A peer chat keeps working on the environment's catalog; the merge is an addition.
                Err(e) => tracing::debug!(error = %e, "could not read this machine's models"),
            }
        });
    }

    /// The list the picker shows: the environment's models, plus this PC's when the session runs on
    /// another machine.
    ///
    /// * On this machine (`on_this_machine`) the two sets are the same and the list is exactly the
    ///   environment's — byte for byte what the picker showed before this existed.
    /// * On a peer, a model both sides have appears **once**, with the env's entry (its cost and
    ///   status are what will actually execute there); a model only this PC has is appended, so it is
    ///   selectable. Provenance is recorded in [`ModelInfo::extra`] under [`PROVENANCE`] rather than
    ///   in a wrapper type, because almost every consumer of this list is metadata lookups by id
    ///   (`current_model_info`, context limits, usage) that the extra row must not disturb.
    pub fn picker_models(&self) -> Vec<ModelInfo> {
        let env = self.model_list();
        if self.on_this_machine() {
            return env;
        }
        let Some(local) = &self.local_models.models else { return env };
        merge_models(env, local.clone())
    }

    /// One model's metadata: the env's entry first, then this PC's. On a remote session a model
    /// chosen from this PC has no env entry, and its context limit and variants still have to be
    /// readable. No allocation on the common path (the env has the model).
    pub fn model_info(&self, provider_id: &str, id: &str) -> Option<ModelInfo> {
        let hit = |m: &&ModelInfo| m.provider_id == provider_id && m.id == id;
        self.models_ref().iter().find(hit).cloned().or_else(|| {
            if self.on_this_machine() {
                return None;
            }
            self.local_models.models.as_ref()?.iter().find(hit).cloned()
        })
    }

    /// The fetch's result: remember it, and fill in the picker when it is the dialog on screen.
    /// Separate from the async call so the completion is exercised directly by tests.
    pub fn adopt_local_models(&mut self, models: Vec<ModelInfo>) {
        self.local_models.models = Some(models);
        self.dirty = true;
        self.refresh_model_dialog();
    }

    /// Rebuild an open model picker in place, keeping its filter and its highlighted row — the list
    /// grew underneath it. Anything else on screen is left alone.
    fn refresh_model_dialog(&mut self) {
        let Some(d) = self.dialogs.last() else { return };
        if d.purpose != "model" {
            return;
        }
        let provider = d.data.get("provider").and_then(|p| p.as_str()).map(|p| p.to_string());
        let priority: Vec<String> = serde_json::from_value(d.data["priority"].clone()).unwrap_or_default();
        let (filter, selected) = match self.dialogs.last_mut().and_then(|d| d.sel()) {
            Some(sel) => (sel.filter.clone(), sel.selected_value()),
            None => return,
        };
        self.model_dialog(provider, priority);
        let Some(sel) = self.dialogs.last_mut().and_then(|d| d.sel()) else { return };
        if !filter.is_empty() {
            sel.set_filter(filter);
        }
        if let Some(v) = selected
            && let Some(i) = sel.visible().iter().position(|i| sel.options[*i].value == v)
        {
            sel.selected = i;
        }
    }
}
