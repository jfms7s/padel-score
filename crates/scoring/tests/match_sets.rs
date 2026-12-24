#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod support;

use padel_scoring::DecidingSet::*;
use padel_scoring::DeuceRule::*;
use padel_scoring::SetsFormat::*;
use padel_scoring::*;
use support::{bo3, ev, games, sets, start_a};

fn play(format: &Format, s: &str) -> Score {
    replay(format, &start_a(), &ev(s)).unwrap()
}

#[test]
fn six_four_wins_a_set() {
    let s = play(&bo3(), &games(6, 4));
    assert_eq!(s.sets_won, [1, 0]);
    assert_eq!(
        s.sets[0],
        SetScore {
            a: 6,
            b: 4,
            tiebreak: None
        }
    );
    assert_eq!(s.games, [0, 0]);
    assert_eq!(s.status, Status::InProgress);
}

#[test]
fn six_five_is_not_a_set() {
    let s = play(&bo3(), &games(6, 5));
    assert_eq!(s.sets_won, [0, 0]);
    assert_eq!(s.games, [6, 5]);
    assert!(matches!(s.current, Current::Game(_)));
}

#[test]
fn seven_five_wins_a_set() {
    let s = play(&bo3(), &(games(5, 5) + "aaaa" + "aaaa"));
    assert_eq!(s.sets_won, [1, 0]);
    assert_eq!(
        s.sets[0],
        SetScore {
            a: 7,
            b: 5,
            tiebreak: None
        }
    );
}

#[test]
fn tiebreak_at_six_all() {
    let at_six = play(&bo3(), &games(6, 6));
    assert_eq!(
        at_six.current,
        Current::TieBreak {
            a: 0,
            b: 0,
            super_tiebreak: false
        }
    );
    let s = play(&bo3(), &(games(6, 6) + "aaaaaaa"));
    assert_eq!(s.sets_won, [1, 0]);
    assert_eq!(
        s.sets[0],
        SetScore {
            a: 7,
            b: 6,
            tiebreak: Some((7, 0))
        }
    );
    assert!(matches!(s.current, Current::Game(_)));
}

#[test]
fn best_of_three_ends_at_two_sets() {
    let s = play(&bo3(), &(games(6, 0) + &games(6, 0)));
    assert_eq!(
        s.status,
        Status::Finished {
            winner: Some(Team::A)
        }
    );
    assert_eq!(s.current, Current::None);
    assert_eq!(s.sets_won, [2, 0]);
    assert_eq!(s.sets.len(), 2);
}

#[test]
fn best_of_three_full_deciding_set() {
    let s = play(&bo3(), &(games(6, 0) + &games(0, 6) + &games(6, 6)));
    assert_eq!(s.sets_won, [1, 1]);
    assert_eq!(
        s.current,
        Current::TieBreak {
            a: 0,
            b: 0,
            super_tiebreak: false
        }
    );
    let s = play(
        &bo3(),
        &(games(6, 0) + &games(0, 6) + &games(6, 6) + "bbbbbbb"),
    );
    assert_eq!(
        s.status,
        Status::Finished {
            winner: Some(Team::B)
        }
    );
    assert_eq!(
        s.sets[2],
        SetScore {
            a: 6,
            b: 7,
            tiebreak: Some((0, 7))
        }
    );
}

#[test]
fn one_set_match_ends_after_one_set() {
    let s = play(&sets(Advantage, One, FullSet), &games(4, 6));
    assert_eq!(
        s.status,
        Status::Finished {
            winner: Some(Team::B)
        }
    );
    assert_eq!(s.sets_won, [0, 1]);
}

#[test]
fn super_tiebreak_only_in_deciding_set() {
    let f = sets(GoldenPoint, BestOf3, SuperTieBreak);
    let s = play(&f, &games(6, 6));
    assert_eq!(
        s.current,
        Current::TieBreak {
            a: 0,
            b: 0,
            super_tiebreak: false
        }
    );
    let two_sets = games(6, 0) + &games(0, 6);
    let s = play(&f, &two_sets);
    assert_eq!(s.sets_won, [1, 1]);
    assert_eq!(
        s.current,
        Current::TieBreak {
            a: 0,
            b: 0,
            super_tiebreak: true
        }
    );
    let s = play(&f, &(two_sets.clone() + "aaaaaaaaa"));
    assert_eq!(s.status, Status::InProgress);
    let s = play(&f, &(two_sets + "aaaaaaaaaa"));
    assert_eq!(
        s.status,
        Status::Finished {
            winner: Some(Team::A)
        }
    );
    assert_eq!(
        s.sets[2],
        SetScore {
            a: 1,
            b: 0,
            tiebreak: Some((10, 0))
        }
    );
    assert_eq!(s.current, Current::None);
}

#[test]
fn point_after_match_over_is_rejected() {
    let mut m = MatchState::new(bo3(), start_a()).unwrap();
    for e in ev(&(games(6, 0) + &games(6, 0))) {
        m.apply(e).unwrap();
    }
    let before = m.score();
    assert_eq!(m.apply(Event::Point(Team::B)), Err(ErrorKind::MatchOver));
    assert_eq!(m.score(), before);
    assert_eq!(
        replay(&bo3(), &start_a(), &ev(&(games(6, 0) + &games(6, 0) + "b"))).unwrap_err(),
        ReplayError {
            index: 48,
            kind: ErrorKind::MatchOver
        }
    );
}

#[test]
fn time_up_in_sets_format_is_rejected() {
    let mut m = MatchState::new(bo3(), start_a()).unwrap();
    m.apply(Event::Point(Team::A)).unwrap();
    let before = m.score();
    assert_eq!(m.apply(Event::TimeUp), Err(ErrorKind::NotTimed));
    assert_eq!(m.score(), before);
}

#[test]
fn invalid_rules_are_rejected() {
    let bad = sets(GoldenPoint, One, SuperTieBreak);
    assert_eq!(
        MatchState::new(bad, start_a()).unwrap_err(),
        RulesError::SuperTieBreakNeedsMultipleSets
    );
    assert_eq!(
        replay(&bad, &start_a(), &[]).unwrap_err(),
        ReplayError {
            index: 0,
            kind: ErrorKind::InvalidRules(RulesError::SuperTieBreakNeedsMultipleSets)
        }
    );
    let bad_start = Start {
        first_server: Player {
            team: Team::A,
            index: 2,
        },
        other_first_server: 0,
    };
    assert_eq!(
        MatchState::new(bo3(), bad_start).unwrap_err(),
        RulesError::InvalidPlayerIndex
    );
}

#[test]
fn empty_replay_snapshot() {
    let s = play(&bo3(), "");
    assert_eq!(s.server, start_a().first_server);
    assert_eq!(s.side, ServeSide::Right);
    assert_eq!(s.sets.len(), 1);
    assert_eq!(s.status, Status::InProgress);
}

fn unlimited() -> Format {
    sets(GoldenPoint, Unlimited, FullSet)
}

fn set(a: u8, b: u8) -> SetScore {
    SetScore {
        a,
        b,
        tiebreak: None,
    }
}

fn finished(winner: Option<Team>) -> Status {
    Status::Finished { winner }
}

#[test]
fn unlimited_goes_on_past_two_and_three_sets() {
    let s = play(&unlimited(), &games(6, 0).repeat(4));
    assert_eq!(s.status, Status::InProgress);
    assert_eq!(s.sets_won, [4, 0]);
    assert_eq!(s.sets.len(), 5);
    assert!(matches!(s.current, Current::Game(_)));
    assert!(!s.time_up);

    let s = play(&unlimited(), &(games(6, 0) + &games(0, 6) + &games(6, 6)));
    assert_eq!(
        s.current,
        Current::TieBreak {
            a: 0,
            b: 0,
            super_tiebreak: false
        }
    );
}

#[test]
fn end_while_leading_gives_the_leader_the_match() {
    let s = play(
        &unlimited(),
        &(games(6, 4) + &games(6, 0) + &games(1, 3) + "aa t"),
    );
    assert_eq!(s.status, finished(Some(Team::A)));
    assert!(s.time_up);
    assert!(!s.change_ends);
    assert_eq!(s.current, Current::None);
    assert_eq!(s.sets, vec![set(6, 4), set(6, 0), set(1, 3)]);
    assert_eq!(s.sets_won, [2, 0]);
    assert_eq!(s.games, [1, 3]);
    assert_eq!(s.regulation_games, [1, 3]);
}

#[test]
fn end_while_level_is_a_draw_and_ignores_the_unfinished_set() {
    let s = play(
        &unlimited(),
        &(games(6, 4) + &games(4, 6) + &games(3, 2) + "t"),
    );
    assert_eq!(s.status, finished(None));
    assert_eq!(s.sets, vec![set(6, 4), set(4, 6), set(3, 2)]);
    assert_eq!(s.sets_won, [1, 1]);
}

#[test]
fn end_between_sets_drops_the_empty_set() {
    let s = play(&unlimited(), &(games(6, 4) + &games(0, 6) + "aaa t"));
    assert_eq!(s.sets, vec![set(6, 4), set(0, 6)]);
    assert_eq!(s.games, [0, 6]);
    assert_eq!(s.regulation_games, [0, 6]);
    assert_eq!(s.status, finished(None));
}

#[test]
fn end_in_the_first_game_keeps_the_only_set() {
    let s = play(&unlimited(), "ab t");
    assert_eq!(s.sets, vec![set(0, 0)]);
    assert_eq!(s.games, [0, 0]);
    assert_eq!(s.status, finished(None));
}

#[test]
fn end_mid_tiebreak_leaves_six_all() {
    let s = play(&unlimited(), &(games(6, 6) + "aaa t"));
    assert_eq!(s.sets, vec![set(6, 6)]);
    assert_eq!(s.sets_won, [0, 0]);
    assert_eq!(s.status, finished(None));
}

#[test]
fn end_after_an_odd_game_calls_no_change_of_ends() {
    assert!(play(&unlimited(), "aaaa").change_ends);
    assert!(!play(&unlimited(), "aaaat").change_ends);
}

#[test]
fn nothing_follows_the_end() {
    let points = games(6, 0) + "t";
    let mut m = MatchState::new(unlimited(), start_a()).unwrap();
    for e in ev(&points) {
        m.apply(e).unwrap();
    }
    let before = m.score();
    assert_eq!(m.apply(Event::TimeUp), Err(ErrorKind::MatchOver));
    assert_eq!(m.apply(Event::Point(Team::A)), Err(ErrorKind::MatchOver));
    assert_eq!(m.score(), before);
}

#[test]
fn replaying_without_the_end_reopens_the_match() {
    let points = games(6, 0) + "aaaa a";
    let ended = play(&unlimited(), &(points.clone() + "t"));
    let open = play(&unlimited(), &points);
    assert_eq!(ended.status, finished(Some(Team::A)));
    assert_eq!(open.status, Status::InProgress);
    assert_eq!(open.sets, vec![set(6, 0), set(1, 0)]);
    assert!(!open.time_up);
}

#[test]
fn only_unlimited_sets_can_be_ended() {
    for f in [sets(GoldenPoint, One, FullSet), bo3()] {
        let mut m = MatchState::new(f, start_a()).unwrap();
        m.apply(Event::Point(Team::A)).unwrap();
        assert_eq!(m.apply(Event::TimeUp), Err(ErrorKind::NotTimed));
    }
}
