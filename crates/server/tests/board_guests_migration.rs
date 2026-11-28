#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use padel_score_server::db;
use sqlx::{Row, SqlitePool};

async fn fk_tables(pool: &SqlitePool, table: &str) -> Vec<(String, String)> {
    sqlx::query(r#"SELECT "table", on_delete FROM pragma_foreign_key_list(?)"#)
        .bind(table)
        .fetch_all(pool)
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect()
}

#[tokio::test]
async fn migration_0014_drops_the_users_fk() {
    let pool = db::connect("sqlite::memory:").await.unwrap();
    for table in ["board_members", "board_game_players"] {
        let fks = fk_tables(&pool, table).await;
        assert!(fks.iter().all(|(t, _)| t != "users"), "{table}: {fks:?}");
    }
    let ranges = fk_tables(&pool, "board_ranges").await;
    assert!(!ranges.is_empty(), "{ranges:?}");
    assert!(
        ranges
            .iter()
            .all(|(t, d)| t == "board_members" && d == "CASCADE"),
        "{ranges:?}"
    );
}

#[tokio::test]
async fn guest_rows_need_the_prefix() {
    let pool = db::connect("sqlite::memory:").await.unwrap();
    support::insert_raw_user(&pool, "u1", "Ana").await;
    support::insert_raw_board(&pool, "u1").await;
    let err = sqlx::query(
        "INSERT INTO board_guests (id, board_id, name, name_key, created_at) VALUES ('nope', 'b1', 'G', 'g', 1)",
    )
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(err.to_string().contains("CHECK"), "{err}");
}

#[tokio::test]
async fn board_people_names_users_and_guests() {
    let pool = db::connect("sqlite::memory:").await.unwrap();
    support::insert_raw_user(&pool, "u1", "Ana").await;
    support::insert_raw_board(&pool, "u1").await;
    sqlx::query(
        "INSERT INTO board_guests (id, board_id, name, name_key, created_at) VALUES ('guest_1', 'b1', 'Gus', 'gus', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (id, want) in [("u1", "Ana"), ("guest_1", "Gus")] {
        let name: String = sqlx::query_scalar("SELECT name FROM board_people WHERE id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(name, want);
    }
}
