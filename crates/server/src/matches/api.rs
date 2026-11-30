//! The match API and its live SSE streams.
//!
//! - `POST /api/matches` creates a match: 201 `{id, scorer_token, spectator_token}` with
//!   `Location: /s/{scorer_token}`. A signed-in caller owns it (see [`crate::matches::owned`]); anyone
//!   else creates an anonymous quick match.
//! - `GET /api/score/{token}` and `GET /api/view/{token}` return the `MatchView`.
//! - `POST /api/score/{token}/commands`, `/replace` and `/final` (a typed final score) run the
//!   command rules; their status and body come from [`CommandOutcome::to_http`] alone.
//! - `PUT /api/score/{token}/start` chooses who serves first, while the log is empty.
//! - `DELETE /api/score/{token}` deletes a match started by mistake: 204, or 409 `finished` /
//!   `event_match` ([`delete_unfinished`]). Its streams end and the owner's list drops it.
//! - `GET /api/score/{token}/stream` and `/api/view/{token}/stream` are SSE: the current view as
//!   event `state` at once, then one per applied command.
//!
//! `/api/score/*` takes only the scorer token; `/api/view/*` takes either. Both tokens see the
//! same `MatchView`, which never carries a token.

use std::convert::Infallible;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::sse::Event;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post, put};
use futures_util::StreamExt;
use padel_scoring::{Format, Start};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;

use crate::AppState;
use crate::accounts::auth::CurrentUser;
use crate::agenda::starting::{StartedFrom, create_match_from};
use crate::api::{
    ApiError, ApiJson, ApiPath, current_view, detached_reread, internal, match_changed, now,
    respond, run_detached, sse, until_either,
};
use crate::hub::{Changes, Subscription};
use crate::matches::commands::{
    Authority, CommandOutcome, CommandRequest, FinalRequest, MatchView, ReplaceRequest,
    apply_command_executed, delete_unfinished, record_final_executed, replace_from_executed,
    set_start,
};
use crate::matches::store::{NewMatch, Store, StoreError, StoredMatch, Teams};
use crate::players::PlayerSlots;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/matches", post(create_match))
        .route("/api/score/{token}", get(score).delete(delete_match))
        .route("/api/view/{token}", get(view))
        .route("/api/score/{token}/commands", post(commands))
        .route("/api/score/{token}/replace", post(replace))
        .route("/api/score/{token}/final", post(final_score))
        .route("/api/score/{token}/start", put(start))
        .route("/api/score/{token}/stream", get(score_stream))
        .route("/api/view/{token}/stream", get(view_stream))
}

#[derive(Debug, Deserialize)]
pub struct CreateMatchRequest {
    pub format: Format,
    pub start: Start,
    pub teams: Teams,
    #[serde(default)]
    pub players: PlayerSlots,
    /// What the match is started from (a board game): marks it played. Needs a signed-in caller.
    #[serde(default)]
    pub from: Option<StartedFrom>,
}

#[derive(Debug, Serialize)]
struct Created<'a> {
    id: &'a str,
    scorer_token: &'a str,
    spectator_token: &'a str,
}

/// Starting a match needs a signed-in caller (session or device), who owns it; anyone else is
/// 401. Matches created anonymously before this rule keep working by their tokens.
async fn create_match(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(req): ApiJson<CreateMatchRequest>,
) -> Result<Response, ApiError> {
    let owner = user.user.id;
    let new = NewMatch {
        format: req.format,
        start: req.start,
        teams: req.teams,
        owner_user_id: Some(owner.clone()),
        players: req.players,
    };
    let m = match &req.from {
        Some(from) => create_match_from(&state.store, new, from, now()).await?,
        None => state.store.create_match(new, now()).await?,
    };
    state.hub.apply(Changes::new().user(&owner));
    let location = format!("/s/{}", m.scorer_token);
    let body = Created {
        id: &m.id,
        scorer_token: &m.scorer_token,
        spectator_token: &m.spectator_token,
    };
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(body),
    )
        .into_response())
}

async fn by_scorer(store: &Store, token: &str) -> Result<StoredMatch, ApiError> {
    store
        .by_scorer_token(token)
        .await?
        .ok_or(ApiError::NotFound)
}

async fn by_either(store: &Store, token: &str) -> Result<StoredMatch, ApiError> {
    if let Some(m) = store.by_spectator_token(token).await? {
        return Ok(m);
    }
    by_scorer(store, token).await
}

async fn score(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
) -> Result<Json<MatchView>, ApiError> {
    let m = by_scorer(&state.store, &token).await?;
    Ok(Json(current_view(&state.store, &m.id).await?))
}

/// Delete the match, then end its streams and tell the owner's list streams. Spawned, like
/// [`run_detached`], so a client that goes away after the commit cannot skip the clean-up.
async fn delete_match(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let m = by_scorer(&state.store, &token).await?;
    let task_state = state.clone();
    tokio::spawn(async move {
        delete_unfinished(&task_state.store, &m).await?;
        let mut changes = Changes::new().closed(&m.id);
        if let Some(owner) = &m.owner_user_id {
            changes = changes.user(owner);
        }
        task_state.hub.apply(changes);
        Ok::<_, StoreError>(())
    })
    .await
    .map_err(internal)??;
    Ok(StatusCode::NO_CONTENT)
}

async fn view(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
) -> Result<Json<MatchView>, ApiError> {
    let m = by_either(&state.store, &token).await?;
    Ok(Json(current_view(&state.store, &m.id).await?))
}

async fn commands(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
    ApiJson(req): ApiJson<CommandRequest>,
) -> Result<Response, ApiError> {
    let m = by_scorer(&state.store, &token).await?;
    run_command(&state, m, req, Authority::Scorer).await
}

/// Apply a command request to `m` and serve the outcome: the one path behind both the scorer's
/// route and the owner's (`/api/me/matches/{id}/commands`), so their shapes and idempotency
/// are the same. `authority` is `Scorer` from the scorer's route and `Owner` from the owner's,
/// which a coordinator's lock does not stop.
pub(crate) async fn run_command(
    state: &AppState,
    m: StoredMatch,
    req: CommandRequest,
    authority: Authority,
) -> Result<Response, ApiError> {
    let store = state.store.clone();
    let (match_id, owner) = (m.id.clone(), m.owner_user_id.clone());
    run_detached(state, match_id, owner, async move {
        apply_command_executed(&store, &m, req, authority, now()).await
    })
    .await
}

async fn replace(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
    ApiJson(req): ApiJson<ReplaceRequest>,
) -> Result<Response, ApiError> {
    let m = by_scorer(&state.store, &token).await?;
    let store = state.store.clone();
    let (match_id, owner) = (m.id.clone(), m.owner_user_id.clone());
    run_detached(&state, match_id, owner, async move {
        replace_from_executed(&store, &m, req, Authority::Scorer, now()).await
    })
    .await
}

/// The court phone's typed final score. Unlike the coordinator's, its `base_revision` is
/// required: a typed score must not overwrite points it has not seen.
#[derive(Debug, Deserialize)]
struct ScorerFinalRequest {
    client_id: String,
    base_revision: i64,
    score: padel_scoring::FinalScore,
}

async fn final_score(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
    ApiJson(req): ApiJson<ScorerFinalRequest>,
) -> Result<Response, ApiError> {
    let m = by_scorer(&state.store, &token).await?;
    let req = FinalRequest {
        client_id: req.client_id,
        base_revision: Some(req.base_revision),
        score: req.score,
    };
    let store = state.store.clone();
    let (match_id, owner) = (m.id.clone(), m.owner_user_id.clone());
    run_detached(&state, match_id, owner, async move {
        record_final_executed(&store, &m, req, Authority::Scorer, now()).await
    })
    .await
}

#[derive(Debug, Deserialize)]
struct StartRequest {
    start: Start,
}

/// Choose who serves first. 200 with the view, published like a command's; 409
/// `already_started` once the log has a row; 409 `locked` with the view on a locked match,
/// the same body a command gets.
async fn start(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
    ApiJson(req): ApiJson<StartRequest>,
) -> Result<Response, ApiError> {
    let m = by_scorer(&state.store, &token).await?;
    let task_state = state.clone();
    // Spawned for the same drop safety as `run_detached`: a commit is always published.
    let result = tokio::spawn(async move {
        let result = set_start(&task_state.store, &m, req.start, Authority::Scorer, now()).await;
        if let Ok(view) = &result {
            let changed = match_changed(&task_state, &m.id, m.owner_user_id.as_deref()).await;
            task_state.hub.apply(changed);
            task_state.hub.apply(Changes::new().view(view.clone()));
        }
        result.map_err(|e| (e, m.id))
    })
    .await
    .map_err(internal)?;
    match result {
        Ok(view) => Ok(Json(view).into_response()),
        Err((StoreError::Conflict("locked"), match_id)) => respond(&CommandOutcome::Locked(
            current_view(&state.store, &match_id).await?,
        )),
        Err((e, _)) => Err(e.into()),
    }
}

async fn score_stream(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
) -> Result<Response, ApiError> {
    let m = by_scorer(&state.store, &token).await?;
    stream(state, m.id, std::future::pending()).await
}

async fn view_stream(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
) -> Result<Response, ApiError> {
    let m = by_either(&state.store, &token).await?;
    stream(state, m.id, std::future::pending()).await
}

/// The SSE stream of one match's views: event `state` with the current view at once, then one
/// per applied command. It ends on shutdown, when the match is purged, or when `end` resolves
/// (a signed-in stream's credential lapsing; the token routes pass a future that never does).
pub(crate) async fn stream(
    state: AppState,
    match_id: String,
    end: impl Future<Output = ()> + Send + 'static,
) -> Result<Response, ApiError> {
    // Subscribe before the first read so no publish can fall between the two.
    let subscription = state.hub.subscribe(&match_id);
    let first = current_view(&state.store, &match_id).await?;
    let watch = Watch {
        subscription,
        store: state.store.clone(),
        match_id,
        pending: Some(Arc::new(first)),
        last_revision: i64::MIN,
    };
    let events = futures_util::stream::unfold(watch, next_event)
        .take_until(until_either(state.shutdown.clone().cancelled_owned(), end));
    Ok(sse(events))
}

/// One SSE stream's state.
struct Watch {
    subscription: Subscription,
    store: Store,
    match_id: String,
    /// A view to send before waiting on the channel (the first one).
    pending: Option<Arc<MatchView>>,
    /// The revision last sent. Revisions only grow, so an older or equal view is stale: it was
    /// published before the first read, or overtaken by a later command.
    last_revision: i64,
}

impl Watch {
    /// The next view to send, or `None` to end the stream.
    async fn next_view(&mut self) -> Option<Arc<MatchView>> {
        loop {
            match self.subscription.recv().await {
                Ok(view) if view.revision > self.last_revision => return Some(view),
                Ok(_) => {}
                Err(RecvError::Lagged(skipped)) => {
                    tracing::debug!(match_id = %self.match_id, skipped, "stream lagged, re-reading");
                    // A purged match or a failed read ends the stream; the client reconnects.
                    let (store, match_id) = (self.store.clone(), self.match_id.clone());
                    return detached_reread("match stream", async move {
                        current_view(&store, &match_id).await
                    })
                    .await
                    .map(Arc::new);
                }
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

async fn next_event(mut watch: Watch) -> Option<(Result<Event, Infallible>, Watch)> {
    let view = match watch.pending.take() {
        Some(view) => view,
        None => watch.next_view().await?,
    };
    watch.last_revision = view.revision;
    match Event::default().event("state").json_data(&*view) {
        Ok(event) => Some((Ok(event), watch)),
        Err(e) => {
            tracing::error!(error = %e, match_id = %watch.match_id, "cannot encode view");
            None
        }
    }
}
