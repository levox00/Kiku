//! Long-running brain service: HTTP JSON API on localhost, a scheduler worker
//! that drives `Policy::decide` + `process_with`, and a retention worker.
//!
//! Threading model:
//! - writer thread (owned by `DbActor`) serializes every mutation,
//! - read-only connections serve GETs concurrently (WAL),
//! - one scheduler thread does inference *outside* any DB transaction,
//! - one retention thread prunes/checkpoints,
//! - the HTTP accept loop plus one short-lived thread per request.
//!
//! The audio path never calls into this crate; `/voice` only publishes state.

use crate::{
    actor::{DbActor, DbHandle},
    http::{read_request, write_response, Request, Response},
    now_ms,
    retention::{run_retention, RetentionConfig, RetentionReport},
    scheduler::{BackoffPolicy, Decision, Policy, SessionHealth, State as PolicyState},
    Extractor, LocalLlama,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::HashMap,
    io::BufReader,
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub type SharedExtractor = Arc<dyn Extractor + Send + Sync>;

#[derive(Clone)]
pub struct ServiceConfig {
    pub db_path: PathBuf,
    pub bind: SocketAddr,
    pub tick: Duration,
    pub policy: Policy,
    pub retention: RetentionConfig,
    /// When set, mutating (POST) endpoints require `Authorization: Bearer`.
    pub api_token: Option<String>,
    pub brain_port: u16,
    /// Optional second llama-server for a GPU brain. Without it, a GPU
    /// decision is refused instead of silently running on CPU.
    pub brain_gpu_port: Option<u16>,
    pub brain_timeout: Duration,
    pub max_batches_per_tick: usize,
    pub max_batch_rows: usize,
    pub max_batch_bytes: usize,
    pub scheduler_enabled: bool,
    pub backoff: BackoffPolicy,
    pub reader_connections: usize,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            db_path: PathBuf::from("brain.sqlite"),
            bind: SocketAddr::from(([127, 0, 0, 1], 8766)),
            tick: Duration::from_secs(5),
            policy: Policy::default(),
            retention: RetentionConfig::default(),
            api_token: None,
            brain_port: 8082,
            brain_gpu_port: None,
            brain_timeout: Duration::from_secs(120),
            max_batches_per_tick: 4,
            max_batch_rows: crate::DEFAULT_BATCH_ROWS,
            max_batch_bytes: crate::DEFAULT_BATCH_BYTES,
            scheduler_enabled: true,
            backoff: BackoffPolicy::default(),
            reader_connections: 2,
        }
    }
}

impl ServiceConfig {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        Self {
            db_path: db_path.into(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct VoiceState {
    pub voice_busy: bool,
    pub call_ended: bool,
    pub remember_requested: bool,
    pub free_vram_mib: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoicePatch {
    pub voice_busy: Option<bool>,
    pub call_ended: Option<bool>,
    pub remember_requested: Option<bool>,
    pub free_vram_mib: Option<Option<u64>>,
    pub reset: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionStatus {
    pub scope: String,
    pub session: String,
    #[serde(flatten)]
    pub health: SessionHealth,
}

#[derive(Debug, Clone, Serialize)]
pub struct SchedulerStatus {
    pub last_tick_ms: i64,
    pub last_decision: String,
    pub pending_sessions: usize,
    pub pending_tokens: usize,
    pub processing: bool,
    pub last_error: Option<String>,
}

impl Default for SchedulerStatus {
    fn default() -> Self {
        Self {
            last_tick_ms: 0,
            last_decision: "idle".into(),
            pending_sessions: 0,
            pending_tokens: 0,
            processing: false,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RetentionStatus {
    pub last_run_ms: Option<i64>,
    pub last_report: Option<RetentionReport>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct SessionKey {
    pub scope: String,
    pub session: String,
}

pub struct RuntimeState {
    started_ms: i64,
    voice: Mutex<VoiceState>,
    scheduler: Mutex<SchedulerStatus>,
    health: Mutex<HashMap<SessionKey, SessionHealth>>,
    last_commit_ms: Mutex<Option<i64>>,
    retention: Mutex<RetentionStatus>,
}

impl RuntimeState {
    fn new() -> Self {
        Self {
            started_ms: now_ms(),
            voice: Mutex::new(VoiceState::default()),
            scheduler: Mutex::new(SchedulerStatus::default()),
            health: Mutex::new(HashMap::new()),
            last_commit_ms: Mutex::new(None),
            retention: Mutex::new(RetentionStatus::default()),
        }
    }

    pub fn uptime_ms(&self) -> i64 {
        (now_ms() - self.started_ms).max(0)
    }

    pub fn voice(&self) -> VoiceState {
        *self.voice.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_voice(&self, patch: VoicePatch) -> VoiceState {
        let mut v = self.voice.lock().unwrap_or_else(|e| e.into_inner());
        if patch.reset.unwrap_or(false) {
            *v = VoiceState::default();
        }
        if let Some(x) = patch.voice_busy {
            v.voice_busy = x;
        }
        if let Some(x) = patch.call_ended {
            v.call_ended = x;
        }
        if let Some(x) = patch.remember_requested {
            v.remember_requested = x;
        }
        if let Some(x) = patch.free_vram_mib {
            v.free_vram_mib = x;
        }
        *v
    }

    fn update_scheduler(&self, f: impl FnOnce(&mut SchedulerStatus)) {
        let mut s = self.scheduler.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut s);
    }

    pub fn scheduler(&self) -> SchedulerStatus {
        self.scheduler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn note_decision(&self, d: Decision, sessions: usize, tokens: usize, at_ms: i64) {
        self.update_scheduler(|s| {
            s.last_tick_ms = at_ms;
            s.last_decision = d.as_str().into();
            s.pending_sessions = sessions;
            s.pending_tokens = tokens;
        });
    }

    pub fn note_error(&self, message: impl Into<String>) {
        self.update_scheduler(|s| s.last_error = Some(message.into()));
    }

    pub fn note_commit(&self, at_ms: i64) {
        *self
            .last_commit_ms
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(at_ms);
    }

    pub fn last_commit_ms(&self) -> Option<i64> {
        *self
            .last_commit_ms
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn seconds_since_commit(&self, now: i64) -> u64 {
        let reference = self.last_commit_ms().unwrap_or(self.started_ms);
        ((now - reference).max(0) / 1000) as u64
    }

    pub fn processing(&self) -> bool {
        self.scheduler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .processing
    }

    pub fn set_processing(&self, value: bool) {
        self.update_scheduler(|s| s.processing = value);
    }

    pub fn health(&self, key: &SessionKey) -> SessionHealth {
        self.health
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
            .unwrap_or_default()
    }

    pub fn record_success(&self, key: &SessionKey, at_ms: i64) {
        let mut map = self.health.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key.clone()).or_default().record_success(at_ms);
    }

    pub fn record_failure(&self, key: &SessionKey, at_ms: i64, policy: BackoffPolicy, error: &str) {
        let (quarantined, failures) = {
            let mut map = self.health.lock().unwrap_or_else(|e| e.into_inner());
            let h = map.entry(key.clone()).or_default();
            h.record_failure(at_ms, policy, error);
            (h.quarantined, h.failures)
        };
        if quarantined {
            self.note_error(format!(
                "quarantined {} / {} after {} failures: {}",
                key.scope, key.session, failures, error
            ));
        }
    }

    pub fn reset_health(&self, scope: Option<&str>, session: Option<&str>) {
        let mut map = self.health.lock().unwrap_or_else(|e| e.into_inner());
        if scope.is_none() && session.is_none() {
            map.clear();
            return;
        }
        map.retain(|k, _| {
            !(scope.map(|s| s == k.scope).unwrap_or(true)
                && session.map(|s| s == k.session).unwrap_or(true))
        });
    }

    pub fn session_statuses(&self) -> Vec<SessionStatus> {
        let map = self.health.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows = map
            .iter()
            .filter(|(_, h)| h.failures > 0 || h.quarantined)
            .map(|(k, h)| SessionStatus {
                scope: k.scope.clone(),
                session: k.session.clone(),
                health: h.clone(),
            })
            .collect::<Vec<_>>();
        rows.sort_by(|a, b| a.scope.cmp(&b.scope).then(a.session.cmp(&b.session)));
        rows
    }

    pub fn retention(&self) -> RetentionStatus {
        self.retention
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn note_retention(&self, at_ms: i64, report: RetentionReport) {
        let mut r = self.retention.lock().unwrap_or_else(|e| e.into_inner());
        r.last_run_ms = Some(at_ms);
        r.last_report = Some(report);
    }
}

struct Stop {
    flag: AtomicBool,
    lock: Mutex<()>,
    cv: Condvar,
}

impl Stop {
    fn new() -> Self {
        Self {
            flag: AtomicBool::new(false),
            lock: Mutex::new(()),
            cv: Condvar::new(),
        }
    }

    fn stop(&self) {
        self.flag.store(true, Ordering::SeqCst);
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.cv.notify_all();
    }

    fn stopped(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Wait up to `dur`; returns true when the service is stopping.
    fn wait(&self, dur: Duration) -> bool {
        let guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped() {
            return true;
        }
        let (guard, _) = self
            .cv
            .wait_timeout(guard, dur)
            .unwrap_or_else(|e| e.into_inner());
        drop(guard);
        self.stopped()
    }
}

struct AppState {
    cfg: ServiceConfig,
    db: DbHandle,
    runtime: Arc<RuntimeState>,
    extractor: SharedExtractor,
    gpu_extractor: Option<SharedExtractor>,
    /// Serializes inference between the scheduler and manual `/process`.
    gate: Arc<Mutex<()>>,
}

impl AppState {
    fn authorized(&self, req: &Request) -> bool {
        match &self.cfg.api_token {
            None => true,
            Some(expected) => req
                .header("authorization")
                .and_then(|h| h.strip_prefix("Bearer "))
                .map(|token| constant_time_eq(token.as_bytes(), expected.as_bytes()))
                .unwrap_or(false),
        }
    }
}

/// Clears the `processing` flag even if a worker panics.
struct ProcessingGuard(Arc<RuntimeState>);

impl ProcessingGuard {
    fn new(runtime: Arc<RuntimeState>) -> Self {
        runtime.set_processing(true);
        Self(runtime)
    }
}

impl Drop for ProcessingGuard {
    fn drop(&mut self) {
        self.0.set_processing(false);
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Conservative stand-in until the real Qwen tokenizer is wired in:
/// ~3 characters per token for mixed German/English, rounded up.
pub fn estimate_tokens(characters: i64) -> usize {
    if characters <= 0 {
        0
    } else {
        (characters as usize).div_ceil(3)
    }
}

pub struct RunningService {
    addr: SocketAddr,
    state: Arc<AppState>,
    stop: Arc<Stop>,
    threads: Vec<JoinHandle<()>>,
    db_actor: Option<DbActor>,
}

impl RunningService {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn handle(&self) -> DbHandle {
        self.state.db.clone()
    }

    pub fn runtime(&self) -> Arc<RuntimeState> {
        self.state.runtime.clone()
    }

    pub fn stop(&mut self) {
        if self.threads.is_empty() && self.db_actor.is_none() {
            return;
        }
        self.stop.stop();
        // Wake the blocking accept().
        let _ = TcpStream::connect(self.addr);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        if let Some(actor) = self.db_actor.take() {
            actor.shutdown();
        }
    }
}

impl Drop for RunningService {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct Service;

impl Service {
    pub fn start(cfg: ServiceConfig) -> Result<RunningService> {
        Self::start_with(cfg, None)
    }

    /// `extractor` lets tests (and future hosts) inject a brain client.
    pub fn start_with(
        cfg: ServiceConfig,
        extractor: Option<SharedExtractor>,
    ) -> Result<RunningService> {
        ensure!(
            cfg.bind.ip().is_loopback(),
            "brain service must bind to localhost"
        );
        ensure!(cfg.max_batches_per_tick >= 1, "max_batches_per_tick");
        let mut cfg = cfg;
        if cfg.retention.backup_dir.is_none() {
            if let Some(parent) = cfg.db_path.parent() {
                if !parent.as_os_str().is_empty() {
                    cfg.retention.backup_dir = Some(parent.join("backups"));
                }
            }
        }
        let db_actor = DbActor::start(&cfg.db_path, cfg.reader_connections)?;
        let db = db_actor.handle();
        let listener = TcpListener::bind(cfg.bind)
            .with_context(|| format!("binding brain service to {}", cfg.bind))?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(Stop::new());
        let runtime = Arc::new(RuntimeState::new());
        let injected = extractor;
        let extractor: SharedExtractor = injected.clone().unwrap_or_else(|| {
            Arc::new(LocalLlama {
                port: cfg.brain_port,
                timeout: cfg.brain_timeout,
            })
        });
        let gpu_extractor: Option<SharedExtractor> = if injected.is_some() {
            None
        } else {
            cfg.brain_gpu_port.map(|port| {
                Arc::new(LocalLlama {
                    port,
                    timeout: cfg.brain_timeout,
                }) as SharedExtractor
            })
        };
        let gate = Arc::new(Mutex::new(()));
        let state = Arc::new(AppState {
            cfg: cfg.clone(),
            db: db.clone(),
            runtime: runtime.clone(),
            extractor,
            gpu_extractor: gpu_extractor.clone(),
            gate: gate.clone(),
        });
        let mut threads = Vec::new();
        {
            let state = state.clone();
            let stop = stop.clone();
            threads.push(
                thread::Builder::new()
                    .name("brain-http".into())
                    .spawn(move || accept_loop(listener, state, stop))?,
            );
        }
        if cfg.scheduler_enabled {
            let worker = SchedulerWorker {
                db: db.clone(),
                extractor: state.extractor.clone(),
                gpu_extractor,
                cfg: cfg.clone(),
                runtime: runtime.clone(),
                gate: gate.clone(),
                stop: stop.clone(),
            };
            threads.push(
                thread::Builder::new()
                    .name("brain-scheduler".into())
                    .spawn(move || worker.run())?,
            );
        }
        if cfg.retention.enabled() {
            let db = db.clone();
            let retention = cfg.retention.clone();
            let runtime = runtime.clone();
            let stop = stop.clone();
            threads.push(
                thread::Builder::new()
                    .name("brain-retention".into())
                    .spawn(move || retention_loop(db, retention, runtime, stop))?,
            );
        }
        Ok(RunningService {
            addr,
            state,
            stop,
            threads,
            db_actor: Some(db_actor),
        })
    }
}

fn accept_loop(listener: TcpListener, state: Arc<AppState>, stop: Arc<Stop>) {
    for incoming in listener.incoming() {
        if stop.stopped() {
            break;
        }
        match incoming {
            Ok(stream) => {
                let state = state.clone();
                let _ = thread::Builder::new()
                    .name("brain-http-conn".into())
                    .spawn(move || {
                        let _ = handle_connection(stream, &state);
                    });
            }
            Err(_) => {
                if stop.stopped() {
                    break;
                }
            }
        }
    }
}

fn handle_connection(mut stream: TcpStream, state: &AppState) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    let read_stream = stream.try_clone()?;
    let mut reader = BufReader::new(read_stream);
    let req = match read_request(&mut reader) {
        Ok(Some(req)) => req,
        Ok(None) => return Ok(()),
        Err(e) => {
            let _ = write_response(
                &mut stream,
                &Response::error(400, "bad_request", e.to_string()),
            );
            return Ok(());
        }
    };
    let resp = route(state, req);
    write_response(&mut stream, &resp)
}

struct SchedulerWorker {
    db: DbHandle,
    extractor: SharedExtractor,
    gpu_extractor: Option<SharedExtractor>,
    cfg: ServiceConfig,
    runtime: Arc<RuntimeState>,
    gate: Arc<Mutex<()>>,
    stop: Arc<Stop>,
}

impl SchedulerWorker {
    fn run(&self) {
        while !self.stop.wait(self.cfg.tick) {
            self.tick();
        }
    }

    fn tick(&self) {
        let now = now_ms();
        let pending = match self.db.pending() {
            Ok(p) => p,
            Err(e) => {
                self.runtime.note_error(format!("pending: {e}"));
                return;
            }
        };
        let voice = self.runtime.voice();
        let pending_tokens: usize = pending.iter().map(|p| estimate_tokens(p.characters)).sum();
        let oldest_pending_s = pending
            .iter()
            .map(|p| ((now - p.oldest_ms).max(0) / 1000) as u64)
            .max()
            .unwrap_or(0);
        let state = PolicyState {
            pending_tokens,
            oldest_pending_s,
            seconds_since_commit: self.runtime.seconds_since_commit(now),
            voice_busy: voice.voice_busy,
            call_ended: voice.call_ended,
            remember_requested: voice.remember_requested,
            worker_busy: self.runtime.processing(),
            free_vram_mib: voice.free_vram_mib,
        };
        let decision = self.cfg.policy.decide(state);
        self.runtime
            .note_decision(decision, pending.len(), pending_tokens, now);
        let model: &dyn Extractor = match decision {
            Decision::Gpu => match &self.gpu_extractor {
                Some(gpu) => &**gpu,
                None => {
                    self.runtime
                        .note_error("policy chose GPU but no GPU brain endpoint is configured");
                    return;
                }
            },
            Decision::Cpu => &*self.extractor,
            Decision::Idle | Decision::Defer => return,
        };
        let Ok(_guard) = self.gate.try_lock() else {
            return;
        };
        let _processing = ProcessingGuard::new(self.runtime.clone());
        let mut attempts = 0usize;
        let mut committed = false;
        'sessions: for p in &pending {
            let key = SessionKey {
                scope: p.scope.clone(),
                session: p.session.clone(),
            };
            loop {
                if attempts >= self.cfg.max_batches_per_tick {
                    break 'sessions;
                }
                let now = now_ms();
                if !self.runtime.health(&key).ready(now) {
                    break;
                }
                let voice = self.runtime.voice();
                if voice.voice_busy && !voice.call_ended && !voice.remember_requested {
                    let oldest_s = ((now - p.oldest_ms).max(0) / 1000) as u64;
                    if oldest_s < self.cfg.policy.max_defer_s {
                        break 'sessions;
                    }
                }
                attempts += 1;
                let mut db = self.db.clone();
                match crate::process_with(&mut db, model, &key.scope, &key.session) {
                    Ok(Some(_commit)) => {
                        committed = true;
                        self.runtime.record_success(&key, now);
                        self.runtime.note_commit(now);
                    }
                    Ok(None) => break,
                    Err(e) => {
                        self.runtime
                            .record_failure(&key, now, self.cfg.backoff, &e.to_string());
                        break;
                    }
                }
            }
        }
        drop(_processing);
        if committed && self.db.pending().map(|p| p.is_empty()).unwrap_or(false) {
            self.runtime.set_voice(VoicePatch {
                call_ended: Some(false),
                remember_requested: Some(false),
                ..VoicePatch::default()
            });
        }
    }
}

fn retention_loop(db: DbHandle, cfg: RetentionConfig, runtime: Arc<RuntimeState>, stop: Arc<Stop>) {
    loop {
        if stop.stopped() {
            break;
        }
        let now = now_ms();
        match run_retention(&db, &cfg, now) {
            Ok(report) => runtime.note_retention(now, report),
            Err(e) => runtime.note_error(format!("retention: {e}")),
        }
        if stop.wait(cfg.interval) {
            break;
        }
    }
}

#[derive(Debug)]
enum Route {
    Index,
    Health,
    Status,
    Scopes,
    Snapshot,
    Events,
    Pending,
    Search,
    Person(String),
    Memory(i64),
    Process,
    Approve,
    Revoke,
    Voice,
    Ingest,
    Grant,
}

fn classify(segments: &[String]) -> Option<Route> {
    Some(match segments {
        [] => Route::Index,
        [one] => match one.as_str() {
            "health" => Route::Health,
            "status" => Route::Status,
            "scopes" => Route::Scopes,
            "snapshot" => Route::Snapshot,
            "events" => Route::Events,
            "pending" => Route::Pending,
            "search" => Route::Search,
            "process" => Route::Process,
            "approve" => Route::Approve,
            "revoke" => Route::Revoke,
            "voice" => Route::Voice,
            "ingest" => Route::Ingest,
            "grant" => Route::Grant,
            _ => return None,
        },
        [head, id] if head == "person" => Route::Person(id.clone()),
        [head, id] if head == "memory" => Route::Memory(id.parse().ok()?),
        _ => return None,
    })
}

fn route(state: &AppState, req: Request) -> Response {
    let segments = req
        .path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let Some(route) = classify(&segments) else {
        return Response::error(404, "not_found", "unknown endpoint");
    };
    let mutating = matches!(
        route,
        Route::Process
            | Route::Approve
            | Route::Revoke
            | Route::Voice
            | Route::Ingest
            | Route::Grant
    );
    if mutating {
        if req.method != "POST" {
            return Response::error(405, "method_not_allowed", "use POST");
        }
        if !state.authorized(&req) {
            return Response::error(401, "unauthorized", "missing or invalid bearer token");
        }
    } else if req.method != "GET" {
        return Response::error(405, "method_not_allowed", "use GET");
    }
    match route {
        Route::Index => Response::ok(json!({
            "ok": true,
            "service": "brain-cascade",
            "version": env!("CARGO_PKG_VERSION")
        })),
        Route::Health => match state.db.ping() {
            Ok(()) => Response::ok(json!({
                "ok": true,
                "db": "ok",
                "version": env!("CARGO_PKG_VERSION"),
                "uptime_ms": state.runtime.uptime_ms()
            })),
            Err(e) => Response::error(503, "db_unavailable", e.to_string()),
        },
        Route::Status => Response::ok(json!({
            "ok": true,
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_ms": state.runtime.uptime_ms(),
            "db": state.cfg.db_path.display().to_string(),
            "brain": {
                "cpu_port": state.cfg.brain_port,
                "gpu_port": state.cfg.brain_gpu_port
            },
            "scheduler": state.runtime.scheduler(),
            "sessions": state.runtime.session_statuses(),
            "voice": state.runtime.voice(),
            "last_commit_ms": state.runtime.last_commit_ms(),
            "retention": state.runtime.retention()
        })),
        Route::Scopes => match state.db.scopes() {
            Ok(scopes) => Response::ok(json!({"ok": true, "scopes": scopes})),
            Err(e) => db_error(e),
        },
        Route::Snapshot => snapshot(state, &req),
        Route::Events => events(state, &req),
        Route::Pending => match state.db.pending() {
            Ok(pending) => Response::ok(json!({"ok": true, "pending": pending})),
            Err(e) => db_error(e),
        },
        Route::Search => search(state, &req),
        Route::Person(id) => person(state, &req, &id),
        Route::Memory(id) => memory(state, &req, id),
        Route::Process => process_now(state, &req),
        Route::Approve => approve(state, &req),
        Route::Revoke => revoke(state, &req),
        Route::Voice => voice(state, &req),
        Route::Ingest => ingest(state, &req),
        Route::Grant => grant(state, &req),
    }
}

fn required_query<'a>(req: &'a Request, key: &str) -> Result<&'a str, Response> {
    req.query_first(key)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            Response::error(
                400,
                "bad_request",
                format!("{key} query parameter is required"),
            )
        })
}

fn parse_users(req: &Request) -> Result<Vec<String>, Response> {
    let mut users = Vec::new();
    for raw in req.query_all("users") {
        for part in raw.split(',') {
            let part = part.trim();
            if !part.is_empty() {
                users.push(part.to_string());
            }
        }
    }
    if users.is_empty() {
        return Err(Response::error(
            400,
            "bad_request",
            "users query parameter is required",
        ));
    }
    Ok(users)
}

fn optional_i64(req: &Request, key: &str) -> Result<Option<i64>, Response> {
    match req.query_first(key) {
        None | Some("") => Ok(None),
        Some(raw) => raw
            .parse()
            .map(Some)
            .map_err(|_| Response::error(400, "bad_request", format!("{key} must be an integer"))),
    }
}

fn optional_usize(req: &Request, key: &str) -> Result<Option<usize>, Response> {
    match req.query_first(key) {
        None | Some("") => Ok(None),
        Some(raw) => raw.parse().map(Some).map_err(|_| {
            Response::error(
                400,
                "bad_request",
                format!("{key} must be a positive integer"),
            )
        }),
    }
}

fn snapshot(state: &AppState, req: &Request) -> Response {
    let scope = match required_query(req, "scope") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let users = match parse_users(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match optional_usize(req, "limit") {
        Ok(v) => v.unwrap_or(500),
        Err(r) => return r,
    };
    let cursor = match optional_i64(req, "cursor") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match state.db.snapshot_page(scope, &users, limit, cursor) {
        Ok(page) => Response::ok(json!({
            "ok": true,
            "revision": page.revision,
            "nodes": page.nodes,
            "edges": page.edges,
            "next_cursor": page.next_cursor,
            "has_more": page.has_more
        })),
        Err(e) => db_error(e),
    }
}

fn events(state: &AppState, req: &Request) -> Response {
    let scope = match required_query(req, "scope") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let users = match parse_users(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let after = match optional_i64(req, "after") {
        Ok(v) => v.unwrap_or(0),
        Err(r) => return r,
    };
    match state.db.events_after(scope, &users, after) {
        Ok(events) => Response::ok(json!({"ok": true, "events": events})),
        Err(e) => db_error(e),
    }
}

fn search(state: &AppState, req: &Request) -> Response {
    let scope = match required_query(req, "scope") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let users = match parse_users(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let query = match req.query_first("q").or_else(|| req.query_first("query")) {
        Some(q) if !q.is_empty() => q,
        _ => return Response::error(400, "bad_request", "q query parameter is required"),
    };
    let limit = match optional_usize(req, "limit") {
        Ok(v) => v.unwrap_or(10),
        Err(r) => return r,
    };
    match state.db.retrieve(scope, &users, query, limit) {
        Ok(memories) => Response::ok(json!({"ok": true, "memories": memories})),
        Err(e) => db_error(e),
    }
}

fn person(state: &AppState, req: &Request, id: &str) -> Response {
    let scope = match required_query(req, "scope") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let users = match parse_users(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match state.db.person(scope, &users, id) {
        Ok(detail) => Response::ok(json!({
            "ok": true,
            "person": detail.person,
            "memories": detail.memories
        })),
        Err(e) => db_error(e),
    }
}

fn memory(state: &AppState, req: &Request, id: i64) -> Response {
    let scope = match required_query(req, "scope") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let users = match parse_users(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match state.db.memory(scope, &users, id) {
        Ok(detail) => Response::ok(json!({
            "ok": true,
            "memory": detail.memory,
            "evidence": detail.evidence
        })),
        Err(e) => db_error(e),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessRequest {
    pub scope: Option<String>,
    pub session: Option<String>,
    pub reset: Option<bool>,
    pub force: Option<bool>,
    pub max_batches: Option<usize>,
    /// "cpu" (default) or "gpu" (requires a configured GPU brain port).
    pub device: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveRequest {
    scope: Option<String>,
    id: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeRequest {
    scope: Option<String>,
    user: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantRequest {
    scope: Option<String>,
    user: Option<String>,
    name: Option<String>,
}

fn process_now(state: &AppState, req: &Request) -> Response {
    let body: ProcessRequest = match req.json() {
        Ok(v) => v,
        Err(e) => return Response::error(400, "bad_request", e.to_string()),
    };
    let model: &dyn Extractor = match body.device.as_deref() {
        None | Some("cpu") => &*state.extractor,
        Some("gpu") => match &state.gpu_extractor {
            Some(gpu) => &**gpu,
            None => {
                return Response::error(400, "bad_request", "GPU brain endpoint is not configured")
            }
        },
        Some(other) => {
            return Response::error(400, "bad_request", format!("unknown device {other}"))
        }
    };
    let _guard = state.gate.lock().unwrap_or_else(|e| e.into_inner());
    if body.reset.unwrap_or(false) {
        state
            .runtime
            .reset_health(body.scope.as_deref(), body.session.as_deref());
    }
    let pending = match state.db.pending() {
        Ok(p) => p,
        Err(e) => return db_error(e),
    };
    let targets = pending
        .into_iter()
        .filter(|p| {
            body.scope.as_deref().map(|s| s == p.scope).unwrap_or(true)
                && body
                    .session
                    .as_deref()
                    .map(|s| s == p.session)
                    .unwrap_or(true)
        })
        .map(|p| SessionKey {
            scope: p.scope,
            session: p.session,
        })
        .collect::<Vec<_>>();
    let max = body
        .max_batches
        .unwrap_or(state.cfg.max_batches_per_tick)
        .clamp(1, 64);
    let _processing = ProcessingGuard::new(state.runtime.clone());
    let mut results = Vec::new();
    for key in targets.into_iter().take(max) {
        let now = now_ms();
        let health = state.runtime.health(&key);
        if !health.ready(now) && !body.force.unwrap_or(false) {
            results.push(json!({
                "scope": key.scope,
                "session": key.session,
                "skipped": if health.quarantined { "quarantined" } else { "backoff" },
                "failures": health.failures,
                "next_attempt_ms": health.next_attempt_ms
            }));
            continue;
        }
        let mut db = state.db.clone();
        match crate::process_with(&mut db, model, &key.scope, &key.session) {
            Ok(Some(commit)) => {
                state.runtime.record_success(&key, now_ms());
                state.runtime.note_commit(now_ms());
                results.push(json!({
                    "scope": key.scope,
                    "session": key.session,
                    "commit": commit
                }));
            }
            Ok(None) => results.push(json!({
                "scope": key.scope,
                "session": key.session,
                "commit": null
            })),
            Err(e) => {
                state
                    .runtime
                    .record_failure(&key, now_ms(), state.cfg.backoff, &e.to_string());
                results.push(json!({
                    "scope": key.scope,
                    "session": key.session,
                    "error": e.to_string()
                }));
            }
        }
    }
    drop(_processing);
    Response::ok(json!({"ok": true, "results": results}))
}

/// POST /ingest: the exact `Utterance` JSON shape the Node client sends.
fn ingest(state: &AppState, req: &Request) -> Response {
    let utterance: crate::Utterance = match req.json_required() {
        Ok(v) => v,
        Err(e) => return Response::error(400, "bad_request", e.to_string()),
    };
    match state.db.ingest(&utterance) {
        Ok(id) => Response::ok(json!({"ok": true, "id": id})),
        Err(e) => db_error(e),
    }
}

/// POST /grant: trusted consent flow only (the model never reaches this).
fn grant(state: &AppState, req: &Request) -> Response {
    let body: GrantRequest = match req.json() {
        Ok(v) => v,
        Err(e) => return Response::error(400, "bad_request", e.to_string()),
    };
    let (Some(scope), Some(user)) = (body.scope, body.user) else {
        return Response::error(400, "bad_request", "scope and user are required");
    };
    let name = body.name.unwrap_or_default();
    match state.db.grant(&scope, &user, &name) {
        Ok(()) => Response::ok(json!({"ok": true})),
        Err(e) => db_error(e),
    }
}

fn approve(state: &AppState, req: &Request) -> Response {
    let body: ApproveRequest = match req.json() {
        Ok(v) => v,
        Err(e) => return Response::error(400, "bad_request", e.to_string()),
    };
    let (Some(scope), Some(id)) = (body.scope, body.id) else {
        return Response::error(400, "bad_request", "scope and id are required");
    };
    match state.db.approve(&scope, id) {
        Ok(()) => Response::ok(json!({"ok": true})),
        Err(e) => db_error(e),
    }
}

fn revoke(state: &AppState, req: &Request) -> Response {
    let body: RevokeRequest = match req.json() {
        Ok(v) => v,
        Err(e) => return Response::error(400, "bad_request", e.to_string()),
    };
    let (Some(scope), Some(user)) = (body.scope, body.user) else {
        return Response::error(400, "bad_request", "scope and user are required");
    };
    match state.db.revoke(&scope, &user) {
        Ok(()) => Response::ok(json!({"ok": true})),
        Err(e) => db_error(e),
    }
}

fn voice(state: &AppState, req: &Request) -> Response {
    let patch: VoicePatch = match req.json() {
        Ok(v) => v,
        Err(e) => return Response::error(400, "bad_request", e.to_string()),
    };
    let voice = state.runtime.set_voice(patch);
    Response::ok(json!({"ok": true, "voice": voice}))
}

fn db_error(e: anyhow::Error) -> Response {
    if e.downcast_ref::<rusqlite::Error>().is_some() {
        return Response::error(503, "db_error", e.to_string());
    }
    let message = e.to_string();
    if message.contains("not authorized") || message.contains("consent") {
        Response::error(403, "forbidden", message)
    } else if message.contains("not found") {
        Response::error(404, "not_found", message)
    } else {
        Response::error(400, "bad_request", message)
    }
}
