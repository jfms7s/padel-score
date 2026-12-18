//! The match store: matches, the append-only event log, and stored command results.
//!
//! The store keeps events, never engine state. Undo, replace and discard mark rows; they never
//! delete them. Only deleting a whole match ([`delete_match_in`]) or the retention purge does.
//! The clock is never read here: callers pass `now` in unix seconds.
//!
//! Commands run inside a transaction from [`Store::begin`], which takes SQLite's write lock up
//! front so two commands on one match cannot interleave. Reads that belong to a command (the
//! `*_in` functions) must go through the same transaction.

use std::fmt;

use padel_scoring::{Event, Format, RulesError, Start};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, Row, SqliteConnection, SqlitePool};

use crate::players::{PlayerSlots, insert_match_players_in, resolve_slots_in};
use crate::tokens::new_token;

pub type Tx<'a> = sqlx::Transaction<'a, sqlx::Sqlite>;

pub(crate) const MAX_NAME_CHARS: usize = 40;
pub(crate) const MAX_PLACE_CHARS: usize = 80;

/// Short text: trimmed, and `error` if it is blank or over `max` chars (not bytes).
pub(crate) fn clean_text(raw: &str, max: usize, error: StoreError) -> Result<String, StoreError> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > max {
        return Err(error);
    }
    Ok(text.to_owned())
}

/// A place: trimmed, blank meaning none, at most [`MAX_PLACE_CHARS`] chars.
pub(crate) fn normalize_place(raw: Option<&str>) -> Result<Option<String>, StoreError> {
    let place = raw.map_or("", str::trim);
    if place.is_empty() {
        Ok(None)
    } else if place.chars().count() > MAX_PLACE_CHARS {
        Err(StoreError::InvalidField("place"))
    } else {
        Ok(Some(place.to_owned()))
    }
}

/// A present JSON key, `null` included, as `Some`; with `#[serde(default)]` an absent key is
/// `None`. So `Some(None)` is an explicit `null`.
pub(crate) fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// `SELECT <every matches column> FROM matches <rest>`, as a `&'static str`. Every query that
/// builds a [`StoredMatch`] goes through it, so a new column is added in one place.
macro_rules! select_matches {
    ($rest:literal) => {
        concat!(
            "SELECT id, scorer_token, spectator_token, format, start, teams, revision, \
             owner_user_id, created_at, last_activity_at, result_locked_at FROM matches ",
            $rest
        )
    };
}
pub(crate) use select_matches;

#[derive(Debug)]
pub enum StoreError {
    InvalidRules(RulesError),
    InvalidTeams,
    /// A player name that is blank or over 40 chars.
    InvalidPlayerName,
    /// The players picked for a match are not usable; the text is safe to show.
    InvalidPlayers(&'static str),
    NotFound,
    /// The write would break a uniqueness or state rule, e.g. a taken email or a used invite.
    /// The code is a snake_case error name, served as a 409.
    Conflict(&'static str),
    /// A request field that fails its policy (a blank name, a format of the wrong kind); the
    /// name is served as `422 validation` with that field.
    InvalidField(&'static str),
    /// A typed final score the engine refuses.
    InvalidScore(padel_scoring::InvalidScore),
    /// The stored log contradicts itself, e.g. the engine rejects an event already stored as
    /// effective. Never expected; the request is refused rather than shown a wrong score.
    Corrupt(String),
    Db(sqlx::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::InvalidRules(e) => write!(f, "invalid rules: {e}"),
            StoreError::InvalidTeams => write!(f, "invalid team names"),
            StoreError::InvalidPlayerName => write!(f, "invalid player name"),
            StoreError::InvalidPlayers(msg) => write!(f, "invalid players: {msg}"),
            StoreError::NotFound => write!(f, "not found"),
            StoreError::Conflict(code) => write!(f, "conflict: {code}"),
            StoreError::InvalidField(field) => write!(f, "invalid field: {field}"),
            StoreError::InvalidScore(e) => write!(f, "invalid score: {e}"),
            StoreError::Corrupt(msg) => write!(f, "corrupt match log: {msg}"),
            StoreError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<sqlx::Error> for StoreError {
    fn from(e: sqlx::Error) -> Self {
        StoreError::Db(e)
    }
}

impl From<RulesError> for StoreError {
    fn from(e: RulesError) -> Self {
        StoreError::InvalidRules(e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Teams {
    pub a: [String; 2],
    pub b: [String; 2],
}

impl Teams {
    /// Trim every name; a blank one becomes "Player 1" / "Player 2" by its position in the team.
    /// A name over 40 chars (not bytes) is refused.
    pub fn normalized(&self) -> Result<Teams, StoreError> {
        fn side(names: &[String; 2]) -> Result<[String; 2], StoreError> {
            let one = |name: &str, fallback: &str| {
                let name = name.trim();
                if name.is_empty() {
                    Ok(fallback.to_owned())
                } else if name.chars().count() > MAX_NAME_CHARS {
                    Err(StoreError::InvalidTeams)
                } else {
                    Ok(name.to_owned())
                }
            };
            let [first, second] = names;
            Ok([one(first, "Player 1")?, one(second, "Player 2")?])
        }
        Ok(Teams {
            a: side(&self.a)?,
            b: side(&self.b)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMatch {
    pub format: Format,
    pub start: Start,
    pub teams: Teams,
    /// The signed-in creator, or `None` for an anonymous quick match.
    pub owner_user_id: Option<String>,
    /// Slots filled from the owner's player list; default is all free text.
    pub players: PlayerSlots,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMatch {
    pub id: String,
    pub scorer_token: String,
    pub spectator_token: String,
    pub format: Format,
    pub start: Start,
    pub teams: Teams,
    pub revision: i64,
    pub owner_user_id: Option<String>,
    pub created_at: i64,
    pub last_activity_at: i64,
    /// Set when the coordinator typed the result; scorer-token writes are then refused.
    pub result_locked_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventState {
    Effective,
    Undone,
    Discarded,
    Replaced,
}

impl EventState {
    pub fn as_str(self) -> &'static str {
        match self {
            EventState::Effective => "effective",
            EventState::Undone => "undone",
            EventState::Discarded => "discarded",
            EventState::Replaced => "replaced",
        }
    }

    fn parse(s: &str) -> Result<EventState, sqlx::Error> {
        match s {
            "effective" => Ok(EventState::Effective),
            "undone" => Ok(EventState::Undone),
            "discarded" => Ok(EventState::Discarded),
            "replaced" => Ok(EventState::Replaced),
            other => Err(decode_error(format!("unknown event state {other:?}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEvent {
    pub seq: i64,
    pub event: Event,
    pub client_id: String,
    pub state: EventState,
    /// When the row was written, Unix seconds.
    pub created_at: i64,
}

/// A command's stored outcome, replayed verbatim when its `client_id` is resent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredResult {
    pub status: u16,
    pub body: String,
}

fn decode_error(msg: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> sqlx::Error {
    sqlx::Error::Decode(msg.into())
}

fn json_error(e: serde_json::Error) -> sqlx::Error {
    sqlx::Error::Decode(Box::new(e))
}

pub(crate) fn encode<T: Serialize>(value: &T) -> Result<String, sqlx::Error> {
    serde_json::to_string(value).map_err(json_error)
}

pub(crate) fn decode<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T, sqlx::Error> {
    serde_json::from_str(text).map_err(json_error)
}

/// The columns of `select_matches!`, with the JSON ones still text.
#[derive(FromRow)]
struct MatchRow {
    id: String,
    scorer_token: String,
    spectator_token: String,
    format: String,
    start: String,
    teams: String,
    revision: i64,
    owner_user_id: Option<String>,
    created_at: i64,
    last_activity_at: i64,
    result_locked_at: Option<i64>,
}

impl MatchRow {
    fn into_match(self) -> Result<StoredMatch, sqlx::Error> {
        Ok(StoredMatch {
            id: self.id,
            scorer_token: self.scorer_token,
            spectator_token: self.spectator_token,
            format: decode(&self.format)?,
            start: decode(&self.start)?,
            teams: decode(&self.teams)?,
            revision: self.revision,
            owner_user_id: self.owner_user_id,
            created_at: self.created_at,
            last_activity_at: self.last_activity_at,
            result_locked_at: self.result_locked_at,
        })
    }
}

pub(crate) fn match_from_row(row: &SqliteRow) -> Result<StoredMatch, sqlx::Error> {
    MatchRow::from_row(row)?.into_match()
}

fn event_from_row(row: &SqliteRow) -> Result<StoredEvent, sqlx::Error> {
    Ok(StoredEvent {
        seq: row.try_get("seq")?,
        event: decode(row.try_get::<&str, _>("event")?)?,
        client_id: row.try_get("client_id")?,
        state: EventState::parse(row.try_get::<&str, _>("state")?)?,
        created_at: row.try_get("created_at")?,
    })
}

// Reads that also run inside a command's transaction. A `&mut Tx` coerces to the connection.

pub async fn match_by_scorer_token_in(
    conn: &mut SqliteConnection,
    token: &str,
) -> Result<Option<StoredMatch>, StoreError> {
    let row = sqlx::query(select_matches!("WHERE scorer_token = ?"))
        .bind(token)
        .fetch_optional(conn)
        .await?;
    Ok(row.as_ref().map(match_from_row).transpose()?)
}

pub async fn match_by_id_in(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<StoredMatch>, StoreError> {
    let row = sqlx::query(select_matches!("WHERE id = ?"))
        .bind(id)
        .fetch_optional(conn)
        .await?;
    Ok(row.as_ref().map(match_from_row).transpose()?)
}

/// Every event of the match in seq order, whatever its state.
pub async fn events_in(
    conn: &mut SqliteConnection,
    match_id: &str,
) -> Result<Vec<StoredEvent>, StoreError> {
    let rows = sqlx::query(
        "SELECT seq, event, client_id, state, created_at FROM events WHERE match_id = ? ORDER BY seq",
    )
    .bind(match_id)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .iter()
        .map(event_from_row)
        .collect::<Result<Vec<_>, _>>()?)
}

/// The highest seq in the log (any state), or 0 for an empty log.
pub async fn head_seq_in(conn: &mut SqliteConnection, match_id: &str) -> Result<i64, StoreError> {
    let head: Option<i64> = sqlx::query_scalar("SELECT MAX(seq) FROM events WHERE match_id = ?")
        .bind(match_id)
        .fetch_one(conn)
        .await?;
    Ok(head.unwrap_or(0))
}

pub async fn find_result_in(
    conn: &mut SqliteConnection,
    match_id: &str,
    client_id: &str,
) -> Result<Option<StoredResult>, StoreError> {
    let row = sqlx::query(
        "SELECT status, body FROM command_results WHERE match_id = ? AND client_id = ?",
    )
    .bind(match_id)
    .bind(client_id)
    .fetch_optional(conn)
    .await?;
    row.map(|r| -> Result<StoredResult, sqlx::Error> {
        let status: i64 = r.try_get("status")?;
        Ok(StoredResult {
            status: u16::try_from(status).map_err(|e| decode_error(e.to_string()))?,
            body: r.try_get("body")?,
        })
    })
    .transpose()
    .map_err(StoreError::from)
}

// Writes. They only run inside a transaction.

pub async fn append(
    tx: &mut Tx<'_>,
    match_id: &str,
    seq: i64,
    event: Event,
    client_id: &str,
    now: i64,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO events (match_id, seq, event, client_id, state, created_at) \
         VALUES (?, ?, ?, ?, 'effective', ?)",
    )
    .bind(match_id)
    .bind(seq)
    .bind(encode(&event)?)
    .bind(client_id)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Set the state of the given events. The rows stay.
pub async fn mark(
    tx: &mut Tx<'_>,
    match_id: &str,
    seqs: &[i64],
    state: EventState,
) -> Result<(), StoreError> {
    for seq in seqs {
        let done = sqlx::query("UPDATE events SET state = ? WHERE match_id = ? AND seq = ?")
            .bind(state.as_str())
            .bind(match_id)
            .bind(seq)
            .execute(&mut **tx)
            .await?;
        if done.rows_affected() != 1 {
            return Err(StoreError::NotFound);
        }
    }
    Ok(())
}

/// Record that a command was applied: bump the revision and the last activity.
pub async fn touch(tx: &mut Tx<'_>, match_id: &str, now: i64) -> Result<(), StoreError> {
    let done = sqlx::query(
        "UPDATE matches SET revision = revision + 1, last_activity_at = ? WHERE id = ?",
    )
    .bind(now)
    .bind(match_id)
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() != 1 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

/// Lock the match's result against the scorer token: the coordinator typed it.
pub async fn lock_result(tx: &mut Tx<'_>, match_id: &str, now: i64) -> Result<(), StoreError> {
    let done = sqlx::query("UPDATE matches SET result_locked_at = ? WHERE id = ?")
        .bind(now)
        .bind(match_id)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() != 1 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

/// Whether the match belongs to an event (the coordinator's, not the scorer's to delete).
pub async fn is_event_match_in(tx: &mut Tx<'_>, match_id: &str) -> Result<bool, StoreError> {
    let found: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM competition_matches WHERE match_id = ?")
            .bind(match_id)
            .fetch_optional(&mut **tx)
            .await?;
    Ok(found.is_some())
}

/// Delete the match. Its events, stored command results, players and result row go with it
/// (`ON DELETE CASCADE`).
pub async fn delete_match_in(tx: &mut Tx<'_>, match_id: &str) -> Result<(), StoreError> {
    let done = sqlx::query("DELETE FROM matches WHERE id = ?")
        .bind(match_id)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() != 1 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

/// Replace the match's `start`. The caller checks that the log is empty.
pub async fn set_start_in(
    tx: &mut Tx<'_>,
    match_id: &str,
    start: &Start,
) -> Result<(), StoreError> {
    let done = sqlx::query("UPDATE matches SET start = ? WHERE id = ?")
        .bind(encode(start)?)
        .bind(match_id)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() != 1 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

pub async fn save_result(
    tx: &mut Tx<'_>,
    match_id: &str,
    client_id: &str,
    status: u16,
    body: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO command_results (match_id, client_id, status, body) VALUES (?, ?, ?, ?)",
    )
    .bind(match_id)
    .bind(client_id)
    .bind(i64::from(status))
    .bind(body)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Create a match inside the caller's transaction: validate the rules, resolve the picked
/// players into names, and insert the match and its `match_players` rows.
pub async fn create_match_in(
    tx: &mut Tx<'_>,
    new: NewMatch,
    now: i64,
) -> Result<StoredMatch, StoreError> {
    new.format.validate()?;
    new.start.validate()?;
    let mut teams = new.teams.normalized()?;
    let picked =
        resolve_slots_in(tx, new.owner_user_id.as_deref(), &new.players, &mut teams).await?;
    let teams = teams.normalized()?;
    let stored = StoredMatch {
        id: uuid::Uuid::new_v4().to_string(),
        scorer_token: new_token(),
        spectator_token: new_token(),
        format: new.format,
        start: new.start,
        teams,
        revision: 0,
        owner_user_id: new.owner_user_id,
        created_at: now,
        last_activity_at: now,
        result_locked_at: None,
    };
    insert_match_row(tx, &stored).await?;
    let rows: Vec<_> = picked
        .iter()
        .map(|(team, position, id)| (*team, *position, id.as_str()))
        .collect();
    insert_match_players_in(tx, &stored.id, &rows).await?;
    Ok(stored)
}

async fn insert_match_row(tx: &mut Tx<'_>, stored: &StoredMatch) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO matches (id, scorer_token, spectator_token, format, start, teams, \
         revision, owner_user_id, created_at, last_activity_at) \
         VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?, ?)",
    )
    .bind(&stored.id)
    .bind(&stored.scorer_token)
    .bind(&stored.spectator_token)
    .bind(encode(&stored.format)?)
    .bind(encode(&stored.start)?)
    .bind(encode(&stored.teams)?)
    .bind(&stored.owner_user_id)
    .bind(stored.created_at)
    .bind(stored.last_activity_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Give the match a fresh scorer token, so the old link no longer finds it. The spectator token
/// stays.
pub async fn rotate_scorer_token_in(tx: &mut Tx<'_>, match_id: &str) -> Result<(), StoreError> {
    let done = sqlx::query("UPDATE matches SET scorer_token = ? WHERE id = ?")
        .bind(new_token())
        .bind(match_id)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() != 1 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    pub fn new(pool: SqlitePool) -> Store {
        Store { pool }
    }

    pub(crate) fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Start a write transaction. It takes the write lock immediately (`BEGIN IMMEDIATE`), so a
    /// command can read the log and append to it without another writer slipping in between.
    pub async fn begin(&self) -> Result<Tx<'static>, StoreError> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    /// Delete anonymous matches (no owner) whose last activity is before `cutoff`, returning
    /// their ids. One statement, so a match touched concurrently is either kept or deleted whole.
    pub async fn purge_anonymous_idle_before(
        &self,
        cutoff: i64,
    ) -> Result<Vec<String>, StoreError> {
        let rows = sqlx::query(
            "DELETE FROM matches WHERE owner_user_id IS NULL AND last_activity_at < ? RETURNING id",
        )
        .bind(cutoff)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|row| row.try_get("id"))
            .collect::<Result<Vec<String>, sqlx::Error>>()?)
    }

    /// How many anonymous matches [`Store::purge_anonymous_idle_before`] would delete.
    pub async fn count_anonymous_idle_before(&self, cutoff: i64) -> Result<i64, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM matches WHERE owner_user_id IS NULL AND last_activity_at < ?",
        )
        .bind(cutoff)
        .fetch_one(&self.pool)
        .await?)
    }

    /// How many stored command results [`Store::purge_command_results_idle_before`] would delete.
    /// The `'time_up:'` literal here and in the purge is
    /// [`crate::matches::commands::TIME_UP_CLIENT_ID_PREFIX`] (8 bytes): change them together.
    pub async fn count_command_results_idle_before(&self, cutoff: i64) -> Result<i64, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM command_results WHERE substr(client_id, 1, 8) <> 'time_up:' \
             AND match_id IN (SELECT id FROM matches WHERE last_activity_at < ?)",
        )
        .bind(cutoff)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Delete the stored command results of every match, owned or not, whose last activity is
    /// before `cutoff`. The matches and their events stay; a resend of one of those commands is
    /// applied as new. The non-stop runner's own `time_up:{match}:{head}` results are kept: the
    /// runner reads one as "time already called at this log head", so without it a time-up the
    /// scorer undid would be applied again. There are a few per match at most. Returns how many
    /// rows went.
    pub async fn purge_command_results_idle_before(&self, cutoff: i64) -> Result<u64, StoreError> {
        Ok(sqlx::query(
            "DELETE FROM command_results WHERE substr(client_id, 1, 8) <> 'time_up:' \
             AND match_id IN (SELECT id FROM matches WHERE last_activity_at < ?)",
        )
        .bind(cutoff)
        .execute(&self.pool)
        .await?
        .rows_affected())
    }

    pub async fn create_match(&self, new: NewMatch, now: i64) -> Result<StoredMatch, StoreError> {
        let mut tx = self.begin().await?;
        let stored = create_match_in(&mut tx, new, now).await?;
        tx.commit().await?;
        Ok(stored)
    }

    pub async fn by_scorer_token(&self, token: &str) -> Result<Option<StoredMatch>, StoreError> {
        let mut conn = self.pool.acquire().await?;
        match_by_scorer_token_in(&mut conn, token).await
    }

    pub async fn by_spectator_token(&self, token: &str) -> Result<Option<StoredMatch>, StoreError> {
        let row = sqlx::query(select_matches!("WHERE spectator_token = ?"))
            .bind(token)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(match_from_row).transpose()?)
    }

    /// The match and its whole log, read in one transaction so the two agree (the revision
    /// matches the events). `None` when the match does not exist.
    pub async fn snapshot(
        &self,
        match_id: &str,
    ) -> Result<Option<(StoredMatch, Vec<StoredEvent>)>, StoreError> {
        let mut tx = self.pool.begin().await?;
        let Some(m) = match_by_id_in(&mut tx, match_id).await? else {
            return Ok(None);
        };
        let events = events_in(&mut tx, match_id).await?;
        tx.commit().await?;
        Ok(Some((m, events)))
    }

    pub async fn events(&self, match_id: &str) -> Result<Vec<StoredEvent>, StoreError> {
        let mut conn = self.pool.acquire().await?;
        events_in(&mut conn, match_id).await
    }

    pub async fn head_seq(&self, match_id: &str) -> Result<i64, StoreError> {
        let mut conn = self.pool.acquire().await?;
        head_seq_in(&mut conn, match_id).await
    }

    pub async fn find_result(
        &self,
        match_id: &str,
        client_id: &str,
    ) -> Result<Option<StoredResult>, StoreError> {
        let mut conn = self.pool.acquire().await?;
        find_result_in(&mut conn, match_id, client_id).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod clean_text_tests {
    use super::*;

    #[test]
    fn trims_and_bounds_by_chars() {
        let err = || StoreError::InvalidField("x");
        assert_eq!(clean_text("  ab  ", 3, err()).unwrap(), "ab");
        assert!(clean_text("   ", 3, err()).is_err());
        assert_eq!(clean_text("abc", 3, err()).unwrap(), "abc");
        assert!(clean_text("abcd", 3, err()).is_err());
        assert_eq!(clean_text("ééé", 3, err()).unwrap(), "ééé");
        assert!(clean_text("éééé", 3, err()).is_err());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod display_tests {
    use super::*;

    #[test]
    fn every_store_error_formats_as_before() {
        let cases = [
            (
                StoreError::InvalidRules(RulesError::InvalidPlayerIndex),
                "invalid rules: player index must be 0 or 1",
            ),
            (StoreError::InvalidTeams, "invalid team names"),
            (StoreError::InvalidPlayerName, "invalid player name"),
            (
                StoreError::InvalidPlayers("too many"),
                "invalid players: too many",
            ),
            (StoreError::NotFound, "not found"),
            (StoreError::Conflict("locked"), "conflict: locked"),
            (StoreError::InvalidField("name"), "invalid field: name"),
            (
                StoreError::InvalidScore(padel_scoring::InvalidScore::MatchNotFinished),
                "invalid score: the match is not finished",
            ),
            (
                StoreError::Corrupt("boom".to_owned()),
                "corrupt match log: boom",
            ),
            (
                StoreError::Db(sqlx::Error::RowNotFound),
                "database error: no rows returned by a query that expected to return at least one row",
            ),
        ];
        for (err, text) in cases {
            assert_eq!(err.to_string(), text);
        }
    }
}
