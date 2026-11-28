#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use padel_score_server::db;
use padel_score_server::store::Store;

fn remove_db(path: &std::path::Path) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

/// SQLite can roll a transaction back by itself (an I/O error, say). sqlx-sqlite 0.9.0 then failed
/// the drop-time ROLLBACK, kept its transaction depth at 1 and handed the connection out again, so
/// every later `begin_with` on it failed with "attempted to call begin_with at non-zero transaction
/// depth". 0.9.1 resets the depth when SQLite is no longer in a transaction; this pins that, so a
/// downgrade or a regression shows up here rather than as a quarter of writes failing.
///
/// The raw `ROLLBACK` leaves the connection in the state an I/O error leaves it in: SQLite has no
/// transaction while sqlx still counts one.
#[tokio::test]
async fn a_connection_left_in_a_transaction_is_not_reused() {
    let path = std::env::temp_dir().join(format!("padel-{}.db", uuid::Uuid::new_v4()));
    let pool = db::connect(&format!("sqlite://{}?mode=rwc", path.display()))
        .await
        .unwrap();
    let store = Store::new(pool.clone());

    let mut tx = store.begin().await.unwrap();
    sqlx::query("ROLLBACK").execute(&mut *tx).await.unwrap();
    drop(tx);
    let mut result = Ok(());
    for _ in 0..8 {
        result = result.and(match store.begin().await {
            Ok(tx) => tx.commit().await.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        });
    }

    pool.close().await;
    remove_db(&path);
    result.unwrap();
}
