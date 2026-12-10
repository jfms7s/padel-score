//! What a player does to one game: leave it, give their place away, take an open place, swap
//! places with a player of an overlapping game or change its time. Every
//! action carries the game's `version` from the view the player saw, and a mismatch is
//! `game_changed`, so a stale sheet never moves anyone. Each is one `BEGIN IMMEDIATE`
//! transaction that ends in [`settle_in`].

use std::collections::HashMap;

use sqlx::SqliteConnection;

use super::formation::{self, BoardState, Give, GiveRefusal, PLACES, can_swap, check_new_time};
use super::ranges::{Trim, trim};
use super::{
    BoardRow, BoardView, MemberRef, RequestKind, RequestOut, add_free_range_in, display_name_in,
    find_by_id_in, find_by_token_in, insert_piece_in, join_in, load_state_in, mine, settle_in,
    view_in,
};
use crate::matches::store::{Store, StoreError, Tx};
use crate::push::{Notice, NoticeKind, queue_in};

/// The columns of a `board_games` row the actions need.
pub(super) struct GameRow {
    pub(super) start: i64,
    pub(super) end: i64,
    pub(super) version: i64,
    pub(super) played: bool,
}

async fn game_row_in(
    conn: &mut SqliteConnection,
    board_id: &str,
    game_id: &str,
) -> Result<GameRow, StoreError> {
    let row: Option<(i64, i64, i64, bool)> = sqlx::query_as(
        "SELECT starts_at, ends_at, version, match_id IS NOT NULL FROM board_games \
         WHERE id = ? AND board_id = ?",
    )
    .bind(game_id)
    .bind(board_id)
    .fetch_optional(&mut *conn)
    .await?;
    let (start, end, version, played) = row.ok_or(StoreError::NotFound)?;
    Ok(GameRow {
        start,
        end,
        version,
        played,
    })
}

/// The board and game for an action, checked in this order: the token and the game on that
/// board are `NotFound`, then `board_over`, then a stale `version` is `game_changed`.
async fn open_game_in(
    conn: &mut SqliteConnection,
    token: &str,
    game_id: &str,
    version: i64,
    now: i64,
) -> Result<(BoardRow, GameRow), StoreError> {
    let board = find_by_token_in(conn, token)
        .await?
        .ok_or(StoreError::NotFound)?;
    let game = game_row_in(conn, &board.id, game_id).await?;
    if board.over(now) {
        return Err(StoreError::Conflict("board_over"));
    }
    if game.version != version {
        return Err(StoreError::Conflict("game_changed"));
    }
    Ok((board, game))
}

/// [`open_game_in`] for an action on a game that has not started or been played, with the
/// board's state.
async fn open_unplayed_game_in(
    tx: &mut Tx<'_>,
    token: &str,
    game_id: &str,
    version: i64,
    now: i64,
) -> Result<(BoardRow, GameRow, BoardState), StoreError> {
    let (board, game) = open_game_in(tx, token, game_id, version, now).await?;
    still_open(&game, now)?;
    let state = load_state_in(tx, &board.id).await?;
    Ok((board, game, state))
}

/// Settle the board after an action, show it to `user` and commit.
pub(super) async fn settle_view_commit(
    mut tx: Tx<'_>,
    board: &BoardRow,
    user: &str,
    now: i64,
) -> Result<BoardView, StoreError> {
    settle_in(&mut tx, &board.id, Some(user), now).await?;
    view_commit(tx, board, user, now).await
}

/// Show the board to `user` and commit.
pub(super) async fn view_commit(
    mut tx: Tx<'_>,
    board: &BoardRow,
    user: &str,
    now: i64,
) -> Result<BoardView, StoreError> {
    let view = view_in(&mut tx, board, Some(user), now).await?;
    tx.commit().await?;
    Ok(view)
}

/// A played game, or one that has started, takes no more actions.
fn still_open(game: &GameRow, now: i64) -> Result<(), StoreError> {
    if game.played {
        return Err(StoreError::Conflict("game_played"));
    }
    if game.start <= now {
        return Err(StoreError::Conflict("game_started"));
    }
    Ok(())
}

pub(super) async fn bump_version_in(tx: &mut Tx<'_>, game_id: &str) -> Result<(), StoreError> {
    sqlx::query("UPDATE board_games SET version = version + 1 WHERE id = ?")
        .bind(game_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(super) async fn drop_line_head_in(
    tx: &mut Tx<'_>,
    game_id: &str,
    user: &str,
) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM board_line_heads WHERE game_id = ? AND user_id = ?")
        .bind(game_id)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn seat_of_in(tx: &mut Tx<'_>, game_id: &str, user: &str) -> Result<i64, StoreError> {
    let seat: Option<i64> =
        sqlx::query_scalar("SELECT seat FROM board_game_players WHERE game_id = ? AND user_id = ?")
            .bind(game_id)
            .bind(user)
            .fetch_optional(&mut **tx)
            .await?;
    seat.ok_or_else(|| StoreError::Corrupt(format!("{user} has no seat in game {game_id}")))
}

pub(super) async fn seat_in(
    tx: &mut Tx<'_>,
    game_id: &str,
    user: &str,
    seat: i64,
    now: i64,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO board_game_players (game_id, user_id, seat, joined_at) VALUES (?, ?, ?, ?)",
    )
    .bind(game_id)
    .bind(user)
    .bind(seat)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn unseat_in(tx: &mut Tx<'_>, game_id: &str, user: &str) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM board_game_players WHERE game_id = ? AND user_id = ?")
        .bind(game_id)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Write a [`Trim`]: delete the cut pieces and insert what is left of them.
pub(super) async fn apply_trim_in(
    tx: &mut Tx<'_>,
    board_id: &str,
    user: &str,
    cut: Trim,
) -> Result<(), StoreError> {
    for id in &cut.delete {
        sqlx::query("DELETE FROM board_ranges WHERE id = ?")
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    for (start, end, created_at) in cut.insert {
        insert_piece_in(tx, board_id, user, start, end, created_at).await?;
    }
    Ok(())
}

/// Trade two players' seats between two games, each taking over the other's seat number. Both
/// games' versions go up and neither player heads either line any more.
async fn trade_seats_in(
    tx: &mut Tx<'_>,
    game_a: &str,
    user_a: &str,
    game_b: &str,
    user_b: &str,
    now: i64,
) -> Result<(), StoreError> {
    let seat_a = seat_of_in(tx, game_a, user_a).await?;
    let seat_b = seat_of_in(tx, game_b, user_b).await?;
    unseat_in(tx, game_a, user_a).await?;
    unseat_in(tx, game_b, user_b).await?;
    seat_in(tx, game_b, user_a, seat_b, now).await?;
    seat_in(tx, game_a, user_b, seat_a, now).await?;
    for (game, user) in [
        (game_a, user_a),
        (game_a, user_b),
        (game_b, user_a),
        (game_b, user_b),
    ] {
        drop_line_head_in(tx, game, user).await?;
    }
    bump_version_in(tx, game_a).await?;
    bump_version_in(tx, game_b).await
}

/// Take `user` out of a game. An emptied game is deleted; otherwise its version goes up and the
/// players left are told. The leaver stops heading the game's line. It does not fill the seat:
/// [`settle_in`] does, after the caller's changes are all made.
pub(crate) async fn leave_in(
    tx: &mut Tx<'_>,
    board_id: &str,
    game_id: &str,
    user: &str,
    now: i64,
) -> Result<(), StoreError> {
    drop_line_head_in(tx, game_id, user).await?;
    let removed = sqlx::query("DELETE FROM board_game_players WHERE game_id = ? AND user_id = ?")
        .bind(game_id)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    if removed.rows_affected() == 0 {
        return Ok(());
    }
    let rest: Vec<String> = sqlx::query_scalar(
        "SELECT user_id FROM board_game_players WHERE game_id = ? ORDER BY seat",
    )
    .bind(game_id)
    .fetch_all(&mut **tx)
    .await?;
    if rest.is_empty() {
        sqlx::query("DELETE FROM board_games WHERE id = ?")
            .bind(game_id)
            .execute(&mut **tx)
            .await?;
        return Ok(());
    }
    bump_version_in(tx, game_id).await?;
    tell_player_left_in(tx, board_id, game_id, user, &rest, now).await
}

/// Tell the players left in a game that `leaver` went.
async fn tell_player_left_in(
    tx: &mut Tx<'_>,
    board_id: &str,
    game_id: &str,
    leaver: &str,
    rest: &[String],
    now: i64,
) -> Result<(), StoreError> {
    let game = game_row_in(tx, board_id, game_id).await?;
    let board = find_by_id_in(tx, board_id).await?;
    let name = display_name_in(tx, leaver).await?;
    let notices: Vec<Notice> = rest
        .iter()
        .map(|other| {
            board.notice(
                other,
                NoticeKind::PlayerLeft,
                board.board_url(),
                (game.start, game.end),
                Some(name.clone()),
            )
        })
        .collect();
    queue_in(tx, &notices, now).await?;
    Ok(())
}

/// The players seated in a game, in the state's order.
fn players_in<'a>(state: &'a BoardState, game_id: &str) -> Option<&'a [String]> {
    state
        .games
        .iter()
        .find(|g| g.id == game_id)
        .map(|g| g.players.as_slice())
}

impl Store {
    /// Leave a game. The leaver's free time over the game goes too, or the next settle would
    /// seat them straight back. The first in the line takes the place, unless the game starts
    /// inside the fill cutoff: then it stays short.
    pub async fn leave_game(
        &self,
        token: &str,
        game_id: &str,
        user: &str,
        version: i64,
        now: i64,
    ) -> Result<BoardView, StoreError> {
        let mut tx = self.begin().await?;
        let (board, game, state) =
            open_unplayed_game_in(&mut tx, token, game_id, version, now).await?;
        if !players_in(&state, game_id).is_some_and(|ps| ps.iter().any(|p| p == user)) {
            return Err(StoreError::Conflict("not_in_game"));
        }
        // Leave is never refused for the piece cap: the game's time comes out of a long piece
        // even when that makes two.
        let cut = trim(&mine(&state, user), game.start, game.end);
        apply_trim_in(&mut tx, &board.id, user, cut).await?;
        leave_in(&mut tx, &board.id, game_id, user, now).await?;
        settle_view_commit(tx, &board, user, now).await
    }

    /// Give the player's place away: to the next overlapping game, trading seats with its best
    /// free player, or else to the front of the line. See [`formation::give_place`].
    pub async fn give_place(
        &self,
        token: &str,
        game_id: &str,
        user: &str,
        version: i64,
        now: i64,
    ) -> Result<BoardView, StoreError> {
        let mut tx = self.begin().await?;
        let (board, game, state) =
            open_unplayed_game_in(&mut tx, token, game_id, version, now).await?;
        let give = formation::give_place(&state, game_id, user, now)
            .map_err(|refusal| StoreError::Conflict(refusal_code(refusal)))?;
        match give {
            Give::Trade {
                other_game,
                other_user,
            } => {
                give_by_trade_in(
                    &mut tx,
                    &board,
                    &game,
                    game_id,
                    user,
                    (&other_game, &other_user),
                    now,
                )
                .await?;
            }
            Give::ToLine { replacement } => {
                give_to_line_in(&mut tx, &board, &game, game_id, user, &replacement, now).await?;
            }
        }
        settle_view_commit(tx, &board, user, now).await
    }

    /// Take a short game's open place by hand, whatever the fill cutoff. It joins the board if
    /// needed and adds the taker's free time over the game, so the next settle keeps them in.
    pub async fn take_place(
        &self,
        token: &str,
        game_id: &str,
        user: &str,
        version: i64,
        now: i64,
    ) -> Result<BoardView, StoreError> {
        let mut tx = self.begin().await?;
        let (board, game, state) =
            open_unplayed_game_in(&mut tx, token, game_id, version, now).await?;
        check_can_take(&state, &game, game_id, user)?;
        take_seat_in(&mut tx, &board.id, &state, (game_id, &game), user, now).await?;
        settle_view_commit(tx, &board, user, now).await
    }
}

/// Whether `user` may take a place in the game: not in it, not full, not busy then.
fn check_can_take(
    state: &BoardState,
    game: &GameRow,
    game_id: &str,
    user: &str,
) -> Result<(), StoreError> {
    let seated = players_in(state, game_id).ok_or(StoreError::NotFound)?;
    if seated.iter().any(|p| p == user) {
        return Err(StoreError::Conflict("already_in_game"));
    }
    if seated.len() >= PLACES {
        return Err(StoreError::Conflict("game_full"));
    }
    if state.busy(user, game.start, game.end, None) {
        return Err(StoreError::Conflict("busy"));
    }
    Ok(())
}

/// Put `user` in the game: they join the board, get free time over the game and take the lowest
/// free seat.
async fn take_seat_in(
    tx: &mut Tx<'_>,
    board_id: &str,
    state: &BoardState,
    (game_id, game): (&str, &GameRow),
    user: &str,
    now: i64,
) -> Result<(), StoreError> {
    join_in(tx, board_id, user, now).await?;
    add_free_range_in(tx, board_id, state, user, (game.start, game.end), now).await?;
    drop_line_head_in(tx, game_id, user).await?;
    let seat = free_seat_in(tx, game_id)
        .await?
        .ok_or(StoreError::Conflict("game_full"))?;
    seat_in(tx, game_id, user, seat, now).await?;
    bump_version_in(tx, game_id).await
}

/// The lowest seat number nobody holds in the game, if any.
pub(super) async fn free_seat_in(
    tx: &mut Tx<'_>,
    game_id: &str,
) -> Result<Option<i64>, StoreError> {
    let taken: Vec<i64> =
        sqlx::query_scalar("SELECT seat FROM board_game_players WHERE game_id = ?")
            .bind(game_id)
            .fetch_all(&mut **tx)
            .await?;
    Ok((0_i64..).take(PLACES).find(|s| !taken.contains(s)))
}

/// A player's ask to trade places with a player of another game.
struct SwapAsk<'a> {
    board: &'a BoardRow,
    game: &'a GameRow,
    other: &'a GameRow,
    game_id: &'a str,
    user: &'a str,
    version: i64,
    other_game_id: &'a str,
    other_user_id: &'a str,
}

/// Store a swap request and tell the asked player.
async fn record_swap_ask_in(
    tx: &mut Tx<'_>,
    ask: &SwapAsk<'_>,
    now: i64,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO board_requests (id, board_id, kind, from_user_id, game_id, game_version, \
         other_game_id, other_game_version, to_user_id, created_at) \
         VALUES (?, ?, 'swap', ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&ask.board.id)
    .bind(ask.user)
    .bind(ask.game_id)
    .bind(ask.version)
    .bind(ask.other_game_id)
    .bind(ask.other.version)
    .bind(ask.other_user_id)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    let name = display_name_in(tx, ask.user).await?;
    let notice = with_new(
        ask.board.notice(
            ask.other_user_id,
            NoticeKind::SwapAsked,
            ask.board.board_url(),
            (ask.other.start, ask.other.end),
            Some(name),
        ),
        (ask.game.start, ask.game.end),
        None,
    );
    queue_in(tx, &[notice], now).await?;
    Ok(())
}

/// A player's ask to move a game.
struct TimeAsk<'a> {
    board: &'a BoardRow,
    game: &'a GameRow,
    game_id: &'a str,
    user: &'a str,
    version: i64,
    new: (i64, i64),
}

/// Record a time request and tell the other players of `players`.
async fn ask_time_change_in(
    tx: &mut Tx<'_>,
    ask: &TimeAsk<'_>,
    players: &[String],
    now: i64,
) -> Result<(), StoreError> {
    let (board, user) = (ask.board, ask.user);
    if has_pending_in(tx, "time", user, ask.game_id, ask.version).await? {
        return Err(StoreError::Conflict("request_pending"));
    }
    sqlx::query(
        "INSERT INTO board_requests (id, board_id, kind, from_user_id, game_id, \
         game_version, new_starts_at, new_ends_at, created_at) \
         VALUES (?, ?, 'time', ?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&board.id)
    .bind(user)
    .bind(ask.game_id)
    .bind(ask.version)
    .bind(ask.new.0)
    .bind(ask.new.1)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    let name = display_name_in(tx, user).await?;
    let notices: Vec<Notice> = players
        .iter()
        .filter(|p| p.as_str() != user)
        .map(|p| {
            with_new(
                board.notice(
                    p,
                    NoticeKind::TimeAsked,
                    board.board_url(),
                    (ask.game.start, ask.game.end),
                    Some(name.clone()),
                ),
                ask.new,
                None,
            )
        })
        .collect();
    queue_in(tx, &notices, now).await?;
    Ok(())
}

/// The `Conflict` code for a refused [`formation::give_place`].
fn refusal_code(refusal: GiveRefusal) -> &'static str {
    match refusal {
        GiveRefusal::NotInGame => "not_in_game",
        GiveRefusal::TooLate => "too_late",
        GiveRefusal::NobodyCanTake => "nobody_can_take",
    }
}

/// Trade seats with `other` (game, player) and tell that player.
async fn give_by_trade_in(
    tx: &mut Tx<'_>,
    board: &BoardRow,
    game: &GameRow,
    game_id: &str,
    user: &str,
    other: (&str, &str),
    now: i64,
) -> Result<(), StoreError> {
    let (other_game, other_user) = other;
    let name = display_name_in(tx, user).await?;
    let theirs = game_row_in(tx, &board.id, other_game).await?;
    trade_seats_in(tx, game_id, user, other_game, other_user, now).await?;
    let notice = with_new(
        board.notice(
            other_user,
            NoticeKind::PlaceGiven,
            board.board_url(),
            (theirs.start, theirs.end),
            Some(name),
        ),
        (game.start, game.end),
        None,
    );
    queue_in(tx, &[notice], now).await?;
    Ok(())
}

/// Hand the seat to the `replacement` from the line, and put the giver at the front of it.
async fn give_to_line_in(
    tx: &mut Tx<'_>,
    board: &BoardRow,
    game: &GameRow,
    game_id: &str,
    user: &str,
    replacement: &str,
    now: i64,
) -> Result<(), StoreError> {
    let seat = seat_of_in(tx, game_id, user).await?;
    unseat_in(tx, game_id, user).await?;
    seat_in(tx, game_id, replacement, seat, now).await?;
    drop_line_head_in(tx, game_id, replacement).await?;
    sqlx::query("INSERT OR REPLACE INTO board_line_heads (game_id, user_id, at) VALUES (?, ?, ?)")
        .bind(game_id)
        .bind(user)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    bump_version_in(tx, game_id).await?;
    let notice = board.notice(
        replacement,
        NoticeKind::MovedIn,
        board.board_url(),
        (game.start, game.end),
        None,
    );
    queue_in(tx, &[notice], now).await?;
    Ok(())
}

/// One `board_requests` row.
struct RequestRow {
    id: String,
    board_id: String,
    kind: String,
    from_user: String,
    game_id: String,
    game_version: i64,
    other_game_id: Option<String>,
    other_game_version: Option<i64>,
    to_user: Option<String>,
    new_start: Option<i64>,
    new_end: Option<i64>,
}

type RequestTuple = (
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<i64>,
);

/// `SELECT <a RequestTuple> FROM board_requests <rest>`, as a `&'static str`.
macro_rules! select_request {
    ($rest:literal) => {
        concat!(
            "SELECT id, board_id, kind, from_user_id, game_id, game_version, other_game_id, \
             other_game_version, to_user_id, new_starts_at, new_ends_at FROM board_requests ",
            $rest
        )
    };
}

impl RequestRow {
    fn from_tuple(t: RequestTuple) -> RequestRow {
        RequestRow {
            id: t.0,
            board_id: t.1,
            kind: t.2,
            from_user: t.3,
            game_id: t.4,
            game_version: t.5,
            other_game_id: t.6,
            other_game_version: t.7,
            to_user: t.8,
            new_start: t.9,
            new_end: t.10,
        }
    }

    fn kind(&self) -> Result<RequestKind, StoreError> {
        match self.kind.as_str() {
            "swap" => Ok(RequestKind::Swap),
            "time" => Ok(RequestKind::Time),
            other => Err(StoreError::Corrupt(format!("request kind {other}"))),
        }
    }

    /// The proposed time of a time request.
    fn new_time(&self) -> Result<(i64, i64), StoreError> {
        self.new_start
            .zip(self.new_end)
            .ok_or_else(|| StoreError::Corrupt(format!("time request {} has no time", self.id)))
    }

    /// A request is stale once either game changed since it was asked, started, or was played.
    /// Stale requests are hidden on read, refused on answer and set `expired` by the tick.
    fn stale(&self, game: &GameRow, other: Option<&GameRow>, now: i64) -> bool {
        let moved_on = |g: &GameRow, version: Option<i64>| {
            Some(g.version) != version || g.start <= now || g.played
        };
        moved_on(game, Some(self.game_version))
            || match (&self.other_game_id, other) {
                (Some(_), Some(o)) => moved_on(o, self.other_game_version),
                (Some(_), None) => true,
                (None, _) => false,
            }
    }

    /// Who must answer: a swap's asked player, a time change's other players.
    fn addressees(&self, state: &BoardState) -> Vec<String> {
        match (self.kind.as_str(), &self.to_user) {
            ("swap", Some(to)) => vec![to.clone()],
            ("time", _) => state
                .games
                .iter()
                .find(|g| g.id == self.game_id)
                .map(|g| {
                    g.players
                        .iter()
                        .filter(|p| **p != self.from_user)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }
}

/// The pending request, its board and the board's state, for a request on the board with
/// `token` (when given) that `user` must answer; `NotFound` otherwise.
async fn addressed_request_in(
    tx: &mut Tx<'_>,
    token: Option<&str>,
    request_id: &str,
    user: &str,
) -> Result<(BoardRow, RequestRow, BoardState), StoreError> {
    let row: Option<RequestTuple> =
        sqlx::query_as(select_request!("WHERE id = ? AND status = 'pending'"))
            .bind(request_id)
            .fetch_optional(&mut **tx)
            .await?;
    let request = RequestRow::from_tuple(row.ok_or(StoreError::NotFound)?);
    let board = find_by_id_in(tx, &request.board_id).await?;
    if token.is_some_and(|t| t != board.token) {
        return Err(StoreError::NotFound);
    }
    let state = load_state_in(tx, &board.id).await?;
    if !request.addressees(&state).iter().any(|u| u == user) {
        return Err(StoreError::NotFound);
    }
    Ok((board, request, state))
}

/// The viewer's pending requests on a board: those they asked, and those they must answer,
/// leaving out stale ones. Reads only.
pub(super) async fn requests_in(
    conn: &mut SqliteConnection,
    board_id: &str,
    viewer: Option<&str>,
    state: &BoardState,
    games: &HashMap<String, GameRow>,
    names: &HashMap<String, String>,
    now: i64,
) -> Result<Vec<RequestOut>, StoreError> {
    let Some(viewer) = viewer else {
        return Ok(Vec::new());
    };
    let rows: Vec<RequestTuple> = sqlx::query_as(select_request!(
        "WHERE board_id = ? AND status = 'pending' ORDER BY created_at, rowid"
    ))
    .bind(board_id)
    .fetch_all(&mut *conn)
    .await?;
    let answered: Vec<String> = sqlx::query_scalar(
        "SELECT a.request_id FROM board_request_answers a \
         JOIN board_requests r ON r.id = a.request_id \
         WHERE r.board_id = ? AND r.status = 'pending' AND a.user_id = ?",
    )
    .bind(board_id)
    .bind(viewer)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for row in rows.into_iter().map(RequestRow::from_tuple) {
        let Some(game) = games.get(&row.game_id) else {
            continue;
        };
        let other = row.other_game_id.as_ref().and_then(|id| games.get(id));
        if row.stale(game, other, now) {
            continue;
        }
        let asked = row.from_user == viewer;
        let addressee = row.addressees(state).iter().any(|u| u == viewer);
        if !asked && !addressee {
            continue;
        }
        out.push(RequestOut {
            kind: row.kind()?,
            from: MemberRef {
                user_id: row.from_user.clone(),
                name: names.get(&row.from_user).cloned().unwrap_or_default(),
                guest: super::guests::is_guest_id(&row.from_user),
            },
            game_id: row.game_id.clone(),
            other_game_id: row.other_game_id.clone(),
            new_start: row.new_start,
            new_end: row.new_end,
            needs_my_answer: addressee && !answered.contains(&row.id),
            id: row.id,
        });
    }
    Ok(out)
}

/// Add the proposed game to a notice, and whether it was accepted.
fn with_new(mut notice: Notice, new: (i64, i64), accepted: Option<bool>) -> Notice {
    notice.payload.new_start = Some(new.0);
    notice.payload.new_end = Some(new.1);
    notice.payload.accepted = accepted;
    notice
}

/// What answering a request came to.
enum Verdict {
    /// Recorded or applied: settle and show the board.
    Done,
    /// The request no longer holds: it is set `expired`, committed, and this is the answer.
    Expired(StoreError),
}

/// Move a game to `[start, end)` by hand. Players keep their free time. So that the next settle
/// does not form a second game at the old time with them, each player gets a hold over every part
/// of the old time the new time does not also cover (they stay blocked there until they leave).
/// The game is `moved`, so it is no longer tied to the players' ranges. Everyone in it but
/// `skip` is told. The caller settles.
async fn apply_time_in(
    tx: &mut Tx<'_>,
    board: &BoardRow,
    game_id: &str,
    proposer: &str,
    new: (i64, i64),
    skip: &[&str],
    now: i64,
) -> Result<(), StoreError> {
    let state = load_state_in(tx, &board.id).await?;
    let game = state
        .games
        .iter()
        .find(|g| g.id == game_id)
        .ok_or(StoreError::NotFound)?;
    let (old, players) = ((game.start, game.end), game.players.clone());
    // Old minus new: at most the part before the new time and the part after it.
    let cuts = [(old.0, old.1.min(new.0)), (old.0.max(new.1), old.1)];
    for player in &players {
        for &(start, end) in cuts.iter().filter(|(s, e)| s < e) {
            sqlx::query(
                "INSERT OR IGNORE INTO board_game_holds (game_id, user_id, starts_at, ends_at) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(game_id)
            .bind(player)
            .bind(start)
            .bind(end)
            .execute(&mut **tx)
            .await?;
        }
    }
    sqlx::query(
        "UPDATE board_games SET starts_at = ?, ends_at = ?, moved = 1, version = version + 1 \
         WHERE id = ?",
    )
    .bind(new.0)
    .bind(new.1)
    .bind(game_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM board_line_heads WHERE game_id = ?")
        .bind(game_id)
        .execute(&mut **tx)
        .await?;
    let name = display_name_in(tx, proposer).await?;
    let notices: Vec<Notice> = players
        .iter()
        .filter(|p| !skip.contains(&p.as_str()))
        .map(|p| {
            with_new(
                board.notice(
                    p,
                    NoticeKind::TimeChanged,
                    board.board_url(),
                    old,
                    Some(name.clone()),
                ),
                new,
                None,
            )
        })
        .collect();
    queue_in(tx, &notices, now).await?;
    Ok(())
}

async fn close_request_in(
    tx: &mut Tx<'_>,
    request_id: &str,
    status: &str,
    now: i64,
) -> Result<(), StoreError> {
    sqlx::query("UPDATE board_requests SET status = ?, decided_at = ? WHERE id = ?")
        .bind(status)
        .bind(now)
        .bind(request_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// A failed [`check_new_time`] as the store error it is.
fn new_time_error(code: &'static str) -> StoreError {
    match code {
        "range" => StoreError::InvalidField("range"),
        other => StoreError::Conflict(other),
    }
}

async fn has_pending_in(
    tx: &mut Tx<'_>,
    kind: &str,
    user: &str,
    game_id: &str,
    version: i64,
) -> Result<bool, StoreError> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM board_requests WHERE status = 'pending' AND kind = ? \
         AND from_user_id = ? AND game_id = ? AND game_version = ?",
    )
    .bind(kind)
    .bind(user)
    .bind(game_id)
    .bind(version)
    .fetch_one(&mut **tx)
    .await?;
    Ok(n > 0)
}

impl Store {
    /// Ask a player of an overlapping game to trade places. Both must be free for the other's
    /// game. Nothing changes until they accept ([`Store::answer_request`]).
    #[allow(clippy::too_many_arguments)]
    pub async fn ask_swap(
        &self,
        token: &str,
        game_id: &str,
        user: &str,
        version: i64,
        other_game_id: &str,
        other_user_id: &str,
        now: i64,
    ) -> Result<BoardView, StoreError> {
        let mut tx = self.begin().await?;
        let (board, game, state) =
            open_unplayed_game_in(&mut tx, token, game_id, version, now).await?;
        let other = game_row_in(&mut tx, &board.id, other_game_id).await?;
        if !can_swap(&state, game_id, user, other_game_id, other_user_id, now) {
            return Err(StoreError::Conflict("cannot_swap"));
        }
        if has_pending_in(&mut tx, "swap", user, game_id, version).await? {
            return Err(StoreError::Conflict("request_pending"));
        }
        let ask = SwapAsk {
            board: &board,
            game: &game,
            other: &other,
            game_id,
            user,
            version,
            other_game_id,
            other_user_id,
        };
        record_swap_ask_in(&mut tx, &ask, now).await?;
        view_commit(tx, &board, user, now).await
    }

    /// Move a game to `[start, end)`. With `agreed` (the players settled it in the chat), or when
    /// the asker is the only player, it happens at once and the others are only told. Otherwise
    /// it is a request every other player must accept.
    #[allow(clippy::too_many_arguments)]
    pub async fn ask_time(
        &self,
        token: &str,
        game_id: &str,
        user: &str,
        version: i64,
        start: i64,
        end: i64,
        agreed: bool,
        now: i64,
    ) -> Result<BoardView, StoreError> {
        let mut tx = self.begin().await?;
        let (board, game, state) =
            open_unplayed_game_in(&mut tx, token, game_id, version, now).await?;
        let players = players_in(&state, game_id).unwrap_or_default();
        if !players.iter().any(|p| p == user) {
            return Err(StoreError::Conflict("not_in_game"));
        }
        check_new_time(&state, game_id, start, end, now).map_err(new_time_error)?;
        if agreed || players.len() == 1 {
            apply_time_in(&mut tx, &board, game_id, user, (start, end), &[user], now).await?;
            settle_in(&mut tx, &board.id, Some(user), now).await?;
        } else {
            let times = TimeAsk {
                board: &board,
                game: &game,
                game_id,
                user,
                version,
                new: (start, end),
            };
            ask_time_change_in(&mut tx, &times, players, now).await?;
        }
        view_commit(tx, &board, user, now).await
    }

    /// Answer a request addressed to `user`. A request that went stale (a game changed or
    /// started) or that no longer works is set `expired` and answered with its code. A swap
    /// acts on the one answer; a time change acts once every other player has accepted, and a
    /// single decline drops it.
    pub async fn answer_request(
        &self,
        request_id: &str,
        user: &str,
        accept: bool,
        now: i64,
    ) -> Result<BoardView, StoreError> {
        self.answer_on(None, request_id, user, accept, now).await
    }

    /// [`Store::answer_request`] for a request that must be on the board with `token`
    /// (`NotFound` otherwise): the board link, for users and guests alike.
    pub async fn answer_board_request(
        &self,
        token: &str,
        request_id: &str,
        who: &str,
        accept: bool,
        now: i64,
    ) -> Result<BoardView, StoreError> {
        self.answer_on(Some(token), request_id, who, accept, now)
            .await
    }

    async fn answer_on(
        &self,
        token: Option<&str>,
        request_id: &str,
        user: &str,
        accept: bool,
        now: i64,
    ) -> Result<BoardView, StoreError> {
        let mut tx = self.begin().await?;
        let (board, request, state) =
            addressed_request_in(&mut tx, token, request_id, user).await?;
        let verdict = decide_in(&mut tx, &board, &request, &state, user, accept, now).await?;
        if let Verdict::Expired(error) = verdict {
            tx.commit().await?;
            return Err(error);
        }
        settle_view_commit(tx, &board, user, now).await
    }

    /// Set `expired` on every pending request whose game, or other game, changed since it was
    /// asked or has started. Tells no one. Returns how many.
    pub async fn expire_requests(&self, now: i64) -> Result<usize, StoreError> {
        let mut tx = self.begin().await?;
        let done = sqlx::query(
            "UPDATE board_requests SET status = 'expired', decided_at = ?1 \
             WHERE status = 'pending' AND ( \
               EXISTS (SELECT 1 FROM board_games g WHERE g.id = board_requests.game_id \
                 AND (g.version <> board_requests.game_version OR g.starts_at <= ?1 \
                      OR g.match_id IS NOT NULL)) \
               OR EXISTS (SELECT 1 FROM board_games o WHERE o.id = board_requests.other_game_id \
                 AND (o.version <> board_requests.other_game_version OR o.starts_at <= ?1 \
                      OR o.match_id IS NOT NULL)))",
        )
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(usize::try_from(done.rows_affected()).unwrap_or(usize::MAX))
    }
}

/// What one answer to a request needs, beside the transaction.
struct Answer<'a> {
    board: &'a BoardRow,
    request: &'a RequestRow,
    state: &'a BoardState,
    user: &'a str,
    accept: bool,
    now: i64,
}

/// Set a request `expired` and make `error` its answer.
async fn expire_in(
    tx: &mut Tx<'_>,
    request_id: &str,
    error: StoreError,
    now: i64,
) -> Result<Verdict, StoreError> {
    close_request_in(tx, request_id, "expired", now).await?;
    Ok(Verdict::Expired(error))
}

/// The body of [`Store::answer_request`], once the request and the answerer are known to fit.
async fn decide_in(
    tx: &mut Tx<'_>,
    board: &BoardRow,
    request: &RequestRow,
    state: &BoardState,
    user: &str,
    accept: bool,
    now: i64,
) -> Result<Verdict, StoreError> {
    let game = game_row_in(tx, &board.id, &request.game_id).await?;
    let other = match &request.other_game_id {
        Some(id) => Some(game_row_in(tx, &board.id, id).await?),
        None => None,
    };
    if request.stale(&game, other.as_ref(), now) {
        return expire_in(
            tx,
            &request.id,
            StoreError::Conflict("request_expired"),
            now,
        )
        .await;
    }
    let answerer = display_name_in(tx, user).await?;
    let current = (game.start, game.end);
    let answer = Answer {
        board,
        request,
        state,
        user,
        accept,
        now,
    };
    match request.kind()? {
        RequestKind::Swap => answer.swap(tx, other.as_ref(), current, answerer).await,
        RequestKind::Time => answer.time(tx, current, answerer).await,
    }
}

impl Answer<'_> {
    /// Tell the asker how their request was answered.
    async fn tell_asker(
        &self,
        tx: &mut Tx<'_>,
        kind: NoticeKind,
        current: (i64, i64),
        new: (i64, i64),
        answerer: Option<String>,
        accepted: bool,
    ) -> Result<(), StoreError> {
        let notice = with_new(
            self.board.notice(
                &self.request.from_user,
                kind,
                self.board.board_url(),
                current,
                answerer,
            ),
            new,
            Some(accepted),
        );
        queue_in(tx, &[notice], self.now).await?;
        Ok(())
    }

    /// A swap acts on the one answer: accepted, the seats trade, if the trade still works.
    async fn swap(
        &self,
        tx: &mut Tx<'_>,
        other: Option<&GameRow>,
        current: (i64, i64),
        answerer: String,
    ) -> Result<Verdict, StoreError> {
        let request = self.request;
        let (Some(other_id), Some(other)) = (&request.other_game_id, other) else {
            return Err(StoreError::Corrupt(format!(
                "swap {} has no other game",
                request.id
            )));
        };
        if self.accept {
            let (game_id, from) = (&request.game_id, &request.from_user);
            if !can_swap(self.state, game_id, from, other_id, self.user, self.now) {
                return expire_in(
                    tx,
                    &request.id,
                    StoreError::Conflict("cannot_swap"),
                    self.now,
                )
                .await;
            }
            trade_seats_in(tx, game_id, from, other_id, self.user, self.now).await?;
        }
        let status = if self.accept { "accepted" } else { "declined" };
        close_request_in(tx, &request.id, status, self.now).await?;
        let theirs = (other.start, other.end);
        self.tell_asker(
            tx,
            NoticeKind::SwapAnswered,
            current,
            theirs,
            Some(answerer),
            self.accept,
        )
        .await?;
        Ok(Verdict::Done)
    }

    /// A time change acts once every other player has accepted; one decline drops it.
    async fn time(
        &self,
        tx: &mut Tx<'_>,
        current: (i64, i64),
        answerer: String,
    ) -> Result<Verdict, StoreError> {
        let request = self.request;
        let new = request.new_time()?;
        let answers = self.record_time_answer(tx).await?;
        if !self.accept {
            close_request_in(tx, &request.id, "declined", self.now).await?;
            self.tell_asker(
                tx,
                NoticeKind::TimeAnswered,
                current,
                new,
                Some(answerer),
                false,
            )
            .await?;
            return Ok(Verdict::Done);
        }
        let everyone = request.addressees(self.state).iter().all(|a| {
            a == self.user
                || answers
                    .iter()
                    .any(|(u, answer)| u == a && answer == "accept")
        });
        if everyone {
            return self.apply_agreed_time(tx, current, new).await;
        }
        Ok(Verdict::Done)
    }

    /// Store this answer to a time request and return the earlier ones. The same player cannot
    /// answer twice.
    async fn record_time_answer(
        &self,
        tx: &mut Tx<'_>,
    ) -> Result<Vec<(String, String)>, StoreError> {
        let answers: Vec<(String, String)> = sqlx::query_as(
            "SELECT user_id, answer FROM board_request_answers WHERE request_id = ?",
        )
        .bind(&self.request.id)
        .fetch_all(&mut **tx)
        .await?;
        if answers.iter().any(|(u, _)| u == self.user) {
            return Err(StoreError::Conflict("already_answered"));
        }
        sqlx::query(
            "INSERT INTO board_request_answers (request_id, user_id, answer, at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(&self.request.id)
        .bind(self.user)
        .bind(if self.accept { "accept" } else { "decline" })
        .bind(self.now)
        .execute(&mut **tx)
        .await?;
        Ok(answers)
    }

    /// Every other player accepted: move the game, unless the new time no longer fits.
    async fn apply_agreed_time(
        &self,
        tx: &mut Tx<'_>,
        current: (i64, i64),
        new: (i64, i64),
    ) -> Result<Verdict, StoreError> {
        let request = self.request;
        if let Err(code) = check_new_time(self.state, &request.game_id, new.0, new.1, self.now) {
            return expire_in(tx, &request.id, new_time_error(code), self.now).await;
        }
        close_request_in(tx, &request.id, "accepted", self.now).await?;
        let skip = [request.from_user.as_str(), self.user];
        apply_time_in(
            tx,
            self.board,
            &request.game_id,
            &request.from_user,
            new,
            &skip,
            self.now,
        )
        .await?;
        self.tell_asker(tx, NoticeKind::TimeAnswered, current, new, None, true)
            .await?;
        Ok(Verdict::Done)
    }
}
