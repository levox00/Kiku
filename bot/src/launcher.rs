//! Launcher state, start planning and staged Studio updates.
//!
//! Ported from:
//! - `setup/launch.mjs` (launcher state, speech.cpp discovery, model startup,
//!   brain service and the managed/standalone child environment)
//! - the startup half of `setup/studio-session.mjs` (session env, status
//!   markers and the launcher lock; the lock and marker primitives already
//!   live in [`crate::bridge`])
//! - the non-installing half of `setup/studio-update.mjs` (latest stable
//!   release, asset selection, download verification and the staged record)
//!
//! Deliberately not ported:
//! - any Node.js child process. The Rust runtime is the only bot target.
//! - Git checkout/build/activation of an update. An update is only fetched,
//!   verified and recorded under `control/target/update-staged`; nothing is
//!   installed automatically and [`install_check`] refuses while a call is
//!   active.
//! - the speech.cpp archive download. `START.cmd` and `setup/start.ps1` own
//!   that bootstrap; this module only discovers an installed runtime.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, USER_AGENT};
use rusqlite::OpenFlags;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::bridge::{self, LauncherGuard, StudioError, StudioSession};
pub use crate::bridge::{is_release_commit, is_release_tag, newer, UpdateError};
use crate::config::{
    load_config, Config, NemotronDevice, VoiceEndpoint, VoiceSentence,
};
use crate::env::{read_env_file, safe_env_from};
use crate::model_catalog::{self, DEFAULT_S2S_MODEL_ID};
use crate::model_manager::{
    fmt_mb, is_usable as model_is_usable, manual_download, model_files, model_label,
    LogSink, ManagerConfig, ModelManager, ProgressSink,
};
use crate::tools::{load_tools, Tools};

// ---------------------------------------------------------------------------
// Filesystem contract
// ---------------------------------------------------------------------------

/// Shared Studio data directory below the installation root.
pub const DATA_DIR: &str = "data/companion-studio";
/// Installed speech.cpp runtime (version pinned by `setup/start.ps1`).
pub const SPEECH_VENDOR: &str = "vendor/speech.cpp-0.12.0";
/// speech.cpp release archive kept by `setup/start.ps1`.
pub const SPEECH_ARCHIVE: &str = "vendor/speech-0.12.0-windows-x64-vulkan.zip";
/// Pinned SHA-256 of [`SPEECH_ARCHIVE`].
pub const SPEECH_ARCHIVE_SHA256: &str =
    "5270153c3ba690953a29469188c537fe3e801330ba52cae02dd525e298b2b5a9";
/// Bundled brain service executable.
pub const BRAIN_EXE: &str = "Brain_Cascade_Starter/target/release/brain-cascade.exe";
/// Default local brain endpoint.
pub const BRAIN_URL: &str = "http://127.0.0.1:8766";
/// Port used when the bundled brain service is started.
pub const BRAIN_PORT: u16 = 8766;
/// Official repository used for update checks.
pub const RELEASE_REPO: &str = "levox00/Kiku";
/// GitHub latest-release endpoint (stable releases only).
pub const RELEASE_API: &str =
    "https://api.github.com/repos/levox00/Kiku/releases/latest";
/// Canonical release page prefix.
pub const RELEASE_PAGE: &str = "https://github.com/levox00/Kiku/releases/tag/";
/// Canonical release asset download prefix.
pub const RELEASE_DOWNLOAD: &str =
    "https://github.com/levox00/Kiku/releases/download/";
/// File name Studio for Windows publishes with each stable release.
pub const STUDIO_ASSET: &str = "kiku-studio-windows-x64.zip";
/// Record written next to a staged asset.
pub const STAGED_UPDATE: &str = "staged.json";
/// Updates are staged below this directory inside the installation.
pub const UPDATE_STAGING: &str = "control/target/update-staged";
/// Refuse unexpectedly large release assets before reading them.
pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
/// More assets than this are not a plausible Kiku release.
pub const MAX_RELEASE_ASSETS: usize = 64;
/// Depth and entry budget for the speech.cpp search.
const SPEECH_SEARCH_DEPTH: usize = 8;
const SPEECH_SEARCH_BUDGET: usize = 4_096;

/// `<root>/data/companion-studio`.
pub fn data_dir(root: &Path) -> PathBuf {
    root.join(DATA_DIR)
}

/// `<root>/control/target/update-staged`.
pub fn staging_dir(root: &Path) -> PathBuf {
    root.join(UPDATE_STAGING)
}

/// Default Rust bot binary. An already running `kiku-bot` wins, then a built
/// debug/release binary below `bot/target`.
pub fn bot_binary(root: &Path) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let stem = exe.file_stem().and_then(|stem| stem.to_str()).unwrap_or("");
        if stem.eq_ignore_ascii_case("kiku-bot") {
            return exe;
        }
    }
    let name = if cfg!(windows) { "kiku-bot.exe" } else { "kiku-bot" };
    let debug = root.join("bot").join("target").join("debug").join(name);
    let release = root.join("bot").join("target").join("release").join(name);
    if debug.is_file() {
        debug
    } else if release.is_file() {
        release
    } else {
        debug
    }
}

fn absolute(root: &Path) -> PathBuf {
    if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(root))
            .unwrap_or_else(|_| root.to_path_buf())
    }
}

fn secret_key(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    crate::env::is_secret_env_key(key.as_str())
        || key.contains("TOKEN")
        || key.ends_with("_KEY")
        || key.contains("HF_")
}

// ---------------------------------------------------------------------------
// Errors and status codes
// ---------------------------------------------------------------------------

/// A launcher failure with the Studio status code it should report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherError {
    code: &'static str,
    message: String,
}

impl LauncherError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// The `KIKU_STUDIO_STATUS` value. Unknown codes fall back to `startup`,
    /// matching `studioMarker` in `setup/studio-session.mjs`.
    pub fn marker(&self) -> &'static str {
        bridge::STUDIO_CODES
            .iter()
            .copied()
            .find(|code| *code == self.code)
            .unwrap_or("startup")
    }
}

impl fmt::Display for LauncherError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for LauncherError {}

impl From<StudioError> for LauncherError {
    fn from(error: StudioError) -> Self {
        Self::new(error.status(), error.message())
    }
}

fn config_error(message: impl Into<String>) -> LauncherError {
    LauncherError::new("config", message)
}

fn startup_error(message: impl Into<String>) -> LauncherError {
    LauncherError::new("startup", message)
}

/// Exact line a managed launcher prints, or `None` for a manual host.
pub fn marker_line(session: Option<&StudioSession>, code: &str) -> Option<String> {
    let mut line = None;
    bridge::studio_marker_with(session, code, |text| line = Some(text.to_string()));
    line
}

/// Write `KIKU_STUDIO_STATUS=<code>` for a managed launch.
pub fn write_marker(session: Option<&StudioSession>, code: &str) {
    bridge::studio_marker(session, code);
}

// ---------------------------------------------------------------------------
// Launcher state
// ---------------------------------------------------------------------------

/// Model selection persisted by the Studio roster.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelState {
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default)]
    pub preferred: Option<String>,
}

impl ModelState {
    /// Read `model-state.json`. Missing or malformed state means an empty
    /// selection, exactly like the launcher's `readState` catch block.
    pub fn read(data_dir: &Path) -> Self {
        fs::read_to_string(data_dir.join("model-state.json"))
            .ok()
            .and_then(|body| serde_json::from_str(&body).ok())
            .unwrap_or_default()
    }

    /// `state.active ?? state.preferred ?? DEFAULT`, then migrate retired ids.
    pub fn selected(&self) -> String {
        let id = self
            .active
            .as_deref()
            .or(self.preferred.as_deref())
            .unwrap_or(DEFAULT_S2S_MODEL_ID);
        model_catalog::migrate_s2s_model_id(id)
    }
}

/// Read `control-settings.json`; malformed or missing settings are `{}`.
pub fn control_settings(data_dir: &Path) -> Value {
    fs::read_to_string(data_dir.join("control-settings.json"))
        .ok()
        .and_then(|body| serde_json::from_str(&body).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// `duplex` overrides `cascadeEnabled === false`; everything else is off.
pub fn duplex_enabled(data_dir: &Path) -> bool {
    let settings = control_settings(data_dir);
    if let Some(duplex) = settings.get("duplex").and_then(Value::as_bool) {
        return duplex;
    }
    settings
        .get("cascadeEnabled")
        .and_then(Value::as_bool)
        .is_some_and(|enabled| !enabled)
}

/// Find `speech.exe` below the pinned vendor directory.
///
/// The search ignores symlinks, caps depth and entries, and picks the first
/// path in sorted order so a launcher restart cannot pick a different runtime
/// merely because the directory order changed.
pub fn discover_speech_exe(root: &Path) -> Option<PathBuf> {
    let vendor = root.join(SPEECH_VENDOR);
    if !vendor.is_dir() {
        return None;
    }
    let mut budget = SPEECH_SEARCH_BUDGET;
    find_named_file(&vendor, "speech.exe", 0, &mut budget)
}

fn find_named_file(dir: &Path, name: &str, depth: usize, budget: &mut usize) -> Option<PathBuf> {
    if depth > SPEECH_SEARCH_DEPTH || *budget == 0 {
        return None;
    }
    let mut entries: Vec<_> = fs::read_dir(dir).ok()?.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if let Some(found) = find_named_file(&entry.path(), name, depth + 1, budget) {
                return Some(found);
            }
        } else if file_type.is_file()
            && entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
        {
            return Some(entry.path());
        }
    }
    None
}

/// Filesystem and session state shared by the launcher entry points.
#[derive(Debug, Clone)]
pub struct Launcher {
    root: PathBuf,
}

impl Launcher {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: absolute(&root.into()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn data_dir(&self) -> PathBuf {
        data_dir(&self.root)
    }

    pub fn model_state(&self) -> ModelState {
        ModelState::read(&self.data_dir())
    }

    pub fn duplex(&self) -> bool {
        duplex_enabled(&self.data_dir())
    }

    /// Explicit `HARU_SPEECH_EXE` first, then the installed vendor runtime.
    ///
    /// An explicit path that disappeared is an error: silently falling back
    /// would hide a broken runtime selection.
    pub fn speech_exe(
        &self,
        host: &HashMap<String, String>,
    ) -> Result<Option<PathBuf>, LauncherError> {
        let configured = host
            .get("HARU_SPEECH_EXE")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty());
        if let Some(value) = configured {
            let path = PathBuf::from(value);
            let path = if path.is_absolute() {
                path
            } else {
                self.root.join(path)
            };
            if path.is_file() {
                return Ok(Some(path));
            }
            return Err(startup_error(
                "The speech.cpp runtime is missing. Run START.cmd again to restore it.",
            ));
        }
        Ok(discover_speech_exe(&self.root))
    }

    /// Serialize launcher starts through `<root>/data/launcher.lock`.
    pub fn lock(&self) -> Result<LauncherGuard, LauncherError> {
        bridge::acquire_launcher_lock(&self.root).map_err(LauncherError::from)
    }

    /// Consume `KIKU_STUDIO_SESSION` and `KIKU_STUDIO_PARENT` from a copy of
    /// the environment. The returned session key never appears in logs.
    pub fn session(
        &self,
        env: &mut HashMap<String, String>,
    ) -> Result<Option<StudioSession>, LauncherError> {
        bridge::take_studio_session(env).map_err(LauncherError::from)
    }
}

/// Environment a managed Studio host passes to the child.
pub fn studio_host_env(
    _root: &Path,
    _entry: Option<&Path>,
    session: Option<&StudioSession>,
) -> Result<BTreeMap<String, String>, LauncherError> {
    let Some(session) = session else {
        return Ok(BTreeMap::new());
    };
    let mut env = BTreeMap::new();
    env.insert(
        "KIKU_STUDIO_SESSION".to_string(),
        session.key.clone(),
    );
    if session.parent > 0 {
        env.insert(
            "KIKU_STUDIO_PARENT".to_string(),
            session.parent.to_string(),
        );
    }
    Ok(env)
}

// ---------------------------------------------------------------------------
// Brain service plan
// ---------------------------------------------------------------------------

/// What the launcher should do about the local brain service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrainLaunch {
    /// Nothing to start. The reason is for a one-line launcher log.
    Disabled(String),
    /// Start the bundled service with `<database> serve --port <port>`.
    Start {
        exe: PathBuf,
        database: PathBuf,
        port: u16,
    },
}

/// Resolved brain endpoint and start decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrainPlan {
    pub url: String,
    pub launch: BrainLaunch,
}

/// Decide whether the bundled brain service can be started.
///
/// A configured non-default endpoint and a token-protected service are never
/// started locally. The read-only schema probe mirrors
/// `brainSchemaReady` and never migrates or creates the database.
pub fn brain_plan(root: &Path, data_dir: &Path, host: &HashMap<String, String>) -> BrainPlan {
    let configured = host
        .get("HARU_BRAIN_URL")
        .map(|value| value.trim().trim_end_matches('/'))
        .filter(|value| !value.is_empty());
    let url = configured.unwrap_or(BRAIN_URL).to_string();
    if url != BRAIN_URL {
        return BrainPlan {
            url,
            launch: BrainLaunch::Disabled("The configured service is external.".to_string()),
        };
    }
    let exe = root.join(BRAIN_EXE);
    let database = data_dir.join("studio.sqlite");
    if !exe.is_file() || !database.is_file() {
        return BrainPlan {
            url,
            launch: BrainLaunch::Disabled(
                "Service or migrated database missing; start the Brain service after setup."
                    .to_string(),
            ),
        };
    }
    if host
        .get("HARU_BRAIN_TOKEN")
        .is_some_and(|value| !value.trim().is_empty())
    {
        return BrainPlan {
            url,
            launch: BrainLaunch::Disabled(
                "Token-protected service must already be running.".to_string(),
            ),
        };
    }
    if !brain_schema_ready(&database) {
        return BrainPlan {
            url,
            launch: BrainLaunch::Disabled(
                "Database migration is incomplete or unreadable; the service was not started."
                    .to_string(),
            ),
        };
    }
    BrainPlan {
        url,
        launch: BrainLaunch::Start {
            exe,
            database,
            port: BRAIN_PORT,
        },
    }
}

fn brain_schema_ready(database: &Path) -> bool {
    let Ok(connection) = rusqlite::Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return false;
    };
    let Ok(mut statement) =
        connection.prepare("SELECT name FROM sqlite_master WHERE type='table'")
    else {
        return false;
    };
    let Ok(rows) = statement.query_map([], |row| row.get::<_, String>(0)) else {
        return false;
    };
    let found: HashSet<String> = rows.filter_map(Result::ok).collect();
    [
        "brain_import",
        "scopes",
        "people",
        "transcripts",
        "checkpoints",
        "memories",
        "events",
    ]
    .iter()
    .all(|table| found.contains(*table))
}

/// A short readiness probe; failures are never fatal for the bot.
pub async fn brain_available(url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_millis(700))
        .build()
    else {
        return false;
    };
    client
        .get(format!("{url}/health"))
        .send()
        .await
        .is_ok_and(|response| response.status().is_success())
}

// ---------------------------------------------------------------------------
// Start plan
// ---------------------------------------------------------------------------

/// Validated launch plan for the Rust bot.
pub struct StartPlan {
    root: PathBuf,
    data_dir: PathBuf,
    local: bool,
    config: Config,
    tools: Tools,
    session: Option<StudioSession>,
    speech_exe: Option<PathBuf>,
    duplex: bool,
    brain: BrainPlan,
    bot: PathBuf,
    env: BTreeMap<String, String>,
}

impl fmt::Debug for StartPlan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StartPlan")
            .field("root", &self.root)
            .field("data_dir", &self.data_dir)
            .field("local", &self.local)
            .field("session", &self.session)
            .field("speech_exe", &self.speech_exe)
            .field("duplex", &self.duplex)
            .field("brain", &self.brain)
            .field("bot", &self.bot)
            .field("env", &"<redacted>")
            .finish()
    }
}

impl StartPlan {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn local(&self) -> bool {
        self.local
    }

    pub fn duplex(&self) -> bool {
        self.duplex
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn tools(&self) -> &Tools {
        &self.tools
    }

    pub fn speech_exe(&self) -> Option<&Path> {
        self.speech_exe.as_deref()
    }

    pub fn brain(&self) -> &BrainPlan {
        &self.brain
    }

    pub fn bot(&self) -> &Path {
        &self.bot
    }

    /// Explicit child environment. Existing process variables are never
    /// inherited implicitly: [`Self::bot_command`] clears them first.
    pub fn environment(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// Redacted environment for logs and diagnostics.
    pub fn redacted_environment(&self) -> BTreeMap<String, String> {
        self.env
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    if secret_key(key) {
                        "<redacted>".to_string()
                    } else {
                        value.clone()
                    },
                )
            })
            .collect()
    }

    /// Re-check every path the plan depends on.
    pub fn validate(&self) -> Result<(), LauncherError> {
        if !self.bot.is_file() {
            return Err(startup_error(
                "The Rust bot binary is missing. Build it with cargo build --manifest-path bot/Cargo.toml.",
            ));
        }
        if let Some(speech) = &self.speech_exe {
            if !speech.is_file() {
                return Err(startup_error(
                    "The speech.cpp runtime is missing. Run START.cmd again to restore it.",
                ));
            }
        }
        for (key, value) in [("ffmpeg", &self.tools.ffmpeg), ("ffprobe", &self.tools.ffprobe)] {
            if value.is_empty() || !Path::new(value).is_file() {
                return Err(config_error(format!(
                    "Missing {key}. Rerun INSTALL.cmd."
                )));
            }
        }
        if let BrainLaunch::Start {
            exe, database, ..
        } = &self.brain.launch
        {
            if !exe.is_file() || !database.is_file() {
                return Err(startup_error(
                    "The bundled brain service is missing; start the Brain service after setup.",
                ));
            }
        }
        Ok(())
    }

    /// `ManagerConfig` for startup installs. The catalog is serialized from
    /// the shared Rust catalog so no JSON copy can drift.
    pub fn model_manager_config(&self, log: LogSink) -> ManagerConfig {
        let mut config = ManagerConfig::new(&self.root);
        config.data_dir = self.data_dir.clone();
        config.exe = self.speech_exe.clone();
        config.device = self
            .env
            .get("HARU_MODEL_DEVICE")
            .cloned()
            .unwrap_or_else(|| "gpu".to_string());
        // `ManagerConfig::new` derived the moshi device from its default
        // device; keep the two in sync after overriding the selection.
        let device = config.device.to_ascii_lowercase();
        config.moshi_device = if ["vulkan", "cuda", "metal", "cpu"]
            .iter()
            .any(|prefix| device.starts_with(prefix))
        {
            config.device.clone()
        } else {
            "Vulkan0".to_string()
        };
        config.python = if self.tools.python.is_empty() {
            None
        } else {
            Some(PathBuf::from(&self.tools.python))
        };
        config.ffmpeg = self.tools.ffmpeg.clone();
        config.hf_token = self.config.hf_token.clone();
        // Model and audio workers only inherit the safe system allowlist;
        // bot tokens, provider keys and the Studio session key stay out.
        config.env = safe_env_from(self.env.iter()).into_iter().collect();
        config.log = log;
        config.catalog = model_catalog::catalog()
            .iter()
            .filter_map(|model| serde_json::to_value(model).ok())
            .collect();
        config
    }

    /// A manager for [`Self::ensure_model`].
    pub fn model_manager(&self, log: LogSink) -> ModelManager {
        ModelManager::new(self.model_manager_config(log))
    }

    /// Install the selected duplex model if it is usable, installed nowhere
    /// and not marked for a manual download. Startup never fails because of a
    /// model: the bot starts and `/model` can retry.
    pub async fn ensure_model(&self, manager: &ModelManager, log: &LogSink) -> ModelPrep {
        if self.local || !self.duplex {
            return ModelPrep::Skipped;
        }
        let state = ModelState::read(&self.data_dir);
        let id = state.selected();
        let Some(model) = manager.find_model(&id) else {
            log(&format!(
                "[Models] Saved selection \"{}\" is not in this catalog. The bot will start; use /model to choose a supported model.",
                truncate(&id, 64)
            ));
            return ModelPrep::Unknown(id);
        };
        let label = model_label(&model).to_string();
        if !model_is_usable(&model) {
            let reason = model
                .get("support")
                .and_then(|support| support.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("this machine cannot run it");
            log(&format!(
                "[Models] {label} is not usable here: {reason} The bot will start; use /model to choose another model."
            ));
            return ModelPrep::Unusable {
                id,
                label,
                reason: reason.to_string(),
            };
        }
        if manager.installed(&model) {
            log(&format!("[Models] {label} is installed."));
            return ModelPrep::Installed(id);
        }
        if manual_download(&model) {
            log("[Models] Download this model explicitly in Models or /model. The bot will start without it.");
            return ModelPrep::Manual(id);
        }
        let total: u64 = model_files(&model)
            .iter()
            .filter_map(|file| file.get("size").and_then(Value::as_u64))
            .sum();
        log(&format!(
            "[Models] Downloading {label} ({}) from Hugging Face. Existing files are reused.",
            fmt_mb(total as f64 / 1_048_576.0)
        ));

        let sink = log.clone();
        let progress_label = label.clone();
        let last: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        let progress: ProgressSink = Arc::new(move |update: Value| {
            if update.get("phase").and_then(Value::as_str) != Some("download") {
                return;
            }
            let now = Instant::now();
            let mut last = match last.lock() {
                Ok(last) => last,
                Err(poisoned) => poisoned.into_inner(),
            };
            if last.is_some_and(|previous| now.duration_since(previous) < Duration::from_secs(2)) {
                return;
            }
            *last = Some(now);
            let percent = (update.get("percent").and_then(Value::as_f64).unwrap_or(0.0) * 100.0)
                .round() as i64;
            let received = update
                .get("received")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let total = update
                .get("total")
                .and_then(Value::as_u64)
                .unwrap_or(total);
            let speed = update.get("speed").and_then(Value::as_f64).unwrap_or(0.0);
            let suffix = if speed > 0.0 {
                format!(" · {:.1} MB/s", speed / 1_048_576.0)
            } else {
                String::new()
            };
            sink(&format!(
                "[Models] {}: {percent}% · {} / {}{suffix}",
                update
                    .get("file")
                    .and_then(Value::as_str)
                    .unwrap_or(&progress_label),
                fmt_mb(received as f64 / 1_048_576.0),
                fmt_mb(total as f64 / 1_048_576.0),
            ));
        });

        match manager.install(&id, Some(progress)).await {
            Ok(_) => {
                log(&format!(
                    "[Models] {label} downloaded and SHA-256 verified."
                ));
                ModelPrep::Downloaded(id)
            }
            Err(error) => {
                log(&format!("[Models] {}", error.message()));
                log("[Models] The bot will start without a loaded model. Use /model in Discord to retry the download or choose another model.");
                ModelPrep::Failed(error.message().to_string())
            }
        }
    }

    fn base_command(
        &self,
        exe: &Path,
        hidden: bool,
        env: &BTreeMap<String, String>,
    ) -> Command {
        let mut command = Command::new(exe);
        command.current_dir(&self.root);
        command.env_clear();
        for (key, value) in env {
            command.env(key, value);
        }
        command
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        if hidden {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        #[cfg(not(windows))]
        let _ = hidden;
        command
    }

    /// Command for the Rust `kiku-bot` runtime.
    pub fn bot_command(&self) -> Command {
        self.base_command(&self.bot, self.session.is_some(), &self.env)
    }

    /// Command for the bundled brain service, when the plan can start it.
    pub fn brain_command(&self) -> Option<Command> {
        let BrainLaunch::Start {
            exe,
            database,
            port,
        } = &self.brain.launch
        else {
            return None;
        };
        // The service only receives the safe system allowlist. Bot tokens,
        // provider keys and the Studio session key stay out of its environment.
        let safe: BTreeMap<String, String> =
            safe_env_from(self.env.iter()).into_iter().collect();
        let mut command = self.base_command(exe, true, &safe);
        command.arg(database).arg("serve").arg("--port").arg(port.to_string());
        Some(command)
    }

    /// Start the brain service when needed, then the bot. The brain is
    /// optional: a failed spawn leaves the bot running without it, like the
    /// JavaScript launcher.
    pub async fn spawn(&self) -> io::Result<StartedProcesses> {
        let mut brain = None;
        if self.brain_command().is_some() && !brain_available(&self.brain.url).await {
            if let Some(mut command) = self.brain_command() {
                if let Ok(mut child) = command.spawn() {
                    for _ in 0..30 {
                        if brain_available(&self.brain.url).await {
                            break;
                        }
                        if child.try_wait().ok().flatten().is_some() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    brain = Some(child);
                }
            }
        }
        let bot = match self.bot_command().spawn() {
            Ok(bot) => bot,
            Err(error) => {
                if let Some(mut child) = brain.take() {
                    let _ = child.kill();
                }
                return Err(error);
            }
        };
        Ok(StartedProcesses { brain, bot })
    }
}

/// A model startup outcome for the launcher summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPrep {
    Skipped,
    Unknown(String),
    Unusable {
        id: String,
        label: String,
        reason: String,
    },
    Installed(String),
    Manual(String),
    Downloaded(String),
    Failed(String),
}

/// Child processes owned by a managed launcher.
pub struct StartedProcesses {
    pub brain: Option<Child>,
    pub bot: Child,
}

/// Build a start plan from the real process environment.
pub fn plan_start(root: &Path, local: bool) -> Result<StartPlan, LauncherError> {
    let host: HashMap<String, String> = std::env::vars().collect();
    plan_start_with(root, local, &host, None)
}

/// Injectable start plan used by tests and the desktop launcher.
pub fn plan_start_with(
    root: &Path,
    local: bool,
    host: &HashMap<String, String>,
    binary: Option<PathBuf>,
) -> Result<StartPlan, LauncherError> {
    let root = absolute(root);
    let config = load_config(&root, local)
        .map_err(|error| config_error(error.message()))?;
    let tools = load_tools(&root).map_err(|error| config_error(error.message()))?;

    let mut session_env = host.clone();
    let launcher = Launcher::new(root.clone());
    let session = launcher.session(&mut session_env)?;
    let studio = studio_host_env(
        &root,
        config.entry.as_deref(),
        session.as_ref(),
    )?;

    let speech_exe = launcher.speech_exe(host)?;
    let data_dir = launcher.data_dir();
    let duplex = launcher.duplex();
    let brain = brain_plan(&root, &data_dir, host);
    let bot = binary
        .map(|path| if path.is_absolute() { path } else { root.join(path) })
        .unwrap_or_else(|| bot_binary(&root));

    let env = launch_environment(
        &root,
        &data_dir,
        local,
        &config,
        &tools,
        session.as_ref(),
        speech_exe.as_deref(),
        host,
        &studio,
    );

    let plan = StartPlan {
        root,
        data_dir,
        local,
        config,
        tools,
        session,
        speech_exe,
        duplex,
        brain,
        bot,
        env,
    };
    plan.validate()?;
    Ok(plan)
}

#[allow(clippy::too_many_arguments)]
fn launch_environment(
    root: &Path,
    data_dir: &Path,
    local: bool,
    config: &Config,
    tools: &Tools,
    session: Option<&StudioSession>,
    speech_exe: Option<&Path>,
    host: &HashMap<String, String>,
    studio: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> =
        safe_env_from(host.iter()).into_iter().collect();
    let mut put = |key: &str, value: String| {
        env.insert(key.to_string(), value);
    };

    put("KIKU_ROOT", root.display().to_string());
    let (token, guild, operators) = if local {
        (String::new(), String::new(), String::new())
    } else {
        (
            config.token.clone().unwrap_or_default(),
            config.guild.clone().unwrap_or_default(),
            config.operators.join(","),
        )
    };
    put("DISCORD_TOKEN", token);
    put("DISCORD_GUILD_ID", guild);
    put("DISCORD_OPERATOR_IDS", operators);
    put("HARU_PYTHON", tools.python.clone());
    put(
        "HARU_SPEECH_EXE",
        speech_exe
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
    );
    put(
        "HARU_MODEL_DEVICE",
        host.get("HARU_MODEL_DEVICE")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .unwrap_or("gpu")
            .to_string(),
    );
    put("FFMPEG_PATH", tools.ffmpeg.clone());
    put("FFPROBE_PATH", tools.ffprobe.clone());
    put("HARU_DATA_DIR", data_dir.display().to_string());
    put("HARU_HF_TOKEN", config.hf_token.clone());
    put(
        "HARU_BRAIN_URL",
        host.get("HARU_BRAIN_URL").cloned().unwrap_or_default(),
    );
    put(
        "HARU_BRAIN_TOKEN",
        host.get("HARU_BRAIN_TOKEN").cloned().unwrap_or_default(),
    );
    put("KIKU_VOICE_ENDPOINT", endpoint(config.voice_endpoint).to_string());
    put("KIKU_VOICE_SENTENCE", sentence(config.voice_sentence).to_string());
    put(
        "KIKU_VOICE_DIALOG_DRAFT",
        flag(config.voice_dialog_draft).to_string(),
    );
    put("KIKU_DIALOG_MTP", flag(config.dialog_mtp).to_string());
    put("KIKU_SOV_OMNI_URL", config.sov_omni_url.clone());
    put("KIKU_SOV_OMNI_KEY", config.sov_omni_key.clone());
    for (key, value) in &config.discord_options {
        put(key, value.clone());
    }
    for (key, value) in &config.cascade_overrides {
        put(key, value.clone());
    }
    // `setup/config.mjs` only exposes speech provider keys for the bundled
    // host. Read the same `.env` values once more here; the Rust runtime reads
    // them from its own process environment at startup.
    let file = read_env_file(&root.join(".env")).unwrap_or_default();
    for key in [
        "KIKU_FISH_API_KEY",
        "KIKU_ELEVENLABS_API_KEY",
        "KIKU_OPENROUTER_API_KEY",
    ] {
        let value = match host.get(key) {
            Some(value) => value.trim().to_string(),
            None => file
                .get(key)
                .map(|value| value.trim().to_string())
                .unwrap_or_default(),
        };
        if !value.is_empty() {
            put(key, value);
        }
    }
    for (key, value) in studio {
        put(key, value.clone());
    }
    put("KIKU_LOCAL_HOST", if local { "1" } else { "0" }.to_string());
    put("KIKU_NERVE_DRAFT", flag(config.nerve_draft).to_string());
    put(
        "KIKU_NEMOTRON_DEVICE",
        nemotron(config.nemotron_device).to_string(),
    );
    put(
        "KIKU_VOICE_SAVED_CLOCK",
        flag(config.voice_saved_clock).to_string(),
    );
    put(
        "KIKU_VOICE_DIRECT_MEMORY",
        flag(config.voice_direct_memory).to_string(),
    );

    // The session key is only real for a managed launch. Never synthesize a
    // marker for a manual host.
    if session.is_none() {
        env.remove("KIKU_STUDIO_SESSION");
        env.remove("KIKU_STUDIO_PARENT");
    }
    env
}

fn endpoint(value: VoiceEndpoint) -> &'static str {
    match value {
        VoiceEndpoint::Standard => "standard",
        VoiceEndpoint::Continuation => "continuation",
        VoiceEndpoint::Cohere => "cohere",
    }
}

fn sentence(value: VoiceSentence) -> &'static str {
    match value {
        VoiceSentence::Sentence => "sentence",
        VoiceSentence::Clause => "clause",
    }
}

fn nemotron(value: NemotronDevice) -> &'static str {
    match value {
        NemotronDevice::Auto => "auto",
        NemotronDevice::Cpu => "cpu",
        NemotronDevice::Cuda => "cuda",
    }
}

fn flag(value: bool) -> &'static str {
    if value {
        "1"
    } else {
        "0"
    }
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

// ---------------------------------------------------------------------------
// Release metadata and asset selection
// ---------------------------------------------------------------------------

/// One trusted asset of a stable release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Lowercase hex SHA-256 when GitHub publishes a `sha256:` digest.
    pub digest: Option<String>,
}

/// Verified stable release metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub commit: Option<String>,
    pub url: String,
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&ReleaseAsset> {
        select_asset(&self.assets, name)
    }
}

fn release_error() -> UpdateError {
    UpdateError::new("release")
}

fn network_error() -> UpdateError {
    UpdateError::new("network")
}

fn archive_error() -> UpdateError {
    UpdateError::new("archive")
}

/// Read the installed Studio version from `package.json` as a release tag.
pub fn current_version(root: &Path) -> Result<String, UpdateError> {
    let body = fs::read_to_string(root.join("package.json")).map_err(|_| release_error())?;
    let package: Value = serde_json::from_str(&body).map_err(|_| release_error())?;
    let version = package
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(release_error)?;
    let tag = format!("v{version}");
    if !is_release_tag(&tag) {
        return Err(release_error());
    }
    Ok(tag)
}

/// Parse a GitHub release payload. `Ok(None)` means the installed version is
/// current; metadata is still validated first, mirroring the JavaScript
/// updater.
pub fn parse_release(value: &Value, current: &str) -> Result<Option<Release>, UpdateError> {
    if value.get("draft").and_then(Value::as_bool) != Some(false)
        || value.get("prerelease").and_then(Value::as_bool) != Some(false)
    {
        return Err(release_error());
    }
    let tag = value
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(release_error)?;
    if !is_release_tag(tag) {
        return Err(release_error());
    }
    let url = value
        .get("html_url")
        .and_then(Value::as_str)
        .ok_or_else(release_error)?;
    if url != format!("{RELEASE_PAGE}{tag}") {
        return Err(release_error());
    }
    if !newer(tag, current)? {
        return Ok(None);
    }
    let commit = value
        .get("target_commitish")
        .and_then(Value::as_str)
        .filter(|value| is_release_commit(value))
        .map(str::to_string);
    let assets = match value.get("assets") {
        None => Vec::new(),
        Some(Value::Array(assets)) => {
            if assets.len() > MAX_RELEASE_ASSETS {
                return Err(release_error());
            }
            assets
                .iter()
                .filter_map(|asset| parse_asset(asset, tag))
                .collect()
        }
        Some(_) => return Err(release_error()),
    };
    Ok(Some(Release {
        tag: tag.to_string(),
        commit,
        url: url.to_string(),
        assets,
    }))
}

fn parse_asset(value: &Value, tag: &str) -> Option<ReleaseAsset> {
    let name = value.get("name")?.as_str()?;
    if !safe_file_name(name) {
        return None;
    }
    let size = value.get("size")?.as_u64()?;
    if size == 0 || size > MAX_DOWNLOAD_BYTES {
        return None;
    }
    let url = value.get("browser_download_url")?.as_str()?;
    if url != format!("{RELEASE_DOWNLOAD}{tag}/{name}") {
        return None;
    }
    let digest = match value.get("digest") {
        None | Some(Value::Null) => None,
        Some(digest) => {
            let digest = digest.as_str()?;
            let hash = digest.strip_prefix("sha256:")?;
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return None;
            }
            Some(hash.to_string())
        }
    };
    Some(ReleaseAsset {
        name: name.to_string(),
        url: url.to_string(),
        size,
        digest,
    })
}

/// Pick the exact asset for this platform. The match is case-insensitive to
/// tolerate a renamed archive, but never falls back to a different file.
pub fn select_asset<'a>(
    assets: &'a [ReleaseAsset],
    name: &str,
) -> Option<&'a ReleaseAsset> {
    assets
        .iter()
        .find(|asset| asset.name == name)
        .or_else(|| {
            assets
                .iter()
                .find(|asset| asset.name.eq_ignore_ascii_case(name))
        })
}

/// Asset Studio for Windows publishes.
pub fn update_asset_name() -> &'static str {
    STUDIO_ASSET
}

/// Fetch the latest stable release. No update is installed or prepared by
/// this call; the result only describes the release.
pub async fn latest_release(current: &str) -> Result<Option<Release>, UpdateError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| network_error())?;
    let response = client
        .get(RELEASE_API)
        .header(ACCEPT, "application/vnd.github+json")
        .header(USER_AGENT, "Kiku-Studio")
        .send()
        .await
        .map_err(|_| network_error())?;
    if !response.status().is_success() {
        return Err(network_error());
    }
    let value: Value = response.json().await.map_err(|_| network_error())?;
    parse_release(&value, current)
}

// ---------------------------------------------------------------------------
// Staged update record
// ---------------------------------------------------------------------------

/// Verified download waiting for a confirmed restart. This is data only:
/// nothing in this module moves it into the live installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StagedUpdate {
    pub schema: u32,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub asset: String,
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
    pub staged_at: u64,
}

impl StagedUpdate {
    pub fn new(
        version: impl Into<String>,
        commit: Option<String>,
        asset: impl Into<String>,
        file: impl Into<String>,
        bytes: u64,
        sha256: impl Into<String>,
    ) -> Result<Self, UpdateError> {
        let record = Self {
            schema: 1,
            version: version.into(),
            commit,
            asset: asset.into(),
            file: file.into(),
            bytes,
            sha256: sha256.into(),
            staged_at: now_ms(),
        };
        record.validate()?;
        Ok(record)
    }

    pub fn validate(&self) -> Result<(), UpdateError> {
        if self.schema != 1
            || !is_release_tag(&self.version)
            || self
                .commit
                .as_deref()
                .is_some_and(|commit| !is_release_commit(commit))
            || !safe_file_name(&self.asset)
            || !safe_file_name(&self.file)
            || self.bytes == 0
            || self.bytes > MAX_DOWNLOAD_BYTES
            || !is_sha256(&self.sha256)
        {
            return Err(release_error());
        }
        Ok(())
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Bounded path of the downloaded file inside `staging`.
    pub fn file_path(&self, staging: &Path) -> Result<PathBuf, UpdateError> {
        self.validate()?;
        Ok(staging.join(&self.file))
    }
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '+'))
}

/// `staging/staged.json`.
pub fn staged_file(staging: &Path) -> PathBuf {
    staging.join(STAGED_UPDATE)
}

/// Write the staged-update record atomically.
pub fn write_staged(staging: &Path, record: &StagedUpdate) -> Result<PathBuf, UpdateError> {
    record.validate()?;
    fs::create_dir_all(staging).map_err(|_| archive_error())?;
    let path = staged_file(staging);
    let temp = staging.join(format!("{STAGED_UPDATE}.tmp"));
    let body = serde_json::to_vec_pretty(record).map_err(|_| release_error())?;
    fs::write(&temp, body).map_err(|_| archive_error())?;
    let _ = fs::remove_file(&path);
    fs::rename(&temp, &path).map_err(|_| archive_error())?;
    Ok(path)
}

/// Read a staged record. A missing file is `Ok(None)`; an invalid record is
/// rejected instead of being repaired.
pub fn read_staged(staging: &Path) -> Result<Option<StagedUpdate>, UpdateError> {
    let body = match fs::read_to_string(staged_file(staging)) {
        Ok(body) => body,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(archive_error()),
    };
    let record: StagedUpdate =
        serde_json::from_str(&body).map_err(|_| release_error())?;
    record.validate()?;
    Ok(Some(record))
}

/// Forget a staged update. The downloaded file is left for inspection.
pub fn clear_staged(staging: &Path) -> io::Result<()> {
    match fs::remove_file(staged_file(staging)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Write a downloaded asset into `staging`, verify its size and optional
/// digest, and record it. No binary is executed and no file leaves staging.
pub fn stage_bytes(
    staging: &Path,
    version: &str,
    commit: Option<&str>,
    asset: &ReleaseAsset,
    bytes: &[u8],
) -> Result<StagedUpdate, UpdateError> {
    if !is_release_tag(version)
        || commit.is_some_and(|commit| !is_release_commit(commit))
        || !safe_file_name(&asset.name)
        || bytes.len() as u64 != asset.size
        || asset.size > MAX_DOWNLOAD_BYTES
    {
        return Err(release_error());
    }
    let digest = sha256_hex(bytes);
    if asset
        .digest
        .as_deref()
        .is_some_and(|expected| expected != digest)
    {
        return Err(release_error());
    }
    fs::create_dir_all(staging).map_err(|_| archive_error())?;
    let path = staging.join(&asset.name);
    let partial = staging.join(format!(".{}.partial", asset.name));
    fs::write(&partial, bytes).map_err(|_| archive_error())?;
    let _ = fs::remove_file(&path);
    fs::rename(&partial, &path).map_err(|_| archive_error())?;
    let record = StagedUpdate::new(
        version,
        commit.map(str::to_string),
        asset.name.clone(),
        asset.name.clone(),
        asset.size,
        digest,
    )?;
    write_staged(staging, &record)?;
    Ok(record)
}

/// Download one selected asset into staging. Redirects are followed because
/// GitHub serves assets from a short-lived object URL; the selected URL itself
/// is pinned to `github.com/levox00/Kiku/releases/download/<tag>/`.
pub async fn download_release(
    staging: &Path,
    release: &Release,
    asset: &ReleaseAsset,
) -> Result<StagedUpdate, UpdateError> {
    if !is_release_tag(&release.tag)
        || !safe_file_name(&asset.name)
        || asset.url != format!("{RELEASE_DOWNLOAD}{}/{}", release.tag, asset.name)
        || !release.assets.iter().any(|candidate| candidate == asset)
    {
        return Err(release_error());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| network_error())?;
    let response = client
        .get(&asset.url)
        .header(USER_AGENT, "Kiku-Studio")
        .send()
        .await
        .map_err(|_| network_error())?;
    if !response.status().is_success() {
        return Err(network_error());
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_DOWNLOAD_BYTES)
    {
        return Err(release_error());
    }
    let bytes = response.bytes().await.map_err(|_| network_error())?;
    if bytes.len() as u64 > MAX_DOWNLOAD_BYTES {
        return Err(release_error());
    }
    stage_bytes(
        staging,
        &release.tag,
        release.commit.as_deref(),
        asset,
        &bytes,
    )
}

/// Allow installation only when no call is active and the staged file still
/// matches the recorded size and digest.
pub fn install_check(
    staging: &Path,
    staged: &StagedUpdate,
    call_active: bool,
) -> Result<PathBuf, UpdateError> {
    if call_active {
        return Err(UpdateError::new("busy"));
    }
    let path = staged.file_path(staging)?;
    let metadata = fs::metadata(&path).map_err(|_| release_error())?;
    if !metadata.is_file() || metadata.len() != staged.bytes {
        return Err(release_error());
    }
    let digest = digest_file(&path).map_err(|_| archive_error())?;
    if digest != staged.sha256 {
        return Err(release_error());
    }
    Ok(path)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn digest_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "1111111111111111111111111111111111111111";

    fn config_text() -> &'static str {
        "DISCORD_TOKEN=fixture.not.a.real.token\nDISCORD_GUILD_ID=123456789012345678\nDISCORD_OPERATOR_IDS=123456789012345679, 123456789012345680\nHF_TOKEN=fixture-hf\nKIKU_FISH_API_KEY=fixture-fish\n"
    }

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("setup")).unwrap();
        std::fs::write(dir.path().join("setup").join("studio-host.mjs"), "").unwrap();
        std::fs::write(dir.path().join(".env"), config_text()).unwrap();
        let exe = dir.path().join("setup").join("studio-host.mjs");
        std::fs::write(
            dir.path().join("setup").join("tools.json"),
            json!({
                "node": exe,
                "ffmpeg": exe,
                "ffprobe": exe,
                "python": exe,
            })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("bot/target/debug")).unwrap();
        std::fs::write(bot_path(dir.path()), b"").unwrap();
        std::fs::create_dir_all(dir.path().join(SPEECH_VENDOR).join("runtime")).unwrap();
        std::fs::write(dir.path().join(SPEECH_VENDOR).join("runtime/speech.exe"), b"").unwrap();
        dir
    }

    fn bot_path(root: &Path) -> PathBuf {
        root.join("bot").join("target").join("debug").join(if cfg!(windows) {
            "kiku-bot.exe"
        } else {
            "kiku-bot"
        })
    }

    fn host(root: &Path) -> HashMap<String, String> {
        HashMap::from([
            ("Path".to_string(), "fixture-path".to_string()),
            ("SystemRoot".to_string(), "fixture-root".to_string()),
            (
                "NODE_OPTIONS".to_string(),
                "--require malicious".to_string(),
            ),
            (
                "HARU_SPEECH_EXE".to_string(),
                root.join(SPEECH_VENDOR)
                    .join("runtime/speech.exe")
                    .display()
                    .to_string(),
            ),
            ("HARU_MODEL_DEVICE".to_string(), "VulkanMock".to_string()),
        ])
    }

    fn release_json(tag: &str) -> Value {
        let digest = sha256_hex(b"kiku");
        json!({
            "draft": false,
            "prerelease": false,
            "tag_name": tag,
            "target_commitish": COMMIT,
            "html_url": format!("{RELEASE_PAGE}{tag}"),
            "assets": [
                {
                    "name": "notes.txt",
                    "size": 5,
                    "browser_download_url": format!("{RELEASE_DOWNLOAD}{tag}/notes.txt"),
                },
                {
                    "name": STUDIO_ASSET,
                    "size": 4,
                    "digest": format!("sha256:{digest}"),
                    "browser_download_url": format!("{RELEASE_DOWNLOAD}{tag}/{STUDIO_ASSET}"),
                },
                {
                    "name": "spoof.zip",
                    "size": 4,
                    "browser_download_url": format!("https://example.com/{tag}/spoof.zip"),
                }
            ]
        })
    }

    fn trusted_asset(bytes: &[u8]) -> ReleaseAsset {
        ReleaseAsset {
            name: STUDIO_ASSET.to_string(),
            url: format!("{RELEASE_DOWNLOAD}v1.0.0/{STUDIO_ASSET}"),
            size: bytes.len() as u64,
            digest: Some(sha256_hex(bytes)),
        }
    }

    fn session() -> StudioSession {
        StudioSession {
            key: "0123456789abcdef0123456789abcdef".to_string(),
            parent: 42,
        }
    }

    #[test]
    fn release_versions_compare_numerically_and_reject_other_tags() {
        assert_eq!(newer("v1.0.0", "v0.99.99"), Ok(true));
        assert_eq!(newer("v0.10.0", "v0.9.9"), Ok(true));
        assert_eq!(newer("v0.10.0", "v0.10.0"), Ok(false));
        assert_eq!(newer("v2.0.1", "v0.10.0"), Ok(true));
        for tag in ["0.1", "main", "v01.2.3", "v2.0.0-rc.2", "v2.3.4/extra"] {
            assert!(newer(tag, "v0.1.0").is_err(), "{tag}");
        }
        assert!(is_release_tag("v0.40.0"));
        assert!(!is_release_tag("v0.40"));
        assert!(is_release_commit(COMMIT));
        assert!(!is_release_commit("main"));
    }

    #[test]
    fn release_metadata_is_validated_and_current_versions_are_ignored() {
        let release = parse_release(&release_json("v1.0.0"), "v0.9.0")
            .unwrap()
            .unwrap();
        assert_eq!(release.tag, "v1.0.0");
        assert_eq!(release.commit.as_deref(), Some(COMMIT));
        assert_eq!(release.assets.len(), 2);
        assert!(parse_release(&release_json("v1.0.0"), "v1.0.0")
            .unwrap()
            .is_none());
        assert!(parse_release(&release_json("v1.0.0"), "v2.0.0")
            .unwrap()
            .is_none());

        for change in [
            json!({"draft": true}),
            json!({"prerelease": true}),
            json!({"html_url": "https://example.com/release"}),
            json!({"tag_name": "main"}),
        ] {
            let mut value = release_json("v1.0.0");
            for (key, replacement) in change.as_object().unwrap() {
                value[key.as_str()] = replacement.clone();
            }
            assert_eq!(
                parse_release(&value, "v0.1.0").unwrap_err().code(),
                "release"
            );
        }

        let mut value = release_json("v1.0.0");
        value["target_commitish"] = json!("main");
        assert!(parse_release(&value, "v0.1.0")
            .unwrap()
            .unwrap()
            .commit
            .is_none());
    }

    #[test]
    fn only_the_expected_release_asset_is_selected() {
        let release = parse_release(&release_json("v1.0.0"), "v0.9.0")
            .unwrap()
            .unwrap();
        let selected = release.asset(update_asset_name()).unwrap();
        assert_eq!(selected.name, STUDIO_ASSET);
        assert!(selected.digest.is_some());
        assert!(release.asset("spoof.zip").is_none());
        assert!(release.asset("kiku-studio.zip").is_none());

        let assets = [
            ReleaseAsset {
                name: "kiku-studio-windows-x64.ZIP".to_string(),
                url: String::new(),
                size: 1,
                digest: None,
            },
            ReleaseAsset {
                name: STUDIO_ASSET.to_string(),
                url: String::new(),
                size: 1,
                digest: None,
            },
        ];
        assert_eq!(
            select_asset(&assets, STUDIO_ASSET).unwrap().name,
            STUDIO_ASSET
        );
        assert!(select_asset(&assets, "other.zip").is_none());
    }

    #[test]
    fn staged_update_json_round_trips_and_rejects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"kiku";
        let asset = trusted_asset(bytes);
        let record = stage_bytes(dir.path(), "v1.0.0", Some(COMMIT), &asset, bytes).unwrap();
        assert_eq!(record.bytes, 4);
        let read = read_staged(dir.path()).unwrap().unwrap();
        assert_eq!(read, record);

        let text = std::fs::read_to_string(staged_file(dir.path())).unwrap();
        assert!(text.contains("\"version\": \"v1.0.0\""));
        assert!(text.contains("\"stagedAt\""));
        assert!(!text.to_ascii_lowercase().contains("token"));

        let mut value = record.to_value();
        value["sha256"] = json!("not-a-hash");
        std::fs::write(staged_file(dir.path()), value.to_string()).unwrap();
        assert_eq!(read_staged(dir.path()).unwrap_err().code(), "release");

        let mut value = record.to_value();
        value["file"] = json!("../escape.zip");
        std::fs::write(staged_file(dir.path()), value.to_string()).unwrap();
        assert_eq!(read_staged(dir.path()).unwrap_err().code(), "release");
    }

    #[test]
    fn installation_waits_for_an_idle_host_and_verifies_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"kiku";
        let asset = trusted_asset(bytes);
        let record = stage_bytes(dir.path(), "v1.0.0", Some(COMMIT), &asset, bytes).unwrap();
        assert_eq!(
            install_check(dir.path(), &record, true).unwrap_err().code(),
            "busy"
        );
        assert_eq!(
            install_check(dir.path(), &record, false).unwrap(),
            dir.path().join(STUDIO_ASSET)
        );

        std::fs::write(dir.path().join(STUDIO_ASSET), b"KIKU").unwrap();
        assert_eq!(
            install_check(dir.path(), &record, false).unwrap_err().code(),
            "release"
        );

        let wrong = ReleaseAsset {
            digest: Some("0".repeat(64)),
            ..trusted_asset(bytes)
        };
        assert_eq!(
            stage_bytes(dir.path(), "v1.0.0", Some(COMMIT), &wrong, bytes)
                .unwrap_err()
                .code(),
            "release"
        );
    }

    #[test]
    fn marker_codes_are_filtered_and_manual_hosts_stay_silent() {
        assert_eq!(marker_line(None, "ready"), None);
        let session = session();
        assert_eq!(
            marker_line(Some(&session), "ready").as_deref(),
            Some("KIKU_STUDIO_STATUS=ready")
        );
        assert_eq!(
            marker_line(Some(&session), "failedtools").as_deref(),
            Some("KIKU_STUDIO_STATUS=startup")
        );
        for code in bridge::STUDIO_CODES {
            let expected = format!("KIKU_STUDIO_STATUS={code}");
            assert_eq!(
                marker_line(Some(&session), code).as_deref(),
                Some(expected.as_str())
            );
        }
        assert_eq!(
            LauncherError::new("locked", "busy").marker(),
            "locked"
        );
        assert_eq!(
            LauncherError::new("failedtools", "busy").marker(),
            "startup"
        );
    }

    #[test]
    fn start_plan_validates_tools_and_configuration() {
        let dir = fixture();
        std::fs::remove_file(dir.path().join("setup").join("tools.json")).unwrap();
        let error = plan_start_with(
            dir.path(),
            false,
            &host(dir.path()),
            Some(bot_path(dir.path())),
        )
        .unwrap_err();
        assert_eq!(error.code(), "config");
        assert!(error.message().contains("INSTALL"));

        let dir = fixture();
        std::fs::remove_file(dir.path().join(".env")).unwrap();
        let error = plan_start_with(
            dir.path(),
            false,
            &host(dir.path()),
            Some(bot_path(dir.path())),
        )
        .unwrap_err();
        assert_eq!(error.code(), "config");
        assert!(error.message().contains("Missing .env"));

        let dir = fixture();
        let mut host = host(dir.path());
        host.insert(
            "HARU_SPEECH_EXE".to_string(),
            dir.path().join("missing.exe").display().to_string(),
        );
        let error = plan_start_with(
            dir.path(),
            false,
            &host,
            Some(bot_path(dir.path())),
        )
        .unwrap_err();
        assert_eq!(error.code(), "startup");
        assert!(error.message().contains("speech.cpp"));
    }

    #[test]
    fn start_plan_keeps_the_managed_environment_contract() {
        let dir = fixture();
        let plan = plan_start_with(
            dir.path(),
            false,
            &host(dir.path()),
            Some(bot_path(dir.path())),
        )
        .unwrap();
        assert!(!plan.local());
        let env = plan.environment();
        assert_eq!(env["DISCORD_TOKEN"], "fixture.not.a.real.token");
        assert_eq!(env["DISCORD_GUILD_ID"], "123456789012345678");
        assert_eq!(
            env["DISCORD_OPERATOR_IDS"],
            "123456789012345679,123456789012345680"
        );
        let data_dir = plan.data_dir().display().to_string();
        assert_eq!(env["HARU_DATA_DIR"].as_str(), data_dir.as_str());
        assert_eq!(env["HARU_MODEL_DEVICE"], "VulkanMock");
        assert_eq!(env["KIKU_LOCAL_HOST"], "0");
        assert_eq!(env["KIKU_VOICE_ENDPOINT"], "standard");
        assert_eq!(env["KIKU_NERVE_DRAFT"], "1");
        assert_eq!(env["HARU_HF_TOKEN"], "fixture-hf");
        assert_eq!(env["KIKU_FISH_API_KEY"], "fixture-fish");
        assert!(!env.contains_key("NODE_OPTIONS"));
        assert!(env["HARU_SPEECH_EXE"].ends_with("speech.exe"));
        assert!(!format!("{plan:?}").contains("fixture.not.a.real.token"));
        assert_eq!(plan.redacted_environment()["DISCORD_TOKEN"], "<redacted>");
        assert_eq!(plan.redacted_environment()["HARU_HF_TOKEN"], "<redacted>");
        assert_eq!(
            plan.redacted_environment()["KIKU_FISH_API_KEY"],
            "<redacted>"
        );
        assert!(!env.contains_key("KIKU_STUDIO_SESSION"));
        let manager = plan.model_manager_config(crate::model_manager::noop_log());
        assert!(!manager.catalog.is_empty());
        assert_eq!(manager.device, "VulkanMock");
        assert_eq!(manager.moshi_device, "VulkanMock");
        assert_eq!(manager.data_dir.as_path(), plan.data_dir());
        assert!(!manager.env.contains_key("DISCORD_TOKEN"));
        assert!(!manager.env.contains_key("KIKU_FISH_API_KEY"));
        assert!(!manager.env.contains_key("KIKU_STUDIO_SESSION"));
        assert!(manager.env.contains_key("Path"));
        assert_eq!(manager.exe.as_deref(), plan.speech_exe());

        let key = session().key;
        let mut managed_host = host(dir.path());
        managed_host.insert("KIKU_STUDIO_SESSION".to_string(), key.clone());
        managed_host.insert("KIKU_STUDIO_PARENT".to_string(), "42".to_string());
        let managed = plan_start_with(
            dir.path(),
            false,
            &managed_host,
            Some(bot_path(dir.path())),
        )
        .unwrap();
        assert_eq!(
            managed.environment()["KIKU_STUDIO_SESSION"].as_str(),
            key.as_str()
        );
        assert_eq!(
            managed.environment()["KIKU_STUDIO_PARENT"].as_str(),
            "42"
        );

        let local = plan_start_with(
            dir.path(),
            true,
            &host(dir.path()),
            Some(bot_path(dir.path())),
        )
        .unwrap();
        assert!(local.local());
        assert_eq!(local.environment()["KIKU_LOCAL_HOST"], "1");
        assert_eq!(local.environment()["DISCORD_TOKEN"], "");
        assert_eq!(
            local.environment()["DISCORD_GUILD_ID"],
            ""
        );
    }

    #[test]
    fn a_legacy_custom_entry_is_ignored_by_the_rust_runtime() {
        let dir = fixture();
        std::fs::create_dir_all(dir.path().join("custom")).unwrap();
        std::fs::write(dir.path().join("custom/bot.mjs"), "").unwrap();
        std::fs::write(
            dir.path().join(".env"),
            format!("{}BOT_ENTRY=custom/bot.mjs\n", config_text()),
        )
        .unwrap();
        let mut host = host(dir.path());
        host.insert(
            "KIKU_STUDIO_SESSION".to_string(),
            session().key,
        );
        host.insert("KIKU_STUDIO_PARENT".to_string(), "42".to_string());
        let plan = plan_start_with(
            dir.path(),
            false,
            &host,
            Some(bot_path(dir.path())),
        )
        .unwrap();
        assert_eq!(
            plan.environment().get("KIKU_STUDIO_SESSION").map(String::as_str),
            Some(session().key.as_str())
        );
    }

    #[test]
    fn model_state_prefers_active_then_preferred_and_migrates_retired_ids() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        assert_eq!(ModelState::read(data).selected(), DEFAULT_S2S_MODEL_ID);

        std::fs::write(
            data.join("model-state.json"),
            json!({"active": "haru-q4", "preferred": "haru-q5"}).to_string(),
        )
        .unwrap();
        assert_eq!(ModelState::read(data).selected(), "haru-q6");

        std::fs::write(
            data.join("model-state.json"),
            json!({"active": null, "preferred": "haru-q8"}).to_string(),
        )
        .unwrap();
        assert_eq!(ModelState::read(data).selected(), "haru-q6");

        std::fs::write(data.join("model-state.json"), "{not json").unwrap();
        assert_eq!(ModelState::read(data).selected(), DEFAULT_S2S_MODEL_ID);
    }

    #[test]
    fn duplex_settings_and_speech_discovery_are_bounded() {
        let dir = fixture();
        let launcher = Launcher::new(dir.path());
        assert!(!launcher.duplex());
        std::fs::create_dir_all(launcher.data_dir()).unwrap();
        std::fs::write(
            launcher.data_dir().join("control-settings.json"),
            json!({"cascadeEnabled": false}).to_string(),
        )
        .unwrap();
        assert!(launcher.duplex());
        std::fs::write(
            launcher.data_dir().join("control-settings.json"),
            json!({"duplex": false, "cascadeEnabled": false}).to_string(),
        )
        .unwrap();
        assert!(!launcher.duplex());

        let discovered = discover_speech_exe(dir.path()).unwrap();
        assert_eq!(
            discovered,
            dir.path().join(SPEECH_VENDOR).join("runtime/speech.exe")
        );
        assert!(Launcher::new(dir.path())
            .speech_exe(&host(dir.path()))
            .unwrap()
            .is_some());
        let guard = launcher.lock().unwrap();
        assert!(dir.path().join("data/launcher.lock").is_file());
        drop(guard);
        assert!(!dir.path().join("data/launcher.lock").exists());
    }

    #[test]
    fn brain_start_requires_a_migrated_database_without_a_token() {
        let dir = fixture();
        let data = data_dir(dir.path());
        std::fs::create_dir_all(&data).unwrap();
        let empty = HashMap::new();
        assert!(matches!(
            brain_plan(dir.path(), &data, &empty).launch,
            BrainLaunch::Disabled(_)
        ));

        std::fs::create_dir_all(
            dir.path().join(BRAIN_EXE).parent().unwrap(),
        )
        .unwrap();
        std::fs::write(dir.path().join(BRAIN_EXE), b"").unwrap();
        assert!(matches!(
            brain_plan(dir.path(), &data, &empty).launch,
            BrainLaunch::Disabled(_)
        ));

        let database = data.join("studio.sqlite");
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE brain_import (id INTEGER);
                 CREATE TABLE scopes (id INTEGER);
                 CREATE TABLE people (id INTEGER);
                 CREATE TABLE transcripts (id INTEGER);
                 CREATE TABLE checkpoints (id INTEGER);
                 CREATE TABLE memories (id INTEGER);
                 CREATE TABLE events (id INTEGER);",
            )
            .unwrap();
        drop(connection);
        assert!(matches!(
            brain_plan(dir.path(), &data, &empty).launch,
            BrainLaunch::Start { port: BRAIN_PORT, .. }
        ));

        let launch_host = host(dir.path());
        let plan = plan_start_with(
            dir.path(),
            false,
            &launch_host,
            Some(bot_path(dir.path())),
        )
        .unwrap();
        let command = plan.brain_command().unwrap();
        let keys: Vec<String> = command
            .get_envs()
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect();
        assert!(!keys.iter().any(|key| key.as_str() == "DISCORD_TOKEN"));
        assert!(!keys.iter().any(|key| key.as_str() == "HARU_HF_TOKEN"));
        assert!(!keys.iter().any(|key| key.as_str() == "KIKU_STUDIO_SESSION"));
        assert!(keys.iter().any(|key| key.eq_ignore_ascii_case("Path")));

        let token = HashMap::from([(
            "HARU_BRAIN_TOKEN".to_string(),
            "fixture-token".to_string(),
        )]);
        assert!(matches!(
            brain_plan(dir.path(), &data, &token).launch,
            BrainLaunch::Disabled(_)
        ));
        let remote = HashMap::from([(
            "HARU_BRAIN_URL".to_string(),
            "https://brain.example.com".to_string(),
        )]);
        assert!(matches!(
            brain_plan(dir.path(), &data, &remote).launch,
            BrainLaunch::Disabled(_)
        ));
    }

    #[test]
    fn installed_version_is_read_from_package_json() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            json!({"version": "0.41.0"}).to_string(),
        )
        .unwrap();
        assert_eq!(current_version(dir.path()).unwrap(), "v0.41.0");

        std::fs::write(
            dir.path().join("package.json"),
            json!({"version": "v0.41.0"}).to_string(),
        )
        .unwrap();
        assert_eq!(current_version(dir.path()).unwrap_err().code(), "release");
    }
}