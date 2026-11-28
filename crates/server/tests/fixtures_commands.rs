//! Generates the web's match and command fixtures (`web/src/lib/fixtures/`) from the server's
//! real HTTP answers. Rerun with `UPDATE_FIXTURES=1` to rewrite them.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use padel_score_server::AppState;
use serde_json::{Value, json};
use support::fixtures::{check_json, check_text, normalise};
use support::{Sse, app_from, as_session, fast_user, req, send_raw, state};

struct Created {
    scorer: String,
    spectator: String,
    body: String,
}

fn new_match_body() -> Value {
    json!({
        "format": { "sets": { "deuce": "golden_point", "sets": "best_of_3", "deciding": "super_tie_break" } },
        "start": { "first_server": { "team": "a", "index": 0 }, "other_first_server": 0 },
        "teams": { "a": ["Ana", "Rui"], "b": ["João", "Marta"] },
    })
}

async fn setup() -> (AppState, Router, String) {
    let (state, _pool) = state().await;
    let (_, session) = fast_user(&state, "ana@x.test", "Ana").await;
    let app = app_from(&state, 1);
    (state, app, session)
}

async fn create(
    state: &AppState,
    app: &Router,
    session: &str,
    body: Value,
) -> (StatusCode, String) {
    send_raw(
        app,
        as_session(state, session, Method::POST, "/api/matches", Some(body)),
    )
    .await
}

async fn create_ok(state: &AppState, app: &Router, session: &str) -> Created {
    let (status, body) = create(state, app, session, new_match_body()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    Created {
        scorer: v["scorer_token"].as_str().unwrap().to_owned(),
        spectator: v["spectator_token"].as_str().unwrap().to_owned(),
        body,
    }
}

fn point(team: &str) -> Value {
    json!({ "kind": "point", "team": team })
}

fn live(client_id: &str, commands: Vec<Value>) -> Value {
    json!({ "client_id": client_id, "batch": false, "base_revision": 0, "commands": commands })
}

async fn post(app: &Router, token: &str, tail: &str, body: Value) -> (StatusCode, String) {
    send_raw(
        app,
        req(
            Method::POST,
            &format!("/api/score/{token}/{tail}"),
            Some(body),
            &[],
        ),
    )
    .await
}

#[tokio::test]
async fn create_response() {
    let (state, app, session) = setup().await;
    let created = create_ok(&state, &app, &session).await;
    check_json("create-response.json", &created.body, &[]);
}

#[tokio::test]
async fn create_422_invalid_match() {
    let (state, app, session) = setup().await;
    let mut body = new_match_body();
    body["format"]["sets"]["sets"] = json!("one");
    let (status, raw) = create(&state, &app, &session, body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{raw}");
    check_json("create-422-invalid-match.json", &raw, &[]);
}

#[tokio::test]
async fn commands_400_bad_request() {
    let (state, app, session) = setup().await;
    let m = create_ok(&state, &app, &session).await;
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/score/{}/commands", m.scorer))
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{\"client_id\":"))
        .unwrap();
    let (status, raw) = send_raw(&app, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    check_json("commands-400-bad-request.json", &raw, &[]);
}

#[tokio::test]
async fn commands_400_invalid() {
    let (state, app, session) = setup().await;
    let m = create_ok(&state, &app, &session).await;
    let (status, raw) = post(&app, &m.scorer, "commands", live("c1", vec![])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    check_json("commands-400-invalid.json", &raw, &[]);
}

#[tokio::test]
async fn commands_409_conflict() {
    let (state, app, session) = setup().await;
    let m = create_ok(&state, &app, &session).await;
    let (status, raw) = post(&app, &m.scorer, "commands", live("c1", vec![point("a")])).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    // A point and its undo: revision 2, head_seq 2, one effective event.
    let two = live(
        "c2",
        vec![point("b"), json!({ "kind": "undo", "target_seq": 2 })],
    );
    let (status, raw) = post(&app, &m.scorer, "commands", two).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    // An offline batch based on the first revision is stale.
    let stale = json!({
        "client_id": "c3", "batch": true, "base_revision": 1, "commands": [point("b")],
    });
    let (status, raw) = post(&app, &m.scorer, "commands", stale).await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    check_json("commands-409-conflict.json", &raw, &["at"]);
}

#[tokio::test]
async fn commands_422_not_timed() {
    let (state, app, session) = setup().await;
    let m = create_ok(&state, &app, &session).await;
    let body = live("c1", vec![json!({ "kind": "time_up" })]);
    let (status, raw) = post(&app, &m.scorer, "commands", body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{raw}");
    check_json("commands-422-not-timed.json", &raw, &[]);
}

#[tokio::test]
async fn commands_422_rejected() {
    let (state, app, session) = setup().await;
    let m = create_ok(&state, &app, &session).await;
    // Team a wins both sets to love (golden point: four points a game, 24 a set).
    let win = live("c1", (0..48).map(|_| point("a")).collect());
    let (status, raw) = post(&app, &m.scorer, "commands", win).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let (status, raw) = post(&app, &m.scorer, "commands", live("c2", vec![point("a")])).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{raw}");
    check_json("commands-422-rejected.json", &raw, &[]);
}

#[tokio::test]
async fn commands_spectator_token() {
    let (state, app, session) = setup().await;
    let m = create_ok(&state, &app, &session).await;
    let (status, raw) = post(&app, &m.spectator, "commands", live("c1", vec![point("a")])).await;
    let wrapped = format!("{{\"status\":{},\"body\":{}}}", status.as_u16(), raw);
    check_json("commands-spectator-token.json", &wrapped, &[]);
}

#[tokio::test]
async fn replace_200() {
    let (state, app, session) = setup().await;
    let m = create_ok(&state, &app, &session).await;
    for (client_id, team) in [("c1", "a"), ("c2", "b")] {
        let (status, raw) = post(
            &app,
            &m.scorer,
            "commands",
            live(client_id, vec![point(team)]),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{raw}");
    }
    // "Keep mine": drop everything after seq 0 and play two points for b instead.
    let replace = json!({
        "client_id": "r1", "base_revision": 2, "base_seq": 0, "commands": [point("b"), point("b")],
    });
    let (status, raw) = post(&app, &m.scorer, "replace", replace).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    check_json("replace-200.json", &raw, &["at"]);
}

#[tokio::test]
async fn stream_state() {
    let (state, app, session) = setup().await;
    let m = create_ok(&state, &app, &session).await;
    let request = req(
        Method::GET,
        &format!("/api/score/{}/stream", m.scorer),
        None,
        &[],
    );
    let mut sse = Sse::open(&app, request).await;
    while !sse.buf.contains("\n\n") {
        let chunk = sse.chunk().await.expect("stream ended");
        sse.buf.push_str(&chunk);
    }
    let end = sse.buf.find("\n\n").unwrap() + 2;
    let frame = &sse.buf[..end];
    assert!(frame.starts_with("event: state\ndata: "), "{frame}");
    check_text("stream-state.txt", &normalise(frame, &[]));
}

#[tokio::test]
async fn not_found_404() {
    let (_state, app, _session) = setup().await;
    let request = req(Method::GET, "/api/score/no-such-token", None, &[]);
    let (status, raw) = send_raw(&app, request).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{raw}");
    check_json("not-found-404.json", &raw, &[]);
}
