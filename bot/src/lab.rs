//! Kiku Lab voice selection, studio roster rows and duplex backend descriptors.
//!
//! Port of `src/models/kiku-lab-voice.js`, `src/models/studio-roster.js`,
//! `src/models/lab-backbone.js` and the descriptor/planning half of
//! `src/models/moshi.js` and `src/models/torch.js`.
//!
//! Deliberate limits of this port, all fail-closed:
//! - No Lab, moshi.cpp or PyTorch process is started here. Selections are
//!   validated, commands and launch plans are produced, and every actual
//!   launch returns an explicit "not ported" error.
//! - HTTP route servers are optional. `LabBackbone` keeps the full
//!   route/release lifecycle; a caller may inject a [`RouteServer`] handle,
//!   otherwise a route is considered listening while it exists.
//! - Live managers enter through the [`LabVoiceHost`] and [`TextRoleHost`]
//!   traits and the plain `serde_json::Value` roster input, so tests never
//!   touch a real worker or model server.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::model_catalog::catalog as speech_catalog;

/// Stable voice id of the local Kiku Lab preset.
pub const LAB_VOICE: &str = "kiku-lab";
/// Shared text roles a verified Lab worker may serve.
pub const LAB_ROLES: [&str; 2] = ["dialog", "brain"];
/// Default ports from `lab-backbone.js`.
pub const DEFAULT_DIALOG_PORT: u16 = 8081;
pub const DEFAULT_BRAIN_PORT: u16 = 8082;
const MAX_LAB_METADATA_BYTES: u64 = 1024 * 1024;
const DEFAULT_MOSHI_CONTEXT: u64 = 1000;
/// Fixed PyTorch Haru port from `torch.js`.
pub const TORCH_PORT: u16 = 8998;
/// The only legacy id the PyTorch descriptor accepts.
pub const TORCH_IDS: &[&str] = &["haru-torch"];

/// User-facing error from this module. Messages never contain transcripts,
/// reference names or filesystem paths beyond the fixed Lab folder names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabError {
    Message(String),
    NotPorted(String),
}

impl LabError {
    pub fn new(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    pub fn not_ported(message: impl Into<String>) -> Self {
        Self::NotPorted(message.into())
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Message(message) | Self::NotPorted(message) => message,
        }
    }
}

impl std::fmt::Display for LabError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for LabError {}

impl From<std::io::Error> for LabError {
    fn from(error: std::io::Error) -> Self {
        Self::Message(error.to_string())
    }
}

impl From<serde_json::Error> for LabError {
    fn from(error: serde_json::Error) -> Self {
        Self::Message(error.to_string())
    }
}

pub type LabResult<T> = Result<T, LabError>;

fn fail<T>(message: impl Into<String>) -> LabResult<T> {
    Err(LabError::new(message))
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool)
}

fn integer(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn source_installed(row: &Value) -> bool {
    flag(row, "installed")
        .or_else(|| flag(row, "available"))
        .unwrap_or(false)
}

fn source_runtime_ready(row: &Value) -> bool {
    flag(row, "runtimeReady")
        .or_else(|| flag(row, "available"))
        .unwrap_or(false)
}

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn labeled(row: &Value) -> String {
    text(row, "label").unwrap_or_default().to_string()
}

/// `[a-zA-Z0-9][a-zA-Z0-9-]{0,63}` from `kiku-lab-voice.js`.
fn valid_lab_model(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

fn valid_reference_id(value: &str) -> bool {
    value.len() == 36
        && value.starts_with("ref-")
        && value[4..].chars().all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
}

fn valid_preset_id(value: &str) -> bool {
    matches!(value, "0" | "1" | "2" | "3" | "4" | "5" | "6")
}

fn read_lab_json(path: &Path) -> LabResult<Value> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_LAB_METADATA_BYTES {
        return fail("Invalid Lab metadata.");
    }
    let body = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&body)?)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A validated Kiku Lab pick. Field names match the saved `lab` object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabSelection {
    pub model: String,
    pub voice: String,
    pub budget: String,
}

impl LabSelection {
    pub fn parse(value: &Value) -> LabResult<Self> {
        let Some(model) = text(value, "model") else {
            return fail("Invalid Kiku Lab selection.");
        };
        let Some(voice) = text(value, "voice") else {
            return fail("Invalid Kiku Lab selection.");
        };
        let Some(budget) = text(value, "budget") else {
            return fail("Invalid Kiku Lab selection.");
        };
        if !valid_lab_model(model) || !matches!(budget, "4" | "6" | "8") {
            return fail("Invalid Kiku Lab selection.");
        }
        Ok(Self {
            model: model.to_string(),
            voice: voice.to_string(),
            budget: budget.to_string(),
        })
    }

    pub fn to_value(&self) -> Value {
        json!({
            "model": self.model,
            "voice": self.voice,
            "budget": self.budget,
        })
    }
}

/// Everything the worker command and the roster need from the local catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabInfo {
    pub name: String,
    pub vram_estimate_mb: Option<u64>,
    pub revision: String,
    pub roles: Vec<String>,
    pub python: PathBuf,
    pub args: Vec<String>,
    pub label: String,
    pub selection: LabSelection,
    pub script: PathBuf,
}

/// Read the fixed, user-installed Lab worker from `%LOCALAPPDATA%\Kiku\Lab`.
pub fn lab_voice(pick: Option<&Value>, python: &Path) -> LabResult<LabInfo> {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return fail("Kiku Lab requires local Windows storage.");
    };
    if !local.is_absolute() {
        return fail("Kiku Lab requires local Windows storage.");
    }
    lab_voice_in(&local.join("Kiku").join("Lab"), pick, python)
}

/// Same validation as [`lab_voice`] with an explicit Lab folder. Only the
/// fixed `call.py` is executable; a selection never carries a path or a flag.
pub fn lab_voice_in(folder: &Path, pick: Option<&Value>, python: &Path) -> LabResult<LabInfo> {
    let script = folder.join("call.py");
    if !script.is_file() || !python.is_file() {
        return fail(
            "Install the Kiku Lab call worker and Python runtime or select another voice.",
        );
    }
    let Some(pick) = pick else {
        return fail("Invalid Kiku Lab selection.");
    };
    let selection = LabSelection::parse(pick)?;
    let catalog = read_lab_json(&folder.join("catalog.json")).ok();
    let mut entry = None;
    if let Some(rows) = catalog
        .as_ref()
        .and_then(|value| value.get("models"))
        .and_then(Value::as_array)
    {
        let matches: Vec<&Value> = rows
            .iter()
            .filter(|row| text(row, "id") == Some(selection.model.as_str()))
            .collect();
        if matches.len() == 1 {
            entry = Some(matches[0]);
        }
    }
    let Some(entry) = entry else {
        return fail("This Kiku Lab build is unavailable for calls. Select another voice.");
    };
    let name = text(entry, "name").unwrap_or_default();
    let presets = entry.get("presets").and_then(Value::as_array);
    let usable = text(entry, "kind") == Some("voice")
        && flag(entry, "calls") == Some(true)
        && flag(entry, "ready") == Some(true)
        && flag(entry, "reference") != Some(false)
        && name.starts_with("Kiku ")
        && presets.is_some_and(|rows| !rows.is_empty());
    if !usable {
        return fail("This Kiku Lab build is unavailable for calls. Select another voice.");
    }
    let presets = presets.expect("checked above");

    let mut preset: Option<String> = None;
    let mut revision = String::new();
    if flag(entry, "customReference") == Some(true) && valid_reference_id(&selection.voice) {
        let dir = folder.join("references").join(&selection.voice);
        if let Ok(metadata) = read_lab_json(&dir.join("metadata.json")) {
            let codes = std::fs::metadata(dir.join("codes.npy"))
                .map(|meta| meta.is_file())
                .unwrap_or(false);
            if text(&metadata, "id") == Some(selection.voice.as_str()) && codes {
                preset = text(&metadata, "name").map(str::to_string);
                let identity = json!([
                    metadata.get("sha256").cloned().unwrap_or(Value::Null),
                    metadata.get("transcript").cloned().unwrap_or(Value::Null),
                ]);
                revision = sha256_hex(identity.to_string().as_bytes());
            }
        }
    } else if valid_preset_id(&selection.voice) {
        preset = presets
            .iter()
            .find(|row| text(row, "id") == Some(selection.voice.as_str()))
            .and_then(|row| text(row, "name"))
            .map(str::to_string);
    }
    let Some(preset) = preset.filter(|value| !value.is_empty()) else {
        return fail("Select an available Kiku Lab preset or recording.");
    };

    let locked = flag(entry, "budget") == Some(false);
    let limit = if locked {
        "6".to_string()
    } else {
        selection.budget.clone()
    };
    let mut parts = vec![name.to_string(), preset.clone()];
    if !locked {
        parts.push(format!("{limit} GiB"));
    }
    let label = parts.join(" · ");
    let peak = if locked {
        entry
            .get("stats")
            .and_then(|stats| stats.get("vram"))
            .and_then(Value::as_array)
            .and_then(|values| values.get(1))
            .and_then(Value::as_f64)
    } else {
        limit.parse::<f64>().ok()
    };
    let vram_estimate_mb = peak
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| (value * 1024.0).ceil() as u64);
    let roles = entry
        .get("sharedRoles")
        .and_then(Value::as_array)
        .map(|rows| {
            LAB_ROLES
                .iter()
                .filter(|role| rows.iter().any(|row| row.as_str() == Some(**role)))
                .map(|role| role.to_string())
                .collect()
        })
        .unwrap_or_default();
    let args = vec![
        "-I".to_string(),
        "-B".to_string(),
        script.to_string_lossy().into_owned(),
        selection.model.clone(),
        selection.voice.clone(),
        limit.clone(),
    ];
    Ok(LabInfo {
        name: "Kiku Lab".to_string(),
        vram_estimate_mb,
        revision,
        roles,
        python: python.to_path_buf(),
        args,
        label,
        selection: LabSelection {
            model: selection.model,
            voice: selection.voice,
            budget: limit,
        },
        script,
    })
}

/// Environment keys the Lab worker inherits, exactly as `labEnv()` filters them.
pub fn lab_env_key_allowed(key: &str) -> bool {
    matches!(
        key.to_ascii_uppercase().as_str(),
        "PATH"
            | "SYSTEMROOT"
            | "WINDIR"
            | "USERPROFILE"
            | "APPDATA"
            | "LOCALAPPDATA"
            | "TEMP"
            | "TMP"
            | "PROGRAMDATA"
            | "PROGRAMFILES"
            | "COMSPEC"
            | "PATHEXT"
            | "NUMBER_OF_PROCESSORS"
            | "PROCESSOR_ARCHITECTURE"
    )
}

pub fn lab_env_from<I, K, V>(vars: I) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    vars.into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .filter(|(key, _)| lab_env_key_allowed(key))
        .collect()
}

pub fn lab_env() -> BTreeMap<String, String> {
    lab_env_from(std::env::vars())
}

/// Worker command plan: `python -u -I -B call.py <model> <voice> <limit>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

pub fn lab_command(info: &LabInfo) -> LabCommand {
    let mut args = Vec::with_capacity(info.args.len() + 1);
    args.push("-u".to_string());
    args.extend(info.args.iter().cloned());
    LabCommand {
        program: info.python.clone(),
        args,
        env: lab_env(),
    }
}

/// The `kiku-lab` row `tts-voices.js` appends to its model list.
pub fn lab_model_row(info: Option<&LabInfo>) -> Value {
    json!({
        "id": LAB_VOICE,
        "vramEstimateMb": info.and_then(|info| info.vram_estimate_mb).map(Value::from).unwrap_or(Value::Null),
        "languages": ["en", "de"],
        "reference": false,
        "label": info.map(|info| info.label.clone()).unwrap_or_else(|| "Kiku Lab (unavailable)".to_string()),
        "detail": "Experimental CUDA voice · Change preset in Kiku Lab",
        "available": info.is_some(),
    })
}

/// Optional HTTP listener behind a shared Lab route.
pub trait RouteServer: Send + Sync {
    fn listening(&self) -> bool;
    fn close(&self);
}

pub type RouteServerFactory =
    Arc<dyn Fn(&str, u16) -> LabResult<Arc<dyn RouteServer>> + Send + Sync>;

/// The live voice manager a [`LabBackbone`] drives.
#[async_trait]
pub trait LabVoiceHost: Send + Sync {
    /// Roles this exact Lab build advertises. Empty when it is not selected
    /// or not a verified call build.
    fn lab_roles(&self) -> Vec<String>;
    /// `state.lab`, the selection a route is pinned to.
    fn lab_pick(&self) -> Value {
        Value::Null
    }
    /// Identity of the warmed worker process, if any.
    fn worker(&self) -> Option<String> {
        None
    }
    fn worker_device(&self) -> Option<String> {
        None
    }
    fn worker_busy(&self) -> bool {
        false
    }
    /// Roles whose chat probe succeeded.
    fn lab_verified(&self) -> Vec<String> {
        Vec::new()
    }
    async fn warm_lab(&self, _cancel: &CancellationToken) -> bool {
        false
    }
    async fn lab_chat(
        &self,
        _worker: &str,
        _role: &str,
        _body: &Value,
        _cancel: &CancellationToken,
    ) -> LabResult<String> {
        fail("Shared role unavailable.")
    }
}

/// The llama.cpp dialog/brain manager a [`LabBackbone`] displaces and restores.
#[async_trait]
pub trait TextRoleHost: Send + Sync {
    fn running(&self, role: &str) -> bool;
    fn selected(&self, role: &str) -> Option<String>;
    async fn unload(&self, role: &str) -> LabResult<()>;
    async fn load(&self, id: &str) -> LabResult<()>;
}

#[derive(Clone)]
struct Route {
    worker: String,
    pick: Value,
    server: Option<Arc<dyn RouteServer>>,
}

/// Shared dialog/brain routing for one verified Lab worker.
pub struct LabBackbone {
    voices: Arc<dyn LabVoiceHost>,
    text: Arc<dyn TextRoleHost>,
    external_dialog: bool,
    external_brain: bool,
    ports: BTreeMap<String, u16>,
    routes: Mutex<BTreeMap<String, Route>>,
    closed: AtomicBool,
    pending: tokio::sync::Mutex<()>,
    server_factory: Option<RouteServerFactory>,
}

impl std::fmt::Debug for LabBackbone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LabBackbone")
            .field("external_dialog", &self.external_dialog)
            .field("external_brain", &self.external_brain)
            .field("ports", &self.ports)
            .field("closed", &self.closed.load(Ordering::SeqCst))
            .field("routes", &self.routes.lock().map(|routes| routes.len()).unwrap_or(0))
            .finish()
    }
}

impl LabBackbone {
    pub fn new(voices: Arc<dyn LabVoiceHost>, text: Arc<dyn TextRoleHost>) -> Self {
        Self::with_options(voices, text, false, false, BTreeMap::new())
    }

    pub fn with_options(
        voices: Arc<dyn LabVoiceHost>,
        text: Arc<dyn TextRoleHost>,
        external_dialog: bool,
        external_brain: bool,
        ports: BTreeMap<String, u16>,
    ) -> Self {
        let mut ports = ports;
        ports
            .entry("dialog".to_string())
            .or_insert(DEFAULT_DIALOG_PORT);
        ports.entry("brain".to_string()).or_insert(DEFAULT_BRAIN_PORT);
        Self {
            voices,
            text,
            external_dialog,
            external_brain,
            ports,
            routes: Mutex::new(BTreeMap::new()),
            closed: AtomicBool::new(false),
            pending: tokio::sync::Mutex::new(()),
            server_factory: None,
        }
    }

    pub fn with_server_factory(mut self, factory: RouteServerFactory) -> Self {
        self.server_factory = Some(factory);
        self
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn external(&self, role: &str) -> bool {
        if role == "dialog" {
            self.external_dialog
        } else {
            self.external_brain
        }
    }

    /// Roles the current Lab build may share, excluding external overrides.
    pub fn supported(&self) -> Vec<String> {
        self.voices
            .lab_roles()
            .into_iter()
            .filter(|role| !self.external(role))
            .collect()
    }

    /// `external`, `shared`, `dedicated`, `fallback` or `pending` per role.
    pub fn status(&self) -> Value {
        let wanted = self.supported();
        let mut states = Map::new();
        for role in LAB_ROLES {
            let shared = self.active(role);
            let state = if self.external(role) {
                "external"
            } else if shared {
                "shared"
            } else if !wanted.iter().any(|item| item == role) {
                "dedicated"
            } else if self.text.running(role) || self.voices.worker_device().is_some() {
                "fallback"
            } else {
                "pending"
            };
            states.insert(role.to_string(), Value::from(state));
        }
        Value::Object(states)
    }

    /// A route is active only while the same worker and selection still exist.
    pub fn active(&self, role: &str) -> bool {
        let route = self.routes.lock().unwrap_or_else(|e| e.into_inner()).get(role).cloned();
        let Some(route) = route else {
            return false;
        };
        !self.closed.load(Ordering::SeqCst)
            && self.voices.worker().as_deref() == Some(route.worker.as_str())
            && self.voices.lab_pick() == route.pick
            && route
                .server
                .as_ref()
                .map(|server| server.listening())
                .unwrap_or(true)
    }

    pub fn route_count(&self) -> usize {
        self.routes.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn route_worker(&self, role: &str) -> Option<String> {
        self.routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(role)
            .map(|route| route.worker.clone())
    }

    pub async fn release(&self, role: &str) {
        let route = self
            .routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(role);
        if let Some(route) = route
            && let Some(server) = route.server
        {
            server.close();
        }
    }

    pub async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let routes: Vec<(String, Route)> = self
            .routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(role, route)| (role.clone(), route.clone()))
            .collect();
        for (role, _) in routes {
            self.release(&role).await;
        }
    }

    /// Restore the dedicated local model for one displaced role.
    pub async fn restore(&self, role: &str) -> LabResult<()> {
        if self.closed.load(Ordering::SeqCst) || self.active(role) {
            return Ok(());
        }
        let Some(id) = self.text.selected(role) else {
            return Ok(());
        };
        if !self.text.running(role) {
            self.text.load(&id).await?;
        }
        Ok(())
    }

    /// Pin a verified role to the current worker and selection.
    pub async fn route(&self, role: &str, worker: &str, pick: Value) -> LabResult<()> {
        if !LAB_ROLES.contains(&role) {
            return fail("Unknown shared role.");
        }
        if self.closed.load(Ordering::SeqCst)
            || self.voices.worker().as_deref() != Some(worker)
            || self.voices.lab_pick() != pick
        {
            return fail("Voice changed.");
        }
        let port = self.ports.get(role).copied().unwrap_or(0);
        let server = match &self.server_factory {
            Some(factory) => Some(factory(role, port)?),
            None => None,
        };
        if self.closed.load(Ordering::SeqCst)
            || self.voices.worker().as_deref() != Some(worker)
            || self.voices.lab_pick() != pick
        {
            if let Some(server) = &server {
                server.close();
            }
            return fail("Voice changed.");
        }
        self.routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                role.to_string(),
                Route {
                    worker: worker.to_string(),
                    pick,
                    server,
                },
            );
        Ok(())
    }

    /// Serialize one reconcile pass without a cancellation token.
    pub async fn sync(&self, restore: bool) -> LabResult<()> {
        let _guard = self.pending.lock().await;
        self.reconcile(None, restore).await
    }

    /// Serialize one reconcile pass and stop early when the call is cancelled.
    pub async fn sync_with(&self, cancel: &CancellationToken, restore: bool) -> LabResult<()> {
        let _guard = self.pending.lock().await;
        self.reconcile(Some(cancel), restore).await
    }

    async fn reconcile(
        &self,
        cancel: Option<&CancellationToken>,
        restore: bool,
    ) -> LabResult<()> {
        let cancelled = cancel.is_some_and(CancellationToken::is_cancelled);
        let wanted = self.supported();
        let mut displaced = BTreeSet::new();
        for role in LAB_ROLES {
            let exists = self
                .routes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(role);
            if exists && (!self.active(role) || !wanted.iter().any(|item| item == role)) {
                self.release(role).await;
                displaced.insert(role.to_string());
            }
        }
        let pick = self.voices.lab_pick();
        let fallback_cancel = CancellationToken::new();
        let mut failure: Option<LabError> = None;
        if !wanted.is_empty() && !cancelled && !self.closed.load(Ordering::SeqCst) {
            for role in &wanted {
                if self.text.running(role) {
                    if let Err(error) = self.text.unload(role).await {
                        failure = Some(error);
                        break;
                    }
                    displaced.insert(role.clone());
                }
            }
            if failure.is_none()
                && !self.closed.load(Ordering::SeqCst)
                && self.voices.warm_lab(cancel.unwrap_or(&fallback_cancel)).await
            {
                let worker = self.voices.worker();
                let verified = self.voices.lab_verified();
                if let Some(worker) = worker {
                    for role in &wanted {
                        if self.active(role)
                            || !verified.iter().any(|item| item == role)
                            || self.closed.load(Ordering::SeqCst)
                            || self.voices.lab_pick() != pick
                            || cancel.is_some_and(CancellationToken::is_cancelled)
                        {
                            continue;
                        }
                        let probe = json!({
                            "messages": [{
                                "role": "user",
                                "content": "Reply with the exact JSON object {\"ok\":true}.",
                            }],
                            "max_tokens": 16,
                            "temperature": 0,
                            "response_format": {"type": "json_object"},
                        });
                        let token = cancel.unwrap_or(&fallback_cancel);
                        if let Ok(content) = self.voices.lab_chat(&worker, role, &probe, token).await
                        {
                            let ok = serde_json::from_str::<Value>(&content)
                                .ok()
                                .and_then(|value| value.get("ok").and_then(Value::as_bool))
                                .unwrap_or(false);
                            if ok
                                && !cancel.is_some_and(CancellationToken::is_cancelled)
                                && self.voices.lab_pick() == pick
                            {
                                let _ = self.route(role, &worker, pick.clone()).await;
                            }
                        }
                    }
                }
            }
        }
        if !cancel.is_some_and(CancellationToken::is_cancelled)
            && !self.closed.load(Ordering::SeqCst)
        {
            for role in LAB_ROLES {
                if (restore || displaced.contains(role)) && !self.external(role)
                    && let Err(error) = self.restore(role).await
                    && failure.is_none()
                {
                    failure = Some(error);
                }
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}
pub type LanguageFn = Arc<dyn Fn(&str) -> String + Send + Sync>;
pub type DialogBackendFn = Arc<dyn Fn(&Value) -> String + Send + Sync>;
pub type DirForFn = Arc<dyn Fn(&Value) -> Option<PathBuf> + Send + Sync>;

/// Runtime readiness that cannot be read from a TTS view row alone.
#[derive(Clone, Debug, Default)]
pub struct RosterVoiceReadiness {
    pub voxcpm2_runtime: bool,
    pub qwen_runtime: bool,
    pub piper_exe: Option<PathBuf>,
    pub kokoro_runtime: bool,
    pub chatterbox_runtime: bool,
    pub fish: BTreeMap<String, FishRuntimeState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FishRuntimeState {
    pub installed: bool,
    pub runtime_ready: bool,
    pub weights: PathBuf,
    pub external: bool,
}

/// The `localVoiceModels()` rows from `studio-roster.js`.
pub fn local_voice_models(models: &[Value]) -> Vec<Value> {
    models
        .iter()
        .filter(|model| model.get("downloadId").is_none() && model.get("api").is_none())
        .map(|model| {
            let id = text(model, "id").unwrap_or_default();
            let label = labeled(model);
            let reference = flag(model, "reference").unwrap_or(false);
            let available = flag(model, "available").unwrap_or(false);
            let detail = text(model, "detail").unwrap_or_default();
            let languages = model
                .get("languages")
                .filter(|value| !value.is_null())
                .cloned()
                .unwrap_or_else(|| json!(["en"]));
            let mut row = Map::new();
            row.insert("id".into(), json!(format!("tts-{id}")));
            row.insert("voiceId".into(), json!(id));
            row.insert("label".into(), json!(label));
            row.insert("short".into(), json!(label));
            row.insert("role".into(), json!("tts"));
            row.insert("component".into(), json!(true));
            row.insert("backend".into(), json!(if reference { "CPU" } else { "Piper" }));
            row.insert("quantization".into(), json!(""));
            row.insert("languages".into(), languages);
            row.insert("pipelines".into(), json!(["cascade"]));
            row.insert("vramEstimateMb".into(), json!(0));
            row.insert(
                "capabilities".into(),
                json!({"tts": true, "voiceCloning": reference}),
            );
            if id == LAB_VOICE {
                row.insert("backend".into(), json!("Kiku Lab"));
                row.insert("deviceLabel".into(), json!("CUDA"));
                row.insert("manualSelection".into(), json!(true));
                row.insert(
                    "vramEstimateMb".into(),
                    model.get("vramEstimateMb").cloned().unwrap_or(Value::Null),
                );
                row.insert(
                    "capabilities".into(),
                    json!({"tts": true, "voiceCloning": true}),
                );
            }
            row.insert("installed".into(), json!(available));
            row.insert(
                "support".into(),
                json!({
                    "status": if available { "supported" } else { "missing" },
                    "reason": detail,
                }),
            );
            Value::Object(row)
        })
        .collect()
}

/// The explicit API voice eligible for Test Center, if it is selected.
pub fn active_api_voice(models: &[Value], selected: &str) -> Vec<Value> {
    let Some(model) = models
        .iter()
        .find(|model| text(model, "id") == Some(selected) && model.get("api").is_some())
    else {
        return Vec::new();
    };
    let id = text(model, "id").unwrap_or_default();
    let label = labeled(model);
    let api_model = model
        .get("api")
        .and_then(|api| text(api, "model"))
        .unwrap_or_default();
    let available = flag(model, "available").unwrap_or(false);
    let issue = text(model, "configurationIssue").unwrap_or_default();
    let detail = text(model, "detail").unwrap_or_default();
    let languages = model.get("languages").cloned().unwrap_or(Value::Null);
    vec![json!({
        "id": format!("tts-{id}"),
        "voiceId": id,
        "label": format!("{label} · {api_model}"),
        "short": label,
        "role": "tts",
        "component": true,
        "backend": "API",
        "deviceLabel": "API",
        "quantization": "",
        "languages": languages,
        "pipelines": ["cascade"],
        "active": true,
        "loaded": false,
        "installed": available,
        "runtimeReady": available,
        "vramEstimateMb": 0,
        "capabilities": {"tts": true},
        "configurationIssue": issue,
        "support": {
            "status": if available { "supported" } else { "missing" },
            "reason": if issue.is_empty() { detail } else { issue },
        },
    })]
}

fn roster_ids(source: &Value) -> (String, String) {
    let voice_id = text(source, "voiceId")
        .or_else(|| text(source, "id"))
        .unwrap_or_default()
        .to_string();
    let roster_id = text(source, "downloadId")
        .map(str::to_string)
        .unwrap_or_else(|| text(source, "id").unwrap_or_default().to_string());
    (roster_id, voice_id)
}

fn benchmark_for(bench: &Value, id: &str) -> Value {
    bench.get(id).cloned().unwrap_or(Value::Null)
}

fn voice_row(
    source: &Value,
    roster_id: &str,
    voice_id: &str,
    installed: bool,
    runtime_ready: bool,
    selected: &str,
    worker_model: Option<&str>,
    bench: &Value,
    dir_for: Option<&DirForFn>,
) -> Value {
    let mut row = object(source);
    row.remove("files");
    row.insert("id".into(), json!(roster_id));
    row.insert("voiceId".into(), json!(voice_id));
    row.entry("role".to_string()).or_insert_with(|| json!("tts"));
    row.entry("component".to_string()).or_insert_with(|| json!(true));
    let short = row
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    row.insert("short".into(), json!(short));
    row.insert("installed".into(), json!(installed));
    row.insert("runtimeReady".into(), json!(runtime_ready));
    row.insert("active".into(), json!(selected == voice_id));
    row.insert("loaded".into(), json!(worker_model == Some(voice_id)));
    row.insert("benchmark".into(), benchmark_for(bench, roster_id));
    row.entry("configurationIssue".to_string())
        .or_insert_with(|| json!(""));
    if text(source, "dir").is_some()
        && let Some(dir_for) = dir_for
        && let Some(path) = dir_for(source)
    {
        row.insert("path".into(), json!(path.to_string_lossy()));
    }
    Value::Object(row)
}

fn speech_row(source: &Value) -> Value {
    let mut row = Map::new();
    for key in [
        "id",
        "label",
        "short",
        "backend",
        "tool",
        "quantization",
        "languages",
        "support",
        "license",
    ] {
        if let Some(value) = source.get(key) {
            row.insert(key.to_string(), value.clone());
        }
    }
    row.insert("installed".into(), json!(flag(source, "installed").unwrap_or(false)));
    row.insert("active".into(), json!(flag(source, "active").unwrap_or(false)));
    row.insert("loaded".into(), json!(flag(source, "loaded").unwrap_or(false)));
    row.insert(
        "vramEstimateMb".into(),
        source.get("vramEstimateMb").cloned().unwrap_or(Value::Null),
    );
    row.insert(
        "pipelines".into(),
        source
            .get("pipelines")
            .filter(|value| value.is_array())
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    row.insert(
        "capabilities".into(),
        source.get("capabilities").cloned().unwrap_or(Value::Null),
    );
    row.insert(
        "benchmark".into(),
        source.get("benchmark").cloned().unwrap_or(Value::Null),
    );
    row.insert(
        "manualDownload".into(),
        json!(flag(source, "manualDownload") == Some(true)),
    );
    Value::Object(row)
}

fn fish_row(
    source: &Value,
    state: &FishRuntimeState,
    selected: &str,
    worker_model: Option<&str>,
    bench: &Value,
    dir_for: Option<&DirForFn>,
) -> Value {
    let (roster_id, voice_id) = roster_ids(source);
    let mut row = object(source);
    row.insert("backend".into(), json!(voice_id));
    row.insert("role".into(), json!("tts"));
    row.insert("component".into(), json!(true));
    row.entry("pipelines".to_string())
        .or_insert_with(|| json!(["cascade"]));
    row.entry("capabilities".to_string()).or_insert_with(|| {
        json!({"tts": true, "voiceCloning": false, "voiceDesign": false, "streaming": false})
    });
    row.entry("manualSelection".to_string())
        .or_insert_with(|| json!(true));
    if !row.contains_key("vramEstimateMb")
        && let Some(vram) = row
            .get("resources")
            .and_then(|resources| resources.get("freeVramMiB"))
    {
        row.insert("vramEstimateMb".into(), vram.clone());
    }
    let intermediate = Value::Object(row);
    let mut result = voice_row(
        &intermediate,
        &roster_id,
        &voice_id,
        state.installed,
        state.runtime_ready,
        selected,
        worker_model,
        bench,
        dir_for,
    );
    if let Some(object) = result.as_object_mut() {
        object.insert("path".into(), json!(state.weights.to_string_lossy()));
        object.insert("manualDownload".into(), json!(state.external));
        object.insert("external".into(), json!(state.external));
    }
    result
}

/// Manager rows first, then components, each id once.
pub fn merge_model_roster(models: Vec<Value>, components: Vec<Value>) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for row in models.into_iter().chain(components) {
        let id = text(&row, "id").unwrap_or_default().to_string();
        if id.is_empty() || !seen.insert(id) {
            continue;
        }
        rows.push(row);
    }
    rows
}

/// Everything `studioRoster()` needs. Callers fill it from the live manager,
/// TTS view, ASR/embedding lists and the Lab backbone.
pub struct StudioRosterInput {
    pub speech: Vec<Value>,
    pub benchmarks: Value,
    pub voices: Vec<Value>,
    pub selected_voice: String,
    pub worker_device: Option<String>,
    pub worker_model: Option<String>,
    pub readiness: RosterVoiceReadiness,
    pub asr: Vec<Value>,
    pub text: Vec<Value>,
    pub embedding: Vec<Value>,
    pub lab_info: Option<LabInfo>,
    pub lab_active: Vec<String>,
    pub lab_routing: Option<Value>,
    pub mode: Value,
    pub speech_exe: Option<PathBuf>,
    pub speech_device: String,
    pub moshi_dir: Option<PathBuf>,
    pub moshi_device: String,
    pub asr_device: String,
    pub nemotron_device: String,
    pub language_for: Option<LanguageFn>,
    pub dialog_backend: Option<DialogBackendFn>,
    pub dir_for: Option<DirForFn>,
}

impl Default for StudioRosterInput {
    fn default() -> Self {
        Self {
            speech: Vec::new(),
            benchmarks: json!({}),
            voices: Vec::new(),
            selected_voice: String::new(),
            worker_device: None,
            worker_model: None,
            readiness: RosterVoiceReadiness::default(),
            asr: Vec::new(),
            text: Vec::new(),
            embedding: Vec::new(),
            lab_info: None,
            lab_active: Vec::new(),
            lab_routing: None,
            mode: Value::Null,
            speech_exe: None,
            speech_device: String::new(),
            moshi_dir: None,
            moshi_device: String::new(),
            asr_device: String::new(),
            nemotron_device: "auto".to_string(),
            language_for: None,
            dialog_backend: None,
            dir_for: None,
        }
    }
}

/// The snapshot `studioRoster()` returns: `{mode, apiVoices, models}`.
pub fn studio_roster(input: StudioRosterInput) -> Value {
    let StudioRosterInput {
        speech,
        benchmarks,
        voices,
        selected_voice,
        worker_device,
        worker_model,
        readiness,
        asr,
        text: mut text_rows,
        embedding,
        lab_info,
        lab_active,
        lab_routing,
        mode,
        speech_exe,
        speech_device,
        moshi_dir,
        moshi_device,
        asr_device,
        nemotron_device,
        language_for,
        dialog_backend,
        dir_for,
    } = input;
    let bench = if benchmarks.is_object() {
        benchmarks
    } else {
        json!({})
    };
    let mut all_models = voices.clone();
    if let Some(info) = &lab_info {
        all_models.push(lab_model_row(Some(info)));
    }
    let local_sources = local_voice_models(&all_models);
    let local_rows: Vec<Value> = local_sources
        .iter()
        .map(|model| {
            let (roster_id, voice_id) = roster_ids(model);
            voice_row(
                model,
                &roster_id,
                &voice_id,
                source_installed(model),
                source_runtime_ready(model),
                &selected_voice,
                worker_model.as_deref(),
                &bench,
                dir_for.as_ref(),
            )
        })
        .collect();
    let mut local_rows = local_rows;
    let speech_rows: Vec<Value> = speech.iter().map(speech_row).collect();
    let piper_ready = readiness
        .piper_exe
        .as_ref()
        .map(|exe| exe.is_file())
        .unwrap_or(false);
    let mut vox_rows = Vec::new();
    let mut fish_rows = Vec::new();
    let mut qwen_rows = Vec::new();
    let mut piper_rows = Vec::new();
    let mut kokoro_rows = Vec::new();
    let mut chatter_rows = Vec::new();
    for model in &voices {
        let id = text(model, "id").unwrap_or_default();
        if id == "voxcpm2" {
            let (roster_id, voice_id) = roster_ids(model);
            vox_rows.push(voice_row(
                model,
                &roster_id,
                &voice_id,
                source_installed(model),
                readiness.voxcpm2_runtime,
                &selected_voice,
                worker_model.as_deref(),
                &bench,
                dir_for.as_ref(),
            ));
        }
        if let Some(state) = readiness.fish.get(id) {
            fish_rows.push(fish_row(
                model,
                state,
                &selected_voice,
                worker_model.as_deref(),
                &bench,
                dir_for.as_ref(),
            ));
        }
        if id.starts_with("qwen-") {
            let (roster_id, voice_id) = roster_ids(model);
            let mut source = model.clone();
            if !readiness.qwen_runtime
                && let Some(object) = source.as_object_mut()
            {
                object.insert(
                    "support".into(),
                    json!({
                        "status": "experimental",
                        "reason": "Install the Qwen-TTS Python runtime to use this downloaded model.",
                    }),
                );
            }
            qwen_rows.push(voice_row(
                &source,
                &roster_id,
                &voice_id,
                source_installed(model),
                readiness.qwen_runtime,
                &selected_voice,
                worker_model.as_deref(),
                &bench,
                dir_for.as_ref(),
            ));
        }
        if id.starts_with("piper-") {
            let (roster_id, voice_id) = roster_ids(model);
            piper_rows.push(voice_row(
                model,
                &roster_id,
                &voice_id,
                source_installed(model),
                piper_ready,
                &selected_voice,
                worker_model.as_deref(),
                &bench,
                dir_for.as_ref(),
            ));
        }
        if id.starts_with("kokoro-") {
            let (roster_id, voice_id) = roster_ids(model);
            kokoro_rows.push(voice_row(
                model,
                &roster_id,
                &voice_id,
                source_installed(model),
                readiness.kokoro_runtime,
                &selected_voice,
                worker_model.as_deref(),
                &bench,
                dir_for.as_ref(),
            ));
        }
        if id == "chatterbox-turbo" {
            let (roster_id, voice_id) = roster_ids(model);
            chatter_rows.push(voice_row(
                model,
                &roster_id,
                &voice_id,
                source_installed(model),
                readiness.chatterbox_runtime,
                &selected_voice,
                worker_model.as_deref(),
                &bench,
                dir_for.as_ref(),
            ));
        }
    }
    if lab_info.is_some() && selected_voice == LAB_VOICE {
        if let Some(routing) = &lab_routing
            && let Some(row) = local_rows
                .iter_mut()
                .find(|row| text(row, "voiceId") == Some(LAB_VOICE))
        {
            let mut resources = row
                .get("resources")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if let Some(object) = resources.as_object_mut() {
                object.insert("labRouting".into(), routing.clone());
            }
            if let Some(object) = row.as_object_mut() {
                object.insert("resources".into(), resources);
            }
        }
    }
    if let Some(info) = &lab_info {
        for role in LAB_ROLES {
            if !lab_active.iter().any(|item| item == role) {
                continue;
            }
            for row in text_rows.iter_mut() {
                if text(row, "role") == Some(role)
                    && let Some(object) = row.as_object_mut()
                {
                    object.insert("active".into(), json!(false));
                }
            }
            let base = info.label.split(" · ").next().unwrap_or(&info.label);
            let label = format!("{base} · Shared");
            let languages = local_rows
                .iter()
                .find(|row| text(row, "voiceId") == Some(LAB_VOICE))
                .and_then(|row| row.get("languages").cloned())
                .unwrap_or_else(|| json!(["en", "de"]));
            text_rows.push(json!({
                "id": format!("lab-shared-{role}"),
                "role": role,
                "component": true,
                "active": true,
                "loaded": true,
                "installed": true,
                "runtimeReady": true,
                "manualSelection": true,
                "backend": "Kiku Lab",
                "deviceLabel": "CUDA",
                "label": label,
                "short": label,
                "pipelines": ["cascade"],
                "languages": languages,
                "vramEstimateMb": 0,
                "support": {
                    "status": "supported",
                    "reason": "Uses the active voice worker.",
                },
            }));
        }
    }
    let mut components = Vec::new();
    components.extend(asr);
    components.extend(vox_rows);
    components.extend(fish_rows);
    components.extend(local_rows);
    components.extend(qwen_rows);
    components.extend(piper_rows);
    components.extend(kokoro_rows);
    components.extend(chatter_rows);
    components.extend(text_rows);
    components.extend(embedding);
    let rows = merge_model_roster(speech_rows, components);
    let api_voices = active_api_voice(&voices, &selected_voice);
    let options = RuntimeRowOptions {
        speech_exe,
        moshi_dir,
        asr_device,
        speech_device,
        moshi_device,
        voice_device: worker_device,
        nemotron_device,
        language_for,
        dialog_backend,
        has_file: None,
    };
    json!({
        "mode": mode,
        "apiVoices": api_voices,
        "models": runtime_rows(rows, &options),
    })
}

/// Effective device/runtime fields from `recommendation-service.js`.
pub struct RuntimeRowOptions {
    pub speech_exe: Option<PathBuf>,
    pub moshi_dir: Option<PathBuf>,
    pub asr_device: String,
    pub speech_device: String,
    pub moshi_device: String,
    pub voice_device: Option<String>,
    pub nemotron_device: String,
    pub language_for: Option<LanguageFn>,
    pub dialog_backend: Option<DialogBackendFn>,
    pub has_file: Option<Arc<dyn Fn(&Path) -> bool + Send + Sync>>,
}

impl Default for RuntimeRowOptions {
    fn default() -> Self {
        Self {
            speech_exe: None,
            moshi_dir: None,
            asr_device: String::new(),
            speech_device: String::new(),
            moshi_device: String::new(),
            voice_device: None,
            nemotron_device: "auto".to_string(),
            language_for: None,
            dialog_backend: None,
            has_file: None,
        }
    }
}

fn cuda_device(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    value == "cuda"
        || value
            .strip_prefix("cuda:")
            .map(|rest| !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()))
            .unwrap_or(false)
}

fn cpu_device(value: &str) -> bool {
    value.eq_ignore_ascii_case("cpu")
}

fn set_vram(row: &mut Map<String, Value>, value: Value) {
    row.insert("vramEstimateMb".into(), value);
}

pub fn runtime_rows(rows: Vec<Value>, options: &RuntimeRowOptions) -> Vec<Value> {
    let has_file = |path: &Path| {
        options
            .has_file
            .as_ref()
            .map(|check| check(path))
            .unwrap_or_else(|| path.is_file())
    };
    let speech_ready = options
        .speech_exe
        .as_ref()
        .map(|path| has_file(path))
        .unwrap_or(false);
    let nemotron = options.nemotron_device.trim().to_ascii_lowercase();
    rows.into_iter()
        .map(|source| {
            let mut row = object(&source);
            let id = row
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let language = options
                .language_for
                .as_ref()
                .map(|language_for| language_for(&id))
                .unwrap_or_else(|| "auto".to_string());
            row.insert("language".into(), json!(language));
            let backend = row
                .get("backend")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let role = row
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let speech_like = backend == "speechcpp" || backend == "speech.cpp";
            if speech_like {
                row.insert("runtimeReady".into(), json!(speech_ready));
            }
            if backend == "moshi" {
                let tool = row
                    .get("tool")
                    .and_then(Value::as_str)
                    .unwrap_or("personaplex");
                let ready = options.moshi_dir.as_ref().is_some_and(|dir| {
                    has_file(&dir.join(format!("{tool}.exe")))
                });
                row.insert("runtimeReady".into(), json!(ready));
            }
            if speech_like || backend == "moshi" {
                let device = if backend == "moshi" {
                    &options.moshi_device
                } else {
                    &options.speech_device
                };
                let label = if device.trim().is_empty() {
                    "GPU".to_string()
                } else {
                    device.to_uppercase()
                };
                row.insert("deviceLabel".into(), json!(label));
                if label == "CPU" {
                    set_vram(&mut row, json!(0));
                }
            } else if role == "asr" {
                if backend == "nemotron-stream" {
                    let vram = if nemotron == "cpu" {
                        0.0
                    } else {
                        row.get("vramEstimateMb")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0)
                            .max(2350.0)
                    };
                    set_vram(&mut row, json!(vram as u64));
                    row.insert(
                        "deviceLabel".into(),
                        json!(if nemotron == "cpu" {
                            "CPU"
                        } else if nemotron == "cuda" {
                            "CUDA"
                        } else {
                            "Auto · CUDA budget"
                        }),
                    );
                } else if backend == "speech.cpp" {
                    let label = if options.asr_device.trim().is_empty() {
                        "CPU".to_string()
                    } else {
                        options.asr_device.to_uppercase()
                    };
                    row.insert("deviceLabel".into(), json!(label));
                    if label != "CPU"
                        && row
                            .get("vramEstimateMb")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0)
                            == 0.0
                    {
                        set_vram(&mut row, Value::Null);
                    }
                } else if backend == "transcribe.cpp" {
                    row.insert("deviceLabel".into(), json!("CPU"));
                }
            } else if role == "dialog" {
                let current = Value::Object(row.clone());
                let backend = options
                    .dialog_backend
                    .as_ref()
                    .map(|dialog_backend| dialog_backend(&current))
                    .unwrap_or_else(|| {
                        current
                            .get("backend")
                            .and_then(Value::as_str)
                            .unwrap_or("auto")
                            .to_string()
                    });
                let label = if backend.trim().is_empty() {
                    "AUTO".to_string()
                } else {
                    backend.to_uppercase()
                };
                row.insert("deviceLabel".into(), json!(label));
            } else if role == "tts" {
                let loaded = row.get("loaded").and_then(Value::as_bool).unwrap_or(false);
                let voice_device = options.voice_device.as_deref().unwrap_or_default();
                if loaded && cpu_device(voice_device) {
                    row.insert("deviceLabel".into(), json!("CPU"));
                    set_vram(&mut row, json!(0));
                } else if ["tts-voxcpm2", "tts-drama-3", "tts-s2-pro"].contains(&id.as_str()) {
                    row.insert("deviceLabel".into(), json!("CUDA"));
                } else if row.get("vramEstimateMb").and_then(Value::as_f64) == Some(0.0) {
                    row.insert("deviceLabel".into(), json!("CPU"));
                } else if id.starts_with("tts-qwen-") || id == "tts-chatterbox-turbo" {
                    row.insert(
                        "deviceLabel".into(),
                        json!(if loaded && cuda_device(voice_device) {
                            "CUDA"
                        } else {
                            "GPU preferred"
                        }),
                    );
                }
            }
            Value::Object(row)
        })
        .collect()
}

/// Catalog ids served by moshi.cpp (`personaplex`, `moshika`, `moshiko`).
pub fn moshi_supported_ids() -> Vec<&'static str> {
    speech_catalog()
        .iter()
        .filter(|model| model.backend.as_deref() == Some("moshi"))
        .map(|model| model.id.as_str())
        .collect()
}

/// moshi.cpp launch description. No process is started by this module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoshiLaunchPlan {
    pub id: String,
    pub tool: String,
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub model_dir: PathBuf,
    pub model_root: PathBuf,
    pub device: String,
    pub context: u64,
    pub quantize: Option<String>,
    pub label: String,
}

pub struct MoshiBackend {
    pub moshi_dir: PathBuf,
    pub models_root: PathBuf,
    pub device: String,
}

impl MoshiBackend {
    pub fn new(
        moshi_dir: impl Into<PathBuf>,
        models_root: impl Into<PathBuf>,
        device: impl Into<String>,
    ) -> Self {
        Self {
            moshi_dir: moshi_dir.into(),
            models_root: models_root.into(),
            device: device.into(),
        }
    }

    pub fn supported_ids(&self) -> Vec<&'static str> {
        moshi_supported_ids()
    }

    pub fn supports(&self, id: &str) -> bool {
        self.supported_ids().iter().any(|item| *item == id)
    }

    pub fn plan(&self, model: &Value) -> LabResult<MoshiLaunchPlan> {
        let id = text(model, "id").unwrap_or_default().to_string();
        let backend = text(model, "backend").unwrap_or_default();
        if backend != "moshi" {
            return fail(format!(
                "{id} is not a moshi.cpp model."
            ));
        }
        let tool = text(model, "tool").unwrap_or("personaplex").to_string();
        let exe = self.moshi_dir.join(format!("{tool}.exe"));
        if !exe.is_file() {
            return fail("The moshi.cpp runtime is missing. Run START.cmd to restore it.");
        }
        let Some(dir) = text(model, "dir") else {
            return fail(format!("The {id} model directory is missing."));
        };
        let model_dir = self.models_root.join(dir);
        if !model_dir.is_dir() {
            return fail(format!("Download {id} first."));
        }
        let root = text(model, "root").unwrap_or("moshi");
        let model_root = self.models_root.join(root);
        let context = integer(model, "context").unwrap_or(DEFAULT_MOSHI_CONTEXT);
        let device = if self.device.trim().is_empty() {
            "Vulkan0".to_string()
        } else {
            self.device.clone()
        };
        let quantize = text(model, "moshiQuantize").map(str::to_string);
        let mut args = vec![
            "-r".to_string(),
            model_root.to_string_lossy().into_owned(),
            "-m".to_string(),
            model_dir.to_string_lossy().into_owned(),
            "-c".to_string(),
            context.to_string(),
            "-d".to_string(),
            device.clone(),
        ];
        if let Some(quantize) = &quantize {
            args.push("-q".to_string());
            args.push(quantize.clone());
            args.push("-g".to_string());
        }
        Ok(MoshiLaunchPlan {
            id: id.clone(),
            tool,
            exe,
            args,
            model_dir,
            model_root,
            device,
            context,
            quantize,
            label: text(model, "label").unwrap_or(&id).to_string(),
        })
    }

    /// Start the moshi.cpp runtime described by the plan.
    pub fn launch(&self, plan: &MoshiLaunchPlan) -> LabResult<std::process::Child> {
        let mut command = std::process::Command::new(&plan.exe);
        command
            .args(&plan.args)
            .current_dir(&plan.model_root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit());
        command.env_clear();
        for (key, value) in crate::env::safe_child_env() {
            command.env(key, value);
        }
        command
            .spawn()
            .map_err(|error| LabError::new(format!("Could not start moshi.cpp: {error}")))
    }
}

/// PyTorch Haru launch description (legacy `haru-torch` id).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TorchLaunchPlan {
    pub id: String,
    pub python: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub model_dir: PathBuf,
    pub base_url: String,
    pub port: u16,
}

pub struct TorchBackend {
    pub root: PathBuf,
    pub python: PathBuf,
    pub port: u16,
}

impl TorchBackend {
    pub fn new(root: impl Into<PathBuf>, python: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            python: python.into(),
            port: TORCH_PORT,
        }
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn supported_ids(&self) -> &'static [&'static str] {
        TORCH_IDS
    }

    pub fn plan(&self, model: &Value) -> LabResult<TorchLaunchPlan> {
        let id = text(model, "id").unwrap_or_default().to_string();
        let backend = text(model, "backend").unwrap_or_default();
        if backend != "torch" && id != "haru-torch" {
            return fail(format!("{id} is not a PyTorch Haru model."));
        }
        if !self.python.is_file() {
            return fail(
                "The PyTorch Haru runtime is missing. Install its Python environment or switch to a GGUF quantization.",
            );
        }
        let dir = text(model, "dir").unwrap_or("Haru-4B-torch");
        let model_dir = self.root.join("models").join(dir);
        if !model_dir.is_dir() {
            return fail("Download the PyTorch Haru model first.");
        }
        let base_url = format!("http://127.0.0.1:{}", self.port);
        let args = vec![
            "-u".to_string(),
            "-m".to_string(),
            "haru.server".to_string(),
            "--model".to_string(),
            model_dir.to_string_lossy().into_owned(),
            "--device".to_string(),
            "cuda".to_string(),
            "--host".to_string(),
            "127.0.0.1".to_string(),
            "--port".to_string(),
            self.port.to_string(),
            "--codec-backend".to_string(),
            "torch".to_string(),
            "--max-sessions".to_string(),
            "1".to_string(),
        ];
        Ok(TorchLaunchPlan {
            id,
            python: self.python.clone(),
            args,
            cwd: self.root.clone(),
            model_dir,
            base_url,
            port: self.port,
        })
    }

    /// Start the PyTorch Haru server described by the plan.
    pub fn launch(&self, plan: &TorchLaunchPlan) -> LabResult<std::process::Child> {
        let mut command = std::process::Command::new(&plan.python);
        command
            .args(&plan.args)
            .current_dir(&plan.cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit());
        command.env_clear();
        for (key, value) in crate::env::safe_child_env() {
            command.env(key, value);
        }
        command
            .spawn()
            .map_err(|error| LabError::new(format!("Could not start the PyTorch Haru server: {error}")))
    }
}

/// Descriptor JSON for one catalog row, with a plan or a precise error.
pub fn backend_descriptor(
    model: &Value,
    moshi: Option<&MoshiBackend>,
    torch: Option<&TorchBackend>,
) -> Value {
    let id = text(model, "id").unwrap_or_default();
    let backend = text(model, "backend").unwrap_or_default();
    match backend {
        "moshi" => match moshi.map(|backend| backend.plan(model)) {
            Some(Ok(plan)) => json!({
                "id": id,
                "backend": backend,
                "supported": true,
                "status": "planned",
                "exe": plan.exe,
                "args": plan.args,
                "device": plan.device,
                "notPorted": false,
            }),
            Some(Err(error)) => json!({
                "id": id,
                "backend": backend,
                "supported": false,
                "status": "error",
                "error": error.message(),
            }),
            None => json!({
                "id": id,
                "backend": backend,
                "supported": false,
                "status": "error",
                "error": "No moshi.cpp runtime directory was configured.",
            }),
        },
        "torch" => match torch.map(|backend| backend.plan(model)) {
            Some(Ok(plan)) => json!({
                "id": id,
                "backend": backend,
                "supported": true,
                "status": "planned",
                "python": plan.python,
                "args": plan.args,
                "baseUrl": plan.base_url,
                "notPorted": false,
            }),
            Some(Err(error)) => json!({
                "id": id,
                "backend": backend,
                "supported": false,
                "status": "error",
                "error": error.message(),
            }),
            None => json!({
                "id": id,
                "backend": backend,
                "supported": false,
                "status": "error",
                "error": "No PyTorch Haru runtime was configured.",
            }),
        },
        other => json!({
            "id": id,
            "backend": other,
            "supported": false,
            "status": "not-ported",
            "error": format!("The {other} backend is not ported to the Rust runtime yet."),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn quiet_pick(voice: &str) -> Value {
        json!({"model": "echo", "voice": voice, "budget": "4"})
    }

    struct TestVoice {
        roles: Mutex<Vec<String>>,
        pick: Mutex<Value>,
        worker: Mutex<Option<String>>,
        device: Mutex<Option<String>>,
        verified: Mutex<Vec<String>>,
        warm: Mutex<bool>,
        chat_ok: Mutex<bool>,
        chats: AtomicUsize,
    }

    impl TestVoice {
        fn new(roles: &[&str], pick: Value, warm: bool) -> Self {
            Self {
                roles: Mutex::new(roles.iter().map(|role| role.to_string()).collect()),
                pick: Mutex::new(pick),
                worker: Mutex::new(None),
                device: Mutex::new(None),
                verified: Mutex::new(roles.iter().map(|role| role.to_string()).collect()),
                warm: Mutex::new(warm),
                chat_ok: Mutex::new(true),
                chats: AtomicUsize::new(0),
            }
        }

        fn set_roles(&self, roles: &[&str]) {
            *self.roles.lock().unwrap() = roles.iter().map(|role| role.to_string()).collect();
            *self.verified.lock().unwrap() = roles.iter().map(|role| role.to_string()).collect();
        }

        fn set_pick(&self, pick: Value) {
            *self.pick.lock().unwrap() = pick;
        }

        fn set_chat_ok(&self, ok: bool) {
            *self.chat_ok.lock().unwrap() = ok;
        }

        fn chats(&self) -> usize {
            self.chats.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl LabVoiceHost for TestVoice {
        fn lab_roles(&self) -> Vec<String> {
            self.roles.lock().unwrap().clone()
        }

        fn lab_pick(&self) -> Value {
            self.pick.lock().unwrap().clone()
        }

        fn worker(&self) -> Option<String> {
            self.worker.lock().unwrap().clone()
        }

        fn worker_device(&self) -> Option<String> {
            self.device.lock().unwrap().clone()
        }

        fn lab_verified(&self) -> Vec<String> {
            self.verified.lock().unwrap().clone()
        }

        async fn warm_lab(&self, _cancel: &CancellationToken) -> bool {
            if *self.warm.lock().unwrap() {
                *self.worker.lock().unwrap() = Some("worker-1".to_string());
                *self.device.lock().unwrap() = Some("cuda".to_string());
                true
            } else {
                false
            }
        }

        async fn lab_chat(
            &self,
            _worker: &str,
            _role: &str,
            _body: &Value,
            _cancel: &CancellationToken,
        ) -> LabResult<String> {
            self.chats.fetch_add(1, Ordering::SeqCst);
            Ok(if *self.chat_ok.lock().unwrap() {
                "{\"ok\":true}".to_string()
            } else {
                "{\"ok\":false}".to_string()
            })
        }
    }

    struct TestText {
        running: Mutex<BTreeMap<String, bool>>,
        selected: Mutex<BTreeMap<String, String>>,
        actions: Mutex<Vec<String>>,
    }

    impl TestText {
        fn new(rows: &[(&str, &str)]) -> Self {
            let mut running = BTreeMap::new();
            let mut selected = BTreeMap::new();
            for (role, id) in rows {
                running.insert(role.to_string(), true);
                selected.insert(role.to_string(), id.to_string());
            }
            Self {
                running: Mutex::new(running),
                selected: Mutex::new(selected),
                actions: Mutex::new(Vec::new()),
            }
        }

        fn actions(&self) -> Vec<String> {
            self.actions.lock().unwrap().clone()
        }

        fn loaded(&self) -> Vec<String> {
            self.actions()
                .into_iter()
                .filter(|action| action.starts_with("load "))
                .map(|action| action[5..].to_string())
                .collect()
        }
    }

    #[async_trait]
    impl TextRoleHost for TestText {
        fn running(&self, role: &str) -> bool {
            *self.running.lock().unwrap().get(role).unwrap_or(&false)
        }

        fn selected(&self, role: &str) -> Option<String> {
            self.selected.lock().unwrap().get(role).cloned()
        }

        async fn unload(&self, role: &str) -> LabResult<()> {
            self.actions.lock().unwrap().push(format!("stop {role}"));
            self.running.lock().unwrap().insert(role.to_string(), false);
            Ok(())
        }

        async fn load(&self, id: &str) -> LabResult<()> {
            self.actions.lock().unwrap().push(format!("load {id}"));
            let selected = self.selected.lock().unwrap().clone();
            for (role, chosen) in selected {
                if chosen == id {
                    self.running.lock().unwrap().insert(role, true);
                }
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn backbone_shares_verified_roles_and_restores_dedicated_models() {
        let voice = Arc::new(TestVoice::new(
            &["dialog", "brain"],
            quiet_pick("1"),
            true,
        ));
        let text = Arc::new(TestText::new(&[("dialog", "chat"), ("brain", "memory")]));
        let mux = LabBackbone::new(voice.clone(), text.clone());
        assert_eq!(mux.status()["dialog"], "fallback");
        assert!(mux.supported().len() == 2);
        mux.sync(false).await.unwrap();
        assert_eq!(mux.status()["dialog"], "shared");
        assert_eq!(mux.status()["brain"], "shared");
        assert!(mux.active("dialog"));
        assert!(mux.active("brain"));
        assert_eq!(mux.route_count(), 2);
        assert_eq!(text.actions(), vec!["stop dialog", "stop brain"]);
        assert!(text.loaded().is_empty());
        voice.set_roles(&[]);
        voice.set_pick(quiet_pick("2"));
        assert!(!mux.active("dialog"));
        mux.sync(true).await.unwrap();
        assert_eq!(mux.route_count(), 0);
        assert_eq!(text.loaded(), vec!["chat", "memory"]);
        mux.close().await;
        assert!(mux.is_closed());
        assert_eq!(mux.route_count(), 0);
    }

    #[tokio::test]
    async fn failed_verification_restores_only_the_displaced_model() {
        let voice = Arc::new(TestVoice::new(&["dialog"], quiet_pick("1"), true));
        voice.set_chat_ok(false);
        let text = Arc::new(TestText::new(&[("dialog", "chat"), ("brain", "memory")]));
        let mux = LabBackbone::new(voice.clone(), text.clone());
        mux.sync(false).await.unwrap();
        assert_eq!(text.actions(), vec!["stop dialog", "load chat"]);
        assert_eq!(mux.status()["dialog"], "fallback");
        assert_eq!(mux.status()["brain"], "dedicated");
        assert_eq!(mux.route_count(), 0);
        assert_eq!(voice.chats(), 1);
        mux.close().await;
    }

    #[tokio::test]
    async fn external_roles_are_never_displaced() {
        let voice = Arc::new(TestVoice::new(
            &["dialog", "brain"],
            quiet_pick("1"),
            true,
        ));
        let text = Arc::new(TestText::new(&[]));
        let mux = LabBackbone::with_options(
            voice.clone(),
            text.clone(),
            false,
            true,
            BTreeMap::new(),
        );
        assert_eq!(mux.status()["dialog"], "pending");
        assert_eq!(mux.status()["brain"], "external");
        mux.sync(false).await.unwrap();
        assert_eq!(mux.status()["dialog"], "shared");
        assert_eq!(mux.status()["brain"], "external");
        assert_eq!(mux.route_count(), 1);
        assert!(text.actions().is_empty());
        mux.close().await;
    }

    #[tokio::test]
    async fn a_voice_without_verified_roles_never_displaces_a_model() {
        let voice = Arc::new(TestVoice::new(&[], quiet_pick("1"), false));
        let text = Arc::new(TestText::new(&[("dialog", "chat")]));
        let mux = LabBackbone::new(voice.clone(), text.clone());
        mux.sync(false).await.unwrap();
        assert_eq!(mux.route_count(), 0);
        assert!(text.actions().is_empty());
        assert_eq!(voice.chats(), 0);
        mux.close().await;
    }

    fn write_json(path: &Path, value: &Value) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_string(value).unwrap()).unwrap();
    }

    fn echo_entry() -> Value {
        json!({
            "id": "echo",
            "name": "Kiku Echo",
            "ready": true,
            "calls": true,
            "kind": "voice",
            "reference": true,
            "customReference": false,
            "presets": [{"id": "1", "name": "Warm"}],
            "sharedRoles": ["dialog"],
            "budget": true,
        })
    }

    fn lab_fixture(entry: Value) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Kiku").join("Lab");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("call.py"), "").unwrap();
        let python = dir.path().join("python.exe");
        std::fs::write(&python, "").unwrap();
        write_json(&folder.join("catalog.json"), &json!({"models": [entry]}));
        (dir, folder, python)
    }

    #[test]
    fn lab_spec_reads_preset_roles_vram_and_worker_command() {
        let (_dir, folder, python) = lab_fixture(echo_entry());
        let pick = quiet_pick("1");
        let info = lab_voice_in(&folder, Some(&pick), &python).unwrap();
        assert_eq!(info.name, "Kiku Lab");
        assert_eq!(info.label, "Kiku Echo · Warm · 4 GiB");
        assert_eq!(info.vram_estimate_mb, Some(4096));
        assert_eq!(info.roles, vec!["dialog"]);
        assert_eq!(
            info.selection,
            LabSelection {
                model: "echo".to_string(),
                voice: "1".to_string(),
                budget: "4".to_string(),
            }
        );
        assert_eq!(info.args[0], "-I");
        assert_eq!(info.args[1], "-B");
        assert_eq!(info.args[2], folder.join("call.py").to_string_lossy());
        assert_eq!(&info.args[3..], &["echo", "1", "4"]);
        let command = lab_command(&info);
        assert_eq!(command.program, python);
        assert_eq!(
            &command.args[..4],
            &[
                "-u".to_string(),
                "-I".to_string(),
                "-B".to_string(),
                folder.join("call.py").to_string_lossy().into_owned(),
            ]
        );
        assert!(command.env.keys().all(|key| lab_env_key_allowed(key)));
    }

    #[test]
    fn lab_reference_revision_hashes_metadata_without_exposing_it() {
        let mut entry = echo_entry();
        entry["customReference"] = json!(true);
        let (dir, folder, python) = lab_fixture(entry);
        let reference = format!("ref-{}", "a".repeat(32));
        let bank = folder.join("references").join(&reference);
        std::fs::create_dir_all(&bank).unwrap();
        std::fs::write(bank.join("codes.npy"), "").unwrap();
        write_json(
            &bank.join("metadata.json"),
            &json!({
                "id": reference,
                "name": "Sample",
                "sha256": "abc",
                "transcript": "private words",
            }),
        );
        let mut pick = quiet_pick(&reference);
        pick["voice"] = json!(reference);
        let info = lab_voice_in(&folder, Some(&pick), &python).unwrap();
        assert_eq!(info.label, "Kiku Echo · Sample · 4 GiB");
        assert_eq!(info.revision.len(), 64);
        assert!(info.revision.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert!(!info.label.contains("private"));
        assert_eq!(dir.path(), folder.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn lab_selection_rejects_unlisted_or_incomplete_picks() {
        let (_dir, folder, python) = lab_fixture(echo_entry());
        for broken in [
            json!({"model": "echo", "voice": "1", "budget": "16"}),
            json!({"model": "../clip", "voice": "1", "budget": "4"}),
            json!({"model": "text", "voice": "1", "budget": "4"}),
            json!({"model": "echo", "voice": "4", "budget": "4"}),
            json!({"model": "echo", "voice": "1"}),
        ] {
            assert!(lab_voice_in(&folder, Some(&broken), &python).is_err());
        }
        let mut false_entry = echo_entry();
        false_entry["ready"] = json!(false);
        let (_dir, folder, python) = lab_fixture(false_entry);
        assert!(lab_voice_in(&folder, Some(&quiet_pick("1")), &python).is_err());
        std::fs::remove_file(folder.join("call.py")).unwrap();
        assert!(lab_voice_in(&folder, Some(&quiet_pick("1")), &python).is_err());
    }

    #[test]
    fn lab_model_row_and_local_voice_models_carry_lab_metadata() {
        let info = LabInfo {
            name: "Kiku Lab".to_string(),
            vram_estimate_mb: Some(4096),
            revision: String::new(),
            roles: vec!["dialog".to_string()],
            python: PathBuf::from("python.exe"),
            args: Vec::new(),
            label: "Kiku Echo · Warm · 4 GiB".to_string(),
            selection: LabSelection {
                model: "echo".to_string(),
                voice: "1".to_string(),
                budget: "4".to_string(),
            },
            script: PathBuf::from("call.py"),
        };
        let row = lab_model_row(Some(&info));
        assert_eq!(row["id"], LAB_VOICE);
        assert_eq!(row["vramEstimateMb"], 4096);
        assert_eq!(row["available"], true);
        let rows = local_voice_models(&[row]);
        let lab = rows.iter().find(|row| row["id"] == "tts-kiku-lab").unwrap();
        assert_eq!(lab["voiceId"], LAB_VOICE);
        assert_eq!(lab["backend"], "Kiku Lab");
        assert_eq!(lab["deviceLabel"], "CUDA");
        assert_eq!(lab["manualSelection"], true);
        assert_eq!(lab["vramEstimateMb"], 4096);
        assert_eq!(lab["capabilities"]["voiceCloning"], true);
        assert_eq!(lab["installed"], true);
        assert_eq!(lab["support"]["status"], "supported");
        let unavailable = lab_model_row(None);
        assert_eq!(unavailable["label"], "Kiku Lab (unavailable)");
        assert_eq!(unavailable["vramEstimateMb"], Value::Null);
    }

    fn roster_voices() -> Vec<Value> {
        vec![
            json!({
                "id": "amy", "label": "Amy", "detail": "English (US) · Piper · female",
                "reference": false, "languages": ["en"], "available": true,
                "configurationIssue": "",
            }),
            json!({
                "id": "voxcpm2", "label": "VoxCPM2", "detail": "CUDA · Voice Design",
                "reference": true, "downloadId": "tts-voxcpm2", "languages": ["de", "en"],
                "available": true, "configurationIssue": "",
            }),
            json!({
                "id": "qwen-0.6b", "label": "Qwen3-TTS 0.6B Base", "detail": "Multilingual",
                "reference": true, "downloadId": "tts-qwen-0.6b", "languages": ["de", "en"],
                "available": false, "support": {"status": "experimental", "reason": "Official."},
                "configurationIssue": "Add and select a reference recording for this model.",
            }),
            json!({
                "id": "api-fish", "label": "Fish Audio", "detail": "Online · English and German",
                "languages": ["en", "de"], "available": true, "configurationIssue": "",
                "api": {"model": "s1"},
            }),
        ]
    }

    fn roster_lab_info() -> LabInfo {
        LabInfo {
            name: "Kiku Lab".to_string(),
            vram_estimate_mb: Some(4096),
            revision: String::new(),
            roles: vec!["dialog".to_string()],
            python: PathBuf::from("python.exe"),
            args: Vec::new(),
            label: "Kiku Echo · Warm · 4 GiB".to_string(),
            selection: LabSelection {
                model: "echo".to_string(),
                voice: "1".to_string(),
                budget: "4".to_string(),
            },
            script: PathBuf::from("call.py"),
        }
    }

    #[test]
    fn studio_roster_merges_components_and_marks_shared_lab_roles() {
        let input = StudioRosterInput {
            speech: vec![json!({
                "id": "haru-q6", "label": "Haru-4B Q6_K", "short": "Haru Q6",
                "backend": "speechcpp", "tool": null, "languages": ["de"],
                "installed": true, "active": true, "loaded": true,
                "vramEstimateMb": 8200, "pipelines": ["semi-full-duplex"],
                "support": {"status": "supported", "reason": "speech.cpp"},
                "license": "Apache-2.0",
            })],
            benchmarks: json!({"tts-amy": {"wallSec": 1.0}}),
            voices: roster_voices(),
            selected_voice: LAB_VOICE.to_string(),
            worker_device: Some("cuda".to_string()),
            worker_model: Some(LAB_VOICE.to_string()),
            readiness: RosterVoiceReadiness {
                voxcpm2_runtime: true,
                qwen_runtime: false,
                piper_exe: Some(PathBuf::from("missing-piper.exe")),
                kokoro_runtime: false,
                chatterbox_runtime: false,
                fish: BTreeMap::new(),
            },
            asr: vec![json!({
                "id": "asr-nemotron35-stream", "role": "asr", "backend": "nemotron-stream",
                "vramEstimateMb": 2200, "installed": true,
            })],
            text: vec![json!({
                "id": "dialog-qwen", "role": "dialog", "backend": "cuda",
                "active": true, "installed": true,
            })],
            embedding: vec![json!({"id": "embedding-e5-small", "role": "embedding"})],
            lab_info: Some(roster_lab_info()),
            lab_active: vec!["dialog".to_string()],
            lab_routing: Some(json!({"dialog": "shared", "brain": "dedicated"})),
            mode: json!("de"),
            speech_exe: None,
            speech_device: "vulkan".to_string(),
            moshi_dir: None,
            moshi_device: "Vulkan0".to_string(),
            asr_device: "cpu".to_string(),
            nemotron_device: "cuda".to_string(),
            language_for: Some(Arc::new(|_| "de".to_string())),
            dialog_backend: Some(Arc::new(|row| {
                row.get("backend").and_then(Value::as_str).unwrap_or("auto").to_string()
            })),
            dir_for: None,
        };
        let roster = studio_roster(input);
        assert_eq!(roster["mode"], "de");
        assert_eq!(roster["apiVoices"].as_array().unwrap().len(), 0);
        let models = roster["models"].as_array().unwrap();
        let find = |id: &str| {
            models
                .iter()
                .find(|row| row["id"] == id)
                .cloned()
                .unwrap()
        };
        assert_eq!(find("tts-amy")["active"], false);
        assert_eq!(find("tts-amy")["installed"], true);
        assert_eq!(find("tts-amy")["benchmark"]["wallSec"], 1.0);
        assert_eq!(find("tts-voxcpm2")["deviceLabel"], "CUDA");
        assert_eq!(find("tts-qwen-0.6b")["runtimeReady"], false);
        assert_eq!(
            find("tts-qwen-0.6b")["support"]["reason"],
            "Install the Qwen-TTS Python runtime to use this downloaded model."
        );
        assert_eq!(
            find("tts-kiku-lab")["resources"]["labRouting"]["dialog"],
            "shared"
        );
        assert_eq!(find("dialog-qwen")["active"], false);
        let shared = find("lab-shared-dialog");
        assert_eq!(shared["active"], true);
        assert_eq!(shared["backend"], "Kiku Lab");
        assert_eq!(shared["label"], "Kiku Echo · Shared");
        assert_eq!(find("asr-nemotron35-stream")["deviceLabel"], "CUDA");
        assert_eq!(find("asr-nemotron35-stream")["vramEstimateMb"], 2350);
        assert_eq!(find("haru-q6")["runtimeReady"], false);
        assert_eq!(find("haru-q6")["deviceLabel"], "VULKAN");
        assert_eq!(find("haru-q6")["language"], "de");
    }

    #[test]
    fn local_voice_and_api_rows_match_the_studio_shapes() {
        let voices = roster_voices();
        let local = local_voice_models(&voices);
        let amy = local.iter().find(|row| row["id"] == "tts-amy").unwrap();
        assert_eq!(amy["voiceId"], "amy");
        assert_eq!(amy["backend"], "Piper");
        assert_eq!(amy["pipelines"], json!(["cascade"]));
        assert_eq!(amy["capabilities"]["voiceCloning"], false);
        let api = active_api_voice(&voices, "api-fish");
        assert_eq!(api.len(), 1);
        assert_eq!(api[0]["id"], "tts-api-fish");
        assert_eq!(api[0]["label"], "Fish Audio · s1");
        assert_eq!(api[0]["deviceLabel"], "API");
        assert_eq!(api[0]["active"], true);
        assert_eq!(api[0]["support"]["status"], "supported");
        assert!(active_api_voice(&voices, "amy").is_empty());
    }

    #[test]
    fn runtime_rows_install_effective_device_labels() {
        let dir = tempfile::tempdir().unwrap();
        let speech = dir.path().join("speech.exe");
        std::fs::write(&speech, "").unwrap();
        let moshi = dir.path().join("moshi");
        std::fs::create_dir_all(&moshi).unwrap();
        std::fs::write(moshi.join("personaplex.exe"), "").unwrap();
        let rows = vec![
            json!({"id": "haru-q6", "backend": "speechcpp", "role": "s2s"}),
            json!({"id": "personaplex", "backend": "moshi", "tool": "personaplex", "role": "s2s"}),
            json!({"id": "asr-nemotron35-stream", "backend": "nemotron-stream", "role": "asr", "vramEstimateMb": 2200}),
            json!({"id": "asr-speech", "backend": "speech.cpp", "role": "asr"}),
            json!({"id": "dialog-qwen", "backend": "cuda", "role": "dialog"}),
            json!({"id": "tts-voxcpm2", "role": "tts", "vramEstimateMb": 6656}),
            json!({"id": "tts-amy", "role": "tts", "vramEstimateMb": 0}),
            json!({"id": "tts-qwen-0.6b", "role": "tts", "vramEstimateMb": 3072, "loaded": true}),
        ];
        let options = RuntimeRowOptions {
            speech_exe: Some(speech),
            moshi_dir: Some(moshi),
            asr_device: "cpu".to_string(),
            speech_device: "vulkan".to_string(),
            moshi_device: "Vulkan0".to_string(),
            voice_device: Some("cuda:0".to_string()),
            nemotron_device: "cuda".to_string(),
            language_for: Some(Arc::new(|id| format!("lang-{id}"))),
            dialog_backend: Some(Arc::new(|row| {
                row.get("backend").and_then(Value::as_str).unwrap_or("auto").to_string()
            })),
            has_file: None,
        };
        let rows = runtime_rows(rows, &options);
        let find = |id: &str| rows.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(find("haru-q6")["runtimeReady"], true);
        assert_eq!(find("haru-q6")["deviceLabel"], "VULKAN");
        assert_eq!(find("haru-q6")["language"], "lang-haru-q6");
        assert_eq!(find("personaplex")["runtimeReady"], true);
        assert_eq!(find("personaplex")["deviceLabel"], "VULKAN0");
        assert_eq!(find("asr-nemotron35-stream")["deviceLabel"], "CUDA");
        assert_eq!(find("asr-nemotron35-stream")["vramEstimateMb"], 2350);
        assert_eq!(find("asr-speech")["deviceLabel"], "VULKAN");
        assert_eq!(find("dialog-qwen")["deviceLabel"], "CUDA");
        assert_eq!(find("tts-voxcpm2")["deviceLabel"], "CUDA");
        assert_eq!(find("tts-amy")["deviceLabel"], "CPU");
        assert_eq!(find("tts-qwen-0.6b")["deviceLabel"], "CUDA");
    }

    #[test]
    fn moshi_descriptor_plans_and_refuses_to_launch() {
        let dir = tempfile::tempdir().unwrap();
        let moshi = dir.path().join("moshi-runtime");
        std::fs::create_dir_all(&moshi).unwrap();
        std::fs::write(moshi.join("personaplex.exe"), "").unwrap();
        let models_root = dir.path().join("models");
        std::fs::create_dir_all(
            models_root
                .join("moshi")
                .join("Codes4Fun")
                .join("personaplex-7b-v1-q4_k-GGUF"),
        )
        .unwrap();
        let model = serde_json::to_value(
            speech_catalog()
                .iter()
                .find(|model| model.id == "personaplex")
                .unwrap(),
        )
        .unwrap();
        let backend = MoshiBackend::new(&moshi, &models_root, "Vulkan0");
        let plan = backend.plan(&model).unwrap();
        assert_eq!(plan.tool, "personaplex");
        assert_eq!(plan.context, 1000);
        assert_eq!(plan.args[0], "-r");
        assert_eq!(plan.args[2], "-m");
        assert_eq!(plan.args[4], "-c");
        assert_eq!(plan.args[5], "1000");
        assert_eq!(plan.args[6], "-d");
        assert_eq!(plan.args[7], "Vulkan0");
        assert!(backend.supports("personaplex"));
        assert!(moshi_supported_ids().contains(&"moshika"));
        assert!(moshi_supported_ids().contains(&"moshiko"));
        assert!(!moshi_supported_ids().contains(&"haru-q6"));
        assert!(backend.launch(&plan).is_err());
        let missing = MoshiBackend::new(dir.path().join("absent"), &models_root, "Vulkan0");
        let error = missing.plan(&model).unwrap_err();
        assert!(error.message().contains("moshi.cpp runtime is missing"));
    }

    #[test]
    fn torch_descriptor_plans_and_refuses_to_launch() {
        let dir = tempfile::tempdir().unwrap();
        let python = dir.path().join("python.exe");
        std::fs::write(&python, "").unwrap();
        std::fs::create_dir_all(dir.path().join("models").join("Haru-4B-torch")).unwrap();
        let model = json!({"id": "haru-torch", "backend": "torch", "dir": "Haru-4B-torch"});
        let backend = TorchBackend::new(dir.path(), &python);
        let plan = backend.plan(&model).unwrap();
        assert_eq!(&plan.args[0..3], &["-u", "-m", "haru.server"]);
        assert_eq!(plan.args[4], dir.path().join("models").join("Haru-4B-torch").to_string_lossy());
        assert_eq!(plan.base_url, "http://127.0.0.1:8998");
        assert_eq!(plan.port, 8998);
        assert_eq!(backend.supported_ids(), TORCH_IDS);
        assert!(backend.launch(&plan).is_err());
        let missing = TorchBackend::new(dir.path(), dir.path().join("missing-python.exe"));
        let error = missing.plan(&model).unwrap_err();
        assert!(error.message().contains("PyTorch Haru runtime is missing"));
        let descriptor = backend_descriptor(&model, None, Some(&backend));
        assert_eq!(descriptor["status"], "planned");
        assert_eq!(descriptor["notPorted"], false);
    }
}
