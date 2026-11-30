//! The fan-out of changes to live SSE streams.
//!
//! - Per match: one `broadcast` channel per match id carrying fresh views, for the score and
//!   view streams.
//! - Per user: one channel per owner id carrying a bare "something changed" signal, for the
//!   owned-matches list stream, which re-reads the list on it. A match the user owns was
//!   created, or a command was applied to it.
//! - Per event: one channel per event id carrying a bare "something changed" signal, for the
//!   coordinator's event stream, which re-reads the event on it: a coordinator route changed
//!   the event, a command was applied to one of its matches, or a court phone came or went.
//!
//! A mutation describes what it changed as a [`Changes`], and [`Hub::apply`] sends it. Outside
//! [`CourtPhones`] and [`PhoneGuard`], `apply` is the only production caller of `publish`,
//! `close`, `notify_user` and `notify_event`; they stay `pub` because integration tests call
//! them directly.
//!
//! [`CourtPhones`] counts the court phones connected to each court, in memory only.
//!
//! A channel is created on the first subscribe and dropped as soon as its last
//! [`Subscription`] goes (and, as a backstop, when a publish finds no receivers), so the maps
//! only hold what someone is watching. The lock is a plain `std::sync::Mutex`: it guards map
//! operations and a non-blocking `send` only, never an await.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::broadcast;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::matches::commands::MatchView;

/// How many messages a slow stream may fall behind before it lags (and re-reads the store).
pub const CAPACITY: usize = 16;

/// One map of channels by key, carrying `T`.
#[derive(Debug)]
struct Channels<T> {
    map: Mutex<HashMap<String, broadcast::Sender<T>>>,
}

impl<T> Default for Channels<T> {
    fn default() -> Self {
        Channels {
            map: Mutex::new(HashMap::new()),
        }
    }
}

impl<T: Clone> Channels<T> {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, broadcast::Sender<T>>> {
        // Nothing here can leave the map half-updated, so a poisoned lock is still usable.
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn subscribe(&self, key: &str) -> broadcast::Receiver<T> {
        self.lock()
            .entry(key.to_owned())
            .or_insert_with(|| broadcast::channel(CAPACITY).0)
            .subscribe()
    }

    fn publish(&self, key: &str, value: T) {
        let mut map = self.lock();
        let Some(tx) = map.get(key) else {
            return;
        };
        // `send` fails only when there are no receivers, which the check below handles.
        let _ = tx.send(value);
        if tx.receiver_count() == 0 {
            map.remove(key);
        }
    }

    fn release(&self, key: &str) {
        let mut map = self.lock();
        if map.get(key).is_some_and(|tx| tx.receiver_count() == 0) {
            map.remove(key);
        }
    }
}

/// What a mutation changed, for [`Hub::apply`] to tell the streams about.
#[must_use = "nothing is sent until Hub::apply carries the Changes out"]
#[derive(Debug, Default)]
pub struct Changes {
    /// Match ids whose channels end (no repeats).
    closed: Vec<String>,
    /// Fresh views to publish. Not deduplicated: each one is a revision.
    views: Vec<MatchView>,
    /// Event ids to notify (no repeats).
    events: Vec<String>,
    /// Owner ids to notify (no repeats).
    users: Vec<String>,
}

/// Push `id` unless it is already there. The lists are tiny, so a scan is enough.
fn push_unique(list: &mut Vec<String>, id: String) {
    if !list.contains(&id) {
        list.push(id);
    }
}

impl Changes {
    /// No changes yet.
    pub fn new() -> Changes {
        Changes::default()
    }

    /// End the match's channel.
    pub fn closed(mut self, match_id: impl Into<String>) -> Changes {
        push_unique(&mut self.closed, match_id.into());
        self
    }

    /// Publish a fresh view to its match's watchers.
    pub fn view(mut self, view: MatchView) -> Changes {
        self.views.push(view);
        self
    }

    /// Tell the event's streams that it changed.
    pub fn event(mut self, event_id: impl Into<String>) -> Changes {
        push_unique(&mut self.events, event_id.into());
        self
    }

    /// Tell the user's list streams that one of their matches changed.
    pub fn user(mut self, user_id: impl Into<String>) -> Changes {
        push_unique(&mut self.users, user_id.into());
        self
    }

    /// Combine two sets of changes, keeping each id once.
    pub fn merge(mut self, other: Changes) -> Changes {
        for id in other.closed {
            push_unique(&mut self.closed, id);
        }
        self.views.extend(other.views);
        for id in other.events {
            push_unique(&mut self.events, id);
        }
        for id in other.users {
            push_unique(&mut self.users, id);
        }
        self
    }

    /// Whether there is nothing to send.
    pub fn is_empty(&self) -> bool {
        self.closed.is_empty()
            && self.views.is_empty()
            && self.events.is_empty()
            && self.users.is_empty()
    }
}

#[derive(Debug, Default)]
pub struct Hub {
    matches: Channels<Arc<MatchView>>,
    users: Channels<()>,
    events: Channels<()>,
}

impl Hub {
    pub fn new() -> Hub {
        Hub::default()
    }

    /// Watch a match. The returned subscription sees every view published after this call.
    pub fn subscribe(self: &Arc<Self>, match_id: &str) -> Subscription {
        Subscription {
            rx: Some(self.matches.subscribe(match_id)),
            hub: Arc::clone(self),
            key: match_id.to_owned(),
            channels: |hub| &hub.matches,
        }
    }

    /// Send a fresh view to everyone watching its match. A match nobody watches is skipped.
    pub fn publish(&self, view: MatchView) {
        let id = view.id.clone();
        self.matches.publish(&id, Arc::new(view));
    }

    /// Drop the match's entry. The sender goes with it, so every subscriber's `recv` returns
    /// `Closed` and its stream ends. Used when the match is purged or a bracket withdraws it.
    pub fn close(&self, match_id: &str) {
        self.matches.lock().remove(match_id);
    }

    /// Carry out `changes` in a fixed order: close, publish, notify events, notify users. A
    /// match that is both closed and given a view ends closed: its watchers never see the view.
    pub fn apply(&self, changes: Changes) {
        for id in &changes.closed {
            self.close(id);
        }
        for view in changes.views {
            self.publish(view);
        }
        for id in &changes.events {
            self.notify_event(id);
        }
        for id in &changes.users {
            self.notify_user(id);
        }
    }

    /// Whether anyone is watching the match.
    pub fn is_watched(&self, match_id: &str) -> bool {
        self.matches.lock().contains_key(match_id)
    }

    /// The number of matches with a live channel.
    pub fn len(&self) -> usize {
        self.matches.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.matches.lock().is_empty()
    }

    /// Watch a user's owned matches. The subscription gets a `()` for every change notified
    /// after this call.
    pub fn subscribe_user(self: &Arc<Self>, user_id: &str) -> Subscription<()> {
        Subscription {
            rx: Some(self.users.subscribe(user_id)),
            hub: Arc::clone(self),
            key: user_id.to_owned(),
            channels: |hub| &hub.users,
        }
    }

    /// Tell the user's list streams that one of their matches changed. Nobody watching: skipped.
    pub fn notify_user(&self, user_id: &str) {
        self.users.publish(user_id, ());
    }

    /// Whether anyone is watching the user's owned matches.
    pub fn is_user_watched(&self, user_id: &str) -> bool {
        self.users.lock().contains_key(user_id)
    }

    /// Watch an event. The subscription gets a `()` for every change notified after this call.
    pub fn subscribe_event(self: &Arc<Self>, event_id: &str) -> Subscription<()> {
        Subscription {
            rx: Some(self.events.subscribe(event_id)),
            hub: Arc::clone(self),
            key: event_id.to_owned(),
            channels: |hub| &hub.events,
        }
    }

    /// Tell the event's streams that it changed. Nobody watching: skipped.
    pub fn notify_event(&self, event_id: &str) {
        self.events.publish(event_id, ());
    }
}

/// How many court phones (court streams opened with a court's scorer token) are connected to
/// each court, for the coordinator's "Phone connected". In memory only: a restart starts at 0,
/// and the phones' reconnects count again. The lock guards map operations only, never an await.
#[derive(Debug, Default)]
pub struct CourtPhones {
    counts: Mutex<HashMap<String, usize>>,
}

impl CourtPhones {
    pub fn new() -> CourtPhones {
        CourtPhones::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, usize>> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Count one more phone on `court_id` until the returned guard drops. Both the join and the
    /// drop notify the event, so its coordinator sees the phone come and go.
    pub fn join(self: &Arc<Self>, hub: &Arc<Hub>, event_id: &str, court_id: &str) -> PhoneGuard {
        *self.lock().entry(court_id.to_owned()).or_insert(0) += 1;
        hub.notify_event(event_id);
        PhoneGuard {
            phones: Arc::clone(self),
            hub: Arc::clone(hub),
            event_id: event_id.to_owned(),
            court_id: court_id.to_owned(),
        }
    }

    /// The phones connected to `court_id` right now.
    pub fn count(&self, court_id: &str) -> usize {
        self.lock().get(court_id).copied().unwrap_or(0)
    }
}

/// One connected court phone; dropping it takes the phone off the count.
#[derive(Debug)]
pub struct PhoneGuard {
    phones: Arc<CourtPhones>,
    hub: Arc<Hub>,
    event_id: String,
    court_id: String,
}

impl Drop for PhoneGuard {
    fn drop(&mut self) {
        {
            let mut counts = self.phones.lock();
            if let Some(n) = counts.get_mut(&self.court_id) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    counts.remove(&self.court_id);
                }
            }
        }
        self.hub.notify_event(&self.event_id);
    }
}

/// A receiver for one match (or, with `T = ()`, one user). Dropping the last one for a key
/// removes its hub entry.
pub struct Subscription<T: Clone = Arc<MatchView>> {
    rx: Option<broadcast::Receiver<T>>,
    hub: Arc<Hub>,
    key: String,
    /// Which of the hub's maps `key` lives in.
    channels: fn(&Hub) -> &Channels<T>,
}

impl<T: Clone> std::fmt::Debug for Subscription<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl<T: Clone> Subscription<T> {
    pub async fn recv(&mut self) -> Result<T, RecvError> {
        match &mut self.rx {
            Some(rx) => rx.recv().await,
            None => Err(RecvError::Closed),
        }
    }

    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        match &mut self.rx {
            Some(rx) => rx.try_recv(),
            None => Err(TryRecvError::Closed),
        }
    }
}

impl<T: Clone> Drop for Subscription<T> {
    fn drop(&mut self) {
        // Drop the receiver first so `release` sees the count without it.
        drop(self.rx.take());
        (self.channels)(&self.hub).release(&self.key);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::matches::store::Teams;
    use padel_scoring::{DeuceRule, Format, Player, Start, Team, replay};

    fn view(id: &str, revision: i64) -> MatchView {
        let format = Format::Timed {
            deuce: DeuceRule::Advantage,
            draws_allowed: true,
        };
        let start = Start {
            first_server: Player {
                team: Team::A,
                index: 0,
            },
            other_first_server: 0,
        };
        MatchView {
            id: id.to_owned(),
            format,
            start,
            teams: Teams {
                a: ["A1".into(), "A2".into()],
                b: ["B1".into(), "B2".into()],
            },
            revision,
            head_seq: 0,
            events: Vec::new(),
            score: replay(&format, &start, &[]).unwrap(),
            locked: false,
        }
    }

    #[test]
    fn a_view_reaches_the_match_subscriber() {
        let hub = Arc::new(Hub::new());
        let mut sub = hub.subscribe("m1");
        hub.apply(Changes::new().view(view("m1", 3)));
        assert_eq!(sub.try_recv().unwrap().revision, 3);
    }

    #[test]
    fn closed_ends_the_match_subscription() {
        let hub = Arc::new(Hub::new());
        let mut sub = hub.subscribe("m1");
        hub.apply(Changes::new().closed("m1"));
        assert_eq!(sub.try_recv().unwrap_err(), TryRecvError::Closed);
    }

    #[test]
    fn an_event_reaches_the_event_subscriber() {
        let hub = Arc::new(Hub::new());
        let mut sub = hub.subscribe_event("e1");
        hub.apply(Changes::new().event("e1"));
        assert!(sub.try_recv().is_ok());
    }

    #[test]
    fn a_user_reaches_the_user_subscriber() {
        let hub = Arc::new(Hub::new());
        let mut sub = hub.subscribe_user("u1");
        hub.apply(Changes::new().user("u1"));
        assert!(sub.try_recv().is_ok());
    }

    #[test]
    fn empty_changes_send_nothing() {
        let hub = Arc::new(Hub::new());
        let mut m = hub.subscribe("m1");
        let mut e = hub.subscribe_event("e1");
        let mut u = hub.subscribe_user("u1");
        let changes = Changes::new();
        assert!(changes.is_empty());
        hub.apply(changes);
        assert_eq!(m.try_recv().unwrap_err(), TryRecvError::Empty);
        assert_eq!(e.try_recv().unwrap_err(), TryRecvError::Empty);
        assert_eq!(u.try_recv().unwrap_err(), TryRecvError::Empty);
        assert!(!Changes::new().user("u1").is_empty());
    }

    #[test]
    fn the_same_event_or_user_twice_notifies_once() {
        let hub = Arc::new(Hub::new());
        let mut e = hub.subscribe_event("e1");
        let mut u = hub.subscribe_user("u1");
        hub.apply(Changes::new().event("e1").event("e1").user("u1").user("u1"));
        assert!(e.try_recv().is_ok());
        assert_eq!(e.try_recv().unwrap_err(), TryRecvError::Empty);
        assert!(u.try_recv().is_ok());
        assert_eq!(u.try_recv().unwrap_err(), TryRecvError::Empty);
    }

    #[test]
    fn the_same_match_closed_twice_is_fine() {
        let hub = Arc::new(Hub::new());
        let mut sub = hub.subscribe("m1");
        hub.apply(Changes::new().closed("m1").closed("m1"));
        assert_eq!(sub.try_recv().unwrap_err(), TryRecvError::Closed);
    }

    #[test]
    fn merge_combines_and_deduplicates() {
        let hub = Arc::new(Hub::new());
        let mut m = hub.subscribe("m1");
        let mut e = hub.subscribe_event("e1");
        let mut u = hub.subscribe_user("u1");
        let a = Changes::new().view(view("m1", 1)).event("e1").user("u1");
        let b = Changes::new().view(view("m1", 2)).event("e1").user("u1");
        hub.apply(a.merge(b));
        assert_eq!(m.try_recv().unwrap().revision, 1);
        assert_eq!(m.try_recv().unwrap().revision, 2);
        assert!(e.try_recv().is_ok());
        assert_eq!(e.try_recv().unwrap_err(), TryRecvError::Empty);
        assert!(u.try_recv().is_ok());
        assert_eq!(u.try_recv().unwrap_err(), TryRecvError::Empty);
    }

    #[test]
    fn close_runs_before_publish() {
        // The fixed order: a match that is closed and given a view ends closed. Its watcher
        // never sees the view.
        let hub = Arc::new(Hub::new());
        let mut sub = hub.subscribe("x");
        hub.apply(Changes::new().view(view("x", 1)).closed("x"));
        assert_eq!(sub.try_recv().unwrap_err(), TryRecvError::Closed);
    }
}
