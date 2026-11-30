//! Shared HTTP helpers: the [`ApiError`] type and its JSON responses, the [`ApiJson`] and
//! [`ApiPath`] extractors, command-outcome publishing and responding (`run_detached`,
//! `respond`), the SSE helpers (`sse`, `until_either`, `detached_reread`) and the body
//! limit.
//!
//! The match routes are in [`crate::matches::api`]; the coordinator's `/api/events*` routes are in
//! [`crate::competitions::api::events`]. [`now`] re-exports the clock for the handlers.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, FromRequestParts, Path, Request};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Json, Response};
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::AppState;
use crate::competitions::view::event_id_of_match;
use crate::hub::Changes;
use crate::matches::commands::{CommandOutcome, Executed, MatchView, view_of};
use crate::matches::store::{Store, StoreError};

/// The largest request body accepted, in bytes.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// How often an idle SSE stream sends a keep-alive comment.
pub const KEEP_ALIVE: Duration = Duration::from_secs(10);

/// The longest a stream's store re-read may take before the stream ends instead.
pub const REREAD_TIMEOUT: Duration = Duration::from_secs(5);

pub use crate::clock::now;

// Kept for the integration tests (padel_score_server::api::CreateMatchRequest).
pub use crate::matches::api::CreateMatchRequest;

#[derive(Debug)]
pub enum ApiError {
    NotFound,
    BadRequest,
    MethodNotAllowed,
    PayloadTooLarge,
    InvalidMatch(String),
    /// 401: no credential, or one that is unknown, expired, revoked or a disabled user's.
    Unauthorized,
    /// 401 `invalid_credentials`: a sign-in or password check failed. One answer for an unknown
    /// email, a wrong password and a disabled user, so none can be told apart.
    InvalidCredentials,
    /// 403: signed in but not allowed (a device token on a session-only route, a non-admin on an
    /// admin route, or a cross-site unsafe request carrying the session cookie).
    Forbidden,
    /// 429 with `Retry-After: {retry_after}` seconds.
    TooMany {
        retry_after: u64,
    },
    /// 409, with the snake_case code from [`StoreError::Conflict`].
    Conflict(&'static str),
    /// 410, with a snake_case code: a secret code (an invite, a reset link) that cannot be used.
    /// One answer for every reason, so a code's state cannot be probed.
    Gone(&'static str),
    /// 422: the named request field fails its policy.
    Validation {
        field: &'static str,
    },
    /// 403 `history_private`: the player's combined history is not shared with the caller.
    HistoryPrivate,
    /// 422 `invalid_player`: a player name that is blank or too long.
    InvalidPlayer,
    /// 422 `invalid_score`: a typed final score the engine refuses, with the reason.
    InvalidScore(padel_scoring::InvalidScore),
    Internal,
}

/// Log an unexpected failure and hide it behind a 500.
pub(crate) fn internal(e: impl std::fmt::Display) -> ApiError {
    tracing::error!(error = %e, "request failed");
    ApiError::Internal
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound => ApiError::NotFound,
            StoreError::InvalidRules(_) | StoreError::InvalidTeams => {
                ApiError::InvalidMatch(e.to_string())
            }
            StoreError::InvalidPlayers(msg) => ApiError::InvalidMatch(msg.to_owned()),
            StoreError::InvalidPlayerName => ApiError::InvalidPlayer,
            StoreError::Conflict(code) => ApiError::Conflict(code),
            StoreError::InvalidField(field) => ApiError::Validation { field },
            StoreError::InvalidScore(e) => ApiError::InvalidScore(e),
            StoreError::Corrupt(_) | StoreError::Db(_) => internal(e),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, body) = match self {
            ApiError::NotFound => (StatusCode::NOT_FOUND, json!({ "error": "not_found" })),
            ApiError::BadRequest => (StatusCode::BAD_REQUEST, json!({ "error": "bad_request" })),
            ApiError::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                json!({ "error": "method_not_allowed" }),
            ),
            ApiError::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({ "error": "payload_too_large" }),
            ),
            ApiError::InvalidMatch(message) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": "invalid_match", "message": message }),
            ),
            ApiError::Unauthorized => {
                (StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }))
            }
            ApiError::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                json!({ "error": "invalid_credentials" }),
            ),
            ApiError::Forbidden => (StatusCode::FORBIDDEN, json!({ "error": "forbidden" })),
            ApiError::HistoryPrivate => {
                (StatusCode::FORBIDDEN, json!({ "error": "history_private" }))
            }
            ApiError::TooMany { retry_after } => {
                let body = json!({ "error": "too_many_requests", "retry_after_secs": retry_after });
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    [(header::RETRY_AFTER, retry_after.to_string())],
                    Json(body),
                )
                    .into_response();
            }
            ApiError::Conflict(code) => (StatusCode::CONFLICT, json!({ "error": code })),
            ApiError::Gone(code) => (StatusCode::GONE, json!({ "error": code })),
            ApiError::Validation { field } => (
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": "validation", "field": field }),
            ),
            ApiError::InvalidPlayer => (
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": "invalid_player" }),
            ),
            ApiError::InvalidScore(reason) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": "invalid_score", "reason": reason }),
            ),
            ApiError::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "error": "internal" }),
            ),
        };
        (status, Json(body)).into_response()
    }
}

/// `Json<T>` whose rejection is a JSON body: 413 over the body limit, 400 for anything else
/// (malformed JSON, the wrong shape, a missing content type).
pub struct ApiJson<T>(pub T);

impl<T, S> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(ApiJson(value)),
            Err(rejection) => Err(json_rejection(&rejection)),
        }
    }
}

fn json_rejection(rejection: &JsonRejection) -> ApiError {
    if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::PayloadTooLarge
    } else {
        ApiError::BadRequest
    }
}

/// `Path<T>` whose rejection (e.g. a segment that is not valid UTF-8 once decoded) is a JSON 400.
pub struct ApiPath<T>(pub T);

impl<T, S> FromRequestParts<S> for ApiPath<T>
where
    T: DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Path::<T>::from_request_parts(parts, state)
            .await
            .map(|Path(value)| ApiPath(value))
            .map_err(|_| ApiError::BadRequest)
    }
}

/// The JSON 405 for a wrong method on a defined route.
pub async fn method_not_allowed() -> ApiError {
    ApiError::MethodNotAllowed
}

/// The match's view as stored right now, read in one transaction.
pub(crate) async fn current_view(store: &Store, match_id: &str) -> Result<MatchView, ApiError> {
    let (m, events) = store.snapshot(match_id).await?.ok_or(ApiError::NotFound)?;
    view_of(&m, &events).map_err(|e| internal(format!("match {match_id} does not replay: {e}")))
}

/// Run a command and its publish on their own task, then serve the outcome.
///
/// Drop safety: axum drops a request's future when the client goes away (a phone losing signal
/// mid-tap). If that happened after the command's `tx.commit()` but before the publish, the
/// command would be stored yet never reach the streams, and the client's resend would come back
/// `Replayed`. Spawning makes commit-then-publish run to completion whatever happens to the
/// request; dropping the `JoinHandle` detaches the task, it does not cancel it.
///
/// `owner` is the match's owner, whose list streams hear of the change too. The streams of any
/// match the command made an event withdraw ([`Executed::withdrawn`]) are closed first, on the
/// same task, so a dropped request cannot leave them open either.
pub(crate) async fn run_detached<F>(
    state: &AppState,
    match_id: String,
    owner: Option<String>,
    work: F,
) -> Result<Response, ApiError>
where
    F: Future<Output = Result<Executed, StoreError>> + Send + 'static,
{
    let task_state = state.clone();
    let outcome = tokio::spawn(async move {
        let Executed { outcome, withdrawn } = work.await?;
        // A bracket correction withdrew these matches: end their streams, as redraw and
        // decide do, so no fence or court phone keeps showing a match that is gone.
        let closed = withdrawn
            .iter()
            .fold(Changes::new(), |changes, id| changes.closed(id));
        task_state.hub.apply(closed);
        publish(&task_state, &match_id, owner.as_deref(), &outcome).await;
        Ok::<_, StoreError>(outcome)
    })
    .await
    .map_err(internal)??;
    respond(&outcome)
}

/// Tell the match's streams about an outcome that changed (or may have changed) the match.
///
/// - `Applied`: publish the new view.
/// - A replayed 200: the first request applied, but its publish may have been lost (see
///   [`run_detached`]; e.g. a server restart in between). Publish the *current* view as belt and
///   braces; streams drop it by revision if they already have it.
/// - Conflict, locked, rejection, invalid, replayed non-200: nothing changed, nothing to
///   publish.
///
/// The owner's list streams, and for an event match its event's streams, are told whenever the
/// match's streams are ([`match_changed`]): they re-read, which also picks up a match that has
/// just finished.
async fn publish(state: &AppState, match_id: &str, owner: Option<&str>, outcome: &CommandOutcome) {
    let changed = matches!(
        outcome,
        CommandOutcome::Applied(_) | CommandOutcome::Replayed { status: 200, .. }
    );
    if changed {
        state.hub.apply(match_changed(state, match_id, owner).await);
    }
    match outcome {
        CommandOutcome::Applied(view) => state.hub.apply(Changes::new().view(view.clone())),
        CommandOutcome::Replayed { status: 200, .. } if state.hub.is_watched(match_id) => {
            // A failed read is already logged by `current_view`; the resend still succeeds.
            if let Ok(view) = current_view(&state.store, match_id).await {
                state.hub.apply(Changes::new().view(view));
            }
        }
        _ => {}
    }
}

/// The [`Changes`] for "this match changed": the owner's list streams, and the event's streams
/// when the match is an event match. An anonymous match is never an event match, so only an
/// owned one costs the (indexed) event lookup, and an anonymous one yields no changes.
pub(crate) async fn match_changed(
    state: &AppState,
    match_id: &str,
    owner: Option<&str>,
) -> Changes {
    let Some(owner) = owner else {
        return Changes::new();
    };
    let changes = Changes::new().user(owner);
    match event_id_of_match(&state.store, match_id).await {
        Ok(Some(event_id)) => changes.event(event_id),
        Ok(None) => changes,
        // The change is stored; an event stream misses one frame until its next change.
        Err(e) => {
            tracing::warn!(match_id, error = %e, "cannot look up the match's event");
            changes
        }
    }
}

/// Serve a command outcome: status and body come from [`CommandOutcome::to_http`] alone.
pub(crate) fn respond(outcome: &CommandOutcome) -> Result<Response, ApiError> {
    let (status, body) = outcome.to_http().map_err(internal)?;
    let status = StatusCode::from_u16(status).map_err(internal)?;
    Ok((status, [(header::CONTENT_TYPE, "application/json")], body).into_response())
}

/// An SSE response with the streams' keep-alive.
pub(crate) fn sse<S>(events: S) -> Response
where
    S: futures_util::Stream<Item = Result<Event, Infallible>> + Send + 'static,
{
    Sse::new(events)
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE))
        .into_response()
}

/// Resolves as soon as either future does.
pub(crate) async fn until_either(
    a: impl Future<Output = ()> + Send,
    b: impl Future<Output = ()> + Send,
) {
    tokio::select! {
        () = a => {}
        () = b => {}
    }
}

/// A stream's store re-read, run on its own task and bounded by [`REREAD_TIMEOUT`]; `None`
/// ends the stream (a failed read, already logged, or one that timed out, logged here).
///
/// Its own task because hyper stops polling the body of a client that is not reading: a read
/// paused inside the body would keep its pool connection (or its place in the pool's queue) for
/// as long as the client stalls. On a task the read finishes, or times out, and lets go of the
/// connection whatever the body does.
pub(crate) async fn detached_reread<T, F>(stream: &'static str, read: F) -> Option<T>
where
    T: Send + 'static,
    F: Future<Output = Result<T, ApiError>> + Send + 'static,
{
    let task = tokio::spawn(tokio::time::timeout(REREAD_TIMEOUT, read));
    match task.await {
        Ok(Ok(result)) => result.ok(),
        Ok(Err(_)) => {
            tracing::warn!(stream, timeout = ?REREAD_TIMEOUT, "stream re-read timed out, ending stream");
            None
        }
        Err(e) => {
            tracing::warn!(stream, error = %e, "stream re-read task failed, ending stream");
            None
        }
    }
}
