//! Conversation provider routing and conversation-edition metadata.
//!
//! Ported from `src/conversation-api.js`, `src/models/compact.json` and
//! `src/models/conversation-ratings.json`. The JavaScript module owns the
//! Studio data file; this port keeps the same provider/model validation,
//! request shape and stream framing while exposing it to the Rust runtime.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::model_catalog::{ModelEntry, ModelFile, Support, SupportStatus, TextResources, TEXT_MODELS};
use crate::spoken::{SpokenReply, spoken_reply};

/// Artificial roster entry that represents the selected hosted conversation.
pub const API_DIALOG: &str = "conversation-api";

pub const OPENROUTER_KEY_HINT: &str = "Add an OpenRouter key in Settings → API keys.";
pub const FETCH_HINT: &str = "Fetch the models again and select a model from the list.";
pub const LOCKED_HINT: &str =
    "An environment override controls conversation. Remove the override and restart first.";
pub const SWITCH_FAILURE: &str =
    "Could not switch conversation. Check the running models and Studio data folder.";

/// One hosted conversation provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    NineRouter,
    OpenRouter,
}

impl Provider {
    pub const ALL: [Self; 2] = [Self::NineRouter, Self::OpenRouter];

    /// Identifier stored in the selection file and sent by the UI.
    pub fn id(self) -> &'static str {
        match self {
            Self::NineRouter => "9router",
            Self::OpenRouter => "openrouter",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NineRouter => "9Router",
            Self::OpenRouter => "OpenRouter",
        }
    }

    pub fn base(self) -> &'static str {
        match self {
            Self::NineRouter => "http://127.0.0.1:20128/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
        }
    }

    /// Exact identifier match, like `Object.hasOwn(providers, ...)`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "9router" => Some(Self::NineRouter),
            "openrouter" => Some(Self::OpenRouter),
            _ => None,
        }
    }

    pub fn models_url(self) -> String {
        format!("{}/models", self.base())
    }

    pub fn chat_url(self) -> String {
        format!("{}/chat/completions", self.base())
    }
}

impl Serialize for Provider {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.id())
    }
}

impl<'de> Deserialize<'de> for Provider {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value)
            .ok_or_else(|| serde::de::Error::custom("unknown conversation provider"))
    }
}

/// A persisted provider/model choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveRoute {
    pub provider: Provider,
    pub model: String,
}

/// Result of `view()`: the active choice and the environment lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConversationView {
    pub active: Option<ActiveRoute>,
    pub locked: bool,
}

/// The credentials-free transport route for dialogue requests.
#[derive(Clone, PartialEq, Eq)]
pub struct Route {
    pub url: String,
    pub model: String,
    pub api_key: String,
    pub deep_seek_free: bool,
}

impl fmt::Debug for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Route")
            .field("url", &self.url)
            .field("model", &self.model)
            .field("api_key", &if self.api_key.is_empty() { "<unset>" } else { "<redacted>" })
            .field("deep_seek_free", &self.deep_seek_free)
            .finish()
    }
}

/// Error returned by `route()` when the selected provider is not usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationError(String);

impl ConversationError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ConversationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConversationError {}

/// One `GET /models` response. The body is parsed only after the status check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

#[async_trait]
pub trait CatalogTransport: Send + Sync {
    async fn get(
        &self,
        url: &str,
        authorization: Option<&str>,
    ) -> Result<CatalogResponse, ()>;
}

/// The production transport. Redirects are refused so a gateway key cannot be
/// replayed to another host, and the request has the same 12 s limit as JS.
pub struct ReqwestCatalogTransport {
    client: reqwest::Client,
}

impl ReqwestCatalogTransport {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("catalog http client"),
        }
    }
}

impl Default for ReqwestCatalogTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl CatalogTransport for ReqwestCatalogTransport {
    async fn get(
        &self,
        url: &str,
        authorization: Option<&str>,
    ) -> Result<CatalogResponse, ()> {
        let mut request = self.client.get(url).timeout(Duration::from_secs(12));
        if let Some(key) = authorization.filter(|key| !key.is_empty()) {
            request = request.bearer_auth(key);
        }
        let response = request.send().await.map_err(|_| ())?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(|_| ())?.to_vec();
        Ok(CatalogResponse { status, body })
    }
}

/// Constructor options. Keys are never included in `Debug` output.
#[derive(Clone)]
pub struct ConversationApiOptions {
    pub data_dir: PathBuf,
    pub router_key: String,
    pub open_router_key: String,
    pub locked: bool,
}

impl ConversationApiOptions {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            router_key: String::new(),
            open_router_key: String::new(),
            locked: false,
        }
    }
}

impl fmt::Debug for ConversationApiOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConversationApiOptions")
            .field("data_dir", &self.data_dir)
            .field("router_key", &if self.router_key.is_empty() { "<unset>" } else { "<set>" })
            .field("open_router_key", &if self.open_router_key.is_empty() { "<unset>" } else { "<set>" })
            .field("locked", &self.locked)
            .finish()
    }
}

#[derive(Clone, Default)]
struct Keys {
    nine_router: String,
    open_router: String,
}

/// Successful/failed catalog reply, shaped for the Studio UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CatalogReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub active: Option<ActiveRoute>,
    pub locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
}

impl CatalogReply {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(message.into()),
            active: None,
            locked: false,
            models: None,
        }
    }

    fn success(view: ConversationView, models: Vec<String>) -> Self {
        Self {
            ok: true,
            error: None,
            active: view.active,
            locked: view.locked,
            models: Some(models),
        }
    }
}

/// A provider/model selection request from the Studio UI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectRequest {
    pub action: String,
    pub provider: String,
    pub model: String,
}

impl SelectRequest {
    pub fn local() -> Self {
        Self { action: "local".to_string(), ..Self::default() }
    }

    pub fn api(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            action: "use".to_string(),
            provider: provider.into(),
            model: model.into(),
        }
    }

    pub fn from_value(value: &Value) -> Self {
        Self {
            action: value.get("action").and_then(Value::as_str).unwrap_or_default().to_string(),
            provider: value.get("provider").and_then(Value::as_str).unwrap_or_default().to_string(),
            model: value.get("model").and_then(Value::as_str).unwrap_or_default().to_string(),
        }
    }
}

/// Reply after changing the selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SelectReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub active: Option<ActiveRoute>,
    pub locked: bool,
}

impl SelectReply {
    fn failed(message: impl Into<String>) -> Self {
        Self { ok: false, error: Some(message.into()), active: None, locked: false }
    }

    fn success(view: ConversationView) -> Self {
        Self { ok: true, error: None, active: view.active, locked: view.locked }
    }
}

/// The running models the API selection has to release.
#[async_trait]
pub trait ConversationWorkers: Send + Sync {
    async fn unload_dialog(&self) -> Result<(), String>;
    async fn release_lab_dialog(&self) -> Result<(), String>;
    fn set_external_dialog(&self, external: bool);
}

/// A no-op worker set for callers that have no local models loaded.
pub struct NoopWorkers;

#[async_trait]
impl ConversationWorkers for NoopWorkers {
    async fn unload_dialog(&self) -> Result<(), String> {
        Ok(())
    }

    async fn release_lab_dialog(&self) -> Result<(), String> {
        Ok(())
    }

    fn set_external_dialog(&self, _external: bool) {}
}
/// Hosted conversation selection with the Studio data file, provider keys and
/// fetched catalogs. Keys stay private and are never serialized or logged.
pub struct ConversationApi {
    file: PathBuf,
    data_dir: PathBuf,
    keys: Keys,
    catalogs: HashMap<Provider, HashSet<String>>,
    transport: Arc<dyn CatalogTransport>,
    locked: bool,
    active: Option<ActiveRoute>,
}

impl fmt::Debug for ConversationApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConversationApi")
            .field("file", &self.file)
            .field("locked", &self.locked)
            .field("active", &self.active)
            .field("nine_router_key", &if self.keys.nine_router.is_empty() { "<unset>" } else { "<set>" })
            .field("open_router_key", &if self.keys.open_router.is_empty() { "<unset>" } else { "<set>" })
            .field("catalogs", &self.catalogs.keys().map(|provider| provider.id()).collect::<Vec<_>>())
            .finish()
    }
}

impl ConversationApi {
    /// Load `dataDir/conversation-api.json`, ignoring a missing or malformed file.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self::with_options(ConversationApiOptions::new(data_dir))
    }

    pub fn with_options(options: ConversationApiOptions) -> Self {
        let file = options.data_dir.join("conversation-api.json");
        let active = if options.locked {
            None
        } else {
            fs::read_to_string(&file)
                .ok()
                .and_then(|body| serde_json::from_str::<Value>(&body).ok())
                .and_then(|row| {
                    let provider =
                        row.get("provider").and_then(Value::as_str).and_then(Provider::parse)?;
                    let model = row.get("model").and_then(Value::as_str)?;
                    valid_model_id(model).then(|| ActiveRoute {
                        provider,
                        model: model.to_string(),
                    })
                })
        };
        Self {
            file,
            data_dir: options.data_dir,
            keys: Keys {
                nine_router: options.router_key,
                open_router: options.open_router_key,
            },
            catalogs: HashMap::new(),
            transport: Arc::new(ReqwestCatalogTransport::new()),
            locked: options.locked,
            active,
        }
    }

    pub fn with_transport(mut self, transport: Arc<dyn CatalogTransport>) -> Self {
        self.transport = transport;
        self
    }

    pub fn set_transport(&mut self, transport: Arc<dyn CatalogTransport>) {
        self.transport = transport;
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    pub fn active(&self) -> Option<&ActiveRoute> {
        self.active.as_ref()
    }

    pub fn view(&self) -> ConversationView {
        ConversationView { active: self.active.clone(), locked: self.locked }
    }

    /// Replace a provider key from Settings. Only OpenRouter is mutable here;
    /// the 9Router gateway key comes from the environment.
    pub fn replace_api_key(&mut self, id: &str, value: &str) {
        if id == "api-openrouter" {
            self.keys.open_router = value.to_string();
            self.catalogs.remove(&Provider::OpenRouter);
        }
    }

    fn key(&self, provider: Provider) -> &str {
        match provider {
            Provider::NineRouter => &self.keys.nine_router,
            Provider::OpenRouter => &self.keys.open_router,
        }
    }

    /// Redact configured credentials and bearer tokens from a diagnostic string.
    pub fn redact(&self, message: &str) -> String {
        redact_secrets(message, &[&self.keys.nine_router, &self.keys.open_router])
    }

    /// Resolve the dialogue endpoint for the current selection.
    ///
    /// `Ok(None)` means local models are selected. An OpenRouter selection
    /// without a key is an error with the same wording as the Studio UI.
    pub fn route(&self) -> Result<Option<Route>, ConversationError> {
        let Some(active) = &self.active else {
            return Ok(None);
        };
        let api_key = self.key(active.provider);
        if active.provider == Provider::OpenRouter && api_key.is_empty() {
            return Err(ConversationError::new(OPENROUTER_KEY_HINT));
        }
        Ok(Some(Route {
            url: active.provider.chat_url(),
            model: active.model.clone(),
            api_key: api_key.to_string(),
            deep_seek_free: active.provider == Provider::NineRouter
                && deepseek_free_model(&active.model),
        }))
    }

    /// Fetch and filter the text-only model list for one provider.
    pub async fn catalog(&mut self, provider: &str) -> CatalogReply {
        let Some(provider) = Provider::parse(provider) else {
            return CatalogReply::failed("Choose a conversation provider.");
        };
        self.catalogs.remove(&provider);
        let key = self.key(provider);
        let authorization = (!key.is_empty()).then_some(key);
        let Ok(response) = self.transport.get(&provider.models_url(), authorization).await else {
            return CatalogReply::failed(self.catalog_connection_error(provider));
        };
        if matches!(response.status, 401 | 403) {
            return CatalogReply::failed(match provider {
                Provider::NineRouter => {
                    "9Router requires a gateway key. Set KIKU_9ROUTER_API_KEY and restart Studio."
                }
                Provider::OpenRouter => OPENROUTER_KEY_HINT,
            });
        }
        if !(200..300).contains(&response.status) {
            return CatalogReply::failed(format!(
                "{} returned HTTP {}. Retry Fetch models.",
                provider.label(),
                response.status
            ));
        }
        let Ok(value) = serde_json::from_slice::<Value>(&response.body) else {
            return CatalogReply::failed(self.catalog_connection_error(provider));
        };
        let ids = catalog_model_ids(&value, &self.keys);
        if ids.is_empty() {
            return CatalogReply::failed(
                "No conversation models reported. Connect a provider and fetch again.",
            );
        }
        self.catalogs.insert(provider, ids.iter().cloned().collect());
        CatalogReply::success(self.view(), ids)
    }

    fn catalog_connection_error(&self, provider: Provider) -> &'static str {
        match provider {
            Provider::NineRouter => {
                "Start 9Router on localhost:20128 and connect TokenRouter, then fetch again."
            }
            Provider::OpenRouter => {
                "Could not fetch OpenRouter models. Check the connection and retry."
            }
        }
    }

    /// Persist a new selection. Local selection is `SelectRequest::local()`.
    pub async fn select(
        &mut self,
        request: &SelectRequest,
        workers: &dyn ConversationWorkers,
    ) -> SelectReply {
        if self.locked {
            return SelectReply::failed(LOCKED_HINT);
        }
        let local = request.action == "local";
        let provider = Provider::parse(&request.provider);
        if !local {
            let Some(provider) = provider else {
                return SelectReply::failed(FETCH_HINT);
            };
            if request.action != "use"
                || !self
                    .catalogs
                    .get(&provider)
                    .is_some_and(|models| models.contains(&request.model))
            {
                return SelectReply::failed(FETCH_HINT);
            }
            if provider == Provider::OpenRouter && self.keys.open_router.is_empty() {
                return SelectReply::failed(OPENROUTER_KEY_HINT);
            }
        }
        let next = if local {
            None
        } else {
            Some(ActiveRoute {
                provider: provider.expect("validated provider"),
                model: request.model.clone(),
            })
        };
        let outcome: Result<(), String> = async {
            fs::create_dir_all(&self.data_dir).map_err(|error| error.to_string())?;
            if next.is_some() {
                workers.unload_dialog().await?;
                workers.release_lab_dialog().await?;
            }
            self.save_active(next.as_ref()).map_err(|error| error.to_string())
        }
        .await;
        if outcome.is_err() {
            return SelectReply::failed(SWITCH_FAILURE);
        }
        self.active = next;
        workers.set_external_dialog(self.active.is_some());
        SelectReply::success(self.view())
    }

    fn save_active(&self, active: Option<&ActiveRoute>) -> std::io::Result<()> {
        fs::create_dir_all(&self.data_dir)?;
        let body = match active {
            Some(active) => serde_json::to_vec(active).expect("active route serializes"),
            None => b"{}".to_vec(),
        };
        let temporary = PathBuf::from(format!("{}.tmp", self.file.display()));
        {
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            file.write_all(&body)?;
            file.flush()?;
        }
        #[cfg(windows)]
        {
            match fs::remove_file(&self.file) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        fs::rename(temporary, &self.file)
    }

    /// Add the hosted selection to a Studio model roster. Every local dialog
    /// row is deactivated while the API row remains the sole active one.
    pub fn roster(&self, mut roster: Value) -> Value {
        let Some(active) = &self.active else {
            return roster;
        };
        let issue = if active.provider == Provider::OpenRouter && self.keys.open_router.is_empty() {
            OPENROUTER_KEY_HINT
        } else {
            ""
        };
        let name = format!("{} · {}", active.provider.label(), active.model);
        let Some(models) = roster.get_mut("models").and_then(Value::as_array_mut) else {
            return roster;
        };
        for model in models.iter_mut() {
            if model.get("role").and_then(Value::as_str) == Some("dialog") {
                model["active"] = Value::Bool(false);
            }
        }
        models.push(json!({
            "id": API_DIALOG,
            "label": name,
            "short": name,
            "role": "dialog",
            "component": true,
            "backend": "API",
            "deviceLabel": "API",
            "pipelines": ["cascade"],
            "active": true,
            "installed": true,
            "loaded": false,
            "manualSelection": true,
            "configurationIssue": issue,
            "runtimeReady": issue.is_empty(),
            "vramEstimateMb": 0,
            "languages": [],
            "support": {
                "status": "supported",
                "reason": "Uses the selected conversation provider.",
            },
        }));
        roster
    }
}

fn bearer_pattern() -> &'static Regex {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(bearer\s+)[^\s,;]+").expect("bearer regex")
    });
    &PATTERN
}

/// Remove provider keys and bearer credentials from diagnostics.
pub fn redact_secrets(message: &str, secrets: &[&str]) -> String {
    let mut output = message.to_string();
    for secret in secrets {
        if !secret.is_empty() {
            output = output.replace(secret, "[redacted]");
        }
    }
    bearer_pattern().replace_all(&output, "${1}[redacted]").into_owned()
}

fn valid_model_pattern() -> &'static Regex {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^[a-z0-9_~][a-z0-9_~./:+@-]{0,199}$").expect("model id regex")
    });
    &PATTERN
}

/// Accept the same provider model identifiers as the JavaScript module.
pub fn valid_model_id(id: &str) -> bool {
    valid_model_pattern().is_match(id)
}

fn deepseek_free_pattern() -> &'static Regex {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^tokenrouter/.*deepseek.*[-:]free$").expect("deepseek regex")
    });
    &PATTERN
}

fn free_pattern() -> &'static Regex {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)[-:]free$").expect("free regex"));
    &PATTERN
}

/// TokenRouter DeepSeek Free gets its own hidden-reasoning request shape.
pub fn deepseek_free_model(id: &str) -> bool {
    deepseek_free_pattern().is_match(id)
}

/// Rank free routes first, TokenRouter DeepSeek Free above other free models.
pub fn model_rank(id: &str) -> u8 {
    if deepseek_free_model(id) {
        0
    } else if free_pattern().is_match(id) {
        1
    } else {
        2
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn excluded_model_type(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|kind| {
        matches!(
            kind,
            "embedding" | "tts" | "image" | "audio" | "speech" | "rerank" | "video"
        )
    })
}

fn catalog_model_ids(value: &Value, keys: &Keys) -> Vec<String> {
    let Some(data) = value.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for model in data {
        let Some(id) = model.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !valid_model_id(id)
            || (!keys.nine_router.is_empty() && id == keys.nine_router)
            || (!keys.open_router.is_empty() && id == keys.open_router)
        {
            continue;
        }
        if let Some(modalities) = model
            .get("architecture")
            .and_then(|architecture| architecture.get("output_modalities"))
            .and_then(Value::as_array)
            && !modalities.iter().any(|value| value.as_str() == Some("text"))
        {
            continue;
        }
        let capabilities = model.get("capabilities").unwrap_or(&Value::Null);
        if ["imageOutput", "audioOutput", "videoOutput"]
            .iter()
            .any(|name| capabilities.get(*name).is_some_and(truthy))
        {
            continue;
        }
        if excluded_model_type(model.get("type")) {
            continue;
        }
        if seen.insert(id.to_string()) {
            ids.push(id.to_string());
        }
    }
    ids.sort_by(|left, right| {
        model_rank(left).cmp(&model_rank(right)).then_with(|| left.cmp(right))
    });
    ids
}
// ------------------------- conversation reviews ---------------------------

fn hex_digest(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// One editorial review of an exact GGUF download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationReview {
    pub id: String,
    pub label: String,
    pub sha256: String,
    /// Twelve scores, three each for speakers, corrections, facts and dialogue.
    pub scores: Vec<u8>,
    pub note: String,
}

impl ConversationReview {
    pub fn validate(&self) -> Result<(), String> {
        if !hex_digest(&self.sha256, 64) {
            return Err(format!("{} has an invalid SHA-256 digest.", self.id));
        }
        if self.scores.len() != 12 {
            return Err(format!("{} does not score twelve turns.", self.id));
        }
        if self.scores.iter().any(|score| *score > 3) {
            return Err(format!("{} has a score outside 0–3.", self.id));
        }
        if self.note.trim().is_empty() {
            return Err(format!("{} has no review note.", self.id));
        }
        Ok(())
    }

    pub fn score_total(&self) -> u16 {
        self.scores.iter().map(|score| u16::from(*score)).sum()
    }

    /// Overall score out of 100, rounded the same way as the Studio card.
    pub fn overall(&self) -> u16 {
        (self.score_total() * 100 + 18) / 36
    }

    /// Four three-turn skill totals: speakers, corrections, facts, dialogue.
    pub fn skills(&self) -> [u8; 4] {
        let mut skills = [0; 4];
        for (index, score) in self.scores.iter().enumerate() {
            skills[(index / 3).min(3)] += *score;
        }
        skills
    }
}

/// The pinned review suite in `src/models/conversation-ratings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationRatings {
    pub version: u32,
    pub suite: String,
    pub language: String,
    pub runtime: String,
    pub seed: u64,
    pub temperature: f64,
    pub max_tokens: u32,
    pub ratings: Vec<ConversationReview>,
}

impl ConversationRatings {
    const EMBEDDED: &'static str =
        include_str!("../../src/models/conversation-ratings.json");

    /// The review suite compiled into the binary.
    pub fn embedded() -> &'static Self {
        static RATINGS: LazyLock<ConversationRatings> = LazyLock::new(|| {
            serde_json::from_str(ConversationRatings::EMBEDDED).expect("conversation ratings JSON")
        });
        &RATINGS
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let body = fs::read_to_string(path).map_err(|error| error.to_string())?;
        Self::from_json(&body)
    }

    pub fn from_json(body: &str) -> Result<Self, String> {
        serde_json::from_str(body).map_err(|error| error.to_string())
    }

    /// Only an exact model ID and file digest may inherit a review.
    pub fn review(&self, id: &str, sha256: &str) -> Option<&ConversationReview> {
        self.ratings
            .iter()
            .find(|review| review.id == id && review.sha256 == sha256)
    }

    pub fn review_for_model(&self, model: &ModelEntry) -> Option<&ConversationReview> {
        let file = model.files.first()?;
        self.review(&model.id, &file.sha256)
    }

    /// Internal consistency: unique IDs, twelve integer scores and exact digests.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("Unsupported conversation review version.".to_string());
        }
        if !hex_digest(&self.suite, 64) {
            return Err("Conversation suite digest is invalid.".to_string());
        }
        let mut ids = HashSet::new();
        for review in &self.ratings {
            if !ids.insert(review.id.as_str()) {
                return Err(format!("Duplicate conversation review {}.", review.id));
            }
            review.validate()?;
        }
        Ok(())
    }
}

// -------------------------- compact editions ------------------------------

fn default_manual_selection() -> bool {
    true
}

/// One publisher variant from `src/models/compact.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactVariant {
    /// Present only for the original Ministral Q8 selection path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub edition: String,
    pub quantization: String,
    pub repo: String,
    pub revision: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_estimate_mb: Option<u64>,
    #[serde(default = "default_manual_selection")]
    pub manual_selection: bool,
}

/// One compact dialogue family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactFamily {
    pub family: String,
    pub title: String,
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experts: Option<String>,
    pub variants: Vec<CompactVariant>,
}

/// The complete compact edition file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CompactCatalog(pub Vec<CompactFamily>);

impl std::ops::Deref for CompactCatalog {
    type Target = [CompactFamily];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl CompactCatalog {
    const EMBEDDED: &'static str = include_str!("../../src/models/compact.json");

    pub fn embedded() -> &'static Self {
        static CATALOG: LazyLock<CompactCatalog> = LazyLock::new(|| {
            serde_json::from_str(CompactCatalog::EMBEDDED).expect("compact model JSON")
        });
        &CATALOG
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let body = fs::read_to_string(path).map_err(|error| error.to_string())?;
        serde_json::from_str(&body).map_err(|error| error.to_string())
    }

    /// Model ID for a variant: an explicit legacy ID wins, otherwise
    /// `family-edition` in lower case.
    pub fn model_id(family: &str, variant: &CompactVariant) -> String {
        variant
            .id
            .clone()
            .unwrap_or_else(|| format!("{family}-{}", variant.edition.to_lowercase()))
    }

    pub fn find_variant(&self, id: &str) -> Option<(&CompactFamily, &CompactVariant)> {
        self.iter().find_map(|family| {
            family
                .variants
                .iter()
                .find(|variant| Self::model_id(&family.family, variant) == id)
                .map(|variant| (family, variant))
        })
    }

    /// Build catalog entries with the same directories, labels, digests and
    /// offload planning values as `text-catalog.js`.
    pub fn models(&self) -> Vec<ModelEntry> {
        self.iter()
            .flat_map(|family| {
                family
                    .variants
                    .iter()
                    .map(move |variant| compact_model(family, variant))
            })
            .collect()
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        for family in self.iter() {
            for variant in &family.variants {
                let id = Self::model_id(&family.family, variant);
                if !valid_model_id(&id) {
                    return Err(format!("Invalid compact model ID {id}."));
                }
                if !ids.insert(id.clone()) {
                    return Err(format!("Duplicate compact model {id}."));
                }
                if !hex_digest(&variant.revision, 40) {
                    return Err(format!("{id} has an invalid revision."));
                }
                if !hex_digest(&variant.sha256, 64) {
                    return Err(format!("{id} has an invalid SHA-256 digest."));
                }
                if variant.size == 0 || variant.name.trim().is_empty() {
                    return Err(format!("{id} has no download file."));
                }
            }
        }
        Ok(())
    }
}

fn compact_model(family: &CompactFamily, variant: &CompactVariant) -> ModelEntry {
    let id = CompactCatalog::model_id(&family.family, variant);
    let label = format!("{} · {} · {}", family.title, variant.edition, variant.quantization);
    let full_gpu_mib = variant.vram_estimate_mb.unwrap_or_else(|| {
        variant.size.div_ceil(256 * 1024 * 1024) * 256 + 2048
    });
    let auto_cpu = variant.size > 12 * 1024 * 1024 * 1024;
    let mut model = ModelEntry::new(&id, &label, &label);
    model.role = Some("dialog".to_string());
    model.component = true;
    model.backend = Some("llama.cpp".to_string());
    model.repo = Some(variant.repo.clone());
    model.revision = Some(variant.revision.clone());
    model.dir = Some(format!("text/{id}"));
    model.files = vec![ModelFile::new(&variant.name, variant.size, &variant.sha256)];
    model.quantization = Some(variant.quantization.clone());
    model.license = Some(family.license.clone());
    model.languages = vec!["en".to_string(), "de".to_string()];
    model.pipelines = vec!["cascade".to_string()];
    model.vram_estimate_mb = Some(full_gpu_mib);
    model.capabilities = Some(json!({ "text": true }));
    model.support = Some(Support::new(
        SupportStatus::Experimental,
        "Local llama.cpp server; model-specific compatibility, speed and VRAM must be tested.",
    ));
    model.manual_selection = variant.manual_selection;
    if auto_cpu {
        model.preferred_backend = Some("cpu".to_string());
    }
    let review = ConversationRatings::embedded()
        .review(&id, &variant.sha256)
        .map(|review| crate::model_catalog::ConversationReview {
            scores: review.scores.clone(),
            note: review.note.clone(),
        });
    model.resources = Some(TextResources {
        family: Some(family.family.clone()),
        edition: Some(variant.edition.clone()),
        experts: family.experts.clone(),
        download_bytes: Some(variant.size),
        source: Some(variant.repo.split('/').next().unwrap_or_default().to_string()),
        full_gpu_mib: Some(full_gpu_mib),
        auto_cpu: Some(auto_cpu),
        conversation_review: review,
    });
    model
}

// ------------------------ merged local catalog ----------------------------

/// `TEXT_MODELS` plus compact editions that `model_catalog.rs` has not folded
/// in yet. The persona editor uses the merged list so it can suggest a small
/// locally installed model.
pub static CONVERSATION_MODELS: LazyLock<Vec<ModelEntry>> = LazyLock::new(|| {
    let mut models = TEXT_MODELS.clone();
    for model in CompactCatalog::embedded().models() {
        if !models.iter().any(|existing| existing.id == model.id) {
            models.push(model);
        }
    }
    models
});

pub fn conversation_models() -> &'static [ModelEntry] {
    CONVERSATION_MODELS.as_slice()
}
// --------------------------- dialogue requests ----------------------------

/// OpenAI-compatible request options shared by local and hosted dialogue.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatOptions {
    pub stream: bool,
    pub max_tokens: u32,
    pub temperature: f64,
    pub response_format: Option<Value>,
    pub return_progress: bool,
    pub chat_template_kwargs: Option<Value>,
}

impl Default for ChatOptions {
    fn default() -> Self {
        Self {
            stream: true,
            max_tokens: 220,
            temperature: 0.7,
            response_format: None,
            return_progress: false,
            chat_template_kwargs: None,
        }
    }
}

/// Where a dialogue request goes. Hosted routes own the model and auth; local
/// llama-server requests keep the progress and template knobs.
#[derive(Debug, Clone, Copy)]
pub enum ChatTarget<'a> {
    Api(&'a Route),
    Local { model: &'a str },
}

/// Build the exact OpenAI-compatible request body.
pub fn chat_request(
    target: ChatTarget<'_>,
    messages: &[Value],
    options: &ChatOptions,
) -> Value {
    let (model, api, deep_seek_free) = match target {
        ChatTarget::Api(route) => (route.model.as_str(), Some(route), route.deep_seek_free),
        ChatTarget::Local { model } => (model, None, false),
    };
    let max_tokens = if deep_seek_free {
        options.max_tokens.max(1280)
    } else {
        options.max_tokens
    };
    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(model.to_string()));
    body.insert("messages".to_string(), Value::Array(messages.to_vec()));
    body.insert("stream".to_string(), Value::Bool(options.stream));
    body.insert("temperature".to_string(), json!(options.temperature));
    body.insert("max_tokens".to_string(), json!(max_tokens));
    if deep_seek_free {
        // TokenRouter may count hidden reasoning against the completion cap
        // even when the gateway is asked to disable it.
        body.insert("reasoning_effort".to_string(), Value::String("none".to_string()));
        body.insert("thinking".to_string(), json!({ "type": "disabled" }));
        body.insert("reasoning".to_string(), json!({ "effort": "none" }));
    }
    if let Some(format) = &options.response_format {
        body.insert("response_format".to_string(), format.clone());
    }
    if api.is_none() {
        if options.stream && options.return_progress {
            body.insert("return_progress".to_string(), Value::Bool(true));
        }
        if let Some(kwargs) = &options.chat_template_kwargs {
            body.insert("chat_template_kwargs".to_string(), kwargs.clone());
        }
    }
    Value::Object(body)
}

/// Headers for a dialogue request. The key never appears in a URL.
pub fn chat_headers(route: Option<&Route>) -> Vec<(String, String)> {
    let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
    if let Some(route) = route
        && !route.api_key.is_empty()
    {
        headers.push(("authorization".to_string(), format!("Bearer {}", route.api_key)));
    }
    headers
}

/// Local llama-server endpoint for the temporary persona worker.
pub fn local_chat_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/v1/chat/completions")
}

/// Failures shared by the streaming and non-streaming dialogue paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogueError {
    Http(u16),
    NoOutput,
    IncompleteStructured,
    InvalidStructured,
}

impl fmt::Display for DialogueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(status) => write!(f, "dialogue HTTP {status}"),
            Self::NoOutput => f.write_str("No dialogue output."),
            Self::IncompleteStructured => {
                f.write_str("Incomplete structured dialogue response.")
            }
            Self::InvalidStructured => f.write_str("Invalid structured dialogue response."),
        }
    }
}

impl std::error::Error for DialogueError {}

fn first_choice(body: &Value) -> Option<&Value> {
    body.get("choices").and_then(Value::as_array)?.first()
}

/// Assistant text from a non-streaming completion. Missing or non-string
/// content is an error, never a silent empty answer.
pub fn parse_completion(body: &Value) -> Result<String, DialogueError> {
    let text = first_choice(body)
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if text.trim().is_empty() {
        Err(DialogueError::NoOutput)
    } else {
        Ok(text.to_string())
    }
}

fn stray_think_tag() -> &'static Regex {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)</?think\b").expect("think tag regex")
    });
    &PATTERN
}

fn fenced_json() -> &'static Regex {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)^`{3}(?:json)?\s*\n(\{.*\})\s*\n`{3}$").expect("fenced JSON regex")
    });
    &PATTERN
}

/// Parse a structured tool answer. A single fenced JSON block is accepted,
/// but a command is never extracted from surrounding prose.
pub fn parse_structured_completion(body: &Value) -> Result<String, DialogueError> {
    let Some(choice) = first_choice(body) else {
        return Err(DialogueError::NoOutput);
    };
    if choice.get("finish_reason").and_then(Value::as_str) == Some("length") {
        return Err(DialogueError::IncompleteStructured);
    }
    let raw = choice
        .get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let stripped = spoken_reply(raw, true);
    if stripped.is_empty() || stray_think_tag().is_match(&stripped) {
        return Err(DialogueError::NoOutput);
    }
    let text = fenced_json()
        .captures(&stripped)
        .and_then(|captures| captures.get(1))
        .map_or(stripped.as_str(), |capture| capture.as_str());
    if serde_json::from_str::<Value>(text).is_err() {
        return Err(DialogueError::InvalidStructured);
    }
    Ok(text.to_string())
}

/// Incremental SSE parser. It keeps partial lines, ignores reasoning deltas
/// and unwraps the audible text exactly once.
pub struct DialogueStream {
    buffer: String,
    hold: bool,
    speech: SpokenReply,
    full: String,
}

impl DialogueStream {
    pub fn new(hold: bool) -> Self {
        Self { buffer: String::new(), hold, speech: SpokenReply::new(), full: String::new() }
    }

    /// Feed a raw transport chunk and return newly audible text.
    pub fn push_chunk(&mut self, chunk: &str) -> Vec<String> {
        self.buffer.push_str(chunk);
        let mut audible = Vec::new();
        while let Some(end) = self.buffer.find('\n') {
            let line: String = self.buffer.drain(..=end).collect();
            if let Some(delta) = self.push_line(&line) {
                audible.push(delta);
            }
        }
        audible
    }

    /// Feed one SSE line; non-data lines, keep-alives and partial JSON vanish.
    pub fn push_line(&mut self, line: &str) -> Option<String> {
        let line = line.trim();
        let payload = line.strip_prefix("data:")?.trim();
        if payload.is_empty() || payload == "[DONE]" {
            return None;
        }
        let value: Value = serde_json::from_str(payload).ok()?;
        let choice = first_choice(&value)?;
        let delta = choice
            .get("delta")
            .and_then(|delta| delta.get("content"))
            .and_then(Value::as_str)
            .or_else(|| choice.get("text").and_then(Value::as_str))
            .unwrap_or_default();
        if self.hold {
            self.full.push_str(delta);
            return None;
        }
        let audible = self.speech.push(delta, false);
        (!audible.is_empty()).then_some(audible)
    }

    /// Flush the final held or pending text.
    pub fn finish(&mut self) -> Option<String> {
        let tail = if self.hold {
            spoken_reply(&self.full, false)
        } else {
            self.speech.push("", true)
        };
        (!tail.is_empty()).then_some(tail)
    }

    pub fn full(&self) -> &str {
        &self.full
    }
}

/// Parse a complete SSE body, returning the concatenated audible text.
pub fn parse_stream(text: &str, hold: bool) -> String {
    let mut stream = DialogueStream::new(hold);
    let mut output = String::new();
    for delta in stream.push_chunk(text) {
        output.push_str(&delta);
    }
    if let Some(tail) = stream.finish() {
        output.push_str(&tail);
    }
    output
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    const MODEL: &str = "tokenrouter/deepseek/demo-free";

    fn catalog_body() -> Value {
        json!({ "data": [
            { "id": "a" },
            { "id": MODEL },
            { "id": MODEL },
            { "id": "image", "capabilities": { "imageOutput": true } },
            { "id": "speech", "architecture": { "output_modalities": ["audio"] } },
            { "id": "bad id" },
        ]})
    }

    struct MockTransport {
        requests: Mutex<Vec<(String, Option<String>)>>,
        responses: Mutex<VecDeque<Result<CatalogResponse, ()>>>,
    }

    impl MockTransport {
        fn new(responses: Vec<Result<CatalogResponse, ()>>) -> Arc<Self> {
            Arc::new(Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into()),
            })
        }

        fn json(value: Value) -> Result<CatalogResponse, ()> {
            Ok(CatalogResponse {
                status: 200,
                body: serde_json::to_vec(&value).expect("mock JSON"),
            })
        }

        fn requests(&self) -> Vec<(String, Option<String>)> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl CatalogTransport for MockTransport {
        async fn get(
            &self,
            url: &str,
            authorization: Option<&str>,
        ) -> Result<CatalogResponse, ()> {
            self.requests
                .lock()
                .unwrap()
                .push((url.to_string(), authorization.map(str::to_string)));
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(()))
        }
    }

    #[derive(Default)]
    struct RecordingWorkers {
        events: Mutex<Vec<String>>,
        external: AtomicBool,
    }

    impl RecordingWorkers {
        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }

        fn external(&self) -> bool {
            self.external.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl ConversationWorkers for RecordingWorkers {
        async fn unload_dialog(&self) -> Result<(), String> {
            self.events.lock().unwrap().push("release dialog".to_string());
            Ok(())
        }

        async fn release_lab_dialog(&self) -> Result<(), String> {
            self.events.lock().unwrap().push("lab dialog".to_string());
            Ok(())
        }

        fn set_external_dialog(&self, external: bool) {
            self.external.store(external, Ordering::SeqCst);
        }
    }

    fn api(
        dir: &Path,
        transport: Arc<MockTransport>,
        router_key: &str,
        open_router_key: &str,
    ) -> ConversationApi {
        ConversationApi::with_options(ConversationApiOptions {
            data_dir: dir.to_path_buf(),
            router_key: router_key.to_string(),
            open_router_key: open_router_key.to_string(),
            locked: false,
        })
        .with_transport(transport)
    }

    #[tokio::test]
    async fn lists_text_routes_pins_deepseek_free_and_restores_local_selection() {
        let dir = tempfile::tempdir().unwrap();
        let transport = MockTransport::new(vec![
            MockTransport::json(catalog_body()),
            MockTransport::json(catalog_body()),
        ]);
        let mut api = api(dir.path(), transport, "test-value", "");
        let workers = RecordingWorkers::default();
        let use_request = SelectRequest::api("9router", MODEL);

        assert!(!api.select(&use_request, &workers).await.ok);
        let reply = api.catalog("9router").await;
        assert_eq!(reply.models.as_deref(), Some(&[MODEL.to_string(), "a".to_string()][..]));
        assert!(api.route().unwrap().is_none());
        assert!(workers.events().is_empty());

        assert!(api.select(&use_request, &workers).await.ok);
        assert_eq!(workers.events(), vec!["release dialog", "lab dialog"]);
        assert!(workers.external());
        let roster = api.roster(json!({ "models": [
            { "role": "brain", "active": true },
            { "role": "dialog", "active": true },
        ]}));
        let active: Vec<&str> = roster["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["active"] == true)
            .filter_map(|row| row["role"].as_str())
            .collect();
        assert_eq!(active, vec!["brain", "dialog"]);
        let last = roster["models"].as_array().unwrap().last().unwrap();
        assert_eq!(last["id"], API_DIALOG);
        assert_eq!(last["vramEstimateMb"], 0);
        let visible = serde_json::to_string(&roster).unwrap()
            + &serde_json::to_string(&api.view()).unwrap()
            + &fs::read_to_string(api.file()).unwrap();
        assert!(!visible.contains("test-value"));

        let reopened = ConversationApi::new(dir.path());
        assert_eq!(reopened.route().unwrap().unwrap().model, MODEL);
        let locked = ConversationApi::with_options(ConversationApiOptions {
            data_dir: dir.path().to_path_buf(),
            router_key: String::new(),
            open_router_key: String::new(),
            locked: true,
        });
        assert!(locked.route().unwrap().is_none());

        assert!(api.select(&SelectRequest::local(), &workers).await.ok);
        assert!(!workers.external());
        assert!(ConversationApi::new(dir.path()).route().unwrap().is_none());
    }

    #[tokio::test]
    async fn model_list_cannot_inject_an_endpoint_stale_id_missing_key_or_credential() {
        let dir = tempfile::tempdir().unwrap();
        let transport = MockTransport::new(vec![
            MockTransport::json(catalog_body()),
            MockTransport::json(catalog_body()),
            Err(()),
        ]);
        let mut api = api(dir.path(), transport.clone(), "", "");
        let workers = NoopWorkers;

        assert!(!api.catalog("https://example.invalid").await.ok);
        assert!(api.catalog("openrouter").await.ok);
        assert!(!api.select(&SelectRequest::api("openrouter", MODEL), &workers).await.ok);
        assert!(!api.select(&SelectRequest::api("9router", MODEL), &workers).await.ok);
        assert!(api.catalog("9router").await.ok);
        let failed = api.catalog("9router").await;
        assert!(!failed.ok);
        assert!(!failed.error.unwrap().contains("private data"));
        assert!(!api.select(&SelectRequest::api("9router", MODEL), &workers).await.ok);

        let requests = transport.requests();
        assert_eq!(requests[0].0, "https://openrouter.ai/api/v1/models");
        assert_eq!(requests[1].0, "http://127.0.0.1:20128/v1/models");
        assert!(requests.iter().all(|(_, auth)| auth.is_none()));
    }

    #[tokio::test]
    async fn providers_keep_separate_credentials_and_request_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let transport = MockTransport::new(vec![
            MockTransport::json(catalog_body()),
            MockTransport::json(catalog_body()),
        ]);
        let mut api = api(dir.path(), transport.clone(), "gateway", "direct");
        let workers = NoopWorkers;

        assert!(api.catalog("9router").await.ok);
        assert!(api.select(&SelectRequest::api("9router", MODEL), &workers).await.ok);
        let route = api.route().unwrap().unwrap();
        assert_eq!(route.url, "http://127.0.0.1:20128/v1/chat/completions");
        assert_eq!(route.api_key, "gateway");
        assert!(route.deep_seek_free);
        let body = chat_request(
            ChatTarget::Api(&route),
            &[json!({ "role": "user", "content": "Hi" })],
            &ChatOptions { max_tokens: 220, ..ChatOptions::default() },
        );
        assert_eq!(body["model"], MODEL);
        assert_eq!(body["max_tokens"], 1280);
        assert_eq!(body["reasoning"]["effort"], "none");
        assert_eq!(body["reasoning_effort"], "none");
        assert_eq!(body["thinking"]["type"], "disabled");
        assert!(body.get("chat_template_kwargs").is_none());
        assert!(body.get("return_progress").is_none());
        assert!(!format!("{route:?}").contains("gateway"));

        let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hidden\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"Hello.\"}}]}\n\n\
                   data: [DONE]\n\n";
        assert_eq!(parse_stream(sse, false), "Hello.");
        assert_eq!(parse_stream(sse, true), "Hello.");

        assert!(api.catalog("openrouter").await.ok);
        assert!(api.select(&SelectRequest::api("openrouter", "a"), &workers).await.ok);
        let direct = api.route().unwrap().unwrap();
        assert_eq!(direct.url, "https://openrouter.ai/api/v1/chat/completions");
        assert_eq!(direct.api_key, "direct");
        assert!(!direct.deep_seek_free);
        let body = chat_request(
            ChatTarget::Api(&direct),
            &[json!({ "role": "user", "content": "test" })],
            &ChatOptions { stream: false, max_tokens: 400, ..ChatOptions::default() },
        );
        assert_eq!(body["max_tokens"], 400);
        assert!(body.get("reasoning").is_none());
        assert_eq!(
            chat_headers(Some(&direct)),
            vec![
                ("content-type".to_string(), "application/json".to_string()),
                ("authorization".to_string(), "Bearer direct".to_string()),
            ]
        );

        api.replace_api_key("api-openrouter", "");
        let error = api.route().unwrap_err();
        assert!(error.message().contains("key"));

        let requests = transport.requests();
        assert_eq!(
            requests[0],
            ("http://127.0.0.1:20128/v1/models".to_string(), Some("gateway".to_string()))
        );
        assert_eq!(
            requests[1],
            ("https://openrouter.ai/api/v1/models".to_string(), Some("direct".to_string()))
        );
    }

    #[test]
    fn local_requests_keep_template_and_progress_knobs() {
        let options = ChatOptions {
            stream: true,
            max_tokens: 400,
            return_progress: true,
            chat_template_kwargs: Some(json!({ "enable_thinking": false })),
            ..ChatOptions::default()
        };
        let body = chat_request(
            ChatTarget::Local { model: "local" },
            &[json!({ "role": "system", "content": "Follow instructions" })],
            &options,
        );
        assert_eq!(body["max_tokens"], 400);
        assert_eq!(body["return_progress"], true);
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
        assert!(body.get("reasoning").is_none());
    }

    #[test]
    fn secrets_are_redacted_from_diagnostics() {
        assert_eq!(
            redact_secrets("failed with gateway and Bearer other-token", &["gateway"]),
            "failed with [redacted] and Bearer [redacted]"
        );
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path(), MockTransport::new(Vec::new()), "gateway", "direct");
        assert!(!format!("{api:?}").contains("gateway"));
        assert!(!format!("{api:?}").contains("direct"));
    }

    #[test]
    fn compact_metadata_keeps_distinct_sources_and_install_paths() {
        let catalog = CompactCatalog::embedded();
        catalog.validate().unwrap();
        let models = catalog.models();
        assert_eq!(models.len(), 9);
        for field in [
            models.iter().map(|model| model.dir.clone().unwrap()).collect::<HashSet<_>>(),
            models.iter().map(|model| model.files[0].sha256.clone()).collect::<HashSet<_>>(),
        ]
        {
            assert_eq!(field.len(), 9);
        }
        for (family, edition, source) in [
            ("dialog-minicpm5-2b", "Original", "openbmb"),
            ("dialog-minicpm5-2b", "Abliterated", "Abiray"),
            ("dialog-minicpm5-2b", "Heretic", "saidutta69"),
            ("dialog-ministral3-3b", "Original", "mistralai"),
            ("dialog-ministral3-3b", "Unsloth", "unsloth"),
            ("dialog-ministral3-3b", "Abliterated", "mradermacher"),
            ("dialog-granite42-3b", "Original", "ibm-granite"),
            ("dialog-granite42-3b", "Abliterated", "mradermacher"),
        ] {
            let (family, variant) = catalog
                .find_variant(&format!("{family}-{}", edition.to_lowercase()))
                .expect("compact edition");
            assert_eq!(variant.edition, edition);
            assert_eq!(variant.repo.split('/').next(), Some(source));
            let model = compact_model(family, variant);
            assert_eq!(model.dir, Some(format!("text/{}", model.id)));
            assert_eq!(model.role.as_deref(), Some("dialog"));
            assert_eq!(model.backend.as_deref(), Some("llama.cpp"));
            assert_eq!(model.pipelines, vec!["cascade"]);
            assert_eq!(model.resources.as_ref().unwrap().experts, None);
            assert_eq!(model.files.len(), 1);
            assert_eq!(
                Some(model.files[0].size),
                model.resources.as_ref().unwrap().download_bytes
            );
            assert!(model.resources.as_ref().unwrap().conversation_review.is_some());
            assert_ne!(model.id, crate::model_catalog::DEFAULT_DIALOG_ID);
            if model.id != "dialog-ministral3-3b" {
                assert!(model.manual_selection);
                assert!(model.files[0].name.ends_with("-Q4_K_M.gguf"));
            }
        }
    }

    #[test]
    fn existing_ministral_q8_selections_remain_valid() {
        let catalog = CompactCatalog::embedded();
        let models = catalog.models();
        let model = models.iter().find(|model| model.id == "dialog-ministral3-3b").unwrap();
        assert_eq!(model.files[0].name, "Ministral-3-3B-Instruct-2512-Q8_0.gguf");
        assert_eq!(
            model.files[0].sha256,
            "8c2b72eb5861304fcfd5e82f1eddd6efa4115737f4239fd216a028a8852413ef"
        );
        assert!(!model.manual_selection);
        assert_eq!(model.vram_estimate_mb, Some(5120));
        assert_eq!(model.quantization.as_deref(), Some("Q8_0"));
    }

    #[test]
    fn ratings_are_complete_and_match_exact_downloads() {
        let ratings = ConversationRatings::embedded();
        ratings.validate().unwrap();
        assert_eq!(ratings.version, 1);
        assert_eq!(ratings.language, "en");
        assert_eq!(ratings.seed, 42);
        assert_eq!(ratings.max_tokens, 220);
        assert!((ratings.temperature - 0.1).abs() < f64::EPSILON);
        assert!(hex_digest(&ratings.suite, 64));

        let mut ids = HashSet::new();
        for review in &ratings.ratings {
            assert!(ids.insert(review.id.as_str()));
            review.validate().unwrap();
            assert_eq!(review.scores.len(), 12);
            if let Some(model) = conversation_models().iter().find(|model| model.id == review.id) {
                assert_eq!(model.files[0].sha256, review.sha256, "{}", review.id);
            }
        }

        let compact = CompactCatalog::embedded().models();
        assert_eq!(
            compact
                .iter()
                .filter_map(|model| ratings.review_for_model(model))
                .count(),
            9
        );
        for model in &compact {
            let review = ratings.review_for_model(model).expect("compact review");
            assert_eq!(review.sha256, model.files[0].sha256);
        }
    }
}