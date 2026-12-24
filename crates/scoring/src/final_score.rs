use crate::state::{SET_GAMES, leader, set_won};
use crate::tiebreak::{SUPER_TIEBREAK_TO, TIEBREAK_TO, tiebreak_won};
use crate::{DecidingSet, Event, Format, RulesError, SetRules, SetScore, SetsFormat, Team};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A final score typed in after the fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinalScore {
    /// The sets in order, shaped like the engine's `Score.sets`: a 7-6 set carries its tie-break
    /// points, and a deciding super tie-break is `1-0` or `0-1` with the points in `tiebreak`.
    Sets(Vec<SetScore>),
    /// `a` and `b` are the regulation games, counted before any overtime game.
    /// `overtime_winner` is who won the overtime game; it is only valid when `a == b`
    /// and the format does not allow draws.
    Timed {
        a: u16,
        b: u16,
        overtime_winner: Option<Team>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvalidScore {
    #[error("invalid rules: {0}")]
    InvalidRules(RulesError),
    #[error("the score does not match the match format")]
    WrongFormat,
    #[error("set {index} is not a possible score")]
    ImpossibleSet { index: usize },
    #[error("set {index} needs its tie-break points")]
    MissingTieBreak { index: usize },
    #[error("the match is not finished")]
    MatchNotFinished,
    #[error("sets were played after the match was decided")]
    ExtraSets,
    #[error("a draw is not allowed in this format")]
    DrawNotAllowed,
    #[error("an overtime winner is only valid when the games are level and draws are not allowed")]
    OvertimeWinnerWhenNotLevel,
}

/// Check a typed final score against the format. Returns the winner, or `None` for a draw.
pub fn validate_final(format: &Format, score: &FinalScore) -> Result<Option<Team>, InvalidScore> {
    format.validate().map_err(InvalidScore::InvalidRules)?;
    match (format, score) {
        (Format::Sets(rules), FinalScore::Sets(sets)) => validate_sets(rules, sets),
        (
            Format::Timed { draws_allowed, .. },
            FinalScore::Timed {
                a,
                b,
                overtime_winner,
            },
        ) => validate_timed(*draws_allowed, *a, *b, *overtime_winner),
        _ => Err(InvalidScore::WrongFormat),
    }
}

/// The canonical point events that replay to `score` under `format`.
///
/// Within each unit (a set's games, a tie-break's points) the teams alternate, A then B, up to the
/// loser's count, and the winner takes the rest, so no set, game or tie-break ends early. Every
/// game is four straight points, which wins it under every deuce rule. A timed score is `a` games
/// to A, `b` games to B, `TimeUp`, then one overtime game if there is an overtime winner.
/// An unlimited sets score ends with `TimeUp`.
///
/// Validates first, so anything `validate_final` rejects is rejected here, including a 7-6 set
/// without tie-break points (`MissingTieBreak`: the points cannot be made up).
pub fn events_for_final(format: &Format, score: &FinalScore) -> Result<Vec<Event>, InvalidScore> {
    validate_final(format, score)?;
    let mut events = Vec::new();
    match (format, score) {
        (Format::Sets(rules), FinalScore::Sets(sets)) => sets_events(rules, sets, &mut events)?,
        (
            _,
            FinalScore::Timed {
                a,
                b,
                overtime_winner,
            },
        ) => {
            for _ in 0..*a {
                push_game(&mut events, Team::A);
            }
            for _ in 0..*b {
                push_game(&mut events, Team::B);
            }
            events.push(Event::TimeUp);
            if let Some(w) = overtime_winner {
                push_game(&mut events, *w);
            }
        }
        _ => return Err(InvalidScore::WrongFormat),
    }
    Ok(events)
}

fn sets_events(
    rules: &SetRules,
    sets: &[SetScore],
    events: &mut Vec<Event>,
) -> Result<(), InvalidScore> {
    let mut won = [0u8; 2];
    for (index, set) in sets.iter().enumerate() {
        set_events(set, index, is_deciding_super(rules, won), events)?;
        credit_set(&mut won, usize::from(set.a < set.b));
    }
    if rules.sets.sets_to_win().is_none() {
        events.push(Event::TimeUp);
    }
    Ok(())
}

/// Whether the next set is the match tie-break that stands in for a deciding third set.
fn is_deciding_super(rules: &SetRules, won: [u8; 2]) -> bool {
    rules.sets == SetsFormat::BestOf3
        && rules.deciding == DecidingSet::SuperTieBreak
        && won == [1, 1]
}

/// Add a set to the count of the team in `slot` (0 for A, 1 for B).
fn credit_set(won: &mut [u8; 2], slot: usize) {
    if let Some(w) = won.get_mut(slot) {
        *w = w.saturating_add(1);
    }
}

/// The events that play out one set: a match tie-break, a set that went to 6-6 and a tie-break,
/// or plain games.
fn set_events(
    set: &SetScore,
    index: usize,
    deciding_super: bool,
    events: &mut Vec<Event>,
) -> Result<(), InvalidScore> {
    let missing = InvalidScore::MissingTieBreak { index };
    if deciding_super {
        let (x, y) = set.tiebreak.ok_or(missing)?;
        events.extend(alternation(x, y).map(Event::Point));
    } else if set.a.max(set.b) == 7 && set.a.min(set.b) == 6 {
        // Played to 6-6; the tie-break is the deciding game.
        let (x, y) = set.tiebreak.ok_or(missing)?;
        for team in alternation(6, 6) {
            push_game(events, team);
        }
        events.extend(alternation(x, y).map(Event::Point));
    } else {
        for team in alternation(u16::from(set.a), u16::from(set.b)) {
            push_game(events, team);
        }
    }
    Ok(())
}

fn push_game(events: &mut Vec<Event>, winner: Team) {
    events.extend([Event::Point(winner); 4]);
}

/// Who wins each unit when A takes `a` and B takes `b`: alternate A, B up to the smaller count,
/// then the larger side takes the rest.
fn alternation(a: u16, b: u16) -> impl Iterator<Item = Team> {
    let level = a.min(b);
    let (rest, rest_team) = if a >= b {
        (a - b, Team::A)
    } else {
        (b - a, Team::B)
    };
    (0..level)
        .flat_map(|_| [Team::A, Team::B])
        .chain((0..rest).map(move |_| rest_team))
}

fn validate_timed(
    draws_allowed: bool,
    a: u16,
    b: u16,
    overtime_winner: Option<Team>,
) -> Result<Option<Team>, InvalidScore> {
    if a != b {
        return match overtime_winner {
            Some(_) => Err(InvalidScore::OvertimeWinnerWhenNotLevel),
            None if a > b => Ok(Some(Team::A)),
            None => Ok(Some(Team::B)),
        };
    }
    match (draws_allowed, overtime_winner) {
        (true, None) => Ok(None),
        (true, Some(_)) => Err(InvalidScore::OvertimeWinnerWhenNotLevel),
        (false, Some(w)) => Ok(Some(w)),
        (false, None) => Err(InvalidScore::DrawNotAllowed),
    }
}

/// The winner of a sets score, or `None` when an unlimited match ended level.
fn validate_sets(rules: &SetRules, sets: &[SetScore]) -> Result<Option<Team>, InvalidScore> {
    match rules.sets.sets_to_win() {
        Some(to_win) => validate_to_win(rules, to_win, sets).map(Some),
        None => validate_unlimited(sets),
    }
}

/// Every set but the last must be finished; the last may also have been left unfinished.
fn validate_unlimited(sets: &[SetScore]) -> Result<Option<Team>, InvalidScore> {
    let (last, earlier) = sets.split_last().ok_or(InvalidScore::MatchNotFinished)?;
    let mut won = [0u8; 2];
    for (index, set) in earlier.iter().enumerate() {
        let winner = regular_set_winner(index, set)?;
        credit_set(&mut won, usize::from(winner == Team::B));
    }
    if !is_unfinished_set(earlier.len(), last) {
        let winner = regular_set_winner(earlier.len(), last)?;
        credit_set(&mut won, usize::from(winner == Team::B));
    }
    Ok(leader(won))
}

/// A set play could have been left at: nobody has won it, neither side is past six games and it
/// has no tie-break points. A 0-0 set is only possible as the only set.
fn is_unfinished_set(index: usize, set: &SetScore) -> bool {
    set_won(set.a, set.b).is_none()
        && set.tiebreak.is_none()
        && set.a.max(set.b) <= SET_GAMES
        && (index == 0 || (set.a, set.b) != (0, 0))
}

fn validate_to_win(rules: &SetRules, to_win: u8, sets: &[SetScore]) -> Result<Team, InvalidScore> {
    let mut won = [0u8; 2];
    for (index, set) in sets.iter().enumerate() {
        if won.iter().any(|&w| w >= to_win) {
            return Err(InvalidScore::ExtraSets);
        }
        let winner = if is_deciding_super(rules, won) {
            super_tiebreak_winner(index, set)?
        } else {
            regular_set_winner(index, set)?
        };
        credit_set(&mut won, usize::from(winner == Team::B));
    }
    match won {
        [a, _] if a >= to_win => Ok(Team::A),
        [_, b] if b >= to_win => Ok(Team::B),
        _ => Err(InvalidScore::MatchNotFinished),
    }
}

fn regular_set_winner(index: usize, set: &SetScore) -> Result<Team, InvalidScore> {
    let impossible = InvalidScore::ImpossibleSet { index };
    let winner = set_won(set.a, set.b).ok_or(impossible)?;
    // `set_won` also accepts unreachable scores such as 8-6 or 7-3. Requiring that the set was not
    // already won one game earlier leaves only the reachable sets: 6-0 to 6-4, 7-5 and 7-6.
    let already_won = match winner {
        Team::A => set_won(set.a.saturating_sub(1), set.b),
        Team::B => set_won(set.a, set.b.saturating_sub(1)),
    };
    if already_won.is_some() {
        return Err(impossible);
    }
    tiebreak_points_fit(index, set, winner)?;
    Ok(winner)
}

/// A 7-6 set was decided by its tie-break, so it must carry the points, and they must be a
/// finished tie-break won by the set's winner. Any other set must carry none.
fn tiebreak_points_fit(index: usize, set: &SetScore, winner: Team) -> Result<(), InvalidScore> {
    let is_tiebreak_set = set.a.max(set.b) == 7 && set.a.min(set.b) == 6;
    match set.tiebreak {
        None if is_tiebreak_set => Err(InvalidScore::MissingTieBreak { index }),
        None => Ok(()),
        Some((x, y))
            if is_tiebreak_set && reachable_tiebreak_winner(x, y, TIEBREAK_TO) == Some(winner) =>
        {
            Ok(())
        }
        Some(_) => Err(InvalidScore::ImpossibleSet { index }),
    }
}

fn super_tiebreak_winner(index: usize, set: &SetScore) -> Result<Team, InvalidScore> {
    let impossible = InvalidScore::ImpossibleSet { index };
    let winner = match (set.a, set.b) {
        (1, 0) => Team::A,
        (0, 1) => Team::B,
        _ => return Err(impossible),
    };
    let (x, y) = set
        .tiebreak
        .ok_or(InvalidScore::MissingTieBreak { index })?;
    if reachable_tiebreak_winner(x, y, SUPER_TIEBREAK_TO) != Some(winner) {
        return Err(impossible);
    }
    Ok(winner)
}

/// The winner of a tie-break to `target` at `a`-`b`, only if play could actually have ended there:
/// it must not already have been won one point earlier (rules out 9-2, 15-3, ...).
fn reachable_tiebreak_winner(a: u16, b: u16, target: u8) -> Option<Team> {
    let winner = tiebreak_won(a, b, target)?;
    let earlier = match winner {
        Team::A => tiebreak_won(a.saturating_sub(1), b, target),
        Team::B => tiebreak_won(a, b.saturating_sub(1), target),
    };
    earlier.is_none().then_some(winner)
}
