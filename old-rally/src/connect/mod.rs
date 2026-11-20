//! Rally Connect — run tasks on your other computers via a self-hosted relay.
//!
//! PandaCode-style: every machine signs in with the same GitHub account (we
//! read the identity from `gh api user`), registers with a relay, and tasks
//! are sent as encrypted frames. The relay sees only ciphertext.

pub mod cli;
pub mod client;
pub mod config;
pub mod crypto;
pub mod environment;
pub mod identity;
pub mod mirror;
pub mod protocol;
pub mod relay;
pub mod serve;
