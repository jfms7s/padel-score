#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

//! Generates the web's `view-*.json` fixtures from the server: each test plays a script of live
//! commands (one per character: `a`/`b` a point, `T` time up, `u` undo of the latest effective
//! event) at the commands layer, 20 s apart from 1_793_000_000, and compares the serialised view.
//! Rerun with `UPDATE_FIXTURES=1` after a deliberate wire change.

mod support;

use padel_score_server::db;
use padel_score_server::matches::commands::{
    Authority, Command, CommandOutcome, CommandRequest, MatchView, apply_command, view_of,
};
use padel_score_server::matches::store::{NewMatch, Store, Teams};
use padel_scoring::{DecidingSet, DeuceRule, Format, Player, SetRules, SetsFormat, Start, Team};
use support::fixtures::check_json;

const T0: i64 = 1_793_000_000;

fn sets(deuce: DeuceRule, sets: SetsFormat, deciding: DecidingSet) -> Format {
    Format::Sets(SetRules {
        deuce,
        sets,
        deciding,
    })
}

fn golden() -> Format {
    sets(
        DeuceRule::GoldenPoint,
        SetsFormat::BestOf3,
        DecidingSet::SuperTieBreak,
    )
}

fn one_set() -> Format {
    sets(
        DeuceRule::GoldenPoint,
        SetsFormat::One,
        DecidingSet::FullSet,
    )
}

fn timed(draws_allowed: bool) -> Format {
    Format::Timed {
        deuce: DeuceRule::GoldenPoint,
        draws_allowed,
    }
}

/// Create a match and play `script`; returns the view after the last command.
async fn play(format: Format, script: &str) -> MatchView {
    let store = Store::new(db::connect("sqlite::memory:").await.unwrap());
    let m = store
        .create_match(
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
                    a: ["Ana".into(), "Rui".into()],
                    b: ["João".into(), "Marta".into()],
                },
                owner_user_id: None,
                players: Default::default(),
            },
            T0,
        )
        .await
        .unwrap();
    // Seqs of the events still in effect, so `u` can name the latest one.
    let mut effective: Vec<i64> = Vec::new();
    let mut head = 0;
    for (i, c) in script.chars().enumerate() {
        let command = match c {
            'a' => Command::Point { team: Team::A },
            'b' => Command::Point { team: Team::B },
            'T' => Command::TimeUp,
            'u' => Command::Undo {
                target_seq: effective.pop().unwrap(),
            },
            other => panic!("unknown script character {other}"),
        };
        if c != 'u' {
            head += 1;
            effective.push(head);
        }
        let req = CommandRequest {
            client_id: format!("c{i}"),
            batch: false,
            base_revision: 0,
            commands: vec![command],
        };
        let now = T0 + 20 * (i as i64 + 1);
        let outcome = apply_command(&store, &m, req, Authority::Scorer, now)
            .await
            .unwrap();
        assert!(
            matches!(outcome, CommandOutcome::Applied(_)),
            "command {i} ({c}) was not applied"
        );
    }
    let (m, events) = store.snapshot(&m.id).await.unwrap().unwrap();
    view_of(&m, &events).unwrap()
}

async fn check(name: &str, format: Format, script: &str) {
    let view = play(format, script).await;
    check_json(name, &serde_json::to_string(&view).unwrap(), &[]);
}

#[tokio::test]
async fn view_advantage() {
    check(
        "view-advantage.json",
        sets(
            DeuceRule::Advantage,
            SetsFormat::BestOf3,
            DecidingSet::SuperTieBreak,
        ),
        "aaabbba",
    )
    .await;
}

#[tokio::test]
async fn view_after_undo() {
    check("view-after-undo.json", golden(), "aau").await;
}

#[tokio::test]
async fn view_change_ends() {
    check("view-change-ends.json", golden(), "aaaa").await;
}

#[tokio::test]
async fn view_finished() {
    check("view-finished.json", one_set(), "aaaaaaaaaaaaaaaaaaaaaaaa").await;
}

#[tokio::test]
async fn view_golden_point_40_40() {
    check("view-golden-point-40-40.json", golden(), "aaabbb").await;
}

#[tokio::test]
async fn view_new() {
    check("view-new.json", golden(), "").await;
}

#[tokio::test]
async fn view_one_point() {
    check("view-one-point.json", golden(), "a").await;
}

#[tokio::test]
async fn view_spectator() {
    check("view-spectator.json", golden(), "aau").await;
}

#[tokio::test]
async fn view_star_point() {
    check(
        "view-star-point.json",
        sets(
            DeuceRule::StarPoint,
            SetsFormat::BestOf3,
            DecidingSet::SuperTieBreak,
        ),
        "aaabbbabba",
    )
    .await;
}

#[tokio::test]
async fn view_super_tiebreak() {
    check(
        "view-super-tiebreak.json",
        golden(),
        "aaaaaaaaaaaaaaaaaaaaaaaabbbbbbbbbbbbbbbbbbbbbbbbaab",
    )
    .await;
}

#[tokio::test]
async fn view_super_tiebreak_finished() {
    check(
        "view-super-tiebreak-finished.json",
        golden(),
        "aaaaaaaaaaaaaaaaaaaaaaaabbbbbbbbbbbbbbbbbbbbbbbbaaaaaaaaaa",
    )
    .await;
}

#[tokio::test]
async fn view_third_game() {
    check("view-third-game.json", golden(), "aaaabbbbb").await;
}

#[tokio::test]
async fn view_tiebreak() {
    check(
        "view-tiebreak.json",
        one_set(),
        "aaaabbbbaaaabbbbaaaabbbbaaaabbbbaaaabbbbaaaabbbbaba",
    )
    .await;
}

#[tokio::test]
async fn view_timed() {
    check("view-timed.json", timed(false), "aaaab").await;
}

#[tokio::test]
async fn view_timed_draw() {
    check("view-timed-draw.json", timed(true), "T").await;
}

#[tokio::test]
async fn view_timed_finished() {
    check("view-timed-finished.json", timed(false), "aaaaT").await;
}

#[tokio::test]
async fn view_timed_overtime() {
    check("view-timed-overtime.json", timed(false), "aaaabbbbTaa").await;
}

#[tokio::test]
async fn view_timed_overtime_finished() {
    check(
        "view-timed-overtime-finished.json",
        timed(false),
        "aaaabbbbTaaaa",
    )
    .await;
}

fn unlimited() -> Format {
    sets(
        DeuceRule::GoldenPoint,
        SetsFormat::Unlimited,
        DecidingSet::FullSet,
    )
}

/// The points of `games` games in a row for `team`, each won to love.
fn love_games(team: char, games: usize) -> String {
    team.to_string().repeat(4 * games)
}

#[tokio::test]
async fn view_unlimited() {
    // Two sets each, and the fifth under way.
    let script = [
        love_games('a', 6),
        love_games('b', 6),
        love_games('a', 6),
        love_games('b', 6),
        love_games('a', 2),
        "bb".to_owned(),
    ]
    .concat();
    check("view-unlimited.json", unlimited(), &script).await;
}

#[tokio::test]
async fn view_unlimited_ended() {
    // One set each, then ended at 3-2 in the third: a draw.
    let script = [
        love_games('a', 6),
        love_games('b', 6),
        love_games('a', 2),
        love_games('b', 2),
        love_games('a', 1),
        "T".to_owned(),
    ]
    .concat();
    check("view-unlimited-ended.json", unlimited(), &script).await;
}

#[tokio::test]
async fn view_undo_before() {
    check("view-undo-before.json", golden(), "aa").await;
}
