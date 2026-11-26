//! Provider credentials a machine driving a session hands over for the turns it drives here.
//!
//! A chat can be driven from a machine other than the one running it (the fleet rail switches the
//! TUI to a peer's `rally serve` over the relay). The peer resolves the model against **its own**
//! config, so a chat on `scraping` could only use the providers `scraping` happens to hold. The
//! driving machine sends the credential for the provider it selected; the peer uses it in memory
//! and keeps nothing.
//!
//! Nothing here touches disk or the database, by design: this is not configuration, it is a secret
//! the caller owns for the time it is driving. A file would outlive the turn and a crash would
//! leave it behind; the whole point of the feature is that the machine being driven holds no trace
//! of it afterwards. Expiry is an [`Instant`] and not a clock reading for the same reason: a wall
//! clock that jumps must not extend a credential's life.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use once_cell::sync::Lazy;
use parking_lot::Mutex;

use rally_ai::credentials::CredentialValue;

/// How long a supplied credential waits for the turn that asked for it. The driving machine sends
/// the config immediately before the prompt, so this only has to cover the relay round trip and a
/// turn already running here; a longer life is a secret sitting in memory for no reason.
pub const DEFAULT_TTL: Duration = Duration::from_secs(60);

/// One machine's offer for one session: the provider credentials, and when they stop being usable.
pub struct Override {
    pub credentials: IndexMap<String, CredentialValue>,
    pub expires: Instant,
}

/// Offers no turn has picked up yet, by session id.
static PENDING: Lazy<Mutex<HashMap<String, Override>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// The turns running here right now, by session id: what each took from [`PENDING`] when its first
/// model was resolved. A turn resolves a model more than once (a router switch reloads the context,
/// a compaction resolves its own), and every one of them has to resolve with the driver's
/// credential — so the credential is held for the turn, not spent on the first resolution.
static TURNS: Lazy<Mutex<HashMap<String, Turn>>> = Lazy::new(|| Mutex::new(HashMap::new()));

struct Turn {
    /// Turns open on this session at once: a title resolution runs inside its parent's drain.
    open: u32,
    /// Whether this turn already looked in [`PENDING`]. A turn that found nothing must not take an
    /// offer that arrives mid-turn: it belongs to the next prompt, not to this one.
    looked: bool,
    credentials: IndexMap<String, CredentialValue>,
}

/// Install an override for `session`, replacing any previous one: the newest offer is the one its
/// caller is about to use.
pub fn install(session: &str, credentials: IndexMap<String, CredentialValue>, ttl: Duration) {
    let mut pending = PENDING.lock();
    // Offers whose turn never came would otherwise pile up for the life of the process — every
    // session ever driven leaves one behind when its prompt is dropped.
    let now = Instant::now();
    pending.retain(|_, offer| offer.expires > now);
    // `Instant + Duration` panics when the sum is not representable, and `ttl` arrives from the
    // wire: a caller asking for `u64::MAX` seconds must not be able to abort whatever is answering
    // the request. Falling back to the default keeps the offer usable rather than dropping it.
    let expires = now.checked_add(ttl).unwrap_or_else(|| now + DEFAULT_TTL);
    pending.insert(session.to_string(), Override { credentials, expires });
}

/// Take the override for `session`, if one is present and unexpired.
///
/// Taking removes it: one offer covers exactly one turn, so a machine never keeps using a
/// credential its driver supplied once.
pub fn take(session: &str) -> Option<IndexMap<String, CredentialValue>> {
    let mut pending = PENDING.lock();
    let live = pending.get(session).is_some_and(|offer| offer.expires > Instant::now());
    let offer = pending.remove(session)?;
    live.then_some(offer.credentials)
}

/// Drop whatever is pending for `session`.
///
/// For tests, and for a caller that removes a session. Nothing in production calls it today: the
/// TTL bounds the entry, and `install` prunes the expired ones on the next offer.
pub fn forget(session: &str) {
    PENDING.lock().remove(session);
}

/// Whether an override is waiting for `session`. A bool, never the credential, so it is safe for a
/// caller to ask (a driver confirming its own request landed) and for a test to assert on. The
/// value itself is only ever reachable through [`take`]/[`turn_credentials`].
pub fn pending(session: &str) -> bool {
    PENDING.lock().get(session).is_some_and(|offer| offer.expires > Instant::now())
}

/// Mark the start of a turn resolving models for `session`. The guard ends the turn's hold on its
/// credential when it drops, so the next turn starts from whatever its own driver supplied.
pub fn begin_turn(session: &str) -> TurnGuard {
    let mut turns = TURNS.lock();
    let turn = turns.entry(session.to_string()).or_insert_with(|| Turn {
        open: 0,
        looked: false,
        credentials: IndexMap::new(),
    });
    turn.open += 1;
    TurnGuard { session: session.to_string() }
}

/// The credentials `session`'s current turn resolves its provider with, if its driver supplied any.
///
/// `None` means "this machine's own config decides", which is every locally started turn and every
/// session nothing was sent for. Called from model resolution, so it must never block on I/O.
pub fn turn_credentials(session: &str) -> Option<IndexMap<String, CredentialValue>> {
    let mut turns = TURNS.lock();
    let turn = turns.get_mut(session)?;
    if !turn.looked {
        if let Some(credentials) = take(session) {
            turn.credentials = credentials;
        }
        turn.looked = true;
    }
    (!turn.credentials.is_empty()).then(|| turn.credentials.clone())
}

/// Ends a turn's hold on its credential (see [`begin_turn`]).
pub struct TurnGuard {
    session: String,
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        let mut turns = TURNS.lock();
        let Some(turn) = turns.get_mut(&self.session) else { return };
        turn.open = turn.open.saturating_sub(1);
        if turn.open == 0 {
            turns.remove(&self.session);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credential(key: &str) -> IndexMap<String, CredentialValue> {
        let mut map = IndexMap::new();
        map.insert("hms1".to_string(), CredentialValue::Key { key: key.into(), metadata: None });
        map
    }

    #[test]
    fn an_installed_override_is_taken_once() {
        let session = "ses_turn_config_once";
        install(session, credential("sk-once"), DEFAULT_TTL);

        let taken = take(session).expect("the offer is there");
        assert!(matches!(taken.get("hms1"), Some(CredentialValue::Key { key, .. }) if key == "sk-once"));
        assert!(take(session).is_none(), "one offer covers one turn, not every turn after it");
        assert!(!pending(session));
    }

    #[test]
    fn an_expired_override_is_not_taken() {
        let session = "ses_turn_config_expired";
        // `Duration::ZERO` expires the offer the instant it is installed, without moving the clock.
        install(session, credential("sk-expired"), Duration::ZERO);

        assert!(take(session).is_none(), "a stale credential must never be used");
        assert!(!pending(session), "and it is dropped, not left to expire again");
    }

    #[test]
    fn an_unrepresentable_ttl_falls_back_to_the_default_instead_of_panicking() {
        let session = "ses_turn_config_overflow";
        // `Duration::MAX` is a legal `Duration` but `Instant::now() + Duration::MAX` is not: the add
        // panics, and this runs inside the responder that answers a peer. The offer must survive the
        // bad number as a normal default-length one.
        install(session, credential("sk-overflow"), Duration::MAX);

        assert!(pending(session), "an unusable ttl must not silently discard the credential");
        assert!(take(session).is_some());
    }

    #[test]
    fn forget_clears_a_live_override() {
        let session = "ses_turn_config_forget";
        install(session, credential("sk-forget"), DEFAULT_TTL);
        assert!(pending(session));

        forget(session);
        assert!(!pending(session));
        assert!(take(session).is_none());
    }

    #[test]
    fn every_resolution_of_one_turn_uses_the_supplied_credential() {
        let session = "ses_turn_config_turn";
        install(session, credential("sk-turn"), DEFAULT_TTL);

        {
            let _turn = begin_turn(session);
            let supplied = turn_credentials(session).expect("the driver's credential");
            assert!(matches!(supplied.get("hms1"), Some(CredentialValue::Key { key, .. }) if key == "sk-turn"));
            // A reload within the same turn (the router switching account, a compaction) still
            // resolves with it, which is why the first lookup does not spend it.
            assert!(turn_credentials(session).is_some());
        }

        assert!(!pending(session), "the turn took the offer");
        assert!(turn_credentials(session).is_none(), "and the next turn starts from its own driver");
    }

    #[test]
    fn a_turn_that_never_resolves_leaves_the_offer_for_the_real_prompt() {
        let session = "ses_turn_config_control";
        install(session, credential("sk-control"), DEFAULT_TTL);

        // A control-only drain (a session removal, a move) runs no model; it must not eat the offer
        // the prompt behind it is waiting to use.
        drop(begin_turn(session));
        assert!(pending(session));

        let _turn = begin_turn(session);
        assert!(turn_credentials(session).is_some());
    }

    #[test]
    fn an_offer_arriving_mid_turn_belongs_to_the_next_one() {
        let session = "ses_turn_config_late";
        let _turn = begin_turn(session);
        assert!(turn_credentials(session).is_none(), "this turn started with nothing");

        install(session, credential("sk-late"), DEFAULT_TTL);
        assert!(
            turn_credentials(session).is_none(),
            "a turn that already looked does not take an offer that arrived after it started"
        );
        assert!(pending(session), "it stays for the prompt that follows");
    }

    #[test]
    fn without_a_turn_nothing_is_consumed() {
        let session = "ses_turn_config_no_turn";
        install(session, credential("sk-idle"), DEFAULT_TTL);
        // Resolution outside a turn (`session.generated` text, a title for an idle chat) must not
        // spend the credential the next prompt needs.
        assert!(turn_credentials(session).is_none());
        assert!(pending(session));
    }
}
