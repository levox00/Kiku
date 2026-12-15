//! Client for the local brain service, ported from `src/brain-client.js`.
//!
//! Contract (docs/BRAIN_CASCADE_INTEGRATION.md section 3):
//! - every request has a bounded timeout (default 2 s); callers on the voice
//!   path never await this client,
//! - errors are explicit [`BrainError`] values with a stable code, endpoint and
//!   HTTP status. Messages never contain transcript text, queries or user ids,
//! - audience arguments must come from authenticated host context.
//!
//! The JavaScript module is also the home of the graph projection and the
//! retrieval pipeline in `src/brain-graph.js` and `src/brain-retrieval.js`;
//! both live here because they share the client's data shapes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::Method;
use serde::Serialize;
use serde_json::{json, Map, Value};
use url::Url;

use crate::brain::MEMORY_KINDS;
use crate::store::{Store, StoreError};

pub const DEFAULT_BRAIN_URL: &str = "http://127.0.0.1:8766";
pub const DEFAULT_BRAIN_TIMEOUT_MS: u64 = 2000;

const MAX_TIMEOUT_MS: u64 = 60_000;
const MAX_AUDIENCE: usize = 50;

fn clean(value: &str) -> String {
    value.trim().to_string()
}

/// Trimmed user id list, capped like the JS `audienceFields` helper.
fn audience(users: &[String]) -> Vec<String> {
    users
        .iter()
        .map(|user| clean(user))
        .filter(|user| !user.is_empty())
        .take(MAX_AUDIENCE)
        .collect()
}

fn audience_pairs(users: &[String]) -> Vec<(String, String)> {
    let list = audience(users);
    if list.is_empty() {
        return Vec::new();
    }
    let mut pairs = vec![("users".to_string(), list.join(","))];
    for user in &list {
        pairs.push(("user".to_string(), user.clone()));
    }
    pairs
}

/// `encodeURIComponent` for the characters a validated id can contain.
fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')')
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn is_id(value: &str) -> bool {
    let value = clean(value);
    !value.is_empty()
        && value.len() <= 180
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'.' | b'-'))
}

/// A stable, log-safe client error. Mirrors the JavaScript `BrainError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrainError {
    code: String,
    message: String,
    endpoint: String,
    status: Option<u16>,
}

impl BrainError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            endpoint: String::new(),
            status: None,
        }
    }

    fn with_endpoint(mut self, endpoint: &str) -> Self {
        self.endpoint = endpoint.to_string();
        self
    }

    fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn status(&self) -> Option<u16> {
        self.status
    }

    pub fn is(&self, code: &str) -> bool {
        self.code == code
    }

    pub fn bad_argument(message: impl Into<String>, endpoint: &str) -> Self {
        Self::new("brain_bad_argument", message).with_endpoint(endpoint)
    }

    pub fn timeout(ms: u64, endpoint: &str) -> Self {
        Self::new(
            "brain_timeout",
            format!("Brain request timed out after {ms} ms."),
        )
        .with_endpoint(endpoint)
    }

    pub fn http(status: u16, reason: &str, detail: &str, endpoint: &str) -> Self {
        let reason = if reason.is_empty() {
            String::new()
        } else {
            format!(" {reason}")
        };
        let detail = if detail.is_empty() {
            String::new()
        } else {
            format!(" {detail}")
        };
        Self::new(
            "brain_http_error",
            format!("Brain service returned HTTP {status}{reason}.{detail}"),
        )
        .with_endpoint(endpoint)
        .with_status(status)
    }

    pub fn bad_json(endpoint: &str, status: Option<u16>) -> Self {
        let mut error = Self::new("brain_bad_json", "Brain service returned invalid JSON.")
            .with_endpoint(endpoint);
        error.status = status;
        error
    }

    pub fn aborted(endpoint: &str) -> Self {
        Self::new("brain_aborted", "Brain request was cancelled.").with_endpoint(endpoint)
    }

    pub fn unreachable(base_url: &str, endpoint: &str) -> Self {
        Self::new(
            "brain_unreachable",
            format!("Brain service is not reachable at {base_url}."),
        )
        .with_endpoint(endpoint)
    }
}

impl fmt::Display for BrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BrainError {}

/// Cooperative cancellation that works without a runtime handle.
///
/// The JavaScript client takes an `AbortSignal`; Rust callers share this flag
/// instead. Requests check it before sending and after the response, so a
/// cancelled request finishes at the latest when its bounded timeout fires.
#[derive(Debug, Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Per-request overrides. `timeout` mirrors the JS `opts.timeoutMs`; `cancel`
/// mirrors `opts.signal`.
#[derive(Debug, Clone, Default)]
pub struct RequestOptions {
    pub timeout: Option<Duration>,
    pub cancel: Option<Cancellation>,
}

impl RequestOptions {
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            timeout: Some(timeout),
            cancel: None,
        }
    }

    pub fn with_cancel(cancel: Cancellation) -> Self {
        Self {
            timeout: None,
            cancel: Some(cancel),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(Cancellation::is_cancelled)
    }

    fn timeout_for(&self, fallback: Duration) -> Duration {
        match self.timeout {
            Some(timeout) if !timeout.is_zero() => timeout,
            _ => fallback,
        }
    }
}

fn clamp_timeout(timeout: Duration) -> Duration {
    if timeout.is_zero() {
        Duration::from_millis(DEFAULT_BRAIN_TIMEOUT_MS)
    } else {
        timeout.min(Duration::from_millis(MAX_TIMEOUT_MS))
    }
}

/// Snapshot query, mirroring the JS default object `{scope, users, limit=500, cursor}`.
#[derive(Debug, Clone)]
pub struct SnapshotRequest<'a> {
    pub scope: Option<&'a str>,
    pub users: &'a [String],
    pub limit: usize,
    pub cursor: Option<&'a str>,
    pub options: RequestOptions,
}

impl<'a> Default for SnapshotRequest<'a> {
    fn default() -> Self {
        Self {
            scope: None,
            users: &[],
            limit: 500,
            cursor: None,
            options: RequestOptions::default(),
        }
    }
}

/// Events query, mirroring `{after=0, scope, users, limit=200}`.
#[derive(Debug, Clone)]
pub struct EventsRequest<'a> {
    pub after: i64,
    pub scope: Option<&'a str>,
    pub users: &'a [String],
    pub limit: usize,
    pub options: RequestOptions,
}

impl<'a> Default for EventsRequest<'a> {
    fn default() -> Self {
        Self {
            after: 0,
            scope: None,
            users: &[],
            limit: 200,
            options: RequestOptions::default(),
        }
    }
}

/// Person/memory inspector query `{scope, users}`.
#[derive(Debug, Clone, Default)]
pub struct LookupRequest<'a> {
    pub scope: Option<&'a str>,
    pub users: &'a [String],
    pub options: RequestOptions,
}

/// Scoped search / voice-retrieval query `{scope, users, query, limit}`.
#[derive(Debug, Clone, Default)]
pub struct SearchRequest<'a> {
    pub scope: Option<&'a str>,
    pub users: &'a [String],
    pub query: &'a str,
    pub limit: usize,
    pub options: RequestOptions,
}

/// Voice-state flags. `None` means "do not send this field", like `undefined`.
#[derive(Debug, Clone, Default)]
pub struct VoiceState {
    pub voice_busy: Option<bool>,
    pub call_ended: Option<bool>,
    pub remember_requested: Option<bool>,
    pub free_vram_mib: Option<i64>,
}

/// Ingest payload, mirroring `{scope, session, speaker, externalId, atMs, text}`.
#[derive(Debug, Clone)]
pub struct IngestRequest<'a> {
    pub scope: &'a str,
    pub session: &'a str,
    pub speaker: &'a str,
    pub external_id: &'a str,
    pub at_ms: Option<i64>,
    pub text: &'a str,
    pub options: RequestOptions,
}

impl<'a> IngestRequest<'a> {
    pub fn new(scope: &'a str, session: &'a str, speaker: &'a str, text: &'a str) -> Self {
        Self {
            scope,
            session,
            speaker,
            external_id: "",
            at_ms: None,
            text,
            options: RequestOptions::default(),
        }
    }
}

/// Result of the voice-only prefilter: `{skipped:true}` in JavaScript.
#[derive(Debug, Clone, PartialEq)]
pub enum IngestResult {
    Skipped,
    Ingested(Value),
}

pub struct BrainClient {
    base_url: String,
    token: String,
    timeout: Duration,
    http: reqwest::Client,
}

impl BrainClient {
    pub fn new(
        base_url: impl AsRef<str>,
        token: impl AsRef<str>,
        timeout: Duration,
    ) -> Result<Self, BrainError> {
        let raw = base_url.as_ref();
        let raw = if raw.trim().is_empty() {
            DEFAULT_BRAIN_URL
        } else {
            raw
        };
        let base_url = raw.trim_end_matches('/').to_string();
        let parsed = Url::parse(&base_url).map_err(|_| {
            BrainError::bad_argument("Brain base URL must be an absolute URL.", "")
        })?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
            return Err(BrainError::bad_argument(
                "Brain base URL must be an absolute http(s) URL.",
                "",
            ));
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| BrainError::unreachable(&base_url, ""))?;
        Ok(Self {
            base_url,
            token: clean(token.as_ref()),
            timeout: clamp_timeout(timeout),
            http,
        })
    }

    /// The local service with the JavaScript defaults.
    pub fn local() -> Self {
        Self::new(
            DEFAULT_BRAIN_URL,
            "",
            Duration::from_millis(DEFAULT_BRAIN_TIMEOUT_MS),
        )
        .expect("default brain URL is valid")
    }

    pub fn url(&self) -> &str {
        &self.base_url
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// The SSE endpoint exposed by the brain service's HTTP surface.
    pub fn events_stream_url(&self, since: i64) -> String {
        format!("{}/events/stream?since={}", self.base_url, since.max(0))
    }

    fn build_url(&self, path: &str, query: &[(String, String)]) -> Result<Url, BrainError> {
        let mut url = Url::parse(&format!("{}{}", self.base_url, path)).map_err(|_| {
            BrainError::unreachable(&self.base_url, path)
        })?;
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in query {
                if value.is_empty() {
                    continue;
                }
                pairs.append_pair(key, value);
            }
        }
        Ok(url)
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
        options: &RequestOptions,
    ) -> Result<Value, BrainError> {
        if options.is_cancelled() {
            return Err(BrainError::aborted(path));
        }
        let url = self.build_url(path, query)?;
        let timeout = options.timeout_for(self.timeout);
        let mut request = self
            .http
            .request(method, url)
            .header(ACCEPT, "application/json")
            .timeout(timeout);
        if body.is_some() {
            request = request.header(CONTENT_TYPE, "application/json");
        }
        if !self.token.is_empty() {
            request = request.header(AUTHORIZATION, format!("Bearer {}", self.token));
        }
        if let Some(body) = body {
            request = request.body(body.to_string());
        }
        let response = request.send().await.map_err(|error| {
            if options.is_cancelled() {
                BrainError::aborted(path)
            } else if error.is_timeout() {
                BrainError::timeout(timeout.as_millis() as u64, path)
            } else {
                BrainError::unreachable(&self.base_url, path)
            }
        })?;
        if options.is_cancelled() {
            return Err(BrainError::aborted(path));
        }
        let status = response.status();
        if status.is_redirection() {
            // fetch(..., {redirect:'error'}) rejects; surface it as unreachable.
            return Err(BrainError::unreachable(&self.base_url, path));
        }
        let text = response.text().await.map_err(|_error| {
            if options.is_cancelled() {
                BrainError::aborted(path)
            } else {
                BrainError::unreachable(&self.base_url, path)
            }
        })?;
        if !status.is_success() {
            let detail = http_detail(&text);
            return Err(BrainError::http(
                status.as_u16(),
                status.canonical_reason().unwrap_or(""),
                &detail,
                path,
            ));
        }
        if text.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|_| BrainError::bad_json(path, Some(status.as_u16())))
    }

    // Read-only endpoints.

    pub async fn health(&self, options: RequestOptions) -> Result<Value, BrainError> {
        self.request(Method::GET, "/health", &[], None, &options)
            .await
    }

    pub async fn status(&self, options: RequestOptions) -> Result<Value, BrainError> {
        self.request(Method::GET, "/status", &[], None, &options)
            .await
    }

    pub async fn scopes(&self, options: RequestOptions) -> Result<Value, BrainError> {
        self.request(Method::GET, "/scopes", &[], None, &options)
            .await
    }

    pub async fn pending(
        &self,
        scope: Option<&str>,
        options: RequestOptions,
    ) -> Result<Value, BrainError> {
        let query = query_pairs(&[("scope", scope)]);
        self.request(Method::GET, "/pending", &query, None, &options)
            .await
    }

    pub async fn snapshot(&self, request: SnapshotRequest<'_>) -> Result<Value, BrainError> {
        let limit = match request.limit {
            0 => 500,
            limit => limit.clamp(1, 2000),
        };
        // JS: Math.max(1, Math.min(2000, Number(limit) || 500)); usize cannot
        // carry a negative or fractional value, 0 means "default".
        let mut query = query_pairs(&[("scope", request.scope)]);
        query.extend(audience_pairs(request.users));
        query.push(("limit".to_string(), limit.to_string()));
        if let Some(cursor) = request.cursor {
            if !cursor.is_empty() {
                query.push(("cursor".to_string(), cursor.to_string()));
            }
        }
        self.request(Method::GET, "/snapshot", &query, None, &request.options)
            .await
    }

    pub async fn events(&self, request: EventsRequest<'_>) -> Result<Value, BrainError> {
        let mut query = vec![(
            "after".to_string(),
            request.after.max(0).to_string(),
        )];
        query.extend(query_pairs(&[("scope", request.scope)]));
        query.extend(audience_pairs(request.users));
        query.push(("limit".to_string(), request.limit.to_string()));
        self.request(Method::GET, "/events", &query, None, &request.options)
            .await
    }

    pub async fn person(
        &self,
        id: &str,
        request: LookupRequest<'_>,
    ) -> Result<Value, BrainError> {
        if !is_id(id) {
            return Err(BrainError::bad_argument(
                "A valid person id is required.",
                "/person",
            ));
        }
        let mut query = query_pairs(&[("scope", request.scope)]);
        query.extend(audience_pairs(request.users));
        let path = format!("/person/{}", encode_uri_component(&clean(id)));
        self.request(Method::GET, &path, &query, None, &request.options)
            .await
    }

    pub async fn memory(
        &self,
        id: &str,
        request: LookupRequest<'_>,
    ) -> Result<Value, BrainError> {
        if !is_id(id) {
            return Err(BrainError::bad_argument(
                "A valid memory id is required.",
                "/memory",
            ));
        }
        let mut query = query_pairs(&[("scope", request.scope)]);
        query.extend(audience_pairs(request.users));
        let path = format!("/memory/{}", encode_uri_component(&clean(id)));
        self.request(Method::GET, &path, &query, None, &request.options)
            .await
    }

    pub async fn search(&self, request: SearchRequest<'_>) -> Result<Value, BrainError> {
        let limit = match request.limit {
            0 => 10,
            limit => limit.clamp(1, 50),
        };
        let mut query = query_pairs(&[("scope", request.scope)]);
        query.extend(audience_pairs(request.users));
        query.push(("q".to_string(), request.query.to_string()));
        query.push(("limit".to_string(), limit.to_string()));
        self.request(Method::GET, "/search", &query, None, &request.options)
            .await
    }

    /// The voice orchestrator uses the same scoped, audience-checked route.
    pub async fn retrieve(&self, request: SearchRequest<'_>) -> Result<Value, BrainError> {
        self.search(request).await
    }

    // Mutations. The local control bridge additionally requires its bearer
    // token before it proxies any of these (control/docs/BRIDGE.md).

    pub async fn voice_state(
        &self,
        state: VoiceState,
        options: RequestOptions,
    ) -> Result<Value, BrainError> {
        let mut body = Map::new();
        for (key, value) in [
            ("voice_busy", state.voice_busy),
            ("call_ended", state.call_ended),
            ("remember_requested", state.remember_requested),
        ] {
            if let Some(value) = value {
                body.insert(key.to_string(), Value::Bool(value));
            }
        }
        if let Some(vram) = state.free_vram_mib {
            if !(0..=9_007_199_254_740_991).contains(&vram) {
                return Err(BrainError::bad_argument(
                    "Free VRAM must be a non-negative integer.",
                    "/voice",
                ));
            }
            body.insert("free_vram_mib".to_string(), Value::from(vram));
        }
        self.request(
            Method::POST,
            "/voice",
            &[],
            Some(&Value::Object(body)),
            &options,
        )
        .await
    }

    pub async fn ingest(&self, request: IngestRequest<'_>) -> Result<Value, BrainError> {
        let body = json!({
            "scope": clean(request.scope),
            "session": clean(request.session),
            "speaker": clean(request.speaker),
            "external_id": clean(request.external_id),
            "at_ms": match request.at_ms {
                Some(0) | None => crate::brain::now_ms(),
                Some(at) => at.max(0),
            },
            "text": truncate(request.text, 4096),
        });
        self.request(Method::POST, "/ingest", &[], Some(&body), &request.options)
            .await
    }

    /// Voice-only prefilter: acknowledgements, routine checks and explicit
    /// privacy requests never reach HTTP.
    pub async fn ingest_call_segment(
        &self,
        request: IngestRequest<'_>,
    ) -> Result<IngestResult, BrainError> {
        if skip_call_segment(request.text) {
            return Ok(IngestResult::Skipped);
        }
        self.ingest(request).await.map(IngestResult::Ingested)
    }

    pub async fn process(
        &self,
        scope: &str,
        session: &str,
        options: RequestOptions,
    ) -> Result<Value, BrainError> {
        let body = json!({"scope": clean(scope), "session": clean(session)});
        self.request(Method::POST, "/process", &[], Some(&body), &options)
            .await
    }

    pub async fn approve(
        &self,
        scope: &str,
        id: i64,
        options: RequestOptions,
    ) -> Result<Value, BrainError> {
        let body = json!({"scope": clean(scope), "id": id});
        self.request(Method::POST, "/approve", &[], Some(&body), &options)
            .await
    }

    pub async fn revoke(
        &self,
        scope: &str,
        user_id: &str,
        options: RequestOptions,
    ) -> Result<Value, BrainError> {
        // The service's RevokeRequest field is `user` (deny_unknown_fields).
        let body = json!({"scope": clean(scope), "user": clean(user_id)});
        self.request(Method::POST, "/revoke", &[], Some(&body), &options)
            .await
    }

    pub async fn grant(
        &self,
        scope: &str,
        user_id: &str,
        name: &str,
        options: RequestOptions,
    ) -> Result<Value, BrainError> {
        let body = json!({
            "scope": clean(scope),
            "user": clean(user_id),
            "name": truncate(&clean(name), 100),
        });
        self.request(Method::POST, "/grant", &[], Some(&body), &options)
            .await
    }

    /// True when `/health` answers within the timeout; never throws.
    pub async fn available(&self, timeout_ms: u64) -> bool {
        let options = RequestOptions::with_timeout(Duration::from_millis(timeout_ms));
        self.health(options).await.is_ok()
    }
}

impl Default for BrainClient {
    fn default() -> Self {
        Self::local()
    }
}

/// SSE endpoint served by the control bridge (`setup/control-bridge.mjs`):
/// `GET /api/brain/events/stream?since=<seq>`, with `Last-Event-ID` as the
/// fallback cursor. The service itself exposes [/events] for the same outbox.
pub fn control_events_stream_url(control_base_url: &str, since: i64) -> String {
    format!(
        "{}/api/brain/events/stream?since={}",
        control_base_url.trim_end_matches('/'),
        since.max(0)
    )
}

fn query_pairs<'a>(pairs: &[(&str, Option<&'a str>)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .filter_map(|(key, value)| {
            value
                .map(clean)
                .filter(|value| !value.is_empty())
                .map(|value| ((*key).to_string(), value))
        })
        .collect()
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

/// Extract the service's `{ok:false,error:{code,message}}` detail. Never the
/// request query or body, so it is safe to log.
fn http_detail(text: &str) -> String {
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return String::new();
    };
    let error = parsed.get("error");
    let detail = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .or_else(|| error.and_then(Value::as_str))
        .unwrap_or("");
    truncate(detail, 200)
}
// ---------------------------------------------------------------------------
// Voice capture prefilter (brain-client.js `skipCallSegment`)
// ---------------------------------------------------------------------------

const FILLER_TEXT: &str = "ah aha ahh also danke dankeschön dankeschon doch echt genau gut hallo hey hi hm hmm hmmm ja jo jup klar kiku mh mhm mhh moin nee nein na nö nun ok okay schön so super tschüss und wow äh ähm alright bye cool great hello huh indeed mm mmm nah nice no nope oh right sure thanks uh uhm um well yeah yep yes yo yup";

fn filler() -> &'static HashSet<&'static str> {
    static FILLER: std::sync::OnceLock<HashSet<&'static str>> = std::sync::OnceLock::new();
    FILLER.get_or_init(|| FILLER_TEXT.split(' ').collect())
}

fn word_pattern() -> &'static regex::Regex {
    static WORD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    WORD.get_or_init(|| regex::Regex::new(r"[\p{L}\p{N}]+").expect("word regex"))
}

fn privacy_patterns() -> &'static [regex::Regex] {
    static PATTERNS: std::sync::OnceLock<Vec<regex::Regex>> = std::sync::OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            regex::Regex::new(
                r"(?:^| )(?:(?:do not|don t) (?:remember|save)|nicht merken|nicht speichern|vergiss das)(?: |$)",
            )
            .expect("privacy regex"),
            regex::Regex::new(
                r"(?:^| )(?:my (?:password|api key) is|mein (?:passwort|api schlüssel) ist)(?: |$)",
            )
            .expect("privacy regex"),
        ]
    })
}

fn kiku_prefix() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"^(?:hey |hi )?kiku ").expect("prefix regex"))
}

fn kiku_suffix() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r" kiku$").expect("suffix regex"))
}

fn chatter_patterns() -> &'static [regex::Regex] {
    static PATTERNS: std::sync::OnceLock<Vec<regex::Regex>> = std::sync::OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"^(?:thank you(?: very much)?|you re welcome|see you(?: later)?|good (?:morning|evening|night)|how are you(?: doing)?)$",
            r"^(?:guten (?:morgen|tag|abend)|gute nacht|alles (?:klar|gut)|vielen dank|bis (?:bald|später|dann)|wie geht(?: es dir| s)?)$",
            r"^(?:(?:can|do) you hear me(?: now)?|kannst du mich (?:jetzt )?hören|hörst du mich(?: jetzt)?)$",
            r"^(?:(?:mic|microphone|sound|mikrofon) (?:check|test)|test(?:ing)?(?: one two(?: three)?| eins zwei(?: drei)?)?)$",
        ]
        .iter()
        .map(|pattern| regex::Regex::new(pattern).expect("chatter regex"))
        .collect()
    })
}

/// True when a voice segment is only filler, a routine check or an explicit
/// privacy request. Never used for manually submitted text.
pub fn skip_call_segment(text: &str) -> bool {
    let lower = text.to_lowercase();
    let words: Vec<&str> = word_pattern()
        .find_iter(&lower)
        .map(|found| found.as_str())
        .collect();
    if words.is_empty() || words.iter().all(|word| filler().contains(word)) {
        return true;
    }
    let line = words.join(" ");
    if privacy_patterns().iter().any(|pattern| pattern.is_match(&line)) {
        return true;
    }
    let plain = kiku_prefix().replace(&line, "").to_string();
    let plain = kiku_suffix().replace(&plain, "").to_string();
    chatter_patterns()
        .iter()
        .any(|pattern| pattern.is_match(&plain))
}
// ---------------------------------------------------------------------------
// Graph projection (brain-graph.js `projectGraph` / `nodeDetails`)
// ---------------------------------------------------------------------------
//
// The JavaScript version reads every `items`/`prefs` row with raw SQL. The Rust
// `Store` only exposes scoped lookups (`prefs`, `get`, `list`, `events_since`,
// `event_head`, `globals`), so a *global* graph needs the caller to pass the
// known scopes. `project_graph(store, None)` falls back to `@bot` only;
// `project_graph_with_scopes` produces the complete global view.
//
// `Store` has no `SELECT scope FROM prefs UNION SELECT scope FROM items` and no
// scope-less `get`, so `node_details` also takes the known scopes for lookups
// outside the supplied scope.

const NODE_SELF: &str = "self";

#[derive(Debug, Clone)]
pub struct GraphRows {
    pub memories: Vec<Value>,
    pub persons: Vec<Value>,
    pub scopes: Vec<String>,
    pub identity: Value,
    pub character: Option<Value>,
    pub head: i64,
}

impl GraphRows {
    /// Collect the rows the projection needs. `known_scopes` is only used when
    /// `scope` is `None`; it should contain every persisted scope.
    pub fn collect(
        store: &Store,
        scope: Option<&str>,
        known_scopes: &[String],
    ) -> Result<Self, StoreError> {
        let target = target_scopes(scope, known_scopes);
        let mut memories = Vec::new();
        let mut persons = Vec::new();
        for candidate in &target {
            memories.extend(scoped_rows(store, candidate, "memory", 1000)?);
            persons.extend(scoped_rows(store, candidate, "person", 1000)?);
        }
        memories.sort_by(|left, right| {
            field_i64(right, "updated")
                .unwrap_or(0)
                .cmp(&field_i64(left, "updated").unwrap_or(0))
        });
        persons.sort_by(|left, right| {
            field_i64(right, "updated")
                .unwrap_or(0)
                .cmp(&field_i64(left, "updated").unwrap_or(0))
        });

        let prefs_scope = scope.unwrap_or("@bot");
        let prefs = store.prefs(prefs_scope)?;
        let character = prefs
            .get("character")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .and_then(|id| store.get(prefs_scope, "character", id).ok());
        let identity = store.identity()?;
        let scopes = target
            .into_iter()
            .filter(|candidate| candidate != "@bot")
            .filter(|candidate| scope.is_none() || scope == Some(candidate.as_str()))
            .collect();
        Ok(Self {
            memories,
            persons,
            scopes,
            identity,
            character,
            head: store.event_head()?,
        })
    }
}

fn target_scopes(scope: Option<&str>, known_scopes: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |candidate: &str| {
        let candidate = candidate.trim();
        if !candidate.is_empty() && !out.iter().any(|value: &String| value == candidate) {
            out.push(candidate.to_string());
        }
    };
    if let Some(scope) = scope {
        push(scope);
    } else {
        for candidate in known_scopes {
            push(candidate);
        }
        push("@bot");
    }
    out
}

fn scoped_rows(
    store: &Store,
    scope: &str,
    kind: &str,
    limit: usize,
) -> Result<Vec<Value>, StoreError> {
    Ok(store
        .list(scope, kind, 0, limit, "", "")?
        .into_iter()
        .map(|row| with_scope(row, scope))
        .collect())
}

fn with_scope(mut row: Value, scope: &str) -> Value {
    if let Some(object) = row.as_object_mut() {
        object.insert("scope".to_string(), Value::from(scope));
    }
    row
}

fn field_str<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn field_string(value: &Value, key: &str) -> String {
    field_str(value, key).to_string()
}

fn field_i64(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn short(value: &str, max: usize) -> String {
    collapse_whitespace(value).chars().take(max).collect()
}

fn user_of_scope(scope: &str) -> Option<&str> {
    if scope.is_empty() || scope == "@bot" || !scope.contains(':') {
        return None;
    }
    scope.rsplit(':').next().filter(|user| !user.is_empty())
}

fn tags_of(memory: &Value) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if let Some(keywords) = memory.get("keywords").and_then(Value::as_array) {
        for keyword in keywords {
            let tag = keyword.as_str().map(clean).unwrap_or_default();
            if !tag.is_empty() && seen.insert(tag.clone()) {
                out.push(tag);
                if out.len() == 12 {
                    break;
                }
            }
        }
    }
    out
}

fn is_self_memory(memory: &Value, self_name: &str) -> bool {
    if field_str(memory, "scope") == "@bot" {
        return true;
    }
    let name = collapse_whitespace(self_name).to_lowercase();
    !name.is_empty() && collapse_whitespace(field_str(memory, "about")).to_lowercase() == name
}

fn memory_summary(memory: &Value) -> Value {
    json!({
        "id": field_string(memory, "id"),
        "kind": memory.get("kind").and_then(Value::as_str).unwrap_or("fact"),
        "category": field_string(memory, "category"),
        "content": field_string(memory, "content"),
        "about": field_string(memory, "about"),
        "scope": field_string(memory, "scope"),
        "at": field_i64(memory, "updated").map(Value::from).unwrap_or(Value::Null),
    })
}

#[derive(Debug, Clone, Serialize)]
struct GraphNode {
    id: String,
    kind: &'static str,
    label: String,
    subtype: String,
    at: Option<i64>,
    weight: i64,
}

#[derive(Debug, Clone, Serialize)]
struct GraphEdge {
    from: String,
    to: String,
    kind: &'static str,
    weight: i64,
}

#[derive(Default)]
struct GraphBuilder {
    nodes: HashMap<String, GraphNode>,
    edges: Vec<GraphEdge>,
    edge_index: HashMap<String, usize>,
}

impl GraphBuilder {
    fn add_node(&mut self, node: GraphNode) {
        self.nodes.entry(node.id.clone()).or_insert(node);
    }

    /// Edges are undirected for de-duplication, but the first insertion keeps
    /// its direction, exactly like the JavaScript `addEdge`.
    fn add_edge(&mut self, from: &str, to: &str, kind: &'static str, weight: i64) {
        if from.is_empty() || to.is_empty() || from == to {
            return;
        }
        let (left, right) = if from < to { (from, to) } else { (to, from) };
        let key = format!("{kind}:{left}:{right}");
        if let Some(index) = self.edge_index.get(&key) {
            self.edges[*index].weight += weight;
            return;
        }
        self.edge_index.insert(key, self.edges.len());
        self.edges.push(GraphEdge {
            from: from.to_string(),
            to: to.to_string(),
            kind,
            weight,
        });
    }
}

fn node_kind_order(kind: &str) -> u8 {
    match kind {
        "self" => 0,
        "person" => 1,
        "topic" => 2,
        "memory" => 3,
        _ => 9,
    }
}

/// Project the graph over one scope (or over `@bot` when `scope` is `None`).
/// Use [`project_graph_with_scopes`] for the complete global view.
pub fn project_graph(store: &Store, scope: Option<&str>) -> Result<Value, StoreError> {
    project_graph_with_scopes(store, scope, &[])
}

/// Project the graph, using `known_scopes` to reach every persisted scope when
/// `scope` is `None`.
pub fn project_graph_with_scopes(
    store: &Store,
    scope: Option<&str>,
    known_scopes: &[String],
) -> Result<Value, StoreError> {
    let rows = GraphRows::collect(store, scope, known_scopes)?;
    Ok(project_rows(&rows, scope))
}

/// Pure projection so callers (and tests) can supply pre-collected rows.
pub fn project_rows(rows: &GraphRows, scope: Option<&str>) -> Value {
    let only = scope.map(str::to_string);
    let in_scope = |value: &Value| only.as_deref().is_none_or(|only| field_str(value, "scope") == only);
    let memories: Vec<&Value> = rows.memories.iter().filter(|row| in_scope(row)).collect();
    let persons: Vec<&Value> = rows.persons.iter().filter(|row| in_scope(row)).collect();
    let scopes: Vec<&String> = rows
        .scopes
        .iter()
        .filter(|candidate| only.as_deref().is_none_or(|only| candidate.as_str() == only))
        .collect();
    let memory_ids: HashSet<String> = memories
        .iter()
        .map(|memory| field_string(memory, "id"))
        .filter(|id| !id.is_empty())
        .collect();

    let mut graph = GraphBuilder::default();
    let self_name = rows
        .character
        .as_ref()
        .map(|character| field_string(character, "name"))
        .filter(|name| !name.is_empty())
        .or_else(|| {
            rows.identity
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    graph.add_node(GraphNode {
        id: NODE_SELF.to_string(),
        kind: "self",
        label: self_name.clone(),
        subtype: "character".to_string(),
        at: rows
            .character
            .as_ref()
            .and_then(|character| field_i64(character, "updated")),
        weight: 0,
    });

    struct Person {
        user_id: String,
        name: String,
        at: Option<i64>,
    }
    let mut people: BTreeMap<String, Person> = BTreeMap::new();
    let mut touch = |user_id: &str, name: &str, at: Option<i64>| {
        if user_id.is_empty() {
            return;
        }
        let person = people.entry(user_id.to_string()).or_insert_with(|| Person {
            user_id: user_id.to_string(),
            name: String::new(),
            at: None,
        });
        if !name.is_empty() {
            person.name = name.to_string();
        }
        if let Some(at) = at {
            if person.at.map(|current| at > current).unwrap_or(true) {
                person.at = Some(at);
            }
        }
    };
    for row in &persons {
        touch(
            field_str(row, "userId"),
            field_str(row, "name"),
            field_i64(row, "lastSeen").or_else(|| field_i64(row, "updated")),
        );
    }
    for scope in &scopes {
        if let Some(user_id) = user_of_scope(scope) {
            touch(user_id, "", None);
        }
    }
    for memory in &memories {
        if let Some(user_id) = user_of_scope(field_str(memory, "scope")) {
            touch(user_id, "", field_i64(memory, "updated"));
        }
    }
    for person in people.values() {
        let id = format!("person:{}", person.user_id);
        graph.add_node(GraphNode {
            id: id.clone(),
            kind: "person",
            label: if person.name.is_empty() {
                format!("User {}", person.user_id)
            } else {
                person.name.clone()
            },
            subtype: "discord-user".to_string(),
            at: person.at,
            weight: 0,
        });
        graph.add_edge(NODE_SELF, &id, "self-person", 1);
    }

    for memory in &memories {
        let id = format!("memory:{}", field_string(memory, "id"));
        let content = short(field_str(memory, "content"), 80);
        let kind = field_str(memory, "kind");
        graph.add_node(GraphNode {
            id: id.clone(),
            kind: "memory",
            label: if content.is_empty() {
                "(empty memory)".to_string()
            } else {
                content
            },
            subtype: if MEMORY_KINDS.contains(&kind) {
                kind.to_string()
            } else {
                "fact".to_string()
            },
            at: field_i64(memory, "updated"),
            weight: 0,
        });
    }

    let mut topics: BTreeMap<String, i64> = BTreeMap::new();
    for memory in &memories {
        let memory_id = format!("memory:{}", field_string(memory, "id"));
        if let Some(user_id) = user_of_scope(field_str(memory, "scope")) {
            if people.contains_key(user_id) {
                graph.add_edge(
                    &format!("person:{user_id}"),
                    &memory_id,
                    "person-memory",
                    1,
                );
            }
        }
        if is_self_memory(memory, &self_name) {
            graph.add_edge(NODE_SELF, &memory_id, "self-memory", 1);
        }
        for tag in tags_of(memory) {
            *topics.entry(tag.clone()).or_insert(0) += 1;
            graph.add_edge(
                &memory_id,
                &format!("topic:{tag}"),
                "memory-topic",
                1,
            );
        }
        if let Some(links) = memory.get("links").and_then(Value::as_array) {
            for link in links {
                if let Some(link) = link.as_str() {
                    if memory_ids.contains(link) {
                        graph.add_edge(
                            &memory_id,
                            &format!("memory:{link}"),
                            "memory-memory",
                            1,
                        );
                    }
                }
            }
        }
        if let Some(superseded) = memory
            .get("supersededBy")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            if memory_ids.contains(superseded) {
                graph.add_edge(
                    &memory_id,
                    &format!("memory:{superseded}"),
                    "memory-memory",
                    1,
                );
            }
        }
    }
    for (tag, count) in &topics {
        graph.add_node(GraphNode {
            id: format!("topic:{tag}"),
            kind: "topic",
            label: tag.clone(),
            subtype: "tag".to_string(),
            at: None,
            weight: *count,
        });
    }

    // Weight is the real degree (or the real memory count for topics), never an
    // invented importance. The degree loop overwrites the topic count.
    let mut degree: HashMap<String, i64> = HashMap::new();
    for edge in &graph.edges {
        *degree.entry(edge.from.clone()).or_insert(0) += 1;
        *degree.entry(edge.to.clone()).or_insert(0) += 1;
    }
    for node in graph.nodes.values_mut() {
        node.weight = *degree.get(&node.id).unwrap_or(&0);
    }
    let mut nodes: Vec<GraphNode> = graph.nodes.into_values().collect();
    nodes.sort_by(|left, right| {
        node_kind_order(left.kind)
            .cmp(&node_kind_order(right.kind))
            .then_with(|| left.id.cmp(&right.id))
    });
    let edges = graph.edges;
    json!({
        "revision": rows.head,
        "nodes": nodes,
        "edges": edges,
    })
}

fn unknown_node() -> Value {
    json!({"ok": false, "error": "Unknown node."})
}

/// Inspector payload for one node (`self`, `person:<id>`, `memory:<id>` or
/// `topic:<tag>`). Store errors surface as `{ok:false}` like a missing node.
pub fn node_details(store: &Store, id: &str, scope: Option<&str>) -> Value {
    node_details_with_scopes(store, id, scope, &[])
}

pub fn node_details_with_scopes(
    store: &Store,
    id: &str,
    scope: Option<&str>,
    known_scopes: &[String],
) -> Value {
    if id == NODE_SELF {
        return self_details(store, scope, known_scopes);
    }
    let (kind, key) = match id.find(':') {
        Some(index) => (&id[..index], &id[index + 1..]),
        None => (id, ""),
    };
    match kind {
        "person" => person_details(store, key, scope, known_scopes),
        "memory" => memory_details(store, key, scope, known_scopes),
        "topic" => topic_details(store, key, scope, known_scopes),
        _ => unknown_node(),
    }
}


/// Scopes an inspector scans. JavaScript queries items without a scope
/// filter for self, memory:<id> and topic:<tag>; the Rust store cannot, so
/// known scopes are included for those lookups.
fn inspector_scopes(scope: Option<&str>, known_scopes: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |candidate: &str| {
        let candidate = candidate.trim();
        if !candidate.is_empty() && !out.iter().any(|value: &String| value == candidate) {
            out.push(candidate.to_string());
        }
    };
    if let Some(scope) = scope {
        push(scope);
    }
    for candidate in target_scopes(None, known_scopes) {
        push(&candidate);
    }
    out
}

fn self_details(store: &Store, scope: Option<&str>, known_scopes: &[String]) -> Value {
    let selected = scope.unwrap_or("@bot");
    let Ok(identity) = store.identity() else {
        return unknown_node();
    };
    let mut prefs = match store.prefs(selected) {
        Ok(prefs) => prefs,
        Err(_) => return unknown_node(),
    };
    let mut character = prefs
        .get("character")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .and_then(|id| store.get(selected, "character", id).ok());
    let mut character_scope = selected.to_string();
    if character.is_none() {
        // The self node is global: without a scoped character, use the most
        // recent real character among the known scopes.
        let mut best: Option<(i64, Value, String)> = None;
        for candidate in target_scopes(scope, known_scopes) {
            let Ok(rows) = store.list(&candidate, "character", 0, 1, "", "") else {
                continue;
            };
            if let Some(row) = rows.into_iter().next() {
                let updated = field_i64(&row, "updated").unwrap_or(0);
                if best.as_ref().map(|(at, _, _)| updated > *at).unwrap_or(true) {
                    best = Some((updated, row, candidate.clone()));
                }
            }
        }
        if let Some((_, row, candidate)) = best {
            character = Some(row);
            character_scope = candidate;
        }
    }
    if selected == "@bot" && character_scope != "@bot" {
        if let Ok(scoped) = store.prefs(&character_scope) {
            prefs = scoped;
        }
    }
    let self_name = character
        .as_ref()
        .map(|character| field_string(character, "name"))
        .filter(|name| !name.is_empty())
        .or_else(|| {
            identity
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();

    let scan = inspector_scopes(Some(selected), known_scopes);
    let mut memories = Vec::new();
    for candidate in &scan {
        if let Ok(rows) = store.list(candidate, "memory", 0, 1000, "", "") {
            memories.extend(rows.into_iter().map(|row| with_scope(row, candidate)));
        }
    }
    memories.retain(|memory| {
        field_str(memory, "scope") == selected
            || field_str(memory, "scope") == character_scope
            || is_self_memory(memory, &self_name)
    });

    let personality = json!({
        "mode": prefs.get("mode").cloned().unwrap_or(Value::Null),
        "stable": prefs.get("stable").cloned().unwrap_or_else(|| json!({})),
        "adaptive": prefs.get("adaptive").cloned().unwrap_or_else(|| json!({})),
        "adaptiveMeta": prefs.get("adaptiveMeta").cloned().unwrap_or_else(|| json!({})),
        "mood": prefs.get("mood").cloned().unwrap_or(Value::Null),
        "bond": prefs.get("bond").cloned().unwrap_or(Value::Null),
    });
    json!({
        "ok": true,
        "node": {
            "id": NODE_SELF,
            "kind": "self",
            "label": self_name,
            "subtype": "character",
            "at": character.as_ref().and_then(|character| field_i64(character, "updated")).map(Value::from).unwrap_or(Value::Null),
            "weight": memories.len(),
        },
        "self": {
            "identity": identity,
            "character": character.unwrap_or(Value::Null),
            "personality": personality,
            "memories": memories.iter().map(memory_summary).collect::<Vec<_>>(),
        },
    })
}

fn person_details(
    store: &Store,
    user_id: &str,
    scope: Option<&str>,
    known_scopes: &[String],
) -> Value {
    let Ok(rows) = GraphRows::collect(store, scope, known_scopes) else {
        return unknown_node();
    };
    let only = scope.map(str::to_string);
    let mut person_rows: Vec<&Value> = rows
        .persons
        .iter()
        .filter(|row| field_str(row, "userId") == user_id)
        .filter(|row| only.as_deref().is_none_or(|only| field_str(row, "scope") == only))
        .collect();
    person_rows.sort_by(|left, right| {
        field_i64(right, "lastSeen")
            .unwrap_or(0)
            .cmp(&field_i64(left, "lastSeen").unwrap_or(0))
    });
    let memories: Vec<&Value> = rows
        .memories
        .iter()
        .filter(|memory| user_of_scope(field_str(memory, "scope")) == Some(user_id))
        .filter(|memory| only.as_deref().is_none_or(|only| field_str(memory, "scope") == only))
        .collect();

    let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for memory in &memories {
        let kind = memory.get("kind").and_then(Value::as_str).unwrap_or("fact");
        grouped
            .entry(kind.to_string())
            .or_default()
            .push(memory_summary(memory));
    }
    let first_seen = person_rows
        .iter()
        .filter_map(|row| field_i64(row, "firstSeen"))
        .chain(memories.iter().filter_map(|memory| field_i64(memory, "updated")))
        .min();
    let last_update = person_rows
        .iter()
        .filter_map(|row| field_i64(row, "lastSeen"))
        .chain(memories.iter().filter_map(|memory| field_i64(memory, "updated")))
        .max();
    let name = person_rows
        .iter()
        .map(|row| field_str(row, "name"))
        .find(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("User {user_id}"));
    let seen: i64 = person_rows
        .iter()
        .map(|row| field_i64(row, "seen").unwrap_or(1))
        .sum();
    let mut scopes: Vec<String> = Vec::new();
    for row in &person_rows {
        let candidate = field_string(row, "scope");
        if !candidate.is_empty() && !scopes.contains(&candidate) {
            scopes.push(candidate);
        }
    }
    let grouped: Map<String, Value> = grouped
        .into_iter()
        .map(|(kind, memories)| (kind, Value::Array(memories)))
        .collect();

    json!({
        "ok": true,
        "node": {
            "id": format!("person:{user_id}"),
            "kind": "person",
            "label": name,
            "subtype": "discord-user",
            "at": last_update.map(Value::from).unwrap_or(Value::Null),
            "weight": memories.len(),
        },
        "person": {
            "id": person_rows.first().and_then(|row| row.get("id")).cloned().unwrap_or(Value::Null),
            "userId": user_id,
            "name": name,
            "firstSeen": first_seen.map(Value::from).unwrap_or(Value::Null),
            "lastUpdate": last_update.map(Value::from).unwrap_or(Value::Null),
            "seen": seen,
            "scopes": scopes,
        },
        "memories": grouped,
    })
}

fn memory_details(
    store: &Store,
    item_id: &str,
    scope: Option<&str>,
    known_scopes: &[String],
) -> Value {
    let candidates = inspector_scopes(scope, known_scopes);
    let mut found: Option<(Value, String)> = None;
    for candidate in candidates {
        if let Ok(row) = store.get(&candidate, "memory", item_id) {
            found = Some((row, candidate));
            break;
        }
    }
    let Some((memory, candidate)) = found else {
        return unknown_node();
    };
    let memory = with_scope(memory, &candidate);
    let content = short(field_str(&memory, "content"), 80);
    let kind = memory.get("kind").and_then(Value::as_str).unwrap_or("fact");
    json!({
        "ok": true,
        "node": {
            "id": format!("memory:{item_id}"),
            "kind": "memory",
            "label": if content.is_empty() { "(empty memory)".to_string() } else { content },
            "subtype": kind,
            "at": field_i64(&memory, "updated").map(Value::from).unwrap_or(Value::Null),
            "weight": tags_of(&memory).len(),
        },
        "memory": memory,
    })
}

fn topic_details(
    store: &Store,
    raw_tag: &str,
    scope: Option<&str>,
    known_scopes: &[String],
) -> Value {
    let tag = percent_decode(raw_tag);
    let mut memories = Vec::new();
    for candidate in inspector_scopes(scope, known_scopes) {
        if let Ok(rows) = store.list(&candidate, "memory", 0, 1000, "", "") {
            memories.extend(
                rows.into_iter()
                    .map(|row| with_scope(row, &candidate))
                    .filter(|memory| tags_of(memory).iter().any(|candidate| candidate == &tag)),
            );
        }
    }
    memories.sort_by(|left, right| {
        field_i64(right, "updated")
            .unwrap_or(0)
            .cmp(&field_i64(left, "updated").unwrap_or(0))
    });
    json!({
        "ok": true,
        "node": {
            "id": format!("topic:{tag}"),
            "kind": "topic",
            "label": tag,
            "subtype": "tag",
            "at": memories.first().and_then(|memory| field_i64(memory, "updated")).map(Value::from).unwrap_or(Value::Null),
            "weight": memories.len(),
        },
        "topic": {
            "tag": tag,
            "memories": memories.iter().map(memory_summary).collect::<Vec<_>>(),
        },
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
// ---------------------------------------------------------------------------
// Retrieval pipeline (brain-retrieval.js)
// ---------------------------------------------------------------------------
//
// Mapping from the JavaScript module:
// - `client` is any [`BrainRetriever`]; [`BrainClient`] implements it.
// - `embedding` is an [`EmbeddingProvider`]. `warm()` is synchronous because a
//   Rust future is lazy: the caller owns the runtime and starts the worker.
// - `AbortSignal` becomes a shared [`Cancellation`] flag.
// - `prepareBrainRetrieval(...)` stays a free async function.
// - `createBrainRetrieval(...)` returns a curried function in JavaScript; here
//   the arguments and options are passed to `create_brain_retrieval` directly.
// - `verifiedReply` delegates to [`SavedAnswerReader`] (the ported
//   `saved-clock`/`saved-fact` readers) and keeps the two-question pairing.
// - The fallback search result is returned as [`RetrievalOutcome::Keyword`];
//   the semantic result as [`RetrievalOutcome::Ranked`].

/// Snapshot + scoped search surface used by the retrieval pipeline. Tests can
/// implement it without a live service.
#[async_trait]
pub trait BrainRetriever: Send + Sync {
    async fn snapshot(
        &self,
        scope: &str,
        users: &[String],
        cancel: &Cancellation,
    ) -> Result<Value, BrainError>;

    async fn retrieve(
        &self,
        scope: &str,
        users: &[String],
        query: &str,
        limit: usize,
        cancel: &Cancellation,
    ) -> Result<Value, BrainError>;
}

#[async_trait]
impl BrainRetriever for BrainClient {
    async fn snapshot(
        &self,
        scope: &str,
        users: &[String],
        cancel: &Cancellation,
    ) -> Result<Value, BrainError> {
        BrainClient::snapshot(
            self,
            SnapshotRequest {
                scope: Some(scope),
                users,
                limit: 500,
                cursor: None,
                options: RequestOptions::with_cancel(cancel.clone()),
            },
        )
        .await
    }

    async fn retrieve(
        &self,
        scope: &str,
        users: &[String],
        query: &str,
        limit: usize,
        cancel: &Cancellation,
    ) -> Result<Value, BrainError> {
        BrainClient::retrieve(
            self,
            SearchRequest {
                scope: Some(scope),
                users,
                query,
                limit,
                options: RequestOptions::with_cancel(cancel.clone()),
            },
        )
        .await
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingSelection {
    pub index: usize,
    pub score: f64,
}

/// Embedding worker used for optional semantic ranking. The scoped keyword
/// search remains the fallback whenever this provider is cold or unusable.
#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    fn enabled(&self) -> bool;

    fn ready_for_search(&self) -> bool;

    /// Start the worker without blocking retrieval. JavaScript fired
    /// `void warm()`; Rust callers can spawn here or flip a flag.
    fn warm(&self);

    /// Embed the snapshot labels ahead of time, returning how many were primed.
    async fn prime(
        &self,
        passages: &[String],
        is_current: &(dyn Fn() -> bool + Send + Sync),
    ) -> usize;

    /// Rank `passages`; `None` (or an invalid selection) falls back to search.
    async fn select(
        &self,
        query: &str,
        passages: &[String],
        count: usize,
    ) -> Option<Vec<EmbeddingSelection>>;
}

#[derive(Clone)]
pub struct PrepareRequest<'a> {
    pub scope: String,
    pub users: Vec<String>,
    pub is_current: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    pub cancel: Cancellation,
}

impl<'a> PrepareRequest<'a> {
    pub fn new(scope: impl Into<String>, users: Vec<String>) -> Self {
        Self {
            scope: scope.into(),
            users,
            is_current: None,
            cancel: Cancellation::new(),
        }
    }
}

fn is_current(request: &PrepareRequest<'_>) -> bool {
    request.is_current.map(|check| check()).unwrap_or(true)
}

/// Prewarm the embedding cache for one solo audience. Returns the number of
/// primed passages, or 0 when the guard conditions fail.
pub async fn prepare_brain_retrieval<C, E>(
    client: &C,
    embedding: &E,
    request: PrepareRequest<'_>,
) -> Result<usize, BrainError>
where
    C: BrainRetriever + ?Sized,
    E: EmbeddingProvider + ?Sized,
{
    if !embedding.enabled()
        || request.scope.trim().is_empty()
        || request.users.len() != 1
        || request.cancel.is_cancelled()
        || !is_current(&request)
    {
        return Ok(0);
    }
    let snapshot = client
        .snapshot(&request.scope, &request.users, &request.cancel)
        .await?;
    let nodes: Vec<String> = candidates(&snapshot).into_iter().take(50).collect();
    if nodes.is_empty() || request.cancel.is_cancelled() || !is_current(&request) {
        return Ok(0);
    }
    let current = || is_current(&request);
    Ok(embedding.prime(&nodes, &current).await)
}

#[derive(Debug, Clone, Default)]
pub struct RetrievalArgs<'a> {
    pub scope: &'a str,
    pub users: &'a [String],
    pub query: &'a str,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryHit {
    pub value: String,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RetrievalOutcome {
    /// Semantic selection succeeded; `direct_reply` is set only when every
    /// verification guard in `createBrainRetrieval` held.
    Ranked {
        memories: Vec<MemoryHit>,
        direct_reply: Option<String>,
    },
    /// Scoped FTS fallback, exactly the `client.retrieve` payload.
    Keyword(Value),
}

impl RetrievalOutcome {
    pub fn memories(&self) -> &[MemoryHit] {
        match self {
            Self::Ranked { memories, .. } => memories,
            Self::Keyword(_) => &[],
        }
    }

    pub fn direct_reply(&self) -> Option<&str> {
        match self {
            Self::Ranked { direct_reply, .. } => direct_reply.as_deref(),
            Self::Keyword(_) => None,
        }
    }
}

/// Reader for the ported `readSavedClock`/`readSavedFact` verification.
pub trait SavedAnswerReader: Send + Sync {
    fn read(
        &self,
        question: &str,
        notes: &[String],
        ranked: &[String],
        context: &VerificationContext<'_>,
    ) -> Option<String>;
}

#[derive(Debug, Clone, Copy)]
pub struct VerificationContext<'a> {
    pub saved_clock: bool,
    pub saved_facts: bool,
    pub recent_speech: &'a [String],
}

#[derive(Clone, Default)]
pub struct RetrievalOptions<'a> {
    pub saved_clock: bool,
    pub saved_facts: bool,
    pub recent_speech: &'a [String],
    pub cancel: Cancellation,
    pub reader: Option<&'a dyn SavedAnswerReader>,
}

fn candidates(snapshot: &Value) -> Vec<String> {
    snapshot
        .get("nodes")
        .and_then(Value::as_array)
        .map(|nodes| {
            nodes
                .iter()
                .filter(|node| node.get("kind").and_then(Value::as_str) == Some("memory"))
                .filter(|node| node.get("status").and_then(Value::as_str) == Some("active"))
                .filter_map(|node| node.get("label").and_then(Value::as_str))
                .filter(|label| !label.trim().is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn valid_selection(selected: &[EmbeddingSelection], count: usize, node_count: usize) -> bool {
    if selected.len() != count {
        return false;
    }
    let mut indexes = HashSet::new();
    for row in selected {
        if row.index >= node_count || !row.score.is_finite() || !indexes.insert(row.index) {
            return false;
        }
    }
    indexes.len() == count
}

fn pair_pattern() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)^([^?]+\?)\s+(?:und\s+)?([^?]+\?)$").expect("question pair regex")
    })
}

fn verified_reply(
    query: &str,
    notes: &[String],
    ranked: &[String],
    options: &RetrievalOptions<'_>,
) -> Option<String> {
    let reader = options.reader?;
    let context = VerificationContext {
        saved_clock: options.saved_clock,
        saved_facts: options.saved_facts,
        recent_speech: options.recent_speech,
    };
    let read = |question: &str| reader.read(question, notes, ranked, &context);
    let Some(captures) = pair_pattern().captures(query.trim()) else {
        return read(query);
    };
    let first = read(captures.get(1)?.as_str())?;
    let second = read(captures.get(2)?.as_str())?;
    // One line per complete answer keeps the synthesis boundaries explicit.
    Some(format!("{first}\n{second}"))
}

async fn keyword<C>(client: &C, args: &RetrievalArgs<'_>, cancel: &Cancellation) -> Result<Value, BrainError>
where
    C: BrainRetriever + ?Sized,
{
    client
        .retrieve(
            args.scope,
            args.users,
            args.query,
            args.limit.unwrap_or(10),
            cancel,
        )
        .await
}

/// Run the retrieval path: semantic ranking over active authorized snapshot
/// nodes when the embedding worker is ready and valid, otherwise the scoped
/// keyword search. Cancellation is cooperative between awaits.
pub async fn create_brain_retrieval<C, E>(
    client: &C,
    embedding: &E,
    args: RetrievalArgs<'_>,
    options: RetrievalOptions<'_>,
) -> Result<RetrievalOutcome, BrainError>
where
    C: BrainRetriever + ?Sized,
    E: EmbeddingProvider + ?Sized,
{
    let cancel = &options.cancel;
    if cancel.is_cancelled() {
        return Err(BrainError::aborted(""));
    }
    if embedding.enabled() && !args.users.is_empty() {
        if !embedding.ready_for_search() {
            // Serve the scoped keyword lookup while the embedding worker starts.
            embedding.warm();
            return Ok(RetrievalOutcome::Keyword(
                keyword(client, &args, cancel).await?,
            ));
        }
        let snapshot = match client.snapshot(args.scope, args.users, cancel).await {
            Ok(snapshot) => Some(snapshot),
            Err(_) => {
                // Scoped keyword fallback below, but never swallow cancellation.
                if cancel.is_cancelled() {
                    return Err(BrainError::aborted(""));
                }
                None
            }
        };
        if let Some(snapshot) = snapshot {
            if cancel.is_cancelled() {
                return Err(BrainError::aborted(""));
            }
            let eligible = candidates(&snapshot);
            let nodes: Vec<String> = eligible.iter().take(50).cloned().collect();
            if !nodes.is_empty() {
                let count = args.limit.unwrap_or(nodes.len()).min(nodes.len());
                let selected = embedding.select(args.query, &nodes, count).await;
                if cancel.is_cancelled() {
                    return Err(BrainError::aborted(""));
                }
                if let Some(selected) = selected {
                    if valid_selection(&selected, count, nodes.len()) {
                        let memories: Vec<MemoryHit> = selected
                            .iter()
                            .map(|row| MemoryHit {
                                value: nodes[row.index].clone(),
                                score: row.score,
                            })
                            .collect();
                        let ranked: Vec<String> =
                            memories.iter().map(|memory| memory.value.clone()).collect();
                        let verified = (options.saved_clock || options.saved_facts)
                            && args.users.len() == 1
                            && snapshot.get("has_more") == Some(&Value::Bool(false))
                            && eligible.len() <= 50;
                        let direct_reply = if verified {
                            verified_reply(args.query, &nodes, &ranked, &options)
                        } else {
                            None
                        };
                        return Ok(RetrievalOutcome::Ranked {
                            memories,
                            direct_reply,
                        });
                    }
                }
            }
        }
    }
    if cancel.is_cancelled() {
        return Err(BrainError::aborted(""));
    }
    Ok(RetrievalOutcome::Keyword(
        keyword(client, &args, cancel).await?,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;
    use tempfile::TempDir;

    fn test_client() -> BrainClient {
        BrainClient::new(
            "http://127.0.0.1:1/",
            " secret ",
            Duration::from_millis(10),
        )
        .expect("client")
    }

    #[test]
    fn builds_urls_with_the_audience_convention() {
        let client = test_client();
        assert_eq!(client.url(), "http://127.0.0.1:1");
        assert_eq!(client.token(), "secret");
        let users = vec![" 20 ".to_string(), String::new(), "30".to_string()];
        let mut query = query_pairs(&[("scope", Some("10:20"))]);
        query.extend(audience_pairs(&users));
        query.push(("limit".to_string(), "500".to_string()));
        let url = client.build_url("/snapshot", &query).expect("url");
        assert_eq!(url.path(), "/snapshot");
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("scope".to_string(), "10:20".to_string()),
                ("users".to_string(), "20,30".to_string()),
                ("user".to_string(), "20".to_string()),
                ("user".to_string(), "30".to_string()),
                ("limit".to_string(), "500".to_string()),
            ]
        );
    }

    #[test]
    fn exposes_the_stream_endpoints() {
        let client = test_client();
        assert_eq!(
            client.events_stream_url(12),
            "http://127.0.0.1:1/events/stream?since=12"
        );
        assert_eq!(
            control_events_stream_url("http://127.0.0.1:8765/", 7),
            "http://127.0.0.1:8765/api/brain/events/stream?since=7"
        );
    }

    #[test]
    fn rejects_relative_and_non_http_base_urls() {
        assert!(BrainClient::new("not a url", "", Duration::ZERO).is_err());
        assert!(BrainClient::new("ftp://127.0.0.1", "", Duration::ZERO).is_err());
        let client = BrainClient::new("", "", Duration::ZERO).expect("default");
        assert_eq!(client.url(), DEFAULT_BRAIN_URL);
        assert_eq!(client.timeout(), Duration::from_millis(DEFAULT_BRAIN_TIMEOUT_MS));
    }

    #[test]
    fn validates_person_and_memory_ids() {
        assert!(is_id("20"));
        assert!(is_id("asr:20.1_x-y"));
        assert!(!is_id("bad id"));
        assert!(!is_id(""));
        assert!(!is_id(&"a".repeat(181)));
        assert_eq!(encode_uri_component("asr:20.1_x-y"), "asr%3A20.1_x-y");
    }

    #[test]
    fn keeps_the_js_error_message_semantics() {
        let error = BrainError::bad_argument("A valid person id is required.", "/person");
        assert_eq!(error.code(), "brain_bad_argument");
        assert_eq!(error.endpoint(), "/person");
        assert_eq!(error.message(), "A valid person id is required.");

        let error = BrainError::timeout(40, "/health");
        assert_eq!(error.code(), "brain_timeout");
        assert_eq!(error.message(), "Brain request timed out after 40 ms.");

        let error = BrainError::http(403, "Forbidden", "denied", "/search");
        assert_eq!(
            error.message(),
            "Brain service returned HTTP 403 Forbidden. denied"
        );
        assert_eq!(error.status(), Some(403));

        assert_eq!(
            BrainError::unreachable("http://127.0.0.1:1", "/status").message(),
            "Brain service is not reachable at http://127.0.0.1:1."
        );
        assert_eq!(BrainError::aborted("/events").code(), "brain_aborted");
        assert_eq!(BrainError::bad_json("/health", Some(200)).code(), "brain_bad_json");

        assert_eq!(
            http_detail(r#"{"ok":false,"error":{"code":"x","message":"bad things"}}"#),
            "bad things"
        );
        assert_eq!(http_detail(r#"{"error":"plain"}"#), "plain");
        assert_eq!(http_detail("not json"), "");
    }

    #[test]
    fn voice_prefilter_matches_the_js_cases() {
        for text in [
            "...",
            "Ähm, ja, okay!",
            "mhm",
            "Hello Kiku",
            "Thanks!",
            "How are you?",
            "Kiku, can you hear me now?",
            "Gute Nacht!",
            "Hey Kiku, kannst du mich hören?",
            "Mic check",
            "Test eins zwei drei",
            "Don’t save this, I like jazz.",
            "Bitte nicht merken, mein Projekt heißt Kiku.",
            "My password is fake-test-value",
        ] {
            assert!(skip_call_segment(text), "should skip: {text}");
        }
        for text in [
            "Hi! I use a 5070.",
            "Kannst du dir merken, dass ich Jazz mag?",
            "My name is Jo.",
            "No, my GPU is a 5070.",
            "Nein, eigentlich mag ich Tee.",
            "Me gusta la música.",
        ] {
            assert!(!skip_call_segment(text), "should keep: {text}");
        }
    }

    fn synthetic_rows() -> GraphRows {
        GraphRows {
            memories: vec![
                json!({
                    "id": "m1", "kind": "fact", "content": "Alex likes tea",
                    "about": "Alex", "scope": "10:20",
                    "keywords": ["food", "tea"], "updated": 30, "links": ["m2"],
                }),
                json!({
                    "id": "m2", "kind": "preference", "content": "Alex plays bass",
                    "about": "Alex", "scope": "10:20",
                    "keywords": ["music"], "updated": 20, "links": ["m1"],
                }),
                json!({
                    "id": "m3", "kind": "fact", "content": "Mira likes coffee",
                    "about": "Mira", "scope": "10:21",
                    "keywords": ["food"], "updated": 40,
                }),
            ],
            persons: vec![
                json!({
                    "id": "p1", "userId": "20", "name": "Alex", "scope": "10:20",
                    "lastSeen": 35, "updated": 35, "firstSeen": 10, "seen": 2,
                }),
                json!({
                    "id": "p2", "userId": "21", "name": "Mira", "scope": "10:21",
                    "lastSeen": 41, "updated": 41, "firstSeen": 12, "seen": 1,
                }),
            ],
            scopes: vec!["10:20".to_string(), "10:21".to_string()],
            identity: json!({"name": "Kiku"}),
            character: Some(json!({"id": "c1", "name": "Haru", "updated": 25})),
            head: 7,
        }
    }

    fn node_ids(graph: &Value) -> HashSet<String> {
        graph
            .get("nodes")
            .and_then(Value::as_array)
            .expect("nodes")
            .iter()
            .map(|node| node.get("id").and_then(Value::as_str).unwrap_or("").to_string())
            .collect()
    }

    fn find_edge<'a>(graph: &'a Value, from: &str, to: &str, kind: &str) -> Option<&'a Value> {
        graph
            .get("edges")
            .and_then(Value::as_array)
            .expect("edges")
            .iter()
            .find(|edge| {
                edge.get("from").and_then(Value::as_str) == Some(from)
                    && edge.get("to").and_then(Value::as_str) == Some(to)
                    && edge.get("kind").and_then(Value::as_str) == Some(kind)
            })
    }

    #[test]
    fn projects_real_nodes_and_deduplicated_edges() {
        let rows = synthetic_rows();
        let graph = project_rows(&rows, None);
        assert_eq!(graph["revision"], 7);
        let ids = node_ids(&graph);
        for id in [
            "self", "person:20", "person:21", "memory:m1", "memory:m2", "memory:m3",
            "topic:food", "topic:tea", "topic:music",
        ] {
            assert!(ids.contains(id), "missing node {id}");
        }
        let nodes = graph["nodes"].as_array().expect("nodes");
        assert_eq!(nodes[0]["id"], "self");
        assert_eq!(nodes[0]["label"], "Haru");
        assert_eq!(nodes[0]["kind"], "self");
        assert!(nodes.iter().all(|node| node["weight"].is_i64()));

        assert!(find_edge(&graph, "self", "person:20", "self-person").is_some());
        assert!(find_edge(&graph, "person:20", "memory:m1", "person-memory").is_some());
        assert!(find_edge(&graph, "memory:m1", "topic:food", "memory-topic").is_some());
        let mutual = find_edge(&graph, "memory:m1", "memory:m2", "memory-memory")
            .expect("mutual link");
        assert_eq!(mutual["weight"], 2, "the same pair accumulates its weight");
        assert!(
            find_edge(&graph, "memory:m2", "memory:m1", "memory-memory").is_none(),
            "an undirected pair is stored once"
        );
        assert_eq!(
            graph["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|node| node["id"] == "memory:m1")
                .unwrap()["subtype"],
            "fact"
        );
    }

    #[test]
    fn scoped_projection_never_leaks_another_scope() {
        let graph = project_rows(&synthetic_rows(), Some("10:20"));
        let ids = node_ids(&graph);
        assert!(ids.contains("person:20"));
        assert!(ids.contains("memory:m1"));
        assert!(!ids.contains("person:21"));
        assert!(!ids.contains("memory:m3"));
        assert!(ids.contains("topic:music"));
    }

    fn seeded_store() -> (TempDir, Store) {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::new(dir.path()).expect("store");
        let character = store
            .create(
                "10:20",
                "character",
                &json!({"name": "Haru", "description": "Warm"}),
                &json!({}),
            )
            .expect("character");
        store
            .set_prefs(
                "10:20",
                &json!({"character": character["id"], "stable": {"traits": "Curious"}}),
            )
            .expect("prefs");
        store
            .create(
                "10:20",
                "person",
                &json!({"name": "Alex"}),
                &json!({"userId": "20", "firstSeen": 10, "lastSeen": 35, "seen": 2}),
            )
            .expect("person");
        store
            .create(
                "10:20",
                "memory",
                &json!({
                    "category": "food", "content": "Alex likes tea", "about": "Alex",
                    "kind": "fact", "keywords": ["food", "tea"],
                }),
                &json!({}),
            )
            .expect("memory");
        store
            .create(
                "10:21",
                "memory",
                &json!({
                    "category": "food", "content": "Mira likes coffee", "about": "Mira",
                    "kind": "fact", "keywords": ["food"],
                }),
                &json!({}),
            )
            .expect("memory");
        (dir, store)
    }

    #[test]
    fn store_backed_graph_and_inspectors_use_the_same_shapes() {
        let (_dir, store) = seeded_store();
        let scopes = vec!["10:20".to_string(), "10:21".to_string()];
        let global = project_graph_with_scopes(&store, None, &scopes).expect("graph");
        let ids = node_ids(&global);
        assert!(ids.contains("person:20"));
        assert!(ids.contains("person:21"));
        assert!(ids.contains("topic:food"));
        assert_eq!(global["revision"], store.event_head().unwrap());

        let scoped = project_graph(&store, Some("10:20")).expect("scoped graph");
        assert!(node_ids(&scoped).contains("person:20"));
        assert!(!node_ids(&scoped).contains("person:21"));

        let person = node_details_with_scopes(&store, "person:20", None, &scopes);
        assert_eq!(person["ok"], true);
        assert_eq!(person["person"]["name"], "Alex");
        assert!(person["memories"]["fact"]
            .as_array()
            .unwrap()
            .iter()
            .any(|memory| memory["content"] == "Alex likes tea"));

        let self_node = node_details_with_scopes(&store, "self", Some("10:20"), &scopes);
        assert_eq!(self_node["ok"], true);
        assert_eq!(self_node["self"]["identity"]["name"], "Kiku");
        assert_eq!(self_node["self"]["character"]["name"], "Haru");
        assert_eq!(self_node["self"]["personality"]["stable"]["traits"], "Curious");

        let memory_id = person["memories"]["fact"][0]["id"].as_str().unwrap().to_string();
        let memory = node_details_with_scopes(&store, &format!("memory:{memory_id}"), None, &scopes);
        assert_eq!(memory["ok"], true);
        assert_eq!(memory["memory"]["content"], "Alex likes tea");
        assert_eq!(memory["node"]["subtype"], "fact");

        let topic = node_details_with_scopes(&store, "topic:food", None, &scopes);
        assert_eq!(topic["ok"], true);
        assert_eq!(topic["topic"]["tag"], "food");
        assert!(node_details(&store, "nope", None)["ok"] == false);
    }

    struct FakeClient {
        snapshot: Value,
        fallback: Value,
        snapshot_error: bool,
        snapshot_calls: AtomicUsize,
        fallback_calls: AtomicUsize,
        last_snapshot: Mutex<Option<(String, Vec<String>)>>,
        last_fallback: Mutex<Option<(String, Vec<String>, String, usize)>>,
    }

    impl FakeClient {
        fn new(snapshot: Value, fallback: Value) -> Self {
            Self {
                snapshot,
                fallback,
                snapshot_error: false,
                snapshot_calls: AtomicUsize::new(0),
                fallback_calls: AtomicUsize::new(0),
                last_snapshot: Mutex::new(None),
                last_fallback: Mutex::new(None),
            }
        }
    }

    #[async_trait]
    impl BrainRetriever for FakeClient {
        async fn snapshot(
            &self,
            scope: &str,
            users: &[String],
            _cancel: &Cancellation,
        ) -> Result<Value, BrainError> {
            self.snapshot_calls.fetch_add(1, Ordering::SeqCst);
            *self.last_snapshot.lock().unwrap() =
                Some((scope.to_string(), users.to_vec()));
            if self.snapshot_error {
                return Err(BrainError::unreachable("http://x", "/snapshot"));
            }
            Ok(self.snapshot.clone())
        }

        async fn retrieve(
            &self,
            scope: &str,
            users: &[String],
            query: &str,
            limit: usize,
            _cancel: &Cancellation,
        ) -> Result<Value, BrainError> {
            self.fallback_calls.fetch_add(1, Ordering::SeqCst);
            *self.last_fallback.lock().unwrap() =
                Some((scope.to_string(), users.to_vec(), query.to_string(), limit));
            Ok(self.fallback.clone())
        }
    }

    #[derive(Default)]
    struct FakeEmbedding {
        enabled: bool,
        ready: bool,
        selected: Option<Vec<EmbeddingSelection>>,
        warmed: AtomicUsize,
        primed: AtomicUsize,
        passages: Mutex<Vec<Vec<String>>>,
    }

    #[async_trait]
    impl EmbeddingProvider for FakeEmbedding {
        fn enabled(&self) -> bool {
            self.enabled
        }

        fn ready_for_search(&self) -> bool {
            self.ready
        }

        fn warm(&self) {
            self.warmed.fetch_add(1, Ordering::SeqCst);
        }

        async fn prime(
            &self,
            passages: &[String],
            is_current: &(dyn Fn() -> bool + Send + Sync),
        ) -> usize {
            if !is_current() {
                return 0;
            }
            self.primed.fetch_add(1, Ordering::SeqCst);
            self.passages.lock().unwrap().push(passages.to_vec());
            passages.len()
        }

        async fn select(
            &self,
            _query: &str,
            passages: &[String],
            _count: usize,
        ) -> Option<Vec<EmbeddingSelection>> {
            self.passages.lock().unwrap().push(passages.to_vec());
            self.selected.clone()
        }
    }

    fn retrieval_args<'a>(scope: &'a str, users: &'a [String], query: &'a str) -> RetrievalArgs<'a> {
        RetrievalArgs {
            scope,
            users,
            query,
            limit: None,
        }
    }

    #[tokio::test]
    async fn semantic_ranking_uses_only_active_memory_nodes() {
        let client = FakeClient::new(
            json!({"nodes": [
                {"kind": "memory", "status": "active", "label": "coffee"},
                {"kind": "memory", "status": "review", "label": "private review"},
                {"kind": "memory", "status": "active", "label": "tea"},
            ]}),
            json!({"memories": []}),
        );
        let embedding = FakeEmbedding {
            enabled: true,
            ready: true,
            selected: Some(vec![EmbeddingSelection { index: 1, score: 0.9 }]),
            ..Default::default()
        };
        let users = vec!["20".to_string(), "30".to_string()];
        let mut args = retrieval_args("10:20", &users, "tea");
        args.limit = Some(1);
        let outcome = create_brain_retrieval(&client, &embedding, args, RetrievalOptions::default())
            .await
            .expect("retrieval");
        assert_eq!(
            outcome,
            RetrievalOutcome::Ranked {
                memories: vec![MemoryHit {
                    value: "tea".to_string(),
                    score: 0.9,
                }],
                direct_reply: None,
            }
        );
        assert_eq!(*client.last_snapshot.lock().unwrap(), Some(("10:20".to_string(), users)));
        assert_eq!(
            *embedding.passages.lock().unwrap(),
            vec![vec!["coffee".to_string(), "tea".to_string()]]
        );
        assert_eq!(client.fallback_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn invalid_selection_and_errors_fall_back_to_scoped_search() {
        let users = vec!["20".to_string(), "30".to_string()];
        let client = FakeClient::new(
            json!({"nodes": [
                {"kind": "memory", "status": "active", "label": "coffee"},
                {"kind": "memory", "status": "active", "label": "tea"},
            ]}),
            json!({"memories": [{"value": "tea"}]}),
        );
        let embedding = FakeEmbedding {
            enabled: true,
            ready: true,
            selected: Some(vec![
                EmbeddingSelection { index: 2, score: 1.0 },
                EmbeddingSelection { index: 1, score: 0.9 },
            ]),
            ..Default::default()
        };
        let mut args = retrieval_args("10:20", &users, "tea");
        args.limit = Some(2);
        let outcome = create_brain_retrieval(&client, &embedding, args, RetrievalOptions::default())
            .await
            .expect("retrieval");
        assert!(matches!(outcome, RetrievalOutcome::Keyword(_)));
        assert_eq!(client.fallback_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            *client.last_fallback.lock().unwrap(),
            Some((
                "10:20".to_string(),
                users,
                "tea".to_string(),
                2
            ))
        );

        let mut offline = FakeClient::new(json!({"nodes": []}), json!({"memories": []}));
        offline.snapshot_error = true;
        let users = vec!["1".to_string()];
        let embedding = FakeEmbedding {
            enabled: true,
            ready: true,
            selected: Some(Vec::new()),
            ..Default::default()
        };
        let outcome = create_brain_retrieval(
            &offline,
            &embedding,
            retrieval_args("a", &users, "x"),
            RetrievalOptions::default(),
        )
        .await
        .expect("fallback");
        assert!(matches!(outcome, RetrievalOutcome::Keyword(_)));
        assert_eq!(offline.fallback_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cold_embeddings_use_search_and_warm_without_blocking() {
        let users = vec!["20".to_string()];
        let client = FakeClient::new(
            json!({"nodes": []}),
            json!({"memories": [{"value": "Violet bicycle"}]}),
        );
        let embedding = FakeEmbedding {
            enabled: true,
            ready: false,
            ..Default::default()
        };
        let mut args = retrieval_args("10:20", &users, "bicycle");
        args.limit = Some(6);
        let outcome = create_brain_retrieval(&client, &embedding, args, RetrievalOptions::default())
            .await
            .expect("retrieval");
        assert!(matches!(outcome, RetrievalOutcome::Keyword(_)));
        assert_eq!(embedding.warmed.load(Ordering::SeqCst), 1);
        assert_eq!(client.snapshot_calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            *client.last_fallback.lock().unwrap(),
            Some(("10:20".to_string(), users, "bicycle".to_string(), 6))
        );
    }

    #[tokio::test]
    async fn prewarming_requires_one_current_solo_audience() {
        let users = vec!["20".to_string()];
        let client = FakeClient::new(
            json!({"nodes": [
                {"kind": "memory", "status": "review", "label": "not approved"},
                {"kind": "memory", "status": "active", "label": "new preference"},
            ]}),
            json!({"memories": []}),
        );
        let embedding = FakeEmbedding {
            enabled: true,
            ready: true,
            ..Default::default()
        };
        let both = vec!["20".to_string(), "30".to_string()];
        assert_eq!(
            prepare_brain_retrieval(
                &client,
                &embedding,
                PrepareRequest::new("10:20", both)
            )
            .await
            .unwrap(),
            0
        );
        let current = || true;
        let mut request = PrepareRequest::new("10:20", users.clone());
        request.is_current = Some(&current);
        assert_eq!(
            prepare_brain_retrieval(&client, &embedding, request)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            *embedding.passages.lock().unwrap(),
            vec![vec!["new preference".to_string()]]
        );

        let stale = || false;
        let mut request = PrepareRequest::new("10:20", users);
        request.is_current = Some(&stale);
        assert_eq!(
            prepare_brain_retrieval(&client, &embedding, request)
                .await
                .unwrap(),
            0
        );
    }

    struct PrefixReader;

    impl SavedAnswerReader for PrefixReader {
        fn read(
            &self,
            question: &str,
            _notes: &[String],
            _ranked: &[String],
            _context: &VerificationContext<'_>,
        ) -> Option<String> {
            if question.starts_with("Welche Farbe") {
                Some("Violett.".to_string())
            } else if question.starts_with("wie heißt") || question.starts_with("Wie heißt") {
                Some("Milo.".to_string())
            } else {
                None
            }
        }
    }

    #[tokio::test]
    async fn direct_replies_need_single_audience_complete_snapshot_and_two_answers() {
        let users = vec!["20".to_string()];
        let client = FakeClient::new(
            json!({"has_more": false, "nodes": [
                {"kind": "memory", "status": "active", "label": "Mein Fahrrad ist violett."},
                {"kind": "memory", "status": "active", "label": "Mein Hund heißt Milo."},
            ]}),
            json!({"memories": []}),
        );
        let embedding = FakeEmbedding {
            enabled: true,
            ready: true,
            selected: Some(vec![
                EmbeddingSelection { index: 0, score: 0.9 },
                EmbeddingSelection { index: 1, score: 0.9 },
            ]),
            ..Default::default()
        };
        let mut args = retrieval_args(
            "10:20",
            &users,
            "Welche Farbe hat mein Fahrrad? Und wie heißt mein Hund?",
        );
        args.limit = Some(2);
        let reader = PrefixReader;
        let outcome = create_brain_retrieval(
            &client,
            &embedding,
            args,
            RetrievalOptions {
                saved_facts: true,
                reader: Some(&reader),
                ..Default::default()
            },
        )
        .await
        .expect("retrieval");
        assert_eq!(outcome.direct_reply(), Some("Violett.\nMilo."));
        assert_eq!(outcome.memories().len(), 2);

        // Without a reader, no verified reply is invented.
        let outcome = create_brain_retrieval(
            &client,
            &embedding,
            retrieval_args("10:20", &users, "Welche Farbe hat mein Fahrrad?"),
            RetrievalOptions {
                saved_facts: true,
                ..Default::default()
            },
        )
        .await
        .expect("retrieval");
        assert_eq!(outcome.direct_reply(), None);
    }

    #[tokio::test]
    async fn cancellation_never_starts_a_keyword_lookup() {
        let users = vec!["20".to_string()];
        let client = FakeClient::new(json!({"nodes": []}), json!({"memories": []}));
        let embedding = FakeEmbedding {
            enabled: true,
            ready: true,
            ..Default::default()
        };
        let cancel = Cancellation::new();
        cancel.cancel();
        let error = create_brain_retrieval(
            &client,
            &embedding,
            retrieval_args("10:20", &users, "tea"),
            RetrievalOptions {
                cancel,
                ..Default::default()
            },
        )
        .await
        .expect_err("cancelled");
        assert_eq!(error.code(), "brain_aborted");
        assert_eq!(client.fallback_calls.load(Ordering::SeqCst), 0);
        assert_eq!(client.snapshot_calls.load(Ordering::SeqCst), 0);
    }
}