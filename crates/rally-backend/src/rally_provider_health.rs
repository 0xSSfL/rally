//! Provider health surface (`GET /api/rally/provider-health` + owner actions).
//!
//! Reads this machine's passive health registry (`rally_core::health`) and projects it onto the
//! sanitized wire types: provider/account/model labels, state, cooldown, error *kind*, quota
//! readings already cached by the account scheduler, slot usage, the configured chain and the
//! last structured failover. Credentials and raw provider errors never leave here; a probe
//! result may name the owner's own endpoint host, nothing more.
//! Unknown quota/slots stay absent — never zeroes. No probing happens on read; the only probe
//! is the owner's explicit Test provider / Retry now action (a models-list request, no tokens).

use rally_core::health::{self, Health, Key};
use rally_core::router;
use rally_core::scheduler::SlotKey;
use rally_server::rally_api::{
    CustomModelTestRequest, ProviderFailover, ProviderHealth, ProviderHealthActionOutcome,
    ProviderHealthActionRequest, ProviderHealthRow, ProviderQuotaWindow, ProviderSlots,
};
use rally_server::ApiError;

use crate::engine::Engine;

fn chain_entry_text(entry: &router::ChainEntry) -> String {
    let account = if entry.account_wildcard {
        Some("*".to_string())
    } else {
        entry.account.clone()
    };
    match account {
        Some(account) => format!("{}/{}/{}", entry.provider_id, account, entry.model),
        None => format!("{}/{}", entry.provider_id, entry.model),
    }
}

/// Cold-turn next fallback for one row: the first fixed chain entry that is not this row and is
/// not cooling down. `None` when the chain cannot answer (policy tier needs a catalog arena).
fn next_fallback(health: &Health, config: &router::Config, row: &Key, now_ms: f64) -> Option<String> {
    if !config.enabled || config.on.is_empty() {
        return None;
    }
    // Pricing/wildcard resolution needs the catalog arena; do not promise a fallback here.
    if config.free_only || config.policy == router::Policy::FreeFirst || config.max_cost_per_million.is_some()
        || config.chain.iter().any(|entry| entry.account_wildcard || entry.model_wildcard) {
        return None;
    }
    config.chain.iter().filter_map(|entry| entry.fixed()).find_map(|target| {
        if !router::target_allowed(config, &target.provider_id, None) {
            return None;
        }
        let key = Key::new(target.provider_id.clone(), target.credential_label.clone(), target.model_id.clone());
        if key == *row || !health.available(&key, now_ms) {
            return None;
        }
        Some(target.display())
    })
}

/// Which custom-provider entry a probe may use: exact account label when the row names an
/// account, the sole entry when it does not, otherwise none (ambiguous = probe unknown).
fn choose_probe_entry(labels: &[Option<&str>], account: Option<&str>) -> Option<usize> {
    match account {
        Some(account) => labels.iter().position(|label| *label == Some(account)),
        None if labels.len() == 1 => Some(0),
        None => None,
    }
}

impl Engine {
    pub(crate) fn health_snapshot(&self) -> ProviderHealth {
        let now = health::now_ms();
        let registry = Health::load(&self.app.global);
        let config = router::Config::load(&self.app.global);
        let scheduler = &self.app.scheduler;
        let records = registry
            .records()
            .map(|record| {
                let key = Key::new(record.provider.clone(), record.account.clone(), record.model.clone());
                // Scheduler quota/slots are keyed by (integration, label); the health key carries
                // the provider id, which equals the integration for the common case. A miss is
                // unknown, never invented.
                let slot_key = record.account.as_ref().map(|account| SlotKey::new(record.provider.clone(), account.clone()));
                let quota = slot_key.as_ref().and_then(|slot_key| {
                    scheduler.cache().peek_reading(slot_key, now).map(|(quota, fetched_at, stale)| ProviderQuotaWindow {
                        remaining: Some(quota.remaining),
                        limit: quota.limit,
                        resets_at: quota.resets_at,
                        source: quota.source,
                        fetched_at,
                        stale,
                    })
                });
                let slots = slot_key.as_ref().and_then(|slot_key| {
                    scheduler.pool().snapshot(slot_key).map(|(limit, in_use, rpm)| ProviderSlots { limit, in_use, rpm })
                });
                ProviderHealthRow {
                    provider_id: record.provider.clone(),
                    account: record.account.clone(),
                    model_id: record.model.clone(),
                    state: record.state.as_str().to_string(),
                    available: now >= record.retry_at,
                    retry_at: (record.retry_at > 0.0).then_some(record.retry_at),
                    remaining_ms: (record.retry_at > now).then_some(record.retry_at - now),
                    failures: record.failures,
                    last_ok: (record.last_ok > 0.0).then_some(record.last_ok),
                    last_error: (record.last_error > 0.0).then_some(record.last_error),
                    error_kind: (!record.kind.is_empty()).then(|| record.kind.clone()),
                    quota,
                    slots,
                    next_fallback: next_fallback(&registry, &config, &key, now),
                }
            })
            .collect();
        ProviderHealth {
            generated_at: now,
            records,
            next_change_at: registry.next_change_ms(now),
            last_failover: registry.last_failover().map(|event| ProviderFailover {
                at: event.at,
                session_id: event.session_id.clone(),
                from_provider: event.from_provider.clone(),
                from_account: event.from_account.clone(),
                from_model: event.from_model.clone(),
                to_provider: event.to_provider.clone(),
                to_account: event.to_account.clone(),
                to_model: event.to_model.clone(),
                reason: event.reason.clone(),
                error_kind: (!event.error_kind.is_empty()).then(|| event.error_kind.clone()),
                retry_at: (event.retry_at > 0.0).then_some(event.retry_at),
            }),
            chain: config.chain.iter().map(chain_entry_text).collect(),
            failover_enabled: config.enabled && !config.on.is_empty(),
            exclusive_chain: config.exclusive_chain,
            allowed_providers: config.allowed_providers.clone(),
            free_only: config.free_only || config.policy == router::Policy::FreeFirst,
            max_cost_per_million: config.max_cost_per_million,
            wait_for_reset: config.wait_for_reset,
            max_wait_ms: config.max_wait_ms,
        }
    }

    /// Manual models-list probe for one provider row. Key and base URL must come from the
    /// SAME account entry: a key is never sent to another account's or the canonical catalog
    /// endpoint, and the custom-models test path's active-key fallback is never relied on
    /// (an explicit key is always passed). Anything ambiguous is honest `ok: false` unknown.
    async fn probe_provider(&self, request: &ProviderHealthActionRequest) -> (bool, String) {
        let Ok(providers) = self.custom_models_list().await else {
            return (false, format!("Probe unknown for {}: provider entries unreadable", request.provider_id));
        };
        let matches: Vec<_> = providers.iter().filter(|p| p.provider_id == request.provider_id).collect();
        let labels: Vec<Option<&str>> = matches.iter().map(|p| p.account_label.as_deref()).collect();
        let chosen = choose_probe_entry(&labels, request.account.as_deref()).map(|index| matches[index]);
        let Some(provider) = chosen else {
            return (
                false,
                format!("Probe unknown for {}: no single matching account entry", request.provider_id),
            );
        };
        let mut base_url = (!provider.base_url.trim().is_empty()).then(|| provider.base_url.clone());
        if base_url.is_none() {
            // The entry itself declares its canonical provider; that endpoint is this
            // account's own declared route, not a guess from the row's provider id.
            if let Some(canonical) = &provider.canonical_provider_id {
                if let Ok(catalog) = self.provider_catalog().await {
                    base_url = catalog
                        .iter()
                        .find(|p| &p.provider_id == canonical)
                        .and_then(|p| p.base_url.clone());
                }
            }
        }
        let Some(base_url) = base_url.filter(|url| !url.trim().is_empty()) else {
            return (false, format!("No known base URL for {}; probe unknown", request.provider_id));
        };
        // Resolve the key for this entry's account only.
        let store = self.models().credential_store();
        let rows = store.list(&request.provider_id).await.unwrap_or_default();
        let key_rows: Vec<_> = rows
            .iter()
            .filter_map(|row| match &row.value {
                rally_ai::credentials::CredentialValue::Key { key, .. } if !key.trim().is_empty() => {
                    Some((row.label.clone(), key.clone()))
                }
                _ => None,
            })
            .collect();
        let api_key = match &provider.account_label {
            Some(label) => key_rows.iter().find(|(row_label, _)| row_label == label).map(|(_, key)| key.clone()),
            None if key_rows.len() == 1 => key_rows.first().map(|(_, key)| key.clone()),
            None => None,
        };
        let Some(api_key) = api_key else {
            return (
                false,
                format!("No unambiguous saved API key for {}; probe unknown", request.provider_id),
            );
        };
        match self
            .custom_models_test(CustomModelTestRequest {
                provider_id: Some(request.provider_id.clone()),
                base_url,
                api_key: Some(api_key),
                model_id: Some(request.model_id.clone()),
            })
            .await
        {
            Ok(result) => (result.ok, result.message),
            Err(_) => (false, "Probe failed before a response arrived".to_string()),
        }
    }

    pub(crate) async fn health_action(
        &self,
        request: ProviderHealthActionRequest,
    ) -> Result<ProviderHealthActionOutcome, ApiError> {
        // Retry now on a parked turn: signal that session's execution only. It starts no
        // work, cancels nothing, and does not clear any other session's wait; if the turn
        // is not waiting, the signal is a no-op and the answer says so.
        if request.action == "resume_wait" {
            let Some(session_id) = request.session_id.as_deref().filter(|id| !id.is_empty()) else {
                return Err(ApiError::invalid_request("resume_wait needs a sessionID"));
            };
            let resumed = self
                .app
                .coordinator
                .get()
                .is_some_and(|coordinator| coordinator.retry_now(session_id));
            return Ok(ProviderHealthActionOutcome {
                ok: resumed,
                message: if resumed {
                    "Retry now sent; the parked wait resumes (concurrency/RPM limits still apply)".to_string()
                } else {
                    "No parked retry/quota wait for that session to resume".to_string()
                },
                health: self.health_snapshot(),
            });
        }
        let key = Key::new(request.provider_id.clone(), request.account.clone(), request.model_id.clone());
        let label = key.display();
        let (ok, message) = match request.action.as_str() {
            "clear_cooldown" => {
                let mut existed = false;
                Health::update(&self.app.global, health::now_ms(), |registry| {
                    existed = registry.clear(&key);
                })
                .map_err(|e| ApiError::invalid_request(format!("Could not clear cooldown: {e}")))?;
                if existed {
                    (true, format!("Cooldown cleared for {label}; next request will try it again"))
                } else {
                    (true, format!("No cooldown recorded for {label}"))
                }
            }
            "retry_now" => {
                let mut existed = false;
                Health::update(&self.app.global, health::now_ms(), |registry| {
                    existed = registry.clear(&key);
                })
                .map_err(|e| ApiError::invalid_request(format!("Could not clear cooldown: {e}")))?;
                let (probe_ok, probe_message) = self.probe_provider(&request).await;
                let cleared = if existed { "Cooldown cleared. " } else { "No cooldown recorded. " };
                (probe_ok, format!("{cleared}Probe: {probe_message}"))
            }
            "test_provider" => self.probe_provider(&request).await,
            other => {
                return Err(ApiError::invalid_request(format!(
                    "Unknown provider-health action {other:?}; expected clear_cooldown, retry_now, test_provider or resume_wait"
                )));
            }
        };
        Ok(ProviderHealthActionOutcome { ok, message, health: self.health_snapshot() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_core::health::State;

    #[test]
    fn next_fallback_skips_self_and_cooling_entries() {
        let now = 1_700_000_000_000.0;
        let mut registry = Health::default();
        registry.record_failure(
            Key::new("a", None, "m1"),
            State::RateLimited,
            "provider.rate-limit",
            now + 60_000.0,
            now,
        );
        registry.record_failure(
            Key::new("b", None, "m2"),
            State::RateLimited,
            "provider.rate-limit",
            now + 60_000.0,
            now,
        );
        let config = router::Config::from_value(Some(&serde_json::json!({
            "enabled": true,
            "chain": ["a/m1", "b/m2", "c/m3"]
        })));
        let row = Key::new("a", None, "m1");
        assert_eq!(next_fallback(&registry, &config, &row, now).as_deref(), Some("c/m3"));
        let disabled = router::Config::from_value(Some(&serde_json::json!({
            "enabled": false,
            "chain": ["c/m3"]
        })));
        assert_eq!(next_fallback(&registry, &disabled, &row, now), None);
    }

    #[test]
    fn probe_entry_never_crosses_accounts() {
        let labels = [Some("Account 1"), Some("Account Two")];
        assert_eq!(choose_probe_entry(&labels, Some("Account Two")), Some(1));
        // Account with a key but no matching entry: unknown, never the other entry.
        assert_eq!(choose_probe_entry(&labels, Some("Account Three")), None);
        // Account-less row with multiple entries: ambiguous, never the first entry.
        assert_eq!(choose_probe_entry(&labels, None), None);
        assert_eq!(choose_probe_entry(&[Some("Account 1")], None), Some(0));
        assert_eq!(choose_probe_entry(&[], None), None);
    }

    #[test]
    fn chain_entry_text_round_trips_shapes() {
        for text in ["a/m1", "a/work/m1", "a/*", "a/*/m1"] {
            let entry = router::ChainEntry::parse(text).unwrap();
            assert_eq!(chain_entry_text(&entry), text);
        }
    }
}
