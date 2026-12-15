//! ASR side channel, ported from `src/asr.js`, `src/streaming-vad.js` and
//! `src/nemotron.js`.
//!
//! Per-speaker audio is tapped after downsampling (24 kHz mono s16le) and
//! copied into bounded in-memory rings. One ASR worker per active speaker
//! turns small chunks into transcripts for the brain. Nothing here blocks the
//! voice path or writes audio to disk.
//!
//! The module is runtime-agnostic about Discord: speakers are plain user id
//! strings, scope keys are provided by [`AsrHost::scope_for`], and results are
//! delivered through the synchronous [`AsrHost`] callbacks or the
//! [`ChannelHost`] mpsc senders.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, Notify};

use crate::media::{CaptureInterval, CaptureTimeline};

/// Discord voice is downsampled to 24 kHz mono s16le for recognition.
pub const ASR_RATE: u32 = 24_000;
/// Per-speaker audio retention.
pub const ASR_RING_MS: u64 = 30_000;
/// Default worker chunk size.
pub const ASR_CHUNK_MS: u64 = 160;
/// Chunk size used by the fast-endpoint profile.
pub const ASR_FAST_CHUNK_MS: u64 = 80;
/// Never buffer more than this in a worker's stdin pipe.
pub const ASR_MAX_STDIN_BYTES: usize = 512 * 1024;
/// Upper bound for one transcript or partial.
pub const ASR_MAX_TRANSCRIPT: usize = 500;

/// 24 kHz mono s16le is 48 bytes per millisecond.
pub const BYTES_PER_MS: f64 = ASR_RATE as f64 * 2.0 / 1000.0;
const BYTES_PER_MS_USIZE: usize = (ASR_RATE as usize) * 2 / 1000;
const COHERE_FRAME_MS: f64 = 20.0;
const COHERE_GAP_LIMIT_MS: f64 = 520.0;
const COHERE_DRAFT_MAX_REGION_MS: f64 = 8_000.0;
const NEMOTRON_GAP_LIMIT_MS: f64 = 2_000.0;
const VAD_MAX_BACKLOG: usize = 250 * BYTES_PER_MS_USIZE;
const VAD_SILENCE_BYTES: usize = 200 * BYTES_PER_MS_USIZE;
const MAX_UTTERANCES: usize = 64;
const MAX_NAME: usize = 80;
const MAX_ITEM_ID: usize = 200;

/// Backend identifier for the native Nemotron streaming worker.
pub const NEMOTRON_BACKEND: &str = "nemotron-stream";
/// Catalog id of the native Nemotron entry.
pub const NEMOTRON_ID: &str = "asr-nemotron35-stream";
/// Native Nemotron keeps up to two seconds of packet-gap silence.
pub const NEMOTRON_GAP_LIMIT: f64 = NEMOTRON_GAP_LIMIT_MS;

/// Which recognition worker a speaker runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AsrBackend {
    /// `speech.cpp asr ... -` (Parakeet, Qwen, Nemotron GGUF).
    SpeechCpp,
    /// The fixed-frame Redux worker.
    TranscribeCpp,
    /// The native Nemotron Python streaming worker.
    NemotronStream,
}

impl AsrBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            AsrBackend::SpeechCpp => "speech.cpp",
            AsrBackend::TranscribeCpp => "transcribe.cpp",
            AsrBackend::NemotronStream => NEMOTRON_BACKEND,
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "speech.cpp" => Some(AsrBackend::SpeechCpp),
            "transcribe.cpp" => Some(AsrBackend::TranscribeCpp),
            NEMOTRON_BACKEND => Some(AsrBackend::NemotronStream),
            _ => None,
        }
    }
}

/// Local capture timestamps supplied by the voice path.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CaptureTimestamp {
    pub monotonic_ms: Option<f64>,
    pub utc_ms: Option<f64>,
}

/// Result of a pause call: workers confirmed stopped and still unconfirmed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PauseReport {
    pub stopped: usize,
    pub unconfirmed: usize,
}

/// Optional outcome from an `onFinal` callback.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FinalOutcome {
    /// The consumer integrated the segment (for example voice evidence into
    /// the brain) and the legacy person roster should be skipped.
    pub integration: bool,
}

/// One live utterance identified after an older finalized turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowingSpeech {
    pub id: String,
    pub gap_ms: i64,
}

/// Finalized transcript handed to `onFinal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalSegment {
    pub user_id: String,
    pub name: String,
    pub text: String,
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    pub finalized_at: i64,
    pub time_quality: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_end_to_transcript_ms: Option<i64>,
    pub stream_id: String,
    pub continuation_profile: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moderation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asr_item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asr_audio_duration_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub following_speech: Option<FollowingSpeech>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asr_draft_key: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native_stream: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_pcm: Option<Vec<u8>>,
    pub seq: u64,
    pub external_id: String,
}

/// Draft transcript offered before the worker commits it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateEvent {
    pub user_id: String,
    pub name: String,
    pub stream_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub text: String,
}

/// Read-only view of one speaker used by control surfaces and tests.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeakerSnapshot {
    pub user_id: String,
    pub name: String,
    pub stream_id: String,
    pub worker_id: u64,
    pub buffered: usize,
    pub dropped: usize,
    pub sent: usize,
    pub dead: bool,
    pub continuation_profile: bool,
    pub chunk_bytes: usize,
    pub has_worker: bool,
    pub cohere_ready: bool,
    pub nemotron_ready: bool,
}

/// Callbacks and dynamic selection owned by the embedder.
///
/// All methods are synchronous, mirroring the JavaScript host, so the hub can
/// run timers and worker readers without holding an async lock. Use
/// [`ChannelHost`] to forward results through `tokio::sync::mpsc` instead.
pub trait AsrHost: Send + Sync {
    /// Whether recognition is enabled for the current call/session.
    fn enabled(&self) -> bool {
        false
    }

    /// Whether finalized turns should retain their PCM for the caller.
    fn capture_turn_audio(&self) -> bool {
        false
    }

    /// Plain store scope key for a speaker, for example `10:<user id>`.
    fn scope_for(&self, _user_id: &str) -> String {
        String::new()
    }

    /// Optional Cohere Nano setup for one speaker.
    fn cohere_for(&self, _user_id: &str) -> Option<CohereConfig> {
        None
    }

    /// Optional local onset detector for the continuation profile.
    fn continuation_vad_for(&self, _user_id: &str) -> Option<VadConfig> {
        None
    }

    fn on_final(&self, _segment: &FinalSegment) -> FinalOutcome {
        FinalOutcome::default()
    }

    fn on_candidate(&self, _candidate: &CandidateEvent) {}

    fn on_speech_start(&self, _user_id: &str) {}

    /// Legacy speaker presence. Transcripts are intentionally not passed here.
    fn note_person(&self, _scope: &str, _user_id: &str, _name: &str) {}

    fn log(&self, message: &str) {
        eprintln!("{message}");
    }
}

/// Convenience host that forwards callbacks through tokio mpsc channels.
#[derive(Clone)]
pub struct ChannelHost {
    pub finals: Option<mpsc::UnboundedSender<FinalSegment>>,
    pub candidates: Option<mpsc::UnboundedSender<CandidateEvent>>,
    pub speech_starts: Option<mpsc::UnboundedSender<String>>,
    enabled: Arc<AtomicBool>,
}

impl ChannelHost {
    pub fn new() -> Self {
        Self {
            finals: None,
            candidates: None,
            speech_starts: None,
            enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn with_finals(mut self, sender: mpsc::UnboundedSender<FinalSegment>) -> Self {
        self.finals = Some(sender);
        self
    }

    pub fn with_candidates(mut self, sender: mpsc::UnboundedSender<CandidateEvent>) -> Self {
        self.candidates = Some(sender);
        self
    }

    pub fn with_speech_starts(mut self, sender: mpsc::UnboundedSender<String>) -> Self {
        self.speech_starts = Some(sender);
        self
    }
}

impl Default for ChannelHost {
    fn default() -> Self {
        Self::new()
    }
}

impl AsrHost for ChannelHost {
    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    fn on_final(&self, segment: &FinalSegment) -> FinalOutcome {
        if let Some(sender) = &self.finals {
            let _ = sender.send(segment.clone());
        }
        FinalOutcome::default()
    }

    fn on_candidate(&self, candidate: &CandidateEvent) {
        if let Some(sender) = &self.candidates {
            let _ = sender.send(candidate.clone());
        }
    }

    fn on_speech_start(&self, user_id: &str) {
        if let Some(sender) = &self.speech_starts {
            let _ = sender.send(user_id.to_string());
        }
    }
}

/// What kind of process is being started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnKind {
    Asr,
    Vad,
}

/// One worker process request with an already-sanitized environment.
#[derive(Debug, Clone)]
pub struct SpawnRequest {
    pub kind: SpawnKind,
    pub exe: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Pipe surface of one child process.
pub trait WorkerHandle: Send + Sync {
    /// Queue PCM on stdin. Returns false when the pipe is gone.
    fn write(&self, data: &[u8]) -> bool;
    /// Bytes queued but not yet written to the pipe.
    fn backlog_bytes(&self) -> usize;
    /// Ask the process to stop. Never blocks.
    fn kill(&self);
    /// Whether the process has exited.
    fn exited(&self) -> bool;
    /// Take the stdout line receiver. Only the first caller gets it.
    fn take_lines(&self) -> Option<mpsc::UnboundedReceiver<String>>;
}

/// Creates worker processes. Tests inject a fake implementation.
pub trait WorkerRuntime: Send + Sync {
    fn spawn(&self, request: SpawnRequest) -> io::Result<Arc<dyn WorkerHandle>>;
}

/// Real `tokio::process` runtime used by the live bot.
#[derive(Debug, Default)]
pub struct ProcessRuntime;

impl WorkerRuntime for ProcessRuntime {
    fn spawn(&self, request: SpawnRequest) -> io::Result<Arc<dyn WorkerHandle>> {
        let mut command = Command::new(&request.exe);
        command
            .args(&request.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear()
            .envs(request.env.iter().map(|(key, value)| (key, value)));
        #[cfg(windows)]
        {
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("stdout unavailable"))?;
        let stderr = child.stderr.take();
        let backlog = Arc::new(AtomicUsize::new(0));
        let (write_tx, mut write_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let writer_backlog = backlog.clone();
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(data) = write_rx.recv().await {
                let len = data.len();
                let ok = stdin.write_all(&data).await.is_ok();
                writer_backlog.fetch_sub(len, Ordering::Relaxed);
                if !ok {
                    break;
                }
            }
        });
        let (line_tx, line_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line_tx.send(line).is_err() {
                    break;
                }
            }
        });
        if let Some(mut stderr) = stderr {
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                while let Ok(read) = stderr.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                }
            });
        }
        Ok(Arc::new(ProcessWorker {
            child: Mutex::new(child),
            write_tx,
            backlog,
            lines: Mutex::new(Some(line_rx)),
        }))
    }
}

struct ProcessWorker {
    child: Mutex<tokio::process::Child>,
    write_tx: mpsc::UnboundedSender<Vec<u8>>,
    backlog: Arc<AtomicUsize>,
    lines: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
}

impl WorkerHandle for ProcessWorker {
    fn write(&self, data: &[u8]) -> bool {
        let len = data.len();
        if self.write_tx.send(data.to_vec()).is_err() {
            return false;
        }
        self.backlog.fetch_add(len, Ordering::Relaxed);
        true
    }

    fn backlog_bytes(&self) -> usize {
        self.backlog.load(Ordering::Relaxed)
    }

    fn kill(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.start_kill();
        }
    }

    fn exited(&self) -> bool {
        let Ok(mut child) = self.child.lock() else {
            return true;
        };
        !matches!(child.try_wait(), Ok(None))
    }

    fn take_lines(&self) -> Option<mpsc::UnboundedReceiver<String>> {
        lock(&self.lines).take()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Current monotonic milliseconds.
pub fn now_monotonic_ms() -> f64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_secs_f64() * 1000.0
}

/// Current UTC epoch milliseconds.
pub fn now_epoch_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_millis() as i64,
        Err(_) => 0,
    }
}

static SECRET_ENV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:token|secret|password|passwd|passphrase|api[_-]?key|access[_-]?key|private[_-]?key|credential|authorization)").unwrap()
});

/// Child environments never inherit the bot's credentials. Port of
/// `safeChildEnv`.
pub fn safe_child_env() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(key, _)| !SECRET_ENV.is_match(key))
        .collect();
    env.sort_by(|left, right| left.0.cmp(&right.0));
    env
}

use std::collections::VecDeque;

/// Native Nemotron Python worker discovered on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NemotronRuntime {
    pub python: String,
    pub worker: String,
    pub device: String,
}

/// Locate the native Nemotron runtime. Port of `nemotronRuntime`.
pub fn nemotron_runtime(root: &Path, env: &HashMap<String, String>) -> Option<NemotronRuntime> {
    let dir = root.join(".venv-nemotron");
    let python = dir.join("Scripts").join("python.exe");
    let worker = root.join("setup").join("nemotron_asr.py");
    let device = env
        .get("KIKU_NEMOTRON_DEVICE")
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_else(|| "auto".to_string());
    if !matches!(device.as_str(), "auto" | "cpu" | "cuda") {
        return None;
    }
    if !python.is_file() || !worker.is_file() {
        return None;
    }
    let marker = std::fs::read_to_string(dir.join("kiku-runtime.txt")).ok()?;
    if marker.trim() != "nemotron-1" {
        return None;
    }
    Some(NemotronRuntime {
        python: python.to_string_lossy().into_owned(),
        worker: worker.to_string_lossy().into_owned(),
        device,
    })
}

/// Arguments for the Nemotron worker. Port of `nemotronArgs`.
pub fn nemotron_args(runtime: &NemotronRuntime, model: &str, language: &str) -> Vec<String> {
    let code = if matches!(language, "de" | "auto") {
        language
    } else {
        "en"
    };
    vec![
        "-I".to_string(),
        "-B".to_string(),
        "-X".to_string(),
        "utf8".to_string(),
        "-u".to_string(),
        runtime.worker.clone(),
        "--model".to_string(),
        model.to_string(),
        "--device".to_string(),
        runtime.device.clone(),
        "--language".to_string(),
        code.to_string(),
    ]
}

/// Bound the voice estimate to the actual stream, in 20 ms frames. Port of
/// `observeNemotronAudio`.
pub fn observe_nemotron_audio(last_voice_ms: &mut f64, pcm: &[u8], offset: usize) {
    let even_len = pcm.len() - pcm.len() % 2;
    let threshold_factor = (32768.0_f64 * 0.008).powi(2);
    let mut at = 0;
    while at + 1 < pcm.len() {
        let end = (at + 960).min(even_len);
        if end <= at {
            break;
        }
        let mut power = 0.0;
        let mut index = at;
        while index < end {
            let sample = i16::from_le_bytes([pcm[index], pcm[index + 1]]) as f64;
            power += sample * sample;
            index += 2;
        }
        let samples = (end - at) as f64 / 2.0;
        if power > samples * threshold_factor {
            *last_voice_ms = (offset + end) as f64 / BYTES_PER_MS;
        }
        at += 960;
    }
}

/// Local streaming VAD paths. Port of `localVadConfig`.
pub fn local_vad_config(
    root: &Path,
    python: &str,
    exe: &str,
    cache_root: Option<&Path>,
) -> Value {
    if python.is_empty() || exe.is_empty() {
        return Value::Null;
    }
    let Some(cache_root) = cache_root else {
        return Value::Null;
    };
    let script = root.join("setup").join("streaming_vad.py");
    let library = Path::new(exe).parent().unwrap_or(Path::new("")).join("speech.dll");
    let model = cache_root
        .join("speech.cpp")
        .join("models")
        .join("sakasegawa--silero-vad-GGUF")
        .join("2fc312514e5fc4fa4ffd02b25c76a4853fa4130e8fb9777d01502183b01238cb")
        .join("silero-vad-309K-v6.2-F32.gguf");
    if !script.is_file() || !library.is_file() || !model.is_file() {
        return Value::Null;
    }
    json!({
        "python": python,
        "script": script.to_string_lossy(),
        "library": library.to_string_lossy(),
        "model": model.to_string_lossy(),
    })
}

/// Local Cohere Nano bundle. Port of `localCohereConfig`.
pub fn local_cohere_config(
    root: &Path,
    exe: &str,
    language: &str,
    cache_root: Option<&Path>,
) -> Value {
    if !cfg!(windows) || language != "de" {
        return Value::Null;
    }
    let python = root
        .join(".venv-cohere")
        .join("Scripts")
        .join("python.exe")
        .to_string_lossy()
        .into_owned();
    let vad = local_vad_config(root, &python, exe, cache_root);
    if vad.is_null() {
        return Value::Null;
    }
    let bundle = root.join("vendor").join("cohere-nano-0.6.0");
    let runtime = bundle.join("transcribe-native-windows-x86_64-cpu-vulkan");
    let model = bundle.join("cohere-transcribe-2.0-nano-Q4_K_M.gguf");
    let script = root.join("setup").join("cohere_nano.py");
    if !runtime.join("transcribe.dll").is_file() || !model.is_file() || !script.is_file() {
        return Value::Null;
    }
    let library = vad.get("library").and_then(Value::as_str).unwrap_or("");
    let vad_model = vad.get("model").and_then(Value::as_str).unwrap_or("");
    json!({
        "python": python,
        "args": [
            "-u",
            script.to_string_lossy(),
            runtime.to_string_lossy(),
            model.to_string_lossy(),
            library,
            vad_model,
            language,
        ],
    })
}

/// Typed local onset detector config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VadConfig {
    pub python: String,
    pub script: String,
    pub library: String,
    pub model: String,
}

impl VadConfig {
    pub fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            python: value.get("python")?.as_str()?.to_string(),
            script: value.get("script")?.as_str()?.to_string(),
            library: value.get("library")?.as_str()?.to_string(),
            model: value.get("model")?.as_str()?.to_string(),
        })
    }
}

/// Typed Cohere Nano adapter config. `is_current` lets the embedder invalidate
/// a worker whose session changed.
#[derive(Clone)]
pub struct CohereConfig {
    pub python: String,
    pub args: Vec<String>,
    pub draft: bool,
    pub is_current: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl std::fmt::Debug for CohereConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CohereConfig")
            .field("python", &self.python)
            .field("args", &self.args)
            .field("draft", &self.draft)
            .field("is_current", &self.is_current.is_some())
            .finish()
    }
}

impl CohereConfig {
    pub fn from_json(value: &Value) -> Option<Self> {
        let args = value
            .get("args")?
            .as_array()?
            .iter()
            .map(|entry| entry.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            python: value.get("python")?.as_str()?.to_string(),
            args,
            draft: value.get("draft").and_then(Value::as_bool).unwrap_or(false),
            is_current: None,
        })
    }

    pub fn is_current(&self) -> bool {
        match &self.is_current {
            Some(check) => check(),
            None => true,
        }
    }
}

/// Static hub configuration, mirroring the `AsrHub` constructor options.
#[derive(Debug, Clone)]
pub struct AsrHubOptions {
    /// `speech.cpp` executable.
    pub exe: Option<String>,
    /// Redux executable for the fixed-frame backend.
    pub redux_exe: Option<String>,
    /// GGUF or model directory passed to the worker.
    pub model: String,
    pub device: String,
    pub language: String,
    pub vad: String,
    pub early_vad: Option<VadConfig>,
    pub fast_endpoint: bool,
    pub ring_ms: u64,
    pub chunk_ms: Option<u64>,
    pub flush_after_ms: u64,
    pub max_speakers: usize,
    pub idle_timeout_ms: u64,
    pub stop_timeout_ms: u64,
    pub backend: AsrBackend,
    pub nemotron: Option<NemotronRuntime>,
}

impl Default for AsrHubOptions {
    fn default() -> Self {
        let redux = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("vendor")
            .join("transcribe-redux")
            .join("kiku-redux-asr.exe");
        Self {
            exe: None,
            redux_exe: Some(redux.to_string_lossy().into_owned()),
            model: "parakeet-tdt-0.6b-v3:q8_0".to_string(),
            device: "cpu".to_string(),
            language: "en".to_string(),
            vad: "silero-vad".to_string(),
            early_vad: None,
            fast_endpoint: false,
            ring_ms: ASR_RING_MS,
            chunk_ms: None,
            flush_after_ms: 120,
            max_speakers: 8,
            idle_timeout_ms: 120_000,
            stop_timeout_ms: 3_000,
            backend: AsrBackend::SpeechCpp,
            nemotron: None,
        }
    }
}

/// Claim/cancel handle for a prewarmed Cohere worker.
#[derive(Debug, Clone)]
pub struct Preparation {
    shared: Weak<HubShared>,
    user_id: String,
    stream_id: String,
    preparation_id: u64,
    cancelled: Arc<AtomicBool>,
}

impl Preparation {
    /// Abort preparation before the worker is claimed: the speaker and its
    /// process are detached.
    pub fn cancel(&self) {
        if self.cancelled.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let speaker = {
            let mut state = lock(&shared.state);
            let matches = state
                .speakers
                .get(&self.user_id)
                .is_some_and(|speaker| {
                    speaker.stream_id == self.stream_id
                        && speaker
                            .preparation
                            .as_ref()
                            .is_some_and(|current| current.id == self.preparation_id)
                });
            if matches {
                state.speakers.remove(&self.user_id)
            } else {
                None
            }
        };
        if let Some(speaker) = speaker {
            shared.kill_speaker(speaker);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ClockAnchor {
    monotonic_ms: f64,
    wall_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreparationState {
    id: u64,
}

#[derive(Debug, Clone)]
struct RingChunk {
    data: Vec<u8>,
    capture_start: Option<f64>,
    elapsed_gap: bool,
}

#[derive(Debug, Clone)]
struct AudioSlice {
    offset: usize,
    data: Vec<u8>,
    capture_start: Option<f64>,
    elapsed_gap: bool,
}

#[derive(Debug, Clone, Default)]
struct Utterance {
    text: String,
    start_ms: Option<f64>,
    end_ms: Option<f64>,
}

#[derive(Debug, Clone)]
struct NativeCandidate {
    key: String,
    text: String,
    end_ms: f64,
}

#[derive(Debug, Clone)]
struct NemotronState {
    ready: bool,
    last_packet_at: Option<f64>,
    gap_silence_ms: f64,
    last_voice_ms: f64,
    candidate: Option<NativeCandidate>,
    item: Option<String>,
}

impl Default for NemotronState {
    fn default() -> Self {
        Self {
            ready: false,
            last_packet_at: None,
            gap_silence_ms: 0.0,
            last_voice_ms: 0.0,
            candidate: None,
            item: None,
        }
    }
}

struct CohereState {
    audio: Vec<AudioSlice>,
    seen: usize,
    bytes: usize,
    committed: usize,
    pending: BTreeSet<String>,
    draft: bool,
    ready_at: Option<Instant>,
    last_packet_at: Option<f64>,
    gap_silence_ms: f64,
    awaited_item: Option<String>,
    is_current: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl CohereState {
    fn is_current(&self) -> bool {
        match &self.is_current {
            Some(check) => check(),
            None => true,
        }
    }
}

struct Speaker {
    user_id: String,
    stream_id: String,
    name: String,
    ring: VecDeque<RingChunk>,
    buffered: usize,
    dropped: usize,
    sent: usize,
    flush_pending: bool,
    clock_anchor: Option<ClockAnchor>,
    clock_uncertain: bool,
    timeline: CaptureTimeline,
    utterances: HashMap<String, Utterance>,
    utterance_order: VecDeque<String>,
    child: Option<Arc<dyn WorkerHandle>>,
    worker_id: u64,
    dead: bool,
    logged: bool,
    last_audio_at: Instant,
    seq: u64,
    continuation_profile: bool,
    chunk_bytes: usize,
    nemotron: Option<NemotronState>,
    cohere: Option<CohereState>,
    early_vad: Option<Arc<StreamingVad>>,
    audio: Option<Vec<AudioSlice>>,
    person_noted: bool,
    preparation: Option<PreparationState>,
    flush_notify: Arc<Notify>,
    cohere_deadline: Option<Instant>,
    cohere_cancel: u64,
}

impl Speaker {
    fn new(user_id: String, capture_audio: bool, chunk_bytes: usize) -> Self {
        Self {
            user_id,
            stream_id: uuid::Uuid::new_v4().to_string(),
            name: String::new(),
            ring: VecDeque::new(),
            buffered: 0,
            dropped: 0,
            sent: 0,
            flush_pending: false,
            clock_anchor: None,
            clock_uncertain: false,
            timeline: CaptureTimeline::with_defaults(),
            utterances: HashMap::new(),
            utterance_order: VecDeque::new(),
            child: None,
            worker_id: 0,
            dead: false,
            logged: false,
            last_audio_at: Instant::now(),
            seq: 0,
            continuation_profile: false,
            chunk_bytes,
            nemotron: None,
            cohere: None,
            early_vad: None,
            audio: capture_audio.then(Vec::new),
            person_noted: false,
            preparation: None,
            flush_notify: Arc::new(Notify::new()),
            cohere_deadline: None,
            cohere_cancel: 0,
        }
    }

    fn reset_stream(&mut self) {
        self.stream_id = uuid::Uuid::new_v4().to_string();
        self.timeline = CaptureTimeline::with_defaults();
        self.sent = 0;
        if let Some(audio) = &mut self.audio {
            audio.clear();
        }
        self.dropped = 0;
        self.utterances.clear();
        self.utterance_order.clear();
    }

    fn set_name(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        self.name = name.chars().take(MAX_NAME).collect();
    }
}

fn js_round(value: f64) -> f64 {
    if value.is_finite() {
        (value + 0.5).floor()
    } else {
        value
    }
}

fn js_round_i64(value: f64) -> i64 {
    js_round(value) as i64
}

fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(_) => true,
    }
}

fn json_f64(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

fn json_string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn cap_tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    text.chars().skip(count - max).collect()
}

fn cap_head(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn candidate_key(start: Option<f64>, end: Option<f64>) -> Option<String> {
    let (start, end) = (start?, end?);
    if !is_safe_integer(start)
        || !is_safe_integer(end)
        || start < 0.0
        || end <= start
        || end - start > COHERE_DRAFT_MAX_REGION_MS
    {
        return None;
    }
    Some(format!("{}:{}", start as i64, end as i64))
}

struct HubState {
    speakers: HashMap<String, Speaker>,
    closed: bool,
    paused: bool,
}

pub(crate) struct HubShared {
    options: Mutex<AsrHubOptions>,
    host: Arc<dyn AsrHost>,
    runtime: Arc<dyn WorkerRuntime>,
    state: Mutex<HubState>,
    retiring: Mutex<HashMap<u64, Arc<dyn WorkerHandle>>>,
}

static WORKER_IDS: AtomicU64 = AtomicU64::new(1);
static PREPARATION_IDS: AtomicU64 = AtomicU64::new(1);

/// Per-call recognition hub. Cheap to clone; all clones share one state.
#[derive(Clone)]
pub struct AsrHub {
    shared: Arc<HubShared>,
}

impl AsrHub {
    pub fn new(
        options: AsrHubOptions,
        host: Arc<dyn AsrHost>,
        runtime: Arc<dyn WorkerRuntime>,
    ) -> Self {
        Self {
            shared: Arc::new(HubShared {
                options: Mutex::new(options),
                host,
                runtime,
                state: Mutex::new(HubState {
                    speakers: HashMap::new(),
                    closed: false,
                    paused: false,
                }),
                retiring: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Build a hub with the real `tokio::process` runtime.
    pub fn with_process_runtime(options: AsrHubOptions, host: Arc<dyn AsrHost>) -> Self {
        Self::new(options, host, Arc::new(ProcessRuntime))
    }

    /// Buffer one PCM frame (24 kHz mono s16le) for a speaker.
    pub fn tap(&self, user_id: &str, pcm: &[u8], name: &str) {
        self.tap_with_capture(user_id, pcm, name, None);
    }

    pub fn tap_with_capture(
        &self,
        user_id: &str,
        pcm: &[u8],
        name: &str,
        capture: Option<CaptureTimestamp>,
    ) {
        self.shared.tap(user_id, pcm, name, capture);
    }

    /// Stop and forget one speaker.
    pub fn detach(&self, user_id: &str) {
        let speaker = {
            let mut state = lock(&self.shared.state);
            state.speakers.remove(user_id)
        };
        if let Some(speaker) = speaker {
            self.shared.kill_speaker(speaker);
        }
    }

    /// Stop every worker. Later taps are ignored.
    pub fn close(&self) {
        let speakers: Vec<Speaker> = {
            let mut state = lock(&self.shared.state);
            state.closed = true;
            state.speakers.drain().map(|(_, sp)| sp).collect()
        };
        for speaker in speakers {
            self.shared.kill_speaker(speaker);
        }
        let retiring: Vec<Arc<dyn WorkerHandle>> = {
            let mut retiring = lock(&self.shared.retiring);
            retiring.drain().map(|(_, child)| child).collect()
        };
        for child in retiring {
            child.kill();
        }
    }

    /// Stop every worker before freeing models. Waits up to `stop_timeout_ms`
    /// for exits and reports the workers that stayed unconfirmed.
    pub async fn pause(&self) -> PauseReport {
        self.shared.pause().await
    }

    /// Allow new workers after a pause, but only when nothing is retiring.
    pub fn resume(&self) -> bool {
        {
            let mut retiring = lock(&self.shared.retiring);
            retiring.retain(|_, child| !child.exited());
            if !retiring.is_empty() {
                return false;
            }
        }
        let mut state = lock(&self.shared.state);
        if !state.closed {
            state.paused = false;
        }
        !state.paused
    }

    /// Start a Cohere worker without consuming audio, so setup latency is paid
    /// before the speaker talks. Returns a handle that aborts the preparation.
    pub fn prewarm_cohere(&self, user_id: &str) -> Option<Preparation> {
        self.shared.prewarm_cohere(user_id)
    }

    pub fn backend(&self) -> AsrBackend {
        lock(&self.shared.options).backend
    }

    pub fn set_backend(&self, backend: AsrBackend) {
        lock(&self.shared.options).backend = backend;
    }

    pub fn model(&self) -> String {
        lock(&self.shared.options).model.clone()
    }

    pub fn set_model(&self, model: impl Into<String>) {
        lock(&self.shared.options).model = model.into();
    }

    pub fn language(&self) -> String {
        lock(&self.shared.options).language.clone()
    }

    pub fn set_language(&self, language: impl Into<String>) {
        lock(&self.shared.options).language = language.into();
    }

    pub fn set_nemotron(&self, runtime: Option<NemotronRuntime>) {
        lock(&self.shared.options).nemotron = runtime;
    }

    pub fn nemotron(&self) -> Option<NemotronRuntime> {
        lock(&self.shared.options).nemotron.clone()
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.shared.state).closed
    }

    pub fn is_paused(&self) -> bool {
        lock(&self.shared.state).paused
    }

    pub fn is_enabled(&self) -> bool {
        let state = lock(&self.shared.state);
        self.shared.enabled_in(&state)
    }

    pub fn speaker_count(&self) -> usize {
        lock(&self.shared.state).speakers.len()
    }

    pub fn retiring_count(&self) -> usize {
        let mut retiring = lock(&self.shared.retiring);
        retiring.retain(|_, child| !child.exited());
        retiring.len()
    }

    pub fn speaker_snapshot(&self, user_id: &str) -> Option<SpeakerSnapshot> {
        let state = lock(&self.shared.state);
        let speaker = state.speakers.get(user_id)?;
        Some(SpeakerSnapshot {
            user_id: speaker.user_id.clone(),
            name: speaker.name.clone(),
            stream_id: speaker.stream_id.clone(),
            worker_id: speaker.worker_id,
            buffered: speaker.buffered,
            dropped: speaker.dropped,
            sent: speaker.sent,
            dead: speaker.dead,
            continuation_profile: speaker.continuation_profile,
            chunk_bytes: speaker.chunk_bytes,
            has_worker: speaker.child.is_some(),
            cohere_ready: speaker
                .cohere
                .as_ref()
                .is_some_and(|cohere| cohere.ready_at.is_some()),
            nemotron_ready: speaker
                .nemotron
                .as_ref()
                .is_some_and(|nemotron| nemotron.ready),
        })
    }

    /// Feed one worker stdout line. Embedders that own the pipes can call
    /// this; the built-in reader task uses the same path.
    pub fn handle_line(&self, user_id: &str, worker_id: u64, line: &str) {
        self.shared.handle_line(user_id, worker_id, line);
    }

    /// Full-identity variant used by the worker reader task.
    pub fn handle_worker_line(
        &self,
        user_id: &str,
        stream_id: &str,
        worker_id: u64,
        line: &str,
    ) {
        self.shared
            .handle_worker_line(user_id, stream_id, worker_id, line);
    }

    /// Observe that a worker's stdout closed.
    pub fn worker_closed(&self, user_id: &str, stream_id: &str, worker_id: u64) {
        self.shared
            .worker_closed(user_id, stream_id, worker_id);
    }

    /// Run the silence-tail flush immediately. Mostly useful for embedders
    /// and tests.
    pub fn flush_speaker(&self, user_id: &str) {
        let shared = self.shared.clone();
        let stream = {
            let state = lock(&shared.state);
            state
                .speakers
                .get(user_id)
                .map(|speaker| speaker.stream_id.clone())
        };
        if let Some(stream) = stream {
            shared.flush_audio(user_id, &stream);
        }
    }

    /// Insert packet-gap silence up to a monotonic timestamp. Test/embedder
    /// hook for the Cohere/Nemotron profiles.
    pub fn fill_streaming_gap(&self, user_id: &str, through_ms: f64) {
        let mut state = lock(&self.shared.state);
        let Some(speaker) = state.speakers.get_mut(user_id) else {
            return;
        };
        self.shared.fill_streaming_gap(speaker, through_ms);
    }

    /// Map a worker byte range back to microphone arrival times.
    pub fn timeline_interval(&self, user_id: &str, start_ms: f64, end_ms: f64) -> Option<CaptureInterval> {
        let state = lock(&self.shared.state);
        state
            .speakers
            .get(user_id)?
            .timeline
            .interval(start_ms, end_ms)
    }
}

impl HubShared {
    fn options(&self) -> MutexGuard<'_, AsrHubOptions> {
        lock(&self.options)
    }

    fn enabled_in(&self, state: &HubState) -> bool {
        !state.closed && !state.paused && self.host.enabled()
    }

    fn ring_bytes(&self) -> usize {
        self.options().ring_ms as usize * BYTES_PER_MS_USIZE
    }

    fn max_speakers(&self) -> usize {
        self.options().max_speakers
    }

    fn default_chunk_bytes(&self) -> usize {
        let options = self.options();
        let chunk = options
            .chunk_ms
            .unwrap_or(if options.fast_endpoint && options.backend == AsrBackend::SpeechCpp {
                ASR_FAST_CHUNK_MS
            } else {
                ASR_CHUNK_MS
            });
        chunk as usize * BYTES_PER_MS_USIZE
    }

    fn fast_endpoint_enabled(&self, backend: AsrBackend) -> bool {
        let options = self.options();
        options.fast_endpoint && backend == AsrBackend::SpeechCpp
    }

    fn cpu_parakeet(&self) -> bool {
        let options = self.options();
        options.backend == AsrBackend::SpeechCpp
            && options.device == "cpu"
            && cpu_parakeet_model(&options.model)
    }

    fn default_cohere(&self, user_id: &str) -> Option<CohereConfig> {
        if !self.cpu_parakeet() {
            return None;
        }
        self.host.cohere_for(user_id)
    }

    fn tap(
        self: &Arc<Self>,
        user_id: &str,
        pcm: &[u8],
        name: &str,
        capture: Option<CaptureTimestamp>,
    ) {
        if pcm.is_empty() {
            return;
        }
        let id = user_id.to_string();
        if id.is_empty() {
            return;
        }
        let mut state = lock(&self.state);
        if !self.enabled_in(&state) {
            return;
        }
        if !state.speakers.contains_key(&id) {
            let backend = self.options().backend;
            if backend == AsrBackend::NemotronStream
                && (!state.speakers.is_empty() || !lock(&self.retiring).is_empty())
            {
                return;
            }
            if state.speakers.len() >= self.max_speakers() {
                return;
            }
            let cohere = self.default_cohere(&id);
            self.open_in(&mut state, &id, cohere, None);
        }
        let Some(speaker) = state.speakers.get_mut(&id) else {
            return;
        };
        if speaker.preparation.take().is_some() {
            // First real audio claims the prewarmed worker.
        }
        if speaker
            .cohere
            .as_ref()
            .is_some_and(|cohere| !cohere.is_current())
        {
            self.worker_failed(speaker, "the session changed");
            return;
        }
        speaker.set_name(name);
        let mono = capture
            .and_then(|value| value.monotonic_ms)
            .filter(|value| value.is_finite())
            .unwrap_or_else(now_monotonic_ms);
        let wall = capture
            .and_then(|value| value.utc_ms)
            .filter(|value| value.is_finite())
            .unwrap_or_else(|| now_epoch_ms() as f64);
        if speaker.clock_anchor.is_none() {
            speaker.clock_anchor = Some(ClockAnchor {
                monotonic_ms: mono,
                wall_ms: wall,
            });
        }
        if let Some(anchor) = speaker.clock_anchor {
            if (wall - (anchor.wall_ms + mono - anchor.monotonic_ms)).abs() > 1000.0 {
                speaker.clock_uncertain = true;
            }
        }
        speaker.last_audio_at = Instant::now();
        let duration = pcm.len() as f64 / BYTES_PER_MS;
        let capture_start = speaker
            .clock_anchor
            .map(|anchor| anchor.wall_ms + (mono - anchor.monotonic_ms) - duration);
        let flush_after = self.options().flush_after_ms as f64;
        if speaker.cohere.is_some() || speaker.nemotron.is_some() {
            let last_packet = speaker
                .cohere
                .as_ref()
                .and_then(|stream| stream.last_packet_at)
                .or_else(|| {
                    speaker
                        .nemotron
                        .as_ref()
                        .and_then(|stream| stream.last_packet_at)
                });
            if let Some(last_packet) = last_packet {
                if mono - last_packet >= flush_after {
                    self.fill_streaming_gap(speaker, mono - duration);
                }
            }
            if let Some(cohere) = &mut speaker.cohere {
                cohere.last_packet_at = Some(mono);
                cohere.gap_silence_ms = 0.0;
            }
            if let Some(nemotron) = &mut speaker.nemotron {
                nemotron.last_packet_at = Some(mono);
                nemotron.gap_silence_ms = 0.0;
                observe_nemotron_audio(
                    &mut nemotron.last_voice_ms,
                    pcm,
                    speaker.sent + speaker.buffered,
                );
                if let Some(candidate) = &nemotron.candidate {
                    if nemotron.last_voice_ms > candidate.end_ms + 40.0 {
                        self.revoke_native(speaker);
                    }
                }
            }
        }
        self.buffer(speaker, pcm, capture_start, false);
        self.pump(speaker);
        if let Some(vad) = &speaker.early_vad {
            if !vad.push(pcm, true) {
                self.stop_early_vad(speaker, true);
            }
        }
        speaker.flush_notify.notify_one();
    }

    fn open_in(
        self: &Arc<Self>,
        state: &mut HubState,
        user_id: &str,
        cohere: Option<CohereConfig>,
        preparation: Option<u64>,
    ) {
        let capture_audio = self.host.capture_turn_audio();
        let mut speaker = Speaker::new(
            user_id.to_string(),
            capture_audio,
            self.default_chunk_bytes(),
        );
        speaker.preparation = preparation.map(|id| PreparationState { id });
        state.speakers.insert(user_id.to_string(), speaker);
        let Some(speaker) = state.speakers.get_mut(user_id) else {
            return;
        };
        self.start_speaker(speaker, cohere);
        let notify = speaker.flush_notify.clone();
        let stream_id = speaker.stream_id.clone();
        self.spawn_flush_loop(user_id.to_string(), stream_id.clone(), notify);
        self.spawn_idle_watcher(user_id.to_string(), stream_id);
    }

    fn prewarm_cohere(self: &Arc<Self>, user_id: &str) -> Option<Preparation> {
        let id = user_id.to_string();
        if id.is_empty() {
            return None;
        }
        let mut state = lock(&self.state);
        if !self.enabled_in(&state)
            || state.speakers.contains_key(&id)
            || state.speakers.len() >= self.max_speakers()
        {
            return None;
        }
        let backend = self.options().backend;
        if backend == AsrBackend::NemotronStream {
            let has_nemotron = self.options().nemotron.is_some();
            if !has_nemotron
                || !state.speakers.is_empty()
                || !lock(&self.retiring).is_empty()
            {
                return None;
            }
        }
        let cohere: Option<CohereConfig> = if backend == AsrBackend::NemotronStream {
            None
        } else {
            Some(self.default_cohere(&id)?)
        };
        let preparation_id = PREPARATION_IDS.fetch_add(1, Ordering::Relaxed);
        self.open_in(&mut state, &id, cohere, Some(preparation_id));
        let speaker = state.speakers.get(&id)?;
        if speaker.dead {
            return None;
        }
        Some(Preparation {
            shared: Arc::downgrade(self),
            user_id: id,
            stream_id: speaker.stream_id.clone(),
            preparation_id,
            cancelled: Arc::new(AtomicBool::new(false)),
        })
    }

    fn start_speaker(self: &Arc<Self>, speaker: &mut Speaker, cohere: Option<CohereConfig>) {
        let (backend, model, device, language, vad, early_vad, redux_exe, exe, nemotron) = {
            let options = self.options();
            (
                options.backend,
                options.model.clone(),
                options.device.clone(),
                options.language.clone(),
                options.vad.clone(),
                options.early_vad.clone(),
                options.redux_exe.clone(),
                options.exe.clone(),
                options.nemotron.clone(),
            )
        };
        let native = backend == AsrBackend::NemotronStream;
        let redux = backend == AsrBackend::TranscribeCpp;
        let continuation_vad = if cohere.is_none() && self.cpu_parakeet() {
            self.host.continuation_vad_for(&speaker.user_id)
        } else {
            None
        };
        let program = if native {
            nemotron.as_ref().map(|runtime| runtime.python.clone())
        } else if let Some(cohere) = &cohere {
            Some(cohere.python.clone())
        } else if redux {
            redux_exe
        } else {
            exe
        };
        let Some(program) = program else {
            speaker.dead = true;
            return;
        };
        speaker.continuation_profile =
            native || cohere.is_some() || continuation_vad.is_some();
        speaker.chunk_bytes = if native || cohere.is_some() {
            COHERE_FRAME_MS as usize * BYTES_PER_MS_USIZE
        } else if continuation_vad.is_some() {
            let options = self.options();
            options.chunk_ms.unwrap_or(ASR_FAST_CHUNK_MS) as usize * BYTES_PER_MS_USIZE
        } else {
            self.default_chunk_bytes()
        };
        let early = if native || cohere.is_some() {
            None
        } else {
            continuation_vad.clone().or(early_vad)
        };
        if native {
            speaker.nemotron = Some(NemotronState::default());
        }
        if let Some(cohere_config) = &cohere {
            speaker.cohere = Some(CohereState {
                audio: Vec::new(),
                seen: 0,
                bytes: 0,
                committed: 0,
                pending: BTreeSet::new(),
                draft: cohere_config.draft,
                ready_at: None,
                last_packet_at: None,
                gap_silence_ms: 0.0,
                awaited_item: None,
                is_current: cohere_config.is_current.clone(),
            });
        }
        let mut args = if native {
            nemotron.as_ref().map_or_else(Vec::new, |runtime| {
                nemotron_args(runtime, &model, &language)
            })
        } else if let Some(cohere) = &cohere {
            cohere.args.clone()
        } else if redux {
            vec![model.clone()]
        } else {
            vec![
                "asr".to_string(),
                model.clone(),
                "-".to_string(),
                "--rate".to_string(),
                ASR_RATE.to_string(),
                "--vad".to_string(),
                vad,
                "--format".to_string(),
                "json".to_string(),
                "--device".to_string(),
                device,
            ]
        };
        if cohere.is_none() && (continuation_vad.is_some() || self.fast_endpoint_enabled(backend)) {
            args.push("--min-silence-duration-ms".to_string());
            args.push("350".to_string());
            args.push("--speech-pad-ms".to_string());
            args.push(if continuation_vad.is_some() { "300" } else { "90" }.to_string());
        }
        if continuation_vad.is_some() {
            args.push("--threads".to_string());
            args.push("2".to_string());
        }
        let mut env = safe_child_env();
        if let Some(cohere) = &cohere {
            env.push((
                "KIKU_COHERE_PRIME_DECODER".to_string(),
                if speaker.preparation.is_some() { "1" } else { "0" }.to_string(),
            ));
            env.push((
                "KIKU_COHERE_DIALOG_DRAFT".to_string(),
                if cohere.draft { "1" } else { "0" }.to_string(),
            ));
        }
        let request = SpawnRequest {
            kind: SpawnKind::Asr,
            exe: program,
            args,
            env,
        };
        match self.runtime.spawn(request) {
            Ok(child) => {
                let worker_id = WORKER_IDS.fetch_add(1, Ordering::Relaxed);
                speaker.child = Some(child.clone());
                speaker.worker_id = worker_id;
                speaker.dead = false;
                self.spawn_line_reader(
                    speaker.user_id.clone(),
                    speaker.stream_id.clone(),
                    worker_id,
                    child,
                );
                if cohere.is_some() {
                    self.arm_cohere(speaker, 10_000);
                } else if native {
                    self.arm_cohere(speaker, 90_000);
                }
            }
            Err(_) => {
                self.worker_failed(speaker, "could not start");
                return;
            }
        }
        if !speaker.dead {
            if let Some(vad_config) = early {
                let weak = Arc::downgrade(self);
                let user_id = speaker.user_id.clone();
                let stream_id = speaker.stream_id.clone();
                let start_weak = weak.clone();
                let start_user = user_id.clone();
                let start_stream = stream_id.clone();
                let failed_weak = weak;
                let failed_user = user_id;
                let failed_stream = stream_id;
                match StreamingVad::start(
                    self.runtime.clone(),
                    vad_config,
                    Arc::new(move || {
                        let Some(shared) = start_weak.upgrade() else {
                            return;
                        };
                        let state = lock(&shared.state);
                        let Some(speaker) = state.speakers.get(&start_user) else {
                            return;
                        };
                        if speaker.stream_id != start_stream
                            || speaker.dead
                            || !shared.enabled_in(&state)
                        {
                            return;
                        }
                        shared.host.on_speech_start(&start_user);
                    }),
                    Arc::new(move || {
                        let Some(shared) = failed_weak.upgrade() else {
                            return;
                        };
                        let mut state = lock(&shared.state);
                        let Some(speaker) = state.speakers.get_mut(&failed_user) else {
                            return;
                        };
                        if speaker.stream_id != failed_stream {
                            return;
                        }
                        speaker.continuation_profile = false;
                        shared
                            .host
                            .log("[ASR] Early voice detection stopped; using ASR speech events.");
                    }),
                ) {
                    Ok(vad) => speaker.early_vad = Some(vad),
                    Err(_) => {
                        speaker.continuation_profile = false;
                        self.host.log(
                            "[ASR] Could not start early voice detection; using ASR speech events.",
                        );
                    }
                }
            }
        }
    }

    fn spawn_line_reader(
        self: &Arc<Self>,
        user_id: String,
        stream_id: String,
        worker_id: u64,
        handle: Arc<dyn WorkerHandle>,
    ) {
        let Some(mut lines) = handle.take_lines() else {
            return;
        };
        let shared = self.clone();
        tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                shared.handle_worker_line(&user_id, &stream_id, worker_id, &line);
            }
            shared.worker_closed(&user_id, &stream_id, worker_id);
        });
    }

    fn spawn_flush_loop(
        self: &Arc<Self>,
        user_id: String,
        stream_id: String,
        notify: Arc<Notify>,
    ) {
        let shared = self.clone();
        let flush_after = Duration::from_millis(self.options().flush_after_ms.max(1));
        tokio::spawn(async move {
            loop {
                notify.notified().await;
                loop {
                    tokio::time::sleep(flush_after).await;
                    let state = lock(&shared.state);
                    let Some(speaker) = state.speakers.get(&user_id) else {
                        return;
                    };
                    if speaker.stream_id != stream_id || speaker.dead {
                        return;
                    }
                    if speaker.last_audio_at.elapsed() < flush_after {
                        drop(state);
                        continue;
                    }
                    let current = speaker.stream_id.clone();
                    drop(state);
                    shared.flush_audio(&user_id, &current);
                    break;
                }
            }
        });
    }

    fn spawn_idle_watcher(self: &Arc<Self>, user_id: String, stream_id: String) {
        let shared = self.clone();
        let idle = Duration::from_millis(self.options().idle_timeout_ms.max(1));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(idle).await;
                let state = lock(&shared.state);
                let Some(speaker) = state.speakers.get(&user_id) else {
                    return;
                };
                if speaker.stream_id != stream_id || speaker.dead {
                    return;
                }
                if speaker.preparation.is_some() || speaker.last_audio_at.elapsed() <= idle {
                    continue;
                }
                drop(state);
                shared.fail_speaker(&user_id, &stream_id, "timed out");
                return;
            }
        });
    }
}

fn cpu_parakeet_model(model: &str) -> bool {
    static PARAKEET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[\\/])parakeet-tdt-0\.6b-v3(?::q8_0|-q8_0\.gguf)$").unwrap()
    });
    PARAKEET.is_match(model)
}

impl HubShared {
    fn buffer(
        &self,
        speaker: &mut Speaker,
        pcm: &[u8],
        capture_start: Option<f64>,
        elapsed_gap: bool,
    ) {
        if pcm.is_empty() {
            return;
        }
        speaker.ring.push_back(RingChunk {
            data: pcm.to_vec(),
            capture_start,
            elapsed_gap,
        });
        let ring_bytes = self.ring_bytes();
        if let Some(cohere) = &mut speaker.cohere {
            cohere.audio.push(AudioSlice {
                offset: cohere.seen,
                data: pcm.to_vec(),
                capture_start,
                elapsed_gap,
            });
            cohere.seen += pcm.len();
            cohere.bytes += pcm.len();
            while cohere.bytes > ring_bytes && !cohere.audio.is_empty() {
                let first = cohere.audio.remove(0);
                cohere.bytes = cohere.bytes.saturating_sub(first.data.len());
            }
        }
        speaker.buffered += pcm.len();
        // Bounded ring: drop the OLDEST audio, never grow past ringMs.
        while speaker.buffered > ring_bytes {
            let over = speaker.buffered - ring_bytes;
            let Some(first) = speaker.ring.front_mut() else {
                break;
            };
            if first.data.len() <= over {
                let length = first.data.len();
                speaker.ring.pop_front();
                speaker.buffered -= length;
                speaker.dropped += length;
            } else {
                first.data.drain(..over);
                if let Some(capture_start) = &mut first.capture_start {
                    *capture_start += over as f64 / BYTES_PER_MS;
                }
                speaker.buffered -= over;
                speaker.dropped += over;
            }
        }
    }

    fn take(&self, speaker: &mut Speaker, n: usize) -> Vec<u8> {
        let ring_bytes = self.ring_bytes();
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut left = n;
        while left > 0 {
            let Some(first) = speaker.ring.front_mut() else {
                break;
            };
            let use_len = first.data.len().min(left);
            let part = first.data[..use_len].to_vec();
            speaker.timeline.add(
                (speaker.sent + (n - left)) as f64,
                use_len as f64,
                first.capture_start,
                speaker.dropped > 0 || speaker.clock_uncertain,
                first.elapsed_gap,
            );
            parts.push(part);
            left -= use_len;
            if use_len == first.data.len() {
                speaker.ring.pop_front();
            } else {
                first.data.drain(..use_len);
                if let Some(capture_start) = &mut first.capture_start {
                    *capture_start += use_len as f64 / BYTES_PER_MS;
                }
            }
        }
        speaker.buffered = speaker.buffered.saturating_sub(n);
        let data: Vec<u8> = parts.into_iter().flatten().collect();
        if let Some(audio) = &mut speaker.audio {
            audio.push(AudioSlice {
                offset: speaker.sent,
                data: data.clone(),
                capture_start: None,
                elapsed_gap: false,
            });
            let cutoff = (speaker.sent + n).saturating_sub(ring_bytes);
            while let Some(first) = audio.first() {
                if first.offset + first.data.len() <= cutoff {
                    audio.remove(0);
                } else {
                    break;
                }
            }
        }
        data
    }

    fn turn_audio(&self, speaker: &Speaker, start_ms: f64, end_ms: f64) -> Option<Vec<u8>> {
        let audio = speaker.audio.as_ref()?;
        if audio.is_empty() || !start_ms.is_finite() || !end_ms.is_finite() {
            return None;
        }
        let start = 2 * js_round_i64(start_ms * ASR_RATE as f64 / 1000.0);
        let end = 2 * js_round_i64(end_ms * ASR_RATE as f64 / 1000.0);
        let ring_bytes = self.ring_bytes() as i64;
        let floor = (speaker.sent as i64).saturating_sub(ring_bytes);
        if start < floor.max(0).max(audio[0].offset as i64)
            || end > speaker.sent as i64
            || end <= start
        {
            return None;
        }
        let mut parts: Vec<u8> = Vec::new();
        for slice in audio {
            let offset = slice.offset as i64;
            if offset >= end {
                break;
            }
            let slice_end = offset + slice.data.len() as i64;
            if slice_end > start {
                let from = (start - offset).max(0) as usize;
                let to = (end - offset).min(slice.data.len() as i64).max(0) as usize;
                if to > from {
                    parts.extend_from_slice(&slice.data[from..to]);
                }
            }
        }
        if parts.len() == (end - start) as usize {
            Some(parts)
        } else {
            None
        }
    }

    fn pump(&self, speaker: &mut Speaker) {
        if speaker.dead {
            return;
        }
        let Some(child) = speaker.child.clone() else {
            return;
        };
        let chunk_bytes = speaker.chunk_bytes.max(1);
        while speaker.buffered >= chunk_bytes {
            // Child is behind: keep the audio in the bounded ring and let it drop.
            if child.backlog_bytes() > ASR_MAX_STDIN_BYTES {
                return;
            }
            let data = self.take(speaker, chunk_bytes);
            if !child.write(&data) {
                return;
            }
            speaker.sent += data.len();
        }
        if speaker.flush_pending
            && speaker.buffered > 0
            && child.backlog_bytes() <= ASR_MAX_STDIN_BYTES
        {
            let data = self.take(speaker, speaker.buffered);
            if !child.write(&data) {
                return;
            }
            speaker.sent += data.len();
        }
        if speaker.buffered == 0 {
            speaker.flush_pending = false;
        }
    }

    fn fill_streaming_gap(&self, speaker: &mut Speaker, through: f64) {
        let (last_packet_at, gap_silence_ms, limit) =
            if let Some(cohere) = &speaker.cohere {
                (
                    cohere.last_packet_at,
                    cohere.gap_silence_ms,
                    COHERE_GAP_LIMIT_MS,
                )
            } else if let Some(nemotron) = &speaker.nemotron {
                (
                    nemotron.last_packet_at,
                    nemotron.gap_silence_ms,
                    NEMOTRON_GAP_LIMIT_MS,
                )
            } else {
                return;
            };
        let Some(last_packet_at) = last_packet_at else {
            return;
        };
        // Fractional monotonic timestamps can subtract to 99.999999999 ms at
        // an exact frame boundary. Only tolerate a nanosecond of round-off.
        let elapsed =
            ((through - last_packet_at + 1e-6) / COHERE_FRAME_MS).floor() * COHERE_FRAME_MS;
        let quiet = limit.min(elapsed);
        if quiet <= gap_silence_ms {
            return;
        }
        if let Some(cohere) = &mut speaker.cohere {
            cohere.gap_silence_ms = quiet;
        }
        if let Some(nemotron) = &mut speaker.nemotron {
            nemotron.gap_silence_ms = quiet;
        }
        let bytes = ((quiet - gap_silence_ms) * BYTES_PER_MS).max(0.0) as usize;
        self.buffer(speaker, &vec![0u8; bytes], None, true);
        self.pump(speaker);
    }

    fn flush_audio(self: &Arc<Self>, user_id: &str, stream_id: &str) {
        let mut state = lock(&self.state);
        if !self.enabled_in(&state) {
            return;
        }
        let Some(speaker) = state.speakers.get_mut(user_id) else {
            return;
        };
        if speaker.dead || speaker.stream_id != stream_id {
            return;
        }
        if speaker.cohere.is_some() || speaker.nemotron.is_some() {
            let last_packet = speaker
                .cohere
                .as_ref()
                .and_then(|stream| stream.last_packet_at)
                .or_else(|| {
                    speaker
                        .nemotron
                        .as_ref()
                        .and_then(|stream| stream.last_packet_at)
                });
            let Some(_) = last_packet else {
                return;
            };
            let now = now_monotonic_ms();
            // Leave one frame for the next arrival. Feeding the entire tail
            // now would report more silence than happened on the call.
            self.fill_streaming_gap(speaker, now - COHERE_FRAME_MS);
            let (gap, last, limit) = if let Some(cohere) = &speaker.cohere {
                (
                    cohere.gap_silence_ms,
                    cohere.last_packet_at.unwrap_or(now),
                    COHERE_GAP_LIMIT_MS,
                )
            } else {
                let nemotron = speaker.nemotron.as_ref().unwrap();
                (
                    nemotron.gap_silence_ms,
                    nemotron.last_packet_at.unwrap_or(now),
                    NEMOTRON_GAP_LIMIT_MS,
                )
            };
            if gap < limit {
                let next_at = last + gap + 2.0 * COHERE_FRAME_MS;
                let delay = (next_at - now).max(1.0) as u64;
                let shared = self.clone();
                let user_id = user_id.to_string();
                let stream_id = stream_id.to_string();
                drop(state);
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    shared.flush_audio(&user_id, &stream_id);
                });
            }
            return;
        }
        if let Some(vad) = &speaker.early_vad {
            if !vad.end_utterance() {
                speaker.continuation_profile = false;
            }
        }
        // speech.cpp's VAD needs a short silence tail after Discord stops
        // sending packets. Redux completes one fixed offline frame.
        let backend = self.options().backend;
        let frame = 5000 * BYTES_PER_MS_USIZE;
        let pending = speaker.sent + speaker.buffered;
        let silence = if backend == AsrBackend::TranscribeCpp {
            (frame - pending % frame) % frame
        } else {
            800 * BYTES_PER_MS_USIZE
        };
        if silence > 0 {
            self.buffer(speaker, &vec![0u8; silence], None, false);
        }
        speaker.flush_pending = true;
        self.pump(speaker);
    }

    fn arm_cohere(self: &Arc<Self>, speaker: &mut Speaker, timeout_ms: u64) {
        speaker.cohere_cancel = speaker.cohere_cancel.wrapping_add(1);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        speaker.cohere_deadline = Some(deadline);
        let user_id = speaker.user_id.clone();
        let stream_id = speaker.stream_id.clone();
        let shared = self.clone();
        tokio::spawn(async move {
            shared.cohere_timeout(user_id, stream_id, deadline).await;
        });
    }

    fn clear_cohere_timer(&self, speaker: &mut Speaker) {
        speaker.cohere_cancel = speaker.cohere_cancel.wrapping_add(1);
        speaker.cohere_deadline = None;
    }

    async fn cohere_timeout(
        self: &Arc<Self>,
        user_id: String,
        stream_id: String,
        deadline: Instant,
    ) {
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            tokio::time::sleep(wait.min(Duration::from_millis(250))).await;
        }
        let mut state = lock(&self.state);
        let Some(speaker) = state.speakers.get_mut(&user_id) else {
            return;
        };
        if speaker.stream_id != stream_id || speaker.dead {
            return;
        }
        if speaker.cohere_deadline != Some(deadline) {
            return;
        }
        speaker.cohere_deadline = None;
        self.worker_failed(speaker, "timed out");
    }

    async fn pause(self: &Arc<Self>) -> PauseReport {
        let stop_timeout = self.options().stop_timeout_ms;
        let mut children: HashMap<u64, Arc<dyn WorkerHandle>> = HashMap::new();
        {
            let mut retiring = lock(&self.retiring);
            for (id, child) in retiring.drain() {
                children.insert(id, child);
            }
        }
        let speakers: Vec<Speaker> = {
            let mut state = lock(&self.state);
            state.paused = true;
            state.speakers.drain().map(|(_, speaker)| speaker).collect()
        };
        for speaker in &speakers {
            if let Some(child) = &speaker.child {
                children.insert(speaker.worker_id, child.clone());
            }
            if let Some(vad) = &speaker.early_vad {
                if let Some(handle) = vad.handle() {
                    children.insert(vad.worker_id(), handle);
                }
            }
        }
        for speaker in speakers {
            self.kill_speaker(speaker);
        }
        for child in children.values() {
            child.kill();
        }
        // Retry stopping any previously unconfirmed children without losing
        // handles.
        let deadline = Instant::now() + Duration::from_millis(stop_timeout);
        loop {
            if children.values().all(|child| child.exited()) || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut report = PauseReport::default();
        let mut retiring = lock(&self.retiring);
        for (id, child) in children {
            if child.exited() {
                report.stopped += 1;
                retiring.remove(&id);
            } else {
                report.unconfirmed += 1;
                retiring.insert(id, child);
            }
        }
        report
    }

    fn track_retiring(&self, worker_id: u64, child: Arc<dyn WorkerHandle>) {
        let mut retiring = lock(&self.retiring);
        if child.exited() {
            retiring.remove(&worker_id);
        } else {
            retiring.insert(worker_id, child);
        }
    }
}

impl HubShared {
    fn handle_line(self: &Arc<Self>, user_id: &str, worker_id: u64, line: &str) {
        let mut state = lock(&self.state);
        if !self.enabled_in(&state) {
            return;
        }
        let Some(speaker) = state.speakers.get_mut(user_id) else {
            return;
        };
        if speaker.worker_id != worker_id {
            return;
        }
        self.message(speaker, line);
    }

    fn handle_worker_line(
        self: &Arc<Self>,
        user_id: &str,
        stream_id: &str,
        worker_id: u64,
        line: &str,
    ) {
        let mut state = lock(&self.state);
        if !self.enabled_in(&state) {
            return;
        }
        let Some(speaker) = state.speakers.get_mut(user_id) else {
            return;
        };
        if speaker.stream_id != stream_id || speaker.worker_id != worker_id {
            return;
        }
        self.message(speaker, line);
    }

    fn worker_closed(self: &Arc<Self>, user_id: &str, stream_id: &str, worker_id: u64) {
        let mut state = lock(&self.state);
        if !self.enabled_in(&state) {
            return;
        }
        let Some(speaker) = state.speakers.get_mut(user_id) else {
            return;
        };
        if speaker.stream_id != stream_id || speaker.worker_id != worker_id {
            return;
        }
        self.worker_failed(speaker, "stopped");
    }

    fn message(self: &Arc<Self>, speaker: &mut Speaker, line: &str) {
        if speaker.dead || !self.host.enabled() {
            return;
        }
        if speaker
            .cohere
            .as_ref()
            .is_some_and(|cohere| !cohere.is_current())
        {
            self.worker_failed(speaker, "the session changed");
            return;
        }
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            return;
        };
        if message.get("error").is_some_and(js_truthy)
            || json_string(&message, "type") == Some("error")
        {
            self.worker_failed(speaker, "reported an error");
            return;
        }
        let event_type = json_string(&message, "type")
            .or_else(|| json_string(&message, "event"))
            .unwrap_or("");
        if speaker.nemotron.is_some() && event_type == "ready" {
            if let Some(nemotron) = &mut speaker.nemotron {
                nemotron.ready = true;
            }
            self.clear_cohere_timer(speaker);
            return;
        }
        if speaker.cohere.is_some() && event_type == "ready" {
            if let Some(cohere) = &mut speaker.cohere {
                if cohere.ready_at.is_none() {
                    cohere.ready_at = Some(Instant::now());
                }
            }
            self.clear_cohere_timer(speaker);
            return;
        }
        if event_type == "transcription.candidate"
            || event_type == "transcription.candidate_revoked"
        {
            self.handle_candidate(speaker, &message, event_type);
            return;
        }
        let key = match json_string(&message, "item_id") {
            Some(item) if !item.is_empty() => cap_head(item, MAX_ITEM_ID),
            _ => "__legacy__".to_string(),
        };
        if speaker.nemotron.is_some() {
            let (ready, item, last_voice_ms) = {
                let state = speaker.nemotron.as_ref().unwrap();
                (state.ready, state.item.clone(), state.last_voice_ms)
            };
            if !ready || key == "__legacy__" {
                return;
            }
            if event_type == "speech_started" {
                self.revoke_native(speaker);
                speaker.nemotron.as_mut().unwrap().item = Some(key.clone());
            } else if event_type == "transcription.completed"
                && item.as_deref() == Some(key.as_str())
            {
                speaker.nemotron.as_mut().unwrap().item = None;
                let end = json_f64(&message, "audio_end_ms");
                let start = json_f64(&message, "audio_start_ms");
                let text = json_string(&message, "text").unwrap_or("");
                let valid = end.is_some_and(is_safe_integer)
                    && start.is_some_and(is_safe_integer)
                    && start.is_some_and(|value| value >= 0.0)
                    && end.is_some_and(|value| start.unwrap_or(0.0) < value)
                    && end.is_some_and(|value| value + 520.0 <= speaker.sent as f64 / BYTES_PER_MS)
                    && end.is_some_and(|value| last_voice_ms <= value + 40.0)
                    && !text.trim().is_empty()
                    && text.chars().count() <= ASR_MAX_TRANSCRIPT;
                if !valid {
                    self.revoke_native(speaker);
                    speaker.utterances.remove(&key);
                    return;
                }
                let end = end.unwrap_or(0.0);
                let start = start.unwrap_or(0.0);
                let candidate = speaker
                    .nemotron
                    .as_ref()
                    .unwrap()
                    .candidate
                    .clone();
                let matches = candidate.as_ref().is_some_and(|candidate| {
                    candidate.text == text
                        && candidate.key == candidate_key(Some(start), Some(end)).unwrap_or_default()
                });
                if matches {
                    speaker.nemotron.as_mut().unwrap().candidate = None;
                } else {
                    self.revoke_native(speaker);
                }
            } else {
                return;
            }
        }
        if !speaker.utterances.contains_key(&key) {
            speaker.utterances.insert(key.clone(), Utterance::default());
            speaker.utterance_order.push_back(key.clone());
        }
        // Bound incomplete or malformed worker events; never mix different IDs.
        while speaker.utterances.len() > MAX_UTTERANCES {
            if let Some(oldest) = speaker.utterance_order.pop_front() {
                speaker.utterances.remove(&oldest);
            } else {
                break;
            }
        }
        if event_type == "speech_started" || event_type.ends_with(".speech_started") {
            if let Some(utterance) = speaker.utterances.get_mut(&key) {
                utterance.text.clear();
                if let Some(start) = json_f64(&message, "audio_start_ms") {
                    if start.is_finite() {
                        utterance.start_ms = Some(start);
                    }
                }
            }
            self.host.on_speech_start(&speaker.user_id);
            return;
        }
        if event_type == "speech_stopped" || event_type.ends_with(".speech_stopped") {
            if let Some(end) = json_f64(&message, "audio_end_ms") {
                if end.is_finite() {
                    if let Some(utterance) = speaker.utterances.get_mut(&key) {
                        utterance.end_ms = Some(end);
                    }
                }
            }
            if speaker.cohere.is_some() {
                let first = {
                    let cohere = speaker.cohere.as_mut().unwrap();
                    cohere.pending.insert(key.clone());
                    cohere.pending.len() == 1
                };
                if first {
                    self.arm_cohere(speaker, 4_500);
                }
            }
        }
        let text = json_string(&message, "text")
            .or_else(|| json_string(&message, "transcript"))
            .or_else(|| json_string(&message, "delta"))
            .or_else(|| json_string(&message, "completed"))
            .unwrap_or("");
        if !text.is_empty() {
            let delta = event_type.contains("delta") || event_type.contains("partial");
            if let Some(utterance) = speaker.utterances.get_mut(&key) {
                utterance.text = if delta {
                    cap_tail(&format!("{}{}", utterance.text, text), ASR_MAX_TRANSCRIPT)
                } else {
                    cap_tail(text, ASR_MAX_TRANSCRIPT)
                };
            }
        }
        let final_event = message.get("final").and_then(Value::as_bool) == Some(true)
            || message.get("is_final").and_then(Value::as_bool) == Some(true)
            || json_string(&message, "completed").is_some()
            || event_type.contains("completed")
            || event_type.contains("final")
            || (!text.is_empty()
                && (event_type.contains("committed") || event_type.contains("stopped")));
        if final_event {
            let has_native_audio = speaker.cohere.is_some()
                || speaker.nemotron.is_some()
                || speaker.audio.is_some();
            if let Some(utterance) = speaker.utterances.get_mut(&key) {
                if has_native_audio {
                    if let Some(start) = json_f64(&message, "audio_start_ms") {
                        if start.is_finite() {
                            utterance.start_ms = Some(start);
                        }
                    }
                    if let Some(end) = json_f64(&message, "audio_end_ms") {
                        if end.is_finite() {
                            utterance.end_ms = Some(end);
                        }
                    }
                }
            }
            if speaker.cohere.is_some() {
                let end = json_f64(&message, "audio_end_ms");
                let empty = {
                    let cohere = speaker.cohere.as_mut().unwrap();
                    if let Some(end) = end {
                        cohere.committed = cohere
                            .committed
                            .max((end * BYTES_PER_MS).round().max(0.0) as usize);
                    }
                    cohere.pending.remove(&key);
                    cohere.pending.is_empty()
                };
                if empty {
                    self.clear_cohere_timer(speaker);
                }
            }
            self.flush(speaker, &key);
        }
    }

    fn handle_candidate(
        self: &Arc<Self>,
        speaker: &mut Speaker,
        message: &Value,
        event_type: &str,
    ) {
        let key = candidate_key(
            json_f64(message, "audio_start_ms"),
            json_f64(message, "audio_end_ms"),
        );
        if speaker.nemotron.is_some() {
            if event_type == "transcription.candidate_revoked" {
                let revoked = speaker
                    .nemotron
                    .as_ref()
                    .and_then(|state| state.candidate.as_ref())
                    .is_some_and(|candidate| Some(&candidate.key) == key.as_ref());
                if revoked {
                    self.revoke_native(speaker);
                }
                return;
            }
            let text = json_string(message, "text").unwrap_or("");
            let (item, ready, last_voice_ms) = {
                let state = speaker.nemotron.as_ref().unwrap();
                (state.item.clone(), state.ready, state.last_voice_ms)
            };
            let Some(key) = key else {
                return;
            };
            let item_matches = json_string(message, "item_id") == item.as_deref();
            if !item_matches
                || !ready
                || speaker.dropped > 0
                || text.trim().is_empty()
                || text.chars().count() > ASR_MAX_TRANSCRIPT
                || json_f64(message, "audio_end_ms")
                    .is_none_or(|end| end > speaker.sent as f64 / BYTES_PER_MS)
                || last_voice_ms
                    > json_f64(message, "audio_end_ms").unwrap_or(f64::NEG_INFINITY) + 40.0
            {
                return;
            }
            self.revoke_native(speaker);
            let end_ms = json_f64(message, "audio_end_ms").unwrap_or(0.0);
            if let Some(nemotron) = &mut speaker.nemotron {
                nemotron.candidate = Some(NativeCandidate {
                    key: key.clone(),
                    text: text.to_string(),
                    end_ms,
                });
            }
            self.report_candidate(speaker, Some(key), text);
            return;
        }
        if speaker.cohere.as_ref().is_some_and(|cohere| cohere.draft) {
            if let Some(key) = key {
                let text = if event_type == "transcription.candidate" {
                    cap_tail(json_string(message, "text").unwrap_or(""), ASR_MAX_TRANSCRIPT)
                } else {
                    String::new()
                };
                self.report_candidate(speaker, Some(key), &text);
            }
        }
    }

    fn report_candidate(&self, speaker: &Speaker, key: Option<String>, text: &str) {
        self.host.on_candidate(&CandidateEvent {
            user_id: speaker.user_id.clone(),
            name: speaker.name.clone(),
            stream_id: speaker.stream_id.clone(),
            key,
            text: text.to_string(),
        });
    }

    fn revoke_native(&self, speaker: &mut Speaker) {
        let Some(candidate) = speaker
            .nemotron
            .as_mut()
            .and_then(|state| state.candidate.take())
        else {
            return;
        };
        self.report_candidate(speaker, Some(candidate.key), "");
    }

    fn flush(&self, speaker: &mut Speaker, key: &str) {
        let Some(segment) = speaker.utterances.remove(key) else {
            return;
        };
        speaker.utterance_order.retain(|entry| entry != key);
        let said = cap_head(
            &segment
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            ASR_MAX_TRANSCRIPT,
        );
        let was_awaited = speaker
            .cohere
            .as_ref()
            .is_some_and(|cohere| cohere.awaited_item.as_deref() == Some(key));
        if said.is_empty() && !was_awaited {
            return;
        }
        let mut following_speech: Option<FollowingSpeech> = None;
        if speaker.cohere.is_some() {
            // The decoder can finish an older region after Silero reports the
            // next speech onset. Keep the two items in their original order.
            let end = segment.end_ms;
            for id in speaker.utterance_order.clone() {
                let Some(next) = speaker.utterances.get(&id) else {
                    continue;
                };
                let (Some(end), Some(start)) = (end, next.start_ms) else {
                    continue;
                };
                if !end.is_finite() || !start.is_finite() || start < end {
                    continue;
                }
                let gap = js_round_i64(start - end);
                if following_speech
                    .as_ref()
                    .is_none_or(|current| gap < current.gap_ms)
                {
                    following_speech = Some(FollowingSpeech { id, gap_ms: gap });
                }
            }
            if let Some(cohere) = &mut speaker.cohere {
                cohere.awaited_item =
                    following_speech.as_ref().map(|following| following.id.clone());
            }
        }
        speaker.seq += 1;
        let seq = speaker.seq;
        let finalized_at = now_epoch_ms();
        let times = match (segment.start_ms, segment.end_ms) {
            (Some(start), Some(end)) => speaker.timeline.interval(start, end),
            _ => None,
        };
        let asr_audio_duration_ms =
            match (segment.start_ms, segment.end_ms) {
                (Some(start), Some(end)) if start.is_finite() && end.is_finite() && end >= start => {
                    Some(end - start)
                }
                _ => None,
            };
        let end_mono = times.as_ref().and_then(|times| {
            if times.quality == "arrival_estimate" {
                speaker
                    .clock_anchor
                    .map(|anchor| anchor.monotonic_ms + (times.ended_at as f64 - anchor.wall_ms))
            } else {
                None
            }
        });
        let audio_end_to_transcript_ms = end_mono.and_then(|end_mono| {
            let elapsed = now_monotonic_ms() - end_mono;
            (elapsed.is_finite() && elapsed >= 0.0).then(|| js_round_i64(elapsed))
        });
        let audio_pcm = if speaker.audio.is_some()
            && !said.is_empty()
            && self.host.capture_turn_audio()
        {
            match (segment.start_ms, segment.end_ms) {
                (Some(start), Some(end)) => self.turn_audio(speaker, start, end),
                _ => None,
            }
        } else {
            None
        };
        let native_stream = speaker.nemotron.is_some();
        let cohere = speaker.cohere.as_ref();
        let asr_draft_key = if cohere.is_some_and(|cohere| cohere.draft) || native_stream {
            candidate_key(segment.start_ms, segment.end_ms)
        } else {
            None
        };
        let result = FinalSegment {
            user_id: speaker.user_id.clone(),
            name: speaker.name.clone(),
            text: said.clone(),
            at: times.as_ref().map(|times| times.started_at).unwrap_or(finalized_at),
            started_at: times.as_ref().map(|times| times.started_at),
            ended_at: times.as_ref().map(|times| times.ended_at),
            finalized_at,
            time_quality: times
                .as_ref()
                .map(|times| times.quality.clone())
                .unwrap_or_else(|| "finalized_only".to_string()),
            audio_end_to_transcript_ms,
            stream_id: speaker.stream_id.clone(),
            continuation_profile: speaker.continuation_profile,
            moderation_id: (key != "__legacy__")
                .then(|| format!("{}:{}", speaker.stream_id, key)),
            asr_item_id: cohere.map(|_| key.to_string()),
            asr_audio_duration_ms: cohere.and(asr_audio_duration_ms),
            following_speech: cohere.and(following_speech),
            asr_draft_key,
            native_stream,
            audio_pcm,
            seq,
            external_id: format!(
                "asr:{}:{}:{}",
                speaker.user_id, speaker.stream_id, seq
            ),
        };
        if self.host.on_final(&result).integration {
            return;
        }
        // The consent-aware ingest above owns voice evidence. Keep only
        // speaker presence in the legacy roster, once per stream.
        if said.is_empty() || speaker.person_noted {
            return;
        }
        let scope = self.host.scope_for(&speaker.user_id);
        self.host.note_person(&scope, &speaker.user_id, &speaker.name);
        speaker.person_noted = true;
    }

    fn worker_failed(self: &Arc<Self>, speaker: &mut Speaker, reason: &str) {
        if speaker.cohere.is_none() || speaker.dead || !self.host.enabled() {
            self.fail(speaker, reason);
            return;
        }
        let cohere = speaker.cohere.as_ref().unwrap();
        if cohere.draft {
            self.report_candidate(speaker, None, "");
        }
        let retained = if !cohere.is_current() {
            Vec::new()
        } else {
            cohere.audio.clone()
        };
        let committed = cohere.committed;
        speaker.cohere_deadline = None;
        if let Some(child) = speaker.child.clone() {
            self.track_retiring(speaker.worker_id, child.clone());
            child.kill();
        }
        speaker.child = None;
        speaker.cohere = None;
        speaker.reset_stream();
        speaker.ring.clear();
        speaker.buffered = 0;
        for slice in retained {
            let skip = committed.saturating_sub(slice.offset).min(slice.data.len());
            if skip >= slice.data.len() {
                continue;
            }
            let capture_start = slice
                .capture_start
                .map(|start| start + skip as f64 / BYTES_PER_MS);
            speaker.ring.push_back(RingChunk {
                data: slice.data[skip..].to_vec(),
                capture_start,
                elapsed_gap: slice.elapsed_gap,
            });
        }
        speaker.buffered = speaker.ring.iter().map(|chunk| chunk.data.len()).sum();
        self.host.log(&format!(
            "[ASR] Cohere Nano stopped ({reason}); continuing with Parakeet."
        ));
        self.start_speaker(speaker, None);
        self.pump(speaker);
    }

    fn fail(&self, speaker: &mut Speaker, reason: &str) {
        if speaker.dead {
            return;
        }
        self.revoke_native(speaker);
        if speaker.nemotron.is_some() {
            if let Some(child) = speaker.child.clone() {
                self.track_retiring(speaker.worker_id, child.clone());
            }
        }
        speaker.dead = true;
        speaker.cohere_deadline = None;
        self.stop_early_vad(speaker, false);
        if speaker.cohere.is_some() {
            if let Some(child) = speaker.child.clone() {
                self.track_retiring(speaker.worker_id, child.clone());
            }
            speaker.cohere = None;
        }
        if let Some(child) = speaker.child.clone() {
            child.kill();
        }
        if !speaker.logged {
            speaker.logged = true;
            self.host.log(&format!(
                "[ASR] Transcription for one speaker is off ({reason}); the call continues."
            ));
        }
    }

    fn fail_speaker(self: &Arc<Self>, user_id: &str, stream_id: &str, reason: &str) {
        let mut state = lock(&self.state);
        let Some(speaker) = state.speakers.get_mut(user_id) else {
            return;
        };
        if speaker.stream_id != stream_id {
            return;
        }
        self.fail(speaker, reason);
    }

    fn kill_speaker(&self, mut speaker: Speaker) {
        self.revoke_native(&mut speaker);
        if speaker.nemotron.is_some() {
            if let Some(child) = speaker.child.clone() {
                self.track_retiring(speaker.worker_id, child.clone());
            }
        }
        if speaker.cohere.as_ref().is_some_and(|cohere| cohere.draft) {
            self.report_candidate(&speaker, None, "");
        }
        speaker.cohere_deadline = None;
        speaker.dead = true;
        self.stop_early_vad(&mut speaker, false);
        if speaker.cohere.is_some() {
            if let Some(child) = speaker.child.clone() {
                self.track_retiring(speaker.worker_id, child.clone());
            }
            speaker.cohere = None;
        }
        if let Some(child) = speaker.child.clone() {
            child.kill();
        }
        speaker.child = None;
    }

    fn stop_early_vad(&self, speaker: &mut Speaker, failed: bool) {
        if let Some(vad) = speaker.early_vad.take() {
            vad.close();
        }
        if failed {
            speaker.continuation_profile = false;
        }
    }
}

/// Local streaming onset detector. Port of `StreamingVad`.
pub struct StreamingVad {
    child: Mutex<Option<Arc<dyn WorkerHandle>>>,
    worker_id: u64,
    bytes: AtomicUsize,
    last_audio_at: Mutex<Option<Instant>>,
    on_start: Arc<dyn Fn() + Send + Sync>,
    on_failed: Arc<dyn Fn() + Send + Sync>,
    closed: AtomicBool,
}

impl StreamingVad {
    pub fn start(
        runtime: Arc<dyn WorkerRuntime>,
        config: VadConfig,
        on_start: Arc<dyn Fn() + Send + Sync>,
        on_failed: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Arc<Self>> {
        let request = SpawnRequest {
            kind: SpawnKind::Vad,
            exe: config.python,
            args: vec!["-u".to_string(), config.script, config.library, config.model],
            env: safe_child_env(),
        };
        let child = runtime.spawn(request)?;
        let worker_id = WORKER_IDS.fetch_add(1, Ordering::Relaxed);
        let vad = Arc::new(Self {
            child: Mutex::new(Some(child.clone())),
            worker_id,
            bytes: AtomicUsize::new(0),
            last_audio_at: Mutex::new(None),
            on_start,
            on_failed,
            closed: AtomicBool::new(false),
        });
        if let Some(mut lines) = child.take_lines() {
            let weak = Arc::downgrade(&vad);
            tokio::spawn(async move {
                while let Some(line) = lines.recv().await {
                    if let Some(vad) = weak.upgrade() {
                        vad.handle_line(&line);
                    } else {
                        return;
                    }
                }
                if let Some(vad) = weak.upgrade() {
                    vad.offline();
                }
            });
        }
        Ok(vad)
    }

    fn handle_line(&self, line: &str) {
        let Ok(offset) = line.trim().parse::<i64>() else {
            return;
        };
        let recent = lock(&self.last_audio_at)
            .is_some_and(|last| last.elapsed() <= Duration::from_millis(250));
        let bytes = self.bytes.load(Ordering::SeqCst);
        if self.closed.load(Ordering::SeqCst) || !recent || offset <= 0 {
            return;
        }
        let offset = offset as usize;
        if offset <= bytes && bytes - offset <= VAD_MAX_BACKLOG {
            (self.on_start)();
        }
    }

    /// Feed one PCM frame. Returns false when the worker is no longer usable.
    pub fn push(&self, pcm: &[u8], from_speaker: bool) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        let child = lock(&self.child).clone();
        let Some(child) = child else {
            return false;
        };
        if child.backlog_bytes() > VAD_MAX_BACKLOG {
            self.offline();
            return false;
        }
        if from_speaker {
            *lock(&self.last_audio_at) = Some(Instant::now());
        }
        self.bytes.fetch_add(pcm.len(), Ordering::SeqCst);
        if !child.write(pcm) {
            self.offline();
            return false;
        }
        true
    }

    /// A short silence tail so the detector closes its current utterance.
    pub fn end_utterance(&self) -> bool {
        self.push(&vec![0u8; VAD_SILENCE_BYTES], false)
    }

    pub fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(child) = lock(&self.child).take() {
            child.kill();
        }
    }

    fn offline(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(child) = lock(&self.child).take() {
            child.kill();
        }
        (self.on_failed)();
    }

    pub(crate) fn worker_id(&self) -> u64 {
        self.worker_id
    }

    pub(crate) fn handle(&self) -> Option<Arc<dyn WorkerHandle>> {
        lock(&self.child).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    const WALL: i64 = 1_700_000_000_000;

    fn pcm(ms: usize) -> Vec<u8> {
        vec![1u8; ms * 48]
    }

    fn pcm_value(ms: usize, value: u8) -> Vec<u8> {
        vec![value; ms * 48]
    }

    #[derive(Default)]
    struct FakeState {
        writes: Mutex<Vec<Vec<u8>>>,
        backlog: AtomicUsize,
        killed: AtomicBool,
        exited: AtomicBool,
    }

    struct FakeWorker {
        state: Arc<FakeState>,
        line_rx: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
        line_tx: Mutex<Option<mpsc::UnboundedSender<String>>>,
        consume: bool,
        confirm_kill: bool,
    }

    impl FakeWorker {
        fn feed(&self, line: &str) {
            if let Some(sender) = lock(&self.line_tx).as_ref() {
                let _ = sender.send(line.to_string());
            }
        }

        fn disconnect(&self) {
            lock(&self.line_tx).take();
        }
    }

    impl WorkerHandle for FakeWorker {
        fn write(&self, data: &[u8]) -> bool {
            if self.state.killed.load(Ordering::SeqCst) {
                return false;
            }
            lock(&self.state.writes).push(data.to_vec());
            if !self.consume {
                self.state.backlog.fetch_add(data.len(), Ordering::SeqCst);
            }
            true
        }

        fn backlog_bytes(&self) -> usize {
            self.state.backlog.load(Ordering::SeqCst)
        }

        fn kill(&self) {
            self.state.killed.store(true, Ordering::SeqCst);
            if self.confirm_kill {
                self.state.exited.store(true, Ordering::SeqCst);
            }
        }

        fn exited(&self) -> bool {
            self.state.exited.load(Ordering::SeqCst)
        }

        fn take_lines(&self) -> Option<mpsc::UnboundedReceiver<String>> {
            lock(&self.line_rx).take()
        }
    }

    #[derive(Clone)]
    struct FakeChild {
        request: SpawnRequest,
        worker: Arc<FakeWorker>,
    }

    impl FakeChild {
        fn args(&self) -> &[String] {
            &self.request.args
        }

        fn exe(&self) -> &str {
            &self.request.exe
        }

        fn received(&self) -> usize {
            lock(&self.worker.state.writes)
                .iter()
                .map(Vec::len)
                .sum()
        }

        fn writes(&self) -> Vec<Vec<u8>> {
            lock(&self.worker.state.writes).clone()
        }

        fn killed(&self) -> bool {
            self.worker.state.killed.load(Ordering::SeqCst)
        }

        fn set_exited(&self, value: bool) {
            self.worker.state.exited.store(value, Ordering::SeqCst);
        }

        fn env(&self, key: &str) -> Option<String> {
            self.request
                .env
                .iter()
                .rev()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        }

        fn feed(&self, line: &str) {
            self.worker.feed(line);
        }

        fn disconnect(&self) {
            self.worker.disconnect();
        }
    }

    #[derive(Clone)]
    struct FakeRuntime {
        children: Arc<Mutex<Vec<FakeChild>>>,
        consume: bool,
        confirm_kill: bool,
    }

    impl FakeRuntime {
        fn new(consume: bool, confirm_kill: bool) -> Self {
            Self {
                children: Arc::new(Mutex::new(Vec::new())),
                consume,
                confirm_kill,
            }
        }

        fn len(&self) -> usize {
            lock(&self.children).len()
        }

        fn child(&self, index: usize) -> FakeChild {
            lock(&self.children)[index].clone()
        }
    }

    impl WorkerRuntime for FakeRuntime {
        fn spawn(&self, request: SpawnRequest) -> io::Result<Arc<dyn WorkerHandle>> {
            let state = Arc::new(FakeState::default());
            let (line_tx, line_rx) = mpsc::unbounded_channel();
            let worker = Arc::new(FakeWorker {
                state,
                line_rx: Mutex::new(Some(line_rx)),
                line_tx: Mutex::new(Some(line_tx)),
                consume: self.consume,
                confirm_kill: self.confirm_kill,
            });
            lock(&self.children).push(FakeChild {
                request,
                worker: worker.clone(),
            });
            Ok(worker)
        }
    }

    #[derive(Default)]
    struct Recorder {
        enabled: AtomicBool,
        capture: AtomicBool,
        finals: Mutex<Vec<FinalSegment>>,
        candidates: Mutex<Vec<CandidateEvent>>,
        starts: Mutex<Vec<String>>,
        notes: Mutex<Vec<(String, String, String)>>,
        logs: Mutex<Vec<String>>,
        cohere: Mutex<Option<CohereConfig>>,
        continuation: Mutex<Option<(String, VadConfig)>>,
        integration_prefix: Mutex<Option<String>>,
    }

    impl Recorder {
        fn enabled(&self, value: bool) {
            self.enabled.store(value, Ordering::SeqCst);
        }

        fn finals(&self) -> Vec<FinalSegment> {
            lock(&self.finals).clone()
        }

        fn candidates(&self) -> Vec<CandidateEvent> {
            lock(&self.candidates).clone()
        }

        fn starts(&self) -> Vec<String> {
            lock(&self.starts).clone()
        }

        fn notes(&self) -> Vec<(String, String, String)> {
            lock(&self.notes).clone()
        }

        fn logs(&self) -> Vec<String> {
            lock(&self.logs).clone()
        }

        fn set_cohere(&self, config: CohereConfig) {
            *lock(&self.cohere) = Some(config);
        }

        fn set_continuation(&self, user_id: &str, config: VadConfig) {
            *lock(&self.continuation) = Some((user_id.to_string(), config));
        }
    }

    impl AsrHost for Recorder {
        fn enabled(&self) -> bool {
            self.enabled.load(Ordering::SeqCst)
        }

        fn capture_turn_audio(&self) -> bool {
            self.capture.load(Ordering::SeqCst)
        }

        fn scope_for(&self, user_id: &str) -> String {
            format!("10:{user_id}")
        }

        fn cohere_for(&self, _user_id: &str) -> Option<CohereConfig> {
            lock(&self.cohere).clone()
        }

        fn continuation_vad_for(&self, user_id: &str) -> Option<VadConfig> {
            lock(&self.continuation)
                .as_ref()
                .filter(|(id, _)| id == user_id)
                .map(|(_, config)| config.clone())
        }

        fn on_final(&self, segment: &FinalSegment) -> FinalOutcome {
            lock(&self.finals).push(segment.clone());
            let integration = lock(&self.integration_prefix)
                .as_ref()
                .is_some_and(|prefix| segment.text.starts_with(prefix));
            FinalOutcome { integration }
        }

        fn on_candidate(&self, candidate: &CandidateEvent) {
            lock(&self.candidates).push(candidate.clone());
        }

        fn on_speech_start(&self, user_id: &str) {
            lock(&self.starts).push(user_id.to_string());
        }

        fn note_person(&self, scope: &str, user_id: &str, name: &str) {
            lock(&self.notes).push((
                scope.to_string(),
                user_id.to_string(),
                name.to_string(),
            ));
        }

        fn log(&self, message: &str) {
            lock(&self.logs).push(message.to_string());
        }
    }

    fn options() -> AsrHubOptions {
        AsrHubOptions {
            exe: Some("speech.exe".to_string()),
            idle_timeout_ms: 10_000,
            ..Default::default()
        }
    }

    fn hub_with(runtime: &FakeRuntime, options: AsrHubOptions) -> (AsrHub, Arc<Recorder>) {
        let host = Arc::new(Recorder::default());
        host.enabled(true);
        let hub = AsrHub::new(options, host.clone(), Arc::new(runtime.clone()));
        (hub, host)
    }

    fn snapshot(hub: &AsrHub, user_id: &str) -> SpeakerSnapshot {
        hub.speaker_snapshot(user_id).expect("speaker exists")
    }

    fn feed_line(hub: &AsrHub, user_id: &str, line: &str) {
        let speaker = snapshot(hub, user_id);
        hub.handle_worker_line(user_id, &speaker.stream_id, speaker.worker_id, line);
    }

    fn feed(hub: &AsrHub, user_id: &str, value: Value) {
        feed_line(hub, user_id, &value.to_string());
    }

    fn vad_config() -> VadConfig {
        VadConfig {
            python: "python.exe".to_string(),
            script: "streaming_vad.py".to_string(),
            library: "speech.dll".to_string(),
            model: "silero.gguf".to_string(),
        }
    }

    fn cohere_config() -> CohereConfig {
        CohereConfig {
            python: "python.exe".to_string(),
            args: vec!["-u".to_string(), "cohere_nano.py".to_string()],
            draft: false,
            is_current: None,
        }
    }

    async fn wait(ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    #[tokio::test]
    async fn tap_buffers_audio_and_sends_configured_chunks() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.chunk_ms = Some(1000);
        options.ring_ms = 5000;
        let (hub, _host) = hub_with(&runtime, options);
        hub.tap("20", &pcm(3500), "Alex");
        let child = runtime.child(0);
        assert_eq!(child.received(), 3000 * 48);
        let speaker = snapshot(&hub, "20");
        assert_eq!(speaker.buffered, 500 * 48);
        assert_eq!(speaker.dropped, 0);
        assert_eq!(&child.args()[..3], ["asr", "parakeet-tdt-0.6b-v3:q8_0", "-"]);
        assert!(child.args().contains(&"silero-vad".to_string()));
        let device = child.args().iter().position(|arg| arg == "--device").unwrap();
        assert_eq!(child.args()[device + 1], "cpu");
        hub.close();
    }

    #[tokio::test]
    async fn fast_endpoint_uses_smaller_chunks_with_speech_cpp_only() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.fast_endpoint = true;
        let (hub, _host) = hub_with(&runtime, options);
        hub.tap("20", &pcm(80), "Alex");
        let first = runtime.child(0);
        assert_eq!(
            &first.args()[first.args().len() - 4..],
            ["--min-silence-duration-ms", "350", "--speech-pad-ms", "90"]
        );
        assert_eq!(first.writes()[0].len(), 80 * 48);
        hub.detach("20");
        hub.set_backend(AsrBackend::TranscribeCpp);
        hub.tap("20", &pcm(80), "Alex");
        assert_eq!(runtime.child(1).args(), [hub.model()]);
        assert_eq!(runtime.child(1).writes().len(), 0);
        hub.close();
    }

    #[tokio::test]
    async fn ring_stays_bounded_and_drops_the_oldest_audio() {
        let runtime = FakeRuntime::new(false, true);
        let mut options = options();
        options.chunk_ms = Some(50);
        options.ring_ms = 100;
        let (hub, _host) = hub_with(&runtime, options);
        hub.tap("20", &pcm(15_000), "Alex");
        let speaker = snapshot(&hub, "20");
        assert!(speaker.buffered <= 100 * 48);
        assert!(speaker.dropped > 0);
        hub.close();
    }

    #[tokio::test]
    async fn partial_deltas_accumulate_until_the_final_transcript() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        hub.tap("20", &pcm(20), "Alex");
        feed(
            &hub,
            "20",
            json!({"type": "input_audio_buffer.speech_started"}),
        );
        feed(&hub, "20", json!({"type": "transcription", "delta": "Hello "}));
        feed(&hub, "20", json!({"type": "transcription", "delta": "Alex"}));
        assert_eq!(host.finals().len(), 0);
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "completed": "Hello Alex"}),
        );
        assert_eq!(
            host.finals()
                .iter()
                .map(|final_segment| final_segment.text.clone())
                .collect::<Vec<_>>(),
            ["Hello Alex"]
        );
        hub.close();
    }

    #[tokio::test]
    async fn transcripts_are_capped_at_the_documented_limit() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        hub.tap("20", &pcm(20), "Alex");
        let text = "x".repeat(ASR_MAX_TRANSCRIPT + 100);
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "text": text, "final": true}),
        );
        assert_eq!(host.finals()[0].text.chars().count(), ASR_MAX_TRANSCRIPT);
        hub.close();
    }

    #[tokio::test]
    async fn default_streaming_flushes_one_silence_tail_without_ending_stdin() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.flush_after_ms = 20;
        let (hub, _host) = hub_with(&runtime, options);
        let input = pcm(1200);
        hub.tap("20", &input, "Alex");
        wait(80).await;
        let child = runtime.child(0);
        let written: Vec<u8> = child.writes().into_iter().flatten().collect();
        assert_eq!(written.len(), (1200 + 800) * 48);
        assert_eq!(&written[..input.len()], &input[..]);
        assert!(written[input.len()..].iter().all(|byte| *byte == 0));
        wait(60).await;
        let again: Vec<u8> = child.writes().into_iter().flatten().collect();
        assert_eq!(again.len(), written.len());
        hub.close();
    }

    #[tokio::test]
    async fn redux_pads_a_short_utterance_to_one_complete_frame() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.flush_after_ms = 20;
        let (hub, _host) = hub_with(&runtime, options);
        hub.set_backend(AsrBackend::TranscribeCpp);
        hub.tap("20", &pcm(1200), "Alex");
        wait(80).await;
        let written: Vec<u8> = runtime.child(0).writes().into_iter().flatten().collect();
        assert_eq!(written.len(), 5000 * 48);
        assert!(written[1200 * 48..].iter().all(|byte| *byte == 0));
        hub.close();
    }

    #[tokio::test]
    async fn capture_timestamps_use_offsets_and_exclude_synthetic_silence() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.flush_after_ms = 20;
        let (hub, host) = hub_with(&runtime, options);
        hub.tap_with_capture(
            "20",
            &pcm(100),
            "Alex",
            Some(CaptureTimestamp {
                utc_ms: Some(WALL as f64),
                monotonic_ms: Some(1000.0),
            }),
        );
        wait(80).await;
        feed(
            &hub,
            "20",
            json!({"type": "input_audio_buffer.speech_started", "item_id": "a", "audio_start_ms": 0}),
        );
        feed(
            &hub,
            "20",
            json!({"type": "input_audio_buffer.speech_stopped", "item_id": "a", "audio_end_ms": 900}),
        );
        feed(
            &hub,
            "20",
            json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": "a", "transcript": "hello"}),
        );
        let finals = host.finals();
        assert_eq!(finals[0].started_at, Some(WALL - 100));
        assert_eq!(finals[0].ended_at, Some(WALL));
        assert_eq!(finals[0].at, WALL - 100);
        assert_eq!(finals[0].time_quality, "arrival_estimate");
        assert!(finals[0].finalized_at > WALL);
        hub.close();
    }

    #[tokio::test]
    async fn item_ids_keep_overlapping_utterances_separate() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        hub.tap_with_capture(
            "20",
            &pcm(160),
            "Alex",
            Some(CaptureTimestamp {
                utc_ms: Some(WALL as f64),
                monotonic_ms: Some(1000.0),
            }),
        );
        hub.tap_with_capture(
            "20",
            &pcm(160),
            "Alex",
            Some(CaptureTimestamp {
                utc_ms: Some((WALL + 160) as f64),
                monotonic_ms: Some(1160.0),
            }),
        );
        for event in [
            json!({"type": "input_audio_buffer.speech_started", "item_id": "a", "audio_start_ms": 0}),
            json!({"type": "input_audio_buffer.speech_stopped", "item_id": "a", "audio_end_ms": 160}),
            json!({"type": "input_audio_buffer.speech_started", "item_id": "b", "audio_start_ms": 160}),
            json!({"type": "input_audio_buffer.speech_stopped", "item_id": "b", "audio_end_ms": 320}),
            json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": "b", "transcript": "second"}),
            json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": "a", "transcript": "first"}),
        ] {
            feed(&hub, "20", event);
        }
        let finals = host.finals();
        assert_eq!(
            finals
                .iter()
                .map(|final_segment| (
                    final_segment.text.clone(),
                    final_segment.started_at
                ))
                .collect::<Vec<_>>(),
            [("second".to_string(), Some(WALL)), ("first".to_string(), Some(WALL - 160))]
        );
        assert_ne!(finals[0].external_id, finals[1].external_id);
        hub.close();
    }

    #[tokio::test]
    async fn workers_without_offsets_report_finalization_time_as_uncertain() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        hub.set_backend(AsrBackend::TranscribeCpp);
        hub.tap("20", &pcm(20), "");
        feed(
            &hub,
            "20",
            json!({"type": "transcript.completed", "text": "hello"}),
        );
        let final_segment = &host.finals()[0];
        assert_eq!(final_segment.time_quality, "finalized_only");
        assert_eq!(final_segment.started_at, None);
        assert_eq!(final_segment.at, final_segment.finalized_at);
        hub.close();
    }

    #[tokio::test]
    async fn a_wall_clock_jump_marks_the_estimate_uncertain() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        hub.tap_with_capture(
            "20",
            &pcm(160),
            "Alex",
            Some(CaptureTimestamp {
                utc_ms: Some(WALL as f64),
                monotonic_ms: Some(1000.0),
            }),
        );
        hub.tap_with_capture(
            "20",
            &pcm(160),
            "Alex",
            Some(CaptureTimestamp {
                utc_ms: Some((WALL - 5000) as f64),
                monotonic_ms: Some(1160.0),
            }),
        );
        for event in [
            json!({"type": "input_audio_buffer.speech_started", "item_id": "a", "audio_start_ms": 0}),
            json!({"type": "input_audio_buffer.speech_stopped", "item_id": "a", "audio_end_ms": 320}),
            json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": "a", "transcript": "hello"}),
        ] {
            feed(&hub, "20", event);
        }
        let final_segment = &host.finals()[0];
        assert_eq!(final_segment.started_at, Some(WALL - 160));
        assert_eq!(final_segment.ended_at, Some(WALL + 160));
        assert_eq!(final_segment.time_quality, "arrival_estimate_uncertain");
        hub.close();
    }

    #[tokio::test]
    async fn nothing_is_spawned_buffered_or_transcribed_while_disabled() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        host.enabled(false);
        hub.tap("20", &pcm(100), "Alex");
        assert_eq!(runtime.len(), 0);
        assert_eq!(hub.speaker_count(), 0);
        hub.close();
    }

    #[tokio::test]
    async fn pause_stops_all_workers_and_prevents_respawning_until_resume() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        hub.tap("20", &pcm(20), "Alex");
        hub.tap("21", &pcm(20), "Sam");
        let old = snapshot(&hub, "20");
        assert_eq!(
            hub.pause().await,
            PauseReport {
                stopped: 2,
                unconfirmed: 0
            }
        );
        assert!(runtime.child(0).killed());
        assert!(runtime.child(1).killed());
        hub.tap("20", &pcm(20), "Alex");
        assert_eq!(runtime.len(), 2);
        hub.handle_worker_line(
            "20",
            &old.stream_id,
            old.worker_id,
            &json!({"type": "transcription", "text": "late result", "final": true}).to_string(),
        );
        assert_eq!(host.finals().len(), 0);
        assert!(hub.resume());
        hub.tap("20", &pcm(20), "Alex");
        assert_eq!(runtime.len(), 3);
        hub.close();
    }

    #[tokio::test]
    async fn an_unconfirmed_worker_stays_tracked_and_blocks_respawning() {
        let runtime = FakeRuntime::new(true, false);
        let mut options = options();
        options.stop_timeout_ms = 10;
        let (hub, _host) = hub_with(&runtime, options);
        hub.tap("20", &pcm(20), "Alex");
        let child = runtime.child(0);
        assert_eq!(
            hub.pause().await,
            PauseReport {
                stopped: 0,
                unconfirmed: 1
            }
        );
        assert!(child.killed());
        assert_eq!(hub.retiring_count(), 1);
        assert!(!hub.resume());
        hub.tap("20", &pcm(20), "Alex");
        assert_eq!(runtime.len(), 1);
        child.set_exited(true);
        assert!(hub.resume());
        hub.tap("20", &pcm(20), "Alex");
        assert_eq!(runtime.len(), 2);
        hub.close();
    }

    #[tokio::test]
    async fn detach_kills_the_speaker_child_and_frees_the_slot() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, _host) = hub_with(&runtime, options());
        hub.tap("20", &pcm(20), "Alex");
        let child = runtime.child(0);
        hub.detach("20");
        assert!(child.killed());
        assert_eq!(hub.speaker_count(), 0);
        hub.close();
    }

    #[tokio::test]
    async fn an_asr_error_only_disables_that_speaker_and_is_logged_once() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        hub.tap("20", &pcm(20), "Alex");
        let old = snapshot(&hub, "20");
        hub.worker_closed("20", &old.stream_id, old.worker_id);
        assert_eq!(host.logs().len(), 1);
        assert!(host.logs()[0].contains("call continues"));
        hub.tap("20", &pcm(20), "Alex");
        assert_eq!(runtime.len(), 1);
        hub.close();
    }

    #[tokio::test]
    async fn reattaching_a_speaker_uses_a_new_segment_identity() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        hub.tap("20", &pcm(20), "");
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "text": "one", "final": true}),
        );
        hub.detach("20");
        hub.tap("20", &pcm(20), "");
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "text": "two", "final": true}),
        );
        let finals = host.finals();
        assert_eq!(finals.len(), 2);
        assert_ne!(finals[0].external_id, finals[1].external_id);
        assert!(finals
            .iter()
            .all(|final_segment| final_segment.external_id.starts_with("asr:20:")));
        hub.close();
    }

    #[tokio::test]
    async fn redux_uses_its_dedicated_worker_per_speaker() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.redux_exe = Some("redux.exe".to_string());
        let (hub, host) = hub_with(&runtime, options);
        hub.set_backend(AsrBackend::TranscribeCpp);
        hub.set_model("redux.gguf");
        hub.tap("20", &pcm(5000), "Alex");
        hub.tap("21", &pcm(5000), "Sam");
        assert_eq!(runtime.len(), 2);
        for index in 0..2 {
            let child = runtime.child(index);
            assert_eq!(child.exe(), "redux.exe");
            assert_eq!(child.args(), ["redux.gguf"]);
        }
        feed(
            &hub,
            "20",
            json!({"type": "transcript.completed", "text": "Hi Alex"}),
        );
        feed(
            &hub,
            "21",
            json!({"type": "transcript.completed", "text": "Hi Sam"}),
        );
        assert_eq!(
            host.finals()
                .iter()
                .map(|final_segment| (
                    final_segment.user_id.clone(),
                    final_segment.text.clone()
                ))
                .collect::<Vec<_>>(),
            [
                ("20".to_string(), "Hi Alex".to_string()),
                ("21".to_string(), "Hi Sam".to_string())
            ]
        );
        assert_eq!(
            hub.pause().await,
            PauseReport {
                stopped: 2,
                unconfirmed: 0
            }
        );
        hub.close();
    }

    #[tokio::test]
    async fn continuation_starts_one_local_onset_detector_and_stops_it() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.model = "D:/models/parakeet-tdt-0.6B-v3-Q8_0.gguf".to_string();
        let (hub, host) = hub_with(&runtime, options);
        host.set_continuation("20", vad_config());
        hub.tap("20", &pcm(80), "Alex");
        hub.tap("21", &pcm(80), "Sam");
        assert_eq!(runtime.len(), 3);
        let dialog = runtime.child(0);
        let onset = runtime.child(1);
        let standard = runtime.child(2);
        assert_eq!(
            &dialog.args()[dialog.args().len() - 6..],
            [
                "--min-silence-duration-ms",
                "350",
                "--speech-pad-ms",
                "300",
                "--threads",
                "2"
            ]
        );
        assert_eq!(
            onset.args(),
            ["-u", "streaming_vad.py", "speech.dll", "silero.gguf"]
        );
        assert!(!standard.args().contains(&"--speech-pad-ms".to_string()));
        assert_eq!(standard.writes().len(), 0);
        onset.feed("3840\n");
        wait(30).await;
        assert_eq!(host.starts(), ["20"]);
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "text": "First part", "final": true}),
        );
        onset.disconnect();
        wait(30).await;
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "text": "After fallback", "final": true}),
        );
        assert_eq!(
            host.finals()
                .iter()
                .map(|final_segment| final_segment.continuation_profile)
                .collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(
            hub.pause().await,
            PauseReport {
                stopped: 2,
                unconfirmed: 0
            }
        );
        hub.close();
    }

    #[tokio::test]
    async fn prepared_cohere_consumes_no_audio_until_claimed_and_stops_on_cancel() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.model = "D:/models/parakeet-tdt-0.6B-v3-Q8_0.gguf".to_string();
        let (hub, host) = hub_with(&runtime, options);
        host.set_cohere(cohere_config());
        let first_preparation = hub.prewarm_cohere("20").expect("prewarm");
        let first = runtime.child(0);
        assert_eq!(first.env("KIKU_COHERE_PRIME_DECODER").as_deref(), Some("1"));
        assert!(first.writes().is_empty());
        first_preparation.cancel();
        assert!(first.killed());
        assert_eq!(hub.speaker_count(), 0);

        let second_preparation = hub.prewarm_cohere("20").expect("prewarm");
        let second = runtime.child(1);
        feed(&hub, "20", json!({"type": "ready"}));
        assert!(snapshot(&hub, "20").cohere_ready);
        hub.tap("20", &pcm(20), "Alex");
        second_preparation.cancel();
        assert!(!second.killed());
        assert_eq!(second.writes(), [pcm(20)]);
        hub.detach("20");
        assert!(second.killed());
        hub.tap("20", &pcm(20), "Alex");
        assert_eq!(runtime.child(2).env("KIKU_COHERE_PRIME_DECODER").as_deref(), Some("0"));
        hub.close();
    }

    #[tokio::test]
    async fn cohere_adds_only_elapsed_frames_during_a_packet_gap() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.model = "D:/models/parakeet-tdt-0.6B-v3-Q8_0.gguf".to_string();
        let (hub, host) = hub_with(&runtime, options);
        host.set_cohere(cohere_config());
        let audio = pcm(20);
        let silence = vec![0u8; audio.len()];
        hub.tap_with_capture(
            "20",
            &audio,
            "Alex",
            Some(CaptureTimestamp {
                utc_ms: Some(WALL as f64),
                monotonic_ms: Some(1000.0),
            }),
        );
        let child = runtime.child(0);
        hub.fill_streaming_gap("20", 1100.0);
        let mut expected: Vec<Vec<u8>> = vec![audio.clone()];
        expected.extend(std::iter::repeat_n(silence.clone(), 5));
        assert_eq!(child.writes(), expected);
        hub.tap_with_capture(
            "20",
            &audio,
            "Alex",
            Some(CaptureTimestamp {
                utc_ms: Some((WALL + 240) as f64),
                monotonic_ms: Some(1240.0),
            }),
        );
        expected.extend(std::iter::repeat_n(silence.clone(), 6));
        expected.push(audio.clone());
        assert_eq!(child.writes(), expected);
        let interval = hub.timeline_interval("20", 0.0, 260.0).unwrap();
        assert_eq!(interval.started_at, WALL - 20);
        assert_eq!(interval.ended_at, WALL + 240);
        assert_eq!(interval.quality, "arrival_estimate");
        assert!(hub.timeline_interval("20", 20.0, 240.0).is_none());
        hub.fill_streaming_gap("20", 2200.0);
        let writes = child.writes();
        assert_eq!(writes.len(), 39);
        assert!(writes[13..].iter().all(|chunk| chunk == &silence));
        hub.fill_streaming_gap("20", 2800.0);
        assert_eq!(child.writes().len(), 39);
        hub.detach("20");
        hub.close();
    }

    fn draft_cohere_config() -> CohereConfig {
        CohereConfig {
            python: "python.exe".to_string(),
            args: vec!["-u".to_string(), "cohere_nano.py".to_string()],
            draft: true,
            is_current: None,
        }
    }

    #[tokio::test]
    async fn cohere_candidates_never_enter_the_finalized_transcript_path() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.model = "D:/models/parakeet-tdt-0.6B-v3-Q8_0.gguf".to_string();
        let (hub, host) = hub_with(&runtime, options);
        host.set_cohere(draft_cohere_config());
        hub.tap("20", &pcm(20), "Alex");
        let child = runtime.child(0);
        let region = json!({"item_id": "0", "audio_start_ms": 0, "audio_end_ms": 8000});
        feed(
            &hub,
            "20",
            json!({"type": "transcription.candidate", "item_id": "0", "audio_start_ms": 0, "audio_end_ms": 8001, "text": "Over the limit."}),
        );
        feed(
            &hub,
            "20",
            json!({"type": "transcription.candidate", "item_id": "0", "audio_start_ms": 0, "audio_end_ms": 8000, "text": "First words."}),
        );
        feed(
            &hub,
            "20",
            json!({"type": "transcription.candidate_revoked", "item_id": "0", "audio_start_ms": 0, "audio_end_ms": 8000}),
        );
        assert_eq!(child.env("KIKU_COHERE_DIALOG_DRAFT").as_deref(), Some("1"));
        assert!(host.finals().is_empty());
        let candidates = host.candidates();
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| (
                    candidate.key.clone().unwrap_or_default(),
                    candidate.text.clone()
                ))
                .collect::<Vec<_>>(),
            [
                ("0:8000".to_string(), "First words.".to_string()),
                ("0:8000".to_string(), String::new())
            ]
        );
        let mut final_event = region.clone();
        final_event["type"] = json!("transcription.final");
        final_event["text"] = json!("Confirmed words.");
        feed(&hub, "20", final_event);
        let finals = host.finals();
        assert_eq!(finals.len(), 1);
        assert_eq!(
            finals[0].asr_draft_key.as_deref(),
            candidates[0].key.as_deref()
        );
        assert_eq!(finals[0].asr_audio_duration_ms, Some(8000.0));
        assert_eq!(finals[0].stream_id, candidates[0].stream_id);
        assert_eq!(finals[0].text, "Confirmed words.");
        hub.close();
    }

    #[tokio::test]
    async fn cohere_reports_the_next_onset_when_an_older_transcript_arrives_late() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.model = "D:/models/parakeet-tdt-0.6B-v3-Q8_0.gguf".to_string();
        let (hub, host) = hub_with(&runtime, options);
        host.set_cohere(cohere_config());
        hub.tap("20", &pcm(1600), "Alex");
        for event in [
            json!({"type": "speech_started", "item_id": "a", "audio_start_ms": 0}),
            json!({"type": "speech_stopped", "item_id": "a", "audio_end_ms": 500}),
            json!({"type": "speech_started", "item_id": "b", "audio_start_ms": 860}),
            json!({"type": "transcription.final", "item_id": "a", "audio_start_ms": 0, "audio_end_ms": 500, "text": "What color is"}),
        ] {
            feed(&hub, "20", event);
        }
        let finals = host.finals();
        assert_eq!(finals.len(), 1);
        assert_eq!(finals[0].asr_item_id.as_deref(), Some("a"));
        assert_eq!(
            finals[0].following_speech,
            Some(FollowingSpeech {
                id: "b".to_string(),
                gap_ms: 360
            })
        );
        feed(
            &hub,
            "20",
            json!({"type": "transcription.final", "item_id": "b", "audio_start_ms": 860, "audio_end_ms": 1100, "text": ""}),
        );
        feed(
            &hub,
            "20",
            json!({"type": "transcription.final", "item_id": "c", "audio_start_ms": 1200, "audio_end_ms": 1500, "text": ""}),
        );
        let finals = host.finals();
        assert_eq!(finals.len(), 2);
        assert_eq!(finals[1].asr_item_id.as_deref(), Some("b"));
        assert_eq!(finals[1].text, "");
        assert_eq!(finals[1].seq, finals[0].seq + 1);
        hub.close();
    }

    #[tokio::test]
    async fn a_failed_cohere_worker_replays_only_uncommitted_audio() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.model = "D:/models/parakeet-tdt-0.6B-v3-Q8_0.gguf".to_string();
        let (hub, host) = hub_with(&runtime, options);
        host.set_cohere(cohere_config());
        hub.tap("20", &pcm_value(80, 1), "Alex");
        let nano = runtime.child(0);
        feed(&hub, "20", json!({"type": "ready"}));
        feed(
            &hub,
            "20",
            json!({"type": "transcription.final", "item_id": "first", "audio_start_ms": 0, "audio_end_ms": 80, "text": "First turn"}),
        );
        let old = snapshot(&hub, "20");
        hub.tap("20", &pcm_value(160, 2), "Alex");
        feed(
            &hub,
            "20",
            json!({"type": "error", "error": "decoder stopped"}),
        );
        let parakeet = runtime.child(1);
        assert_eq!(parakeet.exe(), "speech.exe");
        assert_eq!(parakeet.writes(), [pcm_value(160, 2)]);
        assert!(nano.killed());
        hub.handle_worker_line(
            "20",
            &old.stream_id,
            old.worker_id,
            &json!({"type": "transcription.final", "text": "Stale result"}).to_string(),
        );
        feed(
            &hub,
            "20",
            json!({"type": "transcription.final", "text": "Second turn"}),
        );
        let finals = host.finals();
        assert_eq!(
            finals
                .iter()
                .map(|final_segment| final_segment.text.clone())
                .collect::<Vec<_>>(),
            ["First turn", "Second turn"]
        );
        assert_ne!(finals[0].stream_id, finals[1].stream_id);
        assert!(!finals[1].continuation_profile);
        hub.close();
    }

    #[tokio::test]
    async fn a_session_change_discards_an_inflight_cohere_result() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.model = "D:/models/parakeet-tdt-0.6B-v3-Q8_0.gguf".to_string();
        let (hub, host) = hub_with(&runtime, options);
        let same_session = Arc::new(AtomicBool::new(true));
        let check = same_session.clone();
        let mut config = cohere_config();
        config.is_current = Some(Arc::new(move || check.load(Ordering::SeqCst)));
        host.set_cohere(config);
        hub.tap("20", &pcm(160), "Alex");
        same_session.store(false, Ordering::SeqCst);
        feed(
            &hub,
            "20",
            json!({"type": "transcription.final", "text": "Previous audience words"}),
        );
        assert_eq!(runtime.len(), 2);
        assert_eq!(runtime.child(1).exe(), "speech.exe");
        assert!(runtime.child(1).writes().is_empty());
        assert!(host.finals().is_empty());
        assert_eq!(
            hub.pause().await,
            PauseReport {
                stopped: 2,
                unconfirmed: 0
            }
        );
        hub.close();
    }

    #[tokio::test]
    async fn finalized_turns_retain_only_their_own_speaker_region() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.chunk_ms = Some(20);
        let (hub, host) = hub_with(&runtime, options);
        host.capture.store(true, Ordering::SeqCst);
        hub.tap("20", &pcm_value(20, 1), "");
        hub.tap("20", &pcm_value(20, 2), "");
        hub.tap("20", &pcm_value(20, 3), "");
        feed(
            &hub,
            "20",
            json!({"type": "transcription.final", "item_id": "turn", "audio_start_ms": 20, "audio_end_ms": 40, "text": "Hello Kiku"}),
        );
        let segment = &host.finals()[0];
        let audio = segment.audio_pcm.as_ref().expect("turn audio");
        assert_eq!(audio.len(), 960);
        assert!(audio.iter().all(|byte| *byte == 2));
        hub.close();
    }

    #[tokio::test]
    async fn a_turn_outside_the_retained_ring_yields_no_audio() {
        let runtime = FakeRuntime::new(true, true);
        let mut options = options();
        options.chunk_ms = Some(20);
        options.ring_ms = 40;
        let (hub, host) = hub_with(&runtime, options);
        host.capture.store(true, Ordering::SeqCst);
        for _ in 0..4 {
            hub.tap("20", &pcm(20), "");
        }
        feed(
            &hub,
            "20",
            json!({"type": "transcription.final", "text": "Too old", "audio_start_ms": 0, "audio_end_ms": 80}),
        );
        feed(
            &hub,
            "20",
            json!({"type": "transcription.final", "text": "Missing timestamps"}),
        );
        let finals = host.finals();
        assert_eq!(finals.len(), 2);
        assert!(finals.iter().all(|final_segment| final_segment.audio_pcm.is_none()));
        hub.close();
    }

    #[tokio::test]
    async fn only_non_integration_speech_registers_presence_and_never_copies_it() {
        let runtime = FakeRuntime::new(true, true);
        let (hub, host) = hub_with(&runtime, options());
        *lock(&host.integration_prefix) = Some("Kiku".to_string());
        hub.tap("20", &pcm(20), "Alex");
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "text": "Kiku insider privat example", "final": true}),
        );
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "text": "Regular speech", "final": true}),
        );
        feed(
            &hub,
            "20",
            json!({"type": "transcription", "text": "Regular speech", "final": true}),
        );
        assert_eq!(
            host.finals()
                .iter()
                .map(|final_segment| final_segment.text.clone())
                .collect::<Vec<_>>(),
            ["Kiku insider privat example", "Regular speech", "Regular speech"]
        );
        let notes = host.notes();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, "10:20");
        assert_eq!(notes[0].1, "20");
        assert_eq!(notes[0].2, "Alex");
        hub.close();
    }

    #[test]
    fn capture_mapping_marks_interior_gaps_and_dropped_input_as_uncertain() {
        let mut timeline = CaptureTimeline::new(2.0, 12_000);
        timeline.add(0.0, 200.0, Some(1000.0), false, false);
        timeline.add(200.0, 40.0, None, false, false);
        timeline.add(240.0, 200.0, Some(1200.0), true, false);
        timeline.add(440.0, 160.0, None, false, false);
        let interval = timeline.interval(0.0, 300.0).expect("interval");
        assert_eq!(interval.started_at, 1000);
        assert_eq!(interval.ended_at, 1300);
        assert_eq!(interval.quality, "arrival_estimate_uncertain");
    }

    #[test]
    fn expired_or_missing_offset_ranges_never_invent_times() {
        let mut timeline = CaptureTimeline::new(2.0, 2);
        timeline.add(0.0, 20.0, Some(1000.0), false, false);
        timeline.add(20.0, 20.0, None, false, false);
        timeline.add(40.0, 20.0, Some(1020.0), false, false);
        assert!(timeline.interval(0.0, 30.0).is_none());
        assert!(timeline.interval(10.0, 20.0).is_none());
        assert!(timeline.interval(f64::NAN, 30.0).is_none());
        assert!(timeline.interval(25.0, 20.0).is_none());
    }

    #[test]
    fn constants_match_the_javascript_side_channel() {
        assert_eq!(ASR_RATE, 24_000);
        assert_eq!(ASR_RING_MS, 30_000);
        assert_eq!(ASR_CHUNK_MS, 160);
        assert_eq!(ASR_FAST_CHUNK_MS, 80);
        assert_eq!(ASR_MAX_STDIN_BYTES, 512 * 1024);
        assert_eq!(ASR_MAX_TRANSCRIPT, 500);
        assert_eq!(NEMOTRON_BACKEND, "nemotron-stream");
        assert_eq!(NEMOTRON_ID, "asr-nemotron35-stream");
        assert_eq!(AsrBackend::from_str("nemotron-stream"), Some(AsrBackend::NemotronStream));
        assert_eq!(AsrBackend::SpeechCpp.as_str(), "speech.cpp");
    }
}
