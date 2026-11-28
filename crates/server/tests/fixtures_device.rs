//! Generates the web's device fixtures (`web/src/lib/fixtures/device-*.json`, `devices-list.json`)
//! and the watch's device-flow samples (`device-start.json`, `device-token-*.json`, same folder)
//! from the server's real HTTP answers. Rerun with `UPDATE_FIXTURES=1` to rewrite them.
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
use padel_score_server::api::now;
use serde_json::{Value, json};
use support::fixtures::{check_json, check_json_clock, pin_int};
use support::{as_device, as_session, send_raw, with_admin};

const WATCH: &str = "Galaxy Watch 7";
const TIMES: &[&str] = &["created_at", "last_used_at"];

/// A request as the watch sends it: JSON, no browser headers, no cookie.
fn watch_post(path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// `POST /api/device/start` for `name`: `(raw answer, device_code, user_code)`.
async fn start(app: &Router, name: &str) -> (String, String, String) {
    let (status, raw) = send_raw(
        app,
        watch_post("/api/device/start", json!({ "device_name": name })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let v: Value = serde_json::from_str(&raw).unwrap();
    let get = |k: &str| v[k].as_str().unwrap().to_owned();
    (raw.clone(), get("device_code"), get("user_code"))
}

async fn poll(app: &Router, device_code: &str) -> (StatusCode, String) {
    send_raw(
        app,
        watch_post("/api/device/token", json!({ "device_code": device_code })),
    )
    .await
}

async fn decide(
    state: &AppState,
    app: &Router,
    session: &str,
    user_code: &str,
    verb: &str,
) -> (StatusCode, String) {
    let path = format!("/api/device/{user_code}/{verb}");
    send_raw(app, as_session(state, session, Method::POST, &path, None)).await
}

/// Assert that the integer `key` in `raw` is within `lo..=hi`, then replace it by `value`.
fn pin_within(raw: &str, key: &str, lo: i64, hi: i64, value: i64) -> String {
    let v: Value = serde_json::from_str(raw).unwrap();
    let got = v[key].as_i64().unwrap();
    assert!((lo..=hi).contains(&got), "{key} {got} not in {lo}..={hi}");
    pin_int(raw, key, value)
}

#[tokio::test]
async fn device_start_and_poll_answers() {
    let (state, pool, app, _admin_id, ana) = with_admin().await;
    let (raw, device_code, user_code) = start(&app, WATCH).await;
    check_json("device-start.json", &raw, &[]);

    // Pending on the first poll, slow_down when polled again at once.
    let (status, raw) = poll(&app, &device_code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    check_json("device-token-pending.json", &raw, &[]);
    let (status, raw) = poll(&app, &device_code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    check_json("device-token-slow-down.json", &raw, &[]);

    // Approved: the token, once.
    let (status, _) = decide(&state, &app, &ana, &user_code, "approve").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    sqlx::query("UPDATE device_codes SET last_polled_at = last_polled_at - 5")
        .execute(&pool)
        .await
        .unwrap();
    let (status, raw) = poll(&app, &device_code).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    check_json("device-token-200.json", &raw, &[]);

    // Denied.
    let (_, device_code, user_code) = start(&app, WATCH).await;
    let (status, _) = decide(&state, &app, &ana, &user_code, "deny").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, raw) = poll(&app, &device_code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    check_json("device-token-denied.json", &raw, &[]);

    // Expired.
    let (_, device_code, _) = start(&app, WATCH).await;
    sqlx::query("UPDATE device_codes SET expires_at = expires_at - 601")
        .execute(&pool)
        .await
        .unwrap();
    let (status, raw) = poll(&app, &device_code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    check_json("device-token-expired.json", &raw, &[]);
}

#[tokio::test]
async fn device_token_429() {
    let (_state, _pool, app, _admin_id, _ana) = with_admin().await;
    // The token limiter allows 300 polls a minute per address; the window opens at the first.
    let window_opened = now();
    for _ in 0..300 {
        let (status, _) = poll(&app, "no-such-device-code").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, raw) = poll(&app, "no-such-device-code").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{raw}");
    let elapsed = now() - window_opened;
    let raw = pin_within(&raw, "retry_after_secs", 60 - elapsed - 1, 60, 60);
    check_json("device-token-429.json", &raw, &[]);
}

#[tokio::test]
async fn device_page_answers() {
    let (state, _pool, app, _admin_id, ana) = with_admin().await;
    let (_, _, user_code) = start(&app, WATCH).await;
    let path = format!("/api/device/{user_code}");
    let (status, raw) = send_raw(&app, as_session(&state, &ana, Method::GET, &path, None)).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["device_name"], json!(WATCH));
    let raw = pin_within(&raw, "created_secs_ago", 0, 2, 0);
    let raw = pin_within(&raw, "expires_in_secs", 598, 600, 600);
    check_json("device-lookup.json", &raw, &[]);

    let (status, _) = decide(&state, &app, &ana, &user_code, "approve").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, raw) = decide(&state, &app, &ana, &user_code, "approve").await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    check_json("device-409-used.json", &raw, &[]);

    let (status, raw) = send_raw(
        &app,
        as_session(&state, &ana, Method::GET, "/api/device/ZZZZ-ZZZZ", None),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{raw}");
    check_json("device-404-not-found.json", &raw, &[]);
}

#[tokio::test]
async fn devices_list() {
    let (state, _pool, app, _admin_id, ana) = with_admin().await;
    // The list is newest first: sign the used watch in first so it comes second.
    let mut tokens = Vec::new();
    for name in [WATCH, "Pixel Watch"] {
        let (_, device_code, user_code) = start(&app, name).await;
        let (status, _) = decide(&state, &app, &ana, &user_code, "approve").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, raw) = poll(&app, &device_code).await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        tokens.push(v["access_token"].as_str().unwrap().to_owned());
    }
    // Only the first device signed in (the Galaxy) is used.
    let (status, raw) = send_raw(
        &app,
        as_device(&tokens[0], Method::GET, "/api/me/matches", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let (status, raw) = send_raw(
        &app,
        as_session(&state, &ana, Method::GET, "/api/me/devices", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let list: Value = serde_json::from_str(&raw).unwrap();
    let names: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Pixel Watch", WATCH]);
    assert!(list[0].get("last_used_at").is_none(), "{raw}");
    assert!(list[1]["last_used_at"].is_i64(), "{raw}");
    check_json_clock("devices-list.json", &raw, TIMES);
}
