//! TTS voice selection, local Python workers and hosted speech APIs.
//!
//! Port of `src/tts-voices.js`, `src/models/api-tts.js`,
//! `src/models/voxcpm2-tts.js`, `src/models/qwen-tts.js`,
//! `src/models/kokoro-tts.js`, `src/models/chatterbox-tts.js` and
//! `src/models/drama3-tts.js`.
//!
//! Local voices speak through the Python workers in `setup/` and return mono
//! signed 16-bit PCM at 24 kHz. Workers are started on demand, kept warm for
//! the next sentence and killed on barge-in or voice changes. Hosted voices
//! stream PCM from Fish Audio, ElevenLabs or OpenRouter through `reqwest`;
//! tests inject a [`SpeechHttp`] transport so no request leaves the process.
//!
//! Deliberate limits of this port, kept fail-closed:
//! - The experimental Kiku Lab CUDA preset, ZipVoice and MOSS TTS are not
//!   included. Their JS ids fall back to Amy when an old state file is read.
//! - Pinned downloads are checked for presence and, for the fixed VoxCPM2,
//!   Kokoro, Chatterbox and pinned Piper files, by byte size. Full SHA-256
//!   verification stays in the model manager.
//! - Local Fish runtimes check the configured weights directory and Fish
//!   Speech runtime layout instead of hashing every pinned file.
//! - Synthesis returns the complete sentence. Sentence chunking and streaming
//!   to Discord stay in the cascade/live modules.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};
use uuid::Uuid;

use crate::media::{self, ReferenceOptions};
use crate::model_catalog::{
    BATCH_SPEECH_SUFFIX, fish_default_voice, openrouter_unavailable_reason, router_model_id,
    sample_url, speech_price, voice_preview_allowed,
};

/// Every local provider returns mono signed 16-bit PCM at this rate.
pub const SAMPLE_RATE: u32 = 24_000;
/// Longest sentence accepted in one synthesis request. The cascade splits
/// replies before reaching TTS; this is the hard backstop.
pub const MAX_TEXT_CHARS: usize = 500;
/// Exact transcript limit for reference recordings.
pub const MAX_TRANSCRIPT_CHARS: usize = 1000;
/// Preset name limit for reference recordings and voice descriptions.
pub const MAX_PRESET_NAME_CHARS: usize = 80;
/// Reference recordings per model family.
pub const MAX_REFERENCES: usize = 50;
/// Saved voice descriptions.
pub const MAX_PROMPT_PRESETS: usize = 50;
/// Shared Kiku Lab replies are bounded to this many characters.
pub const MAX_SHARED_REPLY_CHARS: usize = 65_535;
/// Languages accepted by every hosted provider.
pub const API_VOICE_LANGUAGES: &[&str] = &["en", "de"];
/// Built-in VoxCPM2 voice design used when no preset is selected.
pub const VOXCPM2_DEFAULT_PROMPT: &str =
    "A warm, expressive adult female voice with clear diction and a relaxed conversational pace";
/// Reference recordings live in this subdirectory of the data directory.
pub const REFERENCES_DIR: &str = "tts-references";
/// Voice state file name inside the data directory.
pub const STATE_FILE: &str = "tts-voices.json";

pub const FISH_KEY_NAME: &str = "KIKU_FISH_API_KEY";
pub const ELEVENLABS_KEY_NAME: &str = "KIKU_ELEVENLABS_API_KEY";
pub const OPENROUTER_KEY_NAME: &str = "KIKU_OPENROUTER_API_KEY";

const AUDIBLE_RMS: f64 = 0.0015;
const PUBLIC_CATALOG_KEY: &str = "public-speech-catalog";
const MAX_CATALOG_NAME_CHARS: usize = 90;
const MAX_SPEECH_BYTES: usize = 24_000 * 2 * 120;
const MAX_HTTP_BODY_BYTES: usize = 8 * 1024 * 1024;
/// Largest existing provider sample accepted for a voice preview.
const MAX_PREVIEW_BYTES: usize = 6 * 1024 * 1024;
const WORKER_TAIL_CHARS: usize = 600;
const ERR_TIMEOUT: &str = "__kiku_speech_timeout__";
const ERR_CONNECTION: &str = "__kiku_speech_connection__";

/// User-facing error from this module. Messages never contain API keys,
/// prompt text or provider response bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TtsError(String);

impl TtsError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TtsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TtsError {}

impl From<std::io::Error> for TtsError {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<serde_json::Error> for TtsError {
    fn from(error: serde_json::Error) -> Self {
        Self(error.to_string())
    }
}

pub type TtsResult<T> = Result<T, TtsError>;

fn fail<T>(message: impl Into<String>) -> TtsResult<T> {
    Err(TtsError::new(message))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn clean(value: &str) -> &str {
    value.trim()
}

/// JavaScript `Math.round` semantics: halves round toward positive infinity.
fn js_round(value: f64) -> f64 {
    if value.is_finite() {
        (value + 0.5).floor()
    } else {
        value
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn absolute_path(value: &str) -> Option<PathBuf> {
    let path = Path::new(value);
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        None
    }
}

fn char_len(value: &str) -> usize {
    value.chars().count()
}

fn truncate_chars(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

/// Last non-empty line of a process stderr tail, bounded for an error message.
fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(clean)
        .find(|line| !line.is_empty())
        .map(|line| truncate_chars(line, 200))
        .unwrap_or_default()
}

/// Keep a stderr tail bounded the way the JS workers do (last 600 chars).
fn push_tail(tail: &mut String, chunk: &str) {
    tail.push_str(chunk);
    let length = tail.chars().count();
    if length > WORKER_TAIL_CHARS {
        let skip = length - WORKER_TAIL_CHARS;
        let kept: String = tail.chars().skip(skip).collect();
        *tail = kept;
    }
}

/// Trim a synthesis sentence and enforce [`MAX_TEXT_CHARS`].
pub fn bounded_text(text: &str) -> TtsResult<String> {
    let text = clean(text);
    if char_len(text) > MAX_TEXT_CHARS {
        return fail("Text is too long for speech synthesis. Split it into shorter sentences.");
    }
    Ok(text.to_string())
}

/// One sentence request options.
#[derive(Debug, Clone, Default)]
pub struct SynthesizeOptions {
    /// `auto` (default) or a language supported by the selected voice.
    pub language: Option<String>,
    /// First sentence of a reply: Piper trims extra leading silence.
    pub first_sentence: bool,
    /// Sentence split for clause streaming.
    pub clause_part: Option<ClausePart>,
    /// Cooperative barge-in token.
    pub cancel: Option<CancelToken>,
}

/// Where a clause sits inside a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClausePart {
    Opening,
    Continuation,
}

/// Cooperative cancellation with an awaitable notification.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    state: Arc<CancelState>,
}

#[derive(Debug, Default)]
struct CancelState {
    cancelled: AtomicBool,
    notify: tokio::sync::Notify,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::SeqCst);
        self.state.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::SeqCst)
    }

    /// Resolves once [`cancel`](Self::cancel) has been called.
    pub async fn cancelled(&self) {
        loop {
            if self.is_cancelled() {
                return;
            }
            let notified = self.state.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
            if self.is_cancelled() {
                return;
            }
        }
    }
}

async fn wait_cancel(cancel: Option<&CancelToken>) {
    match cancel {
        Some(token) => token.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}

/// Saved hosted-provider voice profile. Keys are never stored here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiVoice {
    pub model: String,
    pub voice: String,
}

/// A converted reference recording in the private data directory.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceReference {
    pub id: String,
    pub file: String,
    pub name: String,
    pub text: String,
    pub model: String,
}

/// A named, model-specific voice description.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptPreset {
    pub id: String,
    pub model: String,
    pub name: String,
    pub text: String,
}

/// Local Fish role preferences. Never a capability or permission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FishPreferences {
    pub conversation: bool,
    pub brain: bool,
    pub split: bool,
}

impl Default for FishPreferences {
    fn default() -> Self {
        Self {
            conversation: true,
            brain: false,
            split: false,
        }
    }
}

/// Persisted voice selection. Field names match `dataDir/tts-voices.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TtsState {
    pub model: String,
    /// Selected API voice or reference preset for `model`.
    pub voice_id: String,
    /// Preferred language for the next request; `auto` otherwise.
    pub language: String,
    pub api_voices: BTreeMap<String, ApiVoice>,
    pub active_reference: String,
    pub active_references: BTreeMap<String, String>,
    pub references: Vec<VoiceReference>,
    pub prompt_presets: Vec<PromptPreset>,
    pub active_prompts: BTreeMap<String, String>,
    pub vox_mode: String,
    pub fish: BTreeMap<String, FishPreferences>,
}

impl Default for TtsState {
    fn default() -> Self {
        Self {
            model: String::new(),
            voice_id: String::new(),
            language: "auto".to_string(),
            api_voices: BTreeMap::new(),
            active_reference: String::new(),
            active_references: BTreeMap::new(),
            references: Vec::new(),
            prompt_presets: Vec::new(),
            active_prompts: BTreeMap::new(),
            vox_mode: "design".to_string(),
            fish: BTreeMap::new(),
        }
    }
}

const MULTILINGUAL: &[&str] = &["de", "en", "es", "fr", "ja", "ko", "pt", "ru", "zh"];
const ENGLISH: &[&str] = &["en"];
const GERMAN: &[&str] = &["de"];
const ENGLISH_GERMAN: &[&str] = &["en", "de"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Piper,
    LegacyPiper,
    Kokoro,
    Chatterbox,
    Qwen,
    VoxCpm2,
}

pub struct ModelSpec {
    id: &'static str,
    label: &'static str,
    detail: &'static str,
    languages: &'static [&'static str],
    reference: bool,
    transcript_required: bool,
    prompt: bool,
    design: bool,
    download_id: &'static str,
    vram: u64,
    sid: u32,
    dir: &'static str,
    model_file: &'static str,
    backend: Backend,
    reference_min_seconds: u64,
}

const MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: "voxcpm2",
        label: "VoxCPM2",
        detail: "English and German · CUDA · Voice Design or reference audio",
        languages: MULTILINGUAL,
        reference: true,
        transcript_required: false,
        prompt: true,
        design: false,
        download_id: "tts-voxcpm2",
        vram: 6656,
        sid: 0,
        dir: "tts/VoxCPM2",
        model_file: "",
        backend: Backend::VoxCpm2,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "amy",
        label: "Amy",
        detail: "English (US) · Piper · female",
        languages: ENGLISH,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "",
        vram: 0,
        sid: 0,
        dir: "",
        model_file: "",
        backend: Backend::LegacyPiper,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "lessac",
        label: "Lessac",
        detail: "English (US) · Piper · female",
        languages: ENGLISH,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "",
        vram: 0,
        sid: 0,
        dir: "",
        model_file: "",
        backend: Backend::LegacyPiper,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "thorsten",
        label: "Thorsten",
        detail: "German · Piper · male",
        languages: GERMAN,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "",
        vram: 0,
        sid: 0,
        dir: "",
        model_file: "",
        backend: Backend::LegacyPiper,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "qwen-0.6b",
        label: "Qwen3-TTS 0.6B Base",
        detail: "Multilingual · reference audio and transcript · sentence-level",
        languages: MULTILINGUAL,
        reference: true,
        transcript_required: true,
        prompt: false,
        design: false,
        download_id: "tts-qwen-0.6b",
        vram: 3072,
        sid: 0,
        dir: "tts/Qwen3-TTS-12Hz-0.6B-Base",
        model_file: "",
        backend: Backend::Qwen,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "qwen-1.7b",
        label: "Qwen3-TTS 1.7B Base",
        detail: "Multilingual · reference audio and transcript · sentence-level",
        languages: MULTILINGUAL,
        reference: true,
        transcript_required: true,
        prompt: false,
        design: false,
        download_id: "tts-qwen-1.7b",
        vram: 5120,
        sid: 0,
        dir: "tts/Qwen3-TTS-12Hz-1.7B-Base",
        model_file: "",
        backend: Backend::Qwen,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "qwen-design",
        label: "Qwen3-TTS 1.7B VoiceDesign",
        detail: "Multilingual · voice description · sentence-level",
        languages: MULTILINGUAL,
        reference: false,
        transcript_required: false,
        prompt: true,
        design: true,
        download_id: "tts-qwen-design",
        vram: 5120,
        sid: 0,
        dir: "tts/Qwen3-TTS-12Hz-1.7B-VoiceDesign",
        model_file: "",
        backend: Backend::Qwen,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "piper-kristin",
        label: "Kristin (Piper)",
        detail: "English · Piper · female",
        languages: ENGLISH,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "tts-piper-kristin",
        vram: 0,
        sid: 0,
        dir: "tts/piper-kristin",
        model_file: "en_US-kristin-medium.onnx",
        backend: Backend::Piper,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "piper-lj",
        label: "LJ Speech (Piper)",
        detail: "English · Piper · female",
        languages: ENGLISH,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "tts-piper-lj",
        vram: 0,
        sid: 0,
        dir: "tts/piper-lj",
        model_file: "en_US-ljspeech-medium.onnx",
        backend: Backend::Piper,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "piper-southern",
        label: "Southern English (Piper)",
        detail: "English · Piper · female",
        languages: ENGLISH,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "tts-piper-southern",
        vram: 0,
        sid: 0,
        dir: "tts/piper-southern",
        model_file: "en_GB-southern_english_female-low.onnx",
        backend: Backend::Piper,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "kokoro-heart",
        label: "Kokoro 82M · Heart",
        detail: "English (US) · Kokoro · female preset",
        languages: ENGLISH,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "tts-kokoro-heart",
        vram: 0,
        sid: 3,
        dir: "tts/kokoro-int8",
        model_file: "",
        backend: Backend::Kokoro,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "kokoro-bella",
        label: "Kokoro 82M · Bella",
        detail: "English (US) · Kokoro · female preset",
        languages: ENGLISH,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "tts-kokoro-bella",
        vram: 0,
        sid: 2,
        dir: "tts/kokoro-int8",
        model_file: "",
        backend: Backend::Kokoro,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "kokoro-nova",
        label: "Kokoro 82M · Nova",
        detail: "English (US) · Kokoro · female preset",
        languages: ENGLISH,
        reference: false,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "tts-kokoro-nova",
        vram: 0,
        sid: 7,
        dir: "tts/kokoro-int8",
        model_file: "",
        backend: Backend::Kokoro,
        reference_min_seconds: 1,
    },
    ModelSpec {
        id: "chatterbox-turbo",
        label: "Chatterbox Turbo 350M",
        detail: "English · female reference recording over 5 seconds",
        languages: ENGLISH,
        reference: true,
        transcript_required: false,
        prompt: false,
        design: false,
        download_id: "tts-chatterbox-turbo",
        vram: 4096,
        sid: 0,
        dir: "tts/chatterbox-turbo",
        model_file: "",
        backend: Backend::Chatterbox,
        reference_min_seconds: 5,
    },
];

const VIEW_ORDER: &[&str] = &[
    "voxcpm2",
    "drama-3",
    "s2-pro",
    "amy",
    "lessac",
    "thorsten",
    "qwen-0.6b",
    "qwen-1.7b",
    "qwen-design",
    "piper-kristin",
    "piper-lj",
    "piper-southern",
    "kokoro-heart",
    "kokoro-bella",
    "kokoro-nova",
    "chatterbox-turbo",
];

/// Pinned Piper files and their byte sizes, from `models/piper-voices.js`.
const PIPER_FILES: &[(&str, u64, u64)] = &[
    ("piper-kristin", 63_531_379, 4_968),
    ("piper-lj", 63_531_379, 4_972),
    ("piper-southern", 63_104_526, 4_189),
];

const VOX_FILES: &[(&str, u64)] = &[
    ("config.json", 4_336),
    ("special_tokens_map.json", 1_632),
    ("tokenizer.json", 3_676_772),
    ("tokenizer_config.json", 5_059),
    ("audiovae.pth", 376_951_122),
    ("model.safetensors", 4_580_080_592),
];

const KOKORO_FILES: &[(&str, u64)] = &[
    ("model.int8.onnx", 114_202_993),
    ("voices.bin", 28_200_960),
    ("tokens.txt", 687),
    ("lexicon-us-en.txt", 5_956_885),
];

const CHATTERBOX_FILES: &[(&str, u64)] = &[
    ("ve.safetensors", 5_695_784),
    ("t3_turbo_v1.safetensors", 1_915_480_052),
    ("s3gen_meanflow.safetensors", 1_064_875_036),
    ("added_tokens.json", 418),
    ("merges.txt", 456_318),
    ("special_tokens_map.json", 470),
    ("tokenizer_config.json", 3_878),
    ("vocab.json", 999_186),
];

fn model_spec(id: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|spec| spec.id == id)
}

fn known_local_model(id: &str) -> bool {
    model_spec(id).is_some() || id == "drama-3" || id == "s2-pro"
}

/// Whether `id` names a hosted speech provider.
pub fn is_api_voice(id: &str) -> bool {
    SpeechProvider::from_id(id).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechProvider {
    Fish,
    ElevenLabs,
    OpenRouter,
}

impl SpeechProvider {
    pub const ALL: &'static [SpeechProvider] = &[
        SpeechProvider::Fish,
        SpeechProvider::ElevenLabs,
        SpeechProvider::OpenRouter,
    ];

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "api-fish" => Some(Self::Fish),
            "api-elevenlabs" => Some(Self::ElevenLabs),
            "api-openrouter" => Some(Self::OpenRouter),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Fish => "api-fish",
            Self::ElevenLabs => "api-elevenlabs",
            Self::OpenRouter => "api-openrouter",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fish => "Fish Audio",
            Self::ElevenLabs => "ElevenLabs",
            Self::OpenRouter => "OpenRouter",
        }
    }

    pub fn key_name(self) -> &'static str {
        match self {
            Self::Fish => FISH_KEY_NAME,
            Self::ElevenLabs => ELEVENLABS_KEY_NAME,
            Self::OpenRouter => OPENROUTER_KEY_NAME,
        }
    }

    pub fn builtin_models(self) -> &'static [&'static str] {
        match self {
            Self::Fish => &["s2-pro", "drama-3", "s2.1-pro", "s3-pro", "s3-pro-free"],
            Self::ElevenLabs => &[
                "eleven_flash_v2_5",
                "eleven_multilingual_v2",
                "eleven_turbo_v2_5",
            ],
            Self::OpenRouter => &["google/gemini-2.5-flash-tts"],
        }
    }
}

struct FishModelSpec {
    id: &'static str,
    kiku_id: &'static str,
    label: &'static str,
    detail: &'static str,
    dir: &'static str,
    revision: &'static str,
    config_file: &'static str,
    name: &'static str,
    s2: bool,
}

const DRAMA3_SPEC: FishModelSpec = FishModelSpec {
    id: "drama-3",
    kiku_id: "kiku-echo-studio",
    label: "Kiku Echo Studio · Drama 3",
    detail: "CUDA · 40 layers · FP8 + BF16",
    dir: "tts/drama-3",
    revision: "78e5ab79e49aa9a25abe8799eff2c4d73a1c3216",
    config_file: "drama3-local.json",
    name: "Drama 3",
    s2: false,
};

const S2PRO_SPEC: FishModelSpec = FishModelSpec {
    id: "s2-pro",
    kiku_id: "kiku-wave-pro",
    label: "Kiku Wave Pro · S2-Pro",
    detail: "CUDA · 36 + 4 layers · FP16 + BF16 DAC",
    dir: "tts/s2-pro",
    revision: "1de9996b6be38b745688de084d87a5633f714e4e",
    config_file: "s2pro-local.json",
    name: "S2-Pro",
    s2: true,
};

#[derive(Default, Deserialize)]
struct FishProfile {
    #[serde(default)]
    weights: Option<String>,
    #[serde(default)]
    codec: Option<String>,
    #[serde(default)]
    python: Option<String>,
    #[serde(default)]
    paths: Option<Vec<String>>,
    #[serde(default)]
    revision: Option<String>,
    #[serde(default)]
    stripes: Option<Vec<String>>,
}

/// Local Fish Speech runtime discovered from the profile in the data directory.
#[derive(Clone, Debug)]
pub struct LocalFishRuntime {
    pub name: String,
    pub voice_id: String,
    pub kiku_id: String,
    pub label: String,
    pub detail: String,
    pub root: PathBuf,
    pub script: PathBuf,
    pub weights: PathBuf,
    pub codec: Option<PathBuf>,
    pub python: String,
    pub paths: Vec<PathBuf>,
    pub stripe_count: usize,
    pub external: bool,
    pub revision_ok: bool,
    pub s2: bool,
    stripes: Vec<PathBuf>,
}

fn fish_runtime(root: &Path, data_dir: &Path, spec: &FishModelSpec) -> LocalFishRuntime {
    let profile: FishProfile = std::fs::read_to_string(data_dir.join(spec.config_file))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let defaults = root.join("models").join(spec.dir);
    let external_weights = profile.weights.as_deref().and_then(absolute_path);
    let weights = external_weights.clone().unwrap_or_else(|| defaults.clone());
    let codec = if spec.s2 && external_weights.is_some() {
        profile.codec.as_deref().and_then(absolute_path)
    } else {
        None
    };
    let python = profile.python.clone().unwrap_or_default();
    let paths = profile
        .paths
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let revision_ok = profile.revision.as_deref() == Some(spec.revision);
    let stripes = if !spec.s2 && revision_ok {
        let configured = profile.stripes.clone().unwrap_or_default();
        if (1..=2).contains(&configured.len())
            && configured
                .iter()
                .all(|stripe| Path::new(stripe).is_absolute() && stripe.ends_with(".stripe"))
        {
            configured.into_iter().map(PathBuf::from).collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    LocalFishRuntime {
        name: spec.name.to_string(),
        voice_id: spec.id.to_string(),
        kiku_id: spec.kiku_id.to_string(),
        label: spec.label.to_string(),
        detail: spec.detail.to_string(),
        root: root.to_path_buf(),
        script: root.join("setup").join(if spec.s2 {
            "s2pro_worker.py"
        } else {
            "drama3_worker.py"
        }),
        weights,
        codec,
        python,
        paths,
        stripe_count: stripes.len(),
        external: external_weights.is_some(),
        revision_ok,
        s2: spec.s2,
        stripes,
    }
}

impl LocalFishRuntime {
    pub fn installed(&self) -> bool {
        if !self.weights.join("config.json").is_file() {
            return false;
        }
        let codec = self
            .codec
            .clone()
            .unwrap_or_else(|| self.weights.join("codec.pth"));
        if !codec.is_file() {
            return false;
        }
        if self.s2 {
            let index = self.weights.join("model.safetensors.index.json");
            index.is_file() && model_file_count(&self.weights) >= 2
        } else {
            model_file_count(&self.weights) >= 1
        }
    }

    pub fn runtime_ready(&self) -> bool {
        let python = Path::new(&self.python);
        self.revision_ok
            && python.is_absolute()
            && python.is_file()
            && self.script.is_file()
            && !self.paths.is_empty()
            && self.paths.iter().all(|path| path.exists())
            && (!self.s2
                || (self.root.join("setup").join("drama3_worker.py").is_file()
                    && self.paths.iter().any(|path| {
                        path.join("fish_speech")
                            .join("models")
                            .join("text2semantic")
                            .join("llama.py")
                            .is_file()
                    })))
            && self.paths.iter().any(|path| {
                path.join("fish_speech")
                    .join("models")
                    .join("text2semantic")
                    .join("fish_omni")
                    .join("generate.py")
                    .is_file()
            })
    }

    pub fn issue(&self) -> String {
        if !self.installed() {
            return if self.external {
                format!(
                    "Check the external {} files or reconfigure the weights directory. See VOICE-MODELS.md.",
                    self.name
                )
            } else {
                format!("Download the local {} files in Models.", self.name)
            };
        }
        if self.runtime_ready() {
            String::new()
        } else {
            "Configure the Fish Speech CUDA runtime with setup/configure-drama3.mjs. See VOICE-MODELS.md."
                .to_string()
        }
    }

    /// Configured `.stripe` files whose byte size matches the pinned split.
    pub fn ready_stripes(&self) -> Vec<PathBuf> {
        if self.stripes.is_empty() {
            return Vec::new();
        }
        let bytes = (2 * 1024 * 1024 / self.stripes.len() as u64 + 32) * 40 * 256;
        if self.stripes.iter().all(|path| {
            std::fs::metadata(path)
                .map(|meta| meta.is_file() && meta.len() == bytes)
                .unwrap_or(false)
        }) {
            self.stripes.clone()
        } else {
            Vec::new()
        }
    }

    pub fn view(&self) -> Map<String, Value> {
        let (storage, extra) = if self.s2 {
            (
                11_008_083_526u64,
                json!({ "offloadedLayers": 15, "ramWeightsMiB": 2888 }),
            )
        } else {
            (
                41_495_467_385u64,
                json!({
                    "ssdOffload": true,
                    "cacheLimitMiB": 4608,
                    "readEstimateGiB": [17, 44],
                    "sampleDurationSec": [1, 3.5]
                }),
            )
        };
        let mut resources = Map::new();
        resources.insert(
            "freeVramMiB".into(),
            json!(if self.s2 { 8192u64 } else { 9216u64 }),
        );
        resources.insert("freeRamMiB".into(), json!(10_240u64));
        resources.insert("storageBytes".into(), json!(storage));
        if let Value::Object(extra) = extra {
            for (key, value) in extra {
                resources.insert(key, value);
            }
        }
        let mut row = Map::new();
        row.insert("id".into(), json!(self.voice_id));
        row.insert("kikuId".into(), json!(self.kiku_id));
        row.insert("label".into(), json!(self.label));
        row.insert("detail".into(), json!(self.detail));
        row.insert("languages".into(), json!(ENGLISH_GERMAN));
        row.insert("resources".into(), Value::Object(resources));
        row.insert("reference".into(), json!(false));
        row.insert("prompt".into(), json!(false));
        row.insert(
            "downloadId".into(),
            json!(if self.s2 { "tts-s2-pro" } else { "tts-drama-3" }),
        );
        row.insert("external".into(), json!(self.external));
        row.insert("installed".into(), json!(self.installed()));
        row.insert("runtimeReady".into(), json!(self.runtime_ready()));
        row
    }
}

fn model_file_count(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    name.starts_with("model-") && name.ends_with(".safetensors")
                })
                .count()
        })
        .unwrap_or(0)
}

/// Configuration for [`TtsVoices`]. API keys are keyed by environment name;
/// they are never serialized or exposed by [`TtsVoices::view`].
#[derive(Clone)]
pub struct TtsConfig {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub python: String,
    pub qwen_python: String,
    pub vox_python: String,
    pub chatter_python: String,
    pub piper_python: String,
    pub ffmpeg: String,
    pub ffprobe: String,
    pub piper_exe: String,
    pub api_keys: BTreeMap<String, String>,
}

impl TtsConfig {
    pub fn new(root: impl Into<PathBuf>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            data_dir: data_dir.into(),
            python: String::new(),
            qwen_python: String::new(),
            vox_python: String::new(),
            chatter_python: String::new(),
            piper_python: String::new(),
            ffmpeg: "ffmpeg".to_string(),
            ffprobe: "ffprobe".to_string(),
            piper_exe: String::new(),
            api_keys: BTreeMap::new(),
        }
    }

    pub fn with_api_keys(mut self, keys: BTreeMap<String, String>) -> Self {
        self.api_keys = keys;
        self
    }

    pub fn with_piper(mut self, exe: impl Into<String>, python: impl Into<String>) -> Self {
        self.piper_exe = exe.into();
        self.piper_python = python.into();
        self
    }
}

/// Voice selection, provider state and the worker lifecycle.
pub struct TtsVoices {
    config: TtsConfig,
    /// Persisted selection. Reads are cheap; mutators keep the file in sync.
    pub state: TtsState,
    drama: LocalFishRuntime,
    s2pro: LocalFishRuntime,
    api: SpeechApis,
    worker: Option<Worker>,
    worker_busy: bool,
    stop_after_sentence: bool,
    vox_ready_key: Option<String>,
    spawner: Arc<dyn WorkerSpawner>,
    http: Arc<dyn SpeechHttp>,
    decoder: Option<Arc<dyn AudioDecoder>>,
}

impl TtsVoices {
    pub fn new(config: TtsConfig) -> Self {
        let mut config = config;
        if clean(&config.vox_python).is_empty() {
            let bin = if cfg!(windows) { "Scripts" } else { "bin" };
            let python = if cfg!(windows) { "python.exe" } else { "python" };
            config.vox_python = config
                .root
                .join(".venv-voxcpm2")
                .join(bin)
                .join(python)
                .to_string_lossy()
                .into_owned();
        }
        let state_file = config.data_dir.join(STATE_FILE);
        let existed = state_file.is_file();
        let state = std::fs::read_to_string(&state_file)
            .ok()
            .and_then(|text| serde_json::from_str::<TtsState>(&text).ok())
            .unwrap_or_default();
        let drama = fish_runtime(&config.root, &config.data_dir, &DRAMA3_SPEC);
        let s2pro = fish_runtime(&config.root, &config.data_dir, &S2PRO_SPEC);
        let api = SpeechApis::new(&config.api_keys);
        let mut voices = Self {
            config,
            state,
            drama,
            s2pro,
            api,
            worker: None,
            worker_busy: false,
            stop_after_sentence: false,
            vox_ready_key: None,
            spawner: Arc::new(ProcessSpawner),
            http: Arc::new(ReqwestHttp::default()),
            decoder: None,
        };
        voices.normalize_state(existed);
        voices
    }

    pub fn config(&self) -> &TtsConfig {
        &self.config
    }

    /// Replace the worker factory. Tests use a synthetic process so no Python
    /// is started.
    pub fn set_spawner(&mut self, spawner: Arc<dyn WorkerSpawner>) {
        self.spawner = spawner;
    }

    /// Replace the HTTP transport used by hosted providers and catalogs.
    pub fn set_http(&mut self, http: Arc<dyn SpeechHttp>) {
        self.http = http;
    }

    /// Optional decoder for provider audio that is not raw 24 kHz PCM.
    pub fn set_decoder(&mut self, decoder: Arc<dyn AudioDecoder>) {
        self.decoder = Some(decoder);
    }

    pub fn state_file(&self) -> PathBuf {
        self.config.data_dir.join(STATE_FILE)
    }

    pub fn references_dir(&self) -> PathBuf {
        self.config.data_dir.join(REFERENCES_DIR)
    }

    fn normalize_state(&mut self, existed: bool) {
        if self.state.model.is_empty() && !existed && self.available("voxcpm2") {
            self.state.model = "voxcpm2".to_string();
        }
        if !is_api_voice(&self.state.model) && !known_local_model(&self.state.model) {
            self.state.model = "amy".to_string();
        }
        if self.state.language.is_empty() {
            self.state.language = "auto".to_string();
        }
        if self.state.vox_mode.is_empty() {
            self.state.vox_mode = "design".to_string();
        }
        if !self.state.active_reference.is_empty() {
            let model = self.state.model.clone();
            let active = self.state.active_reference.clone();
            self.state.active_references.entry(model).or_insert(active);
        }
        if self.state.voice_id.is_empty() {
            if let Some(profile) = self.state.api_voices.get(&self.state.model) {
                self.state.voice_id = profile.voice.clone();
            } else {
                let selected = self
                    .reference(&self.state.model)
                    .map(|reference| reference.id.clone());
                if let Some(id) = selected {
                    self.state.voice_id = id;
                }
            }
        }
    }

    pub fn save(&self) -> TtsResult<()> {
        std::fs::create_dir_all(&self.config.data_dir)
            .map_err(|error| TtsError::new(format!("Could not save voice settings: {error}")))?;
        let text = serde_json::to_string_pretty(&self.state)?;
        std::fs::write(self.state_file(), text)
            .map_err(|error| TtsError::new(format!("Could not save voice settings: {error}")))
    }

    pub fn reload_fish(&mut self) {
        self.drama = fish_runtime(&self.config.root, &self.config.data_dir, &DRAMA3_SPEC);
        self.s2pro = fish_runtime(&self.config.root, &self.config.data_dir, &S2PRO_SPEC);
    }

    pub fn local_fish(&self, id: &str) -> Option<&LocalFishRuntime> {
        match id {
            "drama-3" => Some(&self.drama),
            "s2-pro" => Some(&self.s2pro),
            _ => None,
        }
    }

    pub fn uses_api(&self) -> bool {
        is_api_voice(&self.state.model)
    }

    pub fn worker_busy(&self) -> bool {
        self.worker_busy
    }

    pub fn worker_device(&self) -> Option<&str> {
        self.worker
            .as_ref()
            .and_then(|worker| worker.device.as_deref())
    }

    pub fn has_worker(&self) -> bool {
        self.worker.is_some()
    }

    pub fn speech_error(&self) -> Option<&SpeechAlert> {
        self.api.error.as_ref()
    }

    pub fn model_path(&self, id: &str) -> PathBuf {
        if let Some(spec) = model_spec(id) {
            if spec.backend == Backend::Piper {
                return self
                    .config
                    .root
                    .join("models")
                    .join(spec.dir)
                    .join(spec.model_file);
            }
        }
        match id {
            "thorsten" => self
                .config
                .root
                .join("Brain_Cascade_Starter")
                .join("models")
                .join("tts")
                .join("de_DE-thorsten-medium.onnx"),
            "amy" => self.config.root.join("models").join("tts").join("amy.onnx"),
            _ => self
                .config
                .root
                .join("Brain_Cascade_Starter")
                .join("models")
                .join("tts")
                .join("en_US-lessac-medium.onnx"),
        }
    }

    pub fn qwen_spec(&self, id: &str) -> Option<&'static ModelSpec> {
        model_spec(id).filter(|spec| spec.backend == Backend::Qwen)
    }

    pub fn kokoro_spec(&self, id: &str) -> Option<&'static ModelSpec> {
        model_spec(id).filter(|spec| spec.backend == Backend::Kokoro)
    }

    pub fn chatter_spec(&self, id: &str) -> Option<&'static ModelSpec> {
        model_spec(id).filter(|spec| spec.backend == Backend::Chatterbox)
    }

    pub fn is_piper(&self, id: &str) -> bool {
        model_spec(id)
            .map(|spec| matches!(spec.backend, Backend::Piper | Backend::LegacyPiper))
            .unwrap_or(false)
    }

    pub fn piper_worker_available(&self) -> bool {
        !clean(&self.config.piper_python).is_empty()
            && Path::new(&self.config.piper_python).is_file()
            && self
                .config
                .root
                .join("setup")
                .join("piper_worker.py")
                .is_file()
    }

    fn extra_weights(&self, dir: &str, files: &[(&str, u64)]) -> bool {
        let base = self.config.root.join("models").join(dir);
        files.iter().all(|(name, size)| {
            std::fs::metadata(base.join(name))
                .map(|meta| meta.is_file() && meta.len() == *size)
                .unwrap_or(false)
        })
    }

    fn kokoro_runtime(&self) -> bool {
        if clean(&self.config.python).is_empty()
            || !Path::new(&self.config.python).is_file()
            || !self
                .config
                .root
                .join("setup")
                .join("kokoro_worker.py")
                .is_file()
        {
            return false;
        }
        if !cfg!(windows) {
            return true;
        }
        let site = self
            .config
            .root
            .join(".venv-tts")
            .join("Lib")
            .join("site-packages");
        let Ok(entries) = std::fs::read_dir(site) else {
            return false;
        };
        entries.filter_map(Result::ok).any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy().to_ascii_lowercase();
            let Some(rest) = name.strip_prefix("sherpa_onnx-") else {
                return false;
            };
            let major: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
            major
                .parse::<u32>()
                .map(|value| value >= 2)
                .unwrap_or(false)
        })
    }

    fn chatter_runtime(&self) -> bool {
        if clean(&self.config.chatter_python).is_empty()
            || !Path::new(&self.config.chatter_python).is_file()
            || !self
                .config
                .root
                .join("setup")
                .join("chatterbox_worker.py")
                .is_file()
        {
            return false;
        }
        if !cfg!(windows) {
            return true;
        }
        self.config
            .root
            .join(".venv-chatterbox")
            .join("Lib")
            .join("site-packages")
            .join("chatterbox")
            .join("tts_turbo.py")
            .is_file()
    }

    fn vox_runtime(&self) -> bool {
        !clean(&self.config.vox_python).is_empty()
            && Path::new(&self.config.vox_python).is_file()
            && self
                .config
                .root
                .join("setup")
                .join("voxcpm2_worker.py")
                .is_file()
            && (!cfg!(windows)
                || self
                    .config
                    .root
                    .join(".venv-voxcpm2")
                    .join("Lib")
                    .join("site-packages")
                    .join("voxcpm")
                    .is_dir())
    }

    fn qwen_runtime(&self) -> bool {
        let site = if cfg!(windows) {
            self.config
                .root
                .join(".venv-qwen-tts")
                .join("Lib")
                .join("site-packages")
        } else {
            self.config.root.join(".venv-qwen-tts").join("lib")
        };
        !clean(&self.config.qwen_python).is_empty()
            && Path::new(&self.config.qwen_python).is_file()
            && self
                .config
                .root
                .join("setup")
                .join("qwen_tts_worker.py")
                .is_file()
            && site.join("qwen_tts").is_dir()
    }

    fn qwen_weights(&self, spec: &ModelSpec) -> bool {
        let base = self.config.root.join("models").join(spec.dir);
        base.join("model.safetensors").is_file()
            && base.join("config.json").is_file()
            && base
                .join("speech_tokenizer")
                .join("model.safetensors")
                .is_file()
    }

    fn piper_files_match(&self, id: &str) -> bool {
        let Some((_, model_size, config_size)) =
            PIPER_FILES.iter().find(|(name, _, _)| *name == id)
        else {
            return false;
        };
        let path = self.model_path(id);
        std::fs::metadata(&path)
            .map(|meta| meta.is_file() && meta.len() == *model_size)
            .unwrap_or(false)
            && std::fs::metadata(path.with_extension("onnx.json"))
                .map(|meta| meta.is_file() && meta.len() == *config_size)
                .unwrap_or(false)
    }

    pub fn available(&self, id: &str) -> bool {
        if is_api_voice(id) {
            return self.configuration_issue_for(id).is_empty();
        }
        if let Some(fish) = self.local_fish(id) {
            return fish.issue().is_empty();
        }
        let Some(spec) = model_spec(id) else {
            return false;
        };
        match spec.backend {
            Backend::Piper => {
                !clean(&self.config.piper_exe).is_empty()
                    && Path::new(&self.config.piper_exe).is_file()
                    && self.piper_files_match(id)
            }
            Backend::LegacyPiper => {
                if clean(&self.config.piper_exe).is_empty()
                    || !Path::new(&self.config.piper_exe).is_file()
                {
                    return false;
                }
                let path = self.model_path(id);
                let config = PathBuf::from(format!("{}.json", path.to_string_lossy()));
                path.is_file() && config.is_file()
            }
            Backend::Kokoro => {
                self.kokoro_runtime() && self.extra_weights("tts/kokoro-int8", KOKORO_FILES)
            }
            Backend::Chatterbox => {
                self.chatter_runtime()
                    && self.extra_weights("tts/chatterbox-turbo", CHATTERBOX_FILES)
            }
            Backend::Qwen => self.qwen_runtime() && self.qwen_weights(spec),
            Backend::VoxCpm2 => {
                self.vox_runtime() && self.extra_weights("tts/VoxCPM2", VOX_FILES)
            }
        }
    }

    pub fn supported_languages(&self, model: &str) -> &'static [&'static str] {
        if is_api_voice(model) {
            return API_VOICE_LANGUAGES;
        }
        if self.local_fish(model).is_some() {
            return ENGLISH_GERMAN;
        }
        model_spec(model)
            .map(|spec| spec.languages)
            .unwrap_or(ENGLISH)
    }

    pub fn supports_language(&self, model: &str, language: &str) -> bool {
        language == "auto" || self.supported_languages(model).contains(&language)
    }

    /// Validate a requested language against the selected voice.
    pub fn validate_language(&self, model: &str, language: &str) -> TtsResult<()> {
        if self.supports_language(model, language) {
            Ok(())
        } else {
            fail("The selected voice does not support the chosen language. Choose a compatible voice or use Auto.")
        }
    }

    /// Persist the preferred language for subsequent requests.
    pub fn select_language(&mut self, language: &str) -> TtsResult<()> {
        let language = if language.is_empty() { "auto" } else { language };
        self.validate_language(&self.state.model, language)?;
        let previous = self.state.clone();
        self.state.language = language.to_string();
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn configuration_issue(&self) -> String {
        self.configuration_issue_for(&self.state.model)
    }

    pub fn configuration_issue_for(&self, model: &str) -> String {
        if let Some(fish) = self.local_fish(model) {
            return fish.issue();
        }
        if is_api_voice(model) {
            let provider = SpeechProvider::from_id(model).expect("api voice");
            return self.api.issue(
                provider,
                self.state.api_voices.get(model),
                &self.config.data_dir,
            );
        }
        let Some(spec) = model_spec(model) else {
            return String::new();
        };
        if spec.backend == Backend::VoxCpm2 {
            if self.state.vox_mode == "reference" && self.reference(model).is_none() {
                return "Select an available VoxCPM2 reference or switch to Voice Design."
                    .to_string();
            }
            return String::new();
        }
        if spec.design {
            return if self.prompt(model).is_some() {
                String::new()
            } else {
                "Add and select a voice description for this model.".to_string()
            };
        }
        if spec.backend == Backend::Qwen || spec.backend == Backend::Chatterbox {
            let Some(reference) = self.reference(model) else {
                return "Add and select a reference recording for this model.".to_string();
            };
            if spec.transcript_required && clean(&reference.text).is_empty() {
                return "Add the exact transcript for the selected reference recording."
                    .to_string();
            }
        }
        String::new()
    }

    /// Existing draft audio belongs to one exact voice and preset.
    pub fn draft_voice_key(&self) -> String {
        if self.uses_api() {
            let voice = self
                .state
                .api_voices
                .get(&self.state.model)
                .map(|profile| profile.voice.clone())
                .unwrap_or_else(|| self.state.voice_id.clone());
            return json!([self.state.model, voice]).to_string();
        }
        let model = self.state.model.clone();
        let reference = self
            .state
            .active_references
            .get(&model)
            .cloned()
            .unwrap_or_default();
        let prompt = self
            .state
            .active_prompts
            .get(&model)
            .cloned()
            .unwrap_or_default();
        json!([model, reference, prompt, self.state.vox_mode, SAMPLE_RATE]).to_string()
    }

    pub fn reference(&self, model: &str) -> Option<&VoiceReference> {
        if is_api_voice(model) || self.local_fish(model).is_some() {
            return None;
        }
        let id = self
            .state
            .active_references
            .get(model)
            .filter(|id| !id.is_empty())
            .unwrap_or(&self.state.active_reference);
        if id.is_empty() {
            return None;
        }
        self.state.references.iter().find(|reference| {
            reference.id == *id
                && (reference.model.is_empty() || reference.model == model)
                && self.references_dir().join(&reference.file).is_file()
        })
    }

    pub fn prompt(&self, model: &str) -> Option<&PromptPreset> {
        let id = self.state.active_prompts.get(model)?;
        self.state
            .prompt_presets
            .iter()
            .find(|preset| preset.model == model && preset.id == *id)
    }

    /// Local Fish role preferences for the selected voice, or `null`.
    pub fn fish_settings(&self, model: &str) -> Option<Value> {
        let fish = self.local_fish(model)?;
        let saved = self.state.fish.get(model).cloned().unwrap_or_default();
        let mut settings = Map::new();
        settings.insert("conversation".into(), json!(saved.conversation));
        settings.insert("brain".into(), json!(saved.brain));
        settings.insert("sharedTextAvailable".into(), json!(false));
        if model == "drama-3" {
            let stripes = fish.ready_stripes();
            let loaded = self
                .worker
                .as_ref()
                .map(|worker| worker.model == model && worker.device.as_deref() == Some("cuda"))
                .unwrap_or(false);
            settings.insert("split".into(), json!(saved.split));
            settings.insert("prepared".into(), json!(fish.stripe_count));
            settings.insert("ready".into(), json!(stripes.len()));
            settings.insert(
                "drives".into(),
                if loaded {
                    self.worker
                        .as_ref()
                        .and_then(|worker| worker.drives)
                        .map(|drives| json!(drives))
                        .unwrap_or(Value::Null)
                } else {
                    Value::Null
                },
            );
            let drives: BTreeSet<String> = stripes
                .iter()
                .filter_map(|path| {
                    let text = path.to_string_lossy();
                    let bytes = text.as_bytes();
                    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                        Some(((bytes[0] as char).to_ascii_uppercase()).to_string())
                    } else {
                        None
                    }
                })
                .collect();
            settings.insert(
                "cacheDrives".into(),
                json!(drives.into_iter().collect::<Vec<_>>()),
            );
        }
        Some(Value::Object(settings))
    }

    pub fn set_fish_preference(
        &mut self,
        model: &str,
        option: &str,
        enabled: bool,
    ) -> TtsResult<()> {
        let Some(settings) = self.fish_settings(model) else {
            return fail("Check the selected local Fish voice and its storage setup.");
        };
        let ready = settings.get("ready").and_then(Value::as_u64).unwrap_or(0);
        if model != self.state.model
            || !matches!(option, "conversation" | "brain" | "split")
            || (option == "split" && (model != "drama-3" || (enabled && ready == 0)))
        {
            return fail("Check the selected local Fish voice and its storage setup.");
        }
        if option == "split"
            && (self.worker_busy
                || self
                    .worker
                    .as_ref()
                    .and_then(|worker| worker.pending)
                    .is_some())
        {
            return fail("Wait for voice generation to finish before changing drives.");
        }
        let previous = self.state.clone();
        let entry = self.state.fish.entry(model.to_string()).or_default();
        match option {
            "conversation" => entry.conversation = enabled,
            "brain" => entry.brain = enabled,
            "split" => entry.split = enabled,
            _ => {}
        }
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(error);
        }
        if option == "split"
            && self
                .worker
                .as_ref()
                .map(|worker| worker.model == model)
                .unwrap_or(false)
        {
            self.stop_worker();
        }
        Ok(())
    }

    pub fn select_model(&mut self, id: &str) -> TtsResult<()> {
        if !known_local_model(id) || !self.available(id) {
            return fail("This TTS model is not installed.");
        }
        if self.state.model != id {
            if self.worker_busy {
                self.stop_after_sentence = true;
            } else {
                self.stop_worker();
            }
        }
        let selected = self.reference(id).map(|reference| reference.id.clone());
        if let Some(reference) = &selected {
            self.state
                .active_references
                .insert(id.to_string(), reference.clone());
        }
        self.state.model = id.to_string();
        self.state.active_reference = selected.clone().unwrap_or_default();
        self.state.voice_id = selected.unwrap_or_default();
        self.save()
    }

    /// Select a model and, when given, a reference preset or API voice.
    ///
    /// Hosted providers use the saved model for the provider unless `voice` is
    /// empty. Local models accept an empty voice, their own id, or a reference
    /// preset id.
    pub fn select(&mut self, model: &str, voice: Option<&str>) -> TtsResult<()> {
        if let Some(provider) = SpeechProvider::from_id(model) {
            let saved = self.state.api_voices.get(model).cloned().unwrap_or_default();
            let profile_model = if saved.model.is_empty() {
                provider
                    .builtin_models()
                    .first()
                    .copied()
                    .unwrap_or_default()
                    .to_string()
            } else {
                saved.model
            };
            let chosen = voice
                .map(str::to_string)
                .filter(|value| !value.is_empty())
                .unwrap_or(saved.voice);
            return self.select_api(provider, &profile_model, &chosen);
        }
        self.select_model(model)?;
        if let Some(voice) = voice.map(clean).filter(|value| !value.is_empty()) {
            if voice != model {
                self.select_reference(voice, Some(model))?;
            }
        }
        Ok(())
    }

    pub fn select_api(
        &mut self,
        provider: SpeechProvider,
        model: &str,
        voice: &str,
    ) -> TtsResult<()> {
        let settings = ApiVoice {
            model: model.trim().to_string(),
            voice: voice.trim().to_string(),
        };
        let profile = self
            .api
            .profile(provider, Some(&settings), &self.config.data_dir)?;
        let issue = self
            .api
            .issue(provider, Some(&profile), &self.config.data_dir);
        if !issue.is_empty() {
            return Err(TtsError::new(issue));
        }
        let before = self.state.clone();
        let mut next = before.clone();
        next.model = provider.id().to_string();
        next.voice_id = profile.voice.clone();
        next.api_voices
            .insert(provider.id().to_string(), profile);
        next.active_reference = String::new();
        self.state = next;
        if let Err(error) = self.save() {
            self.state = before;
            return Err(error);
        }
        if self.worker_busy {
            self.stop_after_sentence = true;
        } else {
            self.stop_worker();
        }
        Ok(())
    }

    pub fn select_test_voice(&mut self, id: &str) -> TtsResult<()> {
        if is_api_voice(id) && self.state.model != id {
            return fail("Activate this speech API in Voices before testing it.");
        }
        let issue = self.configuration_issue_for(id);
        if !issue.is_empty() {
            return Err(TtsError::new(issue));
        }
        if !is_api_voice(id) {
            self.select_model(id)?;
        }
        Ok(())
    }

    pub fn select_reference(&mut self, id: &str, model: Option<&str>) -> TtsResult<()> {
        let model = model.unwrap_or(&self.state.model).to_string();
        let reference = self
            .state
            .references
            .iter()
            .find(|reference| {
                reference.id == id
                    && (reference.model.is_empty() || reference.model == model)
                    && self.references_dir().join(&reference.file).is_file()
            })
            .cloned();
        let Some(reference) = reference else {
            return fail("Reference recording not found for this model.");
        };
        if let Some(spec) = model_spec(&model) {
            if spec.backend == Backend::Qwen && !spec.design && clean(&reference.text).is_empty() {
                return fail("This model needs the exact transcript of the selected reference.");
            }
        }
        let previous = self.state.clone();
        self.state
            .active_references
            .insert(model.clone(), id.to_string());
        if model == "voxcpm2" {
            self.state.vox_mode = "reference".to_string();
        }
        if model == self.state.model {
            self.state.active_reference = id.to_string();
            self.state.voice_id = id.to_string();
        }
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn save_prompt(&mut self, model: &str, name: &str, description: &str) -> TtsResult<()> {
        let design = model_spec(model)
            .map(|spec| spec.design)
            .unwrap_or(false);
        if model != "voxcpm2" && !design {
            return fail("This model does not support voice descriptions.");
        }
        let title = clean(name);
        let text = clean(description);
        if title.is_empty()
            || char_len(title) > MAX_PRESET_NAME_CHARS
            || text.is_empty()
            || char_len(text) > 1000
        {
            return fail(
                "Enter a preset name (up to 80 characters) and a voice description (up to 1000 characters).",
            );
        }
        if self.state.prompt_presets.len() >= MAX_PROMPT_PRESETS {
            return fail("Maximum 50 voice descriptions.");
        }
        let previous = self.state.clone();
        let id = Uuid::new_v4().to_string();
        self.state.prompt_presets.push(PromptPreset {
            id: id.clone(),
            model: model.to_string(),
            name: title.to_string(),
            text: text.to_string(),
        });
        self.state.active_prompts.insert(model.to_string(), id);
        if model == "voxcpm2" {
            self.state.vox_mode = "design".to_string();
        }
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn select_prompt(&mut self, model: &str, id: &str) -> TtsResult<()> {
        if !self
            .state
            .prompt_presets
            .iter()
            .any(|preset| preset.id == id && preset.model == model)
        {
            return fail("Voice description not found for this model.");
        }
        let previous = self.state.clone();
        self.state
            .active_prompts
            .insert(model.to_string(), id.to_string());
        if model == "voxcpm2" {
            self.state.vox_mode = "design".to_string();
        }
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn use_default_design(&mut self, model: &str) -> TtsResult<()> {
        if model != "voxcpm2" {
            return fail("No built-in design for this model.");
        }
        let previous = self.state.clone();
        self.state.active_prompts.remove(model);
        self.state.vox_mode = "design".to_string();
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn replace_api_key(&mut self, provider_id: &str, value: &str) -> TtsResult<()> {
        let provider = SpeechProvider::from_id(provider_id)
            .ok_or_else(|| TtsError::new("Unknown speech provider."))?;
        self.api.replace_key(provider, value, &self.config.data_dir);
        Ok(())
    }

    /// Import and convert one local recording for a reference-capable model.
    ///
    /// VoxCPM2 references are converted to 16 kHz; Qwen and Chatterbox to
    /// 24 kHz. FFmpeg/FFprobe availability is checked by `crate::media`, so
    /// this path is intentionally not used by unit tests.
    pub async fn import_reference(
        &mut self,
        source: &Path,
        transcript: &str,
        name: &str,
        model: &str,
    ) -> TtsResult<VoiceReference> {
        if !matches!(
            model,
            "voxcpm2" | "chatterbox-turbo" | "qwen-0.6b" | "qwen-1.7b"
        ) {
            return fail("This model does not support reference audio.");
        }
        let text = clean(transcript).to_string();
        let title = {
            let name = clean(name);
            if name.is_empty() {
                source
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                name.to_string()
            }
        };
        if char_len(&title) > MAX_PRESET_NAME_CHARS {
            return fail("Preset name must be at most 80 characters.");
        }
        if char_len(&text) > MAX_TRANSCRIPT_CHARS {
            return fail("Reference transcript must be at most 1000 characters.");
        }
        if matches!(model, "qwen-0.6b" | "qwen-1.7b") && text.is_empty() {
            return fail("This model needs the exact reference transcript.");
        }
        if self.state.references.len() >= MAX_REFERENCES {
            return fail("Maximum 50 reference recordings.");
        }
        std::fs::create_dir_all(self.references_dir()).map_err(|error| {
            TtsError::new(format!("Could not create the reference folder: {error}"))
        })?;
        let temporary = self
            .references_dir()
            .join(format!("import-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temporary)
            .map_err(|error| TtsError::new(format!("Could not prepare the recording: {error}")))?;
        let converted = temporary.join("reference.wav");
        let rate = if model == "voxcpm2" { 16_000 } else { 24_000 };
        let prepared = media::prepare_local_reference_with(
            source,
            &converted,
            &self.config.ffmpeg,
            &self.config.ffprobe,
            &ReferenceOptions {
                clip_start: None,
                sample_rate: rate,
            },
        )
        .await;
        let info = match prepared {
            Ok(info) => info,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&temporary);
                return Err(TtsError::new(error.message().to_string()));
            }
        };
        if model == "chatterbox-turbo" && info.duration <= 5.0 {
            let _ = std::fs::remove_dir_all(&temporary);
            return fail("Chatterbox Turbo needs a reference recording longer than 5 seconds.");
        }
        if self.state.references.len() >= MAX_REFERENCES {
            let _ = std::fs::remove_dir_all(&temporary);
            return fail("Maximum 50 reference recordings.");
        }
        let id = Uuid::new_v4().to_string();
        let file = format!("{id}.wav");
        let destination = self.references_dir().join(&file);
        if let Err(error) = std::fs::rename(&converted, &destination) {
            let _ = std::fs::remove_dir_all(&temporary);
            return Err(TtsError::new(format!(
                "Could not store the reference recording: {error}"
            )));
        }
        let _ = std::fs::remove_dir_all(&temporary);
        let previous = self.state.clone();
        let reference = VoiceReference {
            id: id.clone(),
            file,
            name: title,
            text,
            model: model.to_string(),
        };
        self.state.references.push(reference.clone());
        self.state
            .active_references
            .insert(model.to_string(), id.clone());
        if model == "voxcpm2" {
            self.state.vox_mode = "reference".to_string();
        }
        if model == self.state.model {
            self.state.active_reference = id.clone();
            self.state.voice_id = id;
        }
        if let Err(error) = self.save() {
            self.state = previous;
            let _ = std::fs::remove_file(&destination);
            return Err(error);
        }
        Ok(reference)
    }

    /// Abort hosted requests (through the next selection), stop and forget the
    /// local worker, and clear deferred shutdown.
    pub fn stop_worker(&mut self) {
        self.stop_after_sentence = false;
        self.vox_ready_key = None;
        if let Some(mut worker) = self.worker.take() {
            worker.process.kill();
        }
    }

    /// Load a Piper voice and synthesize a discardable sentence. Non-Piper
    /// selections and missing runtimes return `false` without starting work.
    pub async fn warm_piper(&mut self, cancel: Option<CancelToken>) -> TtsResult<bool> {
        let model = self.state.model.clone();
        if !self.is_piper(&model)
            || !self.piper_worker_available()
            || !self.available(&model)
        {
            return Ok(false);
        }
        let _ = self
            .synthesize(
                "Ready.",
                SynthesizeOptions {
                    cancel,
                    ..Default::default()
                },
            )
            .await?;
        Ok(true)
    }

    /// Load VoxCPM2 with the current design/reference and discard the warm-up.
    /// Only an explicit call starts the GPU worker.
    pub async fn warm_voxcpm2(&mut self, cancel: Option<CancelToken>) -> TtsResult<bool> {
        let model = self.state.model.clone();
        if model != "voxcpm2"
            || cancel
                .as_ref()
                .map(|token| token.is_cancelled())
                .unwrap_or(false)
            || self.worker_busy
            || self
                .worker
                .as_ref()
                .and_then(|worker| worker.pending)
                .is_some()
            || !self.available(&model)
            || !self.configuration_issue_for(&model).is_empty()
        {
            return Ok(false);
        }
        let key = self.draft_voice_key();
        if self
            .worker
            .as_ref()
            .map(|worker| worker.model == model && worker.device.is_some())
            .unwrap_or(false)
            && self.vox_ready_key.as_deref() == Some(key.as_str())
        {
            return Ok(true);
        }
        let cold = !self
            .worker
            .as_ref()
            .map(|worker| worker.model == model)
            .unwrap_or(false);
        let outcome = self
            .synthesize(
                "Ready.",
                SynthesizeOptions {
                    cancel: cancel.clone(),
                    ..Default::default()
                },
            )
            .await;
        match outcome {
            Ok(_) => Ok(!cancel
                .as_ref()
                .map(|token| token.is_cancelled())
                .unwrap_or(false)
                && self.worker.is_some()
                && self.vox_ready_key.as_deref() == Some(key.as_str())
                && self.draft_voice_key() == key),
            Err(error) => {
                if cancel
                    .as_ref()
                    .map(|token| token.is_cancelled())
                    .unwrap_or(false)
                {
                    if cold
                        && self
                            .worker
                            .as_ref()
                            .map(|worker| worker.model == model)
                            .unwrap_or(false)
                    {
                        self.stop_worker();
                    }
                    Ok(false)
                } else {
                    Err(error)
                }
            }
        }
    }

    /// Synthesize one bounded sentence and return complete 24 kHz mono PCM.
    ///
    /// The selection, language and reference are captured before the call.
    /// Cancellation returns [`TtsError`] `aborted` for local voices and no
    /// audio for hosted voices.
    pub async fn synthesize(
        &mut self,
        text: &str,
        options: SynthesizeOptions,
    ) -> TtsResult<Vec<u8>> {
        let model = self.state.model.clone();
        let issue = self.configuration_issue_for(&model);
        if !issue.is_empty() {
            if is_api_voice(&model) {
                self.api.notify(&model, &issue);
            }
            return Err(TtsError::new(issue));
        }
        let language = options
            .language
            .clone()
            .unwrap_or_else(|| self.state.language.clone());
        self.validate_language(&model, &language)?;
        let text = bounded_text(text)?;
        if text.is_empty() {
            return Ok(Vec::new());
        }
        if is_api_voice(&model) {
            return self.synthesize_api(&model, &text, &options).await;
        }
        if model == "voxcpm2" && !self.available(&model) {
            return fail("Install VoxCPM2 and run setup/install-voxcpm2.ps1 first.");
        }
        self.synthesize_local(&model, &text, &language, &options).await
    }

    /// Fetch the selectable voices and models for a provider. Returns the
    /// cached list plus an `error` string when the provider is unreachable;
    /// provider secrets and raw error bodies are never included.
    pub async fn speech_catalog(&mut self, provider_id: &str, force: bool) -> TtsResult<Value> {
        let provider = SpeechProvider::from_id(provider_id)
            .ok_or_else(|| TtsError::new("Unknown speech provider."))?;
        let key = match provider {
            SpeechProvider::OpenRouter => PUBLIC_CATALOG_KEY.to_string(),
            _ => self.api.key(provider).unwrap_or_default(),
        };
        if key.is_empty() {
            return Ok(json!({
                "error": format!("{} · Add an API key in Settings first.", provider.label())
            }));
        }
        let cached = self.api.cached_catalog(provider, &self.config.data_dir);
        if !force
            && let Some(cached) = cached.as_ref()
            && catalog_is_current(provider, cached)
        {
            return Ok(cached.clone());
        }
        let http = self.http.clone();
        match fetch_catalog(provider, &key, &http, cached.as_ref()).await {
            Ok(fetch) if fetch.reuse_cached => {
                let mut data = cached
                    .as_ref()
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                data.insert("pricesStale".into(), json!(true));
                if let Some(warning) = fetch.warning {
                    data.insert("warning".into(), json!(warning));
                }
                Ok(Value::Object(data))
            }
            Ok(fetch) => {
                let mut data = Map::new();
                data.insert("voices".into(), Value::Array(fetch.voices));
                data.insert(
                    "models".into(),
                    Value::Array(fetch.models.iter().map(|model| json!(model)).collect()),
                );
                data.insert("limited".into(), json!(fetch.limited));
                for (name, value) in fetch.extra {
                    data.insert(name, value);
                }
                data.insert("previewSupport".into(), json!(true));
                data.insert("updated".into(), json!(now_ms()));
                if let Some(warning) = fetch.warning {
                    data.insert("warning".into(), json!(warning));
                }
                let data = Value::Object(data);
                self.api.remember_samples(provider, fetch.samples);
                self.api.store_catalog(provider, &data);
                if write_catalog_file(&self.config.data_dir, provider, &key, &data).is_err() {
                    let mut warning = data.as_object().cloned().unwrap_or_default();
                    warning.insert(
                        "warning".into(),
                        json!(format!(
                            "{} · Could not save voice list. Check the Studio data folder.",
                            provider.label()
                        )),
                    );
                    return Ok(Value::Object(warning));
                }
                Ok(data)
            }
            Err(reason) => {
                let mut result = cached
                    .as_ref()
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                result.insert(
                    "error".into(),
                    json!(format!("{} · {}", provider.label(), reason)),
                );
                Ok(Value::Object(result))
            }
        }
    }

    /// Play an existing provider sample for a voice the catalog marked
    /// previewable. Returns base64 mono 24 kHz PCM.
    ///
    /// Never sends text, API keys or a caller-supplied URL to the media host.
    pub async fn speech_preview(&self, provider_id: &str, voice: &str) -> TtsResult<String> {
        let Some(provider) = SpeechProvider::from_id(provider_id) else {
            return fail("No preview available. Refresh voices.");
        };
        if !matches!(provider, SpeechProvider::Fish | SpeechProvider::ElevenLabs) {
            return fail("No preview available. Refresh voices.");
        }
        let key = self.api.key(provider).unwrap_or_default();
        let catalog = self.api.cached_catalog(provider, &self.config.data_dir);
        let ready = !key.is_empty()
            && valid_voice_id(voice)
            && catalog
                .as_ref()
                .is_some_and(|catalog| voice_preview_allowed(catalog, voice));
        if !ready {
            return fail("No preview available. Refresh voices.");
        }
        match self.preview_sample(provider, &key, voice).await {
            Ok(pcm) => Ok(STANDARD.encode(pcm)),
            Err(_) => {
                self.api.forget_sample(provider, voice);
                fail("Voice preview unavailable. Refresh voices and try again.")
            }
        }
    }

    async fn preview_sample(
        &self,
        provider: SpeechProvider,
        key: &str,
        voice: &str,
    ) -> TtsResult<Vec<u8>> {
        let url = match self.api.sample(provider, voice) {
            Some(url) => url,
            None => {
                // A saved catalog contains only availability, never a signed URL.
                let item = match provider {
                    SpeechProvider::Fish => {
                        catalog_get(
                            &self.http,
                            format!("https://api.fish.audio/model/{voice}"),
                            vec![("authorization".to_string(), format!("Bearer {key}"))],
                            false,
                            Duration::from_millis(4_500),
                        )
                        .await
                    }
                    SpeechProvider::ElevenLabs => {
                        catalog_get(
                            &self.http,
                            format!("https://api.elevenlabs.io/v1/voices/{voice}"),
                            vec![("xi-api-key".to_string(), key.to_string())],
                            false,
                            Duration::from_millis(4_500),
                        )
                        .await
                    }
                    SpeechProvider::OpenRouter => unreachable!("preview providers"),
                };
                let item = item.ok().flatten().ok_or_else(|| TtsError::new("sample"))?;
                let id_field = if provider == SpeechProvider::Fish { "_id" } else { "voice_id" };
                if item.get(id_field).and_then(Value::as_str) != Some(voice) {
                    return fail("sample");
                }
                sample_url(provider.id(), &item).ok_or_else(|| TtsError::new("sample"))?
            }
        };
        let response = self
            .http
            .send(ApiRequest {
                method: "GET",
                url,
                headers: Vec::new(),
                body: None,
                timeout: Duration::from_secs(6),
            })
            .await
            .map_err(|_| TtsError::new("sample"))?;
        if !(200..300).contains(&response.status) || response.body.len() > MAX_PREVIEW_BYTES {
            return fail("sample");
        }
        let audio = response.body;
        let format = if audio.starts_with(b"RIFF") {
            "wav"
        } else if audio.starts_with(b"OggS") {
            "ogg"
        } else {
            "mp3"
        };
        preview_pcm(&self.config.ffmpeg, format, &audio).await
    }

    fn model_row(&self, spec: &'static ModelSpec) -> Map<String, Value> {
        let mut row = Map::new();
        row.insert("id".into(), json!(spec.id));
        row.insert("label".into(), json!(spec.label));
        row.insert("detail".into(), json!(spec.detail));
        row.insert("languages".into(), json!(spec.languages));
        row.insert("reference".into(), json!(spec.reference));
        row.insert(
            "transcriptRequired".into(),
            json!(spec.transcript_required),
        );
        row.insert("prompt".into(), json!(spec.prompt));
        row.insert("vramEstimateMb".into(), json!(spec.vram));
        if !spec.download_id.is_empty() {
            row.insert("downloadId".into(), json!(spec.download_id));
        }
        if spec.reference && spec.reference_min_seconds > 1 {
            row.insert(
                "referenceMinSeconds".into(),
                json!(spec.reference_min_seconds),
            );
        }
        row
    }

    fn decorate_model(&self, mut row: Map<String, Value>, id: &str) -> Value {
        let reference = row
            .get("reference")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !row.contains_key("languages") {
            row.insert("languages".into(), json!(["en"]));
        }
        if !row.contains_key("transcriptRequired") {
            row.insert("transcriptRequired".into(), json!(false));
        }
        row.insert(
            "referenceMinSeconds".into(),
            if reference {
                row.get("referenceMinSeconds").cloned().unwrap_or(json!(1))
            } else {
                Value::Null
            },
        );
        row.insert(
            "referenceMaxSeconds".into(),
            if reference { json!(30) } else { Value::Null },
        );
        row.insert("available".into(), json!(self.available(id)));
        row.insert(
            "configurationIssue".into(),
            json!(self.configuration_issue_for(id)),
        );
        Value::Object(row)
    }

    fn api_view(&self, provider: SpeechProvider) -> Map<String, Value> {
        let saved = self
            .api
            .profile(
                provider,
                self.state.api_voices.get(provider.id()),
                &self.config.data_dir,
            )
            .ok();
        let models = self.api.models(provider, &self.config.data_dir);
        let selected = saved
            .as_ref()
            .map(|profile| profile.model.clone())
            .or_else(|| {
                models
                    .iter()
                    .find(|model| provider.builtin_models().contains(&model.as_str()))
                    .cloned()
            })
            .or_else(|| models.first().cloned())
            .unwrap_or_default();
        let detail = format!(
            "{selected}{}",
            if provider == SpeechProvider::OpenRouter {
                " · Online · Languages vary by voice"
            } else {
                " · Online · English and German"
            }
        );
        let mut api = Map::new();
        api.insert(
            "revision".into(),
            json!(self.api.revision.get(provider.id()).copied().unwrap_or(0)),
        );
        api.insert("models".into(), json!(models));
        api.insert("model".into(), json!(selected));
        api.insert(
            "voice".into(),
            json!(saved
                .as_ref()
                .map(|profile| profile.voice.clone())
                .unwrap_or_default()),
        );
        api.insert("keyName".into(), json!(provider.key_name()));
        api.insert("configured".into(), json!(self.api.configured(provider)));
        let mut row = Map::new();
        row.insert("id".into(), json!(provider.id()));
        row.insert("label".into(), json!(format!("{} API", provider.label())));
        row.insert("reference".into(), json!(false));
        row.insert("languages".into(), json!(API_VOICE_LANGUAGES));
        row.insert("detail".into(), json!(detail));
        row.insert("api".into(), Value::Object(api));
        row
    }

    /// Host/UI view. Contains no API keys, reference file names or prompt text
    /// beyond the selected presets.
    pub fn view(&self) -> Value {
        let mut models: Vec<Value> = Vec::new();
        for provider in SpeechProvider::ALL {
            let row = self.api_view(*provider);
            let id = provider.id().to_string();
            models.push(self.decorate_model(row, &id));
        }
        for id in VIEW_ORDER {
            if let Some(fish) = self.local_fish(id) {
                models.push(self.decorate_model(fish.view(), id));
            } else if let Some(spec) = model_spec(id) {
                models.push(self.decorate_model(self.model_row(spec), id));
            }
        }
        let references: Vec<Value> = self
            .state
            .references
            .iter()
            .map(|reference| {
                json!({
                    "id": reference.id,
                    "name": reference.name,
                    "text": reference.text,
                    "model": reference.model,
                })
            })
            .collect();
        json!({
            "speechError": self.api.error,
            "model": self.state.model,
            "voiceId": self.state.voice_id,
            "language": self.state.language,
            "activeReference": self.state.active_reference,
            "activeReferences": self.state.active_references,
            "workerDevice": self.worker_device(),
            "configurationIssue": self.configuration_issue(),
            "voxMode": self.state.vox_mode,
            "fishSettings": self.fish_settings(&self.state.model).unwrap_or(Value::Null),
            "models": models,
            "references": references,
            "promptPresets": self.state.prompt_presets,
            "activePrompts": self.state.active_prompts,
        })
    }

    fn worker_spec(&self, model: &str) -> TtsResult<WorkerSpec> {
        let setup = self.config.root.join("setup");
        let models = self.config.root.join("models");
        if let Some(fish) = self.local_fish(model) {
            if clean(&fish.python).is_empty() {
                return fail(format!("{} is not configured.", fish.name));
            }
            let mut args = vec![
                "-u".to_string(),
                "-P".to_string(),
                "-B".to_string(),
                fish.script.to_string_lossy().into_owned(),
                fish.weights.to_string_lossy().into_owned(),
            ];
            if let Some(codec) = &fish.codec {
                args.push(codec.to_string_lossy().into_owned());
            }
            if model == "drama-3"
                && self
                    .state
                    .fish
                    .get(model)
                    .map(|preferences| preferences.split)
                    .unwrap_or(false)
            {
                for stripe in fish.ready_stripes() {
                    args.push(stripe.to_string_lossy().into_owned());
                }
            }
            return Ok(WorkerSpec {
                program: fish.python.clone(),
                args,
                env: drama_env(&fish.paths),
            });
        }
        if self.is_piper(model) {
            if !self.piper_worker_available() {
                return fail("Piper worker is not installed.");
            }
            return Ok(WorkerSpec {
                program: self.config.piper_python.clone(),
                args: vec![
                    "-u".to_string(),
                    setup.join("piper_worker.py").to_string_lossy().into_owned(),
                    self.model_path(model).to_string_lossy().into_owned(),
                ],
                env: Vec::new(),
            });
        }
        if let Some(spec) = self.kokoro_spec(model) {
            return Ok(WorkerSpec {
                program: self.config.python.clone(),
                args: vec![
                    "-u".to_string(),
                    setup.join("kokoro_worker.py").to_string_lossy().into_owned(),
                    models.join(spec.dir).to_string_lossy().into_owned(),
                    spec.sid.to_string(),
                ],
                env: Vec::new(),
            });
        }
        if let Some(spec) = self.chatter_spec(model) {
            return Ok(WorkerSpec {
                program: self.config.chatter_python.clone(),
                args: vec![
                    "-u".to_string(),
                    setup
                        .join("chatterbox_worker.py")
                        .to_string_lossy()
                        .into_owned(),
                    models.join(spec.dir).to_string_lossy().into_owned(),
                ],
                env: Vec::new(),
            });
        }
        if let Some(spec) = self.qwen_spec(model) {
            return Ok(WorkerSpec {
                program: self.config.qwen_python.clone(),
                args: vec![
                    "-u".to_string(),
                    setup
                        .join("qwen_tts_worker.py")
                        .to_string_lossy()
                        .into_owned(),
                    models.join(spec.dir).to_string_lossy().into_owned(),
                    spec.vram.to_string(),
                ],
                env: Vec::new(),
            });
        }
        if model == "voxcpm2" {
            return Ok(WorkerSpec {
                program: self.config.vox_python.clone(),
                args: vec![
                    "-u".to_string(),
                    setup
                        .join("voxcpm2_worker.py")
                        .to_string_lossy()
                        .into_owned(),
                    models
                        .join("tts")
                        .join("VoxCPM2")
                        .to_string_lossy()
                        .into_owned(),
                    "6656".to_string(),
                ],
                env: Vec::new(),
            });
        }
        fail("This TTS model has no local worker.")
    }

    async fn spawn_worker(&self, model: &str) -> TtsResult<Worker> {
        let spec = self.worker_spec(model)?;
        let process = self.spawner.spawn(&spec).await?;
        Ok(Worker {
            model: model.to_string(),
            device: None,
            drives: None,
            request_id: 0,
            pending: None,
            process,
        })
    }

    async fn worker_request(
        &mut self,
        model: &str,
        request: Value,
        cancel: Option<&CancelToken>,
        kind: WorkerKind,
    ) -> TtsResult<Vec<u8>> {
        if cancel.map(CancelToken::is_cancelled).unwrap_or(false) {
            return fail("aborted");
        }
        let existing = self.worker.take();
        let mut worker = match existing {
            Some(worker) if worker.model == model => worker,
            Some(mut worker) => {
                worker.process.kill();
                self.spawn_worker(model).await?
            }
            None => self.spawn_worker(model).await?,
        };
        if worker.pending.take().is_some() {
            let drained = tokio::time::timeout(Duration::from_secs(60), async {
                loop {
                    match worker.process.read_line().await {
                        Some(line) => {
                            if serde_json::from_str::<Value>(&line)
                                .ok()
                                .and_then(|value| value.get("id").and_then(Value::as_u64))
                                .is_some()
                            {
                                return true;
                            }
                        }
                        None => return false,
                    }
                }
            })
            .await;
            let fresh = match drained {
                Ok(true) => false,
                _ => true,
            };
            if fresh {
                worker.process.kill();
                worker = self.spawn_worker(model).await?;
            }
        }
        worker.request_id += 1;
        let id = worker.request_id;
        let mut payload = request;
        let Some(object) = payload.as_object_mut() else {
            return fail("Invalid voice worker request.");
        };
        object.insert("id".to_string(), json!(id));
        let line = payload.to_string();
        if let Err(error) = worker.process.write_line(&line).await {
            worker.process.kill();
            return Err(error);
        }
        let Worker {
            model: worker_model,
            mut device,
            mut drives,
            request_id,
            pending: _,
            mut process,
        } = worker;
        let timeout = match &kind {
            WorkerKind::Fish { .. } => Duration::from_secs(300),
            WorkerKind::Generic => Duration::from_secs(180),
        };
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            tokio::select! {
                _ = wait_cancel(cancel) => {
                    if matches!(kind, WorkerKind::Fish { .. }) {
                        process.kill();
                        return fail("aborted");
                    }
                    self.worker = Some(Worker {
                        model: worker_model,
                        device,
                        drives,
                        request_id,
                        pending: Some(id),
                        process,
                    });
                    return fail("aborted");
                }
                _ = tokio::time::sleep_until(deadline) => {
                    process.kill();
                    return match &kind {
                        WorkerKind::Fish { name } => {
                            fail(format!("{name} timed out. Try a shorter sentence."))
                        }
                        WorkerKind::Generic => fail("Reference voice timed out."),
                    };
                }
                line = process.read_line() => {
                    let Some(line) = line else {
                        let detail = last_line(&process.stderr_tail());
                        let message = match &kind {
                            WorkerKind::Fish { name } => format!(
                                "{name} stopped. Check CUDA, available memory and the Fish Speech runtime."
                            ),
                            WorkerKind::Generic => {
                                if detail.is_empty() {
                                    "Voice worker stopped. Check the model runtime.".to_string()
                                } else {
                                    format!("Voice worker stopped: {detail}")
                                }
                            }
                        };
                        process.kill();
                        return Err(TtsError::new(message));
                    };
                    let value: Value = match serde_json::from_str(&line) {
                        Ok(value) => value,
                        Err(_) => {
                            process.kill();
                            return fail("Invalid voice worker reply.");
                        }
                    };
                    if value.get("id").and_then(Value::as_u64) != Some(id) {
                        continue;
                    }
                    if let Some(error) = value.get("error").and_then(Value::as_str) {
                        let message = truncate_chars(error, 240);
                        if matches!(kind, WorkerKind::Fish { .. }) {
                            process.kill();
                        } else {
                            self.worker = Some(Worker {
                                model: worker_model,
                                device,
                                drives,
                                request_id,
                                pending: None,
                                process,
                            });
                        }
                        return Err(TtsError::new(message));
                    }
                    let Some(encoded) = value.get("pcm").and_then(Value::as_str) else {
                        process.kill();
                        return fail("Invalid voice worker reply.");
                    };
                    let pcm = match STANDARD.decode(encoded) {
                        Ok(pcm) => pcm,
                        Err(_) => {
                            process.kill();
                            return fail("Invalid voice worker reply.");
                        }
                    };
                    if let WorkerKind::Fish { name } = &kind {
                        let cuda = value.get("device").and_then(Value::as_str) == Some("cuda");
                        let rate = value.get("rate").and_then(Value::as_u64);
                        if !cuda
                            || rate != Some(44_100)
                            || pcm.is_empty()
                            || pcm.len() % 4096 != 0
                        {
                            process.kill();
                            return fail(format!("Invalid {name} audio."));
                        }
                    }
                    let rate = value
                        .get("rate")
                        .and_then(Value::as_u64)
                        .unwrap_or(SAMPLE_RATE as u64) as u32;
                    device = Some(
                        value
                            .get("device")
                            .and_then(Value::as_str)
                            .unwrap_or("cpu")
                            .to_string(),
                    );
                    if model == "drama-3" {
                        drives = Some(
                            match value.get("ssdDrives").and_then(Value::as_u64) {
                                Some(1) => 1,
                                Some(2) => 2,
                                Some(3) => 3,
                                _ => 1,
                            },
                        );
                    }
                    self.worker = Some(Worker {
                        model: worker_model,
                        device,
                        drives,
                        request_id,
                        pending: None,
                        process,
                    });
                    let pcm = if rate == SAMPLE_RATE {
                        pcm
                    } else {
                        resample_pcm16(&pcm, rate, SAMPLE_RATE)
                    };
                    return Ok(pcm);
                }
            }
        }
    }

    async fn vox_request(
        &mut self,
        text: &str,
        path: Option<&Path>,
        prompt: Option<&str>,
        language: &str,
        cancel: Option<&CancelToken>,
    ) -> TtsResult<Vec<u8>> {
        if cancel.map(CancelToken::is_cancelled).unwrap_or(false) {
            return fail("aborted");
        }
        let model = "voxcpm2";
        let existing = self.worker.take();
        let mut worker = match existing {
            Some(worker) if worker.model == model => worker,
            Some(mut worker) => {
                worker.process.kill();
                self.spawn_worker(model).await?
            }
            None => self.spawn_worker(model).await?,
        };
        if worker.pending.take().is_some() {
            let drained = tokio::time::timeout(Duration::from_secs(60), async {
                loop {
                    match worker.process.read_line().await {
                        Some(line) => {
                            if serde_json::from_str::<Value>(&line)
                                .ok()
                                .and_then(|value| value.get("id").and_then(Value::as_u64))
                                .is_some()
                            {
                                return true;
                            }
                        }
                        None => return false,
                    }
                }
            })
            .await;
            if !matches!(drained, Ok(true)) {
                worker.process.kill();
                worker = self.spawn_worker(model).await?;
            }
        }
        worker.request_id += 1;
        let id = worker.request_id;
        let mut request = Map::new();
        request.insert("text".into(), json!(text));
        request.insert("language".into(), json!(language));
        request.insert("id".into(), json!(id));
        match path {
            Some(path) => {
                request.insert("path".into(), json!(path.to_string_lossy()));
            }
            None => {
                request.insert(
                    "prompt".into(),
                    json!(clean(prompt.unwrap_or(VOXCPM2_DEFAULT_PROMPT))),
                );
            }
        }
        if let Err(error) = worker
            .process
            .write_line(&Value::Object(request).to_string())
            .await
        {
            worker.process.kill();
            return Err(error);
        }
        let Worker {
            model: worker_model,
            mut device,
            drives,
            request_id,
            pending: _,
            mut process,
        } = worker;
        let mut chunks: Vec<u8> = Vec::new();
        let mut count: u64 = 0;
        let mut bytes: usize = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            tokio::select! {
                _ = wait_cancel(cancel) => {
                    let _ = process
                        .write_line(&json!({ "id": id, "cancel": true }).to_string())
                        .await;
                    self.worker = Some(Worker {
                        model: worker_model,
                        device,
                        drives,
                        request_id,
                        pending: Some(id),
                        process,
                    });
                    return fail("aborted");
                }
                _ = tokio::time::sleep_until(deadline) => {
                    process.kill();
                    return fail("VoxCPM2 timed out.");
                }
                line = process.read_line() => {
                    let Some(line) = line else {
                        let detail = last_line(&process.stderr_tail());
                        let message = match detail.strip_prefix("VoxCPM2: ") {
                            Some(rest) => truncate_chars(rest, 240),
                            None => {
                                "VoxCPM2 stopped. Check CUDA, memory and the installed runtime."
                                    .to_string()
                            }
                        };
                        process.kill();
                        return Err(TtsError::new(message));
                    };
                    let value: Value = match serde_json::from_str(&line) {
                        Ok(value) => value,
                        Err(_) => {
                            process.kill();
                            return fail("Invalid VoxCPM2 audio stream.");
                        }
                    };
                    if value.get("id").and_then(Value::as_u64) != Some(id) {
                        continue;
                    }
                    if let Some(error) = value.get("error").and_then(Value::as_str) {
                        self.worker = Some(Worker {
                            model: worker_model,
                            device,
                            drives,
                            request_id,
                            pending: None,
                            process,
                        });
                        return Err(TtsError::new(truncate_chars(error, 240)));
                    }
                    if value.get("done").and_then(Value::as_bool) == Some(true) {
                        self.worker = Some(Worker {
                            model: worker_model,
                            device,
                            drives,
                            request_id,
                            pending: None,
                            process,
                        });
                        if chunks.is_empty() {
                            return fail("VoxCPM2 returned no audio.");
                        }
                        return Ok(chunks);
                    }
                    match vox_chunk(&value, count, bytes) {
                        Ok((pcm, total)) => {
                            chunks.extend_from_slice(&pcm);
                            bytes = total;
                            count += 1;
                            device = Some("cuda:0".to_string());
                        }
                        Err(error) => {
                            process.kill();
                            return Err(error);
                        }
                    }
                }
            }
        }
    }

    async fn piper_cli(
        &self,
        model: &str,
        text: &str,
        cancel: Option<&CancelToken>,
    ) -> TtsResult<Vec<u8>> {
        let exe = clean(&self.config.piper_exe).to_string();
        if exe.is_empty() {
            return fail("Piper is not installed.");
        }
        let path = self.model_path(model);
        let config = PathBuf::from(format!("{}.json", path.to_string_lossy()));
        let rate = piper_model_sample_rate(&config).unwrap_or(22_050);
        let mut command = tokio::process::Command::new(&exe);
        command.arg("-m").arg(&path);
        if config.is_file() {
            command.arg("-c").arg(&config);
        }
        command
            .arg("-f")
            .arg("-")
            .arg("--output-raw")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        command.env_clear();
        for (key, value) in safe_worker_env() {
            command.env(key, value);
        }
        let mut child = command
            .spawn()
            .map_err(|error| TtsError::new(format!("Piper exited unexpectedly: {error}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(format!("{text}\n").as_bytes()).await;
            let _ = stdin.shutdown().await;
        }
        let Some(mut stdout) = child.stdout.take() else {
            return fail("Piper exited unexpectedly.");
        };
        let tail = Arc::new(Mutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail = tail.clone();
            tokio::spawn(async move {
                let mut buffer = [0u8; 1024];
                loop {
                    match stderr.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            let mut guard = lock(&tail);
                            push_tail(&mut guard, &String::from_utf8_lossy(&buffer[..read]));
                        }
                    }
                }
            });
        }
        let mut audio = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            tokio::select! {
                _ = wait_cancel(cancel) => {
                    let _ = child.start_kill();
                    return fail("aborted");
                }
                read = stdout.read(&mut buffer) => match read {
                    Ok(0) => break,
                    Ok(read) => audio.extend_from_slice(&buffer[..read]),
                    Err(_) => break,
                }
            }
        }
        let status = child
            .wait()
            .await
            .map_err(|error| TtsError::new(format!("Piper exited unexpectedly: {error}")))?;
        if !status.success() {
            let detail = last_line(&lock(&tail));
            return fail(format!(
                "Piper exited with {}{}",
                status
                    .code()
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "unknown".into()),
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        }
        Ok(resample_pcm16(&audio, rate, SAMPLE_RATE))
    }

    fn trim_piper_padding(&self, pcm: &[u8], options: &SynthesizeOptions) -> Vec<u8> {
        let lead = if options.first_sentence
            || options.clause_part == Some(ClausePart::Continuation)
        {
            piper_padding(pcm, SAMPLE_RATE, 2, false)
        } else {
            0
        };
        let tail = if options.clause_part == Some(ClausePart::Opening) {
            piper_padding(pcm, SAMPLE_RATE, 10, true)
        } else {
            0
        };
        if lead == 0 && tail == 0 {
            return pcm.to_vec();
        }
        let end = pcm.len().saturating_sub(tail);
        if lead >= end {
            return Vec::new();
        }
        pcm[lead..end].to_vec()
    }

    async fn synthesize_local(
        &mut self,
        model: &str,
        text: &str,
        language: &str,
        options: &SynthesizeOptions,
    ) -> TtsResult<Vec<u8>> {
        self.worker_busy = true;
        let outcome = self
            .synthesize_local_inner(model, text, language, options)
            .await;
        self.worker_busy = false;
        if self.stop_after_sentence {
            self.stop_worker();
        }
        outcome
    }

    async fn synthesize_local_inner(
        &mut self,
        model: &str,
        text: &str,
        language: &str,
        options: &SynthesizeOptions,
    ) -> TtsResult<Vec<u8>> {
        if options
            .cancel
            .as_ref()
            .map(|token| token.is_cancelled())
            .unwrap_or(false)
        {
            return fail("aborted");
        }
        if model == "voxcpm2" {
            let reference = if self.state.vox_mode == "reference" {
                self.reference(model).cloned()
            } else {
                None
            };
            let prompt = if reference.is_some() {
                None
            } else {
                Some(
                    self.prompt(model)
                        .map(|preset| preset.text.clone())
                        .unwrap_or_else(|| VOXCPM2_DEFAULT_PROMPT.to_string()),
                )
            };
            let path = reference.map(|reference| self.references_dir().join(reference.file));
            let key = self.draft_voice_key();
            let audio = self
                .vox_request(
                    text,
                    path.as_deref(),
                    prompt.as_deref(),
                    language,
                    options.cancel.as_ref(),
                )
                .await?;
            self.vox_ready_key = Some(key);
            return Ok(audio);
        }
        let kokoro = self.kokoro_spec(model).is_some();
        let piper = self.is_piper(model);
        if piper && !self.piper_worker_available() {
            return self
                .piper_cli(model, text, options.cancel.as_ref())
                .await;
        }
        let fish = self.local_fish(model).is_some();
        let plain = piper || kokoro || fish;
        let design = self
            .qwen_spec(model)
            .map(|spec| spec.design)
            .unwrap_or(false);
        let reference = if plain || design {
            None
        } else {
            self.reference(model).cloned()
        };
        let prompt = if design {
            self.prompt(model).cloned()
        } else {
            None
        };
        if !plain && reference.is_none() && prompt.is_none() {
            return fail(if design {
                "Select a voice description for this model."
            } else {
                "Select a reference recording for this model."
            });
        }
        let mut request = Map::new();
        request.insert("text".into(), json!(text));
        let kind = match self.local_fish(model) {
            Some(fish) => WorkerKind::Fish {
                name: fish.name.clone(),
            },
            None => WorkerKind::Generic,
        };
        if self.qwen_spec(model).is_some() {
            request.insert("language".into(), json!(language));
            if let Some(preset) = &prompt {
                request.insert("prompt".into(), json!(preset.text));
            } else if let Some(reference) = &reference {
                request.insert(
                    "path".into(),
                    json!(self
                        .references_dir()
                        .join(&reference.file)
                        .to_string_lossy()),
                );
                request.insert("transcript".into(), json!(reference.text));
            }
        } else if let Some(reference) = &reference {
            request.insert(
                "path".into(),
                json!(self
                    .references_dir()
                    .join(&reference.file)
                    .to_string_lossy()),
            );
        }
        let mut audio = match self
            .worker_request(model, Value::Object(request), options.cancel.as_ref(), kind)
            .await
        {
            Ok(pcm) => pcm,
            Err(error) => {
                if !piper
                    || options
                        .cancel
                        .as_ref()
                        .map(|token| token.is_cancelled())
                        .unwrap_or(false)
                {
                    return Err(error);
                }
                self.stop_worker();
                self.piper_cli(model, text, options.cancel.as_ref()).await?
            }
        };
        if piper {
            audio = self.trim_piper_padding(&audio, options);
        }
        Ok(audio)
    }

    async fn synthesize_api(
        &mut self,
        model: &str,
        text: &str,
        options: &SynthesizeOptions,
    ) -> TtsResult<Vec<u8>> {
        let provider = SpeechProvider::from_id(model).expect("api voice");
        if options
            .cancel
            .as_ref()
            .map(|token| token.is_cancelled())
            .unwrap_or(false)
        {
            return Ok(Vec::new());
        }
        let profile = self.api.profile(
            provider,
            self.state.api_voices.get(model),
            &self.config.data_dir,
        )?;
        let issue = self
            .api
            .issue(provider, Some(&profile), &self.config.data_dir);
        if !issue.is_empty() {
            self.api.notify(provider.id(), &issue);
            return Err(TtsError::new(issue));
        }
        let key = self.api.key(provider).unwrap_or_default();
        let (url, headers, body) = provider_request(provider, &profile, &key, text);
        let request = ApiRequest {
            method: "POST",
            url,
            headers,
            body: Some(body.to_string().into_bytes()),
            timeout: Duration::from_secs(60),
        };
        let http = self.http.clone();
        let response = match options.cancel.as_ref() {
            Some(token) => {
                tokio::select! {
                    _ = token.cancelled() => return fail("aborted"),
                    value = http.send(request) => value,
                }
            }
            None => http.send(request).await,
        };
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                if options
                    .cancel
                    .as_ref()
                    .map(|token| token.is_cancelled())
                    .unwrap_or(false)
                {
                    return fail("aborted");
                }
                let message = match error.message() {
                    ERR_TIMEOUT => {
                        "Speech timed out. Check your connection or try another model.".to_string()
                    }
                    ERR_CONNECTION => "Speech connection failed.".to_string(),
                    other => other.to_string(),
                };
                self.api
                    .notify(provider.id(), &format!("{} · {}", provider.label(), message));
                return Err(TtsError::new(format!(
                    "{} · {}",
                    provider.label(),
                    message
                )));
            }
        };
        if !(200..300).contains(&response.status) {
            let message = format!(
                "HTTP {}. {}",
                response.status,
                provider_error(response.status)
            );
            self.api
                .notify(provider.id(), &format!("{} · {}", provider.label(), message));
            return Err(TtsError::new(format!(
                "{} · {}",
                provider.label(),
                message
            )));
        }
        if provider == SpeechProvider::OpenRouter {
            let rate = response
                .sample_rate_hint
                .or_else(|| mime_rate(&response.content_type));
            if let Some(rate) = rate {
                if rate != SAMPLE_RATE {
                    let message = "Choose a voice with 24 kHz PCM output.";
                    self.api
                        .notify(provider.id(), &format!("{} · {}", provider.label(), message));
                    return Err(TtsError::new(format!(
                        "{} · {}",
                        provider.label(),
                        message
                    )));
                }
            }
        }
        match self.decode_provider_audio(&response) {
            Ok(pcm) => {
                self.api.error = None;
                Ok(pcm)
            }
            Err(error) => {
                let message = error.message().to_string();
                self.api
                    .notify(provider.id(), &format!("{} · {}", provider.label(), message));
                Err(TtsError::new(format!(
                    "{} · {}",
                    provider.label(),
                    message
                )))
            }
        }
    }

    fn decode_provider_audio(&self, response: &ApiResponse) -> TtsResult<Vec<u8>> {
        if pcm_content_type(&response.content_type) {
            return provider_pcm(&response.content_type, &response.body);
        }
        if let Some(decoder) = &self.decoder {
            return decoder.decode(&response.content_type, &response.body);
        }
        fail("The provider did not return PCM audio.")
    }
}

/// Linear-interpolation resampling for mono signed 16-bit PCM, matching
/// `resamplePcm16` in `src/cascade.js`.
pub fn resample_pcm16(pcm: &[u8], from: u32, to: u32) -> Vec<u8> {
    if pcm.is_empty() {
        return Vec::new();
    }
    let src = from.max(1);
    let dst = to.max(1);
    if src == dst || pcm.len() < 4 {
        return pcm.to_vec();
    }
    let samples = pcm.len() / 2;
    let out_samples = (js_round(samples as f64 * dst as f64 / src as f64) as usize).max(1);
    let mut out = Vec::with_capacity(out_samples * 2);
    for index in 0..out_samples {
        let position = index as f64 * src as f64 / dst as f64;
        let first = (position.floor() as usize).min(samples - 1);
        let second = (first + 1).min(samples - 1);
        let fraction = position - first as f64;
        let a = i16::from_le_bytes([pcm[first * 2], pcm[first * 2 + 1]]) as f64;
        let b = i16::from_le_bytes([pcm[second * 2], pcm[second * 2 + 1]]) as f64;
        let value = js_round(a + (b - a) * fraction).clamp(-32768.0, 32767.0) as i32;
        out.extend_from_slice(&(value as i16).to_le_bytes());
    }
    out
}

/// Leading or trailing silence bytes to drop from Piper audio. Frames are
/// 10 ms and scanning stops after 400 ms, exactly like `piperPadding`.
pub fn piper_padding(pcm: &[u8], sample_rate: u32, frames_to_keep: usize, from_end: bool) -> usize {
    let samples = (sample_rate / 100) as usize;
    if samples == 0 {
        return 0;
    }
    let frame_bytes = samples * 2;
    let frames = (pcm.len() / frame_bytes).min(40);
    let threshold = samples as f64 * (32768.0 * AUDIBLE_RMS).powi(2);
    for frame in 0..frames {
        let offset = if from_end {
            pcm.len() - (frame + 1) * frame_bytes
        } else {
            frame * frame_bytes
        };
        let mut power = 0.0f64;
        let mut index = offset;
        while index + 1 < offset + frame_bytes {
            let value = i16::from_le_bytes([pcm[index], pcm[index + 1]]) as f64;
            power += value * value;
            index += 2;
        }
        if power >= threshold {
            return frame.saturating_sub(frames_to_keep) * frame_bytes;
        }
    }
    0
}

/// Sample rate declared by a Piper `.onnx.json` file, if valid.
pub fn piper_model_sample_rate(config_path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(config_path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let rate = value
        .get("audio")
        .and_then(|audio| audio.get("sample_rate"))
        .and_then(Value::as_f64)?;
    if rate.is_finite() && (8000.0..=48_000.0).contains(&rate) {
        Some(rate as u32)
    } else {
        None
    }
}

static RATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\brate=(\d+)").expect("rate pattern"));
static SECRET_LIKE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)sk[-_]").expect("secret pattern"));
static CONTROL_CHARS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").expect("control pattern"));

fn pcm_content_type(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "application/octet-stream" | "audio/pcm" | "audio/x-pcm" | "audio/raw" | "audio/l16"
    )
}

fn mime_rate(content_type: &str) -> Option<u32> {
    RATE_RE
        .captures(content_type)
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse::<u32>().ok())
}

fn looks_like_json(bytes: &[u8]) -> bool {
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    if bytes.get(index) != Some(&b'{') {
        return false;
    }
    index += 1;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    bytes.get(index) == Some(&b'"')
}

/// Validate provider audio as mono 24 kHz PCM16 and return it unchanged.
/// JSON error bodies, container formats, silence and odd byte counts fail.
pub fn provider_pcm(content_type: &str, bytes: &[u8]) -> TtsResult<Vec<u8>> {
    if !pcm_content_type(content_type) {
        return fail("The provider did not return PCM audio.");
    }
    if bytes.len() > MAX_SPEECH_BYTES {
        return fail("Speech output exceeded two minutes.");
    }
    if looks_like_json(bytes) {
        return fail("The provider returned an error instead of PCM audio.");
    }
    if bytes.len() >= 4
        && (bytes.starts_with(b"RIFF")
            || bytes.starts_with(b"OggS")
            || bytes.starts_with(b"ID3")
            || bytes.starts_with(b"fLaC"))
    {
        return fail("The provider returned an unsupported audio format.");
    }
    if bytes.is_empty() || bytes.len() % 2 != 0 {
        return fail("The provider returned empty or incomplete audio.");
    }
    if bytes.iter().all(|byte| *byte == 0) {
        return fail("Only silence received. Try another voice or model.");
    }
    Ok(bytes.to_vec())
}

/// Split PCM into whole 20 ms (960 byte) frames plus a remainder.
pub fn pcm_frames(pcm: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    let mut rest = pcm;
    while rest.len() >= 960 {
        frames.push(&rest[..960]);
        rest = &rest[960..];
    }
    if !rest.is_empty() {
        frames.push(rest);
    }
    frames
}

/// Actionable message for a provider HTTP status.
pub fn provider_error(status: u16) -> &'static str {
    match status {
        401 | 403 => "Check the API key and account permissions.",
        402 | 429 => "Check your quota and rate limits.",
        400 | 404 | 422 => "Check the voice ID and model.",
        _ => "The speech service is unavailable.",
    }
}

fn encode_uri_component(value: &str) -> String {
    let mut out = String::new();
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

fn provider_request(
    provider: SpeechProvider,
    profile: &ApiVoice,
    key: &str,
    text: &str,
) -> (String, Vec<(String, String)>, Value) {
    match provider {
        SpeechProvider::Fish => (
            "https://api.fish.audio/v1/tts".to_string(),
            vec![
                ("content-type".to_string(), "application/json".to_string()),
                (
                    "authorization".to_string(),
                    format!("Bearer {key}"),
                ),
            ],
            json!({
                "text": text,
                "reference_id": profile.voice,
                "format": "pcm",
                "sample_rate": 24_000,
            }),
        ),
        SpeechProvider::ElevenLabs => (
            format!(
                "https://api.elevenlabs.io/v1/text-to-speech/{}/stream?output_format=pcm_24000",
                encode_uri_component(&profile.voice)
            ),
            vec![
                ("content-type".to_string(), "application/json".to_string()),
                ("xi-api-key".to_string(), key.to_string()),
            ],
            json!({ "text": text, "model_id": profile.model }),
        ),
        SpeechProvider::OpenRouter => {
            // A blank voice selects the provider default; the field is then omitted.
            let mut body = Map::new();
            body.insert("model".into(), json!(profile.model));
            if !profile.voice.is_empty() {
                body.insert("voice".into(), json!(profile.voice));
            }
            body.insert("input".into(), json!(text));
            body.insert("response_format".into(), json!("pcm"));
            (
                "https://openrouter.ai/api/v1/audio/speech".to_string(),
                vec![
                    ("content-type".to_string(), "application/json".to_string()),
                    (
                        "authorization".to_string(),
                        format!("Bearer {key}"),
                    ),
                ],
                Value::Object(body),
            )
        }
    }
}

/// A prepared HTTP request. Tests replace the transport to stay offline.
#[derive(Clone, Debug)]
pub struct ApiRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
}

/// Provider reply reduced to what the speech path needs.
#[derive(Clone, Debug)]
pub struct ApiResponse {
    pub status: u16,
    pub content_type: String,
    pub sample_rate_hint: Option<u32>,
    pub body: Vec<u8>,
}

#[async_trait]
pub trait SpeechHttp: Send + Sync {
    async fn send(&self, request: ApiRequest) -> TtsResult<ApiResponse>;
}

/// Default transport: reqwest, redirects disabled, per-request timeout.
#[derive(Clone)]
pub struct ReqwestHttp {
    client: reqwest::Client,
}

impl Default for ReqwestHttp {
    fn default() -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }
}

#[async_trait]
impl SpeechHttp for ReqwestHttp {
    async fn send(&self, request: ApiRequest) -> TtsResult<ApiResponse> {
        let method = if request.method.eq_ignore_ascii_case("GET") {
            reqwest::Method::GET
        } else {
            reqwest::Method::POST
        };
        let mut builder = self
            .client
            .request(method, &request.url)
            .timeout(request.timeout);
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let mut response = builder.send().await.map_err(|error| {
            TtsError::new(if error.is_timeout() {
                ERR_TIMEOUT
            } else {
                ERR_CONNECTION
            })
        })?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string();
        let sample_rate_hint = response
            .headers()
            .get("x-audio-sample-rate")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u32>().ok());
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            TtsError::new(if error.is_timeout() {
                ERR_TIMEOUT
            } else {
                ERR_CONNECTION
            })
        })? {
            if body.len() + chunk.len() > MAX_HTTP_BODY_BYTES {
                return fail("Speech output exceeded two minutes.");
            }
            body.extend_from_slice(&chunk);
        }
        Ok(ApiResponse {
            status,
            content_type,
            sample_rate_hint,
            body,
        })
    }
}

/// Hook for providers that answer with a container format. Implementations
/// must return mono 24 kHz signed 16-bit PCM; [`provider_pcm`] remains the
/// default for raw PCM providers.
pub trait AudioDecoder: Send + Sync {
    fn decode(&self, mime: &str, bytes: &[u8]) -> TtsResult<Vec<u8>>;
}

/// Most recent speech failure, used by the UI and the cascade.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechAlert {
    pub id: String,
    pub message: String,
    pub at: i64,
}

struct SpeechApis {
    keys: BTreeMap<String, String>,
    revision: BTreeMap<String, u64>,
    error: Option<SpeechAlert>,
    catalogs: Mutex<BTreeMap<String, Value>>,
    /// Provider voice id → existing sample URL. Memory only, never saved.
    samples: Mutex<BTreeMap<String, BTreeMap<String, String>>>,
}

impl SpeechApis {
    fn new(keys: &BTreeMap<String, String>) -> Self {
        let keys = keys
            .iter()
            .filter_map(|(name, value)| {
                let value = value.trim();
                if value.is_empty() {
                    None
                } else {
                    Some((name.clone(), value.to_string()))
                }
            })
            .collect();
        Self {
            keys,
            revision: BTreeMap::new(),
            error: None,
            catalogs: Mutex::new(BTreeMap::new()),
            samples: Mutex::new(BTreeMap::new()),
        }
    }

    fn key(&self, provider: SpeechProvider) -> Option<String> {
        self.keys
            .get(provider.key_name())
            .filter(|value| !value.is_empty())
            .cloned()
    }

    fn configured(&self, provider: SpeechProvider) -> bool {
        self.key(provider).is_some()
    }

    fn notify(&mut self, id: &str, message: &str) {
        let now = now_ms();
        let replace = self
            .error
            .as_ref()
            .map(|error| error.message != message || now - error.at > 15_000)
            .unwrap_or(true);
        if replace {
            self.error = Some(SpeechAlert {
                id: id.to_string(),
                message: message.to_string(),
                at: now,
            });
        }
    }

    fn profile(
        &self,
        provider: SpeechProvider,
        settings: Option<&ApiVoice>,
        data_dir: &Path,
    ) -> TtsResult<ApiVoice> {
        let voice = settings
            .map(|settings| settings.voice.trim().to_string())
            .unwrap_or_default();
        let model = settings
            .map(|settings| settings.model.trim().to_string())
            .unwrap_or_default();
        let models = self.models(provider, data_dir);
        if !models.iter().any(|candidate| candidate == &model) {
            return fail("Choose a supported speech API model.");
        }
        if provider == SpeechProvider::OpenRouter {
            let catalog = self.cached_catalog(provider, data_dir);
            let unavailable = catalog
                .as_ref()
                .and_then(|catalog| catalog.get("unavailable"))
                .and_then(|unavailable| unavailable.get(&model))
                .is_some();
            if unavailable || model.ends_with(BATCH_SPEECH_SUFFIX) {
                return fail("This model is unavailable for live speech.");
            }
            let default_voice = catalog
                .as_ref()
                .and_then(|catalog| catalog.get("defaults"))
                .and_then(Value::as_array)
                .is_some_and(|defaults| {
                    defaults
                        .iter()
                        .any(|value| value.as_str() == Some(model.as_str()))
                });
            if default_voice {
                if voice.is_empty()
                    || (model.starts_with("fish-audio/")
                        && fish_default_voice(&voice)
                        && !self.keys.values().any(|key| key == &voice))
                {
                    return Ok(ApiVoice { model, voice });
                }
                return fail(
                    "Clear the voice field to use the provider default, or select a valid Fish Audio voice ID.",
                );
            }
            let known = catalog
                .as_ref()
                .and_then(|catalog| catalog.get("voices"))
                .and_then(Value::as_array)
                .map(|voices| {
                    voices.iter().any(|candidate| {
                        candidate.get("model").and_then(Value::as_str) == Some(model.as_str())
                            && candidate.get("id").and_then(Value::as_str) == Some(voice.as_str())
                    })
                })
                .unwrap_or(false);
            if !known || self.keys.values().any(|key| key == &voice) {
                return fail("Fetch OpenRouter voices and select one for this model.");
            }
            return Ok(ApiVoice { model, voice });
        }
        if !valid_voice_id(&voice)
            || secret_prefix(&voice)
            || self.keys.values().any(|key| key == &voice)
        {
            return fail("Enter a provider voice ID. Enter keys in Settings → API keys.");
        }
        Ok(ApiVoice { model, voice })
    }

    fn issue(
        &self,
        provider: SpeechProvider,
        settings: Option<&ApiVoice>,
        data_dir: &Path,
    ) -> String {
        if !self.configured(provider) {
            return format!(
                "Add your key in Settings → API keys ({}).",
                provider.key_name()
            );
        }
        match self.profile(provider, settings, data_dir) {
            Ok(_) => String::new(),
            Err(error) => error.message().to_string(),
        }
    }

    fn models(&self, provider: SpeechProvider, data_dir: &Path) -> Vec<String> {
        let fetched = self.catalog_models(provider, data_dir);
        if provider == SpeechProvider::OpenRouter && !fetched.is_empty() {
            return fetched;
        }
        let mut models = fetched;
        for builtin in provider.builtin_models() {
            if !models.iter().any(|model| model == builtin) {
                models.push((*builtin).to_string());
            }
        }
        models
    }

    fn catalog_models(&self, provider: SpeechProvider, data_dir: &Path) -> Vec<String> {
        self.cached_catalog(provider, data_dir)
            .as_ref()
            .and_then(|catalog| catalog.get("models"))
            .and_then(Value::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn catalog_key(&self, provider: SpeechProvider) -> Option<String> {
        if provider == SpeechProvider::OpenRouter {
            Some(PUBLIC_CATALOG_KEY.to_string())
        } else {
            self.key(provider)
        }
    }

    fn cached_catalog(&self, provider: SpeechProvider, data_dir: &Path) -> Option<Value> {
        if let Some(value) = lock(&self.catalogs).get(provider.id()).cloned() {
            return Some(value);
        }
        let key = self.catalog_key(provider)?;
        let value = read_catalog_file(data_dir, provider, &key)?;
        lock(&self.catalogs).insert(provider.id().to_string(), value.clone());
        Some(value)
    }

    fn store_catalog(&self, provider: SpeechProvider, value: &Value) {
        lock(&self.catalogs).insert(provider.id().to_string(), value.clone());
    }

    fn forget_catalog(&self, provider: SpeechProvider, data_dir: &Path) {
        lock(&self.catalogs).remove(provider.id());
        lock(&self.samples).remove(provider.id());
        let _ = std::fs::remove_file(catalog_path(data_dir, provider));
    }

    /// Replace the in-memory sample URLs for one provider.
    fn remember_samples(&self, provider: SpeechProvider, samples: BTreeMap<String, String>) {
        lock(&self.samples).insert(provider.id().to_string(), samples);
    }

    fn sample(&self, provider: SpeechProvider, voice: &str) -> Option<String> {
        lock(&self.samples)
            .get(provider.id())
            .and_then(|samples| samples.get(voice))
            .cloned()
    }

    fn forget_sample(&self, provider: SpeechProvider, voice: &str) {
        if let Some(samples) = lock(&self.samples).get_mut(provider.id()) {
            samples.remove(voice);
        }
    }

    fn replace_key(&mut self, provider: SpeechProvider, value: &str, data_dir: &Path) {
        let value = value.trim();
        if self.keys.get(provider.key_name()).map(String::as_str) != Some(value) {
            if provider != SpeechProvider::OpenRouter {
                self.forget_catalog(provider, data_dir);
            }
            *self
                .revision
                .entry(provider.id().to_string())
                .or_insert(0) += 1;
        }
        if value.is_empty() {
            self.keys.remove(provider.key_name());
        } else {
            self.keys
                .insert(provider.key_name().to_string(), value.to_string());
        }
    }
}

fn secret_prefix(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.starts_with("sk-") || lower.starts_with("sk_")
}

fn valid_voice_id(value: &str) -> bool {
    let length = char_len(value);
    (1..=40).contains(&length)
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        && !secret_prefix(value)
}

fn valid_model_id(value: &str) -> bool {
    let length = char_len(value);
    (1..=64).contains(&length)
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        && !secret_prefix(value)
}

fn valid_router_model(value: &str) -> bool {
    router_model_id(value)
}

fn valid_router_voice(value: &str) -> bool {
    let length = char_len(value);
    (1..=128).contains(&length)
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '-'))
        && !secret_prefix(value)
}

/// Decode an existing provider sample with FFmpeg: at most 8 seconds of mono
/// 24 kHz signed 16-bit PCM, no inherited credentials, no network protocols.
async fn preview_pcm(ffmpeg: &str, format: &str, audio: &[u8]) -> TtsResult<Vec<u8>> {
    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-protocol_whitelist",
            "pipe",
            "-f",
            format,
            "-i",
            "pipe:0",
            "-vn",
            "-t",
            "8",
            "-ac",
            "1",
            "-ar",
            "24000",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command.env_clear();
    for (key, value) in safe_worker_env() {
        command.env(key, value);
    }
    let mut child = command
        .spawn()
        .map_err(|_| TtsError::new("Cannot decode preview."))?;
    let Some(mut stdin) = child.stdin.take() else {
        return fail("Cannot decode preview.");
    };
    let Some(mut stdout) = child.stdout.take() else {
        return fail("Cannot decode preview.");
    };
    let audio = audio.to_vec();
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(&audio).await;
        let _ = stdin.shutdown().await;
    });
    // Read and write concurrently so a full stdout pipe cannot block FFmpeg.
    let read = tokio::time::timeout(Duration::from_secs(4), async {
        let mut pcm = Vec::new();
        stdout.read_to_end(&mut pcm).await.map(|_| pcm)
    })
    .await;
    let status = tokio::time::timeout(Duration::from_secs(4), child.wait()).await;
    let _ = writer.await;
    let pcm = match read {
        Ok(Ok(pcm)) => pcm,
        _ => return fail("Cannot decode preview."),
    };
    if !matches!(status, Ok(Ok(status)) if status.success())
        || pcm.len() < 2
        || pcm.len() > 384_000
        || pcm.len() % 2 != 0
    {
        return fail("Cannot decode preview.");
    }
    Ok(pcm)
}

/// A saved catalog is served directly only when it carries what the picker
/// needs: every provider must have been fetched with preview support, and
/// OpenRouter must have priced defaults from the merged feeds.
fn catalog_is_current(provider: SpeechProvider, catalog: &Value) -> bool {
    if provider == SpeechProvider::OpenRouter {
        let priced = catalog
            .get("pricesUpdated")
            .and_then(Value::as_f64)
            .is_some_and(|at| at != 0.0);
        priced && catalog.get("defaults").is_some()
    } else {
        catalog.get("previewSupport").and_then(Value::as_bool) == Some(true)
    }
}

fn catalog_path(data_dir: &Path, provider: SpeechProvider) -> PathBuf {
    data_dir.join(format!("voices-{}.json", provider.id()))
}

fn key_stamp(key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"kiku-voice-list\0");
    hasher.update(key.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn read_catalog_file(data_dir: &Path, provider: SpeechProvider, key: &str) -> Option<Value> {
    let text = std::fs::read_to_string(catalog_path(data_dir, provider)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    if value.get("version").and_then(Value::as_u64) != Some(1) {
        return None;
    }
    let stamp = key_stamp(key);
    if value.get("account").and_then(Value::as_str) != Some(stamp.as_str()) {
        return None;
    }
    let voices = value.get("voices")?.as_array()?;
    let valid = voices.iter().all(|entry| {
        let name = entry.get("name").and_then(Value::as_str).unwrap_or("");
        let id = entry.get("id").and_then(Value::as_str).unwrap_or("");
        !name.is_empty()
            && if provider == SpeechProvider::OpenRouter {
                valid_router_voice(id)
            } else {
                valid_voice_id(id)
            }
    });
    if !valid {
        return None;
    }
    let models = value.get("models")?.as_array()?;
    let valid_models = models.iter().all(|model| {
        model.as_str().is_some_and(|model| {
            if provider == SpeechProvider::OpenRouter {
                valid_router_model(model)
            } else {
                valid_model_id(model)
            }
        })
    });
    if !valid_models {
        return None;
    }
    let mut object = value.as_object()?.clone();
    object.remove("version");
    object.remove("account");
    Some(Value::Object(object))
}

fn write_catalog_file(
    data_dir: &Path,
    provider: SpeechProvider,
    key: &str,
    data: &Value,
) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let mut object = data.as_object().cloned().unwrap_or_default();
    object.remove("error");
    object.remove("warning");
    object.insert("version".into(), json!(1));
    object.insert("account".into(), json!(key_stamp(key)));
    let text = serde_json::to_string(&Value::Object(object)).map_err(std::io::Error::other)?;
    let path = catalog_path(data_dir, provider);
    let temporary = data_dir.join(format!(
        "voices-{}.{}.tmp",
        provider.id(),
        Uuid::new_v4()
    ));
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, &path)
}

async fn catalog_get(
    http: &Arc<dyn SpeechHttp>,
    url: String,
    headers: Vec<(String, String)>,
    optional: bool,
    timeout: Duration,
) -> Result<Option<Value>, String> {
    let response = http
        .send(ApiRequest {
            method: "GET",
            url,
            headers,
            body: None,
            timeout,
        })
        .await
        .map_err(|_| "Could not reach the provider. Check your connection.".to_string())?;
    if !(200..300).contains(&response.status) {
        if optional && response.status == 403 {
            return Ok(None);
        }
        return Err(format!(
            "HTTP {}. {}",
            response.status,
            provider_error(response.status)
        ));
    }
    serde_json::from_slice::<Value>(&response.body)
        .map(Some)
        .map_err(|_| "The provider returned an invalid catalog.".to_string())
}

/// Add one provider voice, keeping only picker fields.
///
/// A voice is marked `preview: true` when its item carries a trusted existing
/// sample URL. The URL stays in memory and is never written to the manifest.
#[allow(clippy::too_many_arguments)]
fn add_catalog_voice(
    out: &mut Vec<Value>,
    index: &mut BTreeMap<String, usize>,
    samples: &mut BTreeMap<String, String>,
    provider: SpeechProvider,
    item: &Value,
    id: &str,
    name: &str,
    group: &str,
    key: &str,
    model: Option<&str>,
) {
    let sample = sample_url(provider.id(), item);
    if !valid_voice_id(id) || id == key || name.contains(key) || SECRET_LIKE.is_match(name) {
        return;
    }
    let cleaned = CONTROL_CHARS.replace_all(name, " ").trim().to_string();
    let dedupe = match model {
        Some(model) => format!("{model}/{id}"),
        None => id.to_string(),
    };
    let position = match index.get(&dedupe).copied() {
        Some(position) => Some(position),
        None => {
            if cleaned.is_empty() {
                None
            } else {
                let mut entry = Map::new();
                entry.insert("id".into(), json!(id));
                entry.insert("name".into(), json!(truncate_chars(&cleaned, MAX_CATALOG_NAME_CHARS)));
                entry.insert("group".into(), json!(group));
                if let Some(model) = model {
                    entry.insert("model".into(), json!(model));
                }
                out.push(Value::Object(entry));
                index.insert(dedupe, out.len() - 1);
                Some(out.len() - 1)
            }
        }
    };
    if let (Some(position), Some(url)) = (position, sample)
        && !samples.contains_key(id)
    {
        out[position]["preview"] = json!(true);
        samples.insert(id.to_string(), url);
    }
}

fn dedupe_models(models: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    models
        .into_iter()
        .filter(|model| seen.insert(model.clone()))
        .collect()
}

/// One provider voice fetch.
///
/// `extra` carries the OpenRouter review metadata: `prices`, `defaults`,
/// `unavailable` and `pricesUpdated`. `samples` maps a voice id to an existing
/// sample URL and never leaves memory.
struct CatalogFetch {
    voices: Vec<Value>,
    models: Vec<String>,
    limited: bool,
    warning: Option<String>,
    extra: Map<String, Value>,
    /// Both OpenRouter feeds failed; the saved catalog must stay untouched.
    reuse_cached: bool,
    samples: BTreeMap<String, String>,
}

impl CatalogFetch {
    fn new() -> Self {
        Self {
            voices: Vec::new(),
            models: Vec::new(),
            limited: false,
            warning: None,
            extra: Map::new(),
            reuse_cached: false,
            samples: BTreeMap::new(),
        }
    }
}

async fn fetch_fish_catalog(
    key: &str,
    http: &Arc<dyn SpeechHttp>,
) -> Result<CatalogFetch, String> {
    let mut fetch = CatalogFetch::new();
    let mut index = BTreeMap::new();
    let mut limited = false;
    for own in [true, false] {
        let mut page = 1u32;
        loop {
            if page > 100 {
                limited = true;
                break;
            }
            let url = format!(
                "https://api.fish.audio/model?page_size=100&page_number={page}{}",
                if own { "&self=true" } else { "" }
            );
            let Some(data) = catalog_get(
                http,
                url,
                vec![(
                    "authorization".to_string(),
                    format!("Bearer {key}"),
                )],
                false,
                Duration::from_secs(15),
            )
            .await?
            else {
                break;
            };
            let Some(items) = data.get("items").and_then(Value::as_array) else {
                return Err("Invalid voice list.".to_string());
            };
            for item in items {
                let taken_down = item
                    .get("dmca_taken_down")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let state = item.get("state").and_then(Value::as_str);
                let usable = !taken_down
                    && (state.is_none() || matches!(state, Some("trained") | Some("ready")));
                if !usable {
                    continue;
                }
                let id = item.get("_id").and_then(Value::as_str).unwrap_or("");
                let title = item.get("title").and_then(Value::as_str).unwrap_or("");
                add_catalog_voice(
                    &mut fetch.voices,
                    &mut index,
                    &mut fetch.samples,
                    SpeechProvider::Fish,
                    item,
                    id,
                    title,
                    if own { "Mine" } else { "Public" },
                    key,
                    None,
                );
            }
            limited |= data
                .get("window_limited")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let has_more = data.get("has_more").and_then(Value::as_bool);
            let upper = data
                .get("accessible_upper_bound")
                .and_then(Value::as_f64)
                .or_else(|| data.get("total").and_then(Value::as_f64));
            if items.is_empty() || has_more == Some(false) {
                break;
            }
            if let Some(upper) = upper {
                if page as f64 * 100.0 >= upper {
                    break;
                }
            }
            if has_more != Some(true) && items.len() < 100 {
                break;
            }
            page += 1;
        }
    }
    if fetch.voices.is_empty() {
        return Err("No voices returned. Check your library and read permissions.".to_string());
    }
    fetch.models = SpeechProvider::Fish
        .builtin_models()
        .iter()
        .map(|model| (*model).to_string())
        .collect();
    fetch.limited = limited;
    Ok(fetch)
}

async fn fetch_eleven_catalog(
    key: &str,
    http: &Arc<dyn SpeechHttp>,
) -> Result<CatalogFetch, String> {
    let mut fetch = CatalogFetch::new();
    let mut index = BTreeMap::new();
    let mut limited = false;
    fetch.models = SpeechProvider::ElevenLabs
        .builtin_models()
        .iter()
        .map(|model| (*model).to_string())
        .collect();
    let engines = catalog_get(
        http,
        "https://api.elevenlabs.io/v1/models".to_string(),
        vec![("xi-api-key".to_string(), key.to_string())],
        true,
        Duration::from_secs(15),
    )
    .await?;
    if let Some(engines) = engines {
        let Some(list) = engines.as_array() else {
            return Err("Invalid model list.".to_string());
        };
        let usable: Vec<String> = list
            .iter()
            .filter(|model| {
                model
                    .get("can_do_text_to_speech")
                    .and_then(Value::as_bool)
                    == Some(true)
                    && model
                        .get("model_id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| valid_model_id(id) && id != key)
            })
            .filter_map(|model| {
                model
                    .get("model_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        if usable.is_empty() {
            fetch.warning = Some(
                "ElevenLabs · No speech models returned. Check model read access. Using built-in choices."
                    .to_string(),
            );
        } else {
            fetch.models = dedupe_models(usable);
        }
    }
    let mut next = String::new();
    for page in 0..100 {
        let url = format!(
            "https://api.elevenlabs.io/v2/voices?page_size=100{}",
            if next.is_empty() {
                String::new()
            } else {
                format!("&next_page_token={}", encode_uri_component(&next))
            }
        );
        let data = catalog_get(
            http,
            url,
            vec![("xi-api-key".to_string(), key.to_string())],
            false,
            Duration::from_secs(15),
        )
        .await?
        .ok_or_else(|| "Invalid voice list.".to_string())?;
        let Some(list) = data.get("voices").and_then(Value::as_array) else {
            return Err("Invalid voice list.".to_string());
        };
        for voice in list {
            let id = voice.get("voice_id").and_then(Value::as_str).unwrap_or("");
            let name = voice.get("name").and_then(Value::as_str).unwrap_or("");
            let group = if voice.get("category").and_then(Value::as_str) == Some("premade") {
                "Default"
            } else {
                "Library"
            };
            add_catalog_voice(
                &mut fetch.voices,
                &mut index,
                &mut fetch.samples,
                SpeechProvider::ElevenLabs,
                voice,
                id,
                name,
                group,
                key,
                None,
            );
        }
        if data.get("has_more").and_then(Value::as_bool) != Some(true) {
            break;
        }
        let token = data
            .get("next_page_token")
            .and_then(Value::as_str)
            .unwrap_or("");
        if token.is_empty() || token == next {
            limited = true;
            break;
        }
        next = token.to_string();
        if page == 99 {
            limited = true;
        }
    }
    if fetch.voices.is_empty() {
        return Err("No voices returned. Check your library and read permissions.".to_string());
    }
    fetch.limited = limited;
    Ok(fetch)
}

/// Offline batch variants on the public model page; absent from both API feeds.
static BATCH_MODEL_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)https://openrouter\.ai/([a-z0-9._-]+/[a-z0-9._-]+:batch)")
        .expect("batch model link pattern")
});

fn push_router_voices(
    out: &mut Vec<Value>,
    seen: &mut BTreeSet<String>,
    model: &str,
    values: Option<&[Value]>,
) {
    let Some(values) = values else {
        return;
    };
    for voice in values {
        let Some(voice_id) = voice.as_str() else {
            continue;
        };
        if !valid_router_voice(voice_id) || !seen.insert(format!("{model}/{voice_id}")) {
            continue;
        }
        out.push(json!({
            "id": voice_id,
            "name": voice_id,
            "model": model,
            "group": model.split('/').next().unwrap_or(""),
        }));
    }
}

fn router_parameters(row: &Value) -> Option<&Value> {
    row.get("output_modalities")
        .and_then(Value::as_array)
        .and_then(|modalities| {
            modalities
                .iter()
                .find(|item| item.get("type").and_then(Value::as_str) == Some("speech"))
        })
        .and_then(|speech| speech.get("supported_parameters"))
}

fn router_supports_pcm(parameters: &Value) -> bool {
    parameters
        .get("response_format")
        .and_then(|format| format.get("values"))
        .and_then(Value::as_array)
        .is_some_and(|values| values.iter().any(|value| value.as_str() == Some("pcm")))
}

fn router_parameter_voices(parameters: &Value) -> Option<&[Value]> {
    parameters
        .get("voice")
        .and_then(|voice| voice.get("values"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
}

/// OpenRouter discovery merges both public feeds.
///
/// The parameter endpoint omits free routes; the model endpoint includes them
/// and advertises voices separately, sometimes as `null`. Models without a
/// compatible voice are either provider defaults or unavailable for live calls.
async fn fetch_openrouter_catalog(
    http: &Arc<dyn SpeechHttp>,
    cached: Option<&Value>,
) -> Result<CatalogFetch, String> {
    let mut reason = "Could not reach the provider. Check your connection.".to_string();
    fn data_of(value: Option<Value>) -> Option<Vec<Value>> {
        value
            .and_then(|value| value.get("data").cloned())
            .and_then(|data| data.as_array().cloned())
    }
    let mut speech = None;
    let mut feed = None;
    match catalog_get(
        http,
        "https://openrouter.ai/api/v1/audio/speech/models".to_string(),
        Vec::new(),
        false,
        Duration::from_secs(15),
    )
    .await
    {
        Ok(value) => speech = data_of(value),
        Err(error) => reason = error,
    }
    match catalog_get(
        http,
        "https://openrouter.ai/api/v1/models?output_modalities=speech".to_string(),
        Vec::new(),
        false,
        Duration::from_secs(15),
    )
    .await
    {
        Ok(value) => feed = data_of(value),
        Err(error) => reason = error,
    }
    if speech.is_none() && feed.is_none() {
        return Err(reason);
    }
    if cached.and_then(|cached| cached.get("defaults")).is_some()
        && (feed.as_ref().is_none_or(|feed| feed.is_empty())
            || speech.as_ref().is_none_or(|speech| speech.is_empty()))
    {
        let mut fetch = CatalogFetch::new();
        fetch.reuse_cached = true;
        fetch.warning = Some(
            "OpenRouter · A feed is unavailable. Showing saved estimates and models.".to_string(),
        );
        return Ok(fetch);
    }

    let mut voices: Vec<Value> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut discovered = BTreeSet::new();
    let mut blocked = BTreeSet::new();
    let mut prices = Map::new();

    for model in speech.iter().flatten() {
        let Some(id) = model.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !valid_router_model(id) {
            continue;
        }
        let Some(parameters) = router_parameters(model) else {
            continue;
        };
        if !router_supports_pcm(parameters) {
            blocked.insert(id.to_string());
            continue;
        }
        discovered.insert(id.to_string());
        push_router_voices(&mut voices, &mut seen, id, router_parameter_voices(parameters));
        for endpoint in model.get("endpoints").and_then(Value::as_array).into_iter().flatten() {
            let Some(spec) = router_parameters(endpoint) else {
                continue;
            };
            if router_supports_pcm(spec) {
                push_router_voices(&mut voices, &mut seen, id, router_parameter_voices(spec));
            }
        }
    }

    for model in feed.iter().flatten() {
        let Some(id) = model.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !valid_router_model(id) || blocked.contains(id) {
            continue;
        }
        let speech_architecture = model
            .get("architecture")
            .and_then(|architecture| architecture.get("output_modalities"))
            .and_then(Value::as_array)
            .is_some_and(|modalities| {
                modalities.iter().any(|value| value.as_str() == Some("speech"))
            });
        let live_endpoint = model
            .get("endpoints")
            .and_then(Value::as_array)
            .is_some_and(|endpoints| {
                endpoints
                    .iter()
                    .any(|value| value.as_str() == Some("/api/v1/audio/speech"))
            });
        if !discovered.contains(id) && !speech_architecture && !live_endpoint {
            continue;
        }
        discovered.insert(id.to_string());
        push_router_voices(
            &mut voices,
            &mut seen,
            id,
            model.get("supported_voices").and_then(Value::as_array).map(Vec::as_slice),
        );
        let pricing = model.get("pricing").cloned().unwrap_or(Value::Null);
        if let Some(rate) = speech_price(id, &pricing) {
            prices.insert(id.to_string(), rate);
        }
    }

    if discovered.iter().any(|id| id.starts_with("google/"))
        && let Ok(response) = http
            .send(ApiRequest {
                method: "GET",
                url: "https://openrouter.ai/models?output_modalities=speech".to_string(),
                headers: vec![("accept".to_string(), "text/markdown".to_string())],
                body: None,
                timeout: Duration::from_millis(4_500),
            })
            .await
        && (200..300).contains(&response.status)
        && response.content_type.contains("text/markdown")
    {
        let page = String::from_utf8_lossy(&response.body);
        for captures in BATCH_MODEL_LINK.captures_iter(&page) {
            let id = &captures[1];
            if valid_router_model(id)
                && let Some(live) = id.strip_suffix(BATCH_SPEECH_SUFFIX)
                && discovered.contains(live)
            {
                discovered.insert(id.to_string());
            }
        }
    }

    if discovered.is_empty() {
        return Err("No speech models returned.".to_string());
    }
    let named: BTreeSet<&str> = voices
        .iter()
        .filter_map(|voice| voice.get("model").and_then(Value::as_str))
        .collect();
    let mut defaults: Vec<Value> = Vec::new();
    let mut unavailable = Map::new();
    for id in &discovered {
        let has_voice = named.contains(id.as_str());
        match openrouter_unavailable_reason(id, has_voice) {
            Some(why) => {
                unavailable.insert(id.clone(), json!(why));
            }
            None if !has_voice => defaults.push(json!(id)),
            None => {}
        }
    }
    let mut extra = Map::new();
    extra.insert("defaults".into(), Value::Array(defaults));
    extra.insert("unavailable".into(), Value::Object(unavailable));
    extra.insert("pricesUpdated".into(), json!(now_ms()));
    let mut warning = None;
    if prices.is_empty() {
        let saved = cached
            .and_then(|cached| cached.get("prices"))
            .and_then(Value::as_object);
        let mut reused = Map::new();
        for id in &discovered {
            if let Some(rate) = saved.and_then(|saved| saved.get(id)) {
                reused.insert(id.clone(), rate.clone());
            }
        }
        let saved_at = cached
            .and_then(|cached| cached.get("pricesUpdated"))
            .cloned()
            .unwrap_or(json!(0));
        extra.insert("prices".into(), Value::Object(reused.clone()));
        extra.insert("pricesUpdated".into(), saved_at);
        extra.insert("pricesStale".into(), json!(true));
        warning = Some(format!(
            "OpenRouter · Could not refresh prices. {}",
            if reused.is_empty() {
                "Models and voices are still available."
            } else {
                "Showing saved estimates."
            }
        ));
    } else {
        extra.insert("prices".into(), Value::Object(prices));
    }
    Ok(CatalogFetch {
        voices,
        models: discovered.into_iter().collect(),
        // OpenRouter has no page limit, matching the JS catalog.
        limited: false,
        warning,
        extra,
        reuse_cached: false,
        samples: BTreeMap::new(),
    })
}

async fn fetch_catalog(
    provider: SpeechProvider,
    key: &str,
    http: &Arc<dyn SpeechHttp>,
    cached: Option<&Value>,
) -> Result<CatalogFetch, String> {
    match provider {
        SpeechProvider::Fish => fetch_fish_catalog(key, http).await,
        SpeechProvider::ElevenLabs => fetch_eleven_catalog(key, http).await,
        SpeechProvider::OpenRouter => fetch_openrouter_catalog(http, cached).await,
    }
}

/// Process start recipe for a local voice worker.
#[derive(Clone, Debug)]
pub struct WorkerSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[async_trait]
pub trait WorkerProcess: Send + Sync {
    async fn write_line(&mut self, line: &str) -> TtsResult<()>;
    async fn read_line(&mut self) -> Option<String>;
    fn stderr_tail(&self) -> String;
    fn kill(&mut self);
}

#[async_trait]
pub trait WorkerSpawner: Send + Sync {
    async fn spawn(&self, spec: &WorkerSpec) -> TtsResult<Box<dyn WorkerProcess>>;
}

/// Default worker factory: `tokio::process` with a filtered environment.
pub struct ProcessSpawner;

#[async_trait]
impl WorkerSpawner for ProcessSpawner {
    async fn spawn(&self, spec: &WorkerSpec) -> TtsResult<Box<dyn WorkerProcess>> {
        let mut command = tokio::process::Command::new(&spec.program);
        command
            .args(&spec.args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        command.env_clear();
        for (key, value) in safe_worker_env() {
            command.env(key, value);
        }
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        let mut child = command.spawn().map_err(|error| {
            TtsError::new(format!(
                "Voice worker failed to start: {}",
                truncate_chars(&error.to_string(), 200)
            ))
        })?;
        let stdin = child.stdin.take();
        let Some(stdout) = child.stdout.take() else {
            return fail("Voice worker failed to start.");
        };
        let tail = Arc::new(Mutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail = tail.clone();
            tokio::spawn(async move {
                let mut buffer = [0u8; 1024];
                loop {
                    match stderr.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            let mut guard = lock(&tail);
                            push_tail(&mut guard, &String::from_utf8_lossy(&buffer[..read]));
                        }
                    }
                }
            });
        }
        Ok(Box::new(TokioWorker {
            child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            tail,
        }))
    }
}

struct TokioWorker {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Lines<BufReader<ChildStdout>>,
    tail: Arc<Mutex<String>>,
}

#[async_trait]
impl WorkerProcess for TokioWorker {
    async fn write_line(&mut self, line: &str) -> TtsResult<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return fail("Voice worker stopped.");
        };
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|_| TtsError::new("Voice worker stopped."))?;
        stdin
            .write_all(b"\n")
            .await
            .map_err(|_| TtsError::new("Voice worker stopped."))?;
        stdin
            .flush()
            .await
            .map_err(|_| TtsError::new("Voice worker stopped."))
    }

    async fn read_line(&mut self) -> Option<String> {
        self.lines.next_line().await.ok().flatten()
    }

    fn stderr_tail(&self) -> String {
        lock(&self.tail).clone()
    }

    fn kill(&mut self) {
        let _ = self.child.start_kill();
    }
}

impl Drop for TokioWorker {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

struct Worker {
    model: String,
    device: Option<String>,
    drives: Option<u32>,
    request_id: u64,
    pending: Option<u64>,
    process: Box<dyn WorkerProcess>,
}

#[derive(Clone, Debug)]
enum WorkerKind {
    Generic,
    Fish { name: String },
}

fn vox_chunk(value: &Value, expected_seq: u64, bytes: usize) -> TtsResult<(Vec<u8>, usize)> {
    let sequence = value.get("seq").and_then(Value::as_u64);
    let rate = value.get("rate").and_then(Value::as_u64);
    if sequence != Some(expected_seq) || rate != Some(48_000) {
        return fail("Invalid VoxCPM2 audio stream.");
    }
    let Some(encoded) = value.get("pcm").and_then(Value::as_str) else {
        return fail("Invalid VoxCPM2 audio stream.");
    };
    let pcm = STANDARD
        .decode(encoded)
        .map_err(|_| TtsError::new("Invalid VoxCPM2 audio stream."))?;
    let total = bytes + pcm.len();
    if pcm.is_empty() || pcm.len() % 2 != 0 || total > 48_000 * 2 * 90 {
        return fail("Invalid VoxCPM2 audio stream.");
    }
    Ok((resample_pcm16(&pcm, 48_000, SAMPLE_RATE), total))
}

static SECRET_ENV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:token|secret|password|passwd|passphrase|api[_-]?key|access[_-]?key|private[_-]?key|credential|authorization)",
    )
    .expect("secret env pattern")
});

/// `safeChildEnv`: every inherited variable except credentials.
fn safe_worker_env() -> Vec<(String, String)> {
    std::env::vars()
        .filter(|(key, _)| !SECRET_ENV.is_match(key))
        .collect()
}

/// Fish Speech worker environment. Only local paths and offline flags.
fn drama_env(paths: &[PathBuf]) -> Vec<(String, String)> {
    let separator = if cfg!(windows) { ';' } else { ':' };
    let python_path = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(&separator.to_string());
    let triton_home = std::env::var("TRITON_HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            let base = std::env::var("LOCALAPPDATA")
                .ok()
                .or_else(|| std::env::var("USERPROFILE").ok())
                .or_else(|| std::env::var("HOME").ok())
                .unwrap_or_else(|| ".".to_string());
            Path::new(&base)
                .join("Kiku")
                .join("Drama3")
                .to_string_lossy()
                .into_owned()
        });
    let mut env = vec![
        ("PYTHONPATH".to_string(), python_path),
        ("PYTHONIOENCODING".to_string(), "utf-8".to_string()),
        ("PYTHONNOUSERSITE".to_string(), "1".to_string()),
        ("HF_HUB_OFFLINE".to_string(), "1".to_string()),
        ("FISH_DRAMA3_CUDA_GRAPH".to_string(), "0".to_string()),
        ("OMP_NUM_THREADS".to_string(), "4".to_string()),
        ("TRITON_HOME".to_string(), triton_home.clone()),
        (
            "TRITON_CACHE_DIR".to_string(),
            Path::new(&triton_home)
                .join("cache")
                .to_string_lossy()
                .into_owned(),
        ),
    ];
    for path in paths {
        let compiler = path
            .join("triton")
            .join("runtime")
            .join("tcc")
            .join("tcc.exe");
        let cuda = path.join("triton").join("backends").join("nvidia");
        if compiler.is_file() && cuda.is_dir() {
            env.push((
                "CC".to_string(),
                compiler.to_string_lossy().into_owned(),
            ));
            env.push((
                "CUDA_PATH".to_string(),
                cuda.to_string_lossy().into_owned(),
            ));
            break;
        }
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn row<'a>(view: &'a Value, id: &str) -> &'a Value {
        view.get("models")
            .and_then(Value::as_array)
            .and_then(|models| {
                models
                    .iter()
                    .find(|model| model.get("id").and_then(Value::as_str) == Some(id))
            })
            .unwrap_or_else(|| panic!("missing model {id}"))
    }

    fn piper_fixture(root: &Path) -> (PathBuf, PathBuf) {
        std::fs::create_dir_all(root.join("models").join("tts")).unwrap();
        std::fs::create_dir_all(root.join("setup")).unwrap();
        std::fs::write(root.join("models").join("tts").join("amy.onnx"), b"fixture").unwrap();
        std::fs::write(
            root.join("models").join("tts").join("amy.onnx.json"),
            b"{}",
        )
        .unwrap();
        std::fs::write(root.join("setup").join("piper_worker.py"), b"").unwrap();
        let python = root.join("python.exe");
        std::fs::write(&python, b"").unwrap();
        let exe = root.join("piper.exe");
        std::fs::write(&exe, b"").unwrap();
        (python, exe)
    }

    fn piper_config(root: &Path) -> (TtsConfig, PathBuf) {
        let (python, exe) = piper_fixture(root);
        (
            TtsConfig::new(root, root.join("data")).with_piper(
                exe.to_string_lossy().into_owned(),
                python.to_string_lossy().into_owned(),
            ),
            python,
        )
    }

    #[test]
    fn resamples_pcm16_like_the_javascript_runtime() {
        assert!(resample_pcm16(&[], 48_000, 24_000).is_empty());
        let same = vec![1u8, 0, 2, 0];
        assert_eq!(resample_pcm16(&same, 24_000, 24_000), same);

        let input = [0u8, 0, 232, 3]; // 0, 1000
        let up = resample_pcm16(&input, 24_000, 48_000);
        let values: Vec<i16> = up
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        assert_eq!(values, vec![0, 500, 1000, 1000]);

        let input: Vec<u8> = [0i16, 1000, 2000, 3000]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let down = resample_pcm16(&input, 48_000, 24_000);
        let values: Vec<i16> = down
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        assert_eq!(values, vec![0, 2000]);

        // Drama 3 returns 4096-byte chunks at 44.1 kHz.
        let chunk = vec![0u8; 4096];
        assert_eq!(
            resample_pcm16(&chunk, 44_100, SAMPLE_RATE).len(),
            2 * (2048.0 * 24_000.0 / 44_100.0_f64 + 0.5).floor() as usize
        );
    }

    #[test]
    fn piper_padding_matches_clause_rules() {
        let mut pcm = vec![0u8; 4800];
        pcm.extend(std::iter::repeat(8u8).take(960));
        pcm.extend(vec![0u8; 11520]);
        assert_eq!(piper_padding(&pcm, SAMPLE_RATE, 2, false), 3840);
        assert_eq!(piper_padding(&pcm, SAMPLE_RATE, 10, true), 6720);
        assert_eq!(piper_padding(&vec![0u8; 4800], SAMPLE_RATE, 2, false), 0);
        assert_eq!(piper_padding(&[], SAMPLE_RATE, 2, false), 0);

        let speech = pcm[4800..5760].to_vec();
        let tail = pcm[5760..].to_vec();
        let mut expected = vec![0u8; 960];
        expected.extend(speech);
        expected.extend(tail);
        assert_eq!(pcm[3840..], expected[..]);
    }

    #[test]
    fn defaults_to_amy_and_reports_honest_model_rows() {
        let dir = tempfile::tempdir().unwrap();
        let voices = TtsVoices::new(TtsConfig::new(dir.path(), dir.path().join("data")));
        assert_eq!(voices.state.model, "amy");
        assert!(!voices.uses_api());
        assert_eq!(voices.configuration_issue(), "");

        let view = voices.view();
        assert!(view.get("speechError").unwrap().is_null());
        assert_eq!(view.get("model").unwrap().as_str(), Some("amy"));
        assert_eq!(view.get("language").unwrap().as_str(), Some("auto"));
        assert!(view
            .get("references")
            .and_then(Value::as_array)
            .unwrap()
            .is_empty());

        let amy = row(&view, "amy");
        assert_eq!(amy.get("available").unwrap().as_bool(), Some(false));
        assert_eq!(amy.get("languages").unwrap(), &json!(["en"]));
        assert!(amy.get("referenceMinSeconds").unwrap().is_null());

        let fish = row(&view, "api-fish");
        assert_eq!(fish.get("reference").unwrap().as_bool(), Some(false));
        assert_eq!(
            fish.pointer("/api/keyName").and_then(Value::as_str),
            Some(FISH_KEY_NAME)
        );
        assert_eq!(
            fish.pointer("/api/configured").and_then(Value::as_bool),
            Some(false)
        );
        assert_eq!(fish.get("available").unwrap().as_bool(), Some(false));

        let chatter = row(&view, "chatterbox-turbo");
        assert_eq!(chatter.get("referenceMinSeconds").unwrap(), &json!(5));
        assert_eq!(chatter.get("referenceMaxSeconds").unwrap(), &json!(30));
        assert_eq!(
            chatter.get("transcriptRequired").unwrap().as_bool(),
            Some(false)
        );

        let drama = row(&view, "drama-3");
        assert_eq!(
            drama.pointer("/resources/freeVramMiB").unwrap(),
            &json!(9216)
        );
        assert_eq!(
            drama.pointer("/downloadId").and_then(Value::as_str),
            Some("tts-drama-3")
        );
    }

    #[test]
    fn selects_installed_piper_voice_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let (config, _) = piper_config(dir.path());
        let mut voices = TtsVoices::new(config.clone());
        assert!(voices.available("amy"));
        voices.select_model("amy").unwrap();
        assert_eq!(voices.state.model, "amy");
        assert!(voices.state_file().is_file());

        let mut restored = TtsVoices::new(config);
        assert_eq!(restored.state.model, "amy");
        assert!(restored.select_model("lessac").is_err());
        assert!(restored
            .select_model("lessac")
            .unwrap_err()
            .message()
            .contains("not installed"));
        assert!(restored.select_model("api-fish").is_err());
        assert!(restored.select_model("unknown").is_err());
        assert_eq!(restored.state.model, "amy");
    }

    #[test]
    fn api_selection_validates_profile_keys_and_redacts_view() {
        let dir = tempfile::tempdir().unwrap();
        let config = TtsConfig::new(dir.path(), dir.path().join("data"))
            .with_api_keys(key_map(&[(FISH_KEY_NAME, "fish-secret")]));
        let mut voices = TtsVoices::new(config);

        assert!(voices
            .select_api(SpeechProvider::Fish, "other", "demo-fish")
            .unwrap_err()
            .message()
            .contains("supported speech API model"));
        for voice in ["../bad", "sk_example", "", "fish-secret"] {
            assert!(voices
                .select_api(SpeechProvider::Fish, "s2-pro", voice)
                .is_err(), "{voice}");
        }
        assert!(voices
            .select_api(SpeechProvider::ElevenLabs, "eleven_flash_v2_5", "demo")
            .unwrap_err()
            .message()
            .contains(ELEVENLABS_KEY_NAME));

        voices
            .select_api(SpeechProvider::Fish, "s2-pro", "demo-fish")
            .unwrap();
        assert!(voices.uses_api());
        assert_eq!(
            voices
                .state
                .api_voices
                .get("api-fish")
                .unwrap()
                .voice,
            "demo-fish"
        );
        assert_eq!(voices.state.voice_id, "demo-fish");
        assert!(voices.reference("api-fish").is_none());
        assert!(!voices.is_piper("api-fish"));
        assert_eq!(voices.configuration_issue(), "");
        assert!(voices.select_test_voice("api-fish").is_ok());
        assert!(voices
            .select_test_voice("api-elevenlabs")
            .unwrap_err()
            .message()
            .contains("Activate"));

        let view = serde_json::to_string(&voices.view()).unwrap();
        assert!(!view.contains("fish-secret"));
        assert!(view.contains("demo-fish"));
        let mut restored = TtsVoices::new(
            TtsConfig::new(dir.path(), dir.path().join("data"))
                .with_api_keys(key_map(&[(FISH_KEY_NAME, "fish-secret")])),
        );
        assert_eq!(
            restored.state.api_voices.get("api-fish").unwrap().model,
            "s2-pro"
        );
        restored
            .select("api-fish", None)
            .expect("saved profile selects");
        assert_eq!(restored.state.voice_id, "demo-fish");
    }

    struct FakeHttp {
        response: Mutex<ApiResponse>,
        requests: Mutex<Vec<ApiRequest>>,
    }

    impl FakeHttp {
        fn new(status: u16, content_type: &str, body: Vec<u8>) -> Self {
            Self {
                response: Mutex::new(ApiResponse {
                    status,
                    content_type: content_type.to_string(),
                    sample_rate_hint: None,
                    body,
                }),
                requests: Mutex::new(Vec::new()),
            }
        }

        fn set(&self, status: u16, content_type: &str, body: Vec<u8>) {
            *lock(&self.response) = ApiResponse {
                status,
                content_type: content_type.to_string(),
                sample_rate_hint: None,
                body,
            };
        }

        fn requests(&self) -> Vec<ApiRequest> {
            lock(&self.requests).clone()
        }
    }

    #[async_trait]
    impl SpeechHttp for FakeHttp {
        async fn send(&self, request: ApiRequest) -> TtsResult<ApiResponse> {
            lock(&self.requests).push(request);
            Ok(lock(&self.response).clone())
        }
    }

    fn header<'a>(request: &'a ApiRequest, name: &str) -> Option<&'a str> {
        request
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    #[tokio::test]
    async fn hosted_speech_sends_exact_pcm_and_reports_actionable_errors() {
        let dir = tempfile::tempdir().unwrap();
        let config = TtsConfig::new(dir.path(), dir.path().join("data"))
            .with_api_keys(key_map(&[(FISH_KEY_NAME, "fish-secret")]));
        let mut voices = TtsVoices::new(config);
        let http = Arc::new(FakeHttp::new(200, "audio/pcm", vec![7u8; 2400]));
        voices.set_http(http.clone());
        voices
            .select_api(SpeechProvider::Fish, "drama-3", "demo-fish")
            .unwrap();
        let audio = voices
            .synthesize(
                "Guten Tag.",
                SynthesizeOptions {
                    language: Some("de".to_string()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(audio, vec![7u8; 2400]);
        assert_eq!(
            pcm_frames(&audio).iter().map(|frame| frame.len()).collect::<Vec<_>>(),
            vec![960, 960, 480]
        );
        let requests = http.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].url, "https://api.fish.audio/v1/tts");
        assert_eq!(
            header(&requests[0], "authorization"),
            Some("Bearer fish-secret")
        );
        let body: Value =
            serde_json::from_slice(requests[0].body.as_ref().unwrap()).unwrap();
        assert_eq!(body.get("text").and_then(Value::as_str), Some("Guten Tag."));
        assert_eq!(
            body.get("reference_id").and_then(Value::as_str),
            Some("demo-fish")
        );
        assert_eq!(body.get("format").and_then(Value::as_str), Some("pcm"));
        assert_eq!(body.get("sample_rate").and_then(Value::as_u64), Some(24_000));
        assert!(!serde_json::to_string(&voices.view())
            .unwrap()
            .contains("fish-secret"));

        http.set(401, "text/plain", b"private reply".to_vec());
        let error = voices
            .synthesize("private text", SynthesizeOptions::default())
            .await
            .unwrap_err();
        assert!(error.message().contains("HTTP 401"));
        assert!(error.message().contains("API key"));
        assert!(!error.message().contains("private"));
        let alert = voices.speech_error().expect("alert");
        assert_eq!(alert.id, "api-fish");
        assert!(alert.message.contains("401"));

        http.set(200, "audio/pcm", vec![7u8; 2400]);
        voices
            .synthesize("ok", SynthesizeOptions::default())
            .await
            .unwrap();
        assert!(voices.speech_error().is_none());
    }

    #[tokio::test]
    async fn missing_api_key_blocks_selection_and_synthesis() {
        let dir = tempfile::tempdir().unwrap();
        let mut voices = TtsVoices::new(TtsConfig::new(dir.path(), dir.path().join("data")));
        assert!(voices
            .configuration_issue_for("api-fish")
            .contains(FISH_KEY_NAME));
        assert!(voices
            .select_api(SpeechProvider::Fish, "drama-3", "demo-fish")
            .unwrap_err()
            .message()
            .contains(FISH_KEY_NAME));

        voices.state.model = "api-fish".to_string();
        voices.state.api_voices.insert(
            "api-fish".to_string(),
            ApiVoice {
                model: "drama-3".to_string(),
                voice: "demo-fish".to_string(),
            },
        );
        let error = voices
            .synthesize("Hello", SynthesizeOptions::default())
            .await
            .unwrap_err();
        assert!(error.message().contains(FISH_KEY_NAME));

        voices
            .replace_api_key("api-fish", "fish-secret")
            .unwrap();
        assert_eq!(voices.configuration_issue(), "");
        assert!(voices.replace_api_key("unknown", "value").is_err());
    }

    #[test]
    fn language_validation_is_model_specific() {
        let dir = tempfile::tempdir().unwrap();
        let mut voices = TtsVoices::new(TtsConfig::new(dir.path(), dir.path().join("data")));
        assert!(voices.supports_language("qwen-design", "de"));
        assert!(!voices.supports_language("amy", "de"));
        assert!(voices.supports_language("amy", "auto"));
        assert!(voices
            .validate_language("amy", "de")
            .unwrap_err()
            .message()
            .contains("does not support"));
        assert!(voices.select_language("de").is_err());

        voices.state.model = "qwen-design".to_string();
        voices.select_language("de").unwrap();
        assert_eq!(voices.state.language, "de");
        let restored = TtsVoices::new(TtsConfig::new(dir.path(), dir.path().join("data")));
        assert_eq!(restored.state.language, "de");
    }

    #[tokio::test]
    async fn text_limits_bound_requests_transcripts_and_presets() {
        assert_eq!(MAX_TEXT_CHARS, 500);
        assert!(bounded_text(&"a".repeat(500)).is_ok());
        assert!(bounded_text(&"a".repeat(501))
            .unwrap_err()
            .message()
            .contains("too long"));

        let dir = tempfile::tempdir().unwrap();
        let mut voices = TtsVoices::new(TtsConfig::new(dir.path(), dir.path().join("data")));
        assert!(voices
            .import_reference(
                Path::new("missing.wav"),
                &"a".repeat(1001),
                "Name",
                "chatterbox-turbo"
            )
            .await
            .unwrap_err()
            .message()
            .contains("1000 characters"));
        assert!(voices
            .import_reference(
                Path::new("missing.wav"),
                "",
                &"a".repeat(81),
                "chatterbox-turbo"
            )
            .await
            .unwrap_err()
            .message()
            .contains("80 characters"));
        assert!(voices
            .import_reference(Path::new("missing.wav"), "", "Name", "amy")
            .await
            .unwrap_err()
            .message()
            .contains("does not support reference"));
        assert!(voices
            .save_prompt("qwen-design", &"a".repeat(81), "A voice")
            .unwrap_err()
            .message()
            .contains("preset name"));
        assert!(voices
            .save_prompt("qwen-design", "Name", "")
            .is_err());
        assert!(voices.save_prompt("qwen-0.6b", "Name", "A voice").is_err());
    }
}


#[cfg(test)]
mod tests_extra {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};

    type Script = Arc<dyn Fn(&Value) -> Vec<Value> + Send + Sync>;

    struct FakeWorker {
        script: Script,
        requests: Arc<Mutex<Vec<Value>>>,
        killed: Arc<AtomicBool>,
        replies: VecDeque<String>,
        tail: String,
    }

    #[async_trait]
    impl WorkerProcess for FakeWorker {
        async fn write_line(&mut self, line: &str) -> TtsResult<()> {
            let value: Value = serde_json::from_str(line)?;
            lock(&self.requests).push(value.clone());
            for reply in (self.script)(&value) {
                self.replies.push_back(reply.to_string());
            }
            Ok(())
        }

        async fn read_line(&mut self) -> Option<String> {
            self.replies.pop_front()
        }

        fn stderr_tail(&self) -> String {
            self.tail.clone()
        }

        fn kill(&mut self) {
            self.killed.store(true, Ordering::SeqCst);
        }
    }

    struct FakeSpawner {
        script: Script,
        requests: Arc<Mutex<Vec<Value>>>,
        killed: Arc<AtomicBool>,
        specs: Arc<Mutex<Vec<WorkerSpec>>>,
    }

    #[async_trait]
    impl WorkerSpawner for FakeSpawner {
        async fn spawn(&self, spec: &WorkerSpec) -> TtsResult<Box<dyn WorkerProcess>> {
            lock(&self.specs).push(spec.clone());
            Ok(Box::new(FakeWorker {
                script: self.script.clone(),
                requests: self.requests.clone(),
                killed: self.killed.clone(),
                replies: VecDeque::new(),
                tail: String::new(),
            }))
        }
    }

    struct FakeSpawnerBundle {
        spawner: Arc<FakeSpawner>,
        requests: Arc<Mutex<Vec<Value>>>,
        killed: Arc<AtomicBool>,
        specs: Arc<Mutex<Vec<WorkerSpec>>>,
    }

    fn fake_spawner(script: Script) -> FakeSpawnerBundle {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let killed = Arc::new(AtomicBool::new(false));
        let specs = Arc::new(Mutex::new(Vec::new()));
        let spawner = Arc::new(FakeSpawner {
            script,
            requests: requests.clone(),
            killed: killed.clone(),
            specs: specs.clone(),
        });
        FakeSpawnerBundle {
            spawner,
            requests,
            killed,
            specs,
        }
    }

    fn piper_config(root: &Path) -> TtsConfig {
        std::fs::create_dir_all(root.join("models").join("tts")).unwrap();
        std::fs::create_dir_all(root.join("setup")).unwrap();
        std::fs::write(root.join("models").join("tts").join("amy.onnx"), b"fixture").unwrap();
        std::fs::write(
            root.join("models").join("tts").join("amy.onnx.json"),
            b"{}",
        )
        .unwrap();
        std::fs::write(root.join("setup").join("piper_worker.py"), b"").unwrap();
        let python = root.join("python.exe");
        std::fs::write(&python, b"").unwrap();
        let exe = root.join("piper.exe");
        std::fs::write(&exe, b"").unwrap();
        TtsConfig::new(root, root.join("data")).with_piper(
            exe.to_string_lossy().into_owned(),
            python.to_string_lossy().into_owned(),
        )
    }

    #[tokio::test]
    async fn piper_worker_receives_json_and_returns_pcm() {
        let dir = tempfile::tempdir().unwrap();
        let config = piper_config(dir.path());
        let python = config.piper_python.clone();
        let fake = fake_spawner(Arc::new(|request: &Value| {
            vec![json!({
                "id": request.get("id").cloned().unwrap_or(Value::Null),
                "pcm": STANDARD.encode([1u8, 0, 2, 0]),
                "rate": 24_000,
                "device": "cpu",
            })]
        }));
        let mut voices = TtsVoices::new(config);
        voices.set_spawner(fake.spawner.clone());
        voices.select_model("amy").unwrap();
        let audio = voices
            .synthesize("Hello.", SynthesizeOptions::default())
            .await
            .unwrap();
        assert_eq!(audio, vec![1, 0, 2, 0]);
        assert_eq!(voices.worker_device(), Some("cpu"));
        let requests = lock(&fake.requests);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].get("text").and_then(Value::as_str), Some("Hello."));
        assert_eq!(requests[0].get("id").and_then(Value::as_u64), Some(1));
        let specs = lock(&fake.specs);
        assert_eq!(specs[0].program, python);
        assert!(specs[0].args[1].ends_with("piper_worker.py"));
        assert!(
            SECRET_ENV.is_match("KIKU_FISH_API_KEY")
                && SECRET_ENV.is_match("DISCORD_TOKEN")
                && !SECRET_ENV.is_match("PATH")
        );
        voices.stop_worker();
        assert!(fake.killed.load(Ordering::SeqCst));
        assert!(!voices.has_worker());
    }

    #[test]
    fn references_are_model_scoped_and_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let config = TtsConfig::new(dir.path(), dir.path().join("data"));
        let mut voices = TtsVoices::new(config.clone());
        let references = voices.references_dir();
        std::fs::create_dir_all(&references).unwrap();
        for name in ["a.wav", "b.wav", "c.wav", "d.wav"] {
            std::fs::write(references.join(name), b"fixture").unwrap();
        }
        voices.state.references = vec![
            VoiceReference {
                id: "a".into(),
                file: "a.wav".into(),
                name: "First".into(),
                text: "Hello.".into(),
                model: String::new(),
            },
            VoiceReference {
                id: "b".into(),
                file: "b.wav".into(),
                name: "Second".into(),
                text: "Good morning.".into(),
                model: String::new(),
            },
            VoiceReference {
                id: "c".into(),
                file: "c.wav".into(),
                name: "No transcript".into(),
                text: String::new(),
                model: "qwen-0.6b".into(),
            },
            VoiceReference {
                id: "d".into(),
                file: "d.wav".into(),
                name: "Chatter".into(),
                text: String::new(),
                model: "chatterbox-turbo".into(),
            },
        ];
        voices.select_reference("a", None).unwrap();
        voices.select_reference("b", None).unwrap();
        assert_eq!(voices.reference("amy").unwrap().id, "b");
        assert!(voices.reference("api-fish").is_none());
        assert!(voices
            .select_reference("unknown", None)
            .unwrap_err()
            .message()
            .contains("not found"));
        assert!(voices
            .select_reference("c", Some("qwen-0.6b"))
            .unwrap_err()
            .message()
            .contains("transcript"));
        assert!(voices
            .select_reference("d", Some("qwen-0.6b"))
            .unwrap_err()
            .message()
            .contains("not found"));
        voices
            .select_reference("d", Some("chatterbox-turbo"))
            .unwrap();
        assert_eq!(
            voices
                .state
                .active_references
                .get("chatterbox-turbo")
                .unwrap(),
            "d"
        );

        let restored = TtsVoices::new(config);
        assert_eq!(restored.state.active_reference, "b");
        assert_eq!(restored.state.references.len(), 4);
        let view = restored.view();
        assert_eq!(
            view.pointer("/activeReferences/chatterbox-turbo")
                .and_then(Value::as_str),
            Some("d")
        );
        let rows = view.get("references").and_then(Value::as_array).unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|row| row.get("file").is_none()));
        assert_eq!(rows[0].get("name").and_then(Value::as_str), Some("First"));
    }

    #[test]
    fn prompt_presets_are_model_specific_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let config = TtsConfig::new(dir.path(), dir.path().join("data"));
        let mut voices = TtsVoices::new(config.clone());
        assert!(voices
            .save_prompt("qwen-0.6b", "Wrong", "A voice")
            .unwrap_err()
            .message()
            .contains("does not support"));
        voices
            .save_prompt("qwen-design", "Warm", "A warm, relaxed voice.")
            .unwrap();
        let first = voices.prompt("qwen-design").unwrap().id.clone();
        voices
            .save_prompt("qwen-design", "Bright", "A bright, clear voice.")
            .unwrap();
        voices.select_prompt("qwen-design", &first).unwrap();
        assert_eq!(
            voices.prompt("qwen-design").unwrap().name,
            "Warm"
        );
        assert!(voices
            .select_prompt("qwen-0.6b", &first)
            .unwrap_err()
            .message()
            .contains("not found"));
        assert!(voices.use_default_design("qwen-design").is_err());

        let restored = TtsVoices::new(config);
        assert_eq!(restored.state.prompt_presets.len(), 2);
        assert_eq!(restored.prompt("qwen-design").unwrap().name, "Warm");
        assert_eq!(
            restored
                .view()
                .pointer("/promptPresets/0/name")
                .and_then(Value::as_str),
            Some("Warm")
        );
    }

    #[test]
    fn draft_key_tracks_voice_selection_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let config = piper_config(dir.path()).with_api_keys(key_map_ext(&[(FISH_KEY_NAME, "fish-secret")]));
        let mut voices = TtsVoices::new(config);
        voices.select_model("amy").unwrap();
        let initial = voices.draft_voice_key();
        assert!(!initial.contains("fish-secret"));
        std::fs::create_dir_all(voices.references_dir()).unwrap();
        std::fs::write(voices.references_dir().join("ref.wav"), b"fixture").unwrap();
        voices.state.references.push(VoiceReference {
            id: "ref".into(),
            file: "ref.wav".into(),
            name: "Ref".into(),
            text: String::new(),
            model: "amy".into(),
        });
        voices.select_reference("ref", Some("amy")).unwrap();
        assert_ne!(initial, voices.draft_voice_key());

        voices.state.model = "voxcpm2".to_string();
        voices
            .save_prompt("voxcpm2", "Soft", "Soft and direct.")
            .unwrap();
        let preset = voices.prompt("voxcpm2").unwrap().id.clone();
        voices.select_prompt("voxcpm2", &preset).unwrap();
        let with_prompt = voices.draft_voice_key();
        assert!(with_prompt.contains(&preset));

        voices
            .select_api(SpeechProvider::Fish, "s2-pro", "demo-fish")
            .unwrap();
        let api_key = voices.draft_voice_key();
        assert!(api_key.contains("demo-fish"));
        assert!(!api_key.contains("fish-secret"));
    }

    fn key_map_ext(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn provider_pcm_validation_and_frame_budget() {
        let pcm = vec![7u8; 2400];
        assert_eq!(provider_pcm("audio/pcm", &pcm).unwrap(), pcm);
        assert_eq!(
            pcm_frames(&pcm).iter().map(|frame| frame.len()).collect::<Vec<_>>(),
            vec![960, 960, 480]
        );
        assert!(provider_pcm("text/plain", &pcm)
            .unwrap_err()
            .message()
            .contains("did not return PCM"));
        assert!(provider_pcm("audio/pcm", &vec![0u8; 960])
            .unwrap_err()
            .message()
            .contains("silence"));
        assert!(provider_pcm("audio/pcm", &[1u8, 2, 3])
            .unwrap_err()
            .message()
            .contains("incomplete"));
        assert!(provider_pcm("audio/pcm", b"RIFF0000")
            .unwrap_err()
            .message()
            .contains("unsupported"));
        assert!(provider_pcm("audio/pcm", b"{\"error\":\"private\"}")
            .unwrap_err()
            .message()
            .contains("instead of PCM"));
        assert_eq!(mime_rate("audio/pcm; rate=24000"), Some(24_000));
        assert_eq!(provider_error(401), "Check the API key and account permissions.");
        assert_eq!(provider_error(429), "Check your quota and rate limits.");
        assert_eq!(provider_error(404), "Check the voice ID and model.");
        assert_eq!(provider_error(500), "The speech service is unavailable.");
    }

    #[test]
    fn vox_chunk_rejects_bad_sequence_rate_and_budget() {
        let packet = json!({
            "seq": 0,
            "rate": 48_000,
            "pcm": STANDARD.encode(vec![1u8; 960]),
        });
        let (out, bytes) = vox_chunk(&packet, 0, 0).unwrap();
        assert_eq!(bytes, 960);
        assert_eq!(out.len(), 480);
        let bad_seq = json!({
            "seq": 2,
            "rate": 48_000,
            "pcm": STANDARD.encode(vec![1u8; 960]),
        });
        assert!(vox_chunk(&bad_seq, 0, 0).is_err());
        let bad_rate = json!({
            "seq": 0,
            "rate": 24_000,
            "pcm": STANDARD.encode(vec![1u8; 960]),
        });
        assert!(vox_chunk(&bad_rate, 0, 0).is_err());
        let at_limit = json!({
            "seq": 0,
            "rate": 48_000,
            "pcm": STANDARD.encode([1u8, 2]),
        });
        assert!(vox_chunk(&at_limit, 0, 48_000 * 2 * 90).is_err());
    }

    #[test]
    fn fish_preferences_are_local_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let config = TtsConfig::new(dir.path(), dir.path().join("data"));
        let mut voices = TtsVoices::new(config.clone());
        voices.state.model = "drama-3".to_string();
        let settings = voices.fish_settings("drama-3").unwrap();
        assert_eq!(settings.get("conversation").unwrap().as_bool(), Some(true));
        assert_eq!(settings.get("brain").unwrap().as_bool(), Some(false));
        assert_eq!(
            settings.get("sharedTextAvailable").unwrap().as_bool(),
            Some(false)
        );
        voices
            .set_fish_preference("drama-3", "conversation", false)
            .unwrap();
        voices
            .set_fish_preference("drama-3", "brain", true)
            .unwrap();
        assert!(voices
            .set_fish_preference("drama-3", "sharedTextAvailable", true)
            .is_err());
        assert!(voices
            .set_fish_preference("drama-3", "split", true)
            .is_err());
        assert!(voices
            .set_fish_preference("api-fish", "conversation", true)
            .is_err());
        assert!(voices.fish_settings("api-fish").is_none());

        let restored = TtsVoices::new(config);
        let settings = restored.fish_settings("drama-3").unwrap();
        assert_eq!(settings.get("conversation").unwrap().as_bool(), Some(false));
        assert_eq!(settings.get("brain").unwrap().as_bool(), Some(true));
    }

    struct QueueHttp {
        responses: Mutex<VecDeque<ApiResponse>>,
        requests: Mutex<Vec<ApiRequest>>,
    }

    impl QueueHttp {
        fn new(responses: Vec<ApiResponse>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl SpeechHttp for QueueHttp {
        async fn send(&self, request: ApiRequest) -> TtsResult<ApiResponse> {
            lock(&self.requests).push(request);
            lock(&self.responses)
                .pop_front()
                .ok_or_else(|| TtsError::new("unexpected request"))
        }
    }

    #[tokio::test]
    async fn fish_catalog_persists_private_metadata_and_survives_http_errors() {
        let dir = tempfile::tempdir().unwrap();
        let config = TtsConfig::new(dir.path(), dir.path().join("data"))
            .with_api_keys(key_map_ext(&[(FISH_KEY_NAME, "fish-secret")]));
        let http = Arc::new(QueueHttp::new(vec![
            ApiResponse {
                status: 200,
                content_type: "application/json".into(),
                sample_rate_hint: None,
                body: br#"{"items":[{"_id":"voice1","title":"Demo","state":"trained"},{"_id":"sk-secret","title":"bad"}],"has_more":false}"#.to_vec(),
            },
            ApiResponse {
                status: 200,
                content_type: "application/json".into(),
                sample_rate_hint: None,
                body: br#"{"items":[{"_id":"voice1","title":"Duplicate"},{"_id":"voice2","title":"Public"}],"has_more":false,"window_limited":true}"#.to_vec(),
            },
        ]));
        let mut voices = TtsVoices::new(config.clone());
        voices.set_http(http.clone());
        let catalog = voices.speech_catalog("api-fish", false).await.unwrap();
        let voices_list = catalog.get("voices").unwrap().as_array().unwrap();
        assert_eq!(voices_list.len(), 2);
        assert_eq!(voices_list[0].get("group").and_then(Value::as_str), Some("Mine"));
        assert_eq!(voices_list[1].get("group").and_then(Value::as_str), Some("Public"));
        assert_eq!(catalog.get("limited").unwrap().as_bool(), Some(true));
        assert!(catalog
            .get("models")
            .unwrap()
            .as_array()
            .unwrap()
            .contains(&json!("s2-pro")));

        let cached = std::fs::read_to_string(dir.path().join("data").join("voices-api-fish.json"))
            .unwrap();
        assert!(!cached.contains("fish-secret"));
        assert!(!cached.contains("Bearer"));

        // Cache hit does not contact the provider again.
        let reopened = TtsVoices::new(config.clone());
        let mut reopened = reopened;
        reopened.set_http(http.clone());
        assert_eq!(reopened.speech_catalog("api-fish", false).await.unwrap(), catalog);
        assert_eq!(lock(&http.requests).len(), 2);

        // A forced refresh keeps the cached list and reports only the status.
        let failing = Arc::new(FakeHttpStatus::new(403, b"private reply"));
        reopened.set_http(failing);
        let retry = reopened.speech_catalog("api-fish", true).await.unwrap();
        assert!(retry.get("error").unwrap().as_str().unwrap().contains("403"));
        assert!(!retry.get("error").unwrap().as_str().unwrap().contains("private"));
        assert_eq!(retry.get("voices").unwrap().as_array().unwrap().len(), 2);
    }

    struct FakeHttpStatus {
        status: u16,
        body: Vec<u8>,
    }

    impl FakeHttpStatus {
        fn new(status: u16, body: &[u8]) -> Self {
            Self {
                status,
                body: body.to_vec(),
            }
        }
    }

    #[async_trait]
    impl SpeechHttp for FakeHttpStatus {
        async fn send(&self, _request: ApiRequest) -> TtsResult<ApiResponse> {
            Ok(ApiResponse {
                status: self.status,
                content_type: "text/plain".into(),
                sample_rate_hint: None,
                body: self.body.clone(),
            })
        }
    }

    #[tokio::test]
    async fn catalog_without_key_reports_actionable_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut voices = TtsVoices::new(TtsConfig::new(dir.path(), dir.path().join("data")));
        let catalog = voices.speech_catalog("api-fish", false).await.unwrap();
        assert!(catalog
            .get("error")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("Add an API key"));
        assert!(voices
            .speech_catalog("unknown", false)
            .await
            .unwrap_err()
            .message()
            .contains("Unknown speech provider"));
    }
}

#[cfg(test)]
mod tests_providers {
    use super::*;
    use std::collections::VecDeque;

    struct QueueHttp {
        responses: Mutex<VecDeque<ApiResponse>>,
        requests: Mutex<Vec<ApiRequest>>,
    }

    impl QueueHttp {
        fn new(responses: Vec<ApiResponse>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                requests: Mutex::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<ApiRequest> {
            lock(&self.requests).clone()
        }
    }

    #[async_trait]
    impl SpeechHttp for QueueHttp {
        async fn send(&self, request: ApiRequest) -> TtsResult<ApiResponse> {
            lock(&self.requests).push(request);
            lock(&self.responses)
                .pop_front()
                .ok_or_else(|| TtsError::new("unexpected request"))
        }
    }

    fn pcm_response() -> ApiResponse {
        ApiResponse {
            status: 200,
            content_type: "audio/pcm".into(),
            sample_rate_hint: Some(24_000),
            body: vec![5u8; 960],
        }
    }

    #[tokio::test]
    async fn elevenlabs_and_openrouter_keep_their_own_request_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let config = TtsConfig::new(dir.path(), dir.path().join("data")).with_api_keys(
            [
                (ELEVENLABS_KEY_NAME.to_string(), "eleven-secret".to_string()),
                (OPENROUTER_KEY_NAME.to_string(), "router-secret".to_string()),
            ]
            .into_iter()
            .collect(),
        );
        let http = Arc::new(QueueHttp::new(vec![
            pcm_response(),
            ApiResponse {
                status: 200,
                content_type: "application/json".into(),
                sample_rate_hint: None,
                body: br#"{"data":[{"id":"demo/a","output_modalities":[{"type":"speech","supported_parameters":{"response_format":{"values":["pcm"]},"voice":{"values":["en-US:Demo.1"]}}}]}]}"#.to_vec(),
            },
            ApiResponse {
                status: 200,
                content_type: "application/json".into(),
                sample_rate_hint: None,
                body: br#"{"data":[{"id":"demo/a","architecture":{"output_modalities":["speech"]},"pricing":{"prompt":"0","completion":"0"},"supported_voices":["en-US:Demo.1"]}]}"#.to_vec(),
            },
            pcm_response(),
        ]));
        let mut voices = TtsVoices::new(config);
        voices.set_http(http.clone());

        voices
            .select_api(SpeechProvider::ElevenLabs, "eleven_flash_v2_5", "demo-eleven")
            .unwrap();
        let audio = voices
            .synthesize(
                "Hello.",
                SynthesizeOptions {
                    language: Some("en".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(audio, vec![5u8; 960]);
        let requests = http.requests();
        assert_eq!(
            requests[0].url,
            "https://api.elevenlabs.io/v1/text-to-speech/demo-eleven/stream?output_format=pcm_24000"
        );
        assert!(requests[0]
            .headers
            .iter()
            .any(|(name, value)| name == "xi-api-key" && value == "eleven-secret"));
        let body: Value = serde_json::from_slice(requests[0].body.as_ref().unwrap()).unwrap();
        assert_eq!(body.get("text").and_then(Value::as_str), Some("Hello."));
        assert_eq!(
            body.get("model_id").and_then(Value::as_str),
            Some("eleven_flash_v2_5")
        );

        let catalog = voices
            .speech_catalog("api-openrouter", false)
            .await
            .unwrap();
        assert_eq!(
            catalog
                .get("models")
                .and_then(Value::as_array)
                .and_then(|models| models.first())
                .and_then(Value::as_str),
            Some("demo/a")
        );
        assert!(voices
            .select_api(SpeechProvider::OpenRouter, "demo/a", "second")
            .unwrap_err()
            .message()
            .contains("select one"));
        voices
            .select_api(SpeechProvider::OpenRouter, "demo/a", "en-US:Demo.1")
            .unwrap();
        let audio = voices
            .synthesize("Ready.", SynthesizeOptions::default())
            .await
            .unwrap();
        assert_eq!(audio, vec![5u8; 960]);
        let requests = http.requests();
        let last = requests.last().unwrap();
        assert_eq!(last.url, "https://openrouter.ai/api/v1/audio/speech");
        assert!(last
            .headers
            .iter()
            .any(|(name, value)| name == "authorization" && value == "Bearer router-secret"));
        let body: Value = serde_json::from_slice(last.body.as_ref().unwrap()).unwrap();
        assert_eq!(body.get("model").and_then(Value::as_str), Some("demo/a"));
        assert_eq!(
            body.get("voice").and_then(Value::as_str),
            Some("en-US:Demo.1")
        );
        assert_eq!(body.get("input").and_then(Value::as_str), Some("Ready."));
        assert_eq!(
            body.get("response_format").and_then(Value::as_str),
            Some("pcm")
        );
        assert!(!serde_json::to_string(&voices.view())
            .unwrap()
            .contains("router-secret"));
    }

    fn json_response(value: Value) -> ApiResponse {
        ApiResponse {
            status: 200,
            content_type: "application/json".into(),
            sample_rate_hint: None,
            body: serde_json::to_vec(&value).unwrap(),
        }
    }

    fn pcm_body() -> Vec<u8> {
        vec![5u8; 960]
    }

    #[tokio::test]
    async fn openrouter_merges_free_voices_defaults_and_batch_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let config = TtsConfig::new(dir.path(), dir.path().join("data")).with_api_keys(
            [(OPENROUTER_KEY_NAME.to_string(), "router-secret".to_string())]
                .into_iter()
                .collect(),
        );
        let base = "google/gemini-3.8-flash-tts";
        let batch = format!("{base}:batch");
        let free = "fish-audio/s3-pro:free";
        let second = "fish-audio/s2.1-pro-free:free";
        let speech = json!({"data":[{
            "id": base,
            "output_modalities":[{"type":"speech","supported_parameters":{
                "response_format":{"values":["pcm"]},
                "voice":{"values":["River"]},
            }}],
        }]});
        let feed = json!({"data":[
            {"id": free, "architecture":{"output_modalities":["speech"]},
             "pricing":{"prompt":"0","completion":"0"}, "supported_voices": null},
            {"id": second, "architecture":{"output_modalities":["speech"]},
             "pricing":{"prompt":"0","completion":"0"}},
            {"id": "demo/a:free", "architecture":{"output_modalities":["speech"]},
             "pricing":{"prompt":"0","completion":"0"}, "supported_voices":["Alex"]},
        ]});
        let http = Arc::new(QueueHttp::new(vec![
            json_response(speech),
            json_response(feed),
            ApiResponse {
                status: 200,
                content_type: "text/markdown".into(),
                sample_rate_hint: None,
                body: format!("[Example](https://openrouter.ai/{batch})").into_bytes(),
            },
            ApiResponse {
                status: 200,
                content_type: "audio/pcm".into(),
                sample_rate_hint: Some(24_000),
                body: pcm_body(),
            },
        ]));
        let mut voices = TtsVoices::new(config.clone());
        voices.set_http(http.clone());
        let catalog = voices.speech_catalog("api-openrouter", false).await.unwrap();
        let models: Vec<&str> = catalog["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model.as_str().unwrap())
            .collect();
        assert_eq!(
            models,
            ["demo/a:free", second, free, base, batch.as_str()]
        );
        assert_eq!(catalog["prices"][free]["unit"], "free");
        assert_eq!(catalog["pricesUpdated"].as_f64().unwrap() > 0.0, true);
        let defaults: Vec<&str> = catalog["defaults"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model.as_str().unwrap())
            .collect();
        assert_eq!(defaults, [second, free]);
        assert!(catalog["unavailable"][batch.as_str()]
            .as_str()
            .unwrap()
            .contains("Batch only"));
        assert!(voices
            .select_api(SpeechProvider::OpenRouter, &batch, "River")
            .unwrap_err()
            .message()
            .contains("unavailable"));
        assert!(voices
            .select_api(SpeechProvider::OpenRouter, free, "River")
            .unwrap_err()
            .message()
            .contains("Fish Audio"));
        voices
            .select_api(SpeechProvider::OpenRouter, second, &"a".repeat(32))
            .unwrap();
        voices
            .select_api(SpeechProvider::OpenRouter, free, "")
            .unwrap();
        let audio = voices
            .synthesize("Ready.", SynthesizeOptions::default())
            .await
            .unwrap();
        assert_eq!(audio, pcm_body());
        let requests = http.requests();
        let body: Value = serde_json::from_slice(requests.last().unwrap().body.as_ref().unwrap()).unwrap();
        assert_eq!(body.get("model").and_then(Value::as_str), Some(free));
        assert!(body.get("voice").is_none());
        // A current OpenRouter catalog (prices and defaults) is served from cache.
        let before = http.requests().len();
        let cached = voices.speech_catalog("api-openrouter", false).await.unwrap();
        assert_eq!(cached, catalog);
        assert_eq!(http.requests().len(), before);
        let reopened = TtsVoices::new(config);
        assert_eq!(reopened.configuration_issue(), "");
    }

    #[tokio::test]
    async fn voice_preview_plays_only_saved_provider_samples() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let config = TtsConfig::new(dir.path(), &data).with_api_keys(
            [(FISH_KEY_NAME.to_string(), "fish-secret".to_string())]
                .into_iter()
                .collect(),
        );
        let sample = "https://platform.r2.fish.audio/task/one.mp3?private=123";
        let items = json!({"items":[
            {"_id":"one","title":"Demo","state":"trained","samples":[{"audio":sample}]},
            {"_id":"bad","title":"Bad URL","samples":[
                {"audio":"https://platform.r2.fish.audio.example.org/task/id.mp3"}]},
        ],"has_more":false});
        let off = |status: u16, body: &[u8]| ApiResponse {
            status,
            content_type: "text/plain".into(),
            sample_rate_hint: None,
            body: body.to_vec(),
        };
        let http = Arc::new(QueueHttp::new(vec![
            json_response(items.clone()),
            json_response(json!({"items":[],"has_more":false})),
            off(404, b"private response"),
            json_response(items["items"][0].clone()),
            off(404, b"private response"),
        ]));
        let mut voices = TtsVoices::new(config.clone());
        voices.set_http(http.clone());
        let catalog = voices.speech_catalog("api-fish", false).await.unwrap();
        let list = catalog["voices"].as_array().unwrap();
        assert_eq!(list[0]["preview"], true);
        assert!(list[1].get("preview").is_none());
        let saved = std::fs::read_to_string(data.join("voices-api-fish.json")).unwrap();
        assert!(!saved.contains("private"));
        assert!(!saved.contains("https:"));
        assert!(voices
            .speech_preview("api-fish", "bad")
            .await
            .unwrap_err()
            .message()
            .contains("No preview available"));
        assert!(voices
            .speech_preview("api-fish", "one")
            .await
            .unwrap_err()
            .message()
            .contains("Voice preview unavailable"));
        assert!(voices
            .speech_preview("api-openrouter", "one")
            .await
            .unwrap_err()
            .message()
            .contains("No preview available"));
        // A reopened instance re-reads the flag from disk and refetches the item.
        let mut reopened = TtsVoices::new(config);
        reopened.set_http(http.clone());
        assert!(reopened
            .speech_preview("api-fish", "one")
            .await
            .unwrap_err()
            .message()
            .contains("Voice preview unavailable"));
        let requests = http.requests();
        let download = requests.last().unwrap();
        assert_eq!(download.url, sample);
        assert!(download.headers.is_empty());
        assert_eq!(download.method, "GET");
        let item = &requests[3];
        assert_eq!(item.url, "https://api.fish.audio/model/one");
        assert!(item
            .headers
            .iter()
            .any(|(name, value)| name == "authorization" && value == "Bearer fish-secret"));
    }
}
