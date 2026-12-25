//! Builds the in-process server runtime: database → `rally_core::app::App` → session runner →
//! `rally_backend` HTTP server (which also resumes suspended sessions at boot).

use std::sync::Arc;

use rally_core::app::App;
use rally_util::Global;

pub struct Runtime {
    pub app: Arc<App>,
    pub runner: Arc<rally_core::runner::Engine>,
}

/// Open the channel database and construct the core runtime + session runner.
pub fn build(global: &Global) -> anyhow::Result<Runtime> {
    // The certificate store is read while the database opens; the HTTP clients below need it.
    rally_util::http::preload();
    let db = rally_storage::Database::open(&global.database(rally_util::version::CHANNEL), &global.data)?;
    let app = App::new(global.clone(), db, rally_util::version::VERSION);
    let services = rally_core::services::default_services(&app);
    let runner = rally_core::runner::Engine::new(app.clone(), &services);
    // One-shot: plain-label credential bindings from a build that stored no credential id are
    // rewritten to `{id,label}` on first open, so a rename no longer orphans the session.
    tokio::spawn({
        let runner = runner.clone();
        async move { runner.migrate_account_bindings().await }
    });
    Ok(Runtime { app, runner })
}

/// Bind the HTTP API for the runtime (marks it ready). `rally_backend::start` adopts an inherited
/// `RALLY_PTY_HANDOFF` at boot; the returned engine serves
/// `POST /api/experimental/persistent-pty/handoff` (`Engine::prepare_pty_handoff`), which the
/// client side of `service stop/restart`/version replacement calls before terminating this process
/// and then passes to the replacement contender through `RALLY_PTY_HANDOFF` (`service.rs`).
pub async fn serve(rt: &Runtime, opts: rally_server::ServerOptions) -> anyhow::Result<(rally_server::RunningServer, std::sync::Arc<rally_backend::Engine>)> {
    rally_backend::start(rt.app.clone(), Some(rt.runner.clone()), opts).await
}
