//! Event setup through the API, shared by the tests that run an event as its coordinator (the
//! session `raw`): players, teams, courts and the matches a start draws.

use axum::Router;
use axum::http::StatusCode;
use padel_score_server::AppState;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use super::post;

/// The teams (player name pairs) the court and event tests run with.
pub const FOUR_TEAMS: [[&str; 2]; 4] = [
    ["Ana", "Marta"],
    ["Rui", "João"],
    ["Eva", "Inês"],
    ["Tiago", "Luís"],
];

/// A player named `name`, added to the session's book: its id.
pub async fn player(state: &AppState, app: &Router, raw: &str, name: &str) -> String {
    let res = post(
        state,
        app,
        raw,
        "/api/players",
        Some(json!({ "name": name })),
    )
    .await;
    assert!(res.status.is_success(), "{}", res.body);
    res.body["id"].as_str().unwrap().to_owned()
}

/// A team of two existing players in the event: the created team.
pub async fn add_team(
    state: &AppState,
    app: &Router,
    raw: &str,
    event_id: &str,
    players: [String; 2],
) -> Value {
    let path = format!("/api/events/{event_id}/teams");
    let res = post(state, app, raw, &path, Some(json!({ "players": players }))).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
    res.body
}

/// The [`FOUR_TEAMS`], new players and all, added to the event: the created teams.
pub async fn add_four_teams(
    state: &AppState,
    app: &Router,
    raw: &str,
    event_id: &str,
) -> Vec<Value> {
    let mut teams = Vec::new();
    for [p1, p2] in FOUR_TEAMS {
        let players = [
            player(state, app, raw, p1).await,
            player(state, app, raw, p2).await,
        ];
        let team = add_team(state, app, raw, event_id, players).await;
        assert_eq!(team["name"], json!(format!("{p1} / {p2}")));
        teams.push(team);
    }
    teams
}

/// A court added to the event: the created court.
pub async fn add_court(state: &AppState, app: &Router, raw: &str, event_id: &str) -> Value {
    let path = format!("/api/events/{event_id}/courts");
    let res = post(state, app, raw, &path, Some(json!({}))).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
    res.body
}

/// Starting a tournament draws its bracket and puts matches on the courts. Tests about courts
/// and hand-made event matches remove the drawn matches (their courts go free).
pub async fn clear_draw(pool: &SqlitePool) {
    sqlx::query("DELETE FROM matches WHERE id IN (SELECT match_id FROM bracket_matches)")
        .execute(pool)
        .await
        .unwrap();
}
