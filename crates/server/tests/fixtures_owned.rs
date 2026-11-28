//! Generates the web's owner-side samples (`my-matches.json`, `players-list.json`,
//! `player-page.json`, `history-page.json` in `web/src/lib/fixtures/`) from the server's real HTTP
//! answers for one signed-in coordinator. Rerun with `UPDATE_FIXTURES=1` to rewrite them.
//!
//! The scenario: Ana coordinates four players. Ana is linked to herself, Rui was claimed by
//! another account and then archived, Marta has a claim waiting, João is plain. Three matches are
//! finished (a win, a loss and a timed draw for Ana, who also has a tournament placing) and two
//! are live.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use axum::Router;
use axum::http::{Method, StatusCode};
use padel_score_server::AppState;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use support::fixtures::{check_json_clock, normalise_clock, pretty};
use support::{app_from, as_session, fast_user, req, send_raw, state};

// Fixed finish times (epoch seconds), so the pinned values show as they are in the fixtures.
const FIRST: i64 = 1_761_380_000;
const SECOND: i64 = 1_761_390_000;
const THIRD: i64 = 1_761_400_000;
const PLACED: i64 = 1_761_395_000;

/// The scenario: the app, Ana's session and the ids the assertions need.
struct World {
    app: Router,
    state: AppState,
    ana: String,
    ana_id: String,
    rui_id: String,
    marta_id: String,
}

/// A match as the creator sees it.
struct Made {
    id: String,
    scorer: String,
    spectator: String,
}

async fn call(w: &World, who: &str, method: Method, path: &str, body: Option<Value>) -> String {
    let (status, raw) = send_raw(&w.app, as_session(&w.state, who, method, path, body)).await;
    assert!(status.is_success(), "{path}: {status} {raw}");
    raw
}

async fn make_player(w: &World, name: &str) -> String {
    let raw = call(
        w,
        &w.ana,
        Method::POST,
        "/api/players",
        Some(json!({ "name": name })),
    )
    .await;
    let made: Value = serde_json::from_str(&raw).unwrap();
    made["id"].as_str().unwrap().to_owned()
}

fn format_body(timed: bool) -> Value {
    if timed {
        json!({ "timed": { "deuce": "golden_point", "draws_allowed": true } })
    } else {
        json!({ "sets": { "deuce": "advantage", "sets": "one", "deciding": "full_set" } })
    }
}

/// Create a match for Ana with the given player slots (`null` for free text).
async fn create_match(w: &World, timed: bool, players: Value) -> Made {
    let body = json!({
        "format": format_body(timed),
        "start": { "first_server": { "team": "a", "index": 0 }, "other_first_server": 0 },
        "teams": { "a": ["Ana", "Marta"], "b": ["Rui", "João"] },
        "players": players,
    });
    let raw = call(w, &w.ana, Method::POST, "/api/matches", Some(body)).await;
    let made: Value = serde_json::from_str(&raw).unwrap();
    Made {
        id: made["id"].as_str().unwrap().to_owned(),
        scorer: made["scorer_token"].as_str().unwrap().to_owned(),
        spectator: made["spectator_token"].as_str().unwrap().to_owned(),
    }
}

async fn play(w: &World, scorer: &str, commands: Vec<Value>) {
    let body = json!({
        "client_id": "c1", "batch": false, "base_revision": 0, "commands": commands,
    });
    let path = format!("/api/score/{scorer}/commands");
    let (status, raw) = send_raw(&w.app, req(Method::POST, &path, Some(body), &[])).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
}

fn points(team: &str, n: usize) -> Vec<Value> {
    (0..n)
        .map(|_| json!({ "kind": "point", "team": team }))
        .collect()
}

/// Pin the finish time of a recorded result, so the history order is stable.
async fn finish_at(pool: &SqlitePool, match_id: &str, at: i64) {
    sqlx::query("UPDATE match_results SET finished_at = ? WHERE match_id = ?")
        .bind(at)
        .bind(match_id)
        .execute(pool)
        .await
        .unwrap();
}

/// A tournament Ana ran, and her third place in it.
async fn add_placing(pool: &SqlitePool, owner: &str, player: &str) {
    sqlx::query(
        "INSERT INTO competitions (id, owner_user_id, name, kind, format, status, \
         spectator_token, created_at, started_at, finished_at) \
         VALUES ('ev-1', ?, 'Sunday cup', 'tournament', '{}', 'finished', 'ev-1-view', 1, 1500, 2500)",
    )
    .bind(owner)
    .bind(PLACED)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO placings (player_id, event_id, event_kind, place, place_to, field_size, \
         finished_at) VALUES (?, 'ev-1', 'tournament', 3, 4, 12, ?)",
    )
    .bind(player)
    .bind(PLACED)
    .execute(pool)
    .await
    .unwrap();
}

/// `who` claims the `slot` (team, position) of the match behind `spectator`; Ana approves it.
async fn claim(w: &World, who: &str, spectator: &str, slot: (&str, u8), approve: bool) {
    let target = json!({
        "kind": "match_slot", "spectator_token": spectator, "team": slot.0, "position": slot.1,
    });
    call(w, who, Method::POST, "/api/claims", Some(target)).await;
    if !approve {
        return;
    }
    let inbox = call(w, &w.ana, Method::GET, "/api/claims", None).await;
    let inbox: Value = serde_json::from_str(&inbox).unwrap();
    let id = inbox["items"][0]["id"].as_str().unwrap();
    let path = format!("/api/claims/{id}/approve");
    call(w, &w.ana, Method::POST, &path, None).await;
}

async fn world() -> (World, SqlitePool) {
    let (state, pool) = state().await;
    let (ana_id, ana) = fast_user(&state, "ana@x.test", "Ana").await;
    let app = app_from(&state, 1);
    let mut w = World {
        app,
        state,
        ana,
        ana_id,
        rui_id: String::new(),
        marta_id: String::new(),
    };
    let ana_player = make_player(&w, "Ana").await;
    w.rui_id = make_player(&w, "Rui").await;
    w.marta_id = make_player(&w, "Marta").await;
    make_player(&w, "João").await;
    let (_, rui_user) = fast_user(&w.state, "rui@x.test", "Rui Costa").await;
    let (_, marta_user) = fast_user(&w.state, "marta@x.test", "Marta Dias").await;

    let slots = |a1: &str, a2: Option<&str>, b1: &str| json!({ "a": [a1, a2], "b": [b1, null] });
    let win = create_match(&w, false, slots(&ana_player, Some(&w.marta_id), &w.rui_id)).await;
    // 6-6 in games, then a tie-break won 7-5.
    let mut won = Vec::new();
    for _ in 0..6 {
        won.extend(points("a", 4));
        won.extend(points("b", 4));
    }
    won.extend(points("b", 5));
    won.extend(points("a", 7));
    play(&w, &win.scorer, won).await;
    let loss = create_match(&w, false, slots(&ana_player, None, &w.rui_id)).await;
    play(&w, &loss.scorer, points("b", 24)).await;
    let draw = create_match(&w, true, slots(&ana_player, None, &w.rui_id)).await;
    play(&w, &draw.scorer, vec![json!({ "kind": "time_up" })]).await;
    finish_at(&pool, &win.id, THIRD).await;
    finish_at(&pool, &loss.id, SECOND).await;
    finish_at(&pool, &draw.id, FIRST).await;
    add_placing(&pool, &w.ana_id, &ana_player).await;

    let live = create_match(&w, false, json!({ "a": [ana_player, null] })).await;
    play(&w, &live.scorer, points("a", 3)).await;
    create_match(&w, true, json!({})).await;

    call(
        &w,
        &w.ana,
        Method::POST,
        &format!("/api/players/{ana_player}/link-me"),
        None,
    )
    .await;
    claim(&w, &rui_user, &win.spectator, ("b", 0), true).await;
    claim(&w, &marta_user, &win.spectator, ("a", 1), false).await;
    let archive = Some(json!({ "archived": true }));
    let path = format!("/api/players/{}", w.rui_id);
    call(&w, &w.ana, Method::PATCH, &path, archive).await;
    (w, pool)
}

async fn get(w: &World, path: &str) -> String {
    call(w, &w.ana, Method::GET, path, None).await
}

fn parse(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap()
}

#[tokio::test]
async fn owned_fixtures() {
    let (w, _pool) = world().await;
    check_my_matches(&w).await;
    check_players_list(&w).await;
    check_player_page(&w).await;
    check_history_page(&w).await;
}

async fn check_my_matches(w: &World) {
    let raw = get(w, "/api/me/matches").await;
    let list = parse(&raw);
    assert_eq!(list.as_array().unwrap().len(), 2, "{raw}");
    assert!(list[0]["scorer_token"].is_string() && list[0]["spectator_token"].is_string());
    let played = |m: &Value| !m["view"]["events"].as_array().unwrap().is_empty();
    assert!(list.as_array().unwrap().iter().any(played), "{raw}");
    check_json_clock(
        "my-matches.json",
        &raw,
        &["created_at", "last_activity_at", "at"],
    );
}

async fn check_players_list(w: &World) {
    let raw = get(w, "/api/players").await;
    let items = parse(&raw)["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 4, "{raw}");
    let by_name = |name: &str| items.iter().find(|p| p["name"] == name).unwrap().clone();
    assert_eq!(by_name("Ana")["link"]["is_me"], true);
    assert_eq!(by_name("Rui")["archived"], true);
    assert_eq!(by_name("Rui")["link"]["display_name"], "Rui Costa");
    assert_eq!(by_name("Rui")["link"]["is_me"], false);
    assert_eq!(by_name("Marta")["pending_claims"], 1);
    assert!(by_name("João")["link"].is_null());
    assert_eq!(by_name("Ana")["record"]["wins"], 1);
    check_json_clock("players-list.json", &raw, &["created_at", "linked_at"]);
}

async fn check_player_page(w: &World) {
    let list = parse(&get(w, "/api/players").await);
    let ana = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Ana")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let raw = get(w, &format!("/api/players/{ana}")).await;
    let page = parse(&raw);
    let outcomes: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes, ["win", "loss", "draw"], "{raw}");
    assert_eq!(page["placings"].as_array().unwrap().len(), 1);
    assert!(page["next"].is_null());
    check_json_clock("player-page.json", &raw, &["created_at", "linked_at"]);
}

async fn check_history_page(w: &World) {
    let raw = get(w, "/api/me/history?limit=2").await;
    let page = parse(&raw);
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{raw}");
    assert!(items[0]["winner"].is_string());
    assert!(
        items[0]["score"]["sets"][0]["tiebreak"].is_array(),
        "the win should end 7-6 with a tie-break: {raw}"
    );
    assert!(items[0]["players"]["a"][0].is_string());
    let next = page["next"].as_str().unwrap().to_owned();
    let last = items[1]["match_id"].as_str().unwrap();
    assert_eq!(next, format!("{SECOND}.{last}"), "{next}");
    // The cursor carries the last match's id, which the normaliser cannot see: number it as
    // that match's placeholder.
    let hidden = raw.replace(&next, &format!("{SECOND}.CURSOR"));
    let text = normalise_clock(&hidden, &[]);
    let placeholder = parse(&text)["items"][1]["match_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let text = text.replace("CURSOR", &placeholder);
    support::fixtures::check_text("history-page.json", &(pretty(&text) + "\n"));
}
