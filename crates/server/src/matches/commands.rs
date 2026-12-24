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

/// The prefix of the non-stop clock runner's own `client_id`s ([`time_up_client_id`]). The
/// runner reads `Replayed` under its id as "time already called at this head", so a client
/// request may never use the prefix: a scorer who saved a row under the runner's next id would
/// stop the runner calling time on that match. Only [`call_time_up`] may send it.
pub const TIME_UP_CLIENT_ID_PREFIX: &str = "time_up:";

/// The `client_id` the non-stop runner calls time under, for a match at `head_seq`.
pub fn time_up_client_id(match_id: &str, head_seq: i64) -> String {
    format!("{TIME_UP_CLIENT_ID_PREFIX}{match_id}:{head_seq}")
}

/// The most event rows one match may hold, in any state: every command replays the whole log.
/// An undo adds no row, so a match at the cap can still take its last point back.
///
/// The owner's typed final (bounded by [`MAX_COMMANDS`]) and the clock runner's time-up
/// ([`call_time_up`]) are exempt, so they can end a match at the cap. A scorer's own end of an
/// unlimited match is capped like any other scorer command.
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
        match self {
            CommandOutcome::Applied(view) => reply(200, view),
            CommandOutcome::Conflict(view) => reply(409, &ErrorBody::Conflict { view }),
            CommandOutcome::Locked(view) => reply(409, &ErrorBody::Locked { view }),
            CommandOutcome::Rejected { kind, index } => reply(
                422,
                &ErrorBody::Rejected {
                    kind: *kind,
                    index: *index,
                },
            ),
            CommandOutcome::Invalid(message) => reply(400, &ErrorBody::Invalid { message }),
            CommandOutcome::Replayed { status, body } => Ok((*status, body.clone())),
        }
    }
}

fn reply<T: Serialize>(status: u16, body: &T) -> Result<(u16, String), serde_json::Error> {
    Ok((status, serde_json::to_string(body)?))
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
    check_can_start(&mut tx, &m, authority).await?;
    start.validate()?;
    set_start_in(&mut tx, &m.id, &start).await?;
    touch(&mut tx, &m.id, now).await?;
    let (_, view) = reload(&mut tx, &m.id).await?;
    tx.commit().await?;
    Ok(view)
}

/// The scorer token cannot change a locked match, and nobody changes who serves once a row exists.
async fn check_can_start(
    tx: &mut Tx<'_>,
    m: &StoredMatch,
    authority: Authority,
) -> Result<(), StoreError> {
    if authority == Authority::Scorer && m.result_locked_at.is_some() {
        return Err(StoreError::Conflict("locked"));
    }
    if head_seq_in(tx, &m.id).await? > 0 {
        return Err(StoreError::Conflict("already_started"));
    }
    Ok(())
}

/// Re-read the match and its log in `tx` and view them.
async fn reload(tx: &mut Tx<'_>, match_id: &str) -> Result<(StoredMatch, MatchView), StoreError> {
    let m = match_by_id_in(tx, match_id)
        .await?
        .ok_or(StoreError::NotFound)?;
    let events = events_in(tx, match_id).await?;
    let view = view_of(&m, &events).map_err(corrupt)?;
    Ok((m, view))
}

/// Delete a match started by mistake, with everything scored on it. Only an unfinished match
/// that is not an event's can go: 409 `finished` keeps a real result (it is in the history),
/// 409 `event_match` leaves an event's matches to its coordinator.
pub async fn delete_unfinished(store: &Store, m: &StoredMatch) -> Result<(), StoreError> {
    let mut tx = store.begin().await?;
    let m = match_by_id_in(&mut tx, &m.id)
        .await?
        .ok_or(StoreError::NotFound)?;
    check_deletable(&mut tx, &m).await?;
    delete_match_in(&mut tx, &m.id).await?;
    tx.commit().await?;
    Ok(())
}

/// Not an event's match, and not finished.
async fn check_deletable(tx: &mut Tx<'_>, m: &StoredMatch) -> Result<(), StoreError> {
    if is_event_match_in(tx, &m.id).await? {
        return Err(StoreError::Conflict("event_match"));
    }
    let events = events_in(tx, &m.id).await?;
    let view = view_of(m, &events).map_err(corrupt)?;
    if matches!(view.score.status, Status::Finished { .. }) {
        return Err(StoreError::Conflict("finished"));
    }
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

fn invalid(client_id: &str, guard: &Guard, commands: &[Command]) -> Option<&'static str> {
    if client_id.trim().is_empty() {
        Some("client_id is required")
    } else if client_id.len() > MAX_CLIENT_ID_BYTES {
        Some("client_id is too long")
    } else if client_id.starts_with(TIME_UP_CLIENT_ID_PREFIX)
        && !matches!(guard, Guard::ServerTimeUp)
    {
        Some("client_id must not start with time_up:")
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

/// What a request amounts to once the stored match is read, before anything is written.
enum Verdict {
    /// Answer with this outcome and write nothing; it is not saved for the `client_id`.
    Refuse(CommandOutcome),
    /// The engine refused a command of this request: save the outcome for the `client_id`, and
    /// write nothing else.
    Reject(CommandOutcome),
    /// Mark `replaced` as replaced and write the plan.
    Write { plan: Plan, replaced: Vec<i64> },
}

/// Decide a request against the stored match and its log, in this order: the scorer lock, the
/// guard, the undos, the event cap, then a replay of the candidate log.
fn decide(
    m: &StoredMatch,
    events: &[StoredEvent],
    guard: &Guard,
    commands: &[Command],
    authority: Authority,
) -> Result<Verdict, StoreError> {
    let refuse = |view: Result<MatchView, ReplayError>,
                  outcome: fn(MatchView) -> CommandOutcome| {
        view.map(outcome).map(Verdict::Refuse).map_err(corrupt)
    };
    if authority == Authority::Scorer && m.result_locked_at.is_some() {
        return refuse(view_of(m, events), CommandOutcome::Locked);
    }
    let head_seq = head_seq_of(events);
    let Some(replaced) = replaced_by(guard, m.revision, events, head_seq) else {
        return refuse(view_of(m, events), CommandOutcome::Conflict);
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
        return refuse(view_of(m, events), CommandOutcome::Conflict);
    };
    // Counted on events read inside the write transaction, so two requests cannot both pass it.
    // The owner's final and the runner's time-up are exempt (see `MAX_EVENT_ROWS`).
    if is_capped(guard, authority) && events.len() + plan.appended.len() > MAX_EVENT_ROWS {
        return Ok(Verdict::Refuse(CommandOutcome::Invalid(
            "this match has too many events",
        )));
    }
    match engine_refusal(m, &plan)? {
        Some(outcome) => Ok(Verdict::Reject(outcome)),
        None => Ok(Verdict::Write { plan, replaced }),
    }
}

/// The owner's typed final locks the match.
fn locks_match(guard: &Guard, authority: Authority) -> bool {
    authority == Authority::Owner && matches!(guard, Guard::Final { .. })
}

/// Whether the request counts against [`MAX_EVENT_ROWS`]: all but the owner's final and the
/// runner's time-up.
fn is_capped(guard: &Guard, authority: Authority) -> bool {
    !locks_match(guard, authority) && !matches!(guard, Guard::ServerTimeUp)
}

/// Replay the candidate log. `Some(Rejected)` when the engine refuses a command of this request;
/// an error when it refuses anything else, since rules are validated when the match is created
/// and the stored events replayed cleanly before this request: the log is broken.
fn engine_refusal(m: &StoredMatch, plan: &Plan) -> Result<Option<CommandOutcome>, StoreError> {
    let played: Vec<Event> = plan.candidate.iter().map(|c| c.event).collect();
    let Err(e) = replay(&m.format, &m.start, &played) else {
        return Ok(None);
    };
    let origin = plan.candidate.get(e.index).and_then(|c| c.origin);
    match (e.kind, origin) {
        (ErrorKind::InvalidRules(_), _) | (_, None) => Err(corrupt(e)),
        (kind, Some(index)) => Ok(Some(CommandOutcome::Rejected { kind, index })),
    }
}

/// Write the plan to the log, bump the revision and, for the owner's final, lock the match.
async fn write_log(
    tx: &mut Tx<'_>,
    match_id: &str,
    client_id: &str,
    plan: &Plan,
    replaced: &[i64],
    locks: bool,
    now: i64,
) -> Result<(), StoreError> {
    mark(tx, match_id, replaced, EventState::Replaced).await?;
    for (seq, event) in &plan.appended {
        append(tx, match_id, *seq, *event, client_id, now).await?;
    }
    // An undo may target a row appended just above, so mark after appending.
    mark(tx, match_id, &plan.undone, EventState::Undone).await?;
    touch(tx, match_id, now).await?;
    if locks {
        lock_result(tx, match_id, now).await?;
    }
    Ok(())
}

/// Write an accepted plan, and the results projection that follows the log, in `tx`. Returns the
/// applied outcome and the matches the new result withdrew.
async fn write_plan(
    tx: &mut Tx<'_>,
    match_id: &str,
    client_id: &str,
    plan: &Plan,
    replaced: &[i64],
    locks: bool,
    now: i64,
) -> Result<Executed, StoreError> {
    write_log(tx, match_id, client_id, plan, replaced, locks, now).await?;
    let (m, view) = reload(tx, match_id).await?;
    // The results projection follows the log in the same transaction.
    results::sync_in(tx, &m, &view.score, now).await?;
    let withdrawn = crate::competitions::after_result_in(tx, &m, now).await?;
    let outcome = CommandOutcome::Applied(view);
    save(tx, match_id, client_id, &outcome).await?;
    Ok(Executed { outcome, withdrawn })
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
    if let Some(message) = invalid(client_id, &guard, commands) {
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
    let verdict = decide(&m, &events, &guard, commands, authority)?;
    let locks = locks_match(&guard, authority);
    settle(tx, verdict, match_id, client_id, locks, now).await
}

/// Carry out the verdict: write nothing, save a rejection, or write the plan. Only the last two
/// commit; a refusal drops `tx` and so rolls back.
async fn settle(
    mut tx: Tx<'_>,
    verdict: Verdict,
    match_id: &str,
    client_id: &str,
    locks: bool,
    now: i64,
) -> Result<Executed, StoreError> {
    match verdict {
        Verdict::Refuse(outcome) => Ok(outcome.into()),
        Verdict::Reject(outcome) => {
            save(&mut tx, match_id, client_id, &outcome).await?;
            tx.commit().await?;
            Ok(outcome.into())
        }
        Verdict::Write { plan, replaced } => {
            let done =
                write_plan(&mut tx, match_id, client_id, &plan, &replaced, locks, now).await?;
            tx.commit().await?;
            Ok(done)
        }
    }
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
