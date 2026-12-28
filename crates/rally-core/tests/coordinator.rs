use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rally_core::coordinator::*;
use rally_core::inbox::Scope;
use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct D {
    drains: AtomicUsize,
    log: Mutex<Vec<String>>,
}

#[async_trait]
impl Driver for D {
    async fn started(&self, key: &str) {
        self.log.lock().push(format!("started {key}"));
    }
    async fn drain(&self, _key: &str, _force: bool, _scope: Scope, cancel: CancellationToken) -> Result<(), DrainError> {
        self.drains.fetch_add(1, Ordering::SeqCst);
        tokio::select! {
            _ = cancel.cancelled() => Err(DrainError::Interrupted),
            _ = tokio::time::sleep(Duration::from_millis(50)) => Ok(()),
        }
    }
    async fn settled(&self, key: &str, exit: &Exit, reason: Option<Reason>) {
        self.log.lock().push(format!("settled {key} {:?} {:?}", matches!(exit, Exit::Success), reason));
    }
}

#[tokio::test]
async fn wake_coalesces_into_second_drain() {
    let d = Arc::new(D::default());
    let c = Coordinator::new(d.clone());
    c.wake("s", Scope::Input);
    tokio::time::sleep(Duration::from_millis(10)).await;
    c.wake("s", Scope::Steer);
    c.wake("s", Scope::Steer);
    c.await_idle("s").await;
    assert_eq!(d.drains.load(Ordering::SeqCst), 2);
    assert_eq!(d.log.lock().clone(), vec!["started s", "settled s true None"]);
}

#[tokio::test]
async fn interrupt_settles_with_reason() {
    let d = Arc::new(D::default());
    let c = Coordinator::new(d.clone());
    c.wake("s", Scope::Input);
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(c.interrupt("s", Some(Reason::User), true).await);
    assert!(!c.is_active("s"));
    assert_eq!(d.log.lock().last().unwrap(), "settled s false Some(User)");
    assert!(matches!(c.run("s").await, Exit::Success));
}

/// A drain that panics settles as a failed execution (upstream: a dying drain fiber) instead of leaving the
/// session active forever without a terminal event.
#[tokio::test]
async fn panicking_drain_settles_as_failure() {
    struct Panics(Mutex<Vec<String>>);
    #[async_trait]
    impl Driver for Panics {
        async fn started(&self, _key: &str) {}
        async fn drain(&self, _key: &str, _force: bool, _scope: Scope, _cancel: CancellationToken) -> Result<(), DrainError> {
            tokio::task::yield_now().await;
            panic!("index out of bounds");
        }
        async fn settled(&self, key: &str, exit: &Exit, _reason: Option<Reason>) {
            let what = match exit {
                Exit::Failure(e) => format!("failed: {e}"),
                other => format!("{other:?}"),
            };
            self.0.lock().push(format!("settled {key} {what}"));
        }
    }
    let d = Arc::new(Panics(Mutex::new(vec![])));
    let c = Coordinator::new(d.clone());
    let exit = tokio::time::timeout(Duration::from_secs(5), c.run("s")).await.expect("execution settles");
    assert!(matches!(exit, Exit::Failure(_)));
    assert!(!c.is_active("s"));
    assert_eq!(d.0.lock().clone(), vec!["settled s failed: index out of bounds"]);
}

/// Retry now wakes only the named session's parked wait; it neither cancels
/// the execution nor latches for a later wait. A running execution that is
/// not actually parked reports `false` — no dishonest resume.
#[tokio::test]
async fn retry_now_wakes_only_the_named_execution() {
    struct Parks;
    #[async_trait]
    impl Driver for Parks {
        async fn started(&self, _key: &str) {}
        async fn drain(&self, _key: &str, _force: bool, _scope: Scope, cancel: CancellationToken) -> Result<(), DrainError> {
            // Park like a quota wait does, on the coordinator signal handed to the runner.
            tokio::select! {
                _ = cancel.cancelled() => Err(DrainError::Interrupted),
                _ = tokio::time::sleep(Duration::from_secs(60)) => Ok(()),
            }
        }
        async fn settled(&self, _key: &str, _exit: &Exit, _reason: Option<Reason>) {}
    }
    let c = Coordinator::new(Arc::new(Parks));
    assert!(!c.retry_now("missing"), "nothing running, nothing signalled");
    assert!(c.retry_signal("missing").is_none());
    c.wake("s", Scope::Input);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!c.retry_now("s"), "running but not parked: nothing to resume");
    let signal = c.retry_signal("s").expect("running execution exposes its signal");
    let notified = signal.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    // Park like wait_resumable does: enable first, then claim parked.
    let parked = signal.park();
    assert!(c.retry_now("s"));
    tokio::time::timeout(Duration::from_secs(5), notified).await.expect("waiter woke");
    drop(parked);
    assert!(!c.retry_now("s"), "wait over: a stray click resumes nothing");
    assert!(c.is_active("s"), "retry now does not cancel or settle the execution");
    assert!(c.interrupt("s", Some(Reason::User), true).await);
    assert!(!c.retry_now("s"), "settled execution is not signalled");
}
