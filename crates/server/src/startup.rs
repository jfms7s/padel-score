//! What the binary does before it serves: read the config, check it, open the database, start
//! the background jobs. `main.rs` is the thin sequence of these steps.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tracing_subscriber::EnvFilter;

use crate::config::Config;
use crate::matches::store::Store;
use crate::{AppState, db};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// How long `padel-score healthcheck` waits for the server to answer.
pub const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// Read the config from the environment. A bad value goes straight to stderr (logging is
/// configured from the config) and exits with status 1.
pub fn config_or_exit() -> Config {
    match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::exit(1);
        }
    }
}

/// Start the global tracing subscriber at `log_level`, or at `info` if it does not parse.
pub fn init_logging(log_level: &str) {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_new(log_level).unwrap_or_else(|_| EnvFilter::new("info")))
        .init();
}

/// The settings that are legal but likely wrong, as a warning each.
pub fn config_warnings(config: &Config) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    if config.trusted_proxies.is_empty() {
        warnings.push(
            "no TRUSTED_PROXIES: the TCP peer is the client IP; behind a reverse proxy every client shares its key",
        );
    }
    if config.public_origin.is_none() {
        warnings.push(
            "no PUBLIC_ORIGIN: web push falls back to a placeholder mailto: contact that Apple's push service may reject, and the CSRF check compares the Origin host with Host",
        );
    }
    warnings
}

/// Log [`config_warnings`], and how many trusted proxies are configured when there are any.
pub fn log_config_warnings(config: &Config) {
    let trusted_proxies = config.trusted_proxies.len();
    if trusted_proxies > 0 {
        tracing::info!(trusted_proxies, "trusted proxies configured");
    }
    for warning in config_warnings(config) {
        tracing::warn!("{warning}");
    }
}

/// Create the directory of a `sqlite://` database file (the `?query` is not part of the path).
/// Other URLs, and a file with no directory part, need nothing.
pub fn ensure_db_dir(database_url: &str) -> std::io::Result<()> {
    let Some(rest) = database_url.strip_prefix("sqlite://") else {
        return Ok(());
    };
    let path = rest.split('?').next().unwrap_or(rest);
    match Path::new(path).parent() {
        Some(dir) if !dir.as_os_str().is_empty() => std::fs::create_dir_all(dir),
        _ => Ok(()),
    }
}

/// Open the database and build the state, then do the startup work that needs it: the setup
/// code, the dummy password hash and the match results backfill. A server that cannot hash the
/// dummy exits the process with status 1.
pub async fn prepare_state(config: Config) -> Result<AppState, BoxError> {
    ensure_db_dir(&config.database_url)?;
    let store = Store::new(db::connect(&config.database_url).await?);
    let state = AppState::new(Arc::new(config), store);
    // Logs the one-time setup code while there are no users and SETUP_TOKEN is unset.
    crate::accounts::init_setup_code(&state).await?;
    // Hash the dummy now, so the first unknown-email login is not a timing outlier. A server
    // that cannot hash fails closed instead of serving logins.
    if let Err(error) = crate::accounts::auth::warm_dummy(&state.password_permits).await {
        tracing::error!(%error, "cannot start");
        std::process::exit(1);
    }
    // History reads `match_results`; fill it for matches finished before it existed. A failure
    // only leaves those old matches out of history until the next boot.
    match crate::matches::results::backfill(&state.store).await {
        Ok(inserted) => tracing::info!(inserted, "match results backfilled"),
        Err(error) => tracing::error!(%error, "match results backfill failed"),
    }
    Ok(state)
}

/// Start the background jobs: retention, the non-stop clock, the push sender, the minute tick
/// and the rate limit sweeper.
pub fn spawn_background(state: &AppState) {
    tokio::spawn(crate::retention::run(state.clone()));
    tokio::spawn(crate::competitions::non_stop::runner::run_clock(
        state.clone(),
    ));
    tokio::spawn(crate::push::run_sender(state.clone()));
    tokio::spawn(crate::tick::run(state.clone()));
    tokio::spawn(crate::ratelimit::run_sweeper(
        state.limits.clone(),
        state.shutdown.clone(),
    ));
}

/// `padel-score healthcheck`, the container HEALTHCHECK (the image has no curl or wget):
/// [`healthcheck`] within [`HEALTHCHECK_TIMEOUT`].
pub async fn run_healthcheck(port: u16) -> Result<(), BoxError> {
    healthcheck_within(port, HEALTHCHECK_TIMEOUT).await
}

/// [`healthcheck`], failing if it takes longer than `limit`.
pub async fn healthcheck_within(port: u16, limit: Duration) -> Result<(), BoxError> {
    match tokio::time::timeout(limit, healthcheck(port)).await {
        Ok(result) => result,
        Err(_) => Err(format!("healthcheck timed out after {}s", limit.as_secs()).into()),
    }
}

/// GET `/api/health` on localhost; `Ok` only for a 200.
pub async fn healthcheck(port: u16) -> Result<(), BoxError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}")).await?;
    stream
        .write_all(b"GET /api/health HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let head = String::from_utf8_lossy(&buf);
    if head.starts_with("HTTP/1.0 200") || head.starts_with("HTTP/1.1 200") {
        Ok(())
    } else {
        Err(format!("unhealthy: {}", head.lines().next().unwrap_or("")).into())
    }
}
