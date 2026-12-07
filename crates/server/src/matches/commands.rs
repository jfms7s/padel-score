//! The command rules: live points, offline batches, undo, replace and idempotency.
//!
//! Every request runs in one write transaction and is all-or-nothing. Inside it the match and
//! its log are always re-read; the `&StoredMatch` a caller passes in only names the match.
//!
//! Outcomes and their HTTP shape ([`CommandOutcome::to_http`] is the single source of truth, so a
//! fresh answer and a replayed one are byte-for-byte the same):
//!
//! | Outcome    | Status | Body                                               | Saved for `client_id` |
//! |------------|--------|----------------------------------------------------|-----------------------|
//! | `Applied`  | 200    | `MatchView`                                        | yes                   |
//! | `Conflict` | 409    | `{"error":"conflict","view":MatchView}`            | no (depends on state) |
//! | `Locked`   | 409    | `{"error":"locked","view":MatchView}`              | no (depends on state) |
//! | `Rejected` | 422    | `{"error":"rejected","kind":ErrorKind,"index":n}`  | yes                   |
//! | `Invalid`  | 400    | `{"error":"invalid","message":"..."}`              | no                    |
//! | `Replayed` | stored | the stored body, verbatim                          | (it is the saved one) |
//!
//! A resend whose result was saved comes back as `Replayed { status, body }`; serve it as is.
//!
//! A typed final score ([`record_final`]) is stored as the canonical point events of
//! [`events_for_final`], replacing every effective event. The coordinator's typed result locks
//! the match ([`Authority::Owner`]); a locked match refuses every scorer-token change.

use padel_scoring::{
    ErrorKind, Event, FinalScore, Format, ReplayError, Score, Start, Status, Team,
    events_for_final, replay,
};
use serde::{Deserialize, Serialize};

use crate::matches::results;
use crate::matches::store::{
    EventState, Store, StoreError, StoredEvent, StoredMatch, Teams, Tx, append, delete_match_in,
    events_in, find_result_in, head_seq_in, is_event_match_in, lock_result, mark, match_by_id_in,
    save_result, set_start_in, touch,
};

/// The most commands one request may carry.
pub const MAX_COMMANDS: usize = 1000;

/// The longest `client_id`, in bytes: it is written into every event row and result. Web and
/// watch ids are UUIDs (36 bytes); the non-stop runner's `time_up:{match uuid}:{seq}` is at
/// most 64.
pub const MAX_CLIENT_ID_BYTES: usize = 128;

/// The most event rows one match may hold, in any state: every command replays the whole log.
/// A best-of-3 match is at most 39 games plus tie-breaks, a few hundred points even with long
/// deuces, and a long timed match is similar; undone and replaced rows (mistaken taps, a
/// "keep mine", a retyped final) add some more. 5,000 is about ten times the longest real
/// match. An undo adds no row, so a match at the cap can still take its last point back.
///
/// The cap never stops what ends a match, so a scorer link that filled the log cannot lock
/// the match open: the owner's typed final (bounded by [`MAX_COMMANDS`], and it locks the
/// scorer out) and the clock runner's time-up ([`call_time_up`], one row, made by the server)
/// are exempt.
pub const MAX_EVENT_ROWS: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Command {
    Point {
        team: Team,
    },
    TimeUp,
    /// Undo the latest effective event, which must be `target_seq`.
    Undo {
        target_seq: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRequest {
    pub client_id: String,
    /// A batch (queued offline) must be based on the current revision; a live command need not.
    pub batch: bool,
    /// Binding for a batch, informational for a live command.
    pub base_revision: i64,
    pub commands: Vec<Command>,
}

/// "Keep mine" after a conflict: drop the server's events after `base_seq` and apply mine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaceRequest {
    pub client_id: String,
    pub base_revision: i64,
    pub base_seq: i64,
    pub commands: Vec<Command>,
}

/// Who is asking. The scorer token is refused on a locked match; the owner (the coordinator,
/// or the watch's owner route) never is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authority {
    Scorer,
    Owner,
}

/// A typed final score. `base_revision` is checked only when present: the court phone sends
/// it, the coordinator does not (its result wins).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinalRequest {
    pub client_id: String,
    pub base_revision: Option<i64>,
    pub score: FinalScore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewEvent {
    pub seq: i64,
    pub event: Event,
    /// The server's time when the request that saved the event was handled, in Unix seconds, so
    /// the points of one offline batch share one time. An event rewritten by a replace carries
    /// the time of the replace.
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchView {
    pub id: String,
    pub format: Format,
    pub start: Start,
    pub teams: Teams,
    pub revision: i64,
    /// The highest seq of any row, effective or not; 0 for an empty log.
    pub head_seq: i64,
    /// The effective events only, in seq order.
    pub events: Vec<ViewEvent>,
    pub score: Score,
    /// The coordinator has typed the result: scorer-token changes are refused. Serialized only
    /// when `true`, so a quick match's view is unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutcome {
    Applied(MatchView),
    /// Nothing was written; the view is the current state.
    Conflict(MatchView),
    /// The match is locked against the scorer token. Nothing was written; the view is the
    /// current state.
    Locked(MatchView),
    /// The engine refused the command at `index` within this request's `commands`. Nothing was
    /// written to the log.
    Rejected {
        kind: ErrorKind,
        index: usize,
    },
    /// A malformed request (no commands, too many, no `client_id` or one over
    /// [`MAX_CLIENT_ID_BYTES`]), or one that would take the match past [`MAX_EVENT_ROWS`]
    /// (never the owner's final or the runner's time-up).
    Invalid(&'static str),
    /// A resend: the saved result of the first request with this `client_id`.
    Replayed {
        status: u16,
        body: String,
    },
}

/// What a command did: the outcome the client gets (and that is saved for its `client_id`),
/// and the matches an event withdrew because of it (a bracket correction). The withdrawn ids
/// are not part of the saved result: a resend (`Replayed`) carries none, since the first
/// request already closed their streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Executed {
    pub outcome: CommandOutcome,
    pub withdrawn: Vec<String>,
}

impl From<CommandOutcome> for Executed {
    fn from(outcome: CommandOutcome) -> Self {
        Executed {
            outcome,
            withdrawn: Vec::new(),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
enum ErrorBody<'a> {
    Conflict { view: &'a MatchView },
    Locked { view: &'a MatchView },
    Rejected { kind: ErrorKind, index: usize },
    Invalid { message: &'a str },
}

impl CommandOutcome {
    /// The HTTP status and JSON body for this outcome.
    pub fn to_http(&self) -> Result<(u16, String), serde_json::Error> {
        Ok(match self {
            CommandOutcome::Applied(view) => (200, serde_json::to_string(view)?),
            CommandOutcome::Conflict(view) => {
                (409, serde_json::to_string(&ErrorBody::Conflict { view })?)
            }
            CommandOutcome::Locked(view) => {
                (409, serde_json::to_string(&ErrorBody::Locked { view })?)
            }
            CommandOutcome::Rejected { kind, index } => (
                422,
                serde_json::to_string(&ErrorBody::Rejected {
                    kind: *kind,
                    index: *index,
                })?,
            ),
            CommandOutcome::Invalid(message) => {
                (400, serde_json::to_string(&ErrorBody::Invalid { message })?)
            }
            CommandOutcome::Replayed { status, body } => (*status, body.clone()),
        })
    }
}

/// The match as clients see it: the score is a replay of the effective events.
pub fn view_of(m: &StoredMatch, events: &[StoredEvent]) -> Result<MatchView, ReplayError> {
    let effective: Vec<ViewEvent> = events
        .iter()
        .filter(|e| e.state == EventState::Effective)
        .map(|e| ViewEvent {
            seq: e.seq,
            event: e.event,
            at: e.created_at,
        })
        .collect();
    let played: Vec<Event> = effective.iter().map(|e| e.event).collect();
    let score = replay(&m.format, &m.start, &played)?;
    Ok(MatchView {
        id: m.id.clone(),
        format: m.format,
        start: m.start,
        teams: m.teams.clone(),
        revision: m.revision,
        head_seq: head_seq_of(events),
        events: effective,
        score,
        locked: m.result_locked_at.is_some(),
    })
}

/// Apply a live command or an offline batch. See the module docs for the outcomes.
pub async fn apply_command(
    store: &Store,
    m: &StoredMatch,
    req: CommandRequest,
    authority: Authority,
    now: i64,
) -> Result<CommandOutcome, StoreError> {
    Ok(apply_command_executed(store, m, req, authority, now)
        .await?
        .outcome)
}

/// [`apply_command`], also returning the matches withdrawn because of it. The HTTP routes use
/// this one so they can close the withdrawn matches' streams.
pub async fn apply_command_executed(
    store: &Store,
    m: &StoredMatch,
    req: CommandRequest,
    authority: Authority,
    now: i64,
) -> Result<Executed, StoreError> {
    let guard = if req.batch {
        Guard::Batch {
            base_revision: req.base_revision,
        }
    } else {
        Guard::Live
    };
    execute(
        store,
        &m.id,
        &req.client_id,
        guard,
        &req.commands,
        authority,
        now,
    )
    .await
}

/// Mark the effective events after `base_seq` as replaced, then apply `commands` as live
/// appends (new seqs continue past `head_seq`; seqs are never reused).
pub async fn replace_from(
    store: &Store,
    m: &StoredMatch,
    req: ReplaceRequest,
    authority: Authority,
    now: i64,
) -> Result<CommandOutcome, StoreError> {
    Ok(replace_from_executed(store, m, req, authority, now)
        .await?
        .outcome)
}

/// [`replace_from`], also returning the matches withdrawn because of it.
pub async fn replace_from_executed(
    store: &Store,
    m: &StoredMatch,
    req: ReplaceRequest,
    authority: Authority,
    now: i64,
) -> Result<Executed, StoreError> {
    let guard = Guard::Replace {
        base_revision: req.base_revision,
        base_seq: req.base_seq,
    };
    execute(
        store,
        &m.id,
        &req.client_id,
        guard,
        &req.commands,
        authority,
        now,
    )
    .await
}

/// Record a typed final score: mark every effective event replaced and append the canonical
/// events of `req.score`, in one transaction, under `req.client_id`. The owner's result also
/// locks the match (`result_locked_at = now`).
///
/// A score the engine refuses is `Err(StoreError::InvalidScore)`, before any transaction. One
/// whose events exceed [`MAX_COMMANDS`] is `Invalid`, like any other request that long.
pub async fn record_final(
    store: &Store,
    m: &StoredMatch,
    req: FinalRequest,
    authority: Authority,
    now: i64,
) -> Result<CommandOutcome, StoreError> {
    Ok(record_final_executed(store, m, req, authority, now)
        .await?
        .outcome)
}

/// [`record_final`], also returning the matches withdrawn because of it.
pub async fn record_final_executed(
    store: &Store,
    m: &StoredMatch,
    req: FinalRequest,
    authority: Authority,
    now: i64,
) -> Result<Executed, StoreError> {
    let events = events_for_final(&m.format, &req.score).map_err(StoreError::InvalidScore)?;
    let commands: Vec<Command> = events
        .into_iter()
        .map(|event| match event {
            Event::Point(team) => Command::Point { team },
            Event::TimeUp => Command::TimeUp,
        })
        .collect();
    let guard = Guard::Final {
        base_revision: req.base_revision,
    };
    execute(
        store,
        &m.id,
        &req.client_id,
        guard,
        &commands,
        authority,
        now,
    )
    .await
}

/// Call time on a timed match for the non-stop clock runner: a live `TimeUp` under the owner's
/// authority and `client_id`. It ends the match and the server makes it, not a client, so it is
/// exempt from [`MAX_EVENT_ROWS`]: a scorer who filled the log cannot stop the clock. It adds
/// one row, and the runner sends one only while no time-up is effective.
pub async fn call_time_up(
    store: &Store,
    m: &StoredMatch,
    client_id: &str,
    now: i64,
) -> Result<CommandOutcome, StoreError> {
    Ok(execute(
        store,
        &m.id,
        client_id,
        Guard::ServerTimeUp,
        &[Command::TimeUp],
        Authority::Owner,
        now,
    )
    .await?
    .outcome)
}

/// Choose who serves first, only while the log is empty (no row in any state). A locked match
/// refuses the scorer token. Errors: `Conflict("locked")`, `Conflict("already_started")`, or
/// `InvalidRules` for a bad `start`.
pub async fn set_start(
    store: &Store,
    m: &StoredMatch,
    start: Start,
    authority: Authority,
    now: i64,
) -> Result<MatchView, StoreError> {
    let mut tx = store.begin().await?;
    let m = match_by_id_in(&mut tx, &m.id)
        .await?
        .ok_or(StoreError::NotFound)?;
    if authority == Authority::Scorer && m.result_locked_at.is_some() {
        return Err(StoreError::Conflict("locked"));
    }
    if head_seq_in(&mut tx, &m.id).await? > 0 {
        return Err(StoreError::Conflict("already_started"));
    }
    start.validate()?;
    set_start_in(&mut tx, &m.id, &start).await?;
    touch(&mut tx, &m.id, now).await?;
    let m = match_by_id_in(&mut tx, &m.id)
        .await?
        .ok_or(StoreError::NotFound)?;
    let events = events_in(&mut tx, &m.id).await?;
    let view = view_of(&m, &events).map_err(corrupt)?;
    tx.commit().await?;
    Ok(view)
}

/// Delete a match started by mistake, with everything scored on it. Only an unfinished match
/// that is not an event's can go: 409 `finished` keeps a real result (it is in the history),
/// 409 `event_match` leaves an event's matches to its coordinator.
pub async fn delete_unfinished(store: &Store, m: &StoredMatch) -> Result<(), StoreError> {
    let mut tx = store.begin().await?;
    let m = match_by_id_in(&mut tx, &m.id)
        .await?
        .ok_or(StoreError::NotFound)?;
    if is_event_match_in(&mut tx, &m.id).await? {
        return Err(StoreError::Conflict("event_match"));
    }
    let events = events_in(&mut tx, &m.id).await?;
    let view = view_of(&m, &events).map_err(corrupt)?;
    if matches!(view.score.status, Status::Finished { .. }) {
        return Err(StoreError::Conflict("finished"));
    }
    delete_match_in(&mut tx, &m.id).await?;
    tx.commit().await?;
    Ok(())
}

enum Guard {
    Live,
    Batch {
        base_revision: i64,
    },
    Replace {
        base_revision: i64,
        base_seq: i64,
    },
    /// A typed final score: replaces every effective event.
    Final {
        base_revision: Option<i64>,
    },
    /// The non-stop clock runner's `TimeUp` ([`call_time_up`]): a live command the server
    /// makes, not a client, so it is exempt from [`MAX_EVENT_ROWS`]. No request route builds it.
    ServerTimeUp,
}

/// One event of the candidate effective list. `origin` is the index of the command that adds it
/// in this request, or `None` for an event already stored.
struct Candidate {
    seq: i64,
    event: Event,
    origin: Option<usize>,
}

/// The writes a request would make, once its undos are resolved.
struct Plan {
    candidate: Vec<Candidate>,
    appended: Vec<(i64, Event)>,
    undone: Vec<i64>,
}

fn head_seq_of(events: &[StoredEvent]) -> i64 {
    events.iter().map(|e| e.seq).max().unwrap_or(0)
}

fn corrupt(e: ReplayError) -> StoreError {
    StoreError::Corrupt(format!("stored effective events do not replay: {e}"))
}

fn invalid(client_id: &str, commands: &[Command]) -> Option<&'static str> {
    if client_id.trim().is_empty() {
        Some("client_id is required")
    } else if client_id.len() > MAX_CLIENT_ID_BYTES {
        Some("client_id is too long")
    } else if commands.is_empty() {
        Some("commands must not be empty")
    } else if commands.len() > MAX_COMMANDS {
        Some("too many commands in one request")
    } else {
        None
    }
}

/// Resolve `commands` against the effective events, in order. `None` means an undo did not name
/// the latest effective event at its point in the request: a conflict.
fn plan(effective: Vec<Candidate>, head_seq: i64, commands: &[Command]) -> Option<Plan> {
    let mut plan = Plan {
        candidate: effective,
        appended: Vec::new(),
        undone: Vec::new(),
    };
    let mut next_seq = head_seq + 1;
    for (index, command) in commands.iter().enumerate() {
        let event = match command {
            Command::Point { team } => Event::Point(*team),
            Command::TimeUp => Event::TimeUp,
            Command::Undo { target_seq } => {
                if plan.candidate.last().map(|c| c.seq) != Some(*target_seq) {
                    return None;
                }
                plan.candidate.pop();
                plan.undone.push(*target_seq);
                continue;
            }
        };
        plan.candidate.push(Candidate {
            seq: next_seq,
            event,
            origin: Some(index),
        });
        plan.appended.push((next_seq, event));
        next_seq += 1;
    }
    Some(plan)
}

/// The seqs a guard marks replaced, or `None` when it refuses the request (a conflict).
/// - `Live` and `ServerTimeUp`: always accepted, replace nothing.
/// - `Batch`: accepted only on the current `revision`, replaces nothing.
/// - `Replace`: accepted only on the current `revision` with `0 <= base_seq <= head_seq`;
///   replaces the effective events after `base_seq`.
/// - `Final`: accepted without a `base_revision` or on the current one; replaces every
///   effective event.
fn replaced_by(
    guard: &Guard,
    revision: i64,
    events: &[StoredEvent],
    head_seq: i64,
) -> Option<Vec<i64>> {
    match *guard {
        Guard::Live | Guard::ServerTimeUp => Some(Vec::new()),
        Guard::Batch { base_revision } => (base_revision == revision).then(Vec::new),
        Guard::Replace {
            base_revision,
            base_seq,
        } => (base_revision == revision && (0..=head_seq).contains(&base_seq))
            .then(|| effective_seqs_after(events, base_seq)),
        Guard::Final { base_revision } => base_revision
            .is_none_or(|r| r == revision)
            .then(|| effective_seqs_after(events, i64::MIN)),
    }
}

/// The seqs of the effective events after `after`.
fn effective_seqs_after(events: &[StoredEvent], after: i64) -> Vec<i64> {
    events
        .iter()
        .filter(|e| e.state == EventState::Effective && e.seq > after)
        .map(|e| e.seq)
        .collect()
}

async fn save(
    tx: &mut Tx<'_>,
    match_id: &str,
    client_id: &str,
    outcome: &CommandOutcome,
) -> Result<(), StoreError> {
    let (status, body) = outcome
        .to_http()
        .map_err(|e| StoreError::Db(sqlx::Error::Encode(Box::new(e))))?;
    save_result(tx, match_id, client_id, status, &body).await
}

async fn execute(
    store: &Store,
    match_id: &str,
    client_id: &str,
    guard: Guard,
    commands: &[Command],
    authority: Authority,
    now: i64,
) -> Result<Executed, StoreError> {
    if let Some(message) = invalid(client_id, commands) {
        return Ok(CommandOutcome::Invalid(message).into());
    }
    // Dropping `tx` without a commit rolls it back: every early return below writes nothing.
    let mut tx = store.begin().await?;
    if let Some(saved) = find_result_in(&mut tx, match_id, client_id).await? {
        return Ok(CommandOutcome::Replayed {
            status: saved.status,
            body: saved.body,
        }
        .into());
    }
    let m = match_by_id_in(&mut tx, match_id)
        .await?
        .ok_or(StoreError::NotFound)?;
    let events = events_in(&mut tx, match_id).await?;
    if authority == Authority::Scorer && m.result_locked_at.is_some() {
        return Ok(CommandOutcome::Locked(view_of(&m, &events).map_err(corrupt)?).into());
    }
    let head_seq = head_seq_of(&events);
    let conflict = || -> Result<Executed, StoreError> {
        Ok(CommandOutcome::Conflict(view_of(&m, &events).map_err(corrupt)?).into())
    };
    let locks = authority == Authority::Owner && matches!(guard, Guard::Final { .. });
    let Some(replaced) = replaced_by(&guard, m.revision, &events, head_seq) else {
        return conflict();
    };

    let effective = events
        .iter()
        .filter(|e| e.state == EventState::Effective && !replaced.contains(&e.seq))
        .map(|e| Candidate {
            seq: e.seq,
            event: e.event,
            origin: None,
        })
        .collect();
    let Some(plan) = plan(effective, head_seq, commands) else {
        return conflict();
    };
    // Counted inside this write transaction, so two requests cannot both pass it; after the
    // saved-result lookup above, so a resend of a saved command still answers as before. What
    // ends a match is exempt (see `MAX_EVENT_ROWS`): the owner's final and the server's time-up.
    let capped = !locks && !matches!(guard, Guard::ServerTimeUp);
    if capped && events.len() + plan.appended.len() > MAX_EVENT_ROWS {
        return Ok(CommandOutcome::Invalid("this match has too many events").into());
    }

    let played: Vec<Event> = plan.candidate.iter().map(|c| c.event).collect();
    if let Err(e) = replay(&m.format, &m.start, &played) {
        let origin = plan.candidate.get(e.index).and_then(|c| c.origin);
        return match (e.kind, origin) {
            // Rules are validated when the match is created, and the stored events replayed
            // cleanly before this request: either failing here means the log is broken.
            (ErrorKind::InvalidRules(_), _) | (_, None) => Err(corrupt(e)),
            (kind, Some(index)) => {
                let outcome = CommandOutcome::Rejected { kind, index };
                save(&mut tx, match_id, client_id, &outcome).await?;
                tx.commit().await?;
                Ok(outcome.into())
            }
        };
    }

    mark(&mut tx, match_id, &replaced, EventState::Replaced).await?;
    for (seq, event) in &plan.appended {
        append(&mut tx, match_id, *seq, *event, client_id, now).await?;
    }
    // An undo may target a row appended just above, so mark after appending.
    mark(&mut tx, match_id, &plan.undone, EventState::Undone).await?;
    touch(&mut tx, match_id, now).await?;
    if locks {
        lock_result(&mut tx, match_id, now).await?;
    }

    let m = match_by_id_in(&mut tx, match_id)
        .await?
        .ok_or(StoreError::NotFound)?;
    let events = events_in(&mut tx, match_id).await?;
    let view = view_of(&m, &events).map_err(corrupt)?;
    // The results projection follows the log in the same transaction (rejected or conflicting
    // commands return above and write nothing).
    results::sync_in(&mut tx, &m, &view.score, now).await?;
    let withdrawn = crate::competitions::after_result_in(&mut tx, &m, now).await?;
    let outcome = CommandOutcome::Applied(view);
    save(&mut tx, match_id, client_id, &outcome).await?;
    tx.commit().await?;
    Ok(Executed { outcome, withdrawn })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    const REVISION: i64 = 3;

    fn event(seq: i64, state: EventState) -> StoredEvent {
        StoredEvent {
            seq,
            event: Event::TimeUp,
            client_id: format!("c{seq}"),
            state,
            created_at: 0,
        }
    }

    /// Seqs 1..=5, with 2 undone and 4 replaced; head is 5.
    fn log() -> Vec<StoredEvent> {
        vec![
            event(1, EventState::Effective),
            event(2, EventState::Undone),
            event(3, EventState::Effective),
            event(4, EventState::Replaced),
            event(5, EventState::Effective),
        ]
    }

    #[test]
    fn replaced_by_follows_each_guard_rule() {
        let cases: Vec<(&str, Guard, Option<Vec<i64>>)> = vec![
            ("live accepts", Guard::Live, Some(vec![])),
            (
                "batch current revision accepts",
                Guard::Batch {
                    base_revision: REVISION,
                },
                Some(vec![]),
            ),
            (
                "batch stale revision refuses",
                Guard::Batch {
                    base_revision: REVISION - 1,
                },
                None,
            ),
            (
                "replace valid accepts, only effective seqs after base_seq",
                Guard::Replace {
                    base_revision: REVISION,
                    base_seq: 1,
                },
                Some(vec![3, 5]),
            ),
            (
                "replace at base_seq 0 takes every effective seq",
                Guard::Replace {
                    base_revision: REVISION,
                    base_seq: 0,
                },
                Some(vec![1, 3, 5]),
            ),
            (
                "replace at head accepts and replaces nothing",
                Guard::Replace {
                    base_revision: REVISION,
                    base_seq: 5,
                },
                Some(vec![]),
            ),
            (
                "replace stale revision refuses",
                Guard::Replace {
                    base_revision: REVISION + 1,
                    base_seq: 1,
                },
                None,
            ),
            (
                "replace negative base_seq refuses",
                Guard::Replace {
                    base_revision: REVISION,
                    base_seq: -1,
                },
                None,
            ),
            (
                "replace base_seq past head refuses",
                Guard::Replace {
                    base_revision: REVISION,
                    base_seq: 6,
                },
                None,
            ),
            (
                "final current revision accepts, every effective seq",
                Guard::Final {
                    base_revision: Some(REVISION),
                },
                Some(vec![1, 3, 5]),
            ),
            (
                "final without a revision accepts, every effective seq",
                Guard::Final {
                    base_revision: None,
                },
                Some(vec![1, 3, 5]),
            ),
            (
                "final stale revision refuses",
                Guard::Final {
                    base_revision: Some(REVISION - 1),
                },
                None,
            ),
        ];
        let events = log();
        for (name, guard, expected) in cases {
            assert_eq!(
                replaced_by(&guard, REVISION, &events, 5),
                expected,
                "{name}"
            );
        }
    }
}
