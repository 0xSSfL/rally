//! Plan mode is now an agent's `instructions` field (`core/instructions/agent.ts`, #63669), not a
//! fixed reminder. [`crate::runner::Engine::select`] registers `instructions::agent_source` as the
//! last instruction source, so the shared instruction-state machinery introduces the text in the
//! system prompt baseline and emits the unselected text once when the session switches away. No
//! separate synthetic-message subscription is needed — sending one here would double every update.

use std::sync::Arc;

use crate::app::App;

/// Kept for API compatibility; plan-mode delivery is handled by the instruction sources.
pub fn spawn(_app: Arc<App>) {}
