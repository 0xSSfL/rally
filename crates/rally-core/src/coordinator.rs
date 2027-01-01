//! Per-session busy-period coordinator (`core/src/session/run-coordinator.ts`).
//! Effect fiber interruption is modelled with a `CancellationToken` passed to `drain`.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use futures::FutureExt;
use indexmap::IndexMap;
use parking_lot::Mutex;
use tokio::sync::{watch, Notify};
use tokio_util::sync::CancellationToken;

use crate::inbox::Scope;

#[derive(Debug, Clone)]
pub enum Exit {
    Success,
    Failure(Arc<anyhow::Error>),
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    User,
    Shutdown,
    Inactivity,
}

#[derive(Debug)]
pub enum DrainError {
    Interrupted,
    Failed(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for DrainError {
    fn from(e: E) -> Self {
        DrainError::Failed(e.into())
    }
}

#[async_trait]
pub trait Driver: Send + Sync + 'static {
    async fn started(&self, key: &str);
    async fn drain(&self, key: &str, force: bool, scope: Scope, cancel: CancellationToken) -> Result<(), DrainError>;
    async fn settled(&self, key: &str, exit: &Exit, reason: Option<Reason>);
}

/// Manual Retry-now for one execution: a notify plus a count of waits actually parked on
/// it. The count is what makes `resume_wait` honest — a running turn that is not parked
/// (streaming, running tools, queued on concurrency) reports `ok: false` instead of
/// claiming a resume that did nothing.
///
/// A waiter arms in this order: create [`RetrySignal::notified`], `enable()` it (so
/// `notify_waiters` cannot slip past registration), then take a [`ParkedGuard`] via
/// [`RetrySignal::park`], and only then publish anything that invites a click (the retry
/// banner). Once the guard exists, a click is guaranteed to reach the enabled waiter.
pub struct RetrySignal {
    notify: Notify,
    parked: AtomicUsize,
}

/// RAII marker that one wait is parked on a [`RetrySignal`]; dropping it (elapsed,
/// resumed, cancelled, early return) un-parks.
pub struct ParkedGuard {
    signal: Arc<RetrySignal>,
}

impl Drop for ParkedGuard {
    fn drop(&mut self) {
        self.signal.parked.fetch_sub(1, Ordering::SeqCst);
    }
}

impl RetrySignal {
    pub fn new() -> Arc<RetrySignal> {
        Arc::new(RetrySignal { notify: Notify::new(), parked: AtomicUsize::new(0) })
    }

    /// The future a parked wait sleeps on. `enable()` it before [`RetrySignal::park`].
    pub fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.notify.notified()
    }

    /// Mark this wait as parked until the guard drops. Call only after the notified
    /// future is enabled, so `parked > 0` always implies a reachable waiter.
    pub fn park(self: &Arc<Self>) -> ParkedGuard {
        self.parked.fetch_add(1, Ordering::SeqCst);
        ParkedGuard { signal: self.clone() }
    }

    pub fn is_parked(&self) -> bool {
        self.parked.load(Ordering::SeqCst) > 0
    }

    /// Wake parked waits; `false` (and no notify) when nothing is parked, so a stray
    /// click neither claims success nor latches into a later wait.
    pub fn notify_parked(&self) -> bool {
        if !self.is_parked() {
            return false;
        }
        self.notify.notify_waiters();
        true
    }
}

struct Execution {
    done: watch::Sender<Option<Exit>>,
    cancel: CancellationToken,
    /// Manual Retry-now for a turn parked in a retry/quota wait. One signal per execution, so
    /// a click can never resume another session's wait.
    retry_now: Arc<RetrySignal>,
    scope: Scope,
    pending_wake: Option<Scope>,
    stopping: bool,
    owner_alive: bool,
    reason: Option<Reason>,
}

type Exec = Arc<Mutex<Execution>>;

#[derive(Clone)]
pub struct Coordinator {
    inner: Arc<Inner>,
}

struct Inner {
    driver: Arc<dyn Driver>,
    executions: Mutex<IndexMap<String, Exec>>,
}

impl Coordinator {
    pub fn new(driver: Arc<dyn Driver>) -> Self {
        Coordinator { inner: Arc::new(Inner { driver, executions: Mutex::new(IndexMap::new()) }) }
    }

    pub fn active(&self) -> Vec<String> {
        self.inner.executions.lock().keys().cloned().collect()
    }

    /// Keys genuinely draining: owned and not stopping. Settlement windows are excluded.
    pub fn draining(&self) -> Vec<String> {
        self.inner
            .executions
            .lock()
            .iter()
            .filter(|(_, e)| {
                let e = e.lock();
                e.owner_alive && !e.stopping
            })
            .map(|(k, _)| k.clone())
            .collect()
    }

    pub fn is_active(&self, key: &str) -> bool {
        self.inner.executions.lock().contains_key(key)
    }

    /// Whether an execution for `key` currently owns its drain and is not settling/stopping.
    pub fn is_draining(&self, key: &str) -> bool {
        let Some(execution) = self.inner.executions.lock().get(key).cloned() else {
            return false;
        };
        let execution = execution.lock();
        execution.owner_alive && !execution.stopping
    }

    /// Why the key's execution is being stopped, once [`Coordinator::interrupt`] stopped it; `None` while it runs, for
    /// teardown, and once it settled (`interruption`, 2.3.0). The step reads it to let tools stop on their own.
    pub fn interruption(&self, key: &str) -> Option<Reason> {
        let exec = self.inner.executions.lock().get(key).cloned()?;
        let reason = exec.lock().reason;
        reason
    }

    fn start(&self, key: &str, force: bool, scope: Scope) -> Exec {
        let (tx, _) = watch::channel(None);
        let exec = Arc::new(Mutex::new(Execution {
            done: tx,
            cancel: CancellationToken::new(),
            retry_now: RetrySignal::new(),
            scope,
            pending_wake: None,
            stopping: false,
            owner_alive: true,
            reason: None,
        }));
        self.inner.executions.lock().insert(key.to_string(), exec.clone());
        let this = self.clone();
        let key = key.to_string();
        let e = exec.clone();
        tokio::spawn(async move {
            tokio::task::yield_now().await;
            let driver = this.inner.driver.clone();
            driver.started(&key).await;
            let cancel = e.lock().cancel.clone();
            let mut force = force;
            let exit = loop {
                let scope = e.lock().scope;
                let result = if cancel.is_cancelled() {
                    Err(DrainError::Interrupted)
                } else {
                    // A panic is a defect of this execution (upstream: a drain fiber that dies settles as a failed
                    // execution); without this the task would unwind past `settled`, leaving the session active
                    // forever with no terminal event.
                    match AssertUnwindSafe(driver.drain(&key, force, scope, cancel.clone())).catch_unwind().await {
                        Ok(result) => result,
                        Err(payload) => {
                            let message = crate::step::panic_message(payload);
                            tracing::error!(sessionID = %key, panic = %message, "session drain panicked");
                            Err(DrainError::Failed(anyhow::anyhow!(message)))
                        }
                    }
                };
                match result {
                    Ok(()) => {
                        let mut g = e.lock();
                        if g.stopping {
                            break Exit::Interrupted;
                        }
                        match g.pending_wake.take() {
                            Some(next) => {
                                g.scope = next;
                                force = false;
                            }
                            None => break Exit::Success,
                        }
                    }
                    Err(DrainError::Interrupted) => break Exit::Interrupted,
                    Err(DrainError::Failed(err)) => {
                        break if cancel.is_cancelled() { Exit::Interrupted } else { Exit::Failure(Arc::new(err)) };
                    }
                }
                tokio::task::yield_now().await;
            };
            let reason = {
                let mut g = e.lock();
                g.owner_alive = false;
                g.reason
            };
            driver.settled(&key, &exit, reason).await;
            this.settle(&key, &e, exit);
        });
        exec
    }

    fn settle(&self, key: &str, exec: &Exec, exit: Exit) {
        let pending = exec.lock().pending_wake;
        {
            let mut map = self.inner.executions.lock();
            if map.get(key).is_some_and(|x| Arc::ptr_eq(x, exec)) {
                map.shift_remove(key);
            }
        }
        if let Some(scope) = pending {
            self.start(key, false, scope);
        }
        let _ = exec.lock().done.send_replace(Some(exit));
    }

    async fn wait(exec: &Exec) -> Exit {
        let mut rx = exec.lock().done.subscribe();
        loop {
            if let Some(exit) = rx.borrow().clone() {
                return exit;
            }
            if rx.changed().await.is_err() {
                return Exit::Interrupted;
            }
        }
    }

    /// `run`: start while idle, or join the active execution.
    pub async fn run(&self, key: &str) -> Exit {
        loop {
            let existing = self.inner.executions.lock().get(key).cloned();
            match existing {
                Some(exec) => {
                    let stopping = exec.lock().stopping;
                    let exit = Self::wait(&exec).await;
                    if !stopping {
                        return exit;
                    }
                }
                None => {
                    let exec = self.start(key, true, Scope::Input);
                    return Self::wait(&exec).await;
                }
            }
        }
    }

    /// Ring the doorbell (widest scope wins).
    pub fn wake(&self, key: &str, scope: Scope) {
        let existing = self.inner.executions.lock().get(key).cloned();
        match existing {
            Some(exec) => {
                let mut g = exec.lock();
                g.pending_wake = Some(if g.pending_wake == Some(Scope::Input) { Scope::Input } else { scope });
            }
            None => {
                self.start(key, false, scope);
            }
        }
    }

    pub async fn interrupt(&self, key: &str, reason: Option<Reason>, await_settlement: bool) -> bool {
        let exec = self.inner.executions.lock().get(key).cloned();
        let interrupted = exec.as_ref().is_some_and(|exec| Self::interrupt_execution(exec, reason));
        if await_settlement {
            if let Some(exec) = exec {
                Self::wait(&exec).await;
            }
        }
        interrupted
    }

    /// Mark an execution as stopping and clear its coalesced wake without waiting for settlement.
    ///
    /// Team closure calls this while holding its admission gate so a peer wake cannot recreate the
    /// execution after the durable generation has been closed.
    pub fn interrupt_now(&self, key: &str, reason: Option<Reason>) -> bool {
        let Some(exec) = self.inner.executions.lock().get(key).cloned() else { return false };
        Self::interrupt_execution(&exec, reason)
    }

    fn interrupt_execution(exec: &Exec, reason: Option<Reason>) -> bool {
        let mut g = exec.lock();
        if g.stopping {
            false
        } else if !g.owner_alive {
            g.pending_wake = None;
            false
        } else {
            g.stopping = true;
            g.pending_wake = None;
            g.reason = reason;
            g.cancel.cancel();
            true
        }
    }

    /// The Retry-now signal the running execution for `key` parks on during a retry/quota
    /// wait; `None` when nothing is running. The runner arms it before publishing the wait,
    /// so [`Coordinator::retry_now`] cannot race past the sleep.
    pub fn retry_signal(&self, key: &str) -> Option<Arc<RetrySignal>> {
        let exec = self.inner.executions.lock().get(key).cloned()?;
        let signal = exec.lock().retry_now.clone();
        Some(signal)
    }

    /// Resume `key`'s parked retry/quota wait now (the banner's Retry now). Returns whether a
    /// wait was actually parked and signalled; it does not start work, cancel anything, or
    /// touch another session. A live execution that is not parked (streaming, tools,
    /// concurrency queue) returns `false` — the caller must not report a resume that did
    /// nothing — and nothing latches into a later wait, so a stray click cannot skip a
    /// future backoff.
    pub fn retry_now(&self, key: &str) -> bool {
        let Some(exec) = self.inner.executions.lock().get(key).cloned() else { return false };
        let g = exec.lock();
        if g.stopping || !g.owner_alive {
            return false;
        }
        g.retry_now.notify_parked()
    }

    pub async fn await_idle(&self, key: &str) {
        loop {
            let Some(exec) = self.inner.executions.lock().get(key).cloned() else { return };
            Self::wait(&exec).await;
        }
    }
}
