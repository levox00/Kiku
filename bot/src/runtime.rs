//! Runtime wiring: Store, models, ASR, TTS, Cascade and the live Discord call.
//!
//! This replaces the object graph `setup/studio-host.mjs` built in JavaScript.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::{self, BoxStream};
use serde_json::{json, Value};
use serenity::all::{GuildId, UserId};
use tokio::sync::{mpsc, Mutex};

use crate::asr::{
    AsrBackend, AsrHost, AsrHub, AsrHubOptions, CandidateEvent, FinalOutcome, FinalSegment,
};
use crate::cascade::{
    AudienceMember, BrainBackend, BrainEntry, BrainRequest, Cancellation, Cascade, CascadeConfig,
    CascadeError, CascadeResult, DialogBackend, DialogRequest, DialogStream, PlaybackMeta,
    PlaybackSink, SessionOptions, TtsBackend, TtsStream,
};
use crate::live::{LiveChannels, LiveCalls, LiveConfig, Playback};
use crate::model_manager::{ManagerConfig, ModelManager};
use crate::store::Store;
use crate::text_models::{TextModels, TextOptions};
use crate::tts::{CancelToken, ClausePart, SynthesizeOptions as TtsSynthOptions, TtsConfig, TtsVoices};

pub struct RuntimeOptions {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub guild_id: GuildId,
    pub bot_id: UserId,
    pub speech_exe: Option<PathBuf>,
    pub operators: HashSet<String>,
    pub language: String,
    pub asr_model: String,
    pub asr_device: String,
    pub listen_all: bool,
    pub listen_user_ids: Vec<String>,
}

pub struct Runtime {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub store: Arc<Mutex<Store>>,
    pub manager: Arc<ModelManager>,
    pub text_models: Arc<TextModels>,
    pub asr: Arc<AsrHub>,
    pub tts: Arc<Mutex<TtsVoices>>,
    pub playback: Arc<Playback>,
    pub cascade: Arc<Cascade>,
    pub live: Arc<LiveCalls>,
}

impl Runtime {
    /// Preflight before a live call: make sure the local dialog server is up
    /// and the selected voice has no configuration issue.
    pub async fn prepare_call(&self) -> Result<(), String> {
        let selection = self.text_models.selected().await;
        let dialog_id = selection
            .get("dialog")
            .and_then(Value::as_str)
            .unwrap_or(crate::model_catalog::DEFAULT_DIALOG_ID);
        if !self.text_models.healthy(crate::text_models::TextModels::port("dialog")).await {
            self.text_models
                .load(dialog_id)
                .await
                .map_err(|error| error.message())?;
        }
        let tts = self.tts.lock().await;
        let issue = tts.configuration_issue();
        if !issue.is_empty() {
            return Err(issue);
        }
        Ok(())
    }
}

struct RuntimeHost {
    finals: mpsc::UnboundedSender<FinalSegment>,
    candidates: mpsc::UnboundedSender<CandidateEvent>,
    speech_starts: mpsc::UnboundedSender<String>,
    enabled: AtomicBool,
}

impl AsrHost for RuntimeHost {
    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    fn on_final(&self, segment: &FinalSegment) -> FinalOutcome {
        let _ = self.finals.send(segment.clone());
        FinalOutcome::default()
    }

    fn on_candidate(&self, candidate: &CandidateEvent) {
        let _ = self.candidates.send(candidate.clone());
    }

    fn on_speech_start(&self, user_id: &str) {
        let _ = self.speech_starts.send(user_id.to_string());
    }

    fn log(&self, message: &str) {
        eprintln!("{message}");
    }
}

struct HttpDialog {
    http: reqwest::Client,
}

impl HttpDialog {
    fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .expect("dialog http client"),
        }
    }
}

#[async_trait]
impl DialogBackend for HttpDialog {
    async fn complete(&self, request: DialogRequest, cancel: Cancellation) -> CascadeResult<String> {
        let mut builder = self.http.post(&request.url).json(&request.body());
        if !request.api_key.is_empty() {
            builder = builder.bearer_auth(&request.api_key);
        }
        let response = tokio::select! {
            _ = cancel.cancelled() => return Err(CascadeError::new("Dialog request cancelled.")),
            response = builder.send() => response.map_err(|error| CascadeError::new(format!("Dialog request failed: {error}")))?,
        };
        if !response.status().is_success() {
            return Err(CascadeError::with_status(
                response.status().as_u16(),
                format!("Dialog returned HTTP {}.", response.status()),
            ));
        }
        let data: Value = response
            .json()
            .await
            .map_err(|error| CascadeError::new(format!("Dialog response was not JSON: {error}")))?;
        let text = data
            .get("choices")
            .and_then(|choices| choices.get(0))
            .and_then(|choice| choice.get("message"))
            .and_then(|message| message.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if text.trim().is_empty() {
            return Err(CascadeError::new("Dialog returned no answer."));
        }
        Ok(text)
    }
}

struct StoreBrain {
    store: Arc<Mutex<Store>>,
}

#[async_trait]
impl BrainBackend for StoreBrain {
    async fn retrieve(&self, request: BrainRequest, _cancel: Cancellation) -> CascadeResult<Value> {
        let mut store = self.store.lock().await;
        let rows = store
            .retrieve(
                &request.scope,
                &request.query,
                "",
                "",
                "",
                "",
                request.limit.clamp(1, 20),
                true,
            )
            .map_err(|error| CascadeError::new(error.message()))?;
        Ok(json!({"memories": rows}))
    }

    async fn ingest(&self, entry: BrainEntry) -> CascadeResult<()> {
        let mut store = self.store.lock().await;
        store
            .capture_text(&entry.scope, &entry.text, &entry.speaker)
            .map_err(|error| CascadeError::new(error.message()))?;
        Ok(())
    }
}

struct TtsAdapter {
    voices: Arc<Mutex<TtsVoices>>,
}

#[async_trait]
impl TtsBackend for TtsAdapter {
    fn sample_rate(&self) -> u32 {
        24_000
    }

    fn uses_api(&self) -> bool {
        self.voices.try_lock().map(|voices| voices.uses_api()).unwrap_or(false)
    }

    async fn synthesize(
        &self,
        text: &str,
        options: crate::cascade::SynthesizeOptions,
        cancel: Cancellation,
    ) -> CascadeResult<TtsStream> {
        if cancel.is_cancelled() {
            return Err(CascadeError::new("Speech synthesis cancelled."));
        }
        let token = CancelToken::new();
        let token_cancel = token.clone();
        let cascade_cancel = cancel.clone();
        tokio::spawn(async move {
            cascade_cancel.cancelled().await;
            token_cancel.cancel();
        });
        let mut voices = self.voices.lock().await;
        let pcm = voices
            .synthesize(
                text,
                TtsSynthOptions {
                    language: Some(options.language),
                    first_sentence: options.first_sentence,
                    clause_part: options.clause_part.map(|part| match part {
                        crate::cascade::ClausePart::Opening => ClausePart::Opening,
                        crate::cascade::ClausePart::Continuation => ClausePart::Continuation,
                    }),
                    cancel: Some(token),
                },
            )
            .await
            .map_err(|error| CascadeError::new(error.message()))?;
        if pcm.is_empty() {
            return Err(CascadeError::new("Speech synthesis returned no audio."));
        }
        Ok(Box::pin(stream::once(async move { Ok(pcm) })))
    }
}

#[async_trait]
impl PlaybackSink for Playback {
    async fn play(&self, pcm: Vec<u8>, meta: PlaybackMeta) -> CascadeResult<()> {
        self.play_pcm(&pcm, 24_000)
            .await
            .map_err(|error| CascadeError::new(error.message()))?;
        (meta.on_first_playout)();
        Ok(())
    }

    fn finish(&self) {}

    fn barge_in(&self, _reason: &str) -> bool {
        false
    }
}

fn speech_exe(root: &std::path::Path) -> Option<PathBuf> {
    if let Ok(value) = std::env::var("HARU_SPEECH_EXE") {
        let path = PathBuf::from(value);
        if path.exists() {
            return Some(path);
        }
    }
    let vendor = root.join("vendor");
    if !vendor.exists() {
        return None;
    }
    let mut stack = vec![vendor];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("speech.exe"))
            {
                return Some(path);
            }
        }
    }
    None
}

fn api_keys() -> BTreeMap<String, String> {
    let mut keys = BTreeMap::new();
    for (env, name) in [
        ("KIKU_FISH_API_KEY", "fish"),
        ("KIKU_ELEVENLABS_API_KEY", "elevenlabs"),
        ("KIKU_OPENROUTER_API_KEY", "openrouter"),
    ] {
        if let Ok(value) = std::env::var(env) {
            if !value.trim().is_empty() {
                keys.insert(name.to_string(), value);
            }
        }
    }
    keys
}

pub async fn build(options: RuntimeOptions) -> Result<Arc<Runtime>, Box<dyn std::error::Error + Send + Sync>> {
    std::fs::create_dir_all(&options.data_dir)?;
    let store = Arc::new(Mutex::new(Store::new(&options.data_dir)?));

    let catalog = crate::model_catalog::catalog()
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()?;
    let mut manager_config = ManagerConfig::new(&options.root);
    manager_config.data_dir = options.data_dir.clone();
    manager_config.catalog = catalog;
    let configured_speech = options.speech_exe.clone().or_else(|| speech_exe(&options.root));
    if let Some(exe) = configured_speech.clone() {
        manager_config.exe = Some(exe.clone());
        manager_config.env.insert(
            "HARU_SPEECH_EXE".to_string(),
            exe.to_string_lossy().to_string(),
        );
    }
    let manager = Arc::new(ModelManager::new(manager_config));

    let text_models = Arc::new(TextModels::new(TextOptions {
        root: options.root.clone(),
        data_dir: options.data_dir.clone(),
        backend: "auto".to_string(),
        dialog_gpu_layers: 99,
        multi_token_prediction: std::env::var("KIKU_DIALOG_MTP").as_deref() == Ok("1"),
        vram_reserve_mb: 512,
        gpu_free_mb: None,
    })?);

    let playback = Arc::new(Playback::default());
    let audience: Arc<std::sync::Mutex<Vec<AudienceMember>>> = Arc::new(std::sync::Mutex::new(Vec::new()));

    let (final_tx, final_rx) = mpsc::unbounded_channel();
    let (candidate_tx, candidate_rx) = mpsc::unbounded_channel();
    let (speech_tx, speech_rx) = mpsc::unbounded_channel();
    let host = Arc::new(RuntimeHost {
        finals: final_tx,
        candidates: candidate_tx,
        speech_starts: speech_tx,
        enabled: AtomicBool::new(true),
    });
    let asr = Arc::new(AsrHub::with_process_runtime(
        AsrHubOptions {
            exe: configured_speech.map(|path| path.to_string_lossy().to_string()),
            model: options.asr_model.clone(),
            device: options.asr_device.clone(),
            language: options.language.clone(),
            backend: AsrBackend::SpeechCpp,
            ..AsrHubOptions::default()
        },
        host,
    ));

    let tts = Arc::new(Mutex::new(TtsVoices::new(
        TtsConfig::new(options.root.clone(), options.data_dir.clone()).with_api_keys(api_keys()),
    )));

    let dialog: Arc<dyn DialogBackend> = Arc::new(HttpDialog::new());
    let mut cascade_config = CascadeConfig::new(dialog);
    cascade_config.tts = Some(Arc::new(TtsAdapter { voices: tts.clone() }));
    cascade_config.brain = Some(Arc::new(StoreBrain { store: store.clone() }));
    cascade_config.playback = Some(playback.clone());
    cascade_config.language = {
        let language = options.language.clone();
        Arc::new(move || language.clone())
    };
    cascade_config.enabled = Arc::new(|| true);
    cascade_config.assistant_name = Arc::new(|_user| "Kiku".to_string());
    cascade_config.audience = {
        let audience = audience.clone();
        Arc::new(move || audience.lock().map(|rows| rows.clone()).unwrap_or_default())
    };
    cascade_config.scope_for = {
        let guild = options.guild_id.to_string();
        Arc::new(move |user| format!("{guild}:{user}"))
    };
    cascade_config.personality = Some(Arc::new(|context: crate::cascade::PersonalityContext| {
        Box::pin(async move {
            let name = if context.name.is_empty() { "you".to_string() } else { context.name };
            Ok(format!(
                "You are Kiku, a warm, direct friend in a live voice call with {name}. Keep replies short and natural. Never mention being an AI unprompted."
            ))
        })
    }));
    let cascade = Arc::new(Cascade::new(cascade_config));

    let live_config = LiveConfig {
        guild_id: options.guild_id,
        bot_id: options.bot_id,
        asr: asr.clone(),
        playback: playback.clone(),
        can_listen: {
            let listen_all = options.listen_all;
            let listen_ids = options.listen_user_ids.clone();
            Arc::new(move |user: &str| listen_all || listen_ids.iter().any(|id| id == user))
        },
        listen_all: {
            let listen_all = options.listen_all;
            Arc::new(move || listen_all)
        },
        operators: options.operators.clone(),
        store: store.clone(),
        audience: audience.clone(),
        log: Arc::new(|message| eprintln!("[Live] {message}")),
    };
    let live = LiveCalls::new(
        live_config,
        LiveChannels {
            finals: final_rx,
            candidates: candidate_rx,
            speech_starts: speech_rx,
        },
        cascade.clone(),
    );
    cascade.begin_session(SessionOptions {
        session_id: format!("discord:{}", options.guild_id),
        guild_id: options.guild_id.to_string(),
        owner_id: String::new(),
        group: false,
        participants: Vec::new(),
    });


    Ok(Arc::new(Runtime {
        root: options.root,
        data_dir: options.data_dir,
        store,
        manager,
        text_models,
        asr,
        tts,
        playback,
        cascade,
        live,
    }))
}