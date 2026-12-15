//! Local speech-model lifecycle: catalog checks, installs and the speech.cpp worker.
//!
//! Ported from `src/models/manager.js`, `src/speech-worker.js`,
//! `src/model-jobs.js`, `src/model-resident.js`, `src/model-unload.js` and
//! `src/models/gpu.js`.
//!
//! The catalog module is a separate port. To avoid coupling this module to an
//! unfinished API, every model descriptor is handled as a `serde_json::Value`
//! with the field names from `src/models/catalog.js` (`id`, `label`, `short`,
//! `backend`, `dir`, `files`, `support.status`, ...). Helpers in this file read
//! the same fields the JavaScript implementation reads.
//!
//! Deliberately not ported here:
//! - the Moshi and Torch backends (`src/models/moshi.js`, `src/models/torch.js`);
//!   their loader returns an explicit "not ported" error so no JavaScript or
//!   Python fallback is ever needed at runtime.
//! - the moshi.cpp Windows-zip runtime installer.
//! - `model-resident.js` process ownership for ASR/TTS/embedding workers and
//!   live-call pausing; only its job/status serialization and GPU-process parser
//!   live here. Those workers belong to their own modules.
//! - the control-API PowerShell unload helper and port probing.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine as _;
use futures_util::future::BoxFuture;
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Constants shared with the JavaScript runtime.
// ---------------------------------------------------------------------------

/// The only shipped full-duplex speech model.
pub const DEFAULT_S2S_MODEL_ID: &str = "haru-q6";
/// speech.cpp worker protocol version (`speech-worker.js`).
pub const SPEECH_PROTOCOL: u64 = 4;
/// Accepted speech.cpp version prefix.
pub const SPEECH_VERSION_PREFIX: &str = "0.12.";
/// PCM sample rate the worker exchanges.
pub const SPEECH_RATE: u32 = 24_000;
/// Samples per worker frame.
pub const SPEECH_FRAME_SAMPLES: usize = 3_200;
/// Bytes per worker frame (16-bit mono PCM).
pub const SPEECH_FRAME_BYTES: usize = 6_400;
/// Old model ids that were retired in favour of `haru-q6`.
pub const RETIRED_S2S_IDS: &[&str] = &["haru-q4", "haru-q5", "haru-q8", "haru-torch"];

const MAX_WORKER_LINE: usize = 1024 * 1024;
const MAX_VOICE_WAV: usize = 10 * 1024 * 1024;
const MAX_JOB_ERROR: usize = 300;
const HF_BASE: &str = "https://huggingface.co";

// ---------------------------------------------------------------------------
// Errors, logging and progress.
// ---------------------------------------------------------------------------

/// A user-facing model error. `rolled_back` mirrors the JavaScript `UserError`
/// flag set when a failed activation restored the previous model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelError {
    message: String,
    rolled_back: bool,
    code: Option<String>,
    option: Option<String>,
}

impl ModelError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            rolled_back: false,
            code: None,
            option: None,
        }
    }

    pub fn with_rolled_back(mut self, rolled_back: bool) -> Self {
        self.rolled_back = rolled_back;
        self
    }

    pub fn with_protocol(mut self, code: Option<String>, option: Option<String>) -> Self {
        self.code = code;
        self.option = option;
        self
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn rolled_back(&self) -> bool {
        self.rolled_back
    }

    /// speech.cpp error code, when the error came from a worker response.
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    /// speech.cpp error option, when present.
    pub fn option(&self) -> Option<&str> {
        self.option.as_deref()
    }
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ModelError {}

impl From<std::io::Error> for ModelError {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl From<serde_json::Error> for ModelError {
    fn from(error: serde_json::Error) -> Self {
        Self::new(format!("Invalid JSON: {error}"))
    }
}

pub type ModelResult<T> = std::result::Result<T, ModelError>;

/// Sink for the manager's `[Models]`/worker diagnostics.
pub type LogSink = Arc<dyn Fn(&str) + Send + Sync>;

/// Sink for install/load progress objects (field names match the JS callbacks).
pub type ProgressSink = Arc<dyn Fn(Value) + Send + Sync>;

pub fn stderr_log() -> LogSink {
    Arc::new(|line| eprintln!("{line}"))
}

pub fn noop_log() -> LogSink {
    Arc::new(|_| {})
}

fn emit(progress: Option<&ProgressSink>, value: Value) {
    if let Some(progress) = progress {
        progress(value);
    }
}

/// `fmtMb` from manager.js: input is MiB, output is GiB with one decimal.
pub fn fmt_mb(mib: f64) -> String {
    if mib.is_finite() {
        format!("{:.1} GiB", mib / 1024.0)
    } else {
        "unknown".to_string()
    }
}

// ---------------------------------------------------------------------------
// Small JSON helpers for model descriptors.
// ---------------------------------------------------------------------------

pub fn model_id(model: &Value) -> &str {
    model.get("id").and_then(Value::as_str).unwrap_or("")
}

pub fn model_label(model: &Value) -> &str {
    model.get("label").and_then(Value::as_str).unwrap_or("")
}

fn model_short(model: &Value) -> &str {
    model
        .get("short")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| model_label(model))
}

fn model_backend(model: &Value) -> &str {
    model.get("backend").and_then(Value::as_str).unwrap_or("")
}

fn model_dir_name(model: &Value) -> Option<&str> {
    model.get("dir").and_then(Value::as_str).filter(|value| !value.is_empty())
}

pub fn model_files(model: &Value) -> Vec<Value> {
    model
        .get("files")
        .and_then(Value::as_array)
        .map(|files| files.to_vec())
        .unwrap_or_default()
}

fn file_name(file: &Value) -> &str {
    file.get("name").and_then(Value::as_str).unwrap_or("")
}

fn file_size(file: &Value) -> Option<u64> {
    file.get("size").and_then(Value::as_u64).filter(|size| *size > 0)
}

fn file_sha256(file: &Value) -> Option<&str> {
    file
        .get("sha256")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

fn file_remote(file: &Value) -> Option<&str> {
    file
        .get("remote")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

fn file_repo(file: &Value) -> Option<&str> {
    file
        .get("repo")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

fn support_status(model: &Value) -> &str {
    model
        .pointer("/support/status")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn support_reason(model: &Value) -> &str {
    model
        .pointer("/support/reason")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// `isUsable` from catalog.js.
pub fn is_usable(model: &Value) -> bool {
    matches!(support_status(model), "supported" | "experimental")
}

/// `isDownloadable` from catalog.js.
pub fn is_downloadable(model: &Value) -> bool {
    is_usable(model) || support_status(model) == "download-only"
}

pub fn manual_download(model: &Value) -> bool {
    model
        .get("manualDownload")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn vram_estimate_mb(model: &Value) -> Option<f64> {
    model
        .get("vramEstimateMb")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

pub fn model_languages(model: &Value) -> Vec<&str> {
    model
        .get("languages")
        .and_then(Value::as_array)
        .map(|languages| languages.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// `migrateS2sModelId` from catalog.js.
pub fn migrate_s2s_model_id(id: &str) -> String {
    if RETIRED_S2S_IDS.contains(&id) {
        DEFAULT_S2S_MODEL_ID.to_string()
    } else {
        id.to_string()
    }
}

pub fn find_model<'a>(models: &'a [Value], id: &str) -> Option<&'a Value> {
    models.iter().find(|model| model_id(model) == id)
}

/// Merge the keys of `extra` over `base`, returning a JSON object.
pub fn merge_json(mut base: Value, extra: &Value) -> Value {
    if let (Some(target), Some(source)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
        base
    } else {
        extra.clone()
    }
}

fn merge_map(mut base: Map<String, Value>, extra: &Map<String, Value>) -> Map<String, Value> {
    for (key, value) in extra {
        base.insert(key.clone(), value.clone());
    }
    base
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// ISO-8601 UTC timestamp for benchmark records (no chrono dependency).
pub fn iso8601_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    iso8601_from_unix(seconds)
}

fn iso8601_from_unix(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rem = seconds % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.000Z")
}

/// `safeCode` from speech-worker.js.
pub fn safe_code(value: Option<&str>) -> String {
    match value {
        Some(text)
            if !text.is_empty()
                && text.len() <= 40
                && text.bytes().all(|byte| byte.is_ascii_alphabetic() || byte == b'_') =>
        {
            text.to_string()
        }
        _ => "unknown".to_string(),
    }
}

fn truncate_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn env_flag_enabled(value: Option<&String>) -> bool {
    match value {
        Some(raw) => raw != "0" && raw != "false",
        None => true,
    }
}

fn env_u64(env: &HashMap<String, String>, key: &str, default: u64) -> u64 {
    env
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.round() as u64)
        .unwrap_or(default)
}

// ---------------------------------------------------------------------------
// GPU telemetry (`src/models/gpu.js`, `model-resident.js` parser).
// ---------------------------------------------------------------------------

/// One `nvidia-smi` reading. `total` is required; the other fields keep a
/// missing reading distinct from a real zero, as the JavaScript code does.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuMemory {
    pub total: f64,
    pub used: Option<f64>,
    pub free: Option<f64>,
    pub util: Option<f64>,
    pub temp: Option<f64>,
}

impl GpuMemory {
    pub fn new(total: f64, used: f64, free: f64, util: f64, temp: Option<f64>) -> Self {
        Self {
            total,
            used: Some(used),
            free: Some(free),
            util: Some(util),
            temp,
        }
    }

    pub fn to_value(self) -> Value {
        json!({
            "total": self.total,
            "used": self.used,
            "free": self.free,
            "util": self.util,
            "temp": self.temp,
        })
    }

    fn used_or_zero(&self) -> f64 {
        self.used.unwrap_or(0.0)
    }

    fn util_or_zero(&self) -> f64 {
        self.util.unwrap_or(0.0)
    }
}

/// `parseGpuLine` from gpu.js. A missing/broken total rejects the reading.
pub fn parse_gpu_line(line: &str) -> Option<GpuMemory> {
    let raw = line.trim();
    if raw.is_empty() {
        return None;
    }
    let values: Vec<Option<f64>> = raw
        .split(',')
        .map(|part| {
            part.trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
        })
        .collect();
    let total = (*values.first()?)?;
    if total <= 0.0 {
        return None;
    }
    Some(GpuMemory {
        total,
        used: values.get(1).copied().flatten(),
        free: values.get(2).copied().flatten(),
        util: values.get(3).copied().flatten(),
        temp: values.get(4).copied().flatten(),
    })
}

/// `validFree` from manager.js.
pub fn valid_free(gpu: &GpuMemory) -> bool {
    match gpu.free {
        Some(free) => {
            free.is_finite()
                && free >= 0.0
                && (!gpu.total.is_finite() || free <= gpu.total)
        }
        None => false,
    }
}

/// `fits` from manager.js.
pub fn fits(model: &Value, free: f64, reserve: f64) -> bool {
    match vram_estimate_mb(model) {
        Some(estimate) => estimate.is_finite() && estimate + reserve <= free,
        None => false,
    }
}

/// `parseGpuProcesses` from model-resident.js. Unknown per-PID values stay
/// unknown; duplicates with an unknown entry stay unknown.
pub fn parse_gpu_processes(stdout: &str) -> HashMap<u32, Option<u64>> {
    let mut values: HashMap<u32, Option<u64>> = HashMap::new();
    for line in stdout.split(['\r', '\n']) {
        let mut parts = line.split(',');
        let Some(pid_text) = parts.next().map(str::trim) else {
            continue;
        };
        if pid_text.is_empty() || !pid_text.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = pid_text.parse::<u32>() else {
            continue;
        };
        let mb_text = parts.next().map(str::trim).unwrap_or("");
        let mb = mb_text
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value.round() as u64);
        match values.get(&pid) {
            Some(previous) => {
                let sum = match (previous, mb) {
                    (Some(previous), Some(mb)) => Some(previous + mb),
                    _ => None,
                };
                values.insert(pid, sum);
            }
            None => {
                values.insert(pid, mb);
            }
        }
    }
    values
}

/// Async GPU probe used by the manager. The default reads `nvidia-smi`.
#[async_trait]
pub trait GpuProbe: Send + Sync {
    async fn memory(&self) -> Option<GpuMemory>;
}

/// Reads `nvidia-smi --query-gpu=...` and parses the first line.
#[derive(Debug, Clone)]
pub struct NvidiaSmiProbe {
    pub program: String,
    pub timeout: Duration,
}

impl Default for NvidiaSmiProbe {
    fn default() -> Self {
        Self {
            program: "nvidia-smi".to_string(),
            timeout: Duration::from_millis(5_000),
        }
    }
}

#[async_trait]
impl GpuProbe for NvidiaSmiProbe {
    async fn memory(&self) -> Option<GpuMemory> {
        const QUERY: &str = "memory.total,memory.used,memory.free,utilization.gpu,temperature.gpu";
        let mut command = Command::new(&self.program);
        command
            .arg(format!("--query-gpu={QUERY}"))
            .arg("--format=csv,noheader,nounits")
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let output = tokio::time::timeout(self.timeout, command.output())
            .await
            .ok()?
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        stdout.lines().next().and_then(parse_gpu_line)
    }
}

/// Probe with a fixed reading, used by tests and hosts without a GPU.
#[derive(Debug, Clone)]
pub struct StaticGpuProbe {
    pub reading: Option<GpuMemory>,
}

#[async_trait]
impl GpuProbe for StaticGpuProbe {
    async fn memory(&self) -> Option<GpuMemory> {
        self.reading
    }
}

// ---------------------------------------------------------------------------
// Disk space and HTTP transport abstractions.
// ---------------------------------------------------------------------------

/// Free-space probe used by installs. `None` means "unknown", which skips the
/// check exactly like the JavaScript `statfs` catch branch.
pub trait DiskSpaceProbe: Send + Sync {
    fn free_bytes(&self, path: &Path) -> Option<u64>;
}

/// Reads free space from the operating system.
#[derive(Debug, Clone, Default)]
pub struct SystemDiskSpace;

impl DiskSpaceProbe for SystemDiskSpace {
    fn free_bytes(&self, path: &Path) -> Option<u64> {
        platform_free_bytes(path)
    }
}

#[cfg(windows)]
fn platform_free_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;

    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            lpdirectoryname: *const u16,
            lpfreebytesavailabletocaller: *mut u64,
            lptotalnumberofbytes: *mut u64,
            lptotalnumberoffreebytes: *mut u64,
        ) -> i32;
    }

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut available = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, &mut total, &mut total_free)
    };
    (ok != 0).then_some(available)
}

#[cfg(not(windows))]
fn platform_free_bytes(_path: &Path) -> Option<u64> {
    // No libc dependency is available. Hosts can inject a DiskSpaceProbe.
    None
}

/// A streamed HTTP body.
pub type HttpBody = Pin<Box<dyn Stream<Item = ModelResult<Vec<u8>>> + Send>>;

/// Minimal response surface needed by resumable downloads.
pub struct HttpResponse {
    pub status: u16,
    pub content_length: Option<u64>,
    pub body: HttpBody,
}

/// HTTP transport. Tests inject a fetcher; production uses reqwest.
#[async_trait]
pub trait HttpFetcher: Send + Sync {
    async fn get(&self, url: &str, headers: &[(String, String)]) -> ModelResult<HttpResponse>;
}

/// Production transport backed by reqwest with redirects enabled (HF redirects
/// to its CDN).
#[derive(Clone)]
pub struct ReqwestFetcher {
    client: reqwest::Client,
}

impl Default for ReqwestFetcher {
    fn default() -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .unwrap_or_default();
        Self { client }
    }
}

#[async_trait]
impl HttpFetcher for ReqwestFetcher {
    async fn get(&self, url: &str, headers: &[(String, String)]) -> ModelResult<HttpResponse> {
        let mut request = self.client.get(url);
        for (name, value) in headers {
            request = request.header(name.as_str(), value.as_str());
        }
        let response = request
            .send()
            .await
            .map_err(|error| ModelError::new(format!("Download failed: {error}")))?;
        let status = response.status().as_u16();
        let content_length = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let body: HttpBody = Box::pin(futures_util::stream::unfold(response, |mut response| async move {
            match response.chunk().await {
                Ok(Some(chunk)) => Some((Ok(chunk.to_vec()), response)),
                Ok(None) => None,
                Err(error) => Some((
                    Err(ModelError::new(format!("Download failed: {error}"))),
                    response,
                )),
            }
        }));
        Ok(HttpResponse {
            status,
            content_length,
            body,
        })
    }
}

// ---------------------------------------------------------------------------
// Manifest verification.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub size: Option<u64>,
    pub expected_size: Option<u64>,
    pub size_ok: bool,
    pub sha256: Option<String>,
    pub sha256_ok: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestReport {
    pub ok: bool,
    pub entries: Vec<ManifestEntry>,
}

/// Hex-encode a digest without a `hex` dependency.
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Streaming SHA-256 of a file.
pub async fn sha256_file(path: impl AsRef<Path>) -> ModelResult<String> {
    let mut file = tokio::fs::File::open(path.as_ref()).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

/// Synchronous SHA-256 for small manifests and tests.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

// ---------------------------------------------------------------------------
// speech.cpp worker protocol (`src/speech-worker.js`).
// ---------------------------------------------------------------------------

/// Expected `ready` fields. Defaults match `speech-worker.js`.
#[derive(Debug, Clone)]
pub struct ProtocolExpectations {
    pub architecture: String,
    pub task: String,
    pub protocol: u64,
    pub version_prefix: String,
    pub sample_rate: u32,
    pub frame_samples: usize,
}

impl Default for ProtocolExpectations {
    fn default() -> Self {
        Self {
            architecture: "haru".to_string(),
            task: "dialogue".to_string(),
            protocol: SPEECH_PROTOCOL,
            version_prefix: SPEECH_VERSION_PREFIX.to_string(),
            sample_rate: SPEECH_RATE,
            frame_samples: SPEECH_FRAME_SAMPLES,
        }
    }
}

impl ProtocolExpectations {
    /// Validate a `ready` message and return its `model` object.
    pub fn validate_ready(&self, message: &Value) -> ModelResult<Value> {
        let model = message.get("model").cloned().unwrap_or(Value::Null);
        let protocol = message.get("protocol").and_then(Value::as_u64);
        let version = message.get("version").and_then(Value::as_str).unwrap_or("");
        let architecture = model.get("architecture").and_then(Value::as_str).unwrap_or("");
        let task = model.get("task").and_then(Value::as_str).unwrap_or("");
        let sample_rate = model.get("sample_rate").and_then(Value::as_u64);
        let frame_samples = model.get("frame_samples").and_then(Value::as_u64);
        let device = model.get("device").and_then(Value::as_str).unwrap_or("");
        let valid = protocol == Some(self.protocol)
            && version.starts_with(&self.version_prefix)
            && architecture == self.architecture
            && task == self.task
            && sample_rate == Some(self.sample_rate as u64)
            && frame_samples == Some(self.frame_samples as u64)
            && device.to_ascii_lowercase().starts_with("vulkan");
        if !valid {
            return Err(ModelError::new(
                "Unexpected speech.cpp protocol, model or GPU backend.",
            ));
        }
        Ok(model)
    }
}

/// Options for spawning a speech.cpp worker.
#[derive(Clone)]
pub struct SpeechWorkerOptions {
    pub exe: PathBuf,
    pub model: PathBuf,
    pub device: String,
    pub label: String,
    pub env: HashMap<String, String>,
    pub log: LogSink,
    pub expected: ProtocolExpectations,
    pub ready_timeout: Duration,
}

impl fmt::Debug for SpeechWorkerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpeechWorkerOptions")
            .field("exe", &self.exe)
            .field("model", &self.model)
            .field("device", &self.device)
            .field("label", &self.label)
            .field("ready_timeout", &self.ready_timeout)
            .finish_non_exhaustive()
    }
}

struct WorkerState {
    dead: bool,
    info: Option<Value>,
    error: Option<String>,
}

struct Pending {
    tx: Option<oneshot::Sender<ModelResult<Value>>>,
    chunks: Option<mpsc::UnboundedSender<Value>>,
    cancelled: bool,
}

struct WorkerInner {
    label: String,
    log: LogSink,
    expected: ProtocolExpectations,
    stdin_tx: mpsc::Sender<Vec<u8>>,
    pending: Mutex<HashMap<String, Pending>>,
    state: Mutex<WorkerState>,
    ready_tx: watch::Sender<Option<ModelResult<Value>>>,
    child: Mutex<Option<Child>>,
    pid: Option<u32>,
    active: AtomicBool,
    input_drops: AtomicU64,
    voices: Mutex<HashSet<String>>,
}

impl WorkerInner {
    fn is_dead(&self) -> bool {
        self.state.lock().map(|state| state.dead).unwrap_or(true)
    }

    fn fail(self: &Arc<Self>, message: impl Into<String>) {
        let message = message.into();
        {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(poisoned) => poisoned.into_inner(),
            };
            if state.dead {
                return;
            }
            state.dead = true;
            state.error = Some(message.clone());
        }
        let _ = self.ready_tx.send_replace(Some(Err(ModelError::new(message.clone()))));
        let pending = {
            let mut pending = match self.pending.lock() {
                Ok(pending) => pending,
                Err(poisoned) => poisoned.into_inner(),
            };
            std::mem::take(&mut *pending)
        };
        let error = ModelError::new(message.clone());
        for (_, request) in pending {
            if let Some(tx) = request.tx {
                let _ = tx.send(Err(error.clone()));
            }
        }
        if let Ok(mut child) = self.child.lock()
            && let Some(mut child) = child.take()
        {
            let _ = child.start_kill();
        }
        (self.log)(&format!("[{}] {message}", self.label));
    }

    fn send_message(&self, message: Value) -> ModelResult<()> {
        if self.is_dead() {
            return Err(ModelError::new("Model worker is not running."));
        }
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        match self.stdin_tx.try_send(bytes) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                Err(ModelError::new("Model worker input is backed up."))
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(ModelError::new("Model worker is not running."))
            }
        }
    }

    fn start_stream_parts(
        &self,
        message: Value,
    ) -> ModelResult<(String, mpsc::UnboundedReceiver<Value>, oneshot::Receiver<ModelResult<Value>>)> {
        let (chunks_tx, chunks_rx) = mpsc::unbounded_channel();
        let (id, finished) = self.register(Some(chunks_tx))?;
        if let Err(error) = self.send_with_id(message, &id) {
            self.remove_pending(&id);
            return Err(error);
        }
        Ok((id, chunks_rx, finished))
    }

    fn register(&self, chunks: Option<mpsc::UnboundedSender<Value>>) -> ModelResult<(String, oneshot::Receiver<ModelResult<Value>>)> {
        if self.is_dead() {
            return Err(ModelError::new("Model worker is not running."));
        }
        let id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        let mut pending = match self.pending.lock() {
            Ok(pending) => pending,
            Err(poisoned) => poisoned.into_inner(),
        };
        pending.insert(
            id.clone(),
            Pending {
                tx: Some(tx),
                chunks,
                cancelled: false,
            },
        );
        Ok((id, rx))
    }

    fn remove_pending(&self, id: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(id);
        }
    }

    fn mark_cancelled(&self, id: &str) {
        if let Ok(mut pending) = self.pending.lock()
            && let Some(request) = pending.get_mut(id)
        {
            request.cancelled = true;
        }
    }

    fn send_with_id(&self, mut message: Value, id: &str) -> ModelResult<()> {
        if let Some(object) = message.as_object_mut() {
            object.insert("id".to_string(), Value::String(id.to_string()));
        }
        self.send_message(message)
    }

    fn on_ready(self: &Arc<Self>, message: &Value) {
        let model = match self.expected.validate_ready(message) {
            Ok(model) => model,
            Err(error) => {
                self.fail(error.message().to_string());
                return;
            }
        };
        {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(poisoned) => poisoned.into_inner(),
            };
            if state.dead || state.info.is_some() {
                drop(state);
                self.fail("Unexpected speech.cpp protocol, model or GPU backend.");
                return;
            }
            state.info = Some(model.clone());
        }
        let mut ready = Map::new();
        ready.insert("ready".to_string(), Value::Bool(true));
        if let Some(fields) = model.as_object() {
            ready = merge_map(ready, fields);
        }
        let device = model
            .get("device")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let _ = self.ready_tx.send_replace(Some(Ok(Value::Object(ready))));
        (self.log)(&format!("[{}] ready on {device}", self.label));
    }

    fn terminal(self: &Arc<Self>, message: Value, kind: &str) {
        let id = message.get("id").and_then(Value::as_str).unwrap_or("");
        if id.is_empty() {
            return;
        }
        let request = {
            let mut pending = match self.pending.lock() {
                Ok(pending) => pending,
                Err(poisoned) => poisoned.into_inner(),
            };
            pending.remove(id)
        };
        let Some(request) = request else {
            return;
        };
        if kind == "end" || (kind == "cancelled" && request.cancelled) {
            if let Some(tx) = request.tx {
                let _ = tx.send(Ok(message));
            }
            return;
        }
        let code = safe_code(message.pointer("/error/code").and_then(Value::as_str));
        let option = safe_code(message.pointer("/error/option").and_then(Value::as_str));
        let text = format!("{} request failed ({code}, {option}).", self.label);
        (self.log)(&format!("[{}] {text}", self.label));
        let error = ModelError::new(text).with_protocol(
            message
                .pointer("/error/code")
                .and_then(Value::as_str)
                .map(str::to_string),
            message
                .pointer("/error/option")
                .and_then(Value::as_str)
                .map(str::to_string),
        );
        if let Some(tx) = request.tx {
            let _ = tx.send(Err(error));
        }
    }

    fn handle_message(self: &Arc<Self>, message: Value) {
        if self.is_dead() {
            return;
        }
        let kind = message
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match kind.as_str() {
            "ready" => self.on_ready(&message),
            "fatal" => {
                let code = safe_code(message.pointer("/error/code").and_then(Value::as_str));
                self.fail(format!(
                    "speech.cpp could not load the model ({code}). Check GPU memory and driver."
                ));
            }
            "chunk" => {
                let id = message.get("id").and_then(Value::as_str).unwrap_or("");
                if id.is_empty() {
                    return;
                }
                let chunks = {
                    let pending = match self.pending.lock() {
                        Ok(pending) => pending,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    pending.get(id).and_then(|request| request.chunks.clone())
                };
                if let Some(chunks) = chunks {
                    let _ = chunks.send(message);
                }
            }
            "error" => {
                let id = message.get("id").and_then(Value::as_str).unwrap_or("");
                if id.is_empty() {
                    // A conversation may end on its own exactly as we hang up.
                    // That late hang_up must not kill the persistent worker.
                    let text = message
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if !text.contains("hang_up") {
                        let code =
                            safe_code(message.pointer("/error/code").and_then(Value::as_str));
                        let option =
                            safe_code(message.pointer("/error/option").and_then(Value::as_str));
                        self.fail(format!(
                            "speech.cpp rejected a protocol message ({code}, {option})."
                        ));
                    }
                } else {
                    self.terminal(message, &kind);
                }
            }
            "end" | "cancelled" => self.terminal(message, &kind),
            _ => {}
        }
    }
}

/// Owned speech.cpp worker. The worker keeps exactly one model resident.
pub struct SpeechWorker {
    inner: Arc<WorkerInner>,
}

impl fmt::Debug for SpeechWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpeechWorker")
            .field("pid", &self.pid())
            .field("alive", &self.is_alive())
            .finish_non_exhaustive()
    }
}

/// A PCM frame received from the worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechFrame {
    pub seq: u64,
    pub pcm: Vec<u8>,
}

impl SpeechWorker {
    /// Spawn `speech.exe worker <model> --device <device>` and start the
    /// line-protocol readers. Readiness is awaited separately with [`ready`].
    pub fn spawn(options: SpeechWorkerOptions) -> ModelResult<Self> {
        let mut child_env = options.env.clone();
        child_env.insert("SPEECH_NO_UPDATE_CHECK".to_string(), "1".to_string());
        child_env.retain(|key, _| {
            let lower = key.to_ascii_lowercase();
            !(lower.contains("token")
                || lower.contains("secret")
                || lower.contains("password")
                || lower.contains("api_key"))
        });

        let mut command = Command::new(&options.exe);
        command
            .arg("worker")
            .arg(&options.model)
            .arg("--device")
            .arg(&options.device)
            .env_clear()
            .envs(&child_env)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .map_err(|_| ModelError::new("Could not launch speech.cpp."))?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| ModelError::new("Could not launch speech.cpp."))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ModelError::new("Could not launch speech.cpp."))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| ModelError::new("Could not launch speech.cpp."))?;

        let (stdin_tx, mut stdin_rx) = mpsc::channel::<Vec<u8>>(256);
        let (ready_tx, _) = watch::channel(None);
        let inner = Arc::new(WorkerInner {
            label: options.label.clone(),
            log: options.log.clone(),
            expected: options.expected.clone(),
            stdin_tx,
            pending: Mutex::new(HashMap::new()),
            state: Mutex::new(WorkerState {
                dead: false,
                info: None,
                error: None,
            }),
            ready_tx,
            child: Mutex::new(Some(child)),
            pid,
            active: AtomicBool::new(false),
            input_drops: AtomicU64::new(0),
            voices: Mutex::new(HashSet::new()),
        });

        // stdin writer: a bounded queue provides the JS "input is backed up" guard.
        {
            let inner = inner.clone();
            let mut stdin = stdin;
            tokio::spawn(async move {
                while let Some(bytes) = stdin_rx.recv().await {
                    if stdin.write_all(&bytes).await.is_err() || stdin.flush().await.is_err() {
                        inner.fail("speech.cpp input pipe closed.");
                        break;
                    }
                }
            });
        }

        // stdout protocol reader.
        {
            let inner = inner.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                loop {
                    match lines.next_line().await {
                        Ok(Some(line)) => {
                            if line.len() > MAX_WORKER_LINE {
                                inner.fail("Oversized worker message.");
                                break;
                            }
                            let line = line.trim();
                            if line.is_empty() {
                                continue;
                            }
                            match serde_json::from_str::<Value>(line) {
                                Ok(message) => inner.handle_message(message),
                                Err(_) => {
                                    inner.fail("Worker protocol failed: invalid JSON.");
                                    break;
                                }
                            }
                        }
                        Ok(None) => {
                            inner.fail("speech.cpp stopped. Restart the bot.");
                            break;
                        }
                        Err(_) => {
                            inner.fail("speech.cpp output pipe closed.");
                            break;
                        }
                    }
                }
            });
        }

        // stderr diagnostics. Raw requests, private text and PCM never go here;
        // speech.cpp writes diagnostics only.
        {
            let log = options.log.clone();
            let label = options.label.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let line = line.trim();
                    if !line.is_empty() {
                        log(&format!("[{label}] {}", truncate_chars(line, 500)));
                    }
                }
            });
        }

        // Warm-up timeout.
        if !options.ready_timeout.is_zero() {
            let inner = inner.clone();
            let timeout = options.ready_timeout;
            tokio::spawn(async move {
                tokio::time::sleep(timeout).await;
                if inner.ready_tx.borrow().as_ref().is_none() {
                    inner.fail("Model warm-up timed out. Check GPU and driver.");
                }
            });
        }

        Ok(Self { inner })
    }

    pub fn pid(&self) -> Option<u32> {
        self.inner.pid
    }

    pub fn label(&self) -> &str {
        &self.inner.label
    }

    pub fn is_alive(&self) -> bool {
        !self.inner.is_dead()
    }

    pub fn info(&self) -> Option<Value> {
        self.inner
            .state
            .lock()
            .ok()
            .and_then(|state| state.info.clone())
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner
            .state
            .lock()
            .ok()
            .and_then(|state| state.error.clone())
    }

    pub fn input_drops(&self) -> u64 {
        self.inner.input_drops.load(Ordering::SeqCst)
    }

    /// Await the worker's validated `ready` message.
    pub async fn ready(&self) -> ModelResult<Value> {
        let mut rx = self.inner.ready_tx.subscribe();
        loop {
            let current = { rx.borrow().clone() };
            if let Some(result) = current {
                return result;
            }
            if rx.changed().await.is_err() {
                return Err(ModelError::new("Model worker stopped."));
            }
        }
    }

    /// One-shot request with an id and a timeout. A timeout fails the worker,
    /// matching the JavaScript behavior.
    pub async fn request(&self, message: Value, timeout_ms: u64) -> ModelResult<Value> {
        let (id, rx) = self.inner.register(None)?;
        if let Err(error) = self.inner.send_with_id(message, &id) {
            self.inner.remove_pending(&id);
            return Err(error);
        }
        let received = if timeout_ms == 0 {
            rx.await
        } else {
            match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
                Ok(value) => value,
                Err(_) => {
                    self.inner
                        .fail("Model request timed out. Restart the bot.");
                    return Err(ModelError::new("Model request timed out. Restart the bot."));
                }
            }
        };
        match received {
            Ok(result) => result,
            Err(_) => Err(ModelError::new("Model worker stopped.")),
        }
    }

    fn start_stream_parts(
        &self,
        message: Value,
    ) -> ModelResult<(String, mpsc::UnboundedReceiver<Value>, oneshot::Receiver<ModelResult<Value>>)> {
        self.inner.start_stream_parts(message)
    }

    /// Start a streaming request (dialogue or any chunk-producing request).
    pub fn start_stream(&self, message: Value) -> ModelResult<SpeechStream> {
        let (id, chunks, finished) = self.start_stream_parts(message)?;
        Ok(SpeechStream {
            id,
            chunks,
            finished,
            worker: self.inner.clone(),
        })
    }

    async fn add_voice(&self, bytes: &[u8]) -> ModelResult<String> {
        if bytes.len() < 44
            || bytes.len() > MAX_VOICE_WAV
            || &bytes[0..4] != b"RIFF"
            || &bytes[8..12] != b"WAVE"
        {
            return Err(ModelError::new("Invalid prepared reference WAV."));
        }
        let digest = sha256_bytes(bytes);
        let name = format!("v_{}", &digest[..32]);
        {
            let voices = match self.inner.voices.lock() {
                Ok(voices) => voices,
                Err(poisoned) => poisoned.into_inner(),
            };
            if voices.contains(&name) {
                return Ok(name);
            }
        }
        let dir = std::env::temp_dir().join(format!("kiku-voice-reference-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir)?;
        let path = dir.join("reference.wav");
        let result = async {
            fs::write(&path, bytes)?;
            let message = json!({
                "type": "add_voice",
                "name": name,
                "path": path.to_string_lossy(),
            });
            let _response = self.request(message, 90_000).await?;
            if let Ok(mut voices) = self.inner.voices.lock() {
                voices.insert(name.clone());
            }
            Ok::<String, ModelError>(name.clone())
        }
        .await;
        let _ = fs::remove_dir_all(&dir);
        result
    }

    /// Start a dialogue session with options prepared by the caller. The
    /// reference must be a prepared 16-bit PCM WAV (see `pcm_wav`).
    pub async fn session(&self, options: Value, reference_wav: &[u8]) -> ModelResult<SpeechSession> {
        self.ready().await?;
        if self
            .inner
            .active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(ModelError::new("Model is busy."));
        }
        let result = async {
            let options = prepare_speech_options(options)?;
            let voice = self.add_voice(reference_wav).await?;
            let (id, chunks, finished) =
                self.start_stream_parts(dialogue_message(&options, &voice))?;
            Ok(SpeechSession {
                inner: self.inner.clone(),
                options,
                voice,
                id,
                chunks,
                finished: Some(finished),
                expected_seq: 0,
                received_bytes: 0,
                input_bytes: 0,
                seq: 0,
                closed: false,
                cancelled: false,
                hung: false,
            })
        }
        .await;
        if result.is_err() {
            self.inner.active.store(false, Ordering::SeqCst);
        }
        result
    }

    /// Speak a short preview and return `{wav, played}` with a RIFF WAV.
    pub async fn preview(
        &self,
        options: Value,
        reference_wav: &[u8],
        seconds: u32,
    ) -> ModelResult<Value> {
        if !(4..=20).contains(&seconds) {
            return Err(ModelError::new("Preview duration must be 4–20 seconds."));
        }
        let mut options = prepare_speech_options(options)?;
        if let Some(object) = options.as_object_mut() {
            object.insert("speak_first".to_string(), Value::Bool(true));
        }
        let frames = ((seconds as f64 * SPEECH_RATE as f64 * 2.0) / SPEECH_FRAME_BYTES as f64)
            .ceil() as u32;
        let mut session = self.session(options, reference_wav).await?;
        let silent = vec![0u8; SPEECH_FRAME_BYTES];
        let mut pcm = Vec::new();
        let mut sent = 0u32;
        let outcome = tokio::time::timeout(Duration::from_secs(180), async {
            loop {
                match session.next_frame().await {
                    None => break,
                    Some(Err(error)) => {
                        session.cancel();
                        return Err(error);
                    }
                    Some(Ok(frame)) => {
                        pcm.extend_from_slice(&frame.pcm);
                        if pcm.len() > (frames as usize + 2) * SPEECH_FRAME_BYTES {
                            session.cancel();
                            return Err(ModelError::new("Oversized preview."));
                        }
                        if sent < frames {
                            sent += 1;
                            session.send_audio(&silent).await?;
                        } else if sent == frames {
                            sent += 1;
                            session.hang_up();
                        }
                    }
                }
            }
            Ok(())
        })
        .await;
        match outcome {
            Err(_) => {
                session.cancel();
                return Err(ModelError::new("Preview timed out."));
            }
            Ok(Err(error)) => return Err(error),
            Ok(Ok(())) => {}
        }
        if sent != frames + 1 {
            return Err(ModelError::new("Preview ended early."));
        }
        if pcm.len() < SPEECH_RATE as usize * 2 {
            return Err(ModelError::new(
                "The model did not speak audibly. Try another character or preview again.",
            ));
        }
        let mut sum = 0.0f64;
        for sample in pcm.chunks_exact(2) {
            let value = i16::from_le_bytes([sample[0], sample[1]]) as f64 / 32_768.0;
            sum += value * value;
        }
        let rms = (sum / (pcm.len() as f64 / 2.0)).sqrt();
        if rms <= 0.003 {
            return Err(ModelError::new(
                "The model did not speak audibly. Try another character or preview again.",
            ));
        }
        Ok(json!({
            "wav": base64::engine::general_purpose::STANDARD.encode(pcm_wav(&pcm, SPEECH_RATE)),
            "played": false,
        }))
    }

    /// Measure frame pacing. This is a reduced port of the JS benchmark: it
    /// keeps frames, audio/wall seconds, RTF, frame percentiles and optional
    /// GPU samples.
    pub async fn benchmark(
        &self,
        options: Value,
        reference_wav: &[u8],
        frames: u32,
        gpu_probe: Option<Arc<dyn GpuProbe>>,
    ) -> ModelResult<Value> {
        if reference_wav.len() < 44 {
            return Err(ModelError::new(
                "A reference recording is required for benchmarking.",
            ));
        }
        if self.inner.active.load(Ordering::SeqCst) {
            return Err(ModelError::new("A live conversation is active."));
        }
        let info = self.ready().await?;
        let mut options = prepare_speech_options(options)?;
        if let Some(object) = options.as_object_mut() {
            object.insert("speak_first".to_string(), Value::Bool(true));
        }

        let samples: Arc<Mutex<Vec<GpuMemory>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let sampler = gpu_probe.clone().map(|probe| {
            let samples = samples.clone();
            let stop = stop.clone();
            tokio::spawn(async move {
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Some(reading) = probe.memory().await {
                        if let Ok(mut samples) = samples.lock() {
                            samples.push(reading);
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(750)).await;
                }
            })
        });

        let mut session = self.session(options, reference_wav).await?;
        let silent = vec![0u8; SPEECH_FRAME_BYTES];
        let started = Instant::now();
        session.send_audio(&silent).await?;
        let mut sent = 1u32;
        let mut arrivals: Vec<Instant> = Vec::new();
        let outcome = tokio::time::timeout(Duration::from_secs(120), async {
            while let Some(frame) = session.next_frame().await {
                frame?;
                arrivals.push(Instant::now());
                if sent < frames {
                    sent += 1;
                    session.send_audio(&silent).await?;
                } else {
                    session.hang_up();
                }
            }
            Ok::<(), ModelError>(())
        })
        .await;
        stop.store(true, Ordering::SeqCst);
        if let Some(sampler) = sampler {
            sampler.abort();
        }
        match outcome {
            Err(_) => return Err(ModelError::new("Benchmark timed out.")),
            Ok(Err(error)) => return Err(error),
            Ok(Ok(())) => {}
        }
        if arrivals.is_empty() {
            return Err(ModelError::new("Benchmark timed out."));
        }
        let end = Instant::now();
        let intervals: Vec<f64> = arrivals
            .windows(2)
            .map(|pair| pair[1].duration_since(pair[0]).as_secs_f64() * 1000.0)
            .collect();
        let audio_sec = arrivals.len() as f64 * SPEECH_FRAME_BYTES as f64 / 2.0
            / SPEECH_RATE as f64;
        let wall_sec = end.duration_since(started).as_secs_f64();
        let gpu_samples = samples
            .lock()
            .map(|samples| samples.clone())
            .unwrap_or_default();
        let gpu_peak = if gpu_samples.is_empty() {
            Value::Null
        } else {
            let used_max = gpu_samples
                .iter()
                .map(|sample| sample.used_or_zero())
                .fold(0.0f64, f64::max);
            let util_max = gpu_samples
                .iter()
                .map(|sample| sample.util_or_zero())
                .fold(0.0f64, f64::max);
            json!({
                "usedMax": used_max,
                "utilMax": util_max,
                "total": gpu_samples[0].total,
            })
        };
        Ok(json!({
            "backend": "speechcpp",
            "weight": info.get("weight_type").cloned().unwrap_or(Value::Null),
            "device": info.get("device").cloned().unwrap_or(Value::Null),
            "frames": arrivals.len(),
            "audioSec": (audio_sec * 100.0).round() / 100.0,
            "wallSec": (wall_sec * 100.0).round() / 100.0,
            "rtf": ((wall_sec / audio_sec) * 1000.0).round() / 1000.0,
            "firstAudioMs": arrivals
                .first()
                .map(|first| first.duration_since(started).as_millis() as u64)
                .unwrap_or(0),
            "frameMs": {
                "p50": percentile(&intervals, 0.5),
                "p95": percentile(&intervals, 0.95),
                "p99": percentile(&intervals, 0.99),
            },
            "throughputFps": ((arrivals.len() as f64 / wall_sec) * 100.0).round() / 100.0,
            "gpuPeak": gpu_peak,
            "gpuSamples": gpu_samples.len(),
        }))
    }

    /// Close the worker and wait up to three seconds for the process to exit.
    pub async fn unload(&self) {
        self.close();
        let child = self
            .inner
            .child
            .lock()
            .ok()
            .and_then(|mut child| child.take());
        if let Some(mut child) = child {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        }
    }

    pub fn close(&self) {
        self.inner.close();
    }
}

impl WorkerInner {
    fn close(self: &Arc<Self>) {
        self.fail("Model worker closed.");
    }
}

/// Streaming request handle. Dropping it keeps the worker request pending until
/// the worker terminates it; call `cancel` to stop early.
pub struct SpeechStream {
    id: String,
    chunks: mpsc::UnboundedReceiver<Value>,
    finished: oneshot::Receiver<ModelResult<Value>>,
    worker: Arc<WorkerInner>,
}

impl SpeechStream {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn cancel(&self) {
        self.worker.mark_cancelled(&self.id);
        let _ = self.worker.send_with_id(json!({"type": "cancel"}), &self.id);
    }

    pub fn hang_up(&self) {
        let _ = self.worker.send_with_id(json!({"type": "hang_up"}), &self.id);
    }

    pub fn requests(&self) -> (&mpsc::UnboundedReceiver<Value>, &oneshot::Receiver<ModelResult<Value>>) {
        (&self.chunks, &self.finished)
    }
}

/// A live dialogue session. Audio is PCM16 little-endian mono at 24 kHz.
pub struct SpeechSession {
    inner: Arc<WorkerInner>,
    options: Value,
    voice: String,
    id: String,
    chunks: mpsc::UnboundedReceiver<Value>,
    finished: Option<oneshot::Receiver<ModelResult<Value>>>,
    expected_seq: u64,
    received_bytes: u64,
    input_bytes: u64,
    seq: u64,
    closed: bool,
    cancelled: bool,
    hung: bool,
}

impl SpeechSession {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Feed PCM16 input. Oversized backlogs are dropped, as in the JS bridge.
    pub async fn send_audio(&mut self, pcm: &[u8]) -> ModelResult<()> {
        if self.closed {
            return Err(ModelError::new("Model input closed."));
        }
        if pcm.len() % 2 != 0 {
            return Err(ModelError::new("Model input closed."));
        }
        let ahead = self.input_bytes as i64
            - self.received_bytes.saturating_sub(SPEECH_FRAME_BYTES as u64) as i64;
        if ahead + pcm.len() as i64 > SPEECH_RATE as i64 * 2 * 6 {
            self.inner.input_drops.fetch_add(1, Ordering::SeqCst);
            return Ok(());
        }
        self.input_bytes += pcm.len() as u64;
        let message = json!({
            "type": "chunk",
            "id": self.id,
            "seq": self.seq,
            "pcm": base64::engine::general_purpose::STANDARD.encode(pcm),
        });
        self.seq += 1;
        self.inner.send_message(message)
    }

    pub fn hang_up(&mut self) {
        if !self.closed && !self.hung {
            self.hung = true;
            let _ = self
                .inner
                .send_with_id(json!({"type": "hang_up"}), &self.id);
        }
    }

    pub fn cancel(&mut self) {
        if self.closed {
            return;
        }
        self.cancelled = true;
        self.inner.mark_cancelled(&self.id);
        let _ = self
            .inner
            .send_with_id(json!({"type": "cancel"}), &self.id);
    }

    fn frame_from_message(&mut self, message: Value) -> Option<ModelResult<SpeechFrame>> {
        if message.get("type").and_then(Value::as_str) != Some("chunk") {
            return None;
        }
        let seq = message.get("seq").and_then(Value::as_u64).unwrap_or(u64::MAX);
        if seq != self.expected_seq {
            self.closed = true;
            self.inner.active.store(false, Ordering::SeqCst);
            return Some(Err(ModelError::new("Invalid model audio frame sequence.")));
        }
        self.expected_seq += 1;
        let Some(pcm) = message.get("pcm").and_then(Value::as_str) else {
            self.closed = true;
            self.inner.active.store(false, Ordering::SeqCst);
            return Some(Err(ModelError::new("Invalid speech PCM frame.")));
        };
        let decoded = match base64::engine::general_purpose::STANDARD.decode(pcm) {
            Ok(decoded) => decoded,
            Err(_) => {
                self.closed = true;
                self.inner.active.store(false, Ordering::SeqCst);
                return Some(Err(ModelError::new("Invalid speech PCM frame.")));
            }
        };
        if decoded.len() != SPEECH_FRAME_BYTES {
            self.closed = true;
            self.inner.active.store(false, Ordering::SeqCst);
            return Some(Err(ModelError::new("Invalid speech PCM frame.")));
        }
        self.received_bytes += SPEECH_FRAME_BYTES as u64;
        Some(Ok(SpeechFrame { seq, pcm: decoded }))
    }

    fn can_renew(&self, error: &ModelError) -> bool {
        !self.closed
            && !self.cancelled
            && error.code() == Some("out_of_range")
            && error.option() == Some("max_seconds")
    }

    fn renew(&mut self) -> ModelResult<()> {
        let (id, chunks, finished) =
            self.inner
                .start_stream_parts(dialogue_message(&self.options, &self.voice))?;
        self.id = id;
        self.chunks = chunks;
        self.finished = Some(finished);
        self.expected_seq = 0;
        self.seq = 0;
        self.input_bytes = 0;
        self.received_bytes = 0;
        (self.inner.log)(&format!(
            "[{}] Renewing conversation after the 3600 s model limit.",
            self.inner.label
        ));
        Ok(())
    }

    /// Await the next audio frame or the end of the conversation.
    pub async fn next_frame(&mut self) -> Option<ModelResult<SpeechFrame>> {
        loop {
            if self.closed {
                return None;
            }
            let Some(mut finished) = self.finished.take() else {
                self.closed = true;
                self.inner.active.store(false, Ordering::SeqCst);
                return None;
            };
            enum Step {
                Chunk(Value),
                Finished(std::result::Result<ModelResult<Value>, oneshot::error::RecvError>),
            }
            let step = tokio::select! {
                chunk = self.chunks.recv() => {
                    match chunk {
                        Some(message) => Step::Chunk(message),
                        None => {
                            self.closed = true;
                            self.inner.active.store(false, Ordering::SeqCst);
                            return None;
                        }
                    }
                }
                result = &mut finished => Step::Finished(result),
            };
            match step {
                Step::Chunk(message) => {
                    self.finished = Some(finished);
                    if let Some(result) = self.frame_from_message(message) {
                        return Some(result);
                    }
                }
                Step::Finished(result) => match result {
                    Ok(Ok(_)) => {
                        self.closed = true;
                        self.inner.active.store(false, Ordering::SeqCst);
                        return None;
                    }
                    Ok(Err(error)) => {
                        if self.can_renew(&error) {
                            match self.renew() {
                                Ok(()) => continue,
                                Err(renew_error) => {
                                    self.closed = true;
                                    self.inner.active.store(false, Ordering::SeqCst);
                                    self.inner.fail(renew_error.message().to_string());
                                    return Some(Err(renew_error));
                                }
                            }
                        }
                        self.closed = true;
                        self.inner.active.store(false, Ordering::SeqCst);
                        return Some(Err(error));
                    }
                    Err(_) => {
                        self.closed = true;
                        self.inner.active.store(false, Ordering::SeqCst);
                        return Some(Err(ModelError::new("Model worker stopped.")));
                    }
                },
            }
        }
    }

    /// Drain the conversation, surfacing the first protocol error.
    pub async fn finish(&mut self) -> ModelResult<()> {
        loop {
            match self.next_frame().await {
                None => return Ok(()),
                Some(Ok(_)) => {}
                Some(Err(error)) => return Err(error),
            }
        }
    }
}

impl Drop for SpeechSession {
    fn drop(&mut self) {
        self.inner.active.store(false, Ordering::SeqCst);
    }
}

fn prepare_speech_options(options: Value) -> ModelResult<Value> {
    let mut map = match options {
        Value::Object(map) => map,
        _ => return Err(ModelError::new("Speech options must be an object.")),
    };
    map.entry("language".to_string())
        .or_insert_with(|| Value::String("en".to_string()));
    map.entry("sample_rate".to_string())
        .or_insert_with(|| json!(SPEECH_RATE));
    let guidance = map
        .get("guidance_scale")
        .and_then(Value::as_f64)
        .unwrap_or(1.5);
    if !(1.0..=2.0).contains(&guidance) {
        return Err(ModelError::new("Guidance scale must be 1–2."));
    }
    map.insert("guidance_scale".to_string(), json!(guidance));
    Ok(Value::Object(map))
}

fn dialogue_message(options: &Value, voice: &str) -> Value {
    let mut message = options.clone();
    if let Some(object) = message.as_object_mut() {
        object.insert("type".to_string(), Value::String("dialogue".to_string()));
        object.insert("voice".to_string(), Value::String(voice.to_string()));
        object.insert("max_seconds".to_string(), json!(3600));
    }
    message
}

fn percentile(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let index = ((p * (sorted.len() - 1) as f64).floor() as usize).min(sorted.len() - 1);
    Some((sorted[index] * 10.0).round() / 10.0)
}

/// Build a RIFF/WAVE container for 16-bit mono PCM (`pcmWav`).
pub fn pcm_wav(pcm: &[u8], rate: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

// ---------------------------------------------------------------------------
// Model client and loader abstraction.
// ---------------------------------------------------------------------------

/// A loaded model backend. `live.rs` can use `session`/`request`, while the
/// manager only needs `ready`, `info`, `is_alive` and `unload`.
#[async_trait]
pub trait ModelClient: Send + Sync {
    fn info(&self) -> Option<Value>;
    fn pid(&self) -> Option<u32>;
    fn is_alive(&self) -> bool;

    async fn ready(&self) -> ModelResult<Value>;
    async fn unload(&self);

    async fn model_info(&self) -> Option<Value> {
        self.info()
    }

    async fn request(&self, _message: Value, _timeout_ms: u64) -> ModelResult<Value> {
        Err(ModelError::new(
            "This backend does not accept speech.cpp protocol requests.",
        ))
    }

    async fn session(&self, _options: Value, _reference_wav: &[u8]) -> ModelResult<SpeechSession> {
        Err(ModelError::new("This backend does not support live sessions."))
    }

    async fn preview(
        &self,
        _options: Value,
        _reference_wav: &[u8],
        _seconds: u32,
    ) -> ModelResult<Value> {
        Err(ModelError::new("This backend does not support previews."))
    }

    async fn benchmark(
        &self,
        _options: Value,
        _reference_wav: Option<&[u8]>,
        _frames: u32,
        _gpu_probe: Option<Arc<dyn GpuProbe>>,
    ) -> ModelResult<Value> {
        Err(ModelError::new("This backend does not support benchmarking."))
    }
}

#[async_trait]
impl ModelClient for SpeechWorker {
    fn info(&self) -> Option<Value> {
        SpeechWorker::info(self)
    }

    fn pid(&self) -> Option<u32> {
        SpeechWorker::pid(self)
    }

    fn is_alive(&self) -> bool {
        SpeechWorker::is_alive(self)
    }

    async fn ready(&self) -> ModelResult<Value> {
        SpeechWorker::ready(self).await
    }

    async fn unload(&self) {
        SpeechWorker::unload(self).await;
    }

    async fn request(&self, message: Value, timeout_ms: u64) -> ModelResult<Value> {
        SpeechWorker::request(self, message, timeout_ms).await
    }

    async fn session(&self, options: Value, reference_wav: &[u8]) -> ModelResult<SpeechSession> {
        SpeechWorker::session(self, options, reference_wav).await
    }

    async fn preview(
        &self,
        options: Value,
        reference_wav: &[u8],
        seconds: u32,
    ) -> ModelResult<Value> {
        SpeechWorker::preview(self, options, reference_wav, seconds).await
    }

    async fn benchmark(
        &self,
        options: Value,
        reference_wav: Option<&[u8]>,
        frames: u32,
        gpu_probe: Option<Arc<dyn GpuProbe>>,
    ) -> ModelResult<Value> {
        SpeechWorker::benchmark(
            self,
            options,
            reference_wav.unwrap_or(&[]),
            frames,
            gpu_probe,
        )
        .await
    }
}

/// Everything a loader needs to start a backend for one model.
#[derive(Clone)]
pub struct LaunchSpec {
    pub model: Value,
    pub backend: String,
    pub exe: Option<PathBuf>,
    pub dir: PathBuf,
    pub path: PathBuf,
    pub label: String,
    pub short: String,
    pub device: String,
    pub root: PathBuf,
    pub moshi_dir: PathBuf,
    pub moshi_device: String,
    pub env: HashMap<String, String>,
    pub log: LogSink,
    pub ready_timeout: Duration,
}

impl fmt::Debug for LaunchSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchSpec")
            .field("backend", &self.backend)
            .field("dir", &self.dir)
            .field("path", &self.path)
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// Starts a model backend. Injectable so tests never spawn a real process.
#[async_trait]
pub trait ModelLoader: Send + Sync {
    async fn load(&self, spec: &LaunchSpec) -> ModelResult<Arc<dyn ModelClient>>;
}

/// The only backend ported to Rust so far.
#[derive(Debug, Clone, Default)]
pub struct SpeechCppLoader;

#[async_trait]
impl ModelLoader for SpeechCppLoader {
    async fn load(&self, spec: &LaunchSpec) -> ModelResult<Arc<dyn ModelClient>> {
        if spec.backend != "speechcpp" {
            return Err(ModelError::new(format!(
                "The {} backend is not ported to the Rust runtime yet.",
                if spec.backend.is_empty() { "selected" } else { &spec.backend }
            )));
        }
        let exe = spec
            .exe
            .clone()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| spec.root.join("speech.exe"));
        let worker = SpeechWorker::spawn(SpeechWorkerOptions {
            exe,
            model: spec.path.clone(),
            device: spec.device.clone(),
            label: spec.short.clone(),
            env: spec.env.clone(),
            log: spec.log.clone(),
            expected: ProtocolExpectations::default(),
            ready_timeout: spec.ready_timeout,
        })?;
        worker.ready().await?;
        Ok(Arc::new(worker))
    }
}

// ---------------------------------------------------------------------------
// Manager configuration and state.
// ---------------------------------------------------------------------------

/// Automatic downgrade/restore thresholds (`this.pressure` in manager.js).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PressureConfig {
    pub pressure_util: u64,
    pub pressure_free_mb: u64,
    pub pressure_hits: u32,
    pub restore_hits: u32,
    pub downgrade_cooldown_ms: u64,
    pub restore_cooldown_ms: u64,
}

impl Default for PressureConfig {
    fn default() -> Self {
        Self {
            pressure_util: 90,
            pressure_free_mb: 2_048,
            pressure_hits: 2,
            restore_hits: 4,
            downgrade_cooldown_ms: 120_000,
            restore_cooldown_ms: 60_000,
        }
    }
}

impl PressureConfig {
    fn to_value(self) -> Value {
        json!({
            "pressureUtil": self.pressure_util,
            "pressureFreeMb": self.pressure_free_mb,
            "pressureHits": self.pressure_hits,
            "restoreHits": self.restore_hits,
            "downgradeCooldownMs": self.downgrade_cooldown_ms,
            "restoreCooldownMs": self.restore_cooldown_ms,
        })
    }
}

/// Everything the manager is constructed with.
#[derive(Clone)]
pub struct ManagerConfig {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub exe: Option<PathBuf>,
    pub device: String,
    pub python: Option<PathBuf>,
    pub ffmpeg: String,
    pub hf_token: String,
    pub env: HashMap<String, String>,
    pub log: LogSink,
    pub gpu_probe: Arc<dyn GpuProbe>,
    pub fetcher: Arc<dyn HttpFetcher>,
    pub disk: Arc<dyn DiskSpaceProbe>,
    pub loader: Option<Arc<dyn ModelLoader>>,
    pub moshi_dir: PathBuf,
    pub moshi_device: String,
    pub catalog: Vec<Value>,
    pub auto_degrade: bool,
    pub vram_reserve_mb: u64,
    pub min_free_mb: u64,
    pub ready_timeout: Duration,
}

impl fmt::Debug for ManagerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagerConfig")
            .field("root", &self.root)
            .field("data_dir", &self.data_dir)
            .field("exe", &self.exe)
            .field("device", &self.device)
            .field("python", &self.python)
            .field("ffmpeg", &self.ffmpeg)
            .field("hf_token", &if self.hf_token.is_empty() { "" } else { "<redacted>" })
            .field("moshi_dir", &self.moshi_dir)
            .field("moshi_device", &self.moshi_device)
            .field("auto_degrade", &self.auto_degrade)
            .field("vram_reserve_mb", &self.vram_reserve_mb)
            .field("min_free_mb", &self.min_free_mb)
            .field("ready_timeout", &self.ready_timeout)
            .finish_non_exhaustive()
    }
}

impl ManagerConfig {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let env: HashMap<String, String> = std::env::vars().collect();
        let data_dir = root.join("data");
        let device = "gpu".to_string();
        let moshi_dir = env
            .get("HARU_MOSHI_DIR")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                root.join("vendor")
                    .join("moshi.cpp-0.8.0")
                    .join("moshi-bin-win-x64-v0.8.0-beta")
            });
        let moshi_device = if ["vulkan", "cuda", "metal", "cpu"]
            .iter()
            .any(|prefix| device.to_ascii_lowercase().starts_with(prefix))
        {
            device.clone()
        } else {
            "Vulkan0".to_string()
        };
        let auto_degrade = env_flag_enabled(env.get("HARU_AUTO_DEGRADE"));
        let vram_reserve_mb = env_u64(&env, "HARU_VRAM_RESERVE_MB", 512);
        let min_free_mb = env
            .get("HARU_MIN_FREE_VRAM_MB")
            .and_then(|value| value.trim().parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
            .map(|value| value.round() as u64)
            .unwrap_or(1_024);
        Self {
            root,
            data_dir,
            exe: None,
            device,
            python: None,
            ffmpeg: "ffmpeg".to_string(),
            hf_token: String::new(),
            env,
            log: stderr_log(),
            gpu_probe: Arc::new(NvidiaSmiProbe::default()),
            fetcher: Arc::new(ReqwestFetcher::default()),
            disk: Arc::new(SystemDiskSpace),
            loader: None,
            moshi_dir,
            moshi_device,
            catalog: Vec::new(),
            auto_degrade,
            vram_reserve_mb,
            min_free_mb,
            ready_timeout: Duration::from_secs(600),
        }
    }

    pub fn with_exe(mut self, exe: impl Into<PathBuf>) -> Self {
        self.exe = Some(exe.into());
        self
    }

    pub fn with_catalog(mut self, catalog: Vec<Value>) -> Self {
        self.catalog = catalog;
        self
    }

    pub fn with_gpu_probe(mut self, probe: Arc<dyn GpuProbe>) -> Self {
        self.gpu_probe = probe;
        self
    }

    pub fn with_fetcher(mut self, fetcher: Arc<dyn HttpFetcher>) -> Self {
        self.fetcher = fetcher;
        self
    }

    pub fn with_loader(mut self, loader: Arc<dyn ModelLoader>) -> Self {
        self.loader = Some(loader);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DegradeInfo {
    pub from: String,
    pub to: String,
    pub reason: String,
    pub at: u64,
}

impl DegradeInfo {
    fn to_value(&self, from_label: Option<&str>, to_label: Option<&str>) -> Value {
        json!({
            "from": self.from,
            "to": self.to,
            "fromLabel": from_label.unwrap_or(&self.from),
            "toLabel": to_label.unwrap_or(&self.to),
            "reason": self.reason,
            "at": self.at,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnloadReport {
    pub before: Option<GpuMemory>,
    pub after: Option<GpuMemory>,
    pub released: bool,
    pub at: u64,
}

impl UnloadReport {
    fn to_value(self) -> Value {
        json!({
            "before": self.before.map(GpuMemory::to_value),
            "after": self.after.map(GpuMemory::to_value),
            "released": self.released,
            "at": self.at,
        })
    }
}

struct ManagerState {
    active_id: Option<String>,
    client: Option<Arc<dyn ModelClient>>,
    info: Option<Value>,
    loaded_at: Option<SystemTime>,
    last_error: Option<String>,
    switching: bool,
    switch_count: u64,
    preferred_id: Option<String>,
    auto_degrade: bool,
    vram_reserve_mb: u64,
    min_free_mb: u64,
    loaded_usage_mb: Option<f64>,
    degrade: Option<DegradeInfo>,
    pressure_hits: u32,
    calm_hits: u32,
    auto_cooldown_until: Option<Instant>,
    pressure: PressureConfig,
    load_duration_ms: Option<u64>,
    last_unload: Option<UnloadReport>,
    gpu: Option<GpuMemory>,
    language_mode: String,
    model_languages: HashMap<String, String>,
}

/// Result of [`ModelManager::load`].
pub struct LoadResult {
    pub client: Arc<dyn ModelClient>,
    pub load_ms: u64,
    pub info: Option<Value>,
}

/// Options for [`ModelManager::init`].
#[derive(Debug, Clone, Default)]
pub struct InitOptions {
    pub auto_load: Option<bool>,
    pub power: Option<Value>,
}

/// Options for [`ModelManager::activate`].
#[derive(Clone, Default)]
pub struct ActivateOptions {
    pub on_progress: Option<ProgressSink>,
    pub force: bool,
    pub automatic: bool,
    pub reason: String,
}

/// Options for a resumable download.
#[derive(Clone, Default)]
pub struct DownloadOptions {
    pub on_progress: Option<ProgressSink>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub hf_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub path: PathBuf,
    pub bytes: u64,
    pub skipped: bool,
}

/// Lazy model manager. State access is short and synchronous; mutations that
/// span awaits are serialized by `switch_lock`.
pub struct ModelManager {
    config: ManagerConfig,
    state: Mutex<ManagerState>,
    catalog: std::sync::RwLock<Vec<Value>>,
    switch_lock: tokio::sync::Mutex<()>,
}

impl fmt::Debug for ModelManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelManager")
            .field("config", &self.config)
            .field("active", &self.active_id())
            .field("loaded", &self.has_client())
            .finish_non_exhaustive()
    }
}

impl ModelManager {
    pub fn new(config: ManagerConfig) -> Self {
        let catalog = config.catalog.clone();
        let state = ManagerState {
            active_id: None,
            client: None,
            info: None,
            loaded_at: None,
            last_error: None,
            switching: false,
            switch_count: 0,
            preferred_id: None,
            auto_degrade: config.auto_degrade,
            vram_reserve_mb: config.vram_reserve_mb,
            min_free_mb: config.min_free_mb,
            loaded_usage_mb: None,
            degrade: None,
            pressure_hits: 0,
            calm_hits: 0,
            auto_cooldown_until: None,
            pressure: PressureConfig::default(),
            load_duration_ms: None,
            last_unload: None,
            gpu: None,
            language_mode: "auto".to_string(),
            model_languages: HashMap::new(),
        };
        Self {
            config,
            state: Mutex::new(state),
            catalog: std::sync::RwLock::new(catalog),
            switch_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self::new(ManagerConfig::new(root))
    }

    pub fn config(&self) -> &ManagerConfig {
        &self.config
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ManagerState> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn set_catalog(&self, models: Vec<Value>) {
        match self.catalog.write() {
            Ok(mut catalog) => *catalog = models,
            Err(poisoned) => *poisoned.into_inner() = models,
        }
    }

    pub fn catalog(&self) -> Vec<Value> {
        match self.catalog.read() {
            Ok(catalog) => catalog.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub fn find_model(&self, id: &str) -> Option<Value> {
        self.catalog().iter().find(|model| model_id(model) == id).cloned()
    }

    pub fn switching(&self) -> bool {
        self.state().switching
    }

    pub fn active_id(&self) -> Option<String> {
        self.state().active_id.clone()
    }

    pub fn preferred_id(&self) -> Option<String> {
        self.state().preferred_id.clone()
    }

    pub fn has_client(&self) -> bool {
        self.state().client.is_some()
    }

    pub fn client(&self) -> Option<Arc<dyn ModelClient>> {
        self.state().client.clone()
    }

    pub fn auto_degrade(&self) -> bool {
        self.state().auto_degrade
    }

    pub fn switch_count(&self) -> u64 {
        self.state().switch_count
    }

    pub fn last_error(&self) -> Option<String> {
        self.state().last_error.clone()
    }

    pub fn last_unload(&self) -> Option<UnloadReport> {
        self.state().last_unload
    }

    // -- paths and installed files ------------------------------------------

    pub fn dir_for(&self, model: &Value) -> ModelResult<PathBuf> {
        let Some(dir) = model_dir_name(model) else {
            return Err(ModelError::new("Model has no directory."));
        };
        Ok(self.config.root.join("models").join(dir))
    }

    pub fn path_for(&self, model: &Value) -> ModelResult<PathBuf> {
        let dir = self.dir_for(model)?;
        let name = model
            .get("file")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| model_files(model).first().map(file_name).map(str::to_string))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ModelError::new("Model has no file."))?;
        Ok(dir.join(name))
    }

    pub fn file_ok(&self, model: &Value, file: &Value) -> bool {
        let Ok(dir) = self.dir_for(model) else {
            return false;
        };
        let path = dir.join(file_name(file));
        let Ok(metadata) = fs::metadata(&path) else {
            return false;
        };
        match file_size(file) {
            Some(size) => metadata.len() == size,
            None => true,
        }
    }

    /// `installed` from manager.js: every declared file exists at the expected
    /// size. SHA-256 is verified by [`verify_manifest`] and on first download.
    pub fn installed(&self, model: &Value) -> bool {
        let files = model_files(model);
        is_downloadable(model) && !files.is_empty() && files.iter().all(|file| self.file_ok(model, file))
    }

    pub fn installed_size(&self, model: &Value) -> u64 {
        let Ok(dir) = self.dir_for(model) else {
            return 0;
        };
        model_files(model)
            .iter()
            .filter_map(|file| fs::metadata(dir.join(file_name(file))).ok())
            .map(|metadata| metadata.len())
            .sum()
    }

    pub fn usable_installed(&self) -> Vec<Value> {
        self.catalog()
            .into_iter()
            .filter(|model| is_usable(model) && self.installed(model))
            .collect()
    }

    pub fn effective_language(&self, model_id: &str) -> String {
        let state = self.state();
        if let Some(override_language) = state.model_languages.get(model_id)
            && override_language != "auto"
        {
            return override_language.clone();
        }
        match state.language_mode.as_str() {
            "auto" | "" => "auto".to_string(),
            mode => mode.to_string(),
        }
    }

    pub fn language_fits(&self, model: &Value, required: &str) -> bool {
        let language = self.effective_language(model_id(model));
        if required != "auto" && language != "auto" && language != required {
            return false;
        }
        let target = if required == "auto" {
            language.as_str()
        } else {
            required
        };
        target == "auto" || model_languages(model).contains(&target)
    }

    /// `smallerFit`: the largest installed model that fits and keeps the
    /// language, capped at the requested model's VRAM estimate.
    pub fn smaller_fit(&self, requested: &Value, free: f64) -> Option<Value> {
        let required = self.effective_language(model_id(requested));
        let requested_vram = vram_estimate_mb(requested).unwrap_or(f64::INFINITY);
        let backend = model_backend(requested);
        let reserve = self.state().vram_reserve_mb;
        let mut candidates: Vec<Value> = self
            .usable_installed()
            .into_iter()
            .filter(|model| {
                !manual_download(model)
                    && model_backend(model) == backend
                    && model_id(model) != model_id(requested)
                    && vram_estimate_mb(model).is_some_and(|vram| vram < requested_vram)
                    && fits(model, free, reserve as f64)
            })
            .filter(|model| self.language_fits(model, &required))
            .collect();
        candidates.sort_by(|a, b| {
            vram_estimate_mb(b)
                .unwrap_or(0.0)
                .partial_cmp(&vram_estimate_mb(a).unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        candidates.into_iter().next()
    }

    /// `checkVram` from manager.js. Missing telemetry is distinct from zero.
    pub fn check_vram(&self, model: &Value, gpu: Option<GpuMemory>) -> ModelResult<()> {
        let Some(gpu) = gpu else {
            return Ok(());
        };
        if self.config.device.eq_ignore_ascii_case("cpu") || vram_estimate_mb(model).is_none() {
            return Ok(());
        }
        if !valid_free(&gpu) {
            return Err(ModelError::new(
                "Free GPU memory could not be determined. Check GPU telemetry and retry.",
            ));
        }
        let free = gpu.free.unwrap_or(0.0);
        let reserve = self.state().vram_reserve_mb;
        if !fits(model, free, reserve as f64) {
            return Err(ModelError::new(format!(
                "{} needs about {} MiB VRAM plus {} MiB reserve. Only {} MiB is free. Unload the other model or use a smaller quantization.",
                model_label(model),
                num_text(vram_estimate_mb(model).unwrap_or(0.0)),
                reserve,
                num_text(free),
            )));
        }
        Ok(())
    }

    /// `chooseFit`: automatic fallback to the largest smaller installed model.
    pub fn choose_fit(&self, requested: &Value, gpu: Option<GpuMemory>) -> ModelResult<Value> {
        let (auto_degrade, reserve) = {
            let state = self.state();
            (state.auto_degrade, state.vram_reserve_mb)
        };
        if let Some(gpu) = gpu
            && auto_degrade
            && !self.config.device.eq_ignore_ascii_case("cpu")
            && valid_free(&gpu)
            && vram_estimate_mb(requested).is_some()
            && !fits(requested, gpu.free.unwrap_or(0.0), reserve as f64)
            && let Some(smaller) = self.smaller_fit(requested, gpu.free.unwrap_or(0.0))
        {
            return Ok(smaller);
        }
        self.check_vram(requested, gpu)?;
        Ok(requested.clone())
    }

    // -- benchmark/state files ----------------------------------------------

    pub async fn benchmarks(&self) -> Value {
        match tokio::fs::read_to_string(&self.config.data_dir.join("model-benchmarks.json")).await {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|_| json!({})),
            Err(_) => json!({}),
        }
    }

    pub async fn read_state(&self) -> Value {
        match tokio::fs::read_to_string(self.config.data_dir.join("model-state.json")).await {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|_| json!({})),
            Err(_) => json!({}),
        }
    }

    /// Write the selection file atomically (`.tmp` then rename).
    pub async fn persist(&self) -> ModelResult<()> {
        let (active, preferred, auto_degrade, updated) = {
            let state = self.state();
            (
                state.active_id.clone(),
                state.preferred_id.clone().or_else(|| state.active_id.clone()),
                state.auto_degrade,
                now_ms(),
            )
        };
        tokio::fs::create_dir_all(&self.config.data_dir).await?;
        let path = self.config.data_dir.join("model-state.json");
        let temporary = self.config.data_dir.join("model-state.json.tmp");
        let body = serde_json::to_string_pretty(&json!({
            "schema": 1,
            "active": active,
            "preferred": preferred,
            "autoDegrade": auto_degrade,
            "updated": updated,
        }))?;
        tokio::fs::write(&temporary, body).await?;
        tokio::fs::rename(&temporary, &path).await?;
        Ok(())
    }

    // -- manifest -----------------------------------------------------------

    /// Verify every declared file's size and SHA-256. Unlike [`installed`],
    /// this reads the full files.
    pub async fn verify_manifest(&self, model: &Value) -> ManifestReport {
        let dir = self.dir_for(model).ok();
        let mut entries = Vec::new();
        let mut ok = true;
        for file in model_files(model) {
            let name = file_name(&file).to_string();
            let expected_size = file_size(&file);
            let path = dir.as_ref().map(|dir| dir.join(&name));
            let metadata = match path.as_ref() {
                Some(path) => tokio::fs::metadata(path).await.ok(),
                None => None,
            };
            let exists = metadata.is_some();
            let size = metadata.map(|metadata| metadata.len());
            let size_ok = match (expected_size, size) {
                (Some(expected), Some(size)) => expected == size,
                (Some(_), None) => false,
                (None, _) => exists,
            };
            let sha256 = file_sha256(&file).map(str::to_string);
            let sha256_ok = match (&sha256, &path, exists) {
                (Some(expected), Some(path), true) => {
                    Some(sha256_file(path).await.map(|value| &value == expected).unwrap_or(false))
                }
                (Some(_), _, _) => Some(false),
                (None, _, _) => None,
            };
            if !size_ok || sha256_ok == Some(false) {
                ok = false;
            }
            entries.push(ManifestEntry {
                name,
                path: path
                    .map(|path| path.to_string_lossy().to_string())
                    .unwrap_or_default(),
                exists,
                size,
                expected_size,
                size_ok,
                sha256,
                sha256_ok,
            });
        }
        if entries.is_empty() {
            ok = false;
        }
        ManifestReport { ok, entries }
    }

    // -- install ------------------------------------------------------------

    pub fn check_download_space(&self, model: &Value) -> ModelResult<u64> {
        let mut remaining = 0u64;
        for file in model_files(model) {
            let Some(size) = file_size(&file) else {
                continue;
            };
            if self.file_ok(model, &file) {
                continue;
            }
            let partial = self
                .dir_for(model)
                .ok()
                .and_then(|dir| fs::metadata(dir.join(format!("{}.part", file_name(&file)))).ok())
                .map(|metadata| metadata.len())
                .unwrap_or(0);
            remaining += size.saturating_sub(partial.min(size));
        }
        let need = (remaining as f64 * 1.1).ceil() as u64;
        if let Some(free) = self.config.disk.free_bytes(&self.config.root)
            && free < need
        {
            return Err(ModelError::new(format!(
                "Not enough free disk space. Need about {:.1} GiB.",
                need as f64 / 1024.0 / 1024.0 / 1024.0
            )));
        }
        Ok(need)
    }

    fn hf_url(&self, model: &Value, file: &Value) -> ModelResult<String> {
        let repo = file_repo(file)
            .or_else(|| model.get("repo").and_then(Value::as_str))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ModelError::new("Model has no Hugging Face repository."))?;
        let revision = model
            .get("revision")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or("main");
        let remote = file_remote(file).unwrap_or_else(|| file_name(file));
        Ok(format!(
            "{HF_BASE}/{repo}/resolve/{revision}/{remote}?download=true"
        ))
    }

    /// Download one pinned file with `.part` resume, SHA-256 verification and
    /// progress reporting. Existing complete files are reused.
    pub async fn download_file(
        &self,
        model: &Value,
        file: &Value,
        options: &DownloadOptions,
    ) -> ModelResult<DownloadOutcome> {
        let name = file_name(file).to_string();
        if name.is_empty() {
            return Err(ModelError::new("Model file has no name."));
        }
        let dir = self.dir_for(model)?;
        let dest = dir.join(&name);
        let part = dir.join(format!("{name}.part"));
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if let Ok(metadata) = tokio::fs::metadata(&dest).await {
            let existing = metadata.len();
            if file_size(file).is_none() || file_size(file) == Some(existing) {
                emit(
                    options.on_progress.as_ref(),
                    json!({
                        "phase": "verify",
                        "id": model_id(model),
                        "file": name,
                        "received": existing,
                        "total": file_size(file).unwrap_or(existing),
                        "percent": 1.0,
                        "bytesPerSecond": 0,
                    }),
                );
                if let Some(expected) = file_sha256(file)
                    && sha256_file(&dest).await? != expected
                {
                    return Err(ModelError::new(format!(
                        "{name} exists but failed SHA-256 verification. Move or remove the damaged file before retrying."
                    )));
                }
                return Ok(DownloadOutcome {
                    path: dest,
                    bytes: existing,
                    skipped: true,
                });
            }
            return Err(ModelError::new(format!(
                "{name} already exists with an unexpected size. Move or remove it before retrying."
            )));
        }

        let url = self.hf_url(model, file)?;
        let expected_size = file_size(file);
        let mut offset = tokio::fs::metadata(&part)
            .await
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        if expected_size.is_some_and(|size| offset >= size) {
            offset = 0;
        }
        let token = options
            .hf_token
            .clone()
            .unwrap_or_else(|| self.config.hf_token.clone());
        let mut headers = Vec::new();
        if !token.is_empty() {
            headers.push(("Authorization".to_string(), format!("Bearer {token}")));
        }
        if offset > 0 {
            headers.push(("Range".to_string(), format!("bytes={offset}-")));
        }
        let mut response = self.config.fetcher.get(&url, &headers).await?;
        if offset > 0 && response.status != 206 {
            offset = 0;
            let _ = tokio::fs::remove_file(&part).await;
            headers.retain(|(name, _)| name != "Range");
            response = self.config.fetcher.get(&url, &headers).await?;
        }
        if !(200..300).contains(&response.status) {
            return Err(ModelError::new(format!(
                "Download failed (HTTP {}) for {name}.",
                response.status
            )));
        }
        let length = response.content_length.unwrap_or(0);
        let total = expected_size.or_else(|| {
            if length > 0 {
                Some(offset + length)
            } else {
                None
            }
        });
        let mut output = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(offset > 0)
            .truncate(offset == 0)
            .open(&part)
            .await?;
        let mut received = offset;
        let mut last = Instant::now();
        let mut last_bytes = received;
        let mut speed;
        emit(
            options.on_progress.as_ref(),
            json!({
                "phase": "download",
                "id": model_id(model),
                "file": name,
                "received": received,
                "total": total,
                "percent": total.map(|total| received as f64 / total as f64),
                "bytesPerSecond": 0,
            }),
        );
        loop {
            if options
                .cancel
                .as_ref()
                .is_some_and(|cancel| cancel.load(Ordering::SeqCst))
            {
                return Err(ModelError::new("Download cancelled."));
            }
            let next = response.body.next().await;
            let Some(chunk) = next else {
                break;
            };
            let chunk = chunk?;
            output.write_all(&chunk).await?;
            received += chunk.len() as u64;
            let elapsed = last.elapsed();
            if elapsed > Duration::from_millis(500) {
                speed = (received.saturating_sub(last_bytes)) as f64 / elapsed.as_secs_f64();
                last = Instant::now();
                last_bytes = received;
                emit(
                    options.on_progress.as_ref(),
                    json!({
                        "phase": "download",
                        "id": model_id(model),
                        "file": name,
                        "received": received,
                        "total": total,
                        "percent": total.map(|total| received as f64 / total as f64),
                        "speed": speed,
                        "bytesPerSecond": speed,
                    }),
                );
            }
        }
        drop(output);
        if expected_size.is_some_and(|size| received != size) {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(ModelError::new(format!(
                "{name} download is incomplete ({received}/{} bytes). Try again; resumable data was kept only when the size matched.",
                expected_size.unwrap_or(0)
            )));
        }
        emit(
            options.on_progress.as_ref(),
            json!({
                "phase": "verify",
                "id": model_id(model),
                "file": name,
                "received": received,
                "total": total,
                "percent": total.map(|total| received as f64 / total as f64),
                "bytesPerSecond": 0,
            }),
        );
        if let Some(expected) = file_sha256(file) {
            let digest = sha256_file(&part).await?;
            if digest != expected {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(ModelError::new(format!(
                    "{name} failed SHA-256 verification (received {digest}). Retry the download."
                )));
            }
        }
        tokio::fs::rename(&part, &dest).await?;
        Ok(DownloadOutcome {
            path: dest,
            bytes: received,
            skipped: false,
        })
    }

    /// Download every declared file and report whole-model progress.
    pub async fn download_files(
        &self,
        model: &Value,
        options: &DownloadOptions,
    ) -> ModelResult<Vec<DownloadOutcome>> {
        let files = model_files(model);
        if files.is_empty() {
            return Err(ModelError::new("This model has no downloadable files."));
        }
        let known_total = files
            .iter()
            .all(|file| file_size(file).is_some_and(|size| size > 0));
        let total = if known_total {
            Some(files.iter().filter_map(file_size).sum::<u64>())
        } else {
            None
        };
        let completed = Arc::new(AtomicU64::new(0));
        let mut outcomes = Vec::new();
        let count = files.len();
        for (index, file) in files.iter().enumerate() {
            let report = {
                let completed = completed.clone();
                let source = options.on_progress.clone();
                let id = model_id(model).to_string();
                let name = file_name(file).to_string();
                let sink: ProgressSink = Arc::new(move |progress: Value| {
                    let prior = completed.load(Ordering::SeqCst);
                    let current_received = progress
                        .get("received")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let current_total = progress.get("total").and_then(Value::as_u64);
                    let received = prior + current_received;
                    let effective_total = total.or_else(|| {
                        if index == count - 1 {
                            current_total.map(|value| prior + value)
                        } else {
                            None
                        }
                    });
                    if let Some(sink) = &source {
                        sink(json!({
                            "phase": progress.get("phase").cloned().unwrap_or_else(|| json!("download")),
                            "id": id,
                            "file": name,
                            "fileIndex": index + 1,
                            "fileCount": count,
                            "received": received,
                            "total": effective_total,
                            "percent": effective_total.map(|total| (received as f64 / total as f64).min(1.0)),
                            "currentFileReceived": progress.get("received").cloned().unwrap_or(Value::Null),
                            "currentFileTotal": current_total,
                            "bytesPerSecond": progress.get("bytesPerSecond").and_then(Value::as_f64).unwrap_or(0.0),
                        }));
                    }
                });
                Some(sink)
            };
            emit(
                report.as_ref(),
                json!({
                    "phase": "download",
                    "received": 0,
                    "total": file_size(file),
                    "bytesPerSecond": 0,
                }),
            );
            let child = DownloadOptions {
                on_progress: report,
                cancel: options.cancel.clone(),
                hf_token: options.hf_token.clone(),
            };
            let outcome = self.download_file(model, file, &child).await?;
            completed.fetch_add(
                outcome.bytes.max(file_size(file).unwrap_or(0)),
                Ordering::SeqCst,
            );
            outcomes.push(outcome);
        }
        Ok(outcomes)
    }

    pub async fn install(&self, id: &str, on_progress: Option<ProgressSink>) -> ModelResult<Value> {
        if self.switching() {
            return Err(ModelError::new("A model switch is in progress."));
        }
        let model = self
            .find_model(id)
            .ok_or_else(|| ModelError::new("Unknown model."))?;
        if !is_downloadable(&model) {
            return Err(ModelError::new(format!(
                "{} cannot be downloaded: {}",
                model_label(&model),
                support_reason(&model)
            )));
        }
        if self.installed(&model) {
            emit(
                on_progress.as_ref(),
                json!({"phase": "installed", "id": id, "label": model_label(&model)}),
            );
            return Ok(json!({"installed": true, "reused": true, "model": model}));
        }
        if model_backend(&model) == "moshi" {
            return Err(ModelError::new(
                "The moshi.cpp runtime installer is not ported to the Rust runtime yet.",
            ));
        }
        self.check_download_space(&model)?;
        let options = DownloadOptions {
            on_progress: on_progress.clone(),
            ..DownloadOptions::default()
        };
        self.download_files(&model, &options).await?;
        if !self.installed(&model) {
            return Err(ModelError::new(format!(
                "{} files are incomplete after download.",
                model_label(&model)
            )));
        }
        emit(
            on_progress.as_ref(),
            json!({"phase": "installed", "id": id, "label": model_label(&model)}),
        );
        Ok(json!({"installed": true, "reused": false, "model": model}))
    }

    pub async fn remove(&self, id: &str) -> ModelResult<Value> {
        if self.switching() {
            return Err(ModelError::new("A model switch is in progress."));
        }
        let model = self
            .find_model(id)
            .ok_or_else(|| ModelError::new("Unknown model."))?;
        if self.active_id().as_deref() == Some(id) {
            return Err(ModelError::new(
                "Switch to another model before removing this one.",
            ));
        }
        let dir = self.dir_for(&model)?;
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let clear_preferred = {
            let mut state = self.state();
            if state.preferred_id.as_deref() == Some(id) {
                state.preferred_id = state.active_id.clone();
                state.degrade = None;
                true
            } else {
                false
            }
        };
        if clear_preferred {
            self.persist().await?;
        }
        Ok(json!({"removed": true}))
    }

    // -- lifecycle ----------------------------------------------------------

    pub async fn init(&self, options: InitOptions) -> Value {
        let state_file = self.read_state().await;
        if let Some(auto) = state_file.get("autoDegrade").and_then(Value::as_bool) {
            self.state().auto_degrade = auto;
        }
        if let Some(power) = &options.power {
            self.apply_power_settings(power);
        }
        let saved = state_file
            .get("preferred")
            .and_then(Value::as_str)
            .or_else(|| state_file.get("active").and_then(Value::as_str));
        let wanted_id = saved.map(migrate_s2s_model_id);
        self.state().preferred_id = wanted_id.clone();
        let mut installed: Vec<Value> = self.usable_installed();
        installed.retain(|model| {
            !manual_download(model) || wanted_id.as_deref() == Some(model_id(model))
        });
        let auto_load = options.auto_load.unwrap_or(true);
        if installed.is_empty() && !auto_load {
            self.state().active_id = None;
            return self.current();
        }
        if installed.is_empty() {
            self.state().last_error =
                Some("No AI model is installed. Run START.cmd once to download the default model.".to_string());
            self.state().active_id = None;
            return self.current();
        }
        let wanted = wanted_id
            .as_deref()
            .and_then(|id| self.find_model(id));
        if let Some(wanted) = &wanted
            && (!is_usable(wanted) || !self.installed(wanted))
        {
            self.state().active_id = None;
            self.state().last_error = Some(format!(
                "{} is selected but {}. Open /model to download or choose another model.",
                model_label(wanted),
                if is_usable(wanted) {
                    "its files are incomplete"
                } else {
                    "it is not usable on this PC"
                }
            ));
            return self.current();
        }
        let target = wanted
            .clone()
            .or_else(|| {
                installed
                    .iter()
                    .find(|model| model_id(model) == DEFAULT_S2S_MODEL_ID)
                    .cloned()
            })
            .or_else(|| installed.first().cloned())
            .expect("installed is not empty");
        {
            let mut state = self.state();
            state.preferred_id = Some(model_id(&target).to_string());
            state.active_id = Some(model_id(&target).to_string());
        }
        if auto_load {
            let gpu = self.config.gpu_probe.memory().await;
            match self.choose_fit(&target, gpu) {
                Ok(fit) => {
                    if model_id(&fit) != model_id(&target) {
                        let reason = format!(
                            "Only {} MiB VRAM was free at startup.",
                            num_text(gpu.and_then(|gpu| gpu.free).unwrap_or(0.0))
                        );
                        self.state().degrade = Some(DegradeInfo {
                            from: model_id(&target).to_string(),
                            to: model_id(&fit).to_string(),
                            reason: reason.clone(),
                            at: now_ms(),
                        });
                        (self.config.log)(&format!(
                            "[Models] {} needs about {} VRAM; only {} is free at startup, so {} is loaded for this session. The saved selection stays {}.",
                            model_label(&target),
                            fmt_mb(vram_estimate_mb(&target).unwrap_or(0.0)),
                            fmt_mb(gpu.and_then(|gpu| gpu.free).unwrap_or(0.0)),
                            model_label(&fit),
                            model_label(&target),
                        ));
                    }
                    match self.load(model_id(&fit)).await {
                        Ok(_) => {
                            self.state().active_id = Some(model_id(&fit).to_string());
                            let _ = self.persist().await;
                        }
                        Err(error) => {
                            self.state().last_error = Some(error.message().to_string());
                            (self.config.log)(&format!(
                                "[Models] {} could not load: {}",
                                model_label(&target),
                                error.message()
                            ));
                        }
                    }
                }
                Err(error) => {
                    self.state().last_error = Some(error.message().to_string());
                    (self.config.log)(&format!(
                        "[Models] {} could not load: {}",
                        model_label(&target),
                        error.message()
                    ));
                }
            }
        }
        self.current()
    }

    /// Load one backend for an installed, usable model without changing the
    /// selection (`activate`/`init` own that).
    pub async fn load(&self, id: &str) -> ModelResult<LoadResult> {
        let model = self
            .find_model(id)
            .ok_or_else(|| ModelError::new("Unknown model."))?;
        if !is_usable(&model) {
            return Err(ModelError::new(format!(
                "{} is not usable on this machine: {}",
                model_label(&model),
                support_reason(&model)
            )));
        }
        if !self.installed(&model) {
            return Err(ModelError::new(format!(
                "{} is not installed.",
                model_label(&model)
            )));
        }
        let gpu = self.config.gpu_probe.memory().await;
        // A different process may have taken memory since selection.
        self.check_vram(&model, gpu)?;
        let backend = model_backend(&model).to_string();
        if backend == "speechcpp" {
            let exe_missing = self
                .config
                .exe
                .as_ref()
                .is_none_or(|exe| !exe.exists());
            if exe_missing {
                return Err(ModelError::new(
                    "The speech.cpp runtime is missing. Run START.cmd to restore it.",
                ));
            }
        }
        let dir = self.dir_for(&model)?;
        let path = self.path_for(&model)?;
        let loader: Arc<dyn ModelLoader> = self
            .config
            .loader
            .clone()
            .unwrap_or_else(|| Arc::new(SpeechCppLoader));
        let spec = LaunchSpec {
            model: model.clone(),
            backend: backend.clone(),
            exe: self.config.exe.clone(),
            dir,
            path,
            label: model_label(&model).to_string(),
            short: model_short(&model).to_string(),
            device: self.config.device.clone(),
            root: self.config.root.clone(),
            moshi_dir: self.config.moshi_dir.clone(),
            moshi_device: self.config.moshi_device.clone(),
            env: self.config.env.clone(),
            log: self.config.log.clone(),
            ready_timeout: self.config.ready_timeout,
        };
        let started = Instant::now();
        let client = loader.load(&spec).await?;
        let info = client.info().or(client.model_info().await);
        let load_ms = started.elapsed().as_millis() as u64;
        let gpu_after = self.config.gpu_probe.memory().await;
        let loaded_usage = match (gpu, gpu_after) {
            (Some(before), Some(after)) => Some(
                (after.used.unwrap_or(0.0) - before.used.unwrap_or(0.0)).max(0.0),
            ),
            _ => vram_estimate_mb(&model),
        };
        {
            let mut state = self.state();
            state.client = Some(client.clone());
            state.info = info.clone();
            state.loaded_at = Some(SystemTime::now());
            state.loaded_usage_mb = loaded_usage;
            state.last_error = None;
            state.load_duration_ms = Some(load_ms);
        }
        Ok(LoadResult {
            client,
            load_ms,
            info,
        })
    }

    pub async fn unload(&self) -> ModelResult<()> {
        let before = self.config.gpu_probe.memory().await;
        let client = {
            let mut state = self.state();
            state.info = None;
            state.client.take()
        };
        let Some(client) = client else {
            self.state().last_unload = Some(UnloadReport {
                before,
                after: before,
                released: true,
                at: now_ms(),
            });
            return Ok(());
        };
        client.unload().await;
        let mut after = before;
        if before.is_some() {
            for _ in 0..40 {
                let gpu = self.config.gpu_probe.memory().await;
                let enough = match (gpu, before) {
                    (None, _) => true,
                    (Some(gpu), Some(before)) => {
                        gpu.used.unwrap_or(0.0)
                            <= (2_400.0f64).max(before.used.unwrap_or(0.0) - 1_500.0)
                    }
                    (Some(_), None) => true,
                };
                if enough {
                    after = gpu.or(after);
                    break;
                }
                after = gpu;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        let released = match (before, after) {
            (None, _) | (_, None) => true,
            (Some(before), Some(after)) => {
                before.used.unwrap_or(0.0) - after.used.unwrap_or(0.0) >= 512.0
                    || after.used.unwrap_or(0.0) <= 2_600.0
            }
        };
        self.state().last_unload = Some(UnloadReport {
            before,
            after,
            released,
            at: now_ms(),
        });
        if !released && self.switching() {
            return Err(ModelError::new(
                "The previous model did not release GPU memory. Another GPU process may be holding VRAM; close it and retry.",
            ));
        }
        Ok(())
    }

    pub async fn activate(&self, id: &str, options: ActivateOptions) -> ModelResult<Value> {
        let _guard = match self.switch_lock.try_lock() {
            Ok(guard) => guard,
            Err(_) => return Err(ModelError::new("A model switch is already in progress.")),
        };
        if self.switching() {
            return Err(ModelError::new("A model switch is already in progress."));
        }
        let next = self
            .find_model(id)
            .ok_or_else(|| ModelError::new("Unknown model."))?;
        if !is_usable(&next) {
            return Err(ModelError::new(format!(
                "{} is not usable: {}",
                model_label(&next),
                support_reason(&next)
            )));
        }
        if !self.installed(&next) {
            return Err(ModelError::new(format!(
                "{} is not installed yet. Download it first.",
                model_label(&next)
            )));
        }
        if self.active_id().as_deref() == Some(id) && self.has_client() && !options.force {
            return Ok(json!({"changed": false, "model": self.current()}));
        }
        let previous = self.active_id();
        let previous_was_loaded = self.has_client();
        self.state().switching = true;
        let mut freed = true;
        let mut fit = next.clone();
        let result = self
            .activate_switch(id, &next, previous.clone(), &options, &mut freed, &mut fit)
            .await;
        match result {
            Ok(value) => {
                self.state().switching = false;
                Ok(value)
            }
            Err(error) => {
                let failed = model_id(&fit).to_string();
                let reason_text = error.message().to_string();
                (self.config.log)(&format!(
                    "[Models] {} failed to load: {reason_text}",
                    model_label(&next)
                ));
                self.state().last_error = Some(reason_text.clone());
                if let Some(progress) = &options.on_progress {
                    progress(json!({"phase": "rollback", "reason": reason_text}));
                }
                let mut rolled_back = false;
                if freed
                    && previous_was_loaded
                    && let Some(previous) = previous.as_deref()
                    && previous != failed.as_str()
                {
                    match self.reload_previous(previous).await {
                        Ok(()) => rolled_back = true,
                        Err(rollback) => {
                            self.state().last_error = Some(format!(
                                "{reason_text} Previous model also failed to reload: {}",
                                rollback.message()
                            ));
                        }
                    }
                }
                self.state().switching = false;
                Err(ModelError::new(format!(
                    "{} could not be loaded. {reason_text}{}",
                    model_label(&next),
                    if rolled_back {
                        " The previous model was restored."
                    } else {
                        ""
                    }
                ))
                .with_rolled_back(rolled_back))
            }
        }
    }

    async fn activate_switch(
        &self,
        id: &str,
        next: &Value,
        _previous: Option<String>,
        options: &ActivateOptions,
        freed: &mut bool,
        fit: &mut Value,
    ) -> ModelResult<Value> {
        let started = Instant::now();
        if let Some(progress) = &options.on_progress {
            progress(json!({"phase": "unload", "from": self.active_id()}));
        }
        if let Err(error) = self.unload().await {
            *freed = false;
            return Err(error);
        }
        let gpu = self.config.gpu_probe.memory().await;
        let preferred = if options.automatic {
            self.preferred_id().and_then(|id| self.find_model(&id))
        } else {
            None
        };
        let capped = preferred.as_ref().is_some_and(|preferred| {
            vram_estimate_mb(next).unwrap_or(f64::INFINITY)
                > vram_estimate_mb(preferred).unwrap_or(f64::INFINITY)
        });
        *fit = self.choose_fit(
            if capped {
                preferred.as_ref().unwrap()
            } else {
                next
            },
            gpu,
        )?;
        if model_id(fit) != model_id(next) {
            let why = if options.reason.is_empty() {
                format!(
                    "Only {} MiB VRAM was free.",
                    num_text(gpu.and_then(|gpu| gpu.free).unwrap_or(0.0))
                )
            } else {
                options.reason.clone()
            };
            (self.config.log)(&format!(
                "[Models] {} does not fit; loading {} instead. The saved selection stays {}.",
                model_label(next),
                model_label(fit),
                model_label(next)
            ));
            if let Some(progress) = &options.on_progress {
                progress(json!({
                    "phase": "degrade",
                    "from": model_id(next),
                    "to": model_id(fit),
                    "label": model_label(fit),
                    "reason": why,
                }));
            }
        }
        if let Some(progress) = &options.on_progress {
            progress(json!({"phase": "load", "id": model_id(fit), "label": model_label(fit)}));
        }
        let loaded = self.load(model_id(fit)).await?;
        let fit_id = model_id(fit).to_string();
        let next_id = model_id(next).to_string();
        let degrade = if fit_id != next_id {
            Some(DegradeInfo {
                from: next_id.clone(),
                to: fit_id.clone(),
                reason: if options.reason.is_empty() {
                    format!(
                        "Only {} MiB VRAM was free.",
                        num_text(gpu.and_then(|gpu| gpu.free).unwrap_or(0.0))
                    )
                } else {
                    options.reason.clone()
                },
                at: now_ms(),
            })
        } else if options.automatic
            && self
                .preferred_id()
                .is_some_and(|preferred| preferred != fit_id)
        {
            Some(DegradeInfo {
                from: self.preferred_id().unwrap_or_default(),
                to: fit_id.clone(),
                reason: if options.reason.is_empty() {
                    "GPU pressure".to_string()
                } else {
                    options.reason.clone()
                },
                at: now_ms(),
            })
        } else {
            None
        };
        {
            let mut state = self.state();
            state.active_id = Some(fit_id.clone());
            if !options.automatic || state.preferred_id.is_none() {
                state.preferred_id = Some(id.to_string());
            }
            state.degrade = degrade;
            state.switch_count += 1;
        }
        self.persist().await?;
        let after = self.config.gpu_probe.memory().await;
        if let Some(progress) = &options.on_progress {
            progress(json!({"phase": "ready", "id": fit_id, "label": model_label(fit)}));
        }
        let reason = self
            .state()
            .degrade
            .as_ref()
            .map(|degrade| degrade.reason.clone());
        Ok(json!({
            "changed": true,
            "degraded": model_id(fit) != next_id.as_str(),
            "requested": id,
            "reason": reason,
            "loadMs": loaded.load_ms,
            "totalMs": started.elapsed().as_millis() as u64,
            "info": loaded.info,
            "model": self.current(),
            "gpu": after.map(GpuMemory::to_value),
        }))
    }

    async fn reload_previous(&self, previous: &str) -> ModelResult<()> {
        self.unload().await?;
        self.load(previous).await?;
        self.state().active_id = Some(previous.to_string());
        self.persist().await?;
        Ok(())
    }

    pub async fn set_auto_degrade(&self, on: bool) -> ModelResult<Value> {
        self.state().auto_degrade = on;
        self.persist().await?;
        Ok(json!({"autoDegrade": on}))
    }

    pub fn pressure_settings(&self) -> Value {
        let state = self.state();
        merge_json(
            json!({
                "autoDowngrade": state.auto_degrade,
                "vramReserveMb": state.vram_reserve_mb,
                "minFreeVramMb": state.min_free_mb,
            }),
            &state.pressure.to_value(),
        )
    }

    /// Apply validated `/api/power` knobs. Out-of-range or non-numeric values
    /// are ignored, exactly like `applyPowerSettings`.
    pub fn apply_power_settings(&self, settings: &Value) -> Value {
        let mut state = self.state();
        if let Some(auto) = settings.get("autoDowngrade").and_then(Value::as_bool) {
            state.auto_degrade = auto;
        }
        if let Some(language) = settings.get("languageMode").and_then(Value::as_str) {
            state.language_mode = language.to_string();
        }
        if let Some(languages) = settings.get("modelLanguages").and_then(Value::as_object) {
            state.model_languages = languages
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|value| (key.clone(), value.to_string()))
                })
                .collect();
        }
        if let Some(reserve) = rounded_in_range(settings.get("vramReserveMb"), 0, 8_192) {
            state.vram_reserve_mb = reserve as u64;
        }
        if let Some(min_free) = rounded_in_range(settings.get("minFreeVramMb"), 0, 8_192) {
            state.min_free_mb = min_free as u64;
        }
        if let Some(util) = rounded_in_range(settings.get("pressureUtilPercent"), 0, 100) {
            state.pressure.pressure_util = util as u64;
        }
        if let Some(free) = rounded_in_range(settings.get("pressureFreeVramMb"), 0, 65_536) {
            state.pressure.pressure_free_mb = free as u64;
        }
        if let Some(hits) = rounded_in_range(settings.get("pressureHits"), 1, 10) {
            state.pressure.pressure_hits = hits as u32;
        }
        if let Some(hits) = rounded_in_range(settings.get("restoreHits"), 1, 10) {
            state.pressure.restore_hits = hits as u32;
        }
        if let Some(cooldown) =
            rounded_in_range(settings.get("downgradeCooldownMs"), 0, 3_600_000)
        {
            state.pressure.downgrade_cooldown_ms = cooldown as u64;
        }
        if let Some(cooldown) = rounded_in_range(settings.get("restoreCooldownMs"), 0, 3_600_000) {
            state.pressure.restore_cooldown_ms = cooldown as u64;
        }
        let auto = state.auto_degrade;
        let reserve = state.vram_reserve_mb;
        let min_free = state.min_free_mb;
        let pressure = state.pressure;
        drop(state);
        merge_json(
            json!({
                "autoDowngrade": auto,
                "vramReserveMb": reserve,
                "minFreeVramMb": min_free,
            }),
            &pressure.to_value(),
        )
    }

    // -- state views --------------------------------------------------------

    pub fn current(&self) -> Value {
        let state = self.state();
        let catalog = self.catalog();
        let active = state
            .active_id
            .as_deref()
            .and_then(|id| find_model(&catalog, id));
        let preferred = state
            .preferred_id
            .as_deref()
            .and_then(|id| find_model(&catalog, id));
        let degraded = state.degrade.as_ref().and_then(|degrade| {
            (Some(degrade.to.as_str()) == state.active_id.as_deref()).then(|| {
                degrade.to_value(
                    find_model(&catalog, &degrade.from).map(model_label),
                    active.map(model_label),
                )
            })
        });
        json!({
            "id": state.active_id,
            "label": active.map(model_label).unwrap_or("None"),
            "backend": active.and_then(|model| model.get("backend")).cloned().unwrap_or(Value::Null),
            "quantization": active.and_then(|model| model.get("quantization")).cloned().unwrap_or(Value::Null),
            "loaded": state.client.is_some(),
            "switching": state.switching,
            "loadMs": state.load_duration_ms,
            "info": state.info,
            "lastError": state.last_error,
            "gpu": state.gpu.map(GpuMemory::to_value),
            "lastUnload": state.last_unload.map(UnloadReport::to_value),
            "preferredId": state.preferred_id,
            "preferredLabel": preferred.map(model_label),
            "degraded": degraded,
            "autoDegrade": state.auto_degrade,
            "vramReserveMb": state.vram_reserve_mb,
        })
    }

    pub async fn list(&self) -> Value {
        let benchmarks = self.benchmarks().await;
        let (active, loaded) = {
            let state = self.state();
            (state.active_id.clone(), state.client.is_some())
        };
        let models: Vec<Value> = self
            .catalog()
            .into_iter()
            .map(|model| {
                let id = model_id(&model);
                let benchmark = benchmarks.get(id).cloned().unwrap_or(Value::Null);
                merge_json(
                    model.clone(),
                    &json!({
                        "installed": self.installed(&model),
                        "active": Some(id) == active.as_deref(),
                        "loaded": Some(id) == active.as_deref() && loaded,
                        "sizeOnDisk": self.installed_size(&model),
                        "benchmark": benchmark,
                    }),
                )
            })
            .collect();
        Value::Array(models)
    }

    pub async fn detail(&self, id: &str) -> Option<Value> {
        self.list()
            .await
            .as_array()
            .and_then(|models| models.iter().find(|model| model_id(model) == id).cloned())
    }

    pub async fn health(&self) -> Value {
        let gpu = self.config.gpu_probe.memory().await;
        self.state().gpu = gpu;
        let client = self.client();
        let ready = match client {
            Some(client) => client
                .ready()
                .await
                .map(|value| value.get("ready").and_then(Value::as_bool) == Some(true))
                .unwrap_or(false),
            None => false,
        };
        json!({
            "ready": ready,
            "active": self.current(),
            "gpu": gpu.map(GpuMemory::to_value),
            "switching": self.switching(),
        })
    }

    /// The live client or the same user-facing error as the JavaScript host.
    pub fn require_client(&self) -> ModelResult<Arc<dyn ModelClient>> {
        let state = self.state();
        let Some(client) = state.client.clone() else {
            return Err(ModelError::new(match &state.last_error {
                Some(error) => format!(
                    "The selected model is not loaded: {error} Open /model to retry or choose another model."
                ),
                None => "No model is loaded. Open /model to choose one.".to_string(),
            }));
        };
        if state.switching {
            return Err(ModelError::new(
                "A model switch is in progress. Try again when it finishes.",
            ));
        }
        Ok(client)
    }

    pub async fn benchmark(&self, id: &str, request: &Value) -> ModelResult<Value> {
        let client = self
            .client()
            .ok_or_else(|| ModelError::new("Benchmark can only run on the loaded model."))?;
        if self.active_id().as_deref() != Some(id) {
            return Err(ModelError::new("Benchmark can only run on the loaded model."));
        }
        let options = request.get("options").cloned().unwrap_or_else(|| json!({}));
        let reference = request
            .get("referenceWavBase64")
            .and_then(Value::as_str)
            .and_then(|value| base64::engine::general_purpose::STANDARD.decode(value).ok());
        let frames = request
            .get("frames")
            .and_then(Value::as_u64)
            .unwrap_or(60) as u32;
        let gpu_before = self.config.gpu_probe.memory().await;
        let result = client
            .benchmark(
                options,
                reference.as_deref(),
                frames,
                Some(self.config.gpu_probe.clone()),
            )
            .await?;
        let gpu_after = self.config.gpu_probe.memory().await;
        let record = merge_json(
            result,
            &json!({
                "measuredAt": iso8601_now(),
                "gpuBefore": gpu_before.map(GpuMemory::to_value),
                "gpuAfter": gpu_after.map(GpuMemory::to_value),
            }),
        );
        let mut all = self.benchmarks().await;
        if !all.is_object() {
            all = json!({});
        }
        if let Some(object) = all.as_object_mut() {
            object.insert(id.to_string(), record.clone());
        }
        tokio::fs::create_dir_all(&self.config.data_dir).await?;
        let body = serde_json::to_string_pretty(&all)?;
        tokio::fs::write(self.config.data_dir.join("model-benchmarks.json"), body).await?;
        Ok(record)
    }
}

fn num_text(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn value_to_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn rounded_in_range(value: Option<&Value>, min: i64, max: i64) -> Option<i64> {
    let number = value_to_f64(value)?;
    if !number.is_finite() {
        return None;
    }
    let rounded = number.round();
    if rounded < min as f64 || rounded > max as f64 {
        None
    } else {
        Some(rounded as i64)
    }
}


// ---------------------------------------------------------------------------
// GPU pressure / headroom (`enforceHeadroom` in manager.js).
// ---------------------------------------------------------------------------

/// Callback used by tests/hosts to replace `activate` during an automatic
/// switch.
pub type SwitchFn = Arc<
    dyn Fn(String, ActivateOptions) -> BoxFuture<'static, ModelResult<Value>> + Send + Sync,
>;

/// Options for [`ModelManager::enforce_headroom`].
#[derive(Clone)]
pub struct HeadroomOptions {
    pub busy: bool,
    pub reason: String,
    pub immediate: bool,
    pub restore: bool,
    pub switch_model: Option<SwitchFn>,
}

impl Default for HeadroomOptions {
    fn default() -> Self {
        Self {
            busy: false,
            reason: "heavy GPU load".to_string(),
            immediate: false,
            restore: true,
            switch_model: None,
        }
    }
}

/// Full input of the headroom decision. Tests can build this directly with
/// synthetic GPU numbers and model descriptors.
#[derive(Debug, Clone)]
pub struct HeadroomInput {
    pub auto_degrade: bool,
    pub busy: bool,
    pub switching: bool,
    pub has_client: bool,
    pub active_id: Option<String>,
    pub current: Option<Value>,
    pub smaller: Option<Value>,
    pub preferred: Option<Value>,
    pub preferred_installed: bool,
    pub preferred_language_ok: bool,
    pub cooldown: bool,
    pub device: String,
    pub gpu: Option<GpuMemory>,
    pub loaded_usage_mb: Option<f64>,
    pub pressure: PressureConfig,
    pub min_free_mb: u64,
    pub vram_reserve_mb: u64,
    pub immediate: bool,
    pub restore: bool,
    pub pressure_hits: u32,
    pub calm_hits: u32,
}

/// Decision produced by [`decide_headroom`]. The manager executes it; tests
/// assert on it without a worker or GPU.
#[derive(Debug, Clone, PartialEq)]
pub enum HeadroomDecision {
    Skip(&'static str),
    PressurePending { gpu: GpuMemory },
    NoSmaller { gpu: GpuMemory, reason: &'static str },
    Downgrade { model: Value, gpu: GpuMemory },
    Calm { gpu: GpuMemory },
    Waiting { gpu: GpuMemory, reason: &'static str },
    RestorePending { gpu: GpuMemory },
    Restore { model: Value, gpu: GpuMemory },
}

/// Pure `enforceHeadroom` policy. Counters in the input are expected to be
/// already incremented for the current check, matching the JS order.
pub fn decide_headroom(input: &HeadroomInput) -> HeadroomDecision {
    if !input.auto_degrade {
        return HeadroomDecision::Skip("disabled");
    }
    if input.busy {
        return HeadroomDecision::Skip("busy");
    }
    if input.switching {
        return HeadroomDecision::Skip("switching");
    }
    if !input.has_client || input.active_id.is_none() {
        return HeadroomDecision::Skip("no model");
    }
    if input.cooldown {
        return HeadroomDecision::Skip("cooldown");
    }
    if input.device.eq_ignore_ascii_case("cpu") {
        return HeadroomDecision::Skip("cpu");
    }
    let Some(gpu) = input.gpu else {
        return HeadroomDecision::Skip("no gpu telemetry");
    };
    if !valid_free(&gpu) {
        return HeadroomDecision::Skip("no gpu telemetry");
    }
    let Some(current) = input.current.as_ref() else {
        return HeadroomDecision::Skip("unknown model");
    };
    let free = gpu.free.unwrap_or(0.0);
    let own = input
        .loaded_usage_mb
        .filter(|value| value.is_finite())
        .or_else(|| vram_estimate_mb(current))
        .unwrap_or(0.0);
    let capacity = (free + own).min(gpu.total);
    let pressure = free < input.min_free_mb as f64
        || (gpu.util.unwrap_or(0.0) >= input.pressure.pressure_util as f64
            && free < input.pressure.pressure_free_mb as f64);
    if pressure {
        let threshold = if input.immediate {
            1
        } else {
            input.pressure.pressure_hits.max(1)
        };
        if input.pressure_hits < threshold {
            return HeadroomDecision::PressurePending { gpu };
        }
        return match input.smaller.clone() {
            Some(model) => HeadroomDecision::Downgrade { model, gpu },
            None => HeadroomDecision::NoSmaller {
                gpu,
                reason: "No smaller installed model fits the remaining VRAM.",
            },
        };
    }

    if !input.restore
        || input
            .preferred
            .as_ref()
            .is_none_or(|preferred| Some(model_id(preferred)) == input.active_id.as_deref())
    {
        return HeadroomDecision::Calm { gpu };
    }
    let preferred = input.preferred.as_ref().expect("checked above");
    if !input.preferred_installed {
        return HeadroomDecision::Calm { gpu };
    }
    if !input.preferred_language_ok {
        return HeadroomDecision::Waiting {
            gpu,
            reason: "Preferred model does not support the selected language",
        };
    }
    if !fits(
        preferred,
        capacity,
        input.min_free_mb.max(input.vram_reserve_mb) as f64,
    ) {
        return HeadroomDecision::Waiting {
            gpu,
            reason: "VRAM still tight",
        };
    }
    if !input.immediate && input.calm_hits < input.pressure.restore_hits.max(1) {
        return HeadroomDecision::RestorePending { gpu };
    }
    HeadroomDecision::Restore {
        model: preferred.clone(),
        gpu,
    }
}

impl ModelManager {
    /// Automatic GPU pressure handling. Never runs during a call or a switch.
    pub async fn enforce_headroom(&self, options: HeadroomOptions) -> Value {
        let auto_degrade = self.auto_degrade();
        if !auto_degrade {
            return json!({"changed": false, "skipped": "disabled"});
        }
        if options.busy {
            return json!({"changed": false, "skipped": "busy"});
        }
        if self.switching() {
            return json!({"changed": false, "skipped": "switching"});
        }
        if !self.has_client() || self.active_id().is_none() {
            return json!({"changed": false, "skipped": "no model"});
        }
        if self
            .state()
            .auto_cooldown_until
            .is_some_and(|until| Instant::now() < until)
        {
            return json!({"changed": false, "skipped": "cooldown"});
        }
        let gpu = self.config.gpu_probe.memory().await;
        if self.config.device.eq_ignore_ascii_case("cpu") {
            return json!({"changed": false, "skipped": "cpu"});
        }
        let Some(gpu) = gpu.filter(valid_free) else {
            return json!({"changed": false, "skipped": "no gpu telemetry"});
        };
        let active_id = self.active_id().unwrap_or_default();
        let Some(current) = self.find_model(&active_id) else {
            return json!({"changed": false, "skipped": "unknown model"});
        };
        let free = gpu.free.unwrap_or(0.0);
        let (loaded_usage_mb, min_free_mb, vram_reserve_mb, pressure_config) = {
            let state = self.state();
            (
                state.loaded_usage_mb,
                state.min_free_mb,
                state.vram_reserve_mb,
                state.pressure,
            )
        };
        let own = loaded_usage_mb
            .filter(|value| value.is_finite())
            .or_else(|| vram_estimate_mb(&current))
            .unwrap_or(0.0);
        let capacity = (free + own).min(gpu.total);
        let pressure = free < min_free_mb as f64
            || (gpu.util.unwrap_or(0.0) >= pressure_config.pressure_util as f64
                && free < pressure_config.pressure_free_mb as f64);
        let (pressure_hits, calm_hits) = {
            let mut state = self.state();
            if pressure {
                state.pressure_hits += 1;
                state.calm_hits = 0;
            } else {
                state.pressure_hits = 0;
                state.calm_hits += 1;
            }
            (state.pressure_hits, state.calm_hits)
        };
        let smaller = if pressure {
            self.smaller_fit(&current, capacity)
        } else {
            None
        };
        let preferred = self.preferred_id().and_then(|id| self.find_model(&id));
        let preferred_installed = preferred
            .as_ref()
            .is_some_and(|preferred| self.installed(preferred));
        let preferred_language_ok = preferred
            .as_ref()
            .is_some_and(|preferred| self.language_fits(preferred, "auto"));
        let input = HeadroomInput {
            auto_degrade: true,
            busy: false,
            switching: false,
            has_client: true,
            active_id: Some(active_id),
            current: Some(current.clone()),
            smaller,
            preferred: preferred.clone(),
            preferred_installed,
            preferred_language_ok,
            cooldown: false,
            device: self.config.device.clone(),
            gpu: Some(gpu),
            loaded_usage_mb,
            pressure: pressure_config,
            min_free_mb,
            vram_reserve_mb,
            immediate: options.immediate,
            restore: options.restore,
            pressure_hits,
            calm_hits,
        };
        let gpu_value = gpu.to_value();
        match decide_headroom(&input) {
            HeadroomDecision::Skip(reason) => json!({"changed": false, "skipped": reason}),
            HeadroomDecision::PressurePending { .. } => json!({
                "changed": false,
                "pressure": true,
                "pending": true,
                "gpu": gpu_value,
                "active": self.current(),
            }),
            HeadroomDecision::NoSmaller { reason, .. } => json!({
                "changed": false,
                "pressure": true,
                "gpu": gpu_value,
                "reason": reason,
            }),
            HeadroomDecision::Downgrade { model, .. } => {
                let switch = self
                    .auto_switch(&options, &model, &options.reason)
                    .await;
                self.state().pressure_hits = 0;
                self.state().auto_cooldown_until = Some(
                    Instant::now()
                        + Duration::from_millis(pressure_config.downgrade_cooldown_ms),
                );
                match switch {
                    Ok(result) => merge_json(
                        result,
                        &json!({"pressure": true, "gpu": gpu_value}),
                    ),
                    Err(error) => json!({
                        "changed": false,
                        "pressure": true,
                        "gpu": gpu_value,
                        "error": error.message(),
                    }),
                }
            }
            HeadroomDecision::Calm { .. } => json!({
                "changed": false,
                "pressure": false,
                "gpu": gpu_value,
                "active": self.current(),
            }),
            HeadroomDecision::Waiting { reason, .. } => json!({
                "changed": false,
                "pressure": false,
                "waiting": reason,
                "gpu": gpu_value,
                "active": self.current(),
            }),
            HeadroomDecision::RestorePending { .. } => json!({
                "changed": false,
                "pressure": false,
                "pending": true,
                "gpu": gpu_value,
                "active": self.current(),
            }),
            HeadroomDecision::Restore { model, .. } => {
                let switch = self
                    .auto_switch(&options, &model, "GPU load cleared")
                    .await;
                self.state().calm_hits = 0;
                self.state().auto_cooldown_until = Some(
                    Instant::now()
                        + Duration::from_millis(pressure_config.restore_cooldown_ms),
                );
                match switch {
                    Ok(result) => merge_json(
                        result,
                        &json!({"pressure": false, "gpu": gpu_value}),
                    ),
                    Err(error) => json!({
                        "changed": false,
                        "pressure": false,
                        "gpu": gpu_value,
                        "error": error.message(),
                    }),
                }
            }
        }
    }

    async fn auto_switch(
        &self,
        options: &HeadroomOptions,
        model: &Value,
        reason: &str,
    ) -> ModelResult<Value> {
        let activate = ActivateOptions {
            on_progress: None,
            force: true,
            automatic: true,
            reason: reason.to_string(),
        };
        match &options.switch_model {
            Some(switch) => switch(model_id(model).to_string(), activate).await,
            None => self.activate(model_id(model), activate).await,
        }
    }
}

// ---------------------------------------------------------------------------
// Background download/benchmark jobs (`src/model-jobs.js`).
// ---------------------------------------------------------------------------

/// Injectable job hooks. Tests use these to avoid real downloads/benchmarks.
#[derive(Clone, Default)]
pub struct ModelJobsHooks {
    pub block_all: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub is_busy: Option<Arc<dyn Fn(&str, &Value) -> bool + Send + Sync>>,
    pub install: Option<Arc<dyn Fn(String, ProgressSink) -> BoxFuture<'static, ModelResult<Value>> + Send + Sync>>,
    pub benchmark: Option<Arc<dyn Fn(String) -> BoxFuture<'static, ModelResult<Value>> + Send + Sync>>,
}

/// A single background job for model downloads and benchmarks. Calls never run
/// model operations on the request thread.
pub struct ModelJobs {
    manager: Arc<ModelManager>,
    job: Arc<Mutex<Value>>,
    hooks: ModelJobsHooks,
}

impl ModelJobs {
    pub fn new(manager: Arc<ModelManager>) -> Self {
        Self::with_hooks(manager, ModelJobsHooks::default())
    }

    pub fn with_hooks(manager: Arc<ModelManager>, hooks: ModelJobsHooks) -> Self {
        Self {
            manager,
            job: Arc::new(Mutex::new(json!({"running": false}))),
            hooks,
        }
    }

    pub fn status(&self) -> Value {
        match self.job.lock() {
            Ok(job) => job.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Reserve a job immediately, then execute it on the runtime. Validation is
    /// synchronous so the control bridge can reply before work starts.
    pub fn start(&self, action: &str, id: &str) -> ModelResult<Value> {
        if self.hooks.block_all.as_ref().is_some_and(|block| block()) {
            return Err(ModelError::new("Wait until the voice test finishes."));
        }
        if !matches!(action, "download" | "benchmark" | "load" | "disable") {
            return Err(ModelError::new("Unknown model action."));
        }
        let model = self
            .manager
            .find_model(id)
            .ok_or_else(|| ModelError::new("Unknown model."))?;
        let supported = if action == "download" {
            is_downloadable(&model)
        } else {
            is_usable(&model)
        };
        if !supported {
            return Err(ModelError::new(if support_reason(&model).is_empty() {
                "This runtime is not supported.".to_string()
            } else {
                support_reason(&model).to_string()
            }));
        }
        let running = self
            .job
            .lock()
            .map(|job| job.get("running").and_then(Value::as_bool) == Some(true))
            .unwrap_or(false);
        if running || self.manager.switching() {
            return Err(ModelError::new("Another model operation is running."));
        }
        if action == "load" {
            return Err(ModelError::new("This model has no load adapter."));
        }
        if action == "disable" {
            return Err(ModelError::new("This model has no disable adapter."));
        }
        if action != "download"
            && self
                .hooks
                .is_busy
                .as_ref()
                .is_some_and(|busy| busy(action, &model))
        {
            return Err(ModelError::new(if action == "benchmark" {
                "End the call or preview before benchmarking."
            } else {
                "Wait for the current model operation or preview to finish."
            }));
        }
        if action == "benchmark"
            && (!self.manager.has_client()
                || self.manager.active_id().as_deref() != Some(id))
        {
            return Err(ModelError::new("Load this model before benchmarking."));
        }

        let label = model_label(&model).to_string();
        let started = now_ms();
        let job = json!({
            "action": action,
            "id": id,
            "label": label,
            "running": true,
            "phase": action,
            "started": started,
        });
        if let Ok(mut slot) = self.job.lock() {
            *slot = job.clone();
        }

        let manager = self.manager.clone();
        let slot = self.job.clone();
        let hooks = self.hooks.clone();
        let action_owned = action.to_string();
        let id_owned = id.to_string();
        let label_owned = label.clone();
        tokio::spawn(async move {
            let progress: ProgressSink = {
                let slot = slot.clone();
                let action = action_owned.clone();
                let id = id_owned.clone();
                let label = label_owned.clone();
                Arc::new(move |update: Value| {
                    if let Ok(mut job) = slot.lock() {
                        if job.get("running").and_then(Value::as_bool) != Some(true) {
                            return;
                        }
                        if let Some(object) = update.as_object() {
                            if let Some(target) = job.as_object_mut() {
                                for (key, value) in object {
                                    target.insert(key.clone(), value.clone());
                                }
                            }
                        }
                        if let Some(target) = job.as_object_mut() {
                            target.insert("action".to_string(), Value::String(action.clone()));
                            target.insert("id".to_string(), Value::String(id.clone()));
                            target.insert("running".to_string(), Value::Bool(true));
                            if action == "download" {
                                target.insert("label".to_string(), Value::String(label.clone()));
                            }
                        }
                    }
                })
            };
            let result = if action_owned == "download" {
                match &hooks.install {
                    Some(install) => install(id_owned.clone(), progress).await,
                    None => {
                        manager
                            .install(&id_owned, Some(progress))
                            .await
                    }
                }
            } else {
                match &hooks.benchmark {
                    Some(benchmark) => benchmark(id_owned.clone()).await,
                    None => manager.benchmark(&id_owned, &json!({})).await,
                }
            };
            match (slot.lock(), result) {
                (Ok(mut job), Ok(result)) => {
                    if let Some(object) = job.as_object_mut() {
                        object.insert("running".to_string(), Value::Bool(false));
                        object.insert("phase".to_string(), Value::String("done".to_string()));
                        object.insert(
                            "result".to_string(),
                            if action_owned == "benchmark" {
                                result
                            } else {
                                Value::Null
                            },
                        );
                        object.insert("finished".to_string(), json!(now_ms()));
                    }
                }
                (Ok(mut job), Err(error)) => {
                    if let Some(object) = job.as_object_mut() {
                        object.insert("running".to_string(), Value::Bool(false));
                        object.insert("phase".to_string(), Value::String("error".to_string()));
                        object.insert(
                            "error".to_string(),
                            Value::String(truncate_chars(
                                &error.message().to_string(),
                                MAX_JOB_ERROR,
                            )),
                        );
                        object.insert("finished".to_string(), json!(now_ms()));
                    }
                }
                (Err(_), _) => {}
            }
        });
        Ok(job)
    }
}

// ---------------------------------------------------------------------------
// Resident model job (`src/model-resident.js`) without Discord process owners.
// ---------------------------------------------------------------------------

/// Serializes one resident-model unload/resume operation. The live call and
/// ASR/TTS/embedding workers stay in their own modules; callers pass the work
/// future and own process shutdown.
#[derive(Clone)]
pub struct ResidentModels {
    job: Arc<Mutex<Value>>,
}

impl Default for ResidentModels {
    fn default() -> Self {
        Self::new()
    }
}

impl ResidentModels {
    pub fn new() -> Self {
        Self {
            job: Arc::new(Mutex::new(json!({"running": false}))),
        }
    }

    pub fn status(&self) -> Value {
        match self.job.lock() {
            Ok(job) => job.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub fn begin(
        &self,
        phase: &str,
        id: Option<&str>,
        work: BoxFuture<'static, ModelResult<Value>>,
    ) -> ModelResult<Value> {
        let reserved = {
            let mut slot = self
                .job
                .lock()
                .map_err(|_| ModelError::new("Wait for the current operation to finish."))?;
            if slot.get("running").and_then(Value::as_bool) == Some(true) {
                return Err(ModelError::new("Wait for the current operation to finish."));
            }
            let value = json!({
                "running": true,
                "phase": phase,
                "id": id,
                "started": now_ms(),
            });
            *slot = value.clone();
            value
        };
        let shared = self.job.clone();
        tokio::spawn(async move {
            let result = work.await;
            if let Ok(mut state) = shared.lock() {
                let mut next = state.clone();
                if let Some(object) = next.as_object_mut() {
                    object.insert("running".to_string(), Value::Bool(false));
                    match result {
                        Ok(result) => {
                            object.insert("phase".to_string(), Value::String("done".to_string()));
                            object.insert("result".to_string(), result);
                        }
                        Err(error) => {
                            object.insert("phase".to_string(), Value::String("error".to_string()));
                            object.insert(
                                "error".to_string(),
                                Value::String(truncate_chars(error.message(), MAX_JOB_ERROR)),
                            );
                        }
                    }
                    object.insert("finished".to_string(), json!(now_ms()));
                }
                *state = next;
            }
        });
        Ok(reserved)
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicBool;

    // -- fixtures -----------------------------------------------------------

    #[derive(Clone, Default)]
    struct FakeFetcher {
        responses: Arc<Mutex<VecDeque<FakeResponse>>>,
        calls: Arc<Mutex<Vec<(String, Vec<(String, String)>)>>>,
    }

    struct FakeResponse {
        status: u16,
        content_length: Option<u64>,
        chunks: Vec<Vec<u8>>,
    }

    impl FakeFetcher {
        fn push(&self, status: u16, content_length: Option<u64>, chunks: Vec<Vec<u8>>) {
            self.responses
                .lock()
                .unwrap()
                .push_back(FakeResponse {
                    status,
                    content_length,
                    chunks,
                });
        }

        fn calls(&self) -> Vec<(String, Vec<(String, String)>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl HttpFetcher for FakeFetcher {
        async fn get(&self, url: &str, headers: &[(String, String)]) -> ModelResult<HttpResponse> {
            self.calls
                .lock()
                .unwrap()
                .push((url.to_string(), headers.to_vec()));
            let response = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| ModelError::new("Unexpected network request"))?;
            let body: HttpBody = Box::pin(futures_util::stream::iter(
                response.chunks.into_iter().map(Ok),
            ));
            Ok(HttpResponse {
                status: response.status,
                content_length: response.content_length,
                body,
            })
        }
    }

    struct FixedDisk(pub Option<u64>);

    impl DiskSpaceProbe for FixedDisk {
        fn free_bytes(&self, _path: &Path) -> Option<u64> {
            self.0
        }
    }

    struct FakeClient;

    #[async_trait]
    impl ModelClient for FakeClient {
        fn info(&self) -> Option<Value> {
            Some(json!({"device": "Vulkan0", "weight_type": "Q6_K"}))
        }
        fn pid(&self) -> Option<u32> {
            None
        }
        fn is_alive(&self) -> bool {
            true
        }
        async fn ready(&self) -> ModelResult<Value> {
            Ok(json!({"ready": true}))
        }
        async fn unload(&self) {}
    }

    #[derive(Clone, Default)]
    struct FakeLoader {
        fail: Arc<Mutex<HashSet<String>>>,
        loads: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl ModelLoader for FakeLoader {
        async fn load(&self, spec: &LaunchSpec) -> ModelResult<Arc<dyn ModelClient>> {
            let id = model_id(&spec.model).to_string();
            self.loads.lock().unwrap().push(id.clone());
            if self.fail.lock().unwrap().contains(&id) {
                return Err(ModelError::new("simulated load failure"));
            }
            Ok(Arc::new(FakeClient))
        }
    }

    fn fitted_model(root: &Path, id: &str, vram: f64, bytes: &[u8]) -> Value {
        let dir = format!("{id}-dir");
        let file = format!("{id}.bin");
        fs::create_dir_all(root.join("models").join(&dir)).unwrap();
        fs::write(root.join("models").join(&dir).join(&file), bytes).unwrap();
        json!({
            "id": id,
            "label": id,
            "short": id,
            "backend": "test",
            "dir": dir,
            "vramEstimateMb": vram,
            "languages": ["en", "de"],
            "files": [{"name": file, "size": bytes.len()}],
            "support": {"status": "supported", "reason": ""},
        })
    }

    fn manager(
        root: &Path,
        catalog: Vec<Value>,
        gpu: Option<GpuMemory>,
        loader: Arc<FakeLoader>,
    ) -> ModelManager {
        let mut config = ManagerConfig::new(root);
        config.catalog = catalog;
        config.gpu_probe = Arc::new(StaticGpuProbe { reading: gpu });
        config.loader = Some(loader);
        config.log = noop_log();
        config.fetcher = Arc::new(FakeFetcher::default());
        config.disk = Arc::new(FixedDisk(Some(u64::MAX)));
        config.auto_degrade = true;
        config.vram_reserve_mb = 512;
        config.min_free_mb = 1_024;
        ModelManager::new(config)
    }

    fn mark_loaded(manager: &ModelManager, id: &str, client: Arc<dyn ModelClient>) {
        let mut state = manager.state();
        state.active_id = Some(id.to_string());
        state.preferred_id = Some(id.to_string());
        state.client = Some(client);
    }

    fn headroom_input(gpu: GpuMemory, current: Value) -> HeadroomInput {
        HeadroomInput {
            auto_degrade: true,
            busy: false,
            switching: false,
            has_client: true,
            active_id: Some(model_id(&current).to_string()),
            current: Some(current),
            smaller: None,
            preferred: None,
            preferred_installed: true,
            preferred_language_ok: true,
            cooldown: false,
            device: "gpu".to_string(),
            gpu: Some(gpu),
            loaded_usage_mb: Some(8_200.0),
            pressure: PressureConfig::default(),
            min_free_mb: 1_024,
            vram_reserve_mb: 512,
            immediate: false,
            restore: true,
            pressure_hits: 1,
            calm_hits: 0,
        }
    }

    async fn wait_done(jobs: &ModelJobs) -> Value {
        for _ in 0..1_000 {
            let status = jobs.status();
            if status.get("running").and_then(Value::as_bool) != Some(true) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("job did not finish");
    }

    // -- GPU and parser behavior -------------------------------------------

    #[test]
    fn gpu_line_parser_keeps_missing_fields_unknown() {
        let gpu = parse_gpu_line("12227, 1400, 10827, 5, 45").unwrap();
        assert_eq!(gpu.total, 12_227.0);
        assert_eq!(gpu.used, Some(1_400.0));
        assert_eq!(gpu.free, Some(10_827.0));
        assert_eq!(gpu.util, Some(5.0));
        assert_eq!(gpu.temp, Some(45.0));
        assert!(valid_free(&gpu));

        let unknown_temp = parse_gpu_line("12227, 1400, 10827, 5, [N/A]").unwrap();
        assert_eq!(unknown_temp.temp, None);
        assert_eq!(unknown_temp.free, Some(10_827.0));

        assert!(parse_gpu_line("0, 0, 0, 0, 0").is_none());
        assert!(parse_gpu_line("").is_none());
        assert!(parse_gpu_line("not a number").is_none());

        let missing_free = GpuMemory {
            total: 12_227.0,
            used: Some(1_000.0),
            free: None,
            util: Some(10.0),
            temp: None,
        };
        assert!(!valid_free(&missing_free));
    }

    #[test]
    fn gpu_process_parser_sums_real_values_and_keeps_unknowns() {
        let values = parse_gpu_processes("100, 2048\n101, [N/A]\n100, 128\n200, N/A\n200, 300\n");
        assert_eq!(values.get(&100), Some(&Some(2_176)));
        assert_eq!(values.get(&101), Some(&None));
        assert_eq!(values.get(&200), Some(&None));
        assert!(!values.contains_key(&999));
    }

    #[test]
    fn formats_megabytes_and_iso_timestamps() {
        assert_eq!(fmt_mb(8_200.0), "8.0 GiB");
        assert_eq!(fmt_mb(f64::NAN), "unknown");
        assert_eq!(iso8601_from_unix(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601_from_unix(1_700_000_000), "2023-11-14T22:13:20.000Z");
    }

    // -- manifest / SHA-256 ------------------------------------------------

    #[test]
    fn sha256_known_vector_and_hex() {
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hex_encode(&[0x00, 0x0f, 0xff]), "000fff");
    }

    #[tokio::test]
    async fn installed_requires_exact_size_and_manifest_verifies_sha() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("models/fake");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("model.gguf"), b"abc").unwrap();
        let model = json!({
            "id": "fake",
            "label": "Fake",
            "dir": "fake",
            "files": [{
                "name": "model.gguf",
                "size": 3,
                "sha256": sha256_bytes(b"abc"),
            }],
            "support": {"status": "supported"},
        });
        let manager = manager(root, vec![model.clone()], None, Arc::new(FakeLoader::default()));
        assert!(manager.installed(&model));
        assert_eq!(manager.installed_size(&model), 3);
        let report = manager.verify_manifest(&model).await;
        assert!(report.ok);
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].size_ok, true);
        assert_eq!(report.entries[0].sha256_ok, Some(true));

        fs::write(dir.join("model.gguf"), b"abcd").unwrap();
        assert!(!manager.installed(&model), "a wrong size is not installed");
        let report = manager.verify_manifest(&model).await;
        assert!(!report.ok);
        assert!(!report.entries[0].size_ok);
        assert_eq!(report.entries[0].sha256_ok, Some(false));
    }

    #[test]
    fn installed_accepts_files_with_unknown_declared_size() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("models/fake");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.bin"), b"whatever").unwrap();
        let model = json!({
            "id": "fake",
            "dir": "fake",
            "files": [{"name": "a.bin"}],
            "support": {"status": "supported"},
        });
        let manager = manager(root, vec![model.clone()], None, Arc::new(FakeLoader::default()));
        assert!(manager.installed(&model));
        assert!(manager.file_ok(&model, &json!({"name": "a.bin"})));
        assert!(!manager.file_ok(&model, &json!({"name": "missing.bin"})));
    }

    // -- downloads ---------------------------------------------------------

    #[tokio::test]
    async fn download_verifies_sha_reuses_complete_file_and_reports_progress() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let data = b"small model payload".to_vec();
        let fetcher = Arc::new(FakeFetcher::default());
        fetcher.push(200, Some(data.len() as u64), vec![data.clone()]);
        let mut config = ManagerConfig::new(root);
        config.fetcher = fetcher.clone();
        config.disk = Arc::new(FixedDisk(Some(u64::MAX)));
        config.log = noop_log();
        config.loader = Some(Arc::new(FakeLoader::default()));
        let manager = ModelManager::new(config);
        let model = json!({"id": "fake", "repo": "owner/repo", "dir": "fake"});
        let file = json!({
            "name": "weights.gguf",
            "size": data.len(),
            "sha256": sha256_bytes(&data),
        });
        let progress = Arc::new(Mutex::new(Vec::<Value>::new()));
        let sink: ProgressSink = {
            let progress = progress.clone();
            Arc::new(move |value| progress.lock().unwrap().push(value))
        };
        let first = manager
            .download_file(
                &model,
                &file,
                &DownloadOptions {
                    on_progress: Some(sink),
                    ..DownloadOptions::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(first.bytes, data.len() as u64);
        assert!(!first.skipped);
        assert_eq!(fs::read(root.join("models/fake/weights.gguf")).unwrap(), data);
        let events = progress.lock().unwrap().clone();
        assert!(events.iter().any(|event| event["phase"] == "download"));
        assert_eq!(events.last().unwrap()["phase"], "verify");
        assert_eq!(events.last().unwrap()["percent"], 1.0);

        let second = manager
            .download_file(&model, &file, &DownloadOptions::default())
            .await
            .unwrap();
        assert!(second.skipped);
        assert_eq!(second.bytes, data.len() as u64);
        assert_eq!(fetcher.calls().len(), 1, "complete files are not fetched again");
    }

    #[tokio::test]
    async fn corrupt_download_is_rejected_and_never_published() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let data = b"payload".to_vec();
        let fetcher = Arc::new(FakeFetcher::default());
        fetcher.push(200, Some(data.len() as u64), vec![data.clone()]);
        let mut config = ManagerConfig::new(root);
        config.fetcher = fetcher;
        config.disk = Arc::new(FixedDisk(Some(u64::MAX)));
        config.log = noop_log();
        let manager = ModelManager::new(config);
        let model = json!({"id": "fake", "repo": "owner/repo", "dir": "fake"});
        let file = json!({
            "name": "w.gguf",
            "size": data.len(),
            "sha256": "0".repeat(64),
        });
        let error = manager
            .download_file(&model, &file, &DownloadOptions::default())
            .await
            .unwrap_err();
        assert!(error.message().contains("SHA-256"));
        assert!(!root.join("models/fake/w.gguf").exists());
        assert!(!root.join("models/fake/w.gguf.part").exists());
    }

    #[tokio::test]
    async fn resumable_download_uses_range_and_reports_whole_model_progress() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = b"abc".to_vec();
        let second = b"defghij".to_vec();
        fs::create_dir_all(root.join("models/fake")).unwrap();
        fs::write(root.join("models/fake/a.bin"), &first).unwrap();
        fs::write(root.join("models/fake/b.bin.part"), &second[..2]).unwrap();
        let fetcher = Arc::new(FakeFetcher::default());
        fetcher.push(206, Some((second.len() - 2) as u64), vec![second[2..].to_vec()]);
        let mut config = ManagerConfig::new(root);
        config.fetcher = fetcher.clone();
        config.disk = Arc::new(FixedDisk(Some(u64::MAX)));
        config.log = noop_log();
        let manager = ModelManager::new(config);
        let model = json!({
            "id": "fake",
            "repo": "owner/repo",
            "dir": "fake",
            "files": [
                {"name": "a.bin", "size": first.len()},
                {"name": "b.bin", "size": second.len()},
            ],
        });
        let progress = Arc::new(Mutex::new(Vec::<Value>::new()));
        let sink: ProgressSink = {
            let progress = progress.clone();
            Arc::new(move |value| progress.lock().unwrap().push(value))
        };
        manager
            .download_files(
                &model,
                &DownloadOptions {
                    on_progress: Some(sink),
                    ..DownloadOptions::default()
                },
            )
            .await
            .unwrap();
        let calls = fetcher.calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0]
            .1
            .iter()
            .any(|(name, value)| name == "Range" && value == "bytes=2-"));
        assert_eq!(fs::read(root.join("models/fake/b.bin")).unwrap(), second);
        let events = progress.lock().unwrap().clone();
        assert!(events
            .iter()
            .any(|event| event["fileIndex"] == 2 && event["received"] == 5 && event["total"] == 10));
        let mut last_received = 0;
        for event in &events {
            let received = event["received"].as_u64().unwrap();
            assert!(received >= last_received);
            last_received = received;
        }
        assert_eq!(events.last().unwrap()["phase"], "verify");
        assert_eq!(events.last().unwrap()["percent"], 1.0);
    }

    #[tokio::test]
    async fn unknown_size_download_keeps_percent_null_until_http_length() {
        let temp = tempfile::tempdir().unwrap();
        let data = b"payload".to_vec();
        let fetcher = Arc::new(FakeFetcher::default());
        fetcher.push(200, Some(data.len() as u64), vec![data.clone()]);
        let mut config = ManagerConfig::new(temp.path());
        config.fetcher = fetcher;
        config.disk = Arc::new(FixedDisk(Some(u64::MAX)));
        config.log = noop_log();
        let manager = ModelManager::new(config);
        let progress = Arc::new(Mutex::new(Vec::<Value>::new()));
        let sink: ProgressSink = {
            let progress = progress.clone();
            Arc::new(move |value| progress.lock().unwrap().push(value))
        };
        manager
            .download_files(
                &json!({"id": "fake", "repo": "owner/repo", "dir": "fake", "files": [{"name": "a.bin"}]}),
                &DownloadOptions {
                    on_progress: Some(sink),
                    ..DownloadOptions::default()
                },
            )
            .await
            .unwrap();
        let events = progress.lock().unwrap().clone();
        assert!(events
            .iter()
            .any(|event| event["total"] == data.len() && event["percent"] == 0.0));
        assert_eq!(events.last().unwrap()["percent"], 1.0);
    }

    #[tokio::test]
    async fn disk_space_check_uses_injected_probe() {
        let temp = tempfile::tempdir().unwrap();
        let model = json!({
            "id": "fake",
            "dir": "fake",
            "files": [{"name": "a.bin", "size": 1024 * 1024 * 1024u64}],
            "support": {"status": "supported"},
        });
        let tight = {
            let mut config = ManagerConfig::new(temp.path());
            config.disk = Arc::new(FixedDisk(Some(0)));
            config.log = noop_log();
            ModelManager::new(config)
        };
        let error = tight.check_download_space(&model).unwrap_err();
        assert!(error.message().contains("Not enough free disk space"));
        let roomy = {
            let mut config = ManagerConfig::new(temp.path());
            config.disk = Arc::new(FixedDisk(Some(u64::MAX)));
            config.log = noop_log();
            ModelManager::new(config)
        };
        assert!(roomy.check_download_space(&model).is_ok());
    }

    // -- power and headroom ------------------------------------------------

    #[test]
    fn power_settings_apply_clamps_and_rounds() {
        let temp = tempfile::tempdir().unwrap();
        let manager = manager(temp.path(), Vec::new(), None, Arc::new(FakeLoader::default()));
        let defaults = manager.pressure_settings();
        assert_eq!(defaults["pressureUtil"], 90);
        assert_eq!(defaults["pressureFreeMb"], 2_048);
        assert_eq!(defaults["pressureHits"], 2);
        assert_eq!(defaults["restoreHits"], 4);
        assert_eq!(defaults["downgradeCooldownMs"], 120_000);
        assert_eq!(defaults["restoreCooldownMs"], 60_000);

        let applied = manager.apply_power_settings(&json!({
            "autoDowngrade": false,
            "languageMode": "de",
            "modelLanguages": {"m1": "en", "m2": "auto"},
            "vramReserveMb": 9_999,
            "minFreeVramMb": "2048",
            "pressureUtilPercent": 85.4,
            "pressureFreeVramMb": 4_096,
            "pressureHits": 0,
            "restoreHits": 7,
            "downgradeCooldownMs": 10.6,
            "restoreCooldownMs": 30_000,
        }));
        assert_eq!(applied["autoDowngrade"], false);
        assert_eq!(applied["vramReserveMb"], 512, "out of range is ignored");
        assert_eq!(applied["minFreeVramMb"], 2_048, "numeric strings are accepted");
        assert_eq!(applied["pressureUtil"], 85);
        assert_eq!(applied["pressureFreeMb"], 4_096);
        assert_eq!(applied["pressureHits"], 2, "zero is outside 1..=10");
        assert_eq!(applied["restoreHits"], 7);
        assert_eq!(applied["downgradeCooldownMs"], 11);
        assert_eq!(applied["restoreCooldownMs"], 30_000);
        assert_eq!(manager.effective_language("m1"), "en");
        assert_eq!(manager.effective_language("fallback"), "de");
        assert!(manager.language_fits(&json!({"languages": ["de", "en"]}), "auto"));
        assert!(!manager.language_fits(&json!({"languages": ["en"]}), "de"));
    }

    #[test]
    fn headroom_pressure_pending_downgrade_and_no_smaller() {
        let current = json!({"id": "big", "vramEstimateMb": 8_200});
        let smaller = json!({"id": "small", "vramEstimateMb": 4_000});
        let gpu = GpuMemory::new(12_227.0, 11_727.0, 500.0, 95.0, None);

        let mut input = headroom_input(gpu, current.clone());
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::PressurePending { .. }
        ));
        input.pressure_hits = 2;
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::NoSmaller { .. }
        ));
        input.smaller = Some(smaller.clone());
        match decide_headroom(&input) {
            HeadroomDecision::Downgrade { model, .. } => assert_eq!(model_id(&model), "small"),
            other => panic!("unexpected {other:?}"),
        }

        input.busy = true;
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::Skip("busy")
        ));
        input.busy = false;
        input.device = "cpu".to_string();
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::Skip("cpu")
        ));
        input.device = "gpu".to_string();
        input.cooldown = true;
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::Skip("cooldown")
        ));
        input.cooldown = false;
        input.auto_degrade = false;
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::Skip("disabled")
        ));
    }

    #[test]
    fn headroom_restore_waits_for_headroom_and_hits() {
        let current = json!({"id": "small", "vramEstimateMb": 4_000});
        let preferred = json!({"id": "big", "vramEstimateMb": 5_300, "languages": ["en"]});
        let gpu = GpuMemory::new(12_227.0, 3_227.0, 9_000.0, 10.0, None);
        let mut input = headroom_input(gpu, current.clone());
        input.pressure_hits = 0;
        input.calm_hits = 2;
        input.preferred = Some(preferred.clone());

        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::RestorePending { .. }
        ));
        input.immediate = true;
        match decide_headroom(&input) {
            HeadroomDecision::Restore { model, .. } => assert_eq!(model_id(&model), "big"),
            other => panic!("unexpected {other:?}"),
        }

        let tight = GpuMemory::new(12_227.0, 10_227.0, 2_000.0, 10.0, None);
        input.gpu = Some(tight);
        input.immediate = true;
        input.preferred = Some(json!({"id": "huge", "vramEstimateMb": 12_000, "languages": ["en"]}));
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::Waiting { reason: "VRAM still tight", .. }
        ));

        input.gpu = Some(gpu);
        input.preferred_language_ok = false;
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::Waiting {
                reason: "Preferred model does not support the selected language",
                ..
            }
        ));
        input.preferred_language_ok = true;
        input.preferred = Some(json!({"id": "small", "vramEstimateMb": 4_000}));
        assert!(matches!(
            decide_headroom(&input),
            HeadroomDecision::Calm { .. }
        ));
    }

    #[tokio::test]
    async fn enforce_headroom_calls_switch_and_starts_cooldown() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let big = fitted_model(root, "big", 8_200.0, b"aaaa");
        let small = fitted_model(root, "small", 4_000.0, b"bbb");
        let mut config = ManagerConfig::new(root);
        config.catalog = vec![big.clone(), small.clone()];
        config.gpu_probe = Arc::new(StaticGpuProbe {
            reading: Some(GpuMemory::new(12_227.0, 11_727.0, 500.0, 95.0, None)),
        });
        config.log = noop_log();
        config.loader = Some(Arc::new(FakeLoader::default()));
        config.disk = Arc::new(FixedDisk(Some(u64::MAX)));
        config.auto_degrade = true;
        let manager = ModelManager::new(config);
        mark_loaded(&manager, "big", Arc::new(FakeClient));
        manager.state().loaded_usage_mb = Some(8_200.0);

        let switched = Arc::new(Mutex::new(Vec::<String>::new()));
        let record = switched.clone();
        let switch: SwitchFn = Arc::new(move |id, options| {
            record.lock().unwrap().push(id.clone());
            assert!(options.force && options.automatic);
            Box::pin(async move {
                Ok(json!({"changed": true, "requested": "big", "model": {"id": "small"}}))
            })
        });
        let result = manager
            .enforce_headroom(HeadroomOptions {
                immediate: true,
                switch_model: Some(switch),
                ..HeadroomOptions::default()
            })
            .await;
        assert_eq!(result["pressure"], true);
        assert_eq!(result["changed"], true);
        assert_eq!(switched.lock().unwrap().as_slice(), ["small"]);
        assert_eq!(manager.state().pressure_hits, 0);
        assert!(manager.state().auto_cooldown_until.is_some());

        let skipped = manager
            .enforce_headroom(HeadroomOptions::default())
            .await;
        assert_eq!(skipped["skipped"], "cooldown");
    }

    #[tokio::test]
    async fn enforce_headroom_reports_no_smaller_without_switching() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let big = fitted_model(root, "big", 8_200.0, b"aaaa");
        let manager = manager(
            root,
            vec![big.clone()],
            Some(GpuMemory::new(12_227.0, 11_727.0, 500.0, 95.0, None)),
            Arc::new(FakeLoader::default()),
        );
        mark_loaded(&manager, "big", Arc::new(FakeClient));
        manager.state().loaded_usage_mb = Some(8_200.0);
        let result = manager
            .enforce_headroom(HeadroomOptions {
                immediate: true,
                ..HeadroomOptions::default()
            })
            .await;
        assert_eq!(result["changed"], false);
        assert_eq!(result["pressure"], true);
        assert!(result["reason"]
            .as_str()
            .unwrap()
            .contains("No smaller installed model"));
        assert_eq!(manager.active_id().as_deref(), Some("big"));
    }

    #[tokio::test]
    async fn disable_auto_degrade_skips_and_persists() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let big = fitted_model(root, "big", 8_200.0, b"aaaa");
        let manager = manager(
            root,
            vec![big],
            Some(GpuMemory::new(12_227.0, 11_727.0, 500.0, 95.0, None)),
            Arc::new(FakeLoader::default()),
        );
        mark_loaded(&manager, "big", Arc::new(FakeClient));
        assert_eq!(
            manager
                .set_auto_degrade(false)
                .await
                .unwrap()["autoDegrade"],
            false
        );
        let result = manager
            .enforce_headroom(HeadroomOptions::default())
            .await;
        assert_eq!(result["skipped"], "disabled");
        let state: Value =
            serde_json::from_str(&fs::read_to_string(root.join("data/model-state.json")).unwrap())
                .unwrap();
        assert_eq!(state["autoDegrade"], false);
    }

    // -- activation --------------------------------------------------------

    #[tokio::test]
    async fn activation_switches_persists_and_skips_when_already_loaded() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = fitted_model(root, "first", 1_000.0, b"a");
        let second = fitted_model(root, "second", 1_000.0, b"bb");
        let gpu = GpuMemory::new(12_227.0, 1_400.0, 10_827.0, 5.0, None);
        let loader = Arc::new(FakeLoader::default());
        let manager = manager(root, vec![first.clone(), second.clone()], Some(gpu), loader.clone());
        mark_loaded(&manager, "first", Arc::new(FakeClient));

        let unchanged = manager
            .activate("first", ActivateOptions::default())
            .await
            .unwrap();
        assert_eq!(unchanged["changed"], false);

        let result = manager
            .activate("second", ActivateOptions::default())
            .await
            .unwrap();
        assert_eq!(result["changed"], true);
        assert_eq!(result["degraded"], false);
        assert_eq!(manager.active_id().as_deref(), Some("second"));
        assert_eq!(loader.loads.lock().unwrap().as_slice(), ["second"]);
        let state: Value =
            serde_json::from_str(&fs::read_to_string(root.join("data/model-state.json")).unwrap())
                .unwrap();
        assert_eq!(state["active"], "second");
        assert_eq!(state["preferred"], "second");
    }

    #[tokio::test]
    async fn activation_rolls_back_previous_model_after_failed_load() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = fitted_model(root, "first", 1_000.0, b"a");
        let second = fitted_model(root, "second", 1_000.0, b"bb");
        let gpu = GpuMemory::new(12_227.0, 1_400.0, 10_827.0, 5.0, None);
        let loader = Arc::new(FakeLoader::default());
        loader.fail.lock().unwrap().insert("second".to_string());
        let manager = manager(root, vec![first.clone(), second.clone()], Some(gpu), loader.clone());
        mark_loaded(&manager, "first", Arc::new(FakeClient));

        let error = manager
            .activate("second", ActivateOptions::default())
            .await
            .unwrap_err();
        assert!(error.message().contains("The previous model was restored"));
        assert!(error.rolled_back());
        assert_eq!(manager.active_id().as_deref(), Some("first"));
        assert_eq!(
            loader.loads.lock().unwrap().as_slice(),
            ["second", "first"],
            "the previously working model is reloaded"
        );
    }

    #[tokio::test]
    async fn activation_is_rejected_while_another_switch_is_running() {
        let temp = tempfile::tempdir().unwrap();
        let model = fitted_model(temp.path(), "m", 1_000.0, b"a");
        let manager = manager(
            temp.path(),
            vec![model],
            Some(GpuMemory::new(12_227.0, 1_400.0, 10_827.0, 5.0, None)),
            Arc::new(FakeLoader::default()),
        );
        manager.state().switching = true;
        let error = manager
            .activate("m", ActivateOptions::default())
            .await
            .unwrap_err();
        assert!(error.message().contains("already in progress"));
    }

    #[tokio::test]
    async fn choose_fit_downgrades_and_check_vram_explains_missing_memory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let big = fitted_model(root, "big", 8_200.0, b"aaaa");
        let small = fitted_model(root, "small", 4_000.0, b"bbb");
        let manager = manager(root, vec![big.clone(), small.clone()], None, Arc::new(FakeLoader::default()));
        let tight = Some(GpuMemory::new(12_227.0, 6_927.0, 5_300.0, 5.0, None));
        let fit = manager.choose_fit(&big, tight).unwrap();
        assert_eq!(model_id(&fit), "small", "the largest fitting model wins");

        let no_catalog = super::tests::manager(root, Vec::new(), None, Arc::new(FakeLoader::default()));
        let error = no_catalog.check_vram(&big, tight).unwrap_err();
        assert!(error.message().contains("needs about 8200 MiB VRAM"));
        assert!(error.message().contains("Only 5300 MiB is free"));
        assert!(no_catalog
            .check_vram(&json!({"id": "cpu", "vramEstimateMb": 99_999}), None)
            .is_ok());
    }

    // -- state / init ------------------------------------------------------

    #[tokio::test]
    async fn init_migrates_retired_ids_and_persists_selection() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("data")).unwrap();
        fs::write(
            root.join("data/model-state.json"),
            r#"{"active":"haru-q4","preferred":"haru-q5","autoDegrade":false}"#,
        )
        .unwrap();
        let file = root.join("models/haru/haru.gguf");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"model").unwrap();
        let model = json!({
            "id": DEFAULT_S2S_MODEL_ID,
            "label": "Haru",
            "short": "Haru",
            "backend": "test",
            "dir": "haru",
            "vramEstimateMb": 1_000,
            "languages": ["en"],
            "files": [{"name": "haru.gguf", "size": 5}],
            "support": {"status": "supported", "reason": ""},
        });
        let manager = manager(
            root,
            vec![model],
            Some(GpuMemory::new(12_227.0, 1_400.0, 10_827.0, 5.0, None)),
            Arc::new(FakeLoader::default()),
        );
        let current = manager
            .init(InitOptions {
                auto_load: Some(true),
                power: None,
            })
            .await;
        assert_eq!(current["id"], DEFAULT_S2S_MODEL_ID);
        assert_eq!(current["preferredId"], DEFAULT_S2S_MODEL_ID);
        let state: Value =
            serde_json::from_str(&fs::read_to_string(root.join("data/model-state.json")).unwrap())
                .unwrap();
        assert_eq!(state["active"], DEFAULT_S2S_MODEL_ID);
        assert_eq!(state["preferred"], DEFAULT_S2S_MODEL_ID);
        assert_eq!(state["autoDegrade"], false);
    }

    #[tokio::test]
    async fn init_never_silently_replaces_a_missing_selection() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("data")).unwrap();
        fs::write(
            root.join("data/model-state.json"),
            r#"{"active":"haru-q6"}"#,
        )
        .unwrap();
        let missing = json!({
            "id": DEFAULT_S2S_MODEL_ID,
            "label": "Haru",
            "backend": "test",
            "dir": "haru",
            "files": [{"name": "missing.gguf", "size": 5}],
            "support": {"status": "supported", "reason": ""},
        });
        let tiny = fitted_model(root, "tiny", 1_000.0, b"x");
        let manager = manager(root, vec![missing, tiny], None, Arc::new(FakeLoader::default()));
        let current = manager
            .init(InitOptions {
                auto_load: Some(false),
                power: None,
            })
            .await;
        assert!(current["id"].is_null());
        assert!(current["lastError"]
            .as_str()
            .unwrap()
            .contains("selected"));
        assert_eq!(manager.active_id(), None);
    }

    #[tokio::test]
    async fn require_client_and_remove_behave_like_the_host() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let model = fitted_model(root, "m", 1_000.0, b"aa");
        let manager = manager(root, vec![model.clone()], None, Arc::new(FakeLoader::default()));
        assert!(manager
            .require_client()
            .err()
            .unwrap()
            .message()
            .contains("No model is loaded"));
        manager.state().last_error = Some("boom".to_string());
        assert!(manager
            .require_client()
            .err()
            .unwrap()
            .message()
            .contains("boom"));
        mark_loaded(&manager, "m", Arc::new(FakeClient));
        assert!(manager.require_client().is_ok());
        manager.state().switching = true;
        assert!(manager
            .require_client()
            .err()
            .unwrap()
            .message()
            .contains("switch is in progress"));

        manager.state().switching = false;
        manager.state().active_id = None;
        assert_eq!(manager.remove("m").await.unwrap()["removed"], true);
        assert!(!root.join("models/m-dir").exists());
        assert!(!manager.installed(&model));
        assert!(manager.remove("m").await.is_ok(), "missing directories are fine");
        manager.state().active_id = Some("m".to_string());
        assert!(manager.remove("m").await.is_err());
    }

    // -- jobs --------------------------------------------------------------

    #[tokio::test]
    async fn jobs_serialize_downloads_and_expose_progress() {
        let temp = tempfile::tempdir().unwrap();
        let model = json!({
            "id": "p",
            "label": "PersonaPlex",
            "backend": "test",
            "dir": "p",
            "files": [{"name": "a.bin", "size": 1}],
            "support": {"status": "supported", "reason": ""},
        });
        let manager = Arc::new(manager(
            temp.path(),
            vec![model],
            None,
            Arc::new(FakeLoader::default()),
        ));
        let release = Arc::new(AtomicBool::new(false));
        let gates = release.clone();
        let install: Arc<
            dyn Fn(String, ProgressSink) -> BoxFuture<'static, ModelResult<Value>> + Send + Sync,
        > = Arc::new(move |_id, progress| {
            let gates = gates.clone();
            Box::pin(async move {
                progress(json!({"phase": "download", "percent": 0.25}));
                while !gates.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                Ok(json!({"installed": true}))
            })
        });
        let jobs = ModelJobs::with_hooks(
            manager,
            ModelJobsHooks {
                install: Some(install),
                ..ModelJobsHooks::default()
            },
        );
        assert_eq!(jobs.status()["running"], false);
        let started = jobs.start("download", "p").unwrap();
        assert_eq!(started["running"], true);
        assert_eq!(started["phase"], "download");
        assert!(jobs
            .start("download", "p")
            .unwrap_err()
            .message()
            .contains("Another"));

        for _ in 0..1_000 {
            let status = jobs.status();
            if status["percent"] == 0.25 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(jobs.status()["percent"], 0.25);
        release.store(true, Ordering::SeqCst);
        let done = wait_done(&jobs).await;
        assert_eq!(done["phase"], "done");
        assert_eq!(done["running"], false);
        assert!(done["result"].is_null());
    }

    #[tokio::test]
    async fn jobs_reject_unknown_actions_blocked_models_and_missing_adapters() {
        let temp = tempfile::tempdir().unwrap();
        let supported = json!({
            "id": "m",
            "label": "Model",
            "backend": "test",
            "dir": "m",
            "files": [{"name": "a.bin", "size": 1}],
            "support": {"status": "supported", "reason": ""},
        });
        let blocked = json!({
            "id": "x",
            "label": "blocked",
            "backend": "test",
            "dir": "x",
            "files": [{"name": "a.bin", "size": 1}],
            "support": {"status": "blocked", "reason": "No runtime"},
        });
        let manager = Arc::new(manager(
            temp.path(),
            vec![supported, blocked],
            None,
            Arc::new(FakeLoader::default()),
        ));
        let jobs = ModelJobs::new(manager.clone());
        assert!(jobs
            .start("nope", "m")
            .unwrap_err()
            .message()
            .contains("Unknown model action"));
        assert!(jobs
            .start("download", "missing")
            .unwrap_err()
            .message()
            .contains("Unknown model"));
        assert!(jobs
            .start("download", "x")
            .unwrap_err()
            .message()
            .contains("No runtime"));
        assert!(jobs
            .start("load", "m")
            .unwrap_err()
            .message()
            .contains("no load adapter"));
        assert!(jobs
            .start("disable", "m")
            .unwrap_err()
            .message()
            .contains("no disable adapter"));
        assert!(jobs
            .start("benchmark", "m")
            .unwrap_err()
            .message()
            .contains("Load this model"));

        mark_loaded(&manager, "m", Arc::new(FakeClient));
        let busy: Arc<dyn Fn(&str, &Value) -> bool + Send + Sync> =
            Arc::new(|action, _model| action == "benchmark");
        let jobs = ModelJobs::with_hooks(
            manager,
            ModelJobsHooks {
                is_busy: Some(busy),
                ..ModelJobsHooks::default()
            },
        );
        assert!(jobs
            .start("benchmark", "m")
            .unwrap_err()
            .message()
            .contains("End the call"));
    }

    #[tokio::test]
    async fn jobs_report_real_benchmark_failures() {
        let temp = tempfile::tempdir().unwrap();
        let model = json!({
            "id": "m",
            "label": "Model",
            "backend": "test",
            "dir": "m",
            "files": [{"name": "a.bin", "size": 1}],
            "support": {"status": "experimental", "reason": ""},
        });
        let manager = Arc::new(manager(
            temp.path(),
            vec![model],
            None,
            Arc::new(FakeLoader::default()),
        ));
        mark_loaded(&manager, "m", Arc::new(FakeClient));
        let benchmark: Arc<dyn Fn(String) -> BoxFuture<'static, ModelResult<Value>> + Send + Sync> =
            Arc::new(|_id| Box::pin(async { Err(ModelError::new("test failure")) }));
        let jobs = ModelJobs::with_hooks(
            manager,
            ModelJobsHooks {
                benchmark: Some(benchmark),
                ..ModelJobsHooks::default()
            },
        );
        jobs.start("benchmark", "m").unwrap();
        let done = wait_done(&jobs).await;
        assert_eq!(done["phase"], "error");
        assert!(done["error"].as_str().unwrap().contains("test failure"));
    }

    #[tokio::test]
    async fn resident_job_serializes_and_reports_status() {
        let resident = ResidentModels::new();
        let (tx, rx) = oneshot::channel::<ModelResult<Value>>();
        let started = resident
            .begin("unloading", Some("dialog"), Box::pin(async move { rx.await.unwrap() }))
            .unwrap();
        assert_eq!(started["running"], true);
        assert!(resident
            .begin("unloading", None, Box::pin(async { Ok(json!({})) }))
            .unwrap_err()
            .message()
            .contains("current operation"));
        tx.send(Ok(json!({"message": "unloaded"}))).unwrap();
        for _ in 0..1_000 {
            if resident.status()["running"] == false {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let status = resident.status();
        assert_eq!(status["phase"], "done");
        assert_eq!(status["result"]["message"], "unloaded");
    }

    // -- speech protocol pure helpers --------------------------------------

    #[test]
    fn speech_protocol_validation_checks_all_ready_fields() {
        let expected = ProtocolExpectations::default();
        let ready = json!({
            "type": "ready",
            "protocol": 4,
            "version": "0.12.0",
            "model": {
                "architecture": "haru",
                "task": "dialogue",
                "sample_rate": 24_000,
                "frame_samples": 3_200,
                "device": "Vulkan0",
                "weight_type": "Q6_K"
            }
        });
        let model = expected.validate_ready(&ready).unwrap();
        assert_eq!(model["device"], "Vulkan0");

        for (path, value) in [
            ("/protocol", json!(3)),
            ("/version", json!("0.11.9")),
            ("/model/device", json!("CUDA0")),
            ("/model/sample_rate", json!(16_000)),
            ("/model/frame_samples", json!(1_600)),
            ("/model/architecture", json!("other")),
            ("/model/task", json!("asr")),
        ] {
            let mut bad = ready.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(
                expected.validate_ready(&bad).is_err(),
                "{path} must be validated"
            );
        }
    }

    #[test]
    fn speech_option_validation_and_wav_header() {
        let prepared = prepare_speech_options(json!({"language": "de"})).unwrap();
        assert_eq!(prepared["language"], "de");
        assert_eq!(prepared["sample_rate"], SPEECH_RATE);
        assert_eq!(prepared["guidance_scale"], 1.5);
        assert!(prepare_speech_options(json!({"guidance_scale": 3})).is_err());
        assert!(prepare_speech_options(json!({"guidance_scale": 1.2}))
            .unwrap()
            .get("guidance_scale")
            .is_some());

        let wav = pcm_wav(&[0u8; 4], SPEECH_RATE);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 48);
        assert_eq!(
            u32::from_le_bytes(wav[24..28].try_into().unwrap()),
            SPEECH_RATE
        );
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()),
            4
        );
    }

    #[test]
    fn safe_codes_are_bounded_and_snake_case_only() {
        assert_eq!(safe_code(Some("out_of_range")), "out_of_range");
        assert_eq!(safe_code(Some("bad-code;rm")), "unknown");
        assert_eq!(safe_code(None), "unknown");
        assert_eq!(safe_code(Some("")), "unknown");
    }

    #[test]
    fn model_descriptor_helpers_match_catalog_semantics() {
        let usable = json!({"id": "a", "support": {"status": "supported"}});
        let experimental = json!({"id": "b", "support": {"status": "experimental"}});
        let download_only = json!({"id": "c", "support": {"status": "download-only"}});
        let blocked = json!({"id": "d", "support": {"status": "blocked"}});
        assert!(is_usable(&usable));
        assert!(is_usable(&experimental));
        assert!(!is_usable(&download_only));
        assert!(is_downloadable(&download_only));
        assert!(!is_downloadable(&blocked));
        assert_eq!(migrate_s2s_model_id("haru-q4"), "haru-q6");
        assert_eq!(migrate_s2s_model_id("haru-torch"), "haru-q6");
        assert_eq!(migrate_s2s_model_id("personaplex"), "personaplex");
        assert_eq!(retired_ids_are_migrated(), true);
    }

    fn retired_ids_are_migrated() -> bool {
        RETIRED_S2S_IDS
            .iter()
            .all(|id| migrate_s2s_model_id(id) == DEFAULT_S2S_MODEL_ID)
    }
}
