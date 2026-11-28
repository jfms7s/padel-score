//! Generates the web's account fixtures (`web/src/lib/fixtures/`: setup, sign-in, `me`, invites
//! and admin answers) from the server's real HTTP answers. Rerun with `UPDATE_FIXTURES=1` to
//! rewrite them.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use axum::http::{Method, StatusCode};
use padel_score_server::accounts::init_setup_code;
use padel_score_server::api::now;
use serde_json::{Value, json};
use support::fixtures::{check_json, check_json_clock, pin_int};
use support::{
    PASSWORD, app_from, as_session, create_invite, invited_user, req, send_raw, state, with_admin,
};

const ADMIN: &str = "ana@example.test";
const USER: &str = "rui@example.test";
const TIMES: &[&str] = &["created_at", "expires_at"];

/// The first admin "Ana" and the invited user "Rui": (state, app, Ana's session, Rui's id, Rui's session).
async fn ana_and_rui() -> (
    padel_score_server::AppState,
    axum::Router,
    String,
    String,
    String,
) {
    let (state, _pool) = state().await;
    let code = init_setup_code(&state).await.unwrap().unwrap();
    let app = app_from(&state, 1);
    let body = json!({
        "setup_code": code, "email": ADMIN, "display_name": "Ana", "password": PASSWORD,
    });
    let (status, _) = send_raw(&app, req(Method::POST, "/api/setup", Some(body), &[])).await;
    assert_eq!(status, StatusCode::CREATED);
    // Sign in again to get Ana's session (setup's cookie is not exposed by `send_raw`).
    let res = support::login(&app, ADMIN, PASSWORD).await;
    assert_eq!(res.status, StatusCode::OK);
    let ana = res.session(&state).unwrap();
    let (rui_id, rui) = invited_user(&state, &app, &ana, USER, "Rui").await;
    (state, app, ana, rui_id, rui)
}

/// Assert that the integer `key` in `raw` is within `lo..=hi`, then replace it by `value`.
fn pin_within(raw: &str, key: &str, lo: i64, hi: i64, value: i64) -> String {
    let v: Value = serde_json::from_str(raw).unwrap();
    let got = v[key].as_i64().unwrap();
    assert!((lo..=hi).contains(&got), "{key} {got} not in {lo}..={hi}");
    pin_int(raw, key, value)
}

#[tokio::test]
async fn setup_status() {
    let (state, _pool) = state().await;
    let code = init_setup_code(&state).await.unwrap().unwrap();
    let app = app_from(&state, 1);
    let (status, raw) = send_raw(&app, req(Method::GET, "/api/setup", None, &[])).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    check_json("setup-status-needed.json", &raw, &[]);

    let body = |password: &str, code: &str| json!({ "setup_code": code, "email": ADMIN, "display_name": "Ana", "password": password });
    let (status, raw) = send_raw(
        &app,
        req(
            Method::POST,
            "/api/setup",
            Some(body(PASSWORD, "AAAA-AAAA")),
            &[],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{raw}");
    check_json("setup-403-forbidden.json", &raw, &[]);

    let (status, raw) = send_raw(
        &app,
        req(Method::POST, "/api/setup", Some(body("short", &code)), &[]),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{raw}");
    check_json("setup-422-validation.json", &raw, &[]);

    let (status, raw) = send_raw(
        &app,
        req(Method::POST, "/api/setup", Some(body(PASSWORD, &code)), &[]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{raw}");
    let (status, raw) = send_raw(&app, req(Method::GET, "/api/setup", None, &[])).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    check_json("setup-status-done.json", &raw, &[]);

    let (status, raw) = send_raw(
        &app,
        req(Method::POST, "/api/setup", Some(body(PASSWORD, &code)), &[]),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    check_json("setup-409-done.json", &raw, &[]);
}

#[tokio::test]
async fn login_refusals() {
    let (_state, app, _ana, _rui_id, _rui) = ana_and_rui().await;
    let wrong = || {
        req(
            Method::POST,
            "/api/auth/login",
            Some(json!({ "email": USER, "password": "wrong password" })),
            &[],
        )
    };
    // The limiter's window opens at this first failure; argon2 verifies make the rest slow.
    let window_opened = now();
    let (status, raw) = send_raw(&app, wrong()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{raw}");
    check_json("login-401-invalid-credentials.json", &raw, &[]);
    // The email limiter allows 5 failures a minute; the first one is spent above.
    for _ in 0..4 {
        assert_eq!(send_raw(&app, wrong()).await.0, StatusCode::UNAUTHORIZED);
    }
    let (status, raw) = send_raw(&app, wrong()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{raw}");
    let elapsed = now() - window_opened;
    let raw = pin_within(&raw, "retry_after_secs", 60 - elapsed - 1, 60, 60);
    check_json("login-429-too-many.json", &raw, &[]);
}

#[tokio::test]
async fn me_answers() {
    let (state, app, ana, _rui_id, rui) = ana_and_rui().await;
    let (status, raw) = send_raw(
        &app,
        as_session(&state, &ana, Method::GET, "/api/auth/me", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    check_json("me-admin.json", &raw, &[]);
    let (status, raw) = send_raw(
        &app,
        as_session(&state, &rui, Method::GET, "/api/auth/me", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    check_json("me-user.json", &raw, &[]);
    let (status, raw) = send_raw(&app, req(Method::GET, "/api/auth/me", None, &[])).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{raw}");
    check_json("auth-401-unauthorized.json", &raw, &[]);
}

#[tokio::test]
async fn invites() {
    let (state, _pool, app, _admin_id, ana) = with_admin().await;
    let (status, raw) = send_raw(
        &app,
        as_session(&state, &ana, Method::POST, "/api/invites", None),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{raw}");
    check_json_clock("invite-created.json", &raw, TIMES);
    let url = serde_json::from_str::<Value>(&raw).unwrap()["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let code = support::fragment_code(&url);

    let lookup = |code: &str| {
        req(
            Method::POST,
            "/api/invites/lookup",
            Some(json!({ "code": code })),
            &[],
        )
    };
    let (status, raw) = send_raw(&app, lookup(&code)).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    check_json_clock("invite-lookup.json", &raw, TIMES);
    let (status, raw) = send_raw(&app, lookup("not-an-invite")).await;
    assert_eq!(status, StatusCode::GONE, "{raw}");
    check_json("invite-410-invalid.json", &raw, &[]);

    // The first admin's email is taken: accepting with it is refused.
    let (status, raw) = send_raw(
        &app,
        req(
            Method::POST,
            "/api/invites/accept",
            Some(json!({
                "code": code, "email": support::ADMIN, "display_name": "Impostor", "password": PASSWORD,
            })),
            &[],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    check_json("invite-accept-409-email-taken.json", &raw, &[]);
}

#[tokio::test]
async fn invites_list() {
    let (state, _pool, app, _admin_id, ana) = with_admin().await;
    // Oldest: used by Rui. Then one to revoke, then an active one (the list is newest first).
    invited_user(&state, &app, &ana, USER, "Rui").await;
    let (revoked, _) = create_invite(&state, &app, &ana).await;
    create_invite(&state, &app, &ana).await;
    let res = support::send(
        &app,
        as_session(
            &state,
            &ana,
            Method::DELETE,
            &format!("/api/invites/{revoked}"),
            None,
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.body);
    let (status, raw) = send_raw(
        &app,
        as_session(&state, &ana, Method::GET, "/api/invites", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let list: Value = serde_json::from_str(&raw).unwrap();
    let statuses: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["active", "revoked", "used"]);
    check_json_clock("invites-list.json", &raw, TIMES);
}

#[tokio::test]
async fn admin_answers() {
    let (state, app, ana, rui_id, rui) = ana_and_rui().await;
    let (status, raw) = send_raw(
        &app,
        as_session(&state, &rui, Method::GET, "/api/admin/users", None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{raw}");
    check_json("admin-403-forbidden.json", &raw, &[]);
    let (status, raw) = send_raw(
        &app,
        as_session(&state, &ana, Method::GET, "/api/admin/users", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    check_json_clock("admin-users.json", &raw, TIMES);
    let (status, raw) = send_raw(
        &app,
        as_session(
            &state,
            &ana,
            Method::POST,
            &format!("/api/admin/users/{rui_id}/reset-link"),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{raw}");
    check_json_clock("reset-link-created.json", &raw, TIMES);
}
