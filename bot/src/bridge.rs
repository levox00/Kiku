//! Local control bridge, Studio session lifecycle and release helpers.
//!
//! Ported from:
//! - `setup/control-bridge.mjs` (HTTP bridge, token file, routes, auth, body
//!   limits, SSE brain events)
//! - `setup/studio-session.mjs` (session key parsing, status markers, launcher
//!   lock, parent watch, lifecycle)
//! - the pure version helpers of `setup/studio-update.mjs`
//!
//! The bridge listens on `127.0.0.1` only. The bearer token lives in
//! `<dataDir>/control-token`, is created on first start and never appears in a
//! response or a log line.
//!
//! Still JavaScript on purpose (they need Discord, git or process control):
//! - `connectStudioBot` (gateway login and command registration)
//! - `studioHostEnv` (launcher environment)
//! - `latest` / `clean` / `stage` / `activate` / `main` of the update pipeline
//! - the scoped brain service stream (`brain-service-stream.mjs`)
//!
//! The bridge itself does not own the store: register an [`EventSource`] with
//! [`ControlBridge::register_brain_events`]. [`StoreEventSource`] adapts a
//! shared [`crate::store::Store`].

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::io::{self, Write as _};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::http::header::{
    HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_LENGTH,
    CONTENT_TYPE,
};
use axum::http::{Method, Request, Response, StatusCode};
use axum::Router;
use futures_util::stream::{self, Stream, StreamExt};
use futures_util::FutureExt;
use serde_json::{json, Value};
use tokio::sync::watch;
use tokio::time::Interval;
use uuid::Uuid;

use crate::store::Store;

/// Default request body limit (64 KiB).
pub const MAX_BODY: usize = 64 * 1024;
/// Limit for a server-profile upload (`POST /api/integrations`, page `profile`).
pub const PROFILE_BODY_LIMIT: usize = 530 * 1024;
/// SSE keep-alive interval.
pub const SSE_HEARTBEAT: Duration = Duration::from_secs(15);
/// Events replayed per store read.
pub const SSE_REPLAY_BATCH: usize = 200;
/// Poll interval of the stream while no notification arrives.
const SSE_POLL: Duration = Duration::from_millis(250);

/// GET routes that expose private state even though they have no body.
pub const PRIVATE_GETS: [&str; 9] = [
    "/api/personality",
    "/api/members",
    "/api/log",
    "/api/live-timing",
    "/api/servers",
    "/api/moderation",
    "/api/integrations",
    "/api/discord",
    "/api/discord/stop",
];

/// Status codes the Studio launcher understands.
pub const STUDIO_CODES: [&str; 14] = [
    "starting", "login", "registering", "ready", "stopping", "token", "intents", "guild", "port",
    "locked", "config", "custom", "network", "startup",
];

// ---------------------------------------------------------------------------
// Bridge requests and replies
// ---------------------------------------------------------------------------

/// A request handed to a registered bridge route.
#[derive(Clone, Debug)]
pub struct BridgeRequest {
    pub method: Method,
    pub path: String,
    /// First value per query key, like `URLSearchParams.get`.
    pub query: HashMap<String, String>,
    /// Parsed JSON body. `Value::Null` for GET, `{}` for an empty body.
    pub body: Value,
    /// Bearer token matched.
    pub authorized: bool,
    pub headers: HeaderMap,
}

impl BridgeRequest {
    /// Case-insensitive header lookup.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

/// Response of a bridge route.
pub enum Reply {
    /// JSON response. Sent with `Content-Type: application/json` and
    /// `Cache-Control: no-store`.
    Body {
        status: u16,
        body: Value,
        headers: HeaderMap,
    },
    /// The route built its own response (SSE streams).
    Response(Response<Body>),
}

impl Reply {
    /// `200 {"ok":true}`.
    pub fn empty() -> Self {
        Self::ok(json!({ "ok": true }))
    }

    /// `200` with a JSON body.
    pub fn ok(body: Value) -> Self {
        Self::json(200, body)
    }

    /// A JSON response with the given status.
    pub fn json(status: u16, body: Value) -> Self {
        Self::Body {
            status,
            body,
            headers: HeaderMap::new(),
        }
    }

    /// `500 {"error":<message>}`, like a thrown route handler in the
    /// JavaScript bridge (the message is cut to 300 characters).
    pub fn error(message: impl Into<String>) -> Self {
        let message = message.into();
        Self::json(500, json!({ "error": truncate(&message, 300) }))
    }

    /// A response the route owns completely.
    pub fn response(response: Response<Body>) -> Self {
        Self::Response(response)
    }

    /// Replace the status of a JSON reply.
    pub fn status(mut self, status: u16) -> Self {
        if let Self::Body { status: current, .. } = &mut self {
            *current = status;
        }
        self
    }

    /// Add a header to a JSON reply.
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        if let Self::Body { headers, .. } = &mut self {
            headers.insert(name, value);
        }
        self
    }
}

/// Boxed route future.
pub type BoxFuture = Pin<Box<dyn Future<Output = Reply> + Send>>;
/// Registered route handler.
pub type Handler = Arc<dyn Fn(BridgeRequest) -> BoxFuture + Send + Sync>;

/// Exact routes and `*` prefix routes (`/api/brain/node/*`).
#[derive(Clone, Default)]
pub struct Routes {
    handlers: HashMap<String, Handler>,
}

impl Routes {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an async handler. A key ending in `*` matches every path
    /// with that prefix; the longest prefix wins.
    pub fn insert<F, Fut>(&mut self, path: impl Into<String>, handler: F)
    where
        F: Fn(BridgeRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Reply> + Send + 'static,
    {
        let handler: Handler = Arc::new(move |request: BridgeRequest| Box::pin(handler(request)));
        self.handlers.insert(path.into(), handler);
    }

    /// Matching route: an exact path first, then the longest `*` prefix.
    pub fn route(&self, path: &str) -> Option<Handler> {
        if let Some(handler) = self.handlers.get(path) {
            return Some(handler.clone());
        }
        let mut best: Option<(&str, &Handler)> = None;
        for (key, handler) in &self.handlers {
            let Some(prefix) = key.strip_suffix('*') else {
                continue;
            };
            if path.starts_with(prefix)
                && best.is_none_or(|(current, _)| prefix.len() > current.len())
            {
                best = Some((prefix, handler));
            }
        }
        best.map(|(_, handler)| handler.clone())
    }

    pub fn len(&self) -> usize {
        self.handlers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }
}

impl IntoIterator for Routes {
    type Item = (String, Handler);
    type IntoIter = std::collections::hash_map::IntoIter<String, Handler>;

    fn into_iter(self) -> Self::IntoIter {
        self.handlers.into_iter()
    }
}

impl<'a> IntoIterator for &'a Routes {
    type Item = (&'a String, &'a Handler);
    type IntoIter = std::collections::hash_map::Iter<'a, String, Handler>;

    fn into_iter(self) -> Self::IntoIter {
        self.handlers.iter()
    }
}

/// GET is public unless it reads private state. Every other method requires
/// the token.
pub fn is_private_get(path: &str) -> bool {
    path.starts_with("/api/brain/") || PRIVATE_GETS.contains(&path)
}

/// Constant-time byte comparison. Length differences are visible (as in the
/// JS `timingSafeEqual` wrapper, which rejects different lengths first).
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() || left.is_empty() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    let Some(value) = headers.get(AUTHORIZATION) else {
        return false;
    };
    let Ok(value) = value.to_str() else {
        return false;
    };
    let Some(given) = value.strip_prefix("Bearer ") else {
        return false;
    };
    constant_time_eq(given.as_bytes(), token.as_bytes())
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn json_response(status: u16, body: Value) -> Response<Body> {
    let payload =
        serde_json::to_vec(&body).unwrap_or_else(|_| br#"{"error":"Internal error."}"#.to_vec());
    let length = payload.len();
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = Response::new(Body::from(payload));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(value) = HeaderValue::from_str(&length.to_string()) {
        headers.insert(CONTENT_LENGTH, value);
    }
    response
}

fn reply_response(reply: Reply) -> Response<Body> {
    match reply {
        Reply::Response(response) => response,
        Reply::Body {
            status,
            body,
            headers,
        } => {
            let mut response = json_response(status, body);
            for (name, value) in headers.iter() {
                response.headers_mut().insert(name.clone(), value.clone());
            }
            response
        }
    }
}

fn query_map(raw: Option<&str>) -> HashMap<String, String> {
    let mut values = HashMap::new();
    if let Some(raw) = raw {
        for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
            values.entry(key.into_owned()).or_insert(value.into_owned());
        }
    }
    values
}

enum ReadBodyError {
    TooLarge,
    Broken,
}

async fn read_body(body: Body, limit: usize) -> Result<Bytes, ReadBodyError> {
    let mut chunks = body.into_data_stream();
    let mut out: Vec<u8> = Vec::new();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|_| ReadBodyError::Broken)?;
        if out.len() + chunk.len() > limit {
            return Err(ReadBodyError::TooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(out))
}

// ---------------------------------------------------------------------------
// Brain event source and SSE
// ---------------------------------------------------------------------------

/// Read access to the durable brain outbox.
pub trait EventSource: Send + Sync {
    /// Events newer than `seq`, ordered by sequence.
    fn events_since(&self, seq: i64, limit: usize) -> Result<Vec<Value>, String>;
    /// Highest stored sequence (`0` when empty).
    fn event_head(&self) -> Result<i64, String>;
}

/// Adapts the shared store to an [`EventSource`].
///
/// `scope` is passed through to [`Store::events_since`]. The current store
/// implementation treats `None` as a SQL scope filter (only events whose scope
/// column is NULL), so a scoped host should pass its guild scope here.
pub struct StoreEventSource {
    store: Arc<Mutex<Store>>,
    scope: Option<String>,
}

impl StoreEventSource {
    pub fn new(store: Arc<Mutex<Store>>, scope: Option<String>) -> Self {
        Self { store, scope }
    }

    pub fn shared(store: Arc<Mutex<Store>>, scope: Option<String>) -> Arc<dyn EventSource> {
        Arc::new(Self::new(store, scope))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Store>, String> {
        self.store
            .lock()
            .map_err(|_| "Store lock poisoned.".to_string())
    }
}

impl EventSource for StoreEventSource {
    fn events_since(&self, seq: i64, limit: usize) -> Result<Vec<Value>, String> {
        let store = self.lock()?;
        store
            .events_since(seq, limit, self.scope.as_deref())
            .map_err(|error| error.to_string())
    }

    fn event_head(&self) -> Result<i64, String> {
        let store = self.lock()?;
        store.event_head().map_err(|error| error.to_string())
    }
}

/// One SSE frame: `id:` / `event: brain` / `data:` with a JSON body.
pub fn event_frame(event: &Value) -> String {
    let id = event.get("seq").and_then(Value::as_i64).unwrap_or(0);
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
    format!("id: {id}\nevent: brain\ndata: {data}\n\n")
}

/// Cursor parsing for `since` / `Last-Event-ID`:
/// `Math.max(0, Math.floor(Number(raw) || 0))`.
pub fn parse_since(raw: &str) -> i64 {
    match raw.trim().parse::<f64>() {
        Ok(value) if value.is_finite() => value.floor().max(0.0) as i64,
        _ => 0,
    }
}

struct SseState {
    source: Arc<dyn EventSource>,
    cursor: i64,
    shutdown: watch::Receiver<bool>,
    interval: Interval,
    last_ping: Instant,
    started: bool,
}

fn sse_stream(
    source: Arc<dyn EventSource>,
    since: i64,
    shutdown: watch::Receiver<bool>,
) -> impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
    let state = SseState {
        source,
        cursor: since,
        shutdown,
        interval: tokio::time::interval(SSE_POLL),
        last_ping: Instant::now(),
        started: false,
    };
    stream::unfold(state, |mut state| async move {
        if !state.started {
            state.started = true;
            return Some((Ok(Bytes::from_static(b": connected\n\n")), state));
        }
        loop {
            state.interval.tick().await;
            if *state.shutdown.borrow() {
                return None;
            }
            match state.source.events_since(state.cursor, SSE_REPLAY_BATCH) {
                Ok(events) => {
                    if !events.is_empty() {
                        let mut payload = String::new();
                        for event in events {
                            if let Some(seq) = event.get("seq").and_then(Value::as_i64) {
                                if seq > state.cursor {
                                    state.cursor = seq;
                                }
                            }
                            payload.push_str(&event_frame(&event));
                        }
                        if !payload.is_empty() {
                            return Some((Ok(Bytes::from(payload)), state));
                        }
                    }
                }
                Err(_) => return None,
            }
            if state.last_ping.elapsed() >= SSE_HEARTBEAT {
                state.last_ping = Instant::now();
                return Some((Ok(Bytes::from_static(b": ping\n\n")), state));
            }
        }
    })
}

fn brain_event_response(
    source: Arc<dyn EventSource>,
    since: i64,
    shutdown: watch::Receiver<bool>,
) -> Response<Body> {
    if *shutdown.borrow() {
        return json_response(503, json!({ "error": "Stream closed." }));
    }
    // A cursor beyond the log is a stale client: replay from the head instead
    // of waiting for a sequence that can no longer arrive.
    let head = source.event_head().unwrap_or(since).max(0);
    let cursor = since.clamp(0, head);
    let stream = sse_stream(source, cursor, shutdown);
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(CACHE_CONTROL, "no-store")
        .header(CONNECTION, "keep-alive")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

// ---------------------------------------------------------------------------
// Control bridge
// ---------------------------------------------------------------------------

struct BridgeInner {
    routes: RwLock<Routes>,
    token: String,
    token_file: PathBuf,
    port: u16,
    shutdown: watch::Sender<bool>,
    closing: AtomicBool,
    on_request: Option<Arc<dyn Fn() + Send + Sync>>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
}

/// Bridge options.
pub struct BridgeConfig {
    pub data_dir: PathBuf,
    pub port: u16,
    pub routes: Routes,
    pub on_request: Option<Arc<dyn Fn() + Send + Sync>>,
    pub log: Option<Arc<dyn Fn(&str) + Send + Sync>>,
}

impl BridgeConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            port: 8765,
            routes: Routes::new(),
            on_request: None,
            log: None,
        }
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn with_routes(mut self, routes: Routes) -> Self {
        self.routes = routes;
        self
    }

    pub fn with_on_request(mut self, on_request: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_request = Some(on_request);
        self
    }

    pub fn with_log(mut self, log: Arc<dyn Fn(&str) + Send + Sync>) -> Self {
        self.log = Some(log);
        self
    }
}

/// Local HTTP control bridge.
pub struct ControlBridge {
    state: Arc<BridgeInner>,
    task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl ControlBridge {
    /// Bind `127.0.0.1:<port>` and serve until [`ControlBridge::close`].
    pub async fn start(config: BridgeConfig) -> io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port)).await?;
        let port = listener.local_addr()?.port();
        let (shutdown, _) = watch::channel(false);
        let state = Arc::new(BridgeInner::new(&config, port, shutdown)?);
        let application = application(state.clone());
        let mut shutdown_rx = state.shutdown.subscribe();
        let log = state.log.clone();
        let task = tokio::spawn(async move {
            let result = axum::serve(listener, application)
                .with_graceful_shutdown(async move {
                    if *shutdown_rx.borrow() {
                        return;
                    }
                    while shutdown_rx.changed().await.is_ok() {
                        if *shutdown_rx.borrow() {
                            return;
                        }
                    }
                })
                .await;
            if let Err(error) = result {
                log(&format!("[Control] Bridge failed: {error}"));
            }
        });
        (state.log)(&format!("[Control] Bridge on http://127.0.0.1:{port}"));
        Ok(Self {
            state,
            task: tokio::sync::Mutex::new(Some(task)),
        })
    }

    /// Actual bound port (0 when constructed without a socket).
    pub fn port(&self) -> u16 {
        self.state.port
    }

    /// Path of the bearer token file.
    pub fn token_file(&self) -> &Path {
        &self.state.token_file
    }

    /// Current bearer token (never send it to Discord or Studio).
    pub fn token(&self) -> &str {
        &self.state.token
    }

    /// Add or replace a route while running. Later registrations win.
    pub fn register<F, Fut>(&self, path: impl Into<String>, handler: F)
    where
        F: Fn(BridgeRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Reply> + Send + 'static,
    {
        self.state
            .routes
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .insert(path, handler);
    }

    /// Serve `GET /api/brain/events/stream` from an [`EventSource`].
    pub fn register_brain_events(&self, source: Arc<dyn EventSource>) {
        let shutdown = self.state.shutdown.clone();
        self.register(
            "/api/brain/events/stream",
            move |request: BridgeRequest| {
                let source = source.clone();
                let shutdown = shutdown.clone();
                async move {
                    let raw = request
                        .query
                        .get("since")
                        .cloned()
                        .or_else(|| request.header("last-event-id").map(str::to_string))
                        .unwrap_or_else(|| "0".to_string());
                    let since = parse_since(&raw);
                    Reply::response(brain_event_response(source, since, shutdown.subscribe()))
                }
            },
        );
    }

    /// Router for embedding and tests (shares the same routes and shutdown).
    pub fn router(&self) -> Router {
        application(self.state.clone())
    }

    /// Stop accepting requests, end open streams and wait for the server task.
    pub async fn close(&self) {
        self.state.closing.store(true, Ordering::SeqCst);
        let _ = self.state.shutdown.send(true);
        let handle = self.task.lock().await.take();
        if let Some(mut handle) = handle {
            if tokio::time::timeout(Duration::from_secs(10), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
    }

    #[cfg(test)]
    fn detached(config: BridgeConfig) -> io::Result<Self> {
        let (shutdown, _) = watch::channel(false);
        let state = Arc::new(BridgeInner::new(&config, 0, shutdown)?);
        Ok(Self {
            state,
            task: tokio::sync::Mutex::new(None),
        })
    }
}

impl Drop for ControlBridge {
    fn drop(&mut self) {
        let _ = self.state.shutdown.send(true);
        if let Ok(mut task) = self.task.try_lock() {
            if let Some(handle) = task.take() {
                handle.abort();
            }
        }
    }
}

impl BridgeInner {
    fn new(config: &BridgeConfig, port: u16, shutdown: watch::Sender<bool>) -> io::Result<Self> {
        let token_file = config.data_dir.join("control-token");
        let token = ensure_token(&config.data_dir, &token_file)?;
        Ok(Self {
            routes: RwLock::new(config.routes.clone()),
            token,
            token_file,
            port,
            shutdown,
            closing: AtomicBool::new(false),
            on_request: config.on_request.clone(),
            log: config
                .log
                .clone()
                .unwrap_or_else(|| Arc::new(|line: &str| println!("{line}"))),
        })
    }
}

fn application(state: Arc<BridgeInner>) -> Router {
    Router::new().fallback(move |request: Request<Body>| {
        let state = state.clone();
        async move { dispatch(state, request).await }
    })
}

async fn dispatch(state: Arc<BridgeInner>, request: Request<Body>) -> Response<Body> {
    if let Some(on_request) = &state.on_request {
        on_request();
    }
    let (parts, body) = request.into_parts();
    let path = parts.uri.path().to_string();
    let query = query_map(parts.uri.query());
    let route = {
        let routes = state
            .routes
            .read()
            .unwrap_or_else(|error| error.into_inner());
        routes.route(&path)
    };
    let Some(handler) = route else {
        return json_response(404, json!({ "error": "Not found." }));
    };
    let authorized = authorized(&parts.headers, &state.token);
    if (parts.method != Method::GET || is_private_get(&path)) && !authorized {
        return json_response(401, json!({ "error": "Unauthorized." }));
    }
    let mut value = Value::Null;
    if parts.method != Method::GET {
        let profile = parts.method == Method::POST && path == "/api/integrations";
        let limit = if profile { PROFILE_BODY_LIMIT } else { MAX_BODY };
        let bytes = match read_body(body, limit).await {
            Ok(bytes) => bytes,
            Err(ReadBodyError::TooLarge) => {
                return json_response(413, json!({ "error": "Body too large." }))
            }
            Err(ReadBodyError::Broken) => {
                return json_response(400, json!({ "error": "Invalid JSON." }))
            }
        };
        value = if bytes.is_empty() {
            json!({})
        } else {
            match serde_json::from_slice::<Value>(&bytes) {
                Ok(value) => value,
                Err(_) => return json_response(400, json!({ "error": "Invalid JSON." })),
            }
        };
        if bytes.len() > MAX_BODY && value.get("page").and_then(Value::as_str) != Some("profile") {
            return json_response(413, json!({ "error": "Body too large." }));
        }
    }
    let request = BridgeRequest {
        method: parts.method,
        path,
        query,
        body: value,
        authorized,
        headers: parts.headers,
    };
    match AssertUnwindSafe(handler(request)).catch_unwind().await {
        Ok(reply) => reply_response(reply),
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|value| value.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "Internal error.".to_string());
            json_response(500, json!({ "error": truncate(&message, 300) }))
        }
    }
}

// ---------------------------------------------------------------------------
// Token file
// ---------------------------------------------------------------------------

/// Read `<dataDir>/control-token`, or create it with 24 random bytes hex.
pub fn ensure_token(data_dir: &Path, token_file: &Path) -> io::Result<String> {
    if let Ok(text) = std::fs::read_to_string(token_file) {
        let token = text.trim();
        if !token.is_empty() {
            return Ok(token.to_string());
        }
    }
    std::fs::create_dir_all(data_dir)?;
    let token = random_token();
    write_private(token_file, token.as_bytes())?;
    Ok(token)
}

fn random_token() -> String {
    // UUID v4 carries OS randomness from `getrandom`; two values hold 24 bytes
    // of entropy even after the fixed version/variant bits.
    let mut token = String::with_capacity(48);
    while token.len() < 48 {
        token.push_str(&Uuid::new_v4().simple().to_string());
    }
    token.truncate(48);
    token
}

fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)
}

// ---------------------------------------------------------------------------
// Studio session
// ---------------------------------------------------------------------------

/// 32 hex characters, generated by Studio for one managed launch.
#[derive(Clone, PartialEq, Eq)]
pub struct StudioSession {
    pub key: String,
    pub parent: u32,
}

impl std::fmt::Debug for StudioSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the key.
        formatter
            .debug_struct("StudioSession")
            .field("key", &"<redacted>")
            .field("parent", &self.parent)
            .finish()
    }
}

/// A session (#) or startup failure from `setup/studio-session.mjs`.
#[derive(Debug, Clone)]
pub struct StudioError {
    status: &'static str,
    message: String,
}

impl StudioError {
    pub fn new(status: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// The `studioStatus` code.
    pub fn status(&self) -> &'static str {
        self.status
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Status code a launcher should print, including the generic mappings.
    pub fn startup_status(&self) -> &'static str {
        let error = StartupError {
            studio_status: Some(self.status.to_string()),
            message: self.message.clone(),
            ..StartupError::default()
        };
        startup_status(&error)
    }
}

impl std::fmt::Display for StudioError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for StudioError {}

/// Arbitrary startup error (gateway close code, HTTP status, message).
#[derive(Debug, Clone, Default)]
pub struct StartupError {
    pub studio_status: Option<String>,
    pub code: Option<String>,
    pub status: Option<u16>,
    pub message: String,
}

impl StartupError {
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn code(code: impl Into<String>) -> Self {
        Self {
            code: Some(code.into()),
            ..Self::default()
        }
    }

    pub fn status(status: u16) -> Self {
        Self {
            status: Some(status),
            ..Self::default()
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }
}

fn config_error() -> StudioError {
    StudioError::new("config", "Invalid Studio startup parameters.")
}

/// Consume `KIKU_STUDIO_SESSION` and `KIKU_STUDIO_PARENT` from a map.
///
/// Both variables are removed before validation, so a failure never leaves the
/// key behind for a worker to inherit.
pub fn take_studio_session(
    env: &mut HashMap<String, String>,
) -> Result<Option<StudioSession>, StudioError> {
    let key = env.remove("KIKU_STUDIO_SESSION");
    let parent = env.remove("KIKU_STUDIO_PARENT");
    // A missing key (or an explicitly empty one) is a manual host.
    let Some(key) = key.filter(|key| !key.is_empty()) else {
        return Ok(None);
    };
    if !valid_session_key(&key) {
        return Err(config_error());
    }
    let parent = match parent {
        None => 0,
        Some(value) if value.is_empty() => 0,
        Some(value) => {
            let digits = value.len() <= 10
                && value.bytes().all(|byte| byte.is_ascii_digit())
                && !value.starts_with('0');
            if !digits {
                return Err(config_error());
            }
            let parsed: u64 = value.parse().map_err(|_| config_error())?;
            if parsed == 0 || parsed > 0x7fff_ffff {
                return Err(config_error());
            }
            parsed as u32
        }
    };
    Ok(Some(StudioSession { key, parent }))
}

/// Read and remove the Studio session variables from the process environment.
///
/// Call once during startup, before any worker thread exists.
pub fn take_studio_session_process() -> Result<Option<StudioSession>, StudioError> {
    let mut env = HashMap::new();
    for name in ["KIKU_STUDIO_SESSION", "KIKU_STUDIO_PARENT"] {
        let value = std::env::var_os(name);
        // SAFETY: documented startup call, before worker threads are spawned.
        unsafe { std::env::remove_var(name) };
        if let Some(value) = value {
            env.insert(name.to_string(), value.to_string_lossy().into_owned());
        }
    }
    take_studio_session(&mut env)
}

/// `^[a-fA-F0-9]{32}$`.
pub fn valid_session_key(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------
// Startup status and markers
// ---------------------------------------------------------------------------

/// Map a startup error to the safe code the launcher prints.
pub fn startup_status(error: &StartupError) -> &'static str {
    startup_status_or(error, "startup")
}

/// Map a startup error, with an explicit fallback code.
pub fn startup_status_or(error: &StartupError, fallback: &'static str) -> &'static str {
    if let Some(status) = error.studio_status.as_deref() {
        if let Some(code) = STUDIO_CODES.iter().copied().find(|code| *code == status) {
            return code;
        }
    }
    let message = error.message.to_lowercase();
    let code = error.code.as_deref().unwrap_or("");
    if code == "TokenInvalid"
        || code == "4004"
        || error.status == Some(401)
        || message.contains("authentication failed")
        || message.contains("discord_token")
    {
        return "token";
    }
    if matches!(code, "4013" | "4014")
        || message.contains("invalid intents")
        || message.contains("disallowed intents")
    {
        return "intents";
    }
    if message.contains("discord_guild_id") || matches!(code, "10004" | "50001" | "50013") {
        return "guild";
    }
    if code == "EADDRINUSE" {
        return "port";
    }
    if matches!(
        code,
        "ENOTFOUND" | "ECONNRESET" | "ETIMEDOUT" | "ECONNREFUSED" | "EAI_AGAIN"
    ) {
        return "network";
    }
    fallback
}

/// Write `KIKU_STUDIO_STATUS=<code>` to stdout for a managed host.
pub fn studio_marker(session: Option<&StudioSession>, code: &str) {
    studio_marker_with(session, code, |line| println!("{line}"));
}

/// Marker with a custom writer. Unknown codes collapse to `startup`.
pub fn studio_marker_with<F>(session: Option<&StudioSession>, code: &str, mut write: F)
where
    F: FnMut(&str),
{
    if session.is_none() {
        return;
    }
    let code = if STUDIO_CODES.contains(&code) {
        code
    } else {
        "startup"
    };
    write(&format!("KIKU_STUDIO_STATUS={code}"));
}

// ---------------------------------------------------------------------------
// Parent watch
// ---------------------------------------------------------------------------

/// Zero-signal process probe, like `process.kill(pid, 0)`.
/// Lack of access never proves that a process is gone.
#[cfg(windows)]
fn process_exists(pid: u32) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut std::ffi::c_void;
        fn CloseHandle(object: *mut std::ffi::c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // SAFETY: both calls use a plain process handle; the handle is closed
    // before returning.
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            let code = io::Error::last_os_error().raw_os_error().unwrap_or(0);
            // ERROR_INVALID_PARAMETER / ERROR_NOT_FOUND: no such process.
            return code != 87 && code != 1168;
        }
        CloseHandle(handle);
        true
    }
}

#[cfg(unix)]
fn process_exists(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(process_id: i32, signal: i32) -> i32;
    }
    const ESRCH: i32 = 3;
    // SAFETY: signal 0 only checks for existence.
    unsafe {
        if kill(pid as i32, 0) == 0 {
            true
        } else {
            io::Error::last_os_error().raw_os_error() != Some(ESRCH)
        }
    }
}

#[cfg(not(any(windows, unix)))]
fn process_exists(_pid: u32) -> bool {
    true
}

/// Polls the Studio owner process every 500 ms.
#[derive(Clone)]
pub struct ParentWatch {
    parent: u32,
    exists: Arc<dyn Fn(u32) -> bool + Send + Sync>,
    on_exit: Arc<dyn Fn() + Send + Sync>,
    closed: Arc<AtomicBool>,
}

impl ParentWatch {
    /// One existence check (the interval calls this).
    pub fn check(&self) {
        if self.parent > 0 && !(self.exists)(self.parent) {
            (self.on_exit)();
        }
    }

    /// Stop polling. The worker thread exits at its next tick.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// Watch the Studio process; `parent == 0` (manual host) starts no timer.
pub fn watch_studio_parent<F>(session: Option<&StudioSession>, on_exit: F) -> ParentWatch
where
    F: Fn() + Send + Sync + 'static,
{
    watch_studio_parent_with(session, on_exit, process_exists, Duration::from_millis(500))
}

/// Parent watch with an injectable existence probe and interval.
pub fn watch_studio_parent_with<F, E>(
    session: Option<&StudioSession>,
    on_exit: F,
    exists: E,
    interval: Duration,
) -> ParentWatch
where
    F: Fn() + Send + Sync + 'static,
    E: Fn(u32) -> bool + Send + Sync + 'static,
{
    let watch = ParentWatch {
        parent: session.map_or(0, |session| session.parent),
        exists: Arc::new(exists),
        on_exit: Arc::new(on_exit),
        closed: Arc::new(AtomicBool::new(false)),
    };
    if watch.parent > 0 {
        let worker = watch.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(interval);
            if worker.closed.load(Ordering::SeqCst) {
                break;
            }
            worker.check();
        });
    }
    watch
}

// ---------------------------------------------------------------------------
// Launcher lock
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn locked_error() -> StudioError {
    StudioError::new("locked", "Another launcher is running. Stop it first.")
}

fn io_error(error: io::Error) -> StudioError {
    StudioError::new("startup", error.to_string())
}

/// Exclusive `<root>/data/launcher.lock`. Removed on drop when it still holds
/// this process's record.
#[derive(Debug)]
pub struct LauncherGuard {
    path: PathBuf,
    record: String,
}

impl LauncherGuard {
    /// Release explicitly. `Drop` does the same when the guard goes out of scope.
    pub fn release(self) {}
}

impl Drop for LauncherGuard {
    fn drop(&mut self) {
        if let Ok(current) = std::fs::read_to_string(&self.path) {
            if current == self.record {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

/// Acquire the launcher lock with the real process probe.
pub fn acquire_launcher_lock(root: &Path) -> Result<LauncherGuard, StudioError> {
    acquire_launcher_lock_with(root, process_exists)
}

/// Acquire the launcher lock. Stale recovery is serialized through
/// `launcher.lock.recover` so two starting processes cannot remove each
/// other's fresh lock.
pub fn acquire_launcher_lock_with<E>(root: &Path, exists: E) -> Result<LauncherGuard, StudioError>
where
    E: Fn(u32) -> bool,
{
    let dir = root.join("data");
    std::fs::create_dir_all(&dir).map_err(io_error)?;
    let path = dir.join("launcher.lock");
    let record = json!({ "pid": std::process::id(), "started": now_ms() }).to_string();
    match create_lock(&path, &record) {
        Ok(()) => {
            return Ok(LauncherGuard { path, record });
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(io_error(error)),
    }

    let mut recovery_path = path.as_os_str().to_owned();
    recovery_path.push(".recover");
    let recovery_path = PathBuf::from(recovery_path);
    let _cleanup = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&recovery_path)
    {
        Ok(file) => {
            drop(file);
            RemoveFile(recovery_path.clone())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(locked_error())
        }
        Err(error) => return Err(io_error(error)),
    };

    let stale = match read_lock_pid(&path) {
        Some(pid) if pid > 0 => !exists(pid),
        _ => lock_is_old(&path),
    };
    if !stale {
        return Err(locked_error());
    }
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(locked_error()),
        Err(error) => return Err(io_error(error)),
    }
    match create_lock(&path, &record) {
        Ok(()) => Ok(LauncherGuard { path, record }),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
            ) =>
        {
            Err(locked_error())
        }
        Err(error) => Err(io_error(error)),
    }
}

struct RemoveFile(PathBuf);

impl Drop for RemoveFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn create_lock(path: &Path, record: &str) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(record.as_bytes())
}

fn read_lock_pid(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let pid = value.get("pid")?.as_u64()?;
    u32::try_from(pid).ok()
}

/// An unreadable record older than ten minutes may be recovered.
fn lock_is_old(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .map(|age| age > Duration::from_secs(600))
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Studio lifecycle
// ---------------------------------------------------------------------------

/// Callbacks and options for [`StudioLifecycle`].
pub struct LifecycleCallbacks {
    pub connected: Box<dyn Fn() -> bool + Send + Sync>,
    pub busy: Box<dyn Fn() -> bool + Send + Sync>,
    /// Reserve the shutdown synchronously and drain in the background. Do not
    /// await the bridge inside its own request.
    pub shutdown: Box<dyn Fn() + Send + Sync>,
    pub write: Box<dyn Fn(&str) + Send + Sync>,
    pub exists: Box<dyn Fn(u32) -> bool + Send + Sync>,
    pub local_only: bool,
}

impl LifecycleCallbacks {
    pub fn new(
        connected: impl Fn() -> bool + Send + Sync + 'static,
        busy: impl Fn() -> bool + Send + Sync + 'static,
        shutdown: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            connected: Box::new(connected),
            busy: Box::new(busy),
            shutdown: Box::new(shutdown),
            write: Box::new(|line: &str| println!("{line}")),
            exists: Box::new(process_exists),
            local_only: false,
        }
    }

    pub fn with_writer(mut self, write: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.write = Box::new(write);
        self
    }

    pub fn with_exists(mut self, exists: impl Fn(u32) -> bool + Send + Sync + 'static) -> Self {
        self.exists = Box::new(exists);
        self
    }

    pub fn with_local_only(mut self, local_only: bool) -> Self {
        self.local_only = local_only;
        self
    }
}

struct LifecycleInner {
    session: Option<StudioSession>,
    phase: Mutex<&'static str>,
    mutations: AtomicUsize,
    stop_lock: Mutex<()>,
    connected: Box<dyn Fn() -> bool + Send + Sync>,
    busy: Box<dyn Fn() -> bool + Send + Sync>,
    shutdown: Box<dyn Fn() + Send + Sync>,
    write: Box<dyn Fn(&str) + Send + Sync>,
    local_only: bool,
    watch: Mutex<Option<ParentWatch>>,
}

/// Login → registering → ready → stopping, with Studio ownership and a busy
/// guard for in-flight writes.
#[derive(Clone)]
pub struct StudioLifecycle {
    inner: Arc<LifecycleInner>,
}

impl StudioLifecycle {
    pub fn new(session: Option<StudioSession>, callbacks: LifecycleCallbacks) -> Self {
        let LifecycleCallbacks {
            connected,
            busy,
            shutdown,
            write,
            exists,
            local_only,
        } = callbacks;
        let inner = Arc::new(LifecycleInner {
            session: session.clone(),
            phase: Mutex::new("login"),
            mutations: AtomicUsize::new(0),
            stop_lock: Mutex::new(()),
            connected,
            busy,
            shutdown,
            write,
            local_only,
            watch: Mutex::new(None),
        });
        let weak = Arc::downgrade(&inner);
        let watch = watch_studio_parent_with(
            session.as_ref(),
            move || {
                if let Some(inner) = weak.upgrade() {
                    stop_inner(&inner);
                }
            },
            exists,
            Duration::from_millis(500),
        );
        *inner
            .watch
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(watch);
        Self { inner }
    }

    pub fn stopping(&self) -> bool {
        self.phase() == "stopping"
    }

    fn phase(&self) -> &'static str {
        *self
            .inner
            .phase
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn update(&self, phase: &'static str) {
        *self
            .inner
            .phase
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = phase;
        studio_marker_with(self.inner.session.as_ref(), phase, |line| {
            (self.inner.write)(line)
        });
    }

    fn watch(&self) -> Option<ParentWatch> {
        self.inner
            .watch
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn check_parent(&self) {
        if let Some(watch) = self.watch() {
            watch.check();
        }
    }

    /// Start of the Discord login phase.
    pub fn login(&self) {
        self.check_parent();
        if !self.stopping() {
            self.update("login");
        }
    }

    /// Gateway connected, registering commands.
    pub fn registering(&self) {
        if !self.stopping() {
            self.update("registering");
        }
    }

    /// Commands registered. The marker is only written while the gateway is
    /// connected, so a reconnect is visible as `reconnecting`.
    pub fn ready(&self) {
        self.check_parent();
        if !self.stopping() {
            *self
                .inner
                .phase
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = "ready";
            if (self.inner.connected)() {
                studio_marker_with(self.inner.session.as_ref(), "ready", |line| {
                    (self.inner.write)(line)
                });
            }
        }
    }

    /// Stop the parent watch and enter `stopping` without a marker (the stop
    /// path writes it).
    pub fn closing(&self) {
        close_inner(&self.inner);
    }

    fn request_stop(&self) -> bool {
        stop_inner(&self.inner)
    }

    fn owns(&self, value: Option<&str>) -> bool {
        let (Some(session), Some(value)) = (self.inner.session.as_ref(), value) else {
            return false;
        };
        valid_session_key(value) && constant_time_eq(value.as_bytes(), session.key.as_bytes())
    }

    /// Routes guarded by the lifecycle plus `/api/discord` and
    /// `/api/discord/stop`.
    pub fn handlers(&self, routes: Routes) -> Routes {
        let mut guarded = Routes::new();
        for (path, handler) in routes {
            let lifecycle = self.clone();
            guarded.insert(path, move |request: BridgeRequest| {
                let lifecycle = lifecycle.clone();
                let handler = handler.clone();
                async move {
                    if lifecycle.stopping() {
                        return deny(503, "stopping");
                    }
                    if request.method == Method::GET {
                        return handler(request).await;
                    }
                    lifecycle.inner.mutations.fetch_add(1, Ordering::SeqCst);
                    let _guard = MutationGuard {
                        inner: lifecycle.inner.clone(),
                    };
                    handler(request).await
                }
            });
        }
        let lifecycle = self.clone();
        guarded.insert("/api/discord", move |request: BridgeRequest| {
            let lifecycle = lifecycle.clone();
            async move { lifecycle.status_reply(request) }
        });
        let lifecycle = self.clone();
        guarded.insert("/api/discord/stop", move |request: BridgeRequest| {
            let lifecycle = lifecycle.clone();
            async move { lifecycle.stop_reply(request) }
        });
        guarded
    }

    fn status_reply(&self, request: BridgeRequest) -> Reply {
        if request.method != Method::GET {
            return deny(405, "method");
        }
        let ready = self.phase() == "ready" && (self.inner.connected)();
        let phase = self.phase();
        let mut body = json!({
            "ok": true,
            "ready": ready,
            "managed": self.inner.session.is_some(),
            "owned": self.owns(request.header("x-kiku-session")),
            "phase": if !ready && phase == "ready" { "reconnecting" } else { phase },
        });
        if self.inner.local_only {
            body["localOnly"] = Value::Bool(true);
        }
        Reply::ok(body)
    }

    fn stop_reply(&self, request: BridgeRequest) -> Reply {
        if request.method != Method::POST {
            return deny(405, "method");
        }
        if !self.owns(request.body.get("session").and_then(Value::as_str)) {
            return deny(403, "not_owned");
        }
        if !self.request_stop() {
            return deny(409, "busy");
        }
        Reply::ok(json!({ "ok": true, "stopping": true }))
            .header(CONNECTION, HeaderValue::from_static("close"))
    }
}

fn deny(status: u16, error: &str) -> Reply {
    Reply::json(status, json!({ "ok": false, "error": error }))
}

struct MutationGuard {
    inner: Arc<LifecycleInner>,
}

impl Drop for MutationGuard {
    fn drop(&mut self) {
        self.inner.mutations.fetch_sub(1, Ordering::SeqCst);
    }
}

fn close_inner(inner: &LifecycleInner) {
    if let Some(watch) = inner
        .watch
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
    {
        watch.close();
    }
    *inner
        .phase
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = "stopping";
}

fn stop_inner(inner: &LifecycleInner) -> bool {
    let _serialized = inner
        .stop_lock
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if *inner
        .phase
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        == "stopping"
    {
        return true;
    }
    if inner.mutations.load(Ordering::SeqCst) > 0 || (inner.busy)() {
        return false;
    }
    close_inner(inner);
    studio_marker_with(inner.session.as_ref(), "stopping", |line| {
        (inner.write)(line)
    });
    (inner.shutdown)();
    true
}

// ---------------------------------------------------------------------------
// Release comparison (pure part of `setup/studio-update.mjs`)
// ---------------------------------------------------------------------------

/// Release/update failure. The code is the fixed launcher code (`release`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateError {
    code: &'static str,
}

impl UpdateError {
    pub fn new(code: &'static str) -> Self {
        Self { code }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.code)
    }
}

impl std::error::Error for UpdateError {}

/// `^v(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})$`.
pub fn is_release_tag(value: &str) -> bool {
    release_version(value).is_some()
}

/// `^[a-f0-9]{40}$`.
pub fn is_release_commit(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// Is `tag` newer than `current`? Both must be release tags.
pub fn newer(tag: &str, current: &str) -> Result<bool, UpdateError> {
    let tag = release_version(tag).ok_or_else(|| UpdateError::new("release"))?;
    let current = release_version(current).ok_or_else(|| UpdateError::new("release"))?;
    for index in 0..3 {
        if tag[index] != current[index] {
            return Ok(tag[index] > current[index]);
        }
    }
    Ok(false)
}

fn release_version(value: &str) -> Option<[u64; 3]> {
    let rest = value.strip_prefix('v')?;
    let parts: Vec<&str> = rest.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut version = [0u64; 3];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 5 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        if part.len() > 1 && part.starts_with('0') {
            return None;
        }
        version[index] = part.parse().ok()?;
    }
    Some(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const KEY: &str = "0123456789abcdef0123456789abcdef";
    const OTHER: &str = "fedcba9876543210fedcba9876543210";

    fn owner() -> StudioSession {
        StudioSession {
            key: KEY.to_string(),
            parent: 0,
        }
    }

    fn request(
        method: Method,
        path: &str,
        body: Option<Value>,
        token: Option<&str>,
    ) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        builder
            .body(Body::from(
                body.map(|value| value.to_string()).unwrap_or_default(),
            ))
            .expect("request")
    }

    fn session_header(mut request: Request<Body>, session: &str) -> Request<Body> {
        request.headers_mut().insert(
            "x-kiku-session",
            HeaderValue::from_str(session).expect("session header"),
        );
        request
    }

    async fn call(bridge: &ControlBridge, request: Request<Body>) -> (u16, Value) {
        let response = bridge.router().oneshot(request).await.expect("service");
        let status = response.status().as_u16();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("json response")
        };
        (status, value)
    }

    async fn next_chunk(stream: &mut axum::body::BodyDataStream) -> Option<Bytes> {
        tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .ok()?
            .and_then(|item| item.ok())
    }

    fn test_bridge(routes: Routes) -> (ControlBridge, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("temp dir");
        let bridge = ControlBridge::detached(
            BridgeConfig::new(dir.path())
                .with_routes(routes)
                .with_log(Arc::new(|_line: &str| {})),
        )
        .expect("bridge");
        (bridge, dir)
    }

    // -----------------------------------------------------------------------
    // Token, auth, routing, body limits
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn control_token_is_created_once_and_guards_private_reads() {
        let mut routes = Routes::new();
        for path in [
            "/api/brain/snapshot",
            "/api/brain/events",
            "/api/brain/events/stream",
            "/api/personality",
            "/api/log",
            "/api/members",
            "/api/servers",
            "/api/live-timing",
            "/api/status",
        ] {
            routes.insert(path, |_request: BridgeRequest| async { Reply::empty() });
        }
        routes.insert("/api/brain/*", |_request: BridgeRequest| async {
            Reply::empty()
        });
        let (bridge, dir) = test_bridge(routes);
        let token = bridge.token().to_string();
        assert_eq!(token.len(), 48);
        assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(
            std::fs::read_to_string(bridge.token_file())
                .expect("token file")
                .trim(),
            token
        );

        // A restart reuses the existing token.
        let second = ControlBridge::detached(
            BridgeConfig::new(dir.path()).with_log(Arc::new(|_line: &str| {})),
        )
        .expect("second bridge");
        assert_eq!(second.token(), token);

        for path in [
            "/api/brain/snapshot",
            "/api/brain/events",
            "/api/brain/events/stream",
            "/api/brain/node/one",
            "/api/personality",
            "/api/log",
            "/api/members",
            "/api/servers",
            "/api/live-timing",
        ] {
            assert_eq!(
                call(&bridge, request(Method::GET, path, None, None))
                    .await
                    .0,
                401,
                "{path} without a token"
            );
            assert_eq!(
                call(&bridge, request(Method::GET, path, None, Some("deadbeef")))
                    .await
                    .0,
                401,
                "{path} with a wrong token"
            );
            assert_eq!(
                call(&bridge, request(Method::GET, path, None, Some(&token)))
                    .await
                    .0,
                200,
                "{path} with the token"
            );
        }
        assert_eq!(
            call(&bridge, request(Method::GET, "/api/status", None, None))
                .await
                .0,
            200
        );
        assert_eq!(
            call(
                &bridge,
                request(Method::POST, "/api/status", Some(json!({})), None)
            )
            .await
            .0,
            401
        );
        assert_eq!(
            call(
                &bridge,
                request(
                    Method::POST,
                    "/api/status",
                    Some(json!({})),
                    Some(&token)
                )
            )
            .await
            .0,
            200
        );
    }

    #[tokio::test]
    async fn routes_prefer_exact_paths_then_the_longest_prefix() {
        let mut routes = Routes::new();
        routes.insert("/api/plain", |_request: BridgeRequest| async {
            Reply::ok(json!({ "route": "plain" }))
        });
        routes.insert("/api/brain/*", |_request: BridgeRequest| async {
            Reply::ok(json!({ "route": "brain" }))
        });
        routes.insert("/api/brain/node/*", |_request: BridgeRequest| async {
            Reply::ok(json!({ "route": "node" }))
        });
        routes.insert("/api/brain/node/exact", |_request: BridgeRequest| async {
            Reply::ok(json!({ "route": "exact" }))
        });
        let (bridge, _dir) = test_bridge(routes);
        let token = bridge.token().to_string();

        let (status, body) = call(&bridge, request(Method::GET, "/api/plain", None, None)).await;
        assert_eq!(status, 200);
        assert_eq!(body["route"], "plain");

        for (path, route) in [
            ("/api/brain/other", "brain"),
            ("/api/brain/node/one", "node"),
            ("/api/brain/node/exact", "exact"),
        ] {
            let (status, body) = call(&bridge, request(Method::GET, path, None, Some(&token))).await;
            assert_eq!(status, 200, "{path}");
            assert_eq!(body["route"], route, "{path}");
        }

        let (status, body) = call(&bridge, request(Method::GET, "/api/missing", None, None)).await;
        assert_eq!(status, 404);
        assert_eq!(body, json!({ "error": "Not found." }));
    }

    #[tokio::test]
    async fn body_limits_and_json_errors_match_the_bridge_contract() {
        let mut routes = Routes::new();
        routes.insert("/api/echo", |request: BridgeRequest| async move {
            Reply::ok(json!({ "body": request.body }))
        });
        routes.insert(
            "/api/integrations",
            |request: BridgeRequest| async move { Reply::ok(json!({ "body": request.body })) },
        );
        let (bridge, _dir) = test_bridge(routes);
        let token = bridge.token().to_string();

        let (status, body) = call(
            &bridge,
            request(Method::POST, "/api/echo", Some(json!({"x": 1})), Some(&token)),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body["body"], json!({ "x": 1 }));

        // An empty body is `{}`, like the JavaScript bridge.
        let (status, body) = call(
            &bridge,
            request(Method::POST, "/api/echo", None, Some(&token)),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body["body"], json!({}));

        let invalid = Request::builder()
            .method(Method::POST)
            .uri("/api/echo")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from("{not json"))
            .expect("request");
        let (status, body) = call(&bridge, invalid).await;
        assert_eq!(status, 400);
        assert_eq!(body, json!({ "error": "Invalid JSON." }));

        let too_large = json!({ "data": "a".repeat(70 * 1024) }).to_string();
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/echo")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(too_large))
            .expect("request");
        let (status, body) = call(&bridge, request).await;
        assert_eq!(status, 413);
        assert_eq!(body, json!({ "error": "Body too large." }));

        // A profile upload is allowed above 64 KiB ...
        let profile = json!({ "page": "profile", "data": "a".repeat(100 * 1024) }).to_string();
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/integrations")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(profile))
            .expect("request");
        assert_eq!(call(&bridge, request).await.0, 200);

        // ... other pages are not.
        let other = json!({ "page": "chat", "data": "a".repeat(100 * 1024) }).to_string();
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/integrations")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(other))
            .expect("request");
        let (status, body) = call(&bridge, request).await;
        assert_eq!(status, 413);
        assert_eq!(body, json!({ "error": "Body too large." }));

        // Hard limit: 530 KiB.
        let huge = json!({ "page": "profile", "data": "a".repeat(600 * 1024) }).to_string();
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/integrations")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(huge))
            .expect("request");
        assert_eq!(call(&bridge, request).await.0, 413);
    }

    #[tokio::test]
    async fn handler_errors_are_json_500_with_a_short_message() {
        let mut routes = Routes::new();
        routes.insert("/api/fail", |_request: BridgeRequest| async {
            Reply::error("Enter 17-20 digits.")
        });
        routes.insert("/api/panic", |_request: BridgeRequest| async {
            panic!("boom")
        });
        let (bridge, _dir) = test_bridge(routes);
        let token = bridge.token().to_string();

        let (status, body) = call(
            &bridge,
            request(Method::POST, "/api/fail", Some(json!({})), Some(&token)),
        )
        .await;
        assert_eq!(status, 500);
        assert!(body["error"].as_str().unwrap().contains("17-20"));

        let (status, body) = call(
            &bridge,
            request(Method::POST, "/api/panic", Some(json!({})), Some(&token)),
        )
        .await;
        assert_eq!(status, 500);
        assert_eq!(body, json!({ "error": "boom" }));
    }

    #[tokio::test]
    async fn every_request_runs_the_bridge_hook() {
        let dir = tempfile::tempdir().expect("temp dir");
        let calls = Arc::new(AtomicUsize::new(0));
        let hook = calls.clone();
        let bridge = ControlBridge::detached(
            BridgeConfig::new(dir.path())
                .with_routes(Routes::new())
                .with_on_request(Arc::new(move || {
                    hook.fetch_add(1, Ordering::SeqCst);
                }))
                .with_log(Arc::new(|_line: &str| {})),
        )
        .expect("bridge");
        assert_eq!(
            call(&bridge, request(Method::GET, "/api/status", None, None))
                .await
                .0,
            404
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn token_comparison_and_private_get_rules_are_exact() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"", b""));
        for path in PRIVATE_GETS {
            assert!(is_private_get(path), "{path}");
        }
        assert!(is_private_get("/api/brain/snapshot"));
        assert!(is_private_get("/api/brain/anything/deep"));
        assert!(!is_private_get("/api/status"));
        assert!(!is_private_get("/api/brain"));
    }

    // -----------------------------------------------------------------------
    // Brain events and SSE
    // -----------------------------------------------------------------------

    #[test]
    fn sse_frames_serialise_store_events() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::new(dir.path()).expect("store");
        let (seq, id) = store
            .emit(
                "MemoryCreated",
                &json!({"scope": "10:20", "kind": "memory", "id": "m1"}),
            )
            .expect("emit");
        assert_eq!(seq, 1);
        let source = StoreEventSource::new(
            Arc::new(Mutex::new(store)),
            Some("10:20".to_string()),
        );
        assert_eq!(source.event_head().expect("head"), 1);
        let events = source.events_since(0, 200).expect("events");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["seq"], 1);

        let frame = event_frame(&events[0]);
        assert!(frame.starts_with("id: 1\nevent: brain\ndata: "));
        assert!(frame.ends_with("\n\n"));
        let data = frame
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .expect("data line");
        let value: Value = serde_json::from_str(data).expect("frame json");
        assert_eq!(value["id"], id);
        assert_eq!(value["type"], "MemoryCreated");
        assert_eq!(value["scope"], "10:20");

        assert_eq!(parse_since(" 12.9 "), 12);
        assert_eq!(parse_since("-4"), 0);
        assert_eq!(parse_since("nope"), 0);
        assert_eq!(parse_since(""), 0);
    }

    #[tokio::test]
    async fn sse_stream_replays_after_the_cursor_and_ends_on_shutdown() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::new(dir.path()).expect("store");
        store
            .emit("MemoryCreated", &json!({"scope": "10:20", "id": "m1"}))
            .expect("first event");
        let (_, second_id) = store
            .emit("MemoryCreated", &json!({"scope": "10:20", "id": "m2"}))
            .expect("second event");
        let source = StoreEventSource::shared(
            Arc::new(Mutex::new(store)),
            Some("10:20".to_string()),
        );
        let (shutdown, _) = watch::channel(false);
        let response = brain_event_response(source, 1, shutdown.subscribe());
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/event-stream; charset=utf-8"
        );
        assert_eq!(response.headers()[CACHE_CONTROL], "no-store");

        let mut stream = response.into_body().into_data_stream();
        assert_eq!(&next_chunk(&mut stream).await.expect("connected")[..], b": connected\n\n");
        let frame = String::from_utf8(next_chunk(&mut stream).await.expect("frame").to_vec())
            .expect("utf8");
        assert!(frame.starts_with("id: 2\nevent: brain\ndata: "));
        assert!(!frame.contains("id: 1\n"));
        let value: Value = serde_json::from_str(
            frame
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .expect("data line"),
        )
        .expect("frame json");
        assert_eq!(value["id"], second_id);

        shutdown.send(true).expect("shutdown");
        assert!(next_chunk(&mut stream).await.is_none());
    }

    #[tokio::test]
    async fn closed_streams_start_with_503() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::new(dir.path()).expect("store");
        let source = StoreEventSource::shared(
            Arc::new(Mutex::new(store)),
            Some("10:20".to_string()),
        );
        let (shutdown, _) = watch::channel(true);
        let response = brain_event_response(source, 0, shutdown.subscribe());
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).expect("json"),
            json!({ "error": "Stream closed." })
        );
    }

    #[tokio::test]
    async fn brain_event_endpoint_requires_the_token_and_honours_last_event_id() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::new(dir.path()).expect("store");
        store
            .emit("MemoryCreated", &json!({"scope": "10:20", "id": "m1"}))
            .expect("first event");
        let (_, second_id) = store
            .emit("MemoryCreated", &json!({"scope": "10:20", "id": "m2"}))
            .expect("second event");
        let (bridge, _dir) = test_bridge(Routes::new());
        bridge.register_brain_events(StoreEventSource::shared(
            Arc::new(Mutex::new(store)),
            Some("10:20".to_string()),
        ));
        let token = bridge.token().to_string();

        let response = bridge
            .router()
            .oneshot(request(
                Method::GET,
                "/api/brain/events/stream",
                None,
                None,
            ))
            .await
            .expect("unauthorized");
        assert_eq!(response.status().as_u16(), 401);

        let mut authorized =
            request(Method::GET, "/api/brain/events/stream", None, Some(&token));
        authorized
            .headers_mut()
            .insert("last-event-id", HeaderValue::from_static("1"));
        let response = bridge.router().oneshot(authorized).await.expect("stream");
        assert_eq!(response.status().as_u16(), 200);
        let mut stream = response.into_body().into_data_stream();
        assert_eq!(&next_chunk(&mut stream).await.expect("connected")[..], b": connected\n\n");
        let frame = String::from_utf8(next_chunk(&mut stream).await.expect("frame").to_vec())
            .expect("utf8");
        assert!(frame.starts_with("id: 2\nevent: brain\ndata: "));
        let value: Value = serde_json::from_str(
            frame
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .expect("data line"),
        )
        .expect("frame json");
        assert_eq!(value["id"], second_id);
    }

    // -----------------------------------------------------------------------
    // Studio session and startup status
    // -----------------------------------------------------------------------

    #[test]
    fn studio_session_consumes_and_validates_the_launch_key() {
        let mut env = HashMap::from([
            ("KIKU_STUDIO_SESSION".to_string(), KEY.to_string()),
            ("KIKU_STUDIO_PARENT".to_string(), "100".to_string()),
            ("PATH".to_string(), "fixtures".to_string()),
        ]);
        let session = take_studio_session(&mut env)
            .expect("session")
            .expect("managed");
        assert_eq!(
            session,
            StudioSession {
                key: KEY.to_string(),
                parent: 100
            }
        );
        assert_eq!(
            env,
            HashMap::from([("PATH".to_string(), "fixtures".to_string())])
        );

        let mut parent_only =
            HashMap::from([("KIKU_STUDIO_PARENT".to_string(), "100".to_string())]);
        assert!(take_studio_session(&mut parent_only)
            .expect("manual")
            .is_none());
        assert!(parent_only.is_empty());

        let mut empty = HashMap::from([("KIKU_STUDIO_SESSION".to_string(), String::new())]);
        assert!(take_studio_session(&mut empty).expect("manual").is_none());
        assert!(empty.is_empty());

        for parent in ["-1", "0", "0100", "abc", "2147483648", "99999999999"] {
            let mut env = HashMap::from([
                ("KIKU_STUDIO_SESSION".to_string(), KEY.to_string()),
                ("KIKU_STUDIO_PARENT".to_string(), parent.to_string()),
            ]);
            let error = take_studio_session(&mut env).expect_err(parent);
            assert_eq!(error.startup_status(), "config", "{parent}");
            assert_eq!(error.status(), "config");
            assert!(!error.message().contains(KEY));
            assert!(env.is_empty());
        }
        let mut maximum = HashMap::from([
            ("KIKU_STUDIO_SESSION".to_string(), KEY.to_string()),
            ("KIKU_STUDIO_PARENT".to_string(), "2147483647".to_string()),
        ]);
        assert_eq!(
            take_studio_session(&mut maximum).expect("max").unwrap().parent,
            0x7fff_ffff
        );

        for key in ["broken", "0123456789abcdef0123456789abcde", "0123456789abcdef0123456789abcdef00"] {
            let mut env = HashMap::from([("KIKU_STUDIO_SESSION".to_string(), key.to_string())]);
            let error = take_studio_session(&mut env).expect_err(key);
            assert_eq!(error.startup_status(), "config");
            assert!(!error.message().contains(key));
            assert!(env.is_empty());
        }

        // Uppercase hex is accepted, exactly like the JavaScript regexp.
        let uppercase = KEY.to_ascii_uppercase();
        let mut env = HashMap::from([("KIKU_STUDIO_SESSION".to_string(), uppercase.clone())]);
        assert_eq!(
            take_studio_session(&mut env).unwrap().unwrap().key,
            uppercase
        );

        let debug = format!(
            "{:?}",
            StudioSession {
                key: KEY.to_string(),
                parent: 0
            }
        );
        assert!(!debug.contains(KEY));
        assert!(debug.contains("redacted"));

        // An empty parent means a manual child (parent 0).
        let mut env = HashMap::from([
            ("KIKU_STUDIO_SESSION".to_string(), KEY.to_string()),
            ("KIKU_STUDIO_PARENT".to_string(), String::new()),
        ]);
        assert_eq!(take_studio_session(&mut env).unwrap().unwrap().parent, 0);
    }

    #[test]
    fn startup_errors_map_to_safe_launcher_codes() {
        let cases = [
            (StartupError::code("TokenInvalid"), "token"),
            (StartupError::status(401), "token"),
            (StartupError::code("4004"), "token"),
            (
                StartupError::message("Authentication failed for DISCORD_TOKEN"),
                "token",
            ),
            (StartupError::code("4014"), "intents"),
            (StartupError::message("Used disallowed intents"), "intents"),
            (StartupError::code("50001"), "guild"),
            (StartupError::message("DISCORD_GUILD_ID missing"), "guild"),
            (StartupError::code("EADDRINUSE"), "port"),
            (StartupError::code("ENOTFOUND"), "network"),
            (StartupError::code("EAI_AGAIN"), "network"),
            (StartupError::message("something private"), "startup"),
            (StartupError::message(KEY), "startup"),
        ];
        for (error, expected) in cases {
            assert_eq!(startup_status(&error), expected, "{error:?}");
        }
        assert_eq!(
            startup_status_or(&StartupError::message("x"), "custom"),
            "custom"
        );
        let mut explicit = StartupError::message("nothing to match");
        explicit.studio_status = Some("config".to_string());
        assert_eq!(startup_status(&explicit), "config");

        assert_eq!(
            StudioError::new("locked", "Another launcher is running.").startup_status(),
            "locked"
        );
        assert_eq!(
            StudioError::new("config", "Invalid Studio startup parameters.").startup_status(),
            "config"
        );
        assert_eq!(
            StudioError::new("startup", "ENOTFOUND").startup_status(),
            "startup"
        );

        let session = StudioSession {
            key: KEY.to_string(),
            parent: 0,
        };
        let mut lines = Vec::new();
        studio_marker_with(Some(&session), KEY, |line| lines.push(line.to_string()));
        studio_marker_with(Some(&session), "ready", |line| lines.push(line.to_string()));
        studio_marker_with(None, "ready", |line| lines.push(line.to_string()));
        assert_eq!(
            lines,
            vec![
                "KIKU_STUDIO_STATUS=startup".to_string(),
                "KIKU_STUDIO_STATUS=ready".to_string()
            ]
        );
    }

    #[test]
    fn parent_watch_reports_a_missing_owner() {
        let session = StudioSession {
            key: KEY.to_string(),
            parent: 100,
        };
        let called = Arc::new(AtomicUsize::new(0));
        let watch = {
            let called = called.clone();
            watch_studio_parent_with(
                Some(&session),
                move || {
                    called.fetch_add(1, Ordering::SeqCst);
                },
                |_pid| false,
                Duration::from_millis(5),
            )
        };
        watch.check();
        assert_eq!(called.load(Ordering::SeqCst), 1);
        watch.close();
        assert!(watch.is_closed());

        let manual = StudioSession {
            key: KEY.to_string(),
            parent: 0,
        };
        let never = Arc::new(AtomicUsize::new(0));
        let watch = {
            let never = never.clone();
            watch_studio_parent_with(
                Some(&manual),
                move || {
                    never.fetch_add(1, Ordering::SeqCst);
                },
                |_pid| false,
                Duration::from_millis(5),
            )
        };
        watch.check();
        watch.close();
        assert_eq!(never.load(Ordering::SeqCst), 0);
    }

    // -----------------------------------------------------------------------
    // Launcher lock
    // -----------------------------------------------------------------------

    #[test]
    fn launcher_lock_serializes_and_recovers_dead_owners() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let path = root.join("data").join("launcher.lock");
        let recovery = root.join("data").join("launcher.lock.recover");

        let guard = acquire_launcher_lock_with(root, |_pid| true).expect("first lock");
        let body = std::fs::read_to_string(&path).expect("lock file");
        let value: Value = serde_json::from_str(&body).expect("lock json");
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["pid", "started"]);

        let error = acquire_launcher_lock_with(root, |_pid| true).expect_err("second lock");
        assert_eq!(error.status(), "locked");
        assert_eq!(error.startup_status(), "locked");
        assert_eq!(std::fs::read_to_string(&path).expect("lock file"), body);

        std::fs::write(&path, json!({"pid": 12345, "started": 1}).to_string()).expect("replace");
        guard.release();
        assert!(path.exists(), "a foreign record is preserved");

        let replacement =
            acquire_launcher_lock_with(root, |pid| pid != 12345).expect("stale recovery");
        assert!(path.exists());
        assert!(!recovery.exists());
        replacement.release();
        assert!(!path.exists());
        assert!(!recovery.exists());
    }

    #[test]
    fn launcher_lock_keeps_a_recent_unreadable_record() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("data dir");
        let path = data.join("launcher.lock");
        std::fs::write(&path, json!({"started": 1}).to_string()).expect("lock");

        let error = acquire_launcher_lock_with(root, |_pid| true).expect_err("recent lock");
        assert_eq!(error.status(), "locked");
        assert!(path.exists());
        assert!(!data.join("launcher.lock.recover").exists());
    }

    #[test]
    fn launcher_lock_recovery_marker_blocks_a_second_starter() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("data dir");
        std::fs::write(data.join("launcher.lock"), json!({"pid": 12345}).to_string())
            .expect("lock");
        std::fs::write(data.join("launcher.lock.recover"), "").expect("recovery");

        let error = acquire_launcher_lock_with(root, |_pid| false).expect_err("recovery");
        assert_eq!(error.status(), "locked");
        assert!(data.join("launcher.lock").exists());
    }

    // -----------------------------------------------------------------------
    // Lifecycle
    // -----------------------------------------------------------------------

    struct LifecycleFixture {
        online: AtomicBool,
        busy: AtomicBool,
        parent_alive: AtomicBool,
        stops: AtomicUsize,
        log: Mutex<Vec<String>>,
    }

    impl Default for LifecycleFixture {
        fn default() -> Self {
            Self {
                online: AtomicBool::new(false),
                busy: AtomicBool::new(false),
                parent_alive: AtomicBool::new(true),
                stops: AtomicUsize::new(0),
                log: Mutex::new(Vec::new()),
            }
        }
    }

    fn fixture() -> Arc<LifecycleFixture> {
        Arc::new(LifecycleFixture::default())
    }

    fn lifecycle(session: Option<StudioSession>, fixture: &Arc<LifecycleFixture>) -> StudioLifecycle {
        let online = fixture.clone();
        let busy = fixture.clone();
        let stopped = fixture.clone();
        let writer = fixture.clone();
        let alive = fixture.clone();
        let callbacks = LifecycleCallbacks::new(
            move || online.online.load(Ordering::SeqCst),
            move || busy.busy.load(Ordering::SeqCst),
            move || {
                stopped.stops.fetch_add(1, Ordering::SeqCst);
            },
        )
        .with_writer(move |line: &str| {
            writer
                .log
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(line.to_string());
        })
        .with_exists(move |_pid: u32| alive.parent_alive.load(Ordering::SeqCst));
        StudioLifecycle::new(session, callbacks)
    }

    fn log_of(fixture: &LifecycleFixture) -> Vec<String> {
        fixture
            .log
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    #[tokio::test]
    async fn manual_hosts_report_readiness_but_cannot_be_stopped() {
        let state = fixture();
        let life = lifecycle(None, &state);
        life.login();
        life.registering();
        state.online.store(true, Ordering::SeqCst);
        life.ready();
        let (bridge, _dir) = test_bridge(life.handlers(Routes::new()));
        let token = bridge.token().to_string();

        let (status, body) = call(
            &bridge,
            session_header(
                request(Method::GET, "/api/discord", None, Some(&token)),
                KEY,
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({
                "ok": true,
                "ready": true,
                "managed": false,
                "owned": false,
                "phase": "ready"
            })
        );

        let (status, body) = call(
            &bridge,
            request(
                Method::POST,
                "/api/discord/stop",
                Some(json!({"session": KEY})),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(status, 403);
        assert_eq!(body, json!({"ok": false, "error": "not_owned"}));
        assert_eq!(state.stops.load(Ordering::SeqCst), 0);
        assert!(log_of(&state).is_empty(), "manual hosts never print markers");
        life.closing();
    }

    #[tokio::test]
    async fn lifecycle_stop_requires_a_token_owner_and_an_idle_host() {
        let state = fixture();
        let life = lifecycle(Some(owner()), &state);
        let (bridge, _dir) = test_bridge(life.handlers(Routes::new()));
        let token = bridge.token().to_string();

        assert_eq!(
            call(&bridge, request(Method::GET, "/api/discord", None, None))
                .await
                .0,
            401
        );
        let (status, body) = call(
            &bridge,
            request(Method::GET, "/api/discord", None, Some(&token)),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({
                "ok": true,
                "ready": false,
                "managed": true,
                "owned": false,
                "phase": "login"
            })
        );

        // The control token and the session key are independent.
        assert_eq!(
            call(
                &bridge,
                session_header(request(Method::GET, "/api/discord", None, None), KEY)
            )
            .await
            .0,
            401
        );
        assert_eq!(
            call(
                &bridge,
                request(
                    Method::POST,
                    "/api/discord/stop",
                    Some(json!({"session": KEY})),
                    None
                )
            )
            .await
            .0,
            401
        );

        for (session, expected) in [(OTHER, false), (KEY, true)] {
            let (_, body) = call(
                &bridge,
                session_header(
                    request(Method::GET, "/api/discord", None, Some(&token)),
                    session,
                ),
            )
            .await;
            assert_eq!(body["owned"], expected, "{session}");
        }

        assert_eq!(
            call(
                &bridge,
                session_header(
                    request(Method::GET, "/api/discord/stop", None, Some(&token)),
                    KEY
                )
            )
            .await
            .0,
            405
        );
        assert_eq!(
            call(
                &bridge,
                request(Method::POST, "/api/discord", Some(json!({})), Some(&token))
            )
            .await
            .0,
            405
        );

        for bad in [
            Value::Null,
            json!(1),
            json!([KEY]),
            json!(OTHER),
            json!(format!("{KEY}00")),
            json!(""),
        ] {
            let (status, body) = call(
                &bridge,
                request(
                    Method::POST,
                    "/api/discord/stop",
                    Some(json!({"session": bad})),
                    Some(&token),
                ),
            )
            .await;
            assert_eq!(status, 403, "{bad}");
            assert_eq!(body, json!({"ok": false, "error": "not_owned"}));
        }

        // A query parameter never authorizes a stop.
        let (status, _) = call(
            &bridge,
            request(
                Method::POST,
                &format!("/api/discord/stop?session={KEY}"),
                Some(json!({})),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(status, 403);

        state.busy.store(true, Ordering::SeqCst);
        let (status, body) = call(
            &bridge,
            request(
                Method::POST,
                "/api/discord/stop",
                Some(json!({"session": KEY})),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(status, 409);
        assert_eq!(body, json!({"ok": false, "error": "busy"}));
        assert_eq!(state.stops.load(Ordering::SeqCst), 0);
        state.busy.store(false, Ordering::SeqCst);

        let (status, body) = call(
            &bridge,
            request(
                Method::POST,
                "/api/discord/stop",
                Some(json!({"session": KEY})),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body, json!({"ok": true, "stopping": true}));
        assert_eq!(state.stops.load(Ordering::SeqCst), 1);

        // An accepted stop is idempotent and never repeats the shutdown.
        let (status, _) = call(
            &bridge,
            request(
                Method::POST,
                "/api/discord/stop",
                Some(json!({"session": KEY})),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(state.stops.load(Ordering::SeqCst), 1);

        let (_, body) = call(
            &bridge,
            request(Method::GET, "/api/discord", None, Some(&token)),
        )
        .await;
        assert_eq!(body["phase"], "stopping");
        life.closing();
    }

    #[tokio::test]
    async fn lifecycle_reports_login_registration_ready_and_reconnect() {
        let state = fixture();
        let life = lifecycle(Some(owner()), &state);
        life.login();
        assert_eq!(
            log_of(&state),
            vec!["KIKU_STUDIO_STATUS=login".to_string()]
        );
        let (bridge, _dir) = test_bridge(life.handlers(Routes::new()));
        let token = bridge.token().to_string();
        let get = || {
            session_header(
                request(Method::GET, "/api/discord", None, Some(&token)),
                KEY,
            )
        };
        let (_, body) = call(&bridge, get()).await;
        assert_eq!(body["phase"], "login");

        life.registering();
        assert_eq!(
            log_of(&state),
            vec![
                "KIKU_STUDIO_STATUS=login".to_string(),
                "KIKU_STUDIO_STATUS=registering".to_string()
            ]
        );
        state.online.store(true, Ordering::SeqCst);
        life.ready();
        let (_, body) = call(&bridge, get()).await;
        assert_eq!(
            body,
            json!({
                "ok": true,
                "ready": true,
                "managed": true,
                "owned": true,
                "phase": "ready"
            })
        );

        state.online.store(false, Ordering::SeqCst);
        let (_, body) = call(&bridge, get()).await;
        assert_eq!(body["ready"], false);
        assert_eq!(body["phase"], "reconnecting");
        assert_eq!(
            log_of(&state),
            vec![
                "KIKU_STUDIO_STATUS=login".to_string(),
                "KIKU_STUDIO_STATUS=registering".to_string(),
                "KIKU_STUDIO_STATUS=ready".to_string()
            ]
        );
        life.closing();
    }

    #[tokio::test]
    async fn lifecycle_blocks_stop_while_a_write_is_in_flight() {
        let state = fixture();
        let life = lifecycle(Some(owner()), &state);
        let started = Arc::new(tokio::sync::Notify::new());
        let gate = Arc::new(tokio::sync::Notify::new());
        let mut routes = Routes::new();
        {
            let started = started.clone();
            let gate = gate.clone();
            routes.insert("/api/job", move |_request: BridgeRequest| {
                let started = started.clone();
                let gate = gate.clone();
                async move {
                    started.notify_one();
                    gate.notified().await;
                    Reply::empty()
                }
            });
        }
        let (bridge, _dir) = test_bridge(life.handlers(routes));
        let token = bridge.token().to_string();

        let job_token = token.clone();
        let job_router = bridge.router();
        let job = tokio::spawn(async move {
            let response = job_router
                .oneshot(request(
                    Method::POST,
                    "/api/job",
                    Some(json!({})),
                    Some(&job_token),
                ))
                .await
                .expect("job");
            response.status().as_u16()
        });
        started.notified().await;

        let (status, body) = call(
            &bridge,
            request(
                Method::POST,
                "/api/discord/stop",
                Some(json!({"session": KEY})),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(status, 409);
        assert_eq!(body, json!({"ok": false, "error": "busy"}));
        assert_eq!(state.stops.load(Ordering::SeqCst), 0);

        gate.notify_one();
        assert_eq!(job.await.expect("job task"), 200);

        let (status, _) = call(
            &bridge,
            request(
                Method::POST,
                "/api/discord/stop",
                Some(json!({"session": KEY})),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(status, 200);

        // New writes are rejected once the stop was accepted.
        let (status, body) = call(
            &bridge,
            request(
                Method::POST,
                "/api/job",
                Some(json!({})),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(status, 503);
        assert_eq!(body, json!({"ok": false, "error": "stopping"}));
        life.closing();
    }

    #[tokio::test]
    async fn lifecycle_stops_an_idle_host_when_the_owner_disappears() {
        let lost = Arc::new(LifecycleFixture {
            parent_alive: AtomicBool::new(false),
            ..LifecycleFixture::default()
        });
        let life = lifecycle(
            Some(StudioSession {
                key: KEY.to_string(),
                parent: 100,
            }),
            &lost,
        );
        life.login();
        assert_eq!(lost.stops.load(Ordering::SeqCst), 1);
        assert!(life.stopping());
        assert_eq!(
            log_of(&lost),
            vec!["KIKU_STUDIO_STATUS=stopping".to_string()]
        );
        life.closing();

        let busy = Arc::new(LifecycleFixture {
            busy: AtomicBool::new(true),
            parent_alive: AtomicBool::new(false),
            ..LifecycleFixture::default()
        });
        let life = lifecycle(
            Some(StudioSession {
                key: KEY.to_string(),
                parent: 100,
            }),
            &busy,
        );
        life.ready();
        assert_eq!(busy.stops.load(Ordering::SeqCst), 0);
        assert!(!life.stopping());
        busy.busy.store(false, Ordering::SeqCst);
        life.ready();
        assert_eq!(busy.stops.load(Ordering::SeqCst), 1);
        assert!(life.stopping());
        life.closing();
    }

    // -----------------------------------------------------------------------
    // Release comparison
    // -----------------------------------------------------------------------

    #[test]
    fn release_versions_compare_numerically() {
        assert!(newer("v1.2.3", "v1.2.2").expect("newer"));
        assert!(!newer("v1.2.3", "v1.2.3").expect("equal"));
        assert!(!newer("v1.2.2", "v1.2.3").expect("older"));
        assert!(newer("v2.0.0", "v1.9.9").expect("major"));
        assert!(newer("v1.10.0", "v1.9.0").expect("numeric"));
        assert!(newer("v0.0.1", "v0.0.0").expect("patch"));

        for (tag, current) in [
            ("1.2.3", "v1.2.2"),
            ("v01.2.3", "v1.2.2"),
            ("v1.2", "v1.2.2"),
            ("v1.2.3.4", "v1.2.2"),
            ("v1.2.3", "nope"),
        ] {
            let error = newer(tag, current).expect_err(tag);
            assert_eq!(error.code(), "release");
        }

        assert!(is_release_tag("v0.0.0"));
        assert!(is_release_tag("v99999.99999.99999"));
        assert!(!is_release_tag("v100000.0.0"));
        assert!(!is_release_tag("v1.2"));
        assert!(!is_release_tag("v1.2.03"));

        let commit = "a".repeat(40);
        assert!(is_release_commit(&commit));
        assert!(!is_release_commit(&"A".repeat(40)));
        assert!(!is_release_commit(&"a".repeat(39)));
        assert!(!is_release_commit(&"g".repeat(40)));
    }
}