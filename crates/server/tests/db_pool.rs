#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

#[path = "support/temp_db.rs"]
mod temp_db;

use padel_score_server::db;
use padel_score_server::matches::store::Store;
use temp_db::TempDb;

/// SQLite can roll a transaction back by itself (an I/O error, say). sqlx-sqlite 0.9.0 then failed
/// the drop-time ROLLBACK, kept its transaction depth at 1 and handed the connection out again, so
/// every later `begin_with` on it failed with "attempted to call begin_with at non-zero transaction
/// depth". 0.9.1 resets the depth when SQLite is no longer in a transaction, and `db::connect`'s
/// `before_acquire` hook drops any connection still counted as in a transaction; this pins both,
/// so a downgrade or a regression shows up here rather than as a quarter of writes failing.
///
/// The raw `ROLLBACK` leaves the connection in the state an I/O error leaves it in: SQLite has no
/// transaction while sqlx still counts one.
#[tokio::test]
async fn writes_still_begin_after_sqlite_rolls_a_transaction_back_itself() {
    let file = TempDb::new();
    let pool = db::connect(&file.url()).await.unwrap();
    let store = Store::new(pool.clone());

    let mut tx = store.begin().await.unwrap();
    sqlx::query("ROLLBACK").execute(&mut *tx).await.unwrap();
    drop(tx);
    for _ in 0..8 {
        store.begin().await.unwrap().commit().await.unwrap();
    }
    pool.close().await;
}
