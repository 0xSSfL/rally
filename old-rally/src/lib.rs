//! rally — one fast app for all your coding agents.
//!
//! Connects every coding CLI you use (OpenCode, Codex, Claude Code, or any
//! custom one) into one place, with or without an SSH machine:
//!
//! * `q`                    — quit (kills running local sessions)
//! * `ctrl+n`               — new session: machine → agent → cwd
//! * `ctrl+w`               — close the focused session
//! * `tab` / `shift+tab`    — cycle focus
//! * typing                 — goes to the focused coding CLI
//! * `› text` + enter       — chat with the focused API agent
//!
//! Config lives in `~/.config/rally/`:
//!
//! * `providers.json` — add API providers (OpenAI-compatible, like
//!   opencode.json) or custom CLIs
//! * `machines.json`  — add extra SSH machines
//! * `rally.json`     — session list

pub mod api;
pub mod app;
pub mod catalog;
pub mod chat;
pub mod connect;
pub mod chat_detect;
pub mod config;
pub mod environment;
pub mod models;
pub mod pty_session;
pub mod providers;
pub mod ssh_config;
pub mod theme;
pub mod tui;
pub mod ui;
pub mod util;
