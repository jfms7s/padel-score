#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

//! Migrations that rewrite rows, drop or rebuild a table: each runs here against a database
//! holding rows from the schema just before it.

mod support;

use padel_score_server::matches::results;
use padel_score_server::matches::store::Store;
use padel_scoring::{Event, Team};
use sqlx::SqlitePool;

/// A `scheduled_places` row: scheduled_id, slot, user_id, player_id, joined_at.
type Place = (String, i64, Option<String>, Option<String>, i64);

#[tokio::test]
async fn migration_0014_keeps_existing_board_rows() {
    let pool = support::migrated_below("0014").await;

    support::insert_raw_user(&pool, "u1", "Ana").await;
    support::insert_raw_board(&pool, "u1").await;
    for sql in [
        "INSERT INTO board_members (board_id, user_id, joined_at) VALUES ('b1', 'u1', 5)",
        "INSERT INTO board_ranges (id, board_id, user_id, starts_at, ends_at, created_at) VALUES ('r1', 'b1', 'u1', 11, 12, 6)",
        "INSERT INTO board_games (id, board_id, starts_at, ends_at, formed_at) VALUES ('g1', 'b1', 11, 12, 7)",
        "INSERT INTO board_game_players (game_id, user_id, seat, joined_at) VALUES ('g1', 'u1', 2, 8)",
        "INSERT INTO board_line_heads (game_id, user_id, at) VALUES ('g1', 'u1', 9)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }

    support::migrate_rest(&pool).await;

    let member: (String, String, i64) =
        sqlx::query_as("SELECT board_id, user_id, joined_at FROM board_members")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(member, ("b1".into(), "u1".into(), 5));
    let range: (String, String, String, i64, i64, i64) = sqlx::query_as(
        "SELECT id, board_id, user_id, starts_at, ends_at, created_at FROM board_ranges",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(range, ("r1".into(), "b1".into(), "u1".into(), 11, 12, 6));
    let seat: (String, String, i64, i64) =
        sqlx::query_as("SELECT game_id, user_id, seat, joined_at FROM board_game_players")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(seat, ("g1".into(), "u1".into(), 2, 8));
    let head: (String, String, i64) =
        sqlx::query_as("SELECT game_id, user_id, at FROM board_line_heads")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(head, ("g1".into(), "u1".into(), 9));
    let game: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM board_games WHERE id = 'g1'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(game, 1);

    sqlx::query("DELETE FROM board_members WHERE user_id = 'u1'")
        .execute(&pool)
        .await
        .unwrap();
    let ranges: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM board_ranges")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ranges, 0);
}

#[tokio::test]
async fn migration_0015_clears_only_the_copied_account() {
    let pool = support::migrated_below("0015").await;
    support::insert_raw_user(&pool, "u1", "Ana").await;
    support::insert_raw_user(&pool, "u2", "Bia").await;
    for sql in [
        "INSERT INTO players (id, owner_user_id, name, name_key, created_at, linked_user_id, linked_at) VALUES ('p1', 'u1', 'Bia', 'bia', 1, 'u2', 2)",
        "INSERT INTO players (id, owner_user_id, name, name_key, created_at) VALUES ('p2', 'u1', 'Cris', 'cris', 1)",
        "INSERT INTO scheduled_matches (id, owner_user_id, join_token, starts_at, listing, format, created_at) VALUES ('s1', 'u1', 'jt', 100, 'private', 'f', 1)",
        "INSERT INTO scheduled_places (scheduled_id, slot, user_id, player_id, joined_at) VALUES ('s1', 0, 'u2', 'p1', 11)",
        "INSERT INTO scheduled_places (scheduled_id, slot, user_id, player_id, joined_at) VALUES ('s1', 1, NULL, 'p2', 12)",
        "INSERT INTO scheduled_places (scheduled_id, slot, user_id, player_id, joined_at) VALUES ('s1', 2, 'u2', NULL, 13)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }

    support::migrate_rest(&pool).await;

    let rows: Vec<Place> = sqlx::query_as(
        "SELECT scheduled_id, slot, user_id, player_id, joined_at FROM scheduled_places ORDER BY slot",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let want = vec![
        ("s1".to_owned(), 0, None, Some("p1".to_owned()), 11),
        ("s1".to_owned(), 1, None, Some("p2".to_owned()), 12),
        ("s1".to_owned(), 2, Some("u2".to_owned()), None, 13),
    ];
    assert_eq!(rows, want);
}

/// A `matches` row of `format` with `points` in its log, then a time-up when `ended`.
async fn insert_played_match(
    pool: &SqlitePool,
    id: &str,
    format: &str,
    points: &[(Team, usize)],
    ended: bool,
) {
    let mut events: Vec<Event> = points
        .iter()
        .flat_map(|&(team, games)| vec![Event::Point(team); 4 * games])
        .collect();
    if ended {
        events.push(Event::TimeUp);
    }
    let revision = i64::try_from(events.len()).unwrap();
    sqlx::query(
        "INSERT INTO matches (id, scorer_token, spectator_token, format, start, teams, revision, \
         owner_user_id, created_at, last_activity_at, results_checked_revision) \
         VALUES (?1, ?1 || '-s', ?1 || '-v', ?2, \
         '{\"first_server\":{\"team\":\"a\",\"index\":0},\"other_first_server\":0}', \
         '{\"a\":[\"Ana\",\"Bea\"],\"b\":[\"Cris\",\"Dani\"]}', ?3, 'u1', 1, 50, ?3)",
    )
    .bind(id)
    .bind(format)
    .bind(revision)
    .execute(pool)
    .await
    .unwrap();
    for (seq, event) in (1_i64..).zip(&events) {
        sqlx::query(
            "INSERT INTO events (match_id, seq, event, client_id, created_at) \
             VALUES (?, ?, ?, ?, 1)",
        )
        .bind(id)
        .bind(seq)
        .bind(serde_json::to_string(event).unwrap())
        .bind(format!("c{seq}"))
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn insert_result(pool: &SqlitePool, match_id: &str, winner: &str) {
    sqlx::query(
        "INSERT INTO match_results (match_id, owner_user_id, winner, score, finished_at) \
         VALUES (?, 'u1', ?, 'saved before', 40)",
    )
    .bind(match_id)
    .bind(winner)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn migration_0019_recomputes_only_unlimited_results() {
    let unlimited = r#"{"sets":{"deuce":"golden_point","sets":"unlimited","deciding":"full_set"}}"#;
    let best_of_3 = r#"{"sets":{"deuce":"golden_point","sets":"best_of_3","deciding":"full_set"}}"#;
    let pool = support::migrated_below("0019").await;
    support::insert_raw_user(&pool, "u1", "Ana").await;
    // Sets 2-1 to B, but games 14-12 to A.
    let games = [
        (Team::A, 6),
        (Team::A, 4),
        (Team::B, 6),
        (Team::A, 4),
        (Team::B, 6),
    ];
    insert_played_match(&pool, "ended", unlimited, &games, true).await;
    insert_result(&pool, "ended", "b").await;
    insert_played_match(&pool, "open", unlimited, &[(Team::A, 2)], false).await;
    insert_played_match(&pool, "bo3", best_of_3, &[(Team::A, 12)], false).await;
    insert_result(&pool, "bo3", "a").await;

    support::migrate_rest(&pool).await;

    let checked = |id: &'static str| {
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT results_checked_revision FROM matches WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&pool)
    };
    assert_eq!(checked("ended").await.unwrap(), None);
    assert_eq!(checked("open").await.unwrap(), None);
    assert_eq!(checked("bo3").await.unwrap(), Some(48));
    let kept: (String, String, String, i64) =
        sqlx::query_as("SELECT match_id, winner, score, finished_at FROM match_results")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(kept, ("bo3".into(), "a".into(), "saved before".into(), 40));

    let store = Store::new(pool.clone());
    assert_eq!(results::backfill(&store).await.unwrap(), 1);

    let (winner, score, finished_at): (String, String, i64) = sqlx::query_as(
        "SELECT winner, score, finished_at FROM match_results WHERE match_id = 'ended'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((winner.as_str(), finished_at), ("a", 50));
    let score: results::FinalScore = serde_json::from_str(&score).unwrap();
    assert!(score.timed);
    assert!(score.sets.is_empty());
    assert_eq!(score.games, [14, 12]);
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM match_results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 2);
}
