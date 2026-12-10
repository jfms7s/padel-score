//! Web push: the server's VAPID key, each device's push subscription, and the outbox of notices
//! waiting to be sent.
//!
//! A notice is queued in the same transaction as the change it announces ([`queue_in`]) and sent
//! later by [`run_sender`], so a push is never lost to a crash and never sent for a change that
//! rolled back. The text is made on the phone: a [`Payload`] carries a kind, a same-origin path
//! and instants, and the service worker formats them in the device's time zone.

pub mod api;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::{BoxFuture, join_all};
use http::Uri;
use serde::{Deserialize, Serialize};
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair};
use web_push_native::{Auth, WebPushBuilder, p256};

use crate::AppState;
use crate::config::Config;
use crate::matches::store::{Store, StoreError, Tx};

/// A user keeps at most this many devices; a new one past it drops the oldest.
pub const MAX_DEVICES_PER_USER: usize = 10;
/// A notice no device took is dropped after this many failed passes.
pub const MAX_ATTEMPTS: i64 = 4;
/// How long a failed notice waits before each retry: 30 s, 2 min, then 10 min.
pub const RETRY_WAIT_SECS: [i64; 3] = [30, 120, 600];
/// A subscription the push service has refused (401/403) without a success for this long (a
/// week) is deleted when the next refusal arrives.
pub const REFUSED_KEEP_SECS: i64 = 604_800;
/// Outbox rows older than this (two days), sent or not, are pruned by the tick.
pub const OUTBOX_KEEP_SECS: i64 = 172_800;

/// How long a push service keeps a notice for an offline device.
const TTL: Duration = Duration::from_secs(86_400);
const MAX_ENDPOINT_CHARS: usize = 1024;
/// Outbox rows taken per pass.
const BATCH: i64 = 100;
/// How often the sender looks for work without being woken.
const SEND_INTERVAL: Duration = Duration::from_secs(30);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const P256DH_BYTES: usize = 65;
const AUTH_BYTES: usize = 16;

/// The server's VAPID key pair. The private half never leaves the database.
pub struct VapidKeys {
    pair: ES256KeyPair,
    public: String,
}

impl VapidKeys {
    fn from_pair(pair: ES256KeyPair) -> VapidKeys {
        let public = URL_SAFE_NO_PAD.encode(pair.public_key().public_key().to_bytes_uncompressed());
        VapidKeys { pair, public }
    }

    /// The 65-byte uncompressed public point in base64url without padding: the browser's
    /// `applicationServerKey`.
    pub fn public_b64(&self) -> String {
        self.public.clone()
    }

    pub fn key_pair(&self) -> &ES256KeyPair {
        &self.pair
    }
}

/// The VAPID key pair, made on first use. Reading is the common case and takes no write lock; only
/// a missing row generates a key. Two first starts racing agree: each `INSERT OR IGNORE`s its
/// own key and then reads whichever row won.
pub async fn vapid_keys(store: &Store) -> Result<VapidKeys, StoreError> {
    let stored = match read_vapid_key(store).await? {
        Some(stored) => stored,
        None => {
            let fresh = URL_SAFE_NO_PAD.encode(ES256KeyPair::generate().to_bytes());
            sqlx::query(
                "INSERT OR IGNORE INTO push_keys (id, private_key, created_at) VALUES (1, ?, ?)",
            )
            .bind(fresh)
            .bind(crate::clock::now())
            .execute(store.pool())
            .await?;
            read_vapid_key(store)
                .await?
                .ok_or_else(|| StoreError::Corrupt("stored VAPID key: row missing".to_owned()))?
        }
    };
    let pair = URL_SAFE_NO_PAD
        .decode(stored)
        .map_err(|e| e.to_string())
        .and_then(|raw| ES256KeyPair::from_bytes(&raw).map_err(|e| e.to_string()))
        .map_err(|e| StoreError::Corrupt(format!("stored VAPID key: {e}")))?;
    Ok(VapidKeys::from_pair(pair))
}

async fn read_vapid_key(store: &Store) -> Result<Option<String>, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT private_key FROM push_keys WHERE id = 1")
            .fetch_optional(store.pool())
            .await?,
    )
}

/// The VAPID `sub` claim: `PUBLIC_ORIGIN` when set, else a placeholder `mailto:`.
pub fn vapid_subject(config: &Config) -> String {
    config
        .public_origin
        .clone()
        .unwrap_or_else(|| "mailto:push@localhost".to_owned())
}

/// A browser's `subscription.toJSON()`; fields it adds (`expirationTime`) are ignored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushSubscription {
    pub endpoint: String,
    pub keys: PushKeys,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushKeys {
    pub p256dh: String,
    pub auth: String,
}

/// Whether `endpoint` may be stored and later POSTed to: `https` on the default port (443, as
/// every browser push service is), at most 1024 chars, a dotted host name (no single label such
/// as `router`, no IP literal in any notation, no `localhost`) and no userinfo. Any failure is
/// `InvalidField("endpoint")`. Where the name resolves is checked at connect time, by
/// [`GlobalOnly`].
pub fn check_endpoint(endpoint: &str) -> Result<(), StoreError> {
    let bad = || StoreError::InvalidField("endpoint");
    if endpoint.chars().count() > MAX_ENDPOINT_CHARS {
        return Err(bad());
    }
    let uri: Uri = endpoint.parse().map_err(|_| bad())?;
    if uri.scheme_str() != Some("https") {
        return Err(bad());
    }
    let authority = uri.authority().ok_or_else(bad)?;
    if authority.as_str().contains('@') {
        return Err(bad());
    }
    if !matches!(uri.port_u16(), None | Some(443)) {
        return Err(bad());
    }
    if host_is_refused(authority.host()) {
        return Err(bad());
    }
    Ok(())
}

/// Whether a push endpoint's host is empty, a single label, `localhost` (or under it), an IP
/// literal or a numeric name that is an IPv4 address in some notation.
fn host_is_refused(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let last_label = host.rsplit('.').next().unwrap_or_default();
    // A numeric last label is an IPv4 address in some notation (`2130706433`, `0x7f.1`).
    let numeric = last_label.bytes().all(|b| b.is_ascii_digit()) || last_label.starts_with("0x");
    host.is_empty()
        || !host.contains('.')
        || host.starts_with('[')
        || host == "localhost"
        || host.ends_with(".localhost")
        || numeric
        || host.parse::<IpAddr>().is_ok()
}

/// A subscription's keys decoded: the browser's P-256 point and its auth secret.
fn decode_keys(keys: &PushKeys) -> Option<(p256::PublicKey, Auth)> {
    let point = URL_SAFE_NO_PAD.decode(&keys.p256dh).ok()?;
    let secret = URL_SAFE_NO_PAD.decode(&keys.auth).ok()?;
    if point.len() != P256DH_BYTES {
        return None;
    }
    let secret = <[u8; AUTH_BYTES]>::try_from(secret).ok()?;
    let public = p256::PublicKey::from_sec1_bytes(&point).ok()?;
    Some((public, secret.into()))
}

impl Store {
    /// Save (or refresh) a device's subscription. The endpoint is the key, so a phone that signs
    /// in as someone else moves to them. Past [`MAX_DEVICES_PER_USER`] the user's oldest goes.
    pub async fn save_push_subscription(
        &self,
        user_id: &str,
        sub: &PushSubscription,
        now: i64,
    ) -> Result<(), StoreError> {
        check_endpoint(&sub.endpoint)?;
        if decode_keys(&sub.keys).is_none() {
            return Err(StoreError::InvalidField("endpoint"));
        }
        let mut tx = self.begin().await?;
        sqlx::query(
            "INSERT INTO push_subscriptions (endpoint, user_id, p256dh, auth, created_at) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(endpoint) DO UPDATE SET user_id = excluded.user_id, \
             p256dh = excluded.p256dh, auth = excluded.auth, created_at = excluded.created_at, \
             last_ok_at = NULL, failed_since = NULL",
        )
        .bind(&sub.endpoint)
        .bind(user_id)
        .bind(&sub.keys.p256dh)
        .bind(&sub.keys.auth)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let keep = i64::try_from(MAX_DEVICES_PER_USER).unwrap_or(i64::MAX);
        sqlx::query(
            "DELETE FROM push_subscriptions WHERE endpoint IN ( \
               SELECT endpoint FROM push_subscriptions WHERE user_id = ? AND endpoint <> ? \
               ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET ?)",
        )
        .bind(user_id)
        .bind(&sub.endpoint)
        .bind(keep - 1)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Remove the caller's own subscription; absent, or another user's, changes nothing.
    pub async fn delete_push_subscription(
        &self,
        user_id: &str,
        endpoint: &str,
    ) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ? AND user_id = ?")
            .bind(endpoint)
            .bind(user_id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn push_device_count(&self, user_id: &str) -> Result<usize, StoreError> {
        let n: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM push_subscriptions WHERE user_id = ?")
                .bind(user_id)
                .fetch_one(self.pool())
                .await?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// Queue notices on their own; see [`queue_in`] for queueing inside a command.
    pub async fn queue(&self, notices: &[Notice], now: i64) -> Result<usize, StoreError> {
        let mut tx = self.begin().await?;
        let queued = queue_in(&mut tx, notices, now).await?;
        tx.commit().await?;
        Ok(queued)
    }

    /// Delete outbox rows created before `cutoff`, sent or not. Returns how many.
    pub async fn prune_push_outbox(&self, cutoff: i64) -> Result<usize, StoreError> {
        let done = sqlx::query("DELETE FROM push_outbox WHERE created_at < ?")
            .bind(cutoff)
            .execute(self.pool())
            .await?;
        Ok(usize::try_from(done.rows_affected()).unwrap_or(usize::MAX))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    #[default]
    Test,
    GameFormed,
    MovedIn,
    PlayerLeft,
    PlaceGiven,
    BoardDeleted,
    SwapAsked,
    SwapAnswered,
    TimeAsked,
    TimeAnswered,
    TimeChanged,
    EventCancelled,
    EventChanged,
    TeamComplete,
    MovedUp,
    MovedDown,
    PartnerLeft,
    NoPlace,
    PlaceOpened,
    MatchChanged,
    MatchCancelled,
    RemovedFromMatch,
    ShortGame,
    EventSoon,
    MatchShort,
}

/// What a notification says, as data. `url` is always a same-origin path (`/b/{token}`,
/// `/j/{token}`, `/`, `/account`); the other fields depend on the kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Payload {
    pub kind: NoticeKind,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_start: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_end: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
    /// How many games this notice stands for, when more than one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// One notice for one user. With a `dedupe` key it is queued at most once while the earlier row
/// is still kept (the tick prunes rows after [`OUTBOX_KEEP_SECS`]).
#[derive(Debug, Clone)]
pub struct Notice {
    pub user_id: String,
    pub payload: Payload,
    pub dedupe: Option<String>,
}

/// Queue `notices` inside the caller's transaction. A notice whose `dedupe` key is already
/// queued is skipped. Returns how many rows were queued.
pub async fn queue_in(tx: &mut Tx<'_>, notices: &[Notice], now: i64) -> Result<usize, StoreError> {
    let mut queued = 0;
    for notice in notices {
        if crate::ids::is_guest_id(&notice.user_id) {
            continue;
        }
        let payload = serde_json::to_string(&notice.payload)
            .map_err(|e| StoreError::Corrupt(format!("push payload: {e}")))?;
        let done = sqlx::query(
            "INSERT OR IGNORE INTO push_outbox (user_id, payload, dedupe, created_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(&notice.user_id)
        .bind(payload)
        .bind(&notice.dedupe)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        queued += usize::try_from(done.rows_affected()).unwrap_or(0);
    }
    Ok(queued)
}

/// Sends one prepared push request and returns the push service's HTTP status.
pub trait PushTransport: Send + Sync {
    fn send(&self, req: http::Request<Vec<u8>>) -> BoxFuture<'_, Result<u16, String>>;
}

/// The real transport: no redirects, a 5 s connect and 10 s total timeout, no proxy from the
/// environment and only globally routable addresses ([`GlobalOnly`]), since the endpoint is a URL
/// a client chose.
pub struct ReqwestTransport {
    client: Result<reqwest::Client, String>,
}

impl ReqwestTransport {
    pub fn new() -> ReqwestTransport {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(SEND_TIMEOUT)
            .no_proxy()
            .dns_resolver(Arc::new(GlobalOnly))
            .build()
            .map_err(|e| e.without_url().to_string());
        ReqwestTransport { client }
    }
}

impl Default for ReqwestTransport {
    fn default() -> Self {
        ReqwestTransport::new()
    }
}

impl PushTransport for ReqwestTransport {
    fn send(&self, req: http::Request<Vec<u8>>) -> BoxFuture<'_, Result<u16, String>> {
        Box::pin(async move {
            let client = self.client.as_ref().map_err(Clone::clone)?;
            let req = reqwest::Request::try_from(req).map_err(|e| e.without_url().to_string())?;
            let res = client
                .execute(req)
                .await
                .map_err(|e| e.without_url().to_string())?;
            Ok(res.status().as_u16())
        })
    }
}

/// Whether `ip` is a public, globally routable address a push service can have. Refuses the
/// private, loopback, link-local, shared (CGNAT), documentation, benchmarking, multicast,
/// reserved and unspecified ranges of both families, and judges a v4-mapped, NAT64 or 6to4 v6
/// address by the v4 address inside it.
pub fn is_global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_global_v4(v4),
        IpAddr::V6(v6) => is_global_v6(v6),
    }
}

/// The v4 ranges that are not global, as (network, prefix length): "this" network, private,
/// shared (CGNAT), loopback, link-local, IETF protocol and documentation blocks, benchmarking,
/// and multicast plus reserved (`224.0.0.0/3`, the top eighth).
const V4_NOT_GLOBAL: [(Ipv4Addr, u8); 13] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 3),
];

/// The v6 ranges that are not global, as (network, prefix length): `::/96` (unspecified,
/// loopback and the v4-compatible block), unique local, link-local, site-local, multicast and
/// documentation. The v4-mapped, NAT64 and 6to4 blocks are judged by their v4 address instead.
const V6_NOT_GLOBAL: [(Ipv6Addr, u8); 6] = [
    (Ipv6Addr::UNSPECIFIED, 96),
    (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7),
    (Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0xfec0, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0), 8),
    (Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, 0), 32),
];

/// Whether the top `prefix` bits of `ip` and `net` are equal. A shift past the width (a `/0`
/// network) leaves nothing to compare, so every address matches.
fn in_net(ip: u128, net: u128, prefix: u8, width: u8) -> bool {
    let host_bits = u32::from(width.saturating_sub(prefix));
    ip.checked_shr(host_bits).unwrap_or(0) == net.checked_shr(host_bits).unwrap_or(0)
}

fn is_global_v4(ip: Ipv4Addr) -> bool {
    !V4_NOT_GLOBAL
        .iter()
        .any(|&(net, prefix)| in_net(u32::from(ip).into(), u32::from(net).into(), prefix, 32))
}

fn is_global_v6(ip: Ipv6Addr) -> bool {
    let [s0, s1, s2, s3, s4, s5, s6, s7] = ip.segments();
    let embedded = |hi: u16, lo: u16| {
        let [a, b] = hi.to_be_bytes();
        let [c, d] = lo.to_be_bytes();
        is_global_v4(Ipv4Addr::new(a, b, c, d))
    };
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_global_v4(v4);
    }
    // NAT64 (64:ff9b::/96) carries a v4 address in the last 32 bits.
    if (s0, s1, s2, s3, s4, s5) == (0x64, 0xff9b, 0, 0, 0, 0) {
        return embedded(s6, s7);
    }
    // 6to4 (2002::/16) carries one right after the prefix.
    if s0 == 0x2002 {
        return embedded(s1, s2);
    }
    !V6_NOT_GLOBAL
        .iter()
        .any(|&(net, prefix)| in_net(ip.into(), net.into(), prefix, 128))
}

/// A DNS resolver that drops every address that is not [`is_global`] and fails when none is left.
/// It runs at connect time, so a name that points inward, or is rebound to do so after
/// [`check_endpoint`], still cannot reach the local network.
pub struct GlobalOnly;

/// `addrs` without the non-global ones, or an error when nothing is left.
fn keep_global(addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, String> {
    let kept: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|addr| is_global(addr.ip()))
        .collect();
    if kept.is_empty() {
        Err("the host resolves to no public address".to_owned())
    } else {
        Ok(kept)
    }
}

impl reqwest::dns::Resolve for GlobalOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            let kept = keep_global(found)?;
            Ok(Box::new(kept.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub struct Pusher {
    pub transport: Arc<dyn PushTransport>,
    wake: tokio::sync::Notify,
}

impl Pusher {
    pub fn new(transport: Arc<dyn PushTransport>) -> Pusher {
        Pusher {
            transport,
            wake: tokio::sync::Notify::new(),
        }
    }

    /// Ask the sender to look at the outbox now.
    pub fn wake(&self) {
        self.wake.notify_one();
    }
}

/// What one pass did, counted in device sends.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SendReport {
    pub sent: usize,
    pub gone: usize,
    pub failed: usize,
}

/// How one push to one device ended.
enum Outcome {
    Sent,
    Gone,
    /// The push service answered 401 or 403: see [`note_refusal`].
    Refused,
    Failed,
}

/// How a device's outcome was counted once its subscription was dealt with.
enum Settled {
    Sent,
    Gone,
    Failed,
}

/// Act on one device's outcome (mark it working, delete it, or note a refusal) and count it.
async fn settle(store: &Store, endpoint: &str, outcome: Outcome, now: i64) -> Settled {
    match outcome {
        Outcome::Sent => {
            mark_ok(store, endpoint, now).await;
            Settled::Sent
        }
        Outcome::Gone => {
            drop_endpoint(store, endpoint).await;
            Settled::Gone
        }
        Outcome::Refused if note_refusal(store, endpoint, now).await => Settled::Gone,
        Outcome::Refused | Outcome::Failed => Settled::Failed,
    }
}

/// One pass: send up to 100 unsent rows, oldest first, to every device of their user.
pub async fn send_pending(state: &AppState, now: i64) -> SendReport {
    send_batch(state, now).await.0
}

/// One outbox row: its id, the user it is for, its payload and the attempts made so far.
type OutboxRow = (i64, String, String, i64);

/// [`send_pending`], and how many outbox rows it took.
async fn send_batch(state: &AppState, now: i64) -> (SendReport, i64) {
    let mut report = SendReport::default();
    let rows = due_rows(&state.store, now).await;
    if rows.is_empty() {
        return (report, 0);
    }
    let keys = match vapid_keys(&state.store).await {
        Ok(keys) => keys,
        Err(error) => {
            tracing::error!(%error, "push VAPID key unavailable");
            return (report, 0);
        }
    };
    let subject = vapid_subject(&state.config);
    let taken = i64::try_from(rows.len()).unwrap_or(BATCH);
    for row in rows {
        let sent = send_row(state, &keys, &subject, row, now).await;
        report.sent += sent.sent;
        report.gone += sent.gone;
        report.failed += sent.failed;
    }
    (report, taken)
}

/// Up to [`BATCH`] unsent rows that are due, oldest first. A failed read is logged and gives none.
async fn due_rows(store: &Store, now: i64) -> Vec<OutboxRow> {
    let read = sqlx::query_as(
        "SELECT id, user_id, payload, attempts FROM push_outbox WHERE sent_at IS NULL \
         AND (next_attempt_at IS NULL OR next_attempt_at <= ?) ORDER BY created_at, id LIMIT ?",
    )
    .bind(now)
    .bind(BATCH)
    .fetch_all(store.pool())
    .await;
    read.unwrap_or_else(|error| {
        tracing::error!(%error, "push outbox read failed");
        Vec::new()
    })
}

/// Push one outbox row to every device of its user, then settle each device and the row. A user
/// whose subscriptions cannot be read is skipped, the row left for the next pass.
async fn send_row(
    state: &AppState,
    keys: &VapidKeys,
    subject: &str,
    (id, user_id, payload, attempts): OutboxRow,
    now: i64,
) -> SendReport {
    let subs = match user_subscriptions(&state.store, &user_id).await {
        Ok(subs) => subs,
        Err(error) => {
            tracing::error!(%error, "push subscriptions read failed");
            return SendReport::default();
        }
    };
    let mut report = SendReport::default();
    // A row's devices go out together, so a stalled push service costs one timeout, not one
    // per device.
    let outcomes = join_all(subs.iter().map(|(endpoint, keys_of_device)| {
        push_one(state, keys, subject, endpoint, keys_of_device, &payload)
    }))
    .await;
    for ((endpoint, _), outcome) in subs.iter().zip(outcomes) {
        match settle(&state.store, endpoint, outcome, now).await {
            Settled::Sent => report.sent += 1,
            Settled::Gone => report.gone += 1,
            Settled::Failed => report.failed += 1,
        }
    }
    let next = row_next_step(attempts, subs.len(), &report, now);
    finish_row(&state.store, id, next.done_at, next.attempts, next.retry_at).await;
    report
}

/// What happens to an outbox row after its devices were tried.
struct RowStep {
    done_at: Option<i64>,
    attempts: i64,
    retry_at: Option<i64>,
}

/// Done once a device took it (a retry would repeat it there), when no device is left, or after
/// the last allowed attempt; otherwise another attempt is counted and scheduled.
fn row_next_step(attempts: i64, devices: usize, report: &SendReport, now: i64) -> RowStep {
    let remaining = devices.saturating_sub(report.gone);
    let retry = report.sent == 0 && remaining > 0;
    let attempts = if retry { attempts + 1 } else { attempts };
    let done = !retry || attempts >= MAX_ATTEMPTS;
    RowStep {
        done_at: done.then_some(now),
        attempts,
        retry_at: if done { None } else { retry_at(now, attempts) },
    }
}

async fn user_subscriptions(
    store: &Store,
    user_id: &str,
) -> Result<Vec<(String, PushKeys)>, StoreError> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT endpoint, p256dh, auth FROM push_subscriptions WHERE user_id = ? \
         ORDER BY created_at, rowid",
    )
    .bind(user_id)
    .fetch_all(store.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(endpoint, p256dh, auth)| (endpoint, PushKeys { p256dh, auth }))
        .collect())
}

/// Encrypt `payload` for one device and post it. Neither the endpoint nor the keys are logged.
async fn push_one(
    state: &AppState,
    vapid: &VapidKeys,
    subject: &str,
    endpoint: &str,
    device: &PushKeys,
    payload: &str,
) -> Outcome {
    let Some((public, auth)) = decode_keys(device) else {
        tracing::warn!("push: stored subscription keys are unusable");
        return Outcome::Failed;
    };
    let Ok(uri) = endpoint.parse::<Uri>() else {
        tracing::warn!("push: stored endpoint is unusable");
        return Outcome::Failed;
    };
    let built = WebPushBuilder::new(uri, public, auth)
        .with_valid_duration(TTL)
        .with_vapid(vapid.key_pair(), subject)
        .build(payload);
    let request = match built {
        Ok(request) => request,
        Err(error) => {
            tracing::error!(%error, "push: cannot build the request");
            return Outcome::Failed;
        }
    };
    match state.push.transport.send(request).await {
        Ok(200..=299) => Outcome::Sent,
        Ok(404 | 410) => Outcome::Gone,
        Ok(status @ (401 | 403)) => {
            tracing::warn!(status, "push service refused a notice");
            Outcome::Refused
        }
        Ok(status) => {
            tracing::warn!(status, "push service refused a notice");
            Outcome::Failed
        }
        Err(error) => {
            tracing::warn!(%error, "push send failed");
            Outcome::Failed
        }
    }
}

async fn mark_ok(store: &Store, endpoint: &str, now: i64) {
    let done = sqlx::query(
        "UPDATE push_subscriptions SET last_ok_at = ?, failed_since = NULL \
         WHERE endpoint = ?",
    )
    .bind(now)
    .bind(endpoint)
    .execute(store.pool())
    .await;
    if let Err(error) = done {
        tracing::error!(%error, "push subscription update failed");
    }
}

async fn drop_endpoint(store: &Store, endpoint: &str) {
    let done = sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ?")
        .bind(endpoint)
        .execute(store.pool())
        .await;
    if let Err(error) = done {
        tracing::error!(%error, "push subscription delete failed");
    }
}

/// When a notice that has failed `attempts` times is tried again, or `None` past the last wait.
fn retry_at(now: i64, attempts: i64) -> Option<i64> {
    let step = usize::try_from(attempts.checked_sub(1)?).ok()?;
    RETRY_WAIT_SECS.get(step).map(|wait| now + wait)
}

/// A device was refused (401/403). Deletes its subscription when the refusals have run unbroken
/// for [`REFUSED_KEEP_SECS`] and returns `true`; otherwise starts or continues the run and
/// returns `false`. A database error is logged and counts as a plain failure (`false`).
async fn note_refusal(store: &Store, endpoint: &str, now: i64) -> bool {
    // One conditional DELETE, so a re-subscribe landing between a read and the delete (which
    // clears `failed_since`) can never be wiped out.
    let dropped =
        sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ? AND failed_since <= ?")
            .bind(endpoint)
            .bind(now - REFUSED_KEEP_SECS)
            .execute(store.pool())
            .await;
    match dropped {
        Ok(done) if done.rows_affected() > 0 => return true,
        Ok(_) => {}
        Err(error) => {
            tracing::error!(%error, "push refusal bookkeeping failed");
            return false;
        }
    }
    let started = sqlx::query(
        "UPDATE push_subscriptions SET failed_since = COALESCE(failed_since, ?) \
         WHERE endpoint = ?",
    )
    .bind(now)
    .bind(endpoint)
    .execute(store.pool())
    .await;
    if let Err(error) = started {
        tracing::error!(%error, "push refusal bookkeeping failed");
    }
    false
}

async fn finish_row(
    store: &Store,
    id: i64,
    sent_at: Option<i64>,
    attempts: i64,
    next_attempt_at: Option<i64>,
) {
    let done = sqlx::query(
        "UPDATE push_outbox SET sent_at = ?, attempts = ?, next_attempt_at = ? WHERE id = ?",
    )
    .bind(sent_at)
    .bind(attempts)
    .bind(next_attempt_at)
    .bind(id)
    .execute(store.pool())
    .await;
    if let Err(error) = done {
        tracing::error!(%error, "push outbox update failed");
    }
}

/// Whether the sender runs another batch straight away (rows still waiting out a retry delay are
/// not taken, so they do not count as work): only after a full batch that made
/// progress (a device took a notice or was dropped), and not once shutdown has begun. A full
/// batch that all failed waits for the next wake or interval instead of spinning on a dead push
/// service.
fn run_another_batch(taken: i64, report: &SendReport, shutting_down: bool) -> bool {
    let progressed = report.sent + report.gone > 0;
    taken >= BATCH && progressed && !shutting_down
}

/// Send queued notices when woken and every 30 s, until the shutdown token fires. A full batch
/// is followed at once by the next only if it made progress (a device took a notice or was
/// dropped); a full batch that all failed waits for the next wake or interval.
pub async fn run_sender(state: AppState) {
    let mut ticker = tokio::time::interval(SEND_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            () = state.push.wake.notified() => {}
            _ = ticker.tick() => {}
        }
        loop {
            let (report, taken) = send_batch(&state, crate::clock::now()).await;
            if report.sent + report.gone + report.failed > 0 {
                tracing::info!(
                    sent = report.sent,
                    gone = report.gone,
                    failed = report.failed,
                    "push pass done"
                );
            }
            if !run_another_batch(taken, &report, state.shutdown.is_cancelled()) {
                break;
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn report(sent: usize, gone: usize, failed: usize) -> SendReport {
        SendReport { sent, gone, failed }
    }

    #[test]
    fn sender_continues_only_after_a_full_batch_that_made_progress() {
        assert!(run_another_batch(BATCH, &report(1, 0, 99), false));
        assert!(run_another_batch(BATCH, &report(0, 1, 99), false));
        // A short batch means the queue is drained.
        assert!(!run_another_batch(BATCH - 1, &report(5, 0, 0), false));
        // A full batch that all failed would spin on a dead push service.
        assert!(!run_another_batch(BATCH, &report(0, 0, 100), false));
        assert!(!run_another_batch(BATCH, &report(0, 0, 0), false));
        // Shutdown always stops it.
        assert!(!run_another_batch(BATCH, &report(1, 0, 0), true));
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn v4_private_and_reserved_ranges_are_not_global() {
        for text in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.5",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_global(ip(text)), "{text}");
        }
    }

    #[test]
    fn v4_public_addresses_are_global_even_at_range_edges() {
        for text in [
            "8.8.8.8",
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "198.17.255.255",
            "198.20.0.1",
            "192.0.1.1",
            "223.255.255.255",
        ] {
            assert!(is_global(ip(text)), "{text}");
        }
    }

    #[test]
    fn v6_local_and_reserved_ranges_are_not_global() {
        for text in [
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
            "::10.0.0.1",
        ] {
            assert!(!is_global(ip(text)), "{text}");
        }
    }

    #[test]
    fn v6_public_addresses_are_global() {
        for text in [
            "2607:f8b0:4004:800::200e",
            "2a00:1450:4001::1",
            "2606:4700::1111",
        ] {
            assert!(is_global(ip(text)), "{text}");
        }
    }

    /// Each reserved v4 range: its first and last address are refused, the addresses just
    /// outside it are not (`None` where the range touches the end of the address space).
    #[test]
    fn v4_range_boundaries() {
        let ranges: [(&str, &str, Option<&str>, Option<&str>); 13] = [
            ("0.0.0.0", "0.255.255.255", None, Some("1.0.0.0")),
            (
                "10.0.0.0",
                "10.255.255.255",
                Some("9.255.255.255"),
                Some("11.0.0.0"),
            ),
            (
                "100.64.0.0",
                "100.127.255.255",
                Some("100.63.255.255"),
                Some("100.128.0.0"),
            ),
            (
                "127.0.0.0",
                "127.255.255.255",
                Some("126.255.255.255"),
                Some("128.0.0.0"),
            ),
            (
                "169.254.0.0",
                "169.254.255.255",
                Some("169.253.255.255"),
                Some("169.255.0.0"),
            ),
            (
                "172.16.0.0",
                "172.31.255.255",
                Some("172.15.255.255"),
                Some("172.32.0.0"),
            ),
            (
                "192.0.0.0",
                "192.0.0.255",
                Some("191.255.255.255"),
                Some("192.0.1.0"),
            ),
            (
                "192.0.2.0",
                "192.0.2.255",
                Some("192.0.1.255"),
                Some("192.0.3.0"),
            ),
            (
                "192.168.0.0",
                "192.168.255.255",
                Some("192.167.255.255"),
                Some("192.169.0.0"),
            ),
            (
                "198.18.0.0",
                "198.19.255.255",
                Some("198.17.255.255"),
                Some("198.20.0.0"),
            ),
            (
                "198.51.100.0",
                "198.51.100.255",
                Some("198.51.99.255"),
                Some("198.51.101.0"),
            ),
            (
                "203.0.113.0",
                "203.0.113.255",
                Some("203.0.112.255"),
                Some("203.0.114.0"),
            ),
            (
                "224.0.0.0",
                "255.255.255.255",
                Some("223.255.255.255"),
                None,
            ),
        ];
        for (first, last, below, above) in ranges {
            assert!(!is_global(ip(first)), "{first}");
            assert!(!is_global(ip(last)), "{last}");
            for outside in below.into_iter().chain(above) {
                assert!(is_global(ip(outside)), "{outside}");
            }
        }
    }

    /// The same for the v6 ranges and the v4 ranges embedded in NAT64 and 6to4 addresses.
    #[test]
    fn v6_range_boundaries() {
        let refused = [
            "::",
            "::1",
            "::ffff:ffff",
            "0:0:0:0:0:ffff:0:0",
            "fc00::",
            "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fe80::",
            "febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fec0::",
            "feff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "ff00::",
            "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:db8::",
            "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff",
            "64:ff9b::",
            "64:ff9b::ffff:ffff",
            "2002::",
            "2002:ffff:ffff::",
        ];
        for text in refused {
            assert!(!is_global(ip(text)), "{text}");
        }
        let allowed = [
            "0:0:0:0:1::",
            "fbff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fe00::",
            "fe7f:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:db7:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:db9::",
            "64:ff9a::",
            "64:ff9b::1:0:0",
            "64:ff9b:0:0:0:1::",
            "64:ff9b:1::",
            "64:ff9c::",
            "2001:ffff::",
            "2003::",
            "64:ff9b::808:808",
            "2002:808:808::",
        ];
        for text in allowed {
            assert!(is_global(ip(text)), "{text}");
        }
    }

    #[test]
    fn v4_mapped_nat64_and_6to4_are_judged_by_the_v4_inside() {
        for text in [
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "::ffff:169.254.169.254",
            "64:ff9b::7f00:1",
            "64:ff9b::a00:5",
            "64:ff9b::c0a8:101",
            "2002:7f00:1::1",
            "2002:a9fe:a9fe::1",
        ] {
            assert!(!is_global(ip(text)), "{text}");
        }
        for text in ["::ffff:8.8.8.8", "64:ff9b::808:808", "2002:808:808::1"] {
            assert!(is_global(ip(text)), "{text}");
        }
    }

    #[test]
    fn resolver_keeps_global_addresses_and_fails_when_none_remain() {
        let addr = |text: &str| SocketAddr::new(ip(text), 0);
        let mixed = vec![addr("10.0.0.5"), addr("8.8.8.8"), addr("::1")];
        assert_eq!(keep_global(mixed).unwrap(), vec![addr("8.8.8.8")]);
        assert!(keep_global(vec![addr("127.0.0.1"), addr("fd00::1")]).is_err());
        assert!(keep_global(Vec::new()).is_err());
    }

    #[tokio::test]
    async fn the_real_resolver_refuses_a_name_that_points_inward() {
        use reqwest::dns::Resolve;
        // `localhost` resolves to loopback only, with no network needed.
        let name: reqwest::dns::Name = "localhost".parse().unwrap();
        assert!(GlobalOnly.resolve(name).await.is_err());
    }
}
