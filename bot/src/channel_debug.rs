//! Discord Cascade diagnostics, ported from \`src/channel-debug.js\`.
//!
//! These files must never feed prompts, Brain, public status, stdout or uploaded
//! bug reports. Session consent follows microphone substitution: a trace handle
//! becomes inert as soon as its microphone, revision, epoch or call state
//! changes. Only \`voice-YYYY-MM-DD-<uuid>.jsonl\` files inside the private
//! \`channel-debug\` directory are ever read or pruned.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{json, Map, Value};
use uuid::Uuid;

const DAYS: i64 = 7;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TAIL_BYTES: u64 = 256 * 1024;
const MAX_ROWS: usize = 25;
const WRITE_ERROR: &str = "Could not write the local trace. Check available disk space and permissions.";
const DIR_ERROR: &str = "Check the debug directory permissions.";
const SETTINGS_ERROR: &str = "Invalid debug settings.";
const STAT_KEYS: [&str; 7] = [
    "brainLookupMs",
    "brainHits",
    "firstTokenMs",
    "firstAudioMs",
    "firstPlayoutMs",
    "repeatRetry",
    "duplicatesSkipped",
];

static FILE_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^voice-\d{4}-\d\d-\d\d-[a-f0-9-]{36}\.jsonl$").expect("valid trace pattern")
});
static SECRET_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:sk[-_]|Bearer\s+)[^\s]+").expect("valid secret pattern")
});
static ASSIGNMENT_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:api[_ -]?key|password|token)\s*[:=]\s*\S+")
        .expect("valid assignment pattern")
});
static CONTROL_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").expect("valid control pattern"));

#[derive(Debug, Clone)]
pub struct DebugError(String);

impl DebugError {
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DebugError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for DebugError {}

impl From<std::io::Error> for DebugError {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

fn fail<T>(message: impl Into<String>) -> Result<T, DebugError> {
    Err(DebugError(message.into()))
}

/// Redact secrets and control characters, trim, then bound the text length.
pub fn clean(value: &str, max: usize) -> String {
    let redacted = SECRET_PATTERN.replace_all(value, "[redacted]");
    let redacted = ASSIGNMENT_PATTERN.replace_all(&redacted, "[redacted]");
    let flattened = CONTROL_PATTERN.replace_all(&redacted, " ");
    flattened.trim().chars().take(max).collect()
}

/// Local trace settings. \`models\` mirrors the live model badge map and
/// \`now\` supplies milliseconds since the Unix epoch.
#[derive(Clone)]
pub struct ChannelDebugOptions {
    pub operator: String,
    pub guild: String,
    pub models: Arc<dyn Fn() -> Value + Send + Sync>,
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl Default for ChannelDebugOptions {
    fn default() -> Self {
        Self {
            operator: String::new(),
            guild: String::new(),
            models: Arc::new(|| Value::Object(Map::new())),
            now: Arc::new(crate::brain::now_ms),
        }
    }
}

impl ChannelDebugOptions {
    pub fn new(operator: impl Into<String>, guild: impl Into<String>) -> Self {
        Self {
            operator: operator.into(),
            guild: guild.into(),
            ..Self::default()
        }
    }

    pub fn with_models(
        mut self,
        models: Arc<dyn Fn() -> Value + Send + Sync>,
    ) -> Self {
        self.models = models;
        self
    }

    pub fn with_now(mut self, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        self.now = now;
        self
    }
}

/// One subscribed microphone. \`revision\` is bumped whenever the caller
/// withdraws consent so outstanding trace handles can no longer write.
#[derive(Clone, Debug)]
pub struct DebugMic {
    pub name: String,
    pub token: u64,
    revision: Arc<AtomicU64>,
}

impl DebugMic {
    pub fn new(name: impl Into<String>) -> Self {
        static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
        Self {
            name: name.into(),
            token: NEXT_TOKEN.fetch_add(1, Ordering::SeqCst),
            revision: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    fn bump(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::SeqCst) + 1
    }
}

/// The slice of a live call that diagnostics may inspect.
#[derive(Clone, Debug)]
pub struct DebugSession {
    pub id: String,
    pub guild_id: String,
    pub pipeline: String,
    pub local: bool,
    pub closed: bool,
    pub mics: BTreeMap<String, DebugMic>,
    pub profile_opt_out: HashSet<String>,
    pub turn: Arc<AtomicU64>,
}

impl DebugSession {
    pub fn new(guild_id: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            guild_id: guild_id.into(),
            pipeline: "cascade".to_string(),
            local: false,
            closed: false,
            mics: BTreeMap::new(),
            profile_opt_out: HashSet::new(),
            turn: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn turn(&self) -> u64 {
        self.turn.load(Ordering::SeqCst)
    }

    fn bump_turn(&self) -> u64 {
        self.turn.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn mic(&self, user_id: &str) -> Option<&DebugMic> {
        self.mics.get(user_id)
    }
}

#[derive(Clone, Debug)]
pub struct DebugSegment {
    pub user_id: String,
    pub text: String,
    pub name: Option<String>,
    pub stream_id: Option<String>,
}

impl DebugSegment {
    pub fn new(user_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            user_id: user_id.into(),
            text: text.into(),
            name: None,
            stream_id: None,
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

#[derive(Clone, Debug)]
pub struct DebugRequest {
    pub auth: bool,
    pub method: String,
    pub body: Value,
}

impl DebugRequest {
    pub fn get(auth: bool) -> Self {
        Self {
            auth,
            method: "GET".to_string(),
            body: Value::Null,
        }
    }

    pub fn post(auth: bool, body: Value) -> Self {
        Self {
            auth,
            method: "POST".to_string(),
            body,
        }
    }
}

struct Inner {
    enabled: bool,
    personal: bool,
    epoch: u64,
    grants: HashMap<u64, bool>,
    recent: Vec<Value>,
    error: String,
    day: String,
}

/// A write handle for one caller turn. It stops writing after seven days of
/// retention pruning, consent withdrawal, microphone replacement, epoch
/// changes or a closed/local/non-Cascade call.
pub struct DebugTrace<'a> {
    debug: &'a ChannelDebug,
    session: &'a DebugSession,
    user_id: String,
    mic_token: u64,
    revision: u64,
    epoch: u64,
    session_id: String,
    turn: u64,
    speaker: String,
}

impl DebugTrace<'_> {
    pub fn record(&self, event: &str, text: &str) {
        self.record_with_stats(event, text, &Value::Null);
    }

    pub fn record_with_stats(&self, event: &str, text: &str, stats: &Value) {
        self.debug.write_row(
            self.session,
            &self.user_id,
            self.mic_token,
            self.revision,
            self.epoch,
            &self.session_id,
            self.turn,
            &self.speaker,
            event,
            text,
            stats,
        );
    }

    pub fn turn(&self) -> u64 {
        self.turn
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }
}

pub struct ChannelDebug {
    dir: PathBuf,
    config: PathBuf,
    operator: String,
    guild: String,
    models: Arc<dyn Fn() -> Value + Send + Sync>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    inner: Mutex<Inner>,
}

impl ChannelDebug {
    pub fn new(data_dir: &Path, options: ChannelDebugOptions) -> Self {
        let dir = data_dir.join("channel-debug");
        let config = data_dir.join("channel-debug.json");
        let mut enabled = false;
        let mut personal = false;
        if let Ok(text) = fs::read_to_string(&config) {
            if let Ok(data) = serde_json::from_str::<Value>(&text) {
                enabled = data.get("enabled") == Some(&Value::Bool(true));
                personal = !options.operator.is_empty()
                    && !options.guild.is_empty()
                    && data.get("user").and_then(Value::as_str) == Some(options.operator.as_str())
                    && data.get("guild").and_then(Value::as_str) == Some(options.guild.as_str());
            }
        }
        let debug = Self {
            dir,
            config,
            operator: options.operator,
            guild: options.guild,
            models: options.models,
            now: options.now,
            inner: Mutex::new(Inner {
                enabled,
                personal,
                epoch: 0,
                grants: HashMap::new(),
                recent: Vec::new(),
                error: String::new(),
                day: String::new(),
            }),
        };
        if debug.prune(false).and_then(|_| debug.restore()).is_err() {
            debug.lock().error = DIR_ERROR.to_string();
        }
        debug
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn enabled(&self) -> bool {
        self.lock().enabled
    }

    pub fn personal(&self) -> bool {
        self.lock().personal
    }

    pub fn error(&self) -> String {
        self.lock().error.clone()
    }

    pub fn files(&self) -> Result<Vec<String>, DebugError> {
        match fs::symlink_metadata(&self.dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return fail(DIR_ERROR),
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return fail(DIR_ERROR);
            }
            Ok(_) => {}
        }
        let entries = fs::read_dir(&self.dir).map_err(|_| DebugError(DIR_ERROR.to_string()))?;
        let mut names = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if FILE_PATTERN.is_match(&name) {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Restore a bounded tail of the newest valid file. Never follows user paths.
    pub fn restore(&self) -> Result<(), DebugError> {
        let mut latest: Option<(PathBuf, SystemTime)> = None;
        for name in self.files()? {
            let path = self.dir.join(name);
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            if !meta.is_file() || meta.file_type().is_symlink() || !single_link(&meta) {
                continue;
            }
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            if latest
                .as_ref()
                .map(|(_, current)| modified > *current)
                .unwrap_or(true)
            {
                latest = Some((path, modified));
            }
        }
        let Some((path, _)) = latest else {
            return Ok(());
        };
        let mut file = File::open(&path)?;
        let size = file.metadata()?.len();
        let length = size.min(MAX_TAIL_BYTES);
        file.seek(SeekFrom::End(-(length as i64)))?;
        let mut bytes = vec![0u8; length as usize];
        file.read_exact(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.trim_end().split('\n').collect();
        let start = lines.len().saturating_sub(MAX_ROWS);
        let mut rows = Vec::new();
        for line in &lines[start..] {
            let Ok(row) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if row_at_ms(&row).is_some() && row.get("event").and_then(Value::as_str).is_some() {
                rows.push(row);
            }
        }
        let mut state = self.lock();
        state.recent.extend(rows);
        if state.recent.len() > MAX_ROWS {
            let excess = state.recent.len() - MAX_ROWS;
            state.recent.drain(0..excess);
        }
        Ok(())
    }

    /// Delete trace files outside the seven-day window (or all of them when
    /// \`clear\` is set). Unrelated files are never touched.
    pub fn prune(&self, clear: bool) -> Result<(), DebugError> {
        let cutoff = (self.now)().saturating_sub(DAYS * 86_400_000);
        for name in self.files()? {
            let path = self.dir.join(&name);
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.file_type().is_symlink() {
                continue;
            }
            let expired = mtime_ms(&meta)
                .map(|modified| modified < cutoff)
                .unwrap_or(false);
            if clear || expired {
                let _ = fs::remove_file(&path);
            }
        }
        let mut state = self.lock();
        if clear {
            state.recent.clear();
        } else {
            state.recent.retain(|row| {
                row_at_ms(row)
                    .map(|at| at >= cutoff)
                    .unwrap_or(false)
            });
        }
        Ok(())
    }

    /// Persist debug settings. Personal mode is bound to one operator and guild.
    pub fn save(&self, enabled: bool, personal: Option<bool>) -> Result<(), DebugError> {
        let personal = personal.unwrap_or_else(|| self.lock().personal);
        if personal && (self.operator.is_empty() || self.guild.is_empty()) {
            return fail(SETTINGS_ERROR);
        }
        fs::create_dir_all(&self.dir)?;
        self.prune(false)?;
        let temporary = self.config.with_file_name(format!(
            "{}.{}.tmp",
            self.config
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "channel-debug.json".to_string()),
            Uuid::new_v4()
        ));
        let data = if personal {
            json!({"enabled": enabled, "user": self.operator, "guild": self.guild})
        } else {
            json!({"enabled": enabled})
        };
        let written = (|| -> Result<(), DebugError> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            file.write_all(data.to_string().as_bytes())?;
            file.flush()?;
            fs::rename(&temporary, &self.config)?;
            Ok(())
        })();
        let _ = fs::remove_file(&temporary);
        written?;
        let mut state = self.lock();
        if !enabled {
            state.grants.clear();
        }
        state.epoch = state.epoch.wrapping_add(1);
        state.enabled = enabled;
        state.personal = personal;
        state.error.clear();
        Ok(())
    }

    pub fn clear(&self) {
        {
            let mut state = self.lock();
            state.epoch = state.epoch.wrapping_add(1);
        }
        let _ = self.prune(true);
        self.lock().error.clear();
    }

    pub fn allowed(&self, session: &DebugSession, user_id: &str) -> bool {
        let Some(mic) = session.mics.get(user_id) else {
            return false;
        };
        let state = self.lock();
        if !state.enabled
            || session.closed
            || session.local
            || session.pipeline != "cascade"
            || session.guild_id != self.guild
            || session.profile_opt_out.contains(user_id)
        {
            return false;
        }
        match state.grants.get(&mic.token) {
            Some(value) => *value,
            None => state.personal && self.operator == user_id,
        }
    }

    /// Record a per-microphone consent decision. Withdrawal bumps the revision
    /// so every outstanding trace handle for that microphone goes inert.
    pub fn consent(&self, session: &DebugSession, user_id: &str, value: bool) -> bool {
        let Some(mic) = session.mics.get(user_id).cloned() else {
            return false;
        };
        {
            let state = self.lock();
            if session.closed
                || session.local
                || session.pipeline != "cascade"
                || session.guild_id != self.guild
                || !state.enabled
            {
                return false;
            }
        }
        self.lock().grants.insert(mic.token, value);
        if !value {
            mic.bump();
        }
        true
    }

    pub fn view(&self, session: &DebugSession, show: bool) -> Value {
        let active = session
            .mics
            .keys()
            .filter(|user_id| self.allowed(session, user_id))
            .count();
        let state = self.lock();
        let mut view = json!({
            "ok": true,
            "enabled": state.enabled,
            "personal": state.personal,
            "canBind": !self.operator.is_empty() && !self.guild.is_empty(),
            "active": active,
            "error": state.error,
            "days": DAYS,
        });
        if show {
            let recent: Vec<Value> = state
                .recent
                .iter()
                .rev()
                .take(MAX_ROWS)
                .cloned()
                .collect();
            view["recent"] = Value::Array(recent);
        }
        view
    }

    pub fn handle(
        &self,
        session: &DebugSession,
        request: &DebugRequest,
    ) -> Result<Value, DebugError> {
        if !request.auth {
            return fail("Unauthorized.");
        }
        if request.method.eq_ignore_ascii_case("POST") {
            match request.body.get("action").and_then(Value::as_str) {
                Some("save") => {
                    let enabled = match request.body.get("enabled") {
                        Some(Value::Bool(enabled)) => *enabled,
                        _ => return fail(SETTINGS_ERROR),
                    };
                    let personal = match request.body.get("personal") {
                        None | Some(Value::Null) => None,
                        Some(Value::Bool(value)) => Some(*value),
                        Some(_) => return fail(SETTINGS_ERROR),
                    };
                    self.save(enabled, personal)?;
                }
                Some("clear") if request.body.get("confirm") == Some(&Value::Bool(true)) => {
                    self.clear();
                }
                Some("recent") => return Ok(self.view(session, true)),
                _ => return fail("Invalid channel debug action."),
            }
        }
        Ok(self.view(session, false))
    }

    /// Start a trace for one speaker turn. The input row is written immediately;
    /// later stages call \`record\` on the returned handle.
    pub fn begin<'a>(
        &'a self,
        session: &'a DebugSession,
        segment: &DebugSegment,
    ) -> Option<DebugTrace<'a>> {
        if !self.allowed(session, &segment.user_id) || segment.text.trim().is_empty() {
            return None;
        }
        let mic = session.mics.get(&segment.user_id)?.clone();
        let turn = session.bump_turn();
        let speaker = {
            let raw = segment.name.as_deref().unwrap_or(&mic.name);
            let cleaned = clean(raw, 64);
            if cleaned.is_empty() {
                "Speaker".to_string()
            } else {
                cleaned
            }
        };
        let epoch = self.lock().epoch;
        let trace = DebugTrace {
            debug: self,
            session,
            user_id: segment.user_id.clone(),
            mic_token: mic.token,
            revision: mic.revision(),
            epoch,
            session_id: session.id.clone(),
            turn,
            speaker,
        };
        trace.record("input", &segment.text);
        Some(trace)
    }

    #[allow(clippy::too_many_arguments)]
    fn write_row(
        &self,
        session: &DebugSession,
        user_id: &str,
        mic_token: u64,
        revision: u64,
        epoch: u64,
        session_id: &str,
        turn: u64,
        speaker: &str,
        event: &str,
        text: &str,
        stats: &Value,
    ) {
        if !self.allowed(session, user_id) {
            return;
        }
        let Some(mic) = session.mics.get(user_id) else {
            return;
        };
        if mic.token != mic_token || mic.revision() != revision {
            return;
        }
        if self.lock().epoch != epoch {
            return;
        }
        let at = format_iso((self.now)());
        let day = at.chars().take(10).collect::<String>();
        let day_changed = {
            let mut state = self.lock();
            if state.day != day {
                state.day = day.clone();
                true
            } else {
                false
            }
        };
        if day_changed {
            if fs::create_dir_all(&self.dir).is_err() {
                self.lock().error = WRITE_ERROR.to_string();
                return;
            }
            let _ = self.prune(false);
        }
        match fs::symlink_metadata(&self.dir) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            _ => {
                self.lock().error = WRITE_ERROR.to_string();
                return;
            }
        }
        let file = self
            .dir
            .join(format!("voice-{day}-{session_id}.jsonl"));
        match fs::symlink_metadata(&file) {
            Ok(meta) => {
                if !meta.is_file() || !single_link(&meta) || meta.len() > MAX_FILE_BYTES {
                    self.lock().error = WRITE_ERROR.to_string();
                    return;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                self.lock().error = WRITE_ERROR.to_string();
                return;
            }
        }
        let mut row = Map::new();
        row.insert("at".to_string(), Value::String(at));
        row.insert("session".to_string(), Value::String(session_id.to_string()));
        row.insert("turn".to_string(), Value::from(turn));
        row.insert("speaker".to_string(), Value::String(speaker.to_string()));
        row.insert("event".to_string(), Value::String(event.to_string()));
        if !text.is_empty() {
            row.insert("text".to_string(), Value::String(clean(text, 1600)));
        }
        if event == "input" {
            let models = (self.models)();
            for key in ["asr", "dialog", "voice", "engine"] {
                if let Some(model) = models.get(key).and_then(Value::as_str) {
                    if !model.is_empty() {
                        row.insert(key.to_string(), Value::String(clean(model, 100)));
                    }
                }
            }
        }
        for key in STAT_KEYS {
            if let Some(value) = stats.get(key) {
                if value.is_number() || value.is_boolean() {
                    row.insert(key.to_string(), value.clone());
                }
            }
        }
        let value = Value::Object(row);
        let mut line = match serde_json::to_string(&value) {
            Ok(line) => line,
            Err(_) => {
                self.lock().error = WRITE_ERROR.to_string();
                return;
            }
        };
        line.push('\n');
        let written = (|| -> std::io::Result<()> {
            let mut options = OpenOptions::new();
            options.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&file)?;
            file.write_all(line.as_bytes())?;
            Ok(())
        })();
        match written {
            Ok(()) => {
                let mut state = self.lock();
                state.recent.push(value);
                if state.recent.len() > MAX_ROWS {
                    state.recent.remove(0);
                }
                state.error.clear();
            }
            Err(_) => {
                self.lock().error = WRITE_ERROR.to_string();
            }
        }
    }
}

#[cfg(unix)]
fn single_link(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1
}

#[cfg(not(unix))]
fn single_link(_meta: &fs::Metadata) -> bool {
    true
}

fn mtime_ms(meta: &fs::Metadata) -> Option<i64> {
    let modified = meta.modified().ok()?;
    let since = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_millis() as i64)
}

fn row_at_ms(row: &Value) -> Option<i64> {
    row.get("at")
        .and_then(Value::as_str)
        .and_then(parse_iso_ms)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = ((month + 9) % 12) as i64;
    let day_of_year = (153 * month_prime + 2) / 5 + day as i64 - 1;
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096)
            / 365;
    let year = year_of_era + era * 400;
    let day_of_year =
        day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn format_iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let remainder = ms.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let hour = remainder / 3_600_000;
    let minute = remainder % 3_600_000 / 60_000;
    let second = remainder % 60_000 / 1000;
    let millis = remainder % 1000;
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    )
}

fn parse_iso_ms(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let number = |start: usize, length: usize| -> Option<i64> {
        let slice = text.get(start..start + length)?;
        if !slice.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        slice.parse::<i64>().ok()
    };
    let year = number(0, 4)?;
    let month = number(5, 2)?;
    let day = number(8, 2)?;
    let hour = number(11, 2)?;
    let minute = number(14, 2)?;
    let second = number(17, 2)?;
    let (millis, rest) = if bytes.len() >= 23 && bytes[19] == b'.' {
        (number(20, 3)?, 23)
    } else {
        (0, 19)
    };
    if bytes.get(rest) != Some(&b'Z')
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    Some(
        days_from_civil(year, month as u32, day as u32) * 86_400_000
            + hour * 3_600_000
            + minute * 60_000
            + second * 1000
            + millis,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI64;

    fn models() -> Arc<dyn Fn() -> Value + Send + Sync> {
        Arc::new(|| json!({"dialog": "dialog-test", "voice": "api-fish", "key": "private"}))
    }

    fn options(operator: &str, guild: &str, now: Arc<AtomicI64>) -> ChannelDebugOptions {
        ChannelDebugOptions::new(operator, guild)
            .with_models(models())
            .with_now(Arc::new(move || now.load(Ordering::SeqCst)))
    }

    fn call() -> DebugSession {
        let mut session = DebugSession::new("server");
        session.mics.insert("me".to_string(), DebugMic::new("Alex"));
        session
            .mics
            .insert("guest".to_string(), DebugMic::new("Sam"));
        session
    }

    fn events(debug: &ChannelDebug, session: &DebugSession) -> Vec<String> {
        debug.view(session, true)["recent"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["event"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    #[test]
    fn settings_are_authenticated_and_bound_to_operator_and_guild() {
        let directory = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicI64::new(1_700_000_000_000));
        let settings = options("me", "server", now.clone());
        let debug = ChannelDebug::new(directory.path(), settings.clone());
        assert!(!debug.enabled());
        let session = call();
        assert!(debug
            .begin(&session, &DebugSegment::new("me", "Hi there"))
            .is_none());
        assert!(!directory.path().join("channel-debug").exists());
        assert_eq!(
            debug
                .handle(&session, &DebugRequest::get(false))
                .unwrap_err()
                .message(),
            "Unauthorized."
        );
        assert!(debug
            .handle(
                &session,
                &DebugRequest::post(true, json!({"action": "save", "enabled": "yes"}))
            )
            .is_err());
        debug
            .handle(
                &session,
                &DebugRequest::post(
                    true,
                    json!({"action": "save", "enabled": true, "personal": true}),
                ),
            )
            .unwrap();
        let again = ChannelDebug::new(directory.path(), settings.clone());
        assert!(again.allowed(&session, "me"));
        assert!(!again.allowed(&session, "guest"));
        let local = DebugSession {
            local: true,
            ..session.clone()
        };
        assert!(!again.allowed(&local, "me"));
        let elsewhere = DebugSession {
            guild_id: "other".to_string(),
            ..session.clone()
        };
        assert!(!again.allowed(&elsewhere, "me"));
        assert!(!ChannelDebug::new(directory.path(), options("other", "server", now.clone()))
            .personal());
        assert!(again.view(&session, false).get("recent").is_none());
        assert!(again.begin(&session, &DebugSegment::new("me", "Hi there")).is_some());
        let reopened = ChannelDebug::new(directory.path(), settings);
        let recent = reopened
            .handle(
                &session,
                &DebugRequest::post(true, json!({"action": "recent"})),
            )
            .unwrap();
        assert_eq!(recent["recent"][0]["text"], "Hi there");
    }

    #[test]
    fn each_guest_chooses_independently_and_stale_callbacks_stop_writing() {
        let directory = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicI64::new(1_700_000_000_000));
        let debug = ChannelDebug::new(directory.path(), options("me", "server", now));
        debug.save(true, Some(true)).unwrap();
        let mut session = call();
        assert!(debug
            .begin(&session, &DebugSegment::new("guest", "Hi"))
            .is_none());
        assert!(debug.consent(&session, "guest", true));
        let log = debug
            .begin(&session, &DebugSegment::new("guest", "Hi"))
            .unwrap();
        log.record("reply", "Hi Sam");
        assert!(debug.consent(&session, "guest", false));
        assert!(debug.consent(&session, "guest", true));
        log.record("reply", "stale");
        session
            .mics
            .insert("guest".to_string(), DebugMic::new("Sam"));
        assert!(debug
            .begin(&session, &DebugSegment::new("guest", "Hi"))
            .is_none());
        let self_log = debug
            .begin(&session, &DebugSegment::new("me", "Hi"))
            .unwrap();
        debug.save(false, Some(true)).unwrap();
        self_log.record("reply", "stale");
        assert_eq!(events(&debug, &session), ["input", "reply", "input"]);
    }

    #[test]
    fn retention_redaction_and_clear_stay_bounded() {
        let directory = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicI64::new(crate::brain::now_ms()));
        let debug = ChannelDebug::new(directory.path(), options("me", "server", now.clone()));
        debug.save(true, Some(true)).unwrap();
        let session = call();
        let log = debug
            .begin(
                &session,
                &DebugSegment::new("me", "token=hidden Bearer secret"),
            )
            .unwrap();
        let files = debug.files().unwrap();
        assert_eq!(files.len(), 1);
        let content = fs::read_to_string(debug.dir().join(&files[0])).unwrap();
        assert!(!content.contains("secret"));
        assert!(!content.contains("hidden"));
        assert!(!content.contains("private"));
        assert!(content.contains("dialog-test"));
        fs::write(debug.dir().join("keep.txt"), "keep").unwrap();
        debug
            .handle(
                &session,
                &DebugRequest::post(true, json!({"action": "clear", "confirm": true})),
            )
            .unwrap();
        log.record("reply", "late");
        assert!(debug.view(&session, true)["recent"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(debug.files().unwrap().len(), 0);
        assert!(debug.dir().join("keep.txt").exists());
        assert!(debug
            .begin(&session, &DebugSegment::new("me", "Again"))
            .is_some());
        now.fetch_add(8 * 86_400_000, Ordering::SeqCst);
        debug.prune(false).unwrap();
        assert_eq!(debug.files().unwrap().len(), 0);
        assert!(debug.dir().join("keep.txt").exists());
    }

    #[test]
    fn timings_are_recorded_and_sessions_do_not_share_guest_consent() {
        let directory = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicI64::new(1_700_000_000_000));
        let debug = ChannelDebug::new(directory.path(), options("me", "server", now));
        debug.save(true, Some(true)).unwrap();
        let session = call();
        let log = debug
            .begin(&session, &DebugSegment::new("me", "Hello"))
            .unwrap();
        log.record_with_stats(
            "reply",
            "Hi",
            &json!({"firstAudioMs": 12.5, "brainHits": 2, "unknown": 9}),
        );
        let content = fs::read_to_string(debug.dir().join(&debug.files().unwrap()[0])).unwrap();
        assert!(content.contains("\"firstAudioMs\":12.5"));
        assert!(content.contains("\"brainHits\":2"));
        assert!(!content.contains("unknown"));
        let mut other = DebugSession::new("server");
        other.mics.insert("guest".to_string(), DebugMic::new("Sam"));
        assert!(!debug.allowed(&other, "guest"));
        assert!(debug.consent(&other, "guest", true));
        assert!(debug.allowed(&other, "guest"));
        assert_eq!(clean("password: hunter2", 100), "[redacted]");
        assert_eq!(clean("sk-live-secret", 100), "[redacted]");
    }
}
