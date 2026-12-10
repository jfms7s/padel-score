use std::net::SocketAddr;

use padel_score_server::{router, startup, trace_layer};
use tower_http::compression::CompressionLayer;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    let config = startup::config_or_exit();
    // `padel-score healthcheck` is the container HEALTHCHECK (the image has no curl or wget).
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return startup::run_healthcheck(config.port).await;
    }
    startup::init_logging(&config.log_level);
    startup::log_config_warnings(&config);
    let port = config.port;
    let state = startup::prepare_state(config).await?;
    let streams = state.shutdown.clone();
    startup::spawn_background(&state);
    let app = router(state)
        .layer(CompressionLayer::new())
        .layer(trace_layer());
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!(%addr, "listening");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    // Connect info gives the handlers the TCP peer, the base of the client IP (`client_ip`).
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown().await;
        // End the SSE streams too, or they would hold graceful shutdown open.
        streams.cancel();
    })
    .await?;
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %e, "cannot install ctrl-c handler");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::error!(error = %e, "cannot install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}
