//! Generates the watch's owned-match samples (`me-matches.json`, `me-matches-stream.txt`,
//! `me-match-stream.txt` in `web/src/lib/fixtures/`) from the server's real HTTP answers, as the
//! watch sees them (device bearer). Rerun with `UPDATE_FIXTURES=1` to rewrite them.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use axum::Router;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use support::fixtures::{check_json_clock, check_text, normalise_clock};
use support::{
    Sse, app_from, as_device, as_session, device_token, fast_user, req, send_raw, state,
};

const TIMES: &[&str] = &["created_at", "last_activity_at", "at"];

/// An owned match with one point played; returns (app, device token, match id).
async fn setup() -> (Router, String, String) {
    let (state, _pool) = state().await;
    let (user_id, session) = fast_user(&state, "ana@x.test", "Ana").await;
    let app = app_from(&state, 1);
    let body = json!({
        "format": { "sets": { "deuce": "golden_point", "sets": "best_of_3", "deciding": "super_tie_break" } },
        "start": { "first_server": { "team": "a", "index": 0 }, "other_first_server": 0 },
        "teams": { "a": ["Ana", "Rui"], "b": ["João", "Marta"] },
    });
    let (status, raw) = send_raw(
        &app,
        as_session(&state, &session, Method::POST, "/api/matches", Some(body)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{raw}");
    let created: Value = serde_json::from_str(&raw).unwrap();
    let id = created["id"].as_str().unwrap().to_owned();
    let scorer = created["scorer_token"].as_str().unwrap();
    let commands = json!({
        "client_id": "c1", "batch": false, "base_revision": 0,
        "commands": [{ "kind": "point", "team": "a" }],
    });
    let (status, raw) = send_raw(
        &app,
        req(
            Method::POST,
            &format!("/api/score/{scorer}/commands"),
            Some(commands),
            &[],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let token = device_token(&state.store, &user_id).await;
    (app, token, id)
}

/// The first SSE frame of `path` as the watch receives it.
async fn first_frame(app: &Router, token: &str, path: &str, event: &str) -> String {
    let mut sse = Sse::open(app, as_device(token, Method::GET, path, None)).await;
    while !sse.buf.contains("\n\n") {
        let chunk = sse.chunk().await.expect("stream ended");
        sse.buf.push_str(&chunk);
    }
    let end = sse.buf.find("\n\n").unwrap() + 2;
    let frame = sse.buf[..end].to_owned();
    assert!(
        frame.starts_with(&format!("event: {event}\ndata: ")),
        "{frame}"
    );
    frame
}

fn assert_has_events(view: &Value) {
    let events = view["events"].as_array().unwrap();
    assert!(!events.is_empty());
    assert!(events[0].get("at").is_some(), "{view}");
}

#[tokio::test]
async fn me_matches_list() {
    let (app, token, id) = setup().await;
    let (status, raw) = send_raw(
        &app,
        as_device(&token, Method::GET, "/api/me/matches", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let list: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(list[0]["id"], json!(id));
    assert_has_events(&list[0]["view"]);
    check_json_clock("me-matches.json", &raw, TIMES);
}

#[tokio::test]
async fn me_matches_streams() {
    let (app, token, id) = setup().await;

    let frame = first_frame(&app, &token, "/api/me/matches/stream", "matches").await;
    let data = frame.lines().nth(1).unwrap().trim_start_matches("data: ");
    let list: Value = serde_json::from_str(data).unwrap();
    assert_has_events(&list[0]["view"]);
    check_text("me-matches-stream.txt", &normalise_clock(&frame, TIMES));

    let path = format!("/api/me/matches/{id}/stream");
    let frame = first_frame(&app, &token, &path, "state").await;
    let data = frame.lines().nth(1).unwrap().trim_start_matches("data: ");
    assert_has_events(&serde_json::from_str(data).unwrap());
    check_text("me-match-stream.txt", &normalise_clock(&frame, TIMES));
}
