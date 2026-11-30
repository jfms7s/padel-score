//! The non-stop clock's routes.
//!
//! - `GET /api/time` → `{"now_ms"}`: the server's clock, for the phones' offset. No credential.
//! - `POST /api/events/{id}/clock` `{"action","slot"}` ([`ClockAction`]) → `EventDetail`. A
//!   [`SessionUser`] route like the other event routes: another user's event is 404, a refused
//!   tap a 409 with its code.
//!
//! Both responses carry `Cache-Control: no-store` and `Referrer-Policy: no-referrer`
//! ([`accounts::secret_headers`]): the event detail holds scorer tokens, and a cached time is
//! wrong.

use axum::Router;
use axum::extract::State;
use axum::response::Json;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::accounts;
use crate::accounts::auth::SessionUser;
use crate::api::{ApiError, ApiJson, ApiPath};
use crate::competitions::non_stop::clock::ClockAction;
use crate::competitions::view::{EventDetail, event_detail};
use crate::hub::Changes;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/time", get(time))
        .route("/api/events/{id}/clock", post(clock))
        .layer(axum::middleware::map_response(accounts::secret_headers))
}

#[derive(Debug, Serialize)]
struct Time {
    now_ms: i64,
}

async fn time() -> Json<Time> {
    Json(Time {
        now_ms: crate::clock::now_ms(),
    })
}

#[derive(Debug, Deserialize)]
struct ClockRequest {
    action: ClockAction,
    slot: u32,
}

async fn clock(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<ClockRequest>,
) -> Result<Json<EventDetail>, ApiError> {
    let owner = &user.user.id;
    state
        .store
        .clock_action(owner, &id, body.action, body.slot, crate::clock::now_ms())
        .await?;
    state.clock_wake.notify_one();
    state.hub.apply(Changes::new().event(&id).user(owner));
    Ok(Json(
        event_detail(&state.store, owner, &id, &state.court_phones)
            .await?
            .ok_or(ApiError::NotFound)?,
    ))
}
