//! Event bus (`core/src/bus.ts`): durable session events are committed through the storage
//! projector, then broadcast with ephemeral events to live subscribers.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::broadcast;

use rally_schema::event::{Durable, Envelope, SessionEvent};
use rally_schema::types::{LocationRef, Metadata};
use rally_storage::projector::Committing;
use rally_storage::Database;

pub type Event = Arc<Envelope>;

thread_local! {
    static NO_LOCATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

tokio::task_local! {
    static NO_LOCATION_TASK: ();
}

/// Runs `f` with events (ephemeral and durable) published without a location. Upstream's
/// `bus.publish` takes the envelope location from the ambient Location service, so code that runs
/// outside one publishes none: plugin code (e.g. `context.progress` of a plugin tool) and the
/// session routes that have no location middleware since 2.2 (`session.update`, `session.fork`,
/// `session.switchAgent`, `session.switchModel`, `session.revert.commit`, `session.background`;
/// protocol/src/groups/session.ts).
pub fn without_location<R>(f: impl FnOnce() -> R) -> R {
    let previous = NO_LOCATION.with(|c| c.replace(true));
    let out = f();
    NO_LOCATION.with(|c| c.set(previous));
    out
}

/// [`without_location`] for a future: events the future publishes from its own task carry no
/// location (tasks it spawns are not affected, like work upstream forks into a location's scope).
pub async fn without_location_async<F: std::future::Future>(f: F) -> F::Output {
    NO_LOCATION_TASK.scope((), f).await
}

/// Whether the caller publishes outside any location (see [`without_location`]).
fn unlocated() -> bool {
    NO_LOCATION.with(|c| c.get()) || NO_LOCATION_TASK.try_with(|_| ()).is_ok()
}

#[derive(Clone)]
pub struct Bus {
    db: Database,
    tx: broadcast::Sender<Event>,
    /// `features.media_blob` of each loaded location, by directory (see [`Bus::set_media_blob`]).
    media: Arc<parking_lot::RwLock<std::collections::HashMap<String, bool>>>,
    /// `features.part_rows` of each loaded location, by directory (see [`Bus::set_part_rows`]).
    part_rows: Arc<parking_lot::RwLock<std::collections::HashMap<String, bool>>>,
}

/// A durable session event to publish.
pub struct Durable1 {
    pub event: SessionEvent,
    pub metadata: Option<Metadata>,
    /// Explicit event id (e.g. derived from a client message id).
    pub id: Option<String>,
}

impl From<SessionEvent> for Durable1 {
    fn from(event: SessionEvent) -> Self {
        Durable1 { event, metadata: None, id: None }
    }
}

impl Bus {
    pub fn new(db: Database) -> Self {
        let (tx, _) = broadcast::channel(4096);
        Bus { db, tx, media: Default::default(), part_rows: Default::default() }
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    /// Records a loaded location's `features.media_blob` (`SessionBlob.enabledFor`): events of sessions in
    /// that directory store their inline media as blobs. On by default, so a location that never
    /// loaded also blobs media; only an explicit opt-out keeps it inline.
    pub fn set_media_blob(&self, directories: &[&str], on: bool) {
        let mut media = self.media.write();
        for d in directories {
            media.insert(d.to_string(), on);
        }
    }

    /// Whether a location (by directory) loaded, so [`Bus::media_blob`] knows its config.
    pub fn media_blob_known(&self, directory: &str) -> bool {
        self.media.read().contains_key(directory)
    }

    /// Whether a location (by directory) stores media as blobs.
    pub fn media_blob(&self, directory: &str) -> bool {
        self.media.read().get(directory).copied().unwrap_or(true)
    }

    /// Records a loaded location's `features.part_rows` (`partRowsEnabled` reads the config in scope where an
    /// event projects): assistant parts of sessions in that directory are written as `session_part` rows. On by
    /// default; an event published outside any location still writes whole messages.
    pub fn set_part_rows(&self, directories: &[&str], on: bool) {
        let mut part_rows = self.part_rows.write();
        for d in directories {
            part_rows.insert(d.to_string(), on);
        }
    }

    /// Whether a location (by directory) writes assistant parts as `session_part` rows.
    pub fn part_rows(&self, directory: &str) -> bool {
        self.part_rows.read().get(directory).copied().unwrap_or(true)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    fn session_location(&self, session_id: &str) -> Option<LocationRef> {
        self.db
            .with(|c| {
                use rusqlite::OptionalExtension;
                c.query_row("SELECT directory, workspace_id FROM session_v2 WHERE id = ?", [session_id], |r| {
                    Ok(LocationRef { directory: r.get(0)?, workspace_id: r.get(1)? })
                })
                .optional()
            })
            .ok()
            .flatten()
    }

    /// The location a live subscriber scoped to one location receives `env` in: its envelope location, or
    /// for an unlocated session event the session's owner (the parent for `session.forked`), as
    /// upstream's `Bus.subscribe` routes them (core/src/bus.ts `prepareRoutes`). `None` reaches every location.
    pub fn route(&self, env: &Envelope) -> Option<LocationRef> {
        if let Some(location) = &env.location {
            return Some(location.clone());
        }
        if !env.kind.starts_with("session.") {
            return None;
        }
        let key = if env.kind == "session.forked" { "parentID" } else { "sessionID" };
        let owner = env.data.get(key).and_then(Value::as_str)?;
        self.session_location(owner)
    }

    /// Ephemeral event (never stored).
    pub fn publish(&self, kind: &str, data: Value, location: Option<LocationRef>) -> Event {
        let location = if unlocated() { None } else { location };
        let env = Arc::new(Envelope {
            id: rally_schema::id::event(),
            created: rally_schema::id::now_ms(),
            metadata: None,
            kind: kind.to_string(),
            durable: None,
            location,
            data,
        });
        let _ = self.tx.send(env.clone());
        env
    }

    /// Broadcast an already-committed envelope.
    pub fn broadcast(&self, env: Envelope) -> Event {
        let env = Arc::new(env);
        let _ = self.tx.send(env.clone());
        env
    }

    /// Ephemeral session event routed to the session's location.
    pub fn publish_session_ephemeral(&self, session_id: &str, kind: &str, data: Value) -> Event {
        let loc = self.session_location(session_id);
        self.publish(kind, data, loc)
    }

    /// Commit durable session events (one aggregate) atomically, then broadcast.
    /// `hook(conn, index, seq)` runs inside the transaction after each projection.
    pub fn commit_with(
        &self,
        events: Vec<Durable1>,
        hook: impl FnMut(&rusqlite::Connection, usize, i64) -> anyhow::Result<()>,
    ) -> anyhow::Result<Vec<Event>> {
        if events.is_empty() {
            return Ok(vec![]);
        }
        let session = events[0].event.session_id().to_string();
        let before = self.session_location(&session);
        // The config the projection sees: the session's location, the parent's for a fork (`ForkMedia`).
        let media = match &events[0].event {
            SessionEvent::Forked { parent_id, .. } => {
                self.session_location(parent_id).is_some_and(|l| self.media_blob(&l.directory))
            }
            _ => before.as_ref().is_some_and(|l| self.media_blob(&l.directory)),
        };
        let part_rows = !unlocated() && before.as_ref().is_some_and(|l| self.part_rows(&l.directory));
        let ids: Vec<String> = events.iter().map(|e| e.id.clone().unwrap_or_else(rally_schema::id::event)).collect();
        let created = rally_schema::id::now_ms();
        let committing: Vec<Committing> = events
            .iter()
            .zip(&ids)
            .map(|(e, id)| Committing { id, created, metadata: e.metadata.as_ref(), event: &e.event, media, part_rows })
            .collect();
        let seqs = self.db.commit_session_events(&committing, hook)?;
        let after = self.session_location(&session);
        let mut out = Vec::with_capacity(events.len());
        let mut usage = false;
        let unlocated = unlocated();
        let moving = events.iter().any(|e| matches!(e.event, SessionEvent::Moved { .. }));
        for ((e, id), seq) in events.into_iter().zip(ids).zip(seqs) {
            usage |= matches!(
                &e.event,
                SessionEvent::StepEnded { .. }
                    | SessionEvent::UsageRecorded { .. }
                    | SessionEvent::StepFailed { cost: Some(_), tokens: Some(_), .. }
            );
            // session.created/forked use the new row. A move is published from the session's old Location (the drain
            // runs there), so its batch keeps that location; plugins hear the move at both (see `Plugins`).
            // Execution lifecycle events come from the global coordinator upstream (no Location service in
            // context), so their envelopes carry no location.
            let location = match &e.event {
                // Published outside any Location scope (see `without_location`).
                _ if unlocated => None,
                SessionEvent::ExecutionStarted { .. }
                | SessionEvent::ExecutionSucceeded { .. }
                | SessionEvent::ExecutionFailed { .. }
                | SessionEvent::ExecutionInterrupted { .. } => None,
                // `session.remove` runs outside any Location scope upstream (the route has no
                // location middleware, server/src/handlers/session.ts), so `bus.publish` attaches
                // no location (core/src/bus.ts `publish`).
                SessionEvent::Deleted { .. } => None,
                // Inbox cancellation and delivery changes come from routes without location middleware
                // (`session.inbox.cancel`, `session.inbox.update`, `session.move`), so no location either.
                SessionEvent::InboxCancelled { .. } | SessionEvent::InboxDeliveryChanged { .. } => None,
                _ if moving => before.clone().or_else(|| after.clone()),
                _ => after.clone().or_else(|| before.clone()),
            };
            let env = Arc::new(Envelope {
                id,
                created,
                metadata: e.metadata,
                kind: e.event.type_name(),
                durable: Some(Durable { aggregate_id: session.clone(), seq, version: e.event.version() }),
                location,
                data: e.event.data(),
            });
            let _ = self.tx.send(env.clone());
            out.push(env);
        }
        if usage {
            if let Ok(Some((cost, tokens))) = self.db.session_usage(&session) {
                // Published by the (global) projector upstream: no envelope location.
                self.publish("session.usage.updated", serde_json::json!({"sessionID": session, "cost": cost, "tokens": tokens}), None);
            }
        }
        Ok(out)
    }

    pub fn commit(&self, events: Vec<Durable1>) -> anyhow::Result<Vec<Event>> {
        self.commit_with(events, |_, _, _| Ok(()))
    }

    /// Commit durable events for several sessions atomically, then broadcast them.
    ///
    /// A Lead's onboarding must enter every admitted worker's inbox in the same
    /// transaction as the team generation. A partial per-session commit could
    /// otherwise leave a generation whose members never received instructions.
    pub fn commit_many_with(
        &self,
        events: Vec<Durable1>,
        hook: impl FnMut(&rusqlite::Connection, usize, i64) -> anyhow::Result<()>,
    ) -> anyhow::Result<Vec<Event>> {
        if events.is_empty() {
            return Ok(vec![]);
        }
        let ids: Vec<String> = events.iter().map(|e| e.id.clone().unwrap_or_else(rally_schema::id::event)).collect();
        let created = rally_schema::id::now_ms();
        let committing: Vec<Committing> = events
            .iter()
            .zip(&ids)
            .map(|(e, id)| {
                let session_id = e.event.session_id();
                let location = self.session_location(session_id);
                let media = location.as_ref().is_some_and(|l| self.media_blob(&l.directory));
                let part_rows = !unlocated() && location.as_ref().is_some_and(|l| self.part_rows(&l.directory));
                Committing { id, created, metadata: e.metadata.as_ref(), event: &e.event, media, part_rows }
            })
            .collect();
        let seqs = self.db.commit_session_events_multi(&committing, hook)?;
        let unlocated = unlocated();
        let out = events
            .into_iter()
            .zip(ids)
            .zip(seqs)
            .map(|((e, id), seq)| {
                let session = e.event.session_id().to_string();
                let location = if unlocated { None } else { self.session_location(&session) };
                let env = Envelope {
                    id,
                    created,
                    metadata: e.metadata,
                    kind: e.event.type_name(),
                    durable: Some(Durable { aggregate_id: session, seq, version: e.event.version() }),
                    location,
                    data: e.event.data(),
                };
                self.broadcast(env)
            })
            .collect();
        Ok(out)
    }

    pub fn commit_one(&self, event: SessionEvent) -> anyhow::Result<Event> {
        Ok(self.commit(vec![event.into()])?.remove(0))
    }

    /// Commit one event with envelope metadata. [`Bus::commit_one`] always sets `metadata: None`; the
    /// publisher needs one event (`session.step.started`) to stamp the message it creates with the
    /// account that served the step, and the envelope metadata is what the projector stores as the
    /// message's `metadata` column. Nothing else about the event's wire shape changes.
    pub fn commit_one_with(&self, event: SessionEvent, metadata: Option<Metadata>) -> anyhow::Result<Event> {
        Ok(self.commit(vec![Durable1 { event, metadata, id: None }])?.remove(0))
    }
}
