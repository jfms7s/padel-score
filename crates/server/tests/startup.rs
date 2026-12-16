#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::HashMap;
use std::time::Duration;

use padel_score_server::config::Config;
use padel_score_server::startup::{
    config_warnings, ensure_db_dir, healthcheck, healthcheck_within, log_config_warnings,
    prepare_state, run_healthcheck,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A fresh directory under the system temp dir, removed on drop.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("padel-startup-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config(pairs: &[(&str, &str)]) -> Config {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Config::from_map(&map).unwrap()
}

/// Serve one connection with `reply`, then close it. Returns the port.
async fn serve_once(reply: &'static [u8]) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 256];
        let n = stream.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"GET /api/health HTTP/1.0\r\n"));
        stream.write_all(reply).await.unwrap();
    });
    port
}

#[test]
fn warnings_name_each_missing_setting() {
    let bare = config(&[]);
    let warnings = config_warnings(&bare);
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].starts_with("no TRUSTED_PROXIES"));
    assert!(warnings[1].starts_with("no PUBLIC_ORIGIN"));
    log_config_warnings(&bare);

    let full = config(&[
        ("TRUSTED_PROXIES", "10.0.0.0/8"),
        ("PUBLIC_ORIGIN", "https://padel.example.com"),
    ]);
    assert!(config_warnings(&full).is_empty());
    log_config_warnings(&full);

    let only_proxies = config(&[("TRUSTED_PROXIES", "10.0.0.1")]);
    assert_eq!(config_warnings(&only_proxies).len(), 1);
}

#[test]
fn ensure_db_dir_creates_the_parent_and_ignores_the_query() {
    let root = TempDir::new("create");
    let nested = root.path().join("a/b");
    let url = format!("sqlite://{}/padel.db?mode=rwc", nested.display());
    ensure_db_dir(&url).unwrap();
    assert!(nested.is_dir());
    assert!(!nested.join("padel.db").exists());
    // Again, with the directory already there.
    ensure_db_dir(&url).unwrap();
}

#[test]
fn ensure_db_dir_leaves_other_urls_alone() {
    ensure_db_dir("postgres://host/db").unwrap();
    ensure_db_dir("sqlite://padel.db").unwrap();
    ensure_db_dir("sqlite://").unwrap();
    ensure_db_dir("sqlite://?mode=memory").unwrap();
}

#[test]
fn ensure_db_dir_reports_a_directory_it_cannot_create() {
    let root = TempDir::new("file");
    let file = root.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    let url = format!("sqlite://{}/sub/padel.db", file.display());
    assert!(ensure_db_dir(&url).is_err());
}

#[tokio::test]
async fn healthcheck_accepts_a_200_over_http_1_0_and_1_1() {
    for reply in [
        b"HTTP/1.0 200 OK\r\n\r\n".as_slice(),
        b"HTTP/1.1 200 OK\r\n\r\nok".as_slice(),
    ] {
        healthcheck(serve_once(reply).await).await.unwrap();
    }
}

#[tokio::test]
async fn healthcheck_rejects_a_503_with_its_status_line() {
    let port = serve_once(b"HTTP/1.1 503 Service Unavailable\r\n\r\n").await;
    let error = healthcheck(port).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "unhealthy: HTTP/1.1 503 Service Unavailable"
    );
}

#[tokio::test]
async fn healthcheck_rejects_an_empty_reply() {
    let port = serve_once(b"").await;
    let error = healthcheck(port).await.unwrap_err();
    assert_eq!(error.to_string(), "unhealthy: ");
}

#[tokio::test]
async fn healthcheck_fails_when_nothing_listens() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    assert!(healthcheck(port).await.is_err());
    assert!(run_healthcheck(port).await.is_err());
}

#[tokio::test]
async fn healthcheck_times_out_on_a_silent_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let held = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(stream);
    });
    let error = healthcheck_within(port, Duration::from_millis(200))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "healthcheck timed out after 0s");
    held.abort();
}

#[tokio::test]
async fn prepare_state_opens_a_new_database_in_a_new_directory() {
    let root = TempDir::new("prepare");
    let dir = root.path().join("data");
    let url = format!("sqlite://{}/padel.db?mode=rwc", dir.display());
    let mut config = config(&[("SETUP_TOKEN", "token")]);
    config.database_url = url;
    let state = prepare_state(config).await.unwrap();
    assert!(dir.join("padel.db").is_file());
    drop(state);
}
