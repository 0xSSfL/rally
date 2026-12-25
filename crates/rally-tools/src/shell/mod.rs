//! Shell support: selection, permission scanning, process service, result text.

pub mod daemon;
pub mod parse;
pub mod result;
pub mod sandbox;
pub mod sandbox_policy;
pub mod sandbox_proxy;
pub mod scan;
pub mod select;
pub mod service;
#[cfg(all(test, unix))]
mod daemon_tests;
