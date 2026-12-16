//! Store-level seeds shared by the tests that drive the `Store` directly: an in-memory store, the
//! one-set format, a user with a placeholder hash (no argon2) and a board with the usual fields.

use padel_score_server::accounts::store::NewUser;
use padel_score_server::boards::{NewBoard, WEEK_SECS};
use padel_score_server::db;
use padel_score_server::matches::store::{NewMatch, Store, Teams};
use padel_score_server::scheduled::{Listing, NewScheduled};
use padel_scoring::{DecidingSet, DeuceRule, Format, Player, SetRules, SetsFormat, Start, Team};
use serde_json::Value;
use sqlx::SqlitePool;

/// A store on a fresh in-memory database, and the same pool for raw SQL.
pub async fn memory_store() -> (Store, SqlitePool) {
    let pool = db::connect("sqlite::memory:").await.unwrap();
    (Store::new(pool.clone()), pool)
}

/// One set, advantage scoring, a full deciding set.
pub fn one_set() -> Format {
    Format::Sets(SetRules {
        deuce: DeuceRule::Advantage,
        sets: SetsFormat::One,
        deciding: DecidingSet::FullSet,
    })
}

/// Best of three sets, advantage scoring, a full deciding set.
pub fn best_of_3() -> Format {
    Format::Sets(SetRules {
        deuce: DeuceRule::Advantage,
        sets: SetsFormat::BestOf3,
        deciding: DecidingSet::FullSet,
    })
}

/// [`one_set`] as the JSON the routes take.
pub fn one_set_json() -> Value {
    serde_json::to_value(one_set()).unwrap()
}

/// A user named `name` (email `<name>@x.test` in lower case), made straight in the store.
pub async fn user(s: &Store, name: &str) -> String {
    s.create_user(
        NewUser {
            email: format!("{}@x.test", name.to_lowercase()),
            display_name: name.to_owned(),
            password_hash: "x".to_owned(),
        },
        1,
    )
    .await
    .unwrap()
    .id
}

/// The token of a "Thursday padel" board by `creator`, one week long from `start`, made at
/// `made_at`.
pub async fn board_at(
    s: &Store,
    creator: &str,
    start: i64,
    made_at: i64,
    allow_guests: bool,
) -> String {
    s.create_board(
        creator,
        NewBoard {
            allow_guests,
            title: "Thursday padel".to_owned(),
            place: None,
            time_zone: "Europe/Lisbon".to_owned(),
            starts_at: start,
            ends_at: start + WEEK_SECS,
        },
        made_at,
    )
    .await
    .unwrap()
    .board
    .token
}

/// An ownerless match of `a` against `b`: team A's first player serves first, and the other
/// team's first server is its first player.
pub fn match_of(format: Format, a: [&str; 2], b: [&str; 2]) -> NewMatch {
    NewMatch {
        format,
        start: Start {
            first_server: Player {
                team: Team::A,
                index: 0,
            },
            other_first_server: 0,
        },
        teams: Teams {
            a: a.map(str::to_owned),
            b: b.map(str::to_owned),
        },
        owner_user_id: None,
        players: Default::default(),
    }
}

/// A one-set match for `owner` at `start` at "Court 2", made at `made_at`: (id, join token).
pub async fn scheduled(
    s: &Store,
    owner: &str,
    start: i64,
    listing: Listing,
    made_at: i64,
) -> (String, String) {
    let v = s
        .create_scheduled(
            owner,
            NewScheduled {
                starts_at: start,
                place: Some("Court 2".to_owned()),
                listing,
                format: one_set(),
                places: Default::default(),
            },
            made_at,
        )
        .await
        .unwrap();
    (v.id, v.join_token)
}
