#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

//! Migrations that rewrite rows, drop or rebuild a table: each runs here against a database
//! holding rows from the schema just before it.

mod support;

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
