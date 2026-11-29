//! The short-game reminder: the one board query the tick runs that the calendar does not own.

use crate::matches::store::{StoreError, Tx};
use crate::push::{Notice, NoticeKind, Payload, queue_in};

/// `short_game` for games with three players that start within `within` seconds (the reminder
/// window), to every member of
/// the board who is in no game overlapping it and holds no time of another unplayed game there
/// (they could not take the seat). Returns how many notices were queued.
pub(crate) async fn queue_short_games_in(
    tx: &mut Tx<'_>,
    now: i64,
    within: i64,
) -> Result<usize, StoreError> {
    let games: Vec<(String, String, i64, i64, String, String)> = sqlx::query_as(
        "SELECT g.id, g.board_id, g.starts_at, g.ends_at, b.token, b.title \
         FROM board_games g JOIN boards b ON b.id = g.board_id \
         WHERE g.match_id IS NULL AND g.starts_at > ?1 AND g.starts_at <= ?1 + ?2 \
         AND (SELECT COUNT(*) FROM board_game_players p WHERE p.game_id = g.id) = 3 \
         ORDER BY g.starts_at, g.id",
    )
    .bind(now)
    .bind(within)
    .fetch_all(&mut **tx)
    .await?;
    let mut queued = 0;
    for (game_id, board_id, start, end, token, title) in games {
        let free: Vec<String> = sqlx::query_scalar(
            "SELECT m.user_id FROM board_members m WHERE m.board_id = ?1 AND NOT EXISTS ( \
               SELECT 1 FROM board_game_players p JOIN board_games o ON o.id = p.game_id \
               WHERE p.user_id = m.user_id AND o.starts_at < ?3 AND o.ends_at > ?2) \
             AND NOT EXISTS ( \
               SELECT 1 FROM board_game_holds h JOIN board_games hg ON hg.id = h.game_id \
               WHERE h.user_id = m.user_id AND h.game_id <> ?4 AND hg.match_id IS NULL \
               AND h.starts_at < ?3 AND h.ends_at > ?2) \
             ORDER BY m.user_id",
        )
        .bind(&board_id)
        .bind(start)
        .bind(end)
        .bind(&game_id)
        .fetch_all(&mut **tx)
        .await?;
        let notices: Vec<Notice> = free
            .into_iter()
            .map(|user| Notice {
                dedupe: Some(format!("short:{game_id}:{start}:{user}")),
                user_id: user,
                payload: Payload {
                    kind: NoticeKind::ShortGame,
                    url: format!("/b/{token}"),
                    title: Some(title.clone()),
                    start: Some(start),
                    end: Some(end),
                    ..Payload::default()
                },
            })
            .collect();
        queued += queue_in(tx, &notices, now).await?;
    }
    Ok(queued)
}
