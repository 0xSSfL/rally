//! `/api/rally/usage/records`: recorded usage, read per assistant message on the machine that holds the database.
//!
//! The TUI's `/usage` dashboard draws a *range* ("Past 24h", "30 days", …). A session's own `tokens` field is its
//! whole lifetime, so summing sessions by `time.updated` inflates a range by everything those sessions ever did.
//! The per-message rows behind [`rally_core::provider_usage::query_records`] are the same ones `rally usage` and
//! `rally stats` read, so the dashboard and the CLI cannot disagree.
//!
//! Everything here is a thin mapping: [`rally_core::provider_usage::query_records`] →
//! [`rally_server::UsageRecordRow`]. The trait method itself lives in [`crate::rally_import`]'s
//! `impl RallyApi for Engine` — a trait has exactly one impl block per type, and that one already exists — and
//! delegates here.

use crate::engine::Engine;

/// The usage read: this process's database, per assistant message, in `[from, to)`.
///
/// `query_records` walks `session_message` and JSON-extracts every assistant row: keep it off the async runtime's
/// workers, like the import does.
pub async fn records(engine: &Engine, from: Option<i64>, to: i64) -> Result<Vec<rally_server::UsageRecordRow>, String> {
    // The engine's own handle is this process's database — the same file (and the same connection) the server
    // reads and writes, so no second `Database::open` and no second cache.
    let db = engine.app.db.clone();
    tokio::task::spawn_blocking(move || rally_core::provider_usage::query_records(&db, from, to))
        .await
        .map_err(|e| format!("Could not read recorded usage: {e}"))?
        .map(|records| records.iter().map(record).collect())
        .map_err(|e| e.to_string())
}

/// [`rally_core::provider_usage::UsageRecord`] → the wire type.
pub fn record(r: &rally_core::provider_usage::UsageRecord) -> rally_server::UsageRecordRow {
    rally_server::UsageRecordRow {
        provider_id: r.provider_id.clone(),
        model_id: r.model_id.clone(),
        session_id: r.session_id.clone(),
        time_created: r.time_created,
        tokens: rally_server::UsageTokensRow {
            input: r.tokens.input,
            output: r.tokens.output,
            reasoning: r.tokens.reasoning,
            cache: rally_server::UsageCacheRow { read: r.tokens.cache_read, write: r.tokens.cache_write },
        },
        cost: r.cost,
        credential_label: r.credential_label.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_core::provider_usage::{TokenTotals, UsageRecord};

    #[test]
    fn a_record_maps_to_every_wire_field() {
        let r = UsageRecord {
            provider_id: "opencode".into(),
            model_id: "gpt-5.6-sol".into(),
            session_id: "ses_1".into(),
            time_created: 1_790_000_000_000,
            credential_label: Some("Acme".into()),
            tokens: TokenTotals { input: 10, output: 20, reasoning: 3, cache_read: 4, cache_write: 5 },
            cost: 0.25,
        };
        let wire = record(&r);
        assert_eq!(wire.provider_id, "opencode");
        assert_eq!(wire.model_id, "gpt-5.6-sol");
        assert_eq!(wire.session_id, "ses_1");
        assert_eq!(wire.time_created, 1_790_000_000_000);
        assert_eq!((wire.tokens.input, wire.tokens.output, wire.tokens.reasoning), (10, 20, 3));
        assert_eq!((wire.tokens.cache.read, wire.tokens.cache.write), (4, 5));
        assert_eq!(wire.cost, 0.25);
        assert_eq!(wire.credential_label.as_deref(), Some("Acme"));
    }

    /// The TUI deserialises these keys; a rename on either side must fail here first.
    #[test]
    fn the_wire_shape_is_camel_case() {
        let json = serde_json::to_value(record(&UsageRecord {
            provider_id: "anthropic".into(),
            model_id: "claude-sonnet".into(),
            session_id: "ses_2".into(),
            time_created: 7,
            credential_label: None,
            tokens: TokenTotals { input: 1, output: 2, reasoning: 3, cache_read: 4, cache_write: 5 },
            cost: 0.5,
        }))
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "providerID": "anthropic", "modelID": "claude-sonnet", "sessionID": "ses_2", "timeCreated": 7,
                "tokens": {"input": 1, "output": 2, "reasoning": 3, "cache": {"read": 4, "write": 5}},
                "cost": 0.5
            })
        );
        // An unattributed row omits `credentialLabel` instead of sending `null`.
        assert!(json.get("credentialLabel").is_none(), "{json}");
    }
}
