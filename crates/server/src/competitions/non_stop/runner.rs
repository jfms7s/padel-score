//! The non-stop clock's background task. [`run_clock`] clears the practice points at a slot's go
//! ([`fire_due`] step 1), and at its end it sends `Command::TimeUp` to every unfinished match of
//! the slot through the ordinary command path, as the server's own command (`call_time_up`,
//! exempt from the event-row cap) (step 2).

use std::time::Duration;

use sqlx::SqliteConnection;

use crate::AppState;
use crate::competitions::non_stop::clock::{
    any_running_non_stop_in, clear_time_up_in, due_go_in, due_slots_in, mark_done_in,
    next_deadline_in, pending_time_up_in, went_in,
};
use crate::hub::Changes;
use crate::matches::commands::{
    CommandOutcome, MatchView, call_time_up, time_up_client_id, view_of,
};
use crate::matches::results;
use crate::matches::store::{
    EventState, Store, StoreError, StoredMatch, Tx, events_in, mark, match_by_id_in, touch,
};

/// While a non-stop event is running, the runner re-checks at least this often (a match of a
/// done slot that lost its time-up gets it again within this).
pub const RECHECK: Duration = Duration::from_secs(1);

/// The shortest sleep between passes, so a deadline a few ms ahead is not polled in a burst.
const MIN_SLEEP: Duration = Duration::from_millis(20);

/// The owner of an event, for the list-stream notification.
async fn owner_of_event_in(
    conn: &mut SqliteConnection,
    event_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT owner_user_id FROM competitions WHERE id = ?")
            .bind(event_id)
            .fetch_optional(conn)
            .await?,
    )
}

/// Clear one match's practice points inside the go's transaction: every effective event is
/// marked replaced, the revision bumped and the result projection synced. `Ok(None)` when its
/// view cannot be built (logged; the match is left as the transaction has it).
async fn clear_match_in(
    tx: &mut Tx<'_>,
    match_id: &str,
    now_secs: i64,
) -> Result<Option<MatchView>, StoreError> {
    let events = events_in(tx, match_id).await?;
    let effective: Vec<i64> = events
        .iter()
        .filter(|e| e.state == EventState::Effective)
        .map(|e| e.seq)
        .collect();
    mark(tx, match_id, &effective, EventState::Replaced).await?;
    touch(tx, match_id, now_secs).await?;
    let Some(m) = match_by_id_in(tx, match_id).await? else {
        tracing::error!(match_id, "non-stop match lost at the go");
        return Ok(None);
    };
    let events = events_in(tx, match_id).await?;
    let view = match view_of(&m, &events) {
        Ok(view) => view,
        Err(error) => {
            tracing::error!(match_id, %error, "cannot build the match view at the go");
            return Ok(None);
        }
    };
    results::sync_in(tx, &m, &view.score, now_secs).await?;
    Ok(Some(view))
}

/// `SELECT 1` when the slot of a running event meets `$predicate` (SQL over `s`, the slot, with
/// one `?` for `now_ms`); binds are `event_id`, `slot`, `now_ms`.
macro_rules! slot_due_sql {
    ($predicate:literal) => {
        concat!(
            "SELECT 1 FROM non_stop_slots s JOIN competitions c ON c.id = s.event_id \
             WHERE s.event_id = ? AND s.slot = ? AND c.status = 'running' AND ",
            $predicate
        )
    };
}

/// Whether `sql` (from [`slot_due_sql!`]) still finds the slot, read under the write lock.
async fn slot_still_due(
    tx: &mut Tx<'_>,
    sql: &'static str,
    event_id: &str,
    slot: u32,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let due: Option<i64> = sqlx::query_scalar(sql)
        .bind(event_id)
        .bind(slot)
        .bind(now_ms)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(due.is_some())
}

/// Clear every match of the slot that has no result yet (see [`clear_match_in`]); the views of
/// the ones that could be cleared.
async fn clear_slot_in(
    tx: &mut Tx<'_>,
    event_id: &str,
    slot: u32,
    now_secs: i64,
) -> Result<Vec<MatchView>, StoreError> {
    let matches: Vec<String> = sqlx::query_scalar(
        "SELECT n.match_id FROM non_stop_matches n WHERE n.event_id = ? AND n.slot = ? \
         AND NOT EXISTS (SELECT 1 FROM match_results r WHERE r.match_id = n.match_id) \
         ORDER BY n.match_id",
    )
    .bind(event_id)
    .bind(slot)
    .fetch_all(&mut **tx)
    .await?;
    let mut views = Vec::new();
    for match_id in &matches {
        if let Some(view) = clear_match_in(tx, match_id, now_secs).await? {
            views.push(view);
        }
    }
    Ok(views)
}

/// The go of one slot, in one transaction: clear every match of it without a result, then
/// [`went_in`]. Returns the fresh views and the event's owner, or `None` (nothing written) when
/// the slot is no longer due to go as of `now_ms` (a Pause or a finish committed since the slot
/// was found due): the predicate of `due_go_in` is re-checked under the write lock.
pub async fn go_slot(
    store: &Store,
    event_id: &str,
    slot: u32,
    now_ms: i64,
    now_secs: i64,
) -> Result<Option<(Vec<MatchView>, Option<String>)>, StoreError> {
    let mut tx = store.begin().await?;
    let due = slot_still_due(
        &mut tx,
        slot_due_sql!(
            "s.started_at_ms IS NULL \
             AND ((s.state = 'running' AND s.starts_at_ms <= ?) OR s.state = 'done')"
        ),
        event_id,
        slot,
        now_ms,
    )
    .await?;
    if !due {
        // Dropping `tx` rolls it back.
        return Ok(None);
    }
    let owner = owner_of_event_in(&mut tx, event_id).await?;
    let views = clear_slot_in(&mut tx, event_id, slot, now_secs).await?;
    went_in(&mut tx, event_id, slot, now_ms).await?;
    tx.commit().await?;
    Ok(Some((views, owner)))
}

/// The [`Changes`] for "this non-stop event changed": its streams, and its owner's list.
fn event_changed(event_id: &str, owner: Option<&str>) -> Changes {
    let changes = Changes::new().event(event_id);
    match owner {
        Some(owner) => changes.user(owner),
        None => changes,
    }
}

/// Step 1: the go of every due slot.
async fn fire_goes(state: &AppState, now_ms: i64, now_secs: i64) {
    let due = match acquire(&state.store).await {
        Ok(mut conn) => due_go_in(&mut conn, now_ms).await,
        Err(e) => Err(e),
    };
    let due = match due {
        Ok(due) => due,
        Err(error) => {
            tracing::error!(%error, "cannot read the non-stop slots due to go");
            return;
        }
    };
    for (event_id, slot) in due {
        match go_slot(&state.store, &event_id, slot, now_ms, now_secs).await {
            Ok(None) => {}
            Ok(Some((views, owner))) => {
                let changes = views.into_iter().fold(Changes::new(), Changes::view);
                state
                    .hub
                    .apply(changes.merge(event_changed(&event_id, owner.as_deref())));
            }
            Err(error) => {
                tracing::error!(event_id, slot, %error, "non-stop go failed");
            }
        }
    }
}

/// Step 2a: every running slot whose time is up is marked done, its matches flagged.
async fn close_due_slots(state: &AppState, now_ms: i64) {
    let due = match acquire(&state.store).await {
        Ok(mut conn) => due_slots_in(&mut conn, now_ms).await,
        Err(e) => Err(e),
    };
    let due = match due {
        Ok(due) => due,
        Err(error) => {
            tracing::error!(%error, "cannot read the non-stop slots due to end");
            return;
        }
    };
    for (event_id, slot) in due {
        match end_slot(&state.store, &event_id, slot, now_ms).await {
            Ok(true) => state.hub.apply(Changes::new().event(&event_id)),
            Ok(false) => {}
            Err(error) => tracing::error!(event_id, slot, %error, "cannot end the non-stop slot"),
        }
    }
}

/// The end of one slot whose time is up, in one transaction: [`mark_done_in`]. Returns whether
/// it ended; `false` (nothing written) when the slot is no longer due to end as of `now_ms` (a
/// Pause, an End or a finish committed since it was found due): the predicate of
/// `due_slots_in` is re-checked under the write lock, as [`go_slot`] does for the go.
pub async fn end_slot(
    store: &Store,
    event_id: &str,
    slot: u32,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let mut tx = store.begin().await?;
    let due = slot_still_due(
        &mut tx,
        slot_due_sql!("s.state = 'running' AND s.ends_at_ms <= ?"),
        event_id,
        slot,
        now_ms,
    )
    .await?;
    if !due {
        // Dropping `tx` rolls it back.
        return Ok(false);
    }
    mark_done_in(&mut tx, event_id, slot, now_ms).await?;
    tx.commit().await?;
    Ok(true)
}

/// A flagged match that still needs its time-up: the match and its log head. `None` when it is
/// gone, finished, or already has its time-up (its flag just needs clearing).
async fn check_in(
    conn: &mut SqliteConnection,
    match_id: &str,
) -> Result<Option<(StoredMatch, i64)>, StoreError> {
    let Some(m) = match_by_id_in(conn, match_id).await? else {
        return Ok(None);
    };
    let finished: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM match_results WHERE match_id = ? LIMIT 1")
            .bind(match_id)
            .fetch_optional(&mut *conn)
            .await?;
    if finished.is_some() {
        return Ok(None);
    }
    let events = events_in(conn, match_id).await?;
    let view = view_of(&m, &events)
        .map_err(|e| StoreError::Corrupt(format!("stored effective events do not replay: {e}")))?;
    let has_time_up = view
        .events
        .iter()
        .any(|e| e.event == padel_scoring::Event::TimeUp);
    if view.score.time_up || has_time_up {
        return Ok(None);
    }
    Ok(Some((m, view.head_seq)))
}

/// Clear the match's flag if, under the write lock, it needs nothing more (finished, or its
/// time-up effective). Writers are serialized, so a scorer's undo of the time-up cannot land
/// between the check and the clear: it either came before (the flag stays) or re-flags after.
async fn settle(store: &Store, match_id: &str) -> Result<(), StoreError> {
    let mut tx = store.begin().await?;
    if check_in(&mut tx, match_id).await?.is_none() {
        clear_time_up_in(&mut tx, match_id).await?;
        tx.commit().await?;
    }
    Ok(())
}

/// Clear the flag whatever the log says: the time-up is refused for good (`Rejected` is saved
/// under its client id and would only replay; `Invalid` never changes).
async fn clear_for_good(store: &Store, match_id: &str) -> Result<(), StoreError> {
    let mut conn = acquire(store).await?;
    clear_time_up_in(&mut conn, match_id).await
}

/// What the runner does next with a flagged match, once its time-up has been asked for.
enum TimeUpStep {
    /// Applied: publish the view, then settle.
    Applied(Box<MatchView>),
    /// Already answered at this log head: settle (the flag stays if the log still lacks it).
    Settle,
    /// Refused for good: clear the flag.
    ClearForGood,
    /// Not applied; the flag stays for the next pass.
    Retry,
}

/// Log the outcome of a time-up request and say what to do about it.
fn time_up_step(match_id: &str, outcome: CommandOutcome) -> TimeUpStep {
    match outcome {
        CommandOutcome::Applied(view) => TimeUpStep::Applied(Box::new(view)),
        CommandOutcome::Replayed { status, .. } => {
            tracing::info!(match_id, status, "time-up already sent at this log head");
            TimeUpStep::Settle
        }
        CommandOutcome::Rejected { kind, index } => {
            tracing::warn!(match_id, ?kind, index, "time-up refused by the engine");
            TimeUpStep::ClearForGood
        }
        CommandOutcome::Invalid(message) => {
            tracing::error!(
                match_id,
                outcome = "invalid",
                message,
                "time-up request invalid"
            );
            TimeUpStep::ClearForGood
        }
        CommandOutcome::Conflict(view) => {
            tracing::warn!(
                match_id,
                outcome = "conflict",
                revision = view.revision,
                "time-up not applied; retried on the next pass"
            );
            TimeUpStep::Retry
        }
        CommandOutcome::Locked(view) => {
            tracing::warn!(
                match_id,
                outcome = "locked",
                revision = view.revision,
                "time-up not applied; retried on the next pass"
            );
            TimeUpStep::Retry
        }
    }
}

/// Tell the match's streams about its applied time-up, and its event's and owner's too when
/// it belongs to a non-stop event.
async fn publish_time_up(
    state: &AppState,
    m: &StoredMatch,
    view: MatchView,
) -> Result<(), StoreError> {
    state.hub.apply(Changes::new().view(view));
    let event_id: Option<String> =
        sqlx::query_scalar("SELECT event_id FROM non_stop_matches WHERE match_id = ?")
            .bind(&m.id)
            .fetch_optional(state.store.pool())
            .await?;
    if let Some(event_id) = event_id {
        state
            .hub
            .apply(event_changed(&event_id, m.owner_user_id.as_deref()));
    }
    Ok(())
}

/// The match and its log head when it still needs a time-up (see [`check_in`]).
async fn unsettled(
    state: &AppState,
    match_id: &str,
) -> Result<Option<(StoredMatch, i64)>, StoreError> {
    let mut conn = acquire(&state.store).await?;
    check_in(&mut conn, match_id).await
}

/// What the runner does once the time-up request of `m` has an answer. Returns whether a
/// `TimeUp` was applied.
async fn follow_up(
    state: &AppState,
    m: &StoredMatch,
    step: TimeUpStep,
) -> Result<bool, StoreError> {
    match step {
        TimeUpStep::Applied(view) => {
            publish_time_up(state, m, *view).await?;
            settle(&state.store, &m.id).await?;
            Ok(true)
        }
        TimeUpStep::Settle => {
            settle(&state.store, &m.id).await?;
            Ok(false)
        }
        TimeUpStep::ClearForGood => {
            clear_for_good(&state.store, &m.id).await?;
            Ok(false)
        }
        TimeUpStep::Retry => Ok(false),
    }
}

/// Call time on one flagged match. Returns whether a `TimeUp` was applied; an error leaves the
/// flag set for the next pass.
async fn time_up_match(
    state: &AppState,
    match_id: &str,
    now_secs: i64,
) -> Result<bool, StoreError> {
    let Some((m, head_seq)) = unsettled(state, match_id).await? else {
        settle(&state.store, match_id).await?;
        return Ok(false);
    };
    let client_id = time_up_client_id(match_id, head_seq);
    let outcome = call_time_up(&state.store, &m, &client_id, now_secs).await?;
    follow_up(state, &m, time_up_step(match_id, outcome)).await
}

/// Step 2b: every flagged match of a slot that has gone gets its time-up, unless it is
/// finished or already has one. Returns how many were applied.
async fn fire_time_ups(state: &AppState, now_secs: i64) -> usize {
    let pending = match acquire(&state.store).await {
        Ok(mut conn) => pending_time_up_in(&mut conn).await,
        Err(e) => Err(e),
    };
    let pending = match pending {
        Ok(pending) => pending,
        Err(error) => {
            tracing::error!(%error, "cannot read the matches pending time-up");
            return 0;
        }
    };
    let mut applied = 0;
    for match_id in pending {
        match time_up_match(state, &match_id, now_secs).await {
            Ok(true) => applied += 1,
            Ok(false) => {}
            Err(error) => tracing::error!(match_id, %error, "time-up failed"),
        }
    }
    applied
}

async fn acquire(store: &Store) -> Result<sqlx::pool::PoolConnection<sqlx::Sqlite>, StoreError> {
    Ok(store.pool().acquire().await?)
}

/// One runner pass as of `now_ms`: the go of every due slot (practice points cleared), then
/// time-up (due slots marked done, then every flagged match of a slot that has gone). Returns
/// how many time-ups it applied. Failures are logged; whatever they left undone is retried on
/// the next pass.
pub async fn fire_due(state: &AppState, now_ms: i64) -> usize {
    // One clock for the whole pass: the command path's seconds come from the same `now_ms`.
    let now_secs = now_ms.div_euclid(1000);
    fire_goes(state, now_ms, now_secs).await;
    close_due_slots(state, now_ms).await;
    fire_time_ups(state, now_secs).await
}

/// How long to wait for the next pass: until the next deadline, capped at [`RECHECK`] while a
/// non-stop event is running; `None` (wake only) when none is.
async fn next_wait(store: &Store, now_ms: i64) -> Result<Option<Duration>, StoreError> {
    let mut conn = acquire(store).await?;
    if !any_running_non_stop_in(&mut conn).await? {
        return Ok(None);
    }
    let wait = match next_deadline_in(&mut conn).await? {
        // Already past (a go or an end that keeps failing): retry at the re-check pace
        // instead of spinning.
        Some(at) if at <= now_ms => RECHECK,
        Some(at) => {
            let ms = u64::try_from(at.saturating_sub(now_ms)).unwrap_or(0);
            Duration::from_millis(ms).min(RECHECK)
        }
        None => RECHECK,
    };
    Ok(Some(wait.max(MIN_SLEEP)))
}

/// The clock runner: a pass at once, then one at every deadline, every [`RECHECK`] while a
/// non-stop event is running, and on every `clock_wake`, until shutdown.
pub async fn run_clock(state: AppState) {
    loop {
        let now = crate::clock::now_ms();
        let applied = fire_due(&state, now).await;
        if applied > 0 {
            tracing::info!(applied, "non-stop time called");
        }
        let wait = match next_wait(&state.store, crate::clock::now_ms()).await {
            Ok(wait) => wait,
            Err(error) => {
                tracing::error!(%error, "cannot read the next non-stop deadline");
                Some(RECHECK)
            }
        };
        let sleep = async {
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            () = state.clock_wake.notified() => {}
            () = sleep => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::matches::store::Teams;
    use padel_scoring::{DeuceRule, ErrorKind, Format, Player, Start, Team};

    fn view(revision: i64) -> MatchView {
        let m = StoredMatch {
            id: "m1".into(),
            scorer_token: String::new(),
            spectator_token: String::new(),
            format: Format::Timed {
                deuce: DeuceRule::GoldenPoint,
                draws_allowed: false,
            },
            start: Start {
                first_server: Player {
                    team: Team::A,
                    index: 0,
                },
                other_first_server: 0,
            },
            teams: Teams {
                a: ["A1".into(), "A2".into()],
                b: ["B1".into(), "B2".into()],
            },
            revision,
            owner_user_id: None,
            created_at: 0,
            last_activity_at: 0,
            result_locked_at: None,
        };
        view_of(&m, &[]).unwrap()
    }

    #[test]
    fn an_applied_time_up_is_published() {
        let step = time_up_step("m1", CommandOutcome::Applied(view(4)));
        assert!(matches!(step, TimeUpStep::Applied(v) if v.revision == 4));
    }

    #[test]
    fn a_saved_answer_only_settles() {
        let outcome = CommandOutcome::Replayed {
            status: 200,
            body: String::new(),
        };
        assert!(matches!(time_up_step("m1", outcome), TimeUpStep::Settle));
    }

    #[test]
    fn a_refusal_clears_the_flag_for_good() {
        let rejected = CommandOutcome::Rejected {
            kind: ErrorKind::MatchOver,
            index: 0,
        };
        assert!(matches!(
            time_up_step("m1", rejected),
            TimeUpStep::ClearForGood
        ));
        let invalid = CommandOutcome::Invalid("no commands");
        assert!(matches!(
            time_up_step("m1", invalid),
            TimeUpStep::ClearForGood
        ));
    }

    #[test]
    fn a_conflict_or_a_lock_is_retried_on_the_next_pass() {
        let conflict = CommandOutcome::Conflict(view(1));
        assert!(matches!(time_up_step("m1", conflict), TimeUpStep::Retry));
        let locked = CommandOutcome::Locked(view(1));
        assert!(matches!(time_up_step("m1", locked), TimeUpStep::Retry));
    }
}
