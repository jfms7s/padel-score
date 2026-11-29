pub mod accounts;
pub mod api;
pub mod boards;
pub mod calendar;
pub mod calendar_api;
pub mod client_ip;
pub mod clock;
pub mod competitions;
pub mod config;
pub mod db;
pub mod hub;
pub mod ids;
pub mod matches;
pub mod organised;
pub mod organised_api;
pub mod players;
pub mod push;
pub mod ratelimit;
pub mod retention;
pub mod scheduled;
pub mod starting;
pub mod tick;
pub mod tokens;
pub mod web;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, MatchedPath, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde_json::json;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tower_http::classify::{ServerErrorsAsFailures, SharedClassifier};
use tower_http::trace::{MakeSpan, TraceLayer};

// These keep the old crate-root paths for the integration tests and main.rs.
pub use accounts::store as accounts_store;
pub use accounts::{auth, device, privacy};
pub use config::Config;
pub use hub::Hub;
pub use matches::store::Store;
pub use matches::{commands, owned, results, store};
pub use players::linking;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub store: Store,
    pub hub: Arc<Hub>,
    /// Cancelled when the server shuts down; every SSE stream ends on it.
    pub shutdown: CancellationToken,
    /// Bounds concurrent argon2 work to [`accounts::auth::HASH_PERMITS`]; see
    /// [`accounts::auth::hash_password`].
    pub password_permits: Arc<Semaphore>,
    /// The named rate limiters (`state.limits.login_ip`, ...); see [`ratelimit::Limits`].
    pub limits: Arc<ratelimit::Limits>,
    /// The one-time setup code while the users table is empty and `SETUP_TOKEN` is unset; set by
    /// [`accounts::init_setup_code`] at startup and cleared by a successful setup.
    pub setup_code: Arc<Mutex<Option<String>>>,
    /// How often a signed-in SSE stream re-checks its credential, ending once it no longer
    /// holds (a revoked device, a deleted session, a disabled user). [`CREDENTIAL_RECHECK`] in
    /// production; tests shorten it.
    pub credential_recheck: Duration,
    /// The open list streams per user, capped at [`matches::owned::MAX_LIST_STREAMS`].
    pub list_streams: Arc<matches::owned::ListStreams>,
    /// The court phones connected to each court, for the coordinator's view.
    pub court_phones: Arc<hub::CourtPhones>,
    /// Wakes the non-stop clock runner ([`competitions::non_stop::runner::run_clock`]) after a clock change.
    pub clock_wake: Arc<tokio::sync::Notify>,
    /// The web push sender's transport and wake-up; tests replace it with a fake transport.
    pub push: Arc<push::Pusher>,
}

/// The default [`AppState::credential_recheck`].
pub const CREDENTIAL_RECHECK: Duration = Duration::from_secs(30);

impl AppState {
    pub fn new(config: Arc<Config>, store: Store) -> AppState {
        AppState {
            config,
            store,
            hub: Arc::new(Hub::new()),
            shutdown: CancellationToken::new(),
            password_permits: Arc::new(Semaphore::new(accounts::auth::HASH_PERMITS)),
            limits: Arc::new(ratelimit::Limits::new()),
            setup_code: Arc::new(Mutex::new(None)),
            credential_recheck: CREDENTIAL_RECHECK,
            list_streams: Arc::new(matches::owned::ListStreams::new()),
            court_phones: Arc::new(hub::CourtPhones::new()),
            clock_wake: Arc::new(tokio::sync::Notify::new()),
            push: Arc::new(push::Pusher::new(Arc::new(push::ReqwestTransport::new()))),
        }
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .merge(matches::api::routes())
        .merge(accounts::api::routes())
        .merge(matches::owned::routes())
        .merge(players::api::routes())
        .merge(players::linking_api::routes())
        .merge(accounts::device::routes())
        .merge(competitions::api::routes())
        .merge(push::api::routes())
        .merge(boards::api::routes())
        .merge(scheduled::api::routes())
        .merge(calendar_api::routes())
        .merge(organised_api::routes())
        .route("/api", axum::routing::any(api_not_found))
        .route("/api/", axum::routing::any(api_not_found))
        .route("/api/{*rest}", axum::routing::any(api_not_found))
        // After every route: it applies to the method routers registered so far.
        .method_not_allowed_fallback(api::method_not_allowed)
        .fallback(web::static_handler)
        .layer(DefaultBodyLimit::max(api::MAX_BODY_BYTES))
        // Outermost, so the fallbacks and error responses carry the headers too.
        .layer(map_response(security_headers))
        .with_state(state)
}

/// Headers on every response. The page's own script and style policy is the `<meta>` CSP that
/// SvelteKit writes into `index.html`; a meta tag cannot carry `frame-ancestors`, so framing is
/// refused here. The routes that hand out secrets already set the same `Referrer-Policy`
/// (`accounts::secret_headers`); this outer layer sets all four unconditionally, so it wins.
async fn security_headers(mut res: Response) -> Response {
    const HEADERS: [(HeaderName, &str); 4] = [
        (header::CONTENT_SECURITY_POLICY, "frame-ancestors 'none'"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    for (name, value) in HEADERS {
        res.headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    res
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "version": state.config.version,
        "commit": state.config.commit,
    }))
}

async fn api_not_found() -> impl IntoResponse {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" })))
}

/// The request trace layer `main.rs` serves with: tower-http's HTTP defaults, except that each
/// request's span names its matched route template (`/api/invites/{id}`), never the URI. Paths
/// can carry secrets (invite codes, phase 2 scorer tokens) and a query string anything, so
/// neither may reach a log. A request no route matched (the static web files, and the PWA's
/// pages such as `/s/{scorer_token}`) logs the fixed label [`STATIC_ROUTE`].
///
/// Add it with [`Router::layer`] on the router from [`router`]: only there do requests already
/// carry their [`MatchedPath`].
pub fn trace_layer() -> TraceLayer<SharedClassifier<ServerErrorsAsFailures>, RouteSpan> {
    TraceLayer::new_for_http().make_span_with(RouteSpan)
}

/// The route [`trace_layer`] logs for a request no route matched.
pub const STATIC_ROUTE: &str = "<static>";

/// The [`MakeSpan`] of [`trace_layer`]: a `request` span at debug level with the method, the
/// matched route and the HTTP version.
#[derive(Debug, Clone, Copy, Default)]
pub struct RouteSpan;

impl<B> MakeSpan<B> for RouteSpan {
    fn make_span(&mut self, request: &axum::http::Request<B>) -> tracing::Span {
        let route = request
            .extensions()
            .get::<MatchedPath>()
            .map_or(STATIC_ROUTE, MatchedPath::as_str);
        tracing::debug_span!(
            "request",
            method = %request.method(),
            route,
            version = ?request.version(),
        )
    }
}
