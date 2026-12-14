//! rally-eval: a reproducible evaluation framework for rally.
//!
//! The crate is a development tool, not part of the runtime: it drives the
//! shipped `rally` binary through its non-interactive `run` path in an
//! isolated HOME/XDG environment, keeps the verifier outside the agent's
//! workspace, and writes one attributable result JSON.
//!
//! Design boundaries (see `plan/harness-optimization/target-architecture.md`,
//! L8, and `docs/phases/102-evaluation-framework.md`):
//!
//! - rally's own database and event stream are the accounting source; this
//!   crate parses them and never builds a second accounting path.
//! - results are always a model + rally pair, never a bare harness score.
//! - fixtures are synthetic; no credential, environment variable or raw
//!   provider payload is recorded.

pub mod accounting;
pub mod adapters;
pub mod budget;
pub mod cli;
pub mod manifest;
pub mod memory_eval;
pub mod mock;
pub mod pricing;
pub mod redact;
pub mod result;
pub mod runner;
pub mod scratch;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
