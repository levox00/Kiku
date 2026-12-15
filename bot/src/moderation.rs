//! Voice moderation, ported from `src/moderation.js`.
//!
//! This module owns rule matching, the point ladder and cooldown state. The
//! Discord boundary is an [`ActionSink`]; [`SerenitySink`] is the REST adapter
//! for production and tests inject a recording fake. Persistence goes through
//! [`crate::store::Store`] (points) and the per-guild `moderation` key in
//! `Store::globals` (rules).
//!
//! Moderation actions are never described to the speaking model as facts.
//! The only prompt-facing text is [`VoiceModeration::notice`], a possibility
//! notice; choosing a target, sanction or point amount stays here and in the
//! Discord sink.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::brain::FRIENDSHIP_LEVELS;
use crate::moderation_rules::{
    active_actions, defaults, escalation, match_text, moderation_permissions, permission_snapshot,
    validate, FUNNY_ACTIONS, SERIOUS_ACTIONS,
};
use crate::store::Store;

/// Key below a guild's Store globals that holds the validated rules object.
pub const RULES_KEY: &str = "moderation";

/// Prompt notice shown while moderation is preview-only.
pub const PREVIEW_NOTICE: &str =
    "Voice moderation is in preview. Matches are logged without your words or user ID.";

/// Result of one Discord write, named like the JavaScript outcome strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionOutcome {
    Applied,
    AlreadySet,
    Protected,
    Inactive,
    MissingPermission,
    InvalidDestination,
    InvalidRule,
    DiscordError,
    Unavailable,
}

impl ActionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::AlreadySet => "already-set",
            Self::Protected => "protected",
            Self::Inactive => "inactive",
            Self::MissingPermission => "missing-permission",
            Self::InvalidDestination => "invalid-destination",
            Self::InvalidRule => "invalid-rule",
            Self::DiscordError => "discord-error",
            Self::Unavailable => "unavailable",
        }
    }
}

/// One allowed moderation write. The sink receives no transcript, only the
/// validated action the rule ladder chose for the live speaker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModerationAction {
    pub guild_id: String,
    /// Source voice channel; a warning ping is posted here.
    pub channel_id: String,
    pub user_id: String,
    pub category: String,
    /// `count`, `warn`, `timeout`, `move`, `disconnect`, `mute`, `deafen`,
    /// `kick` or `ban`.
    pub action: String,
    pub destination_id: String,
    pub timeout_minutes: i64,
    pub points: i64,
    /// Warning body with `{points}` substituted and mentions neutralized.
    /// Empty unless `action == "warn"`.
    pub warning: String,
    /// Absolute timeout end in milliseconds since the Unix epoch.
    pub until_ms: i64,
}

/// Discord boundary. Tests inject a fake; production uses [`SerenitySink`].
#[async_trait]
pub trait ActionSink: Send + Sync {
    async fn apply(&self, action: &ModerationAction) -> ActionOutcome;
}

/// Optional safety policy hook (the old `safety` collaborator). All methods
/// default to "no policy", so moderation runs standalone.
pub trait SafetyHooks: Send + Sync {
    fn policy(&self, _guild_id: &str) -> Value {
        Value::Null
    }

    fn allows(&self, _policy: &Value, _channel_id: &str, _category: &str) -> bool {
        true
    }

    fn hold(&self, _policy: &Value, _guild_id: &str, _user_id: &str, _text: &str) -> bool {
        false
    }

    fn record(
        &self,
        _guild_id: &str,
        _user_id: &str,
        _summary: &str,
        _applied: bool,
        _policy: &Value,
    ) {
    }

    fn observe(&self, _guild_id: &str, _user_id: &str, _text: &str, _policy: &Value) {}
}

/// Optional recovery guard for reversible voice actions (mute, deafen, move).
#[async_trait]
pub trait RecoveryHooks: Send + Sync {
    async fn apply(&self, action: &ModerationAction, sink: &Arc<dyn ActionSink>)
        -> ActionOutcome;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModerationError(String);

impl ModerationError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModerationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ModerationError {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn is_snowflake(value: &str) -> bool {
    (17..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_user_id(value: &str) -> bool {
    (1..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

fn text_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `outcomes` from the JavaScript module, including the pseudo results that
/// never reach Discord (`preview`, `cooldown`, `score-error`, ...).
fn outcome_label(result: &str) -> &'static str {
    match result {
        "preview" => "Preview only",
        "review" => "Held for review · No action",
        "banter-off" => "Skipped · Banter off",
        "below-minimum" => "Skipped · Below the friendship minimum",
        "unavailable" => "Skipped · Friendship unavailable",
        "applied" => "Applied",
        "protected" => "Skipped a protected member",
        "inactive" => "Call or permissions changed",
        "missing-permission" => "Check Discord permissions and role order",
        "invalid-destination" => "Choose a different, available voice channel",
        "already-set" => "Already set",
        "discord-error" => "Discord request failed",
        "score-error" => "Could not read points",
        "save-error" => "Could not save points · Check Discord before retrying",
        "cooldown" => "Point recorded · Repeated action on cooldown",
        _ => "Skipped",
    }
}

fn point_label(points: i64, reset: bool) -> String {
    let plural = if points == 1 { "point" } else { "points" };
    let suffix = if reset { " → 0" } else { "" };
    format!("{points} {plural}{suffix}")
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Warning body rules from `applyVoiceAction`: substitute `{points}`, replace
/// control and bidirectional characters with spaces, trim, and never leave an
/// `@` that could become an unintended mention. The speaker mention is added by
/// the sink, which also restricts allowed mentions.
fn warning_text(warning: &str, points: i64) -> Option<String> {
    if warning.chars().count() > 300 {
        return None;
    }
    let replaced = warning.replace("{points}", &points.to_string());
    let cleaned: String = replaced
        .chars()
        .map(|character| {
            if character.is_control() || is_bidi_control(character) {
                ' '
            } else {
                character
            }
        })
        .collect();
    let visible = cleaned.trim().replace('@', "＠");
    (!visible.is_empty()).then_some(visible)
}

#[derive(Debug, Clone, Copy)]
struct PreviewScore {
    points: i64,
    at: i64,
}

#[derive(Default)]
struct RulesState {
    loaded: HashMap<String, Option<Value>>,
    generations: HashMap<String, u64>,
}

#[derive(Default)]
struct SeenFinals {
    order: VecDeque<String>,
    set: HashSet<String>,
}

struct Segment {
    guild_id: String,
    channel_id: String,
    user_id: String,
    text: String,
    event_id: Option<String>,
    session_key: String,
    bot_id: Option<String>,
    mics: Option<Vec<String>>,
    connected: Option<bool>,
}

fn segment_field<'a>(value: &'a Value, session: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).or_else(|| session.get(key))
}

fn mic_list(value: Option<&Value>) -> Option<Vec<String>> {
    let value = value?;
    if let Some(items) = value.as_array() {
        return Some(
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        );
    }
    value
        .as_object()
        .map(|map| map.keys().cloned().collect())
}

fn connection_ready(value: Option<&Value>) -> Option<bool> {
    let value = value?;
    if let Some(connected) = value.get("connected").and_then(Value::as_bool) {
        return Some(connected);
    }
    value
        .get("connection")?
        .get("state")?
        .get("status")
        .and_then(Value::as_str)
        .map(|status| status == "ready")
}

impl Segment {
    fn from_value(value: &Value) -> Option<Self> {
        let session = value.get("session").unwrap_or(&Value::Null);
        let guild_id = segment_field(value, session, "guildId")?
            .as_str()?
            .to_string();
        let user_id = segment_field(value, session, "userId")?
            .as_str()?
            .to_string();
        let text = segment_field(value, session, "text")?
            .as_str()?
            .to_string();
        let channel_id = segment_field(value, session, "channelId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let session_key = segment_field(value, session, "sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{guild_id}:{channel_id}"));
        Some(Self {
            bot_id: segment_field(value, session, "botId")
                .and_then(Value::as_str)
                .map(str::to_string),
            mics: mic_list(segment_field(value, session, "mics")),
            connected: connection_ready(segment_field(value, session, "connection"))
                .or_else(|| segment_field(value, session, "connected").and_then(Value::as_bool)),
            guild_id,
            channel_id,
            user_id,
            text,
            event_id: segment_field(value, session, "eventId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string),
            session_key,
        })
    }
}

/// Voice moderation state for every guild Kiku is in.
///
/// `data_dir` is kept for hosts that need the old stable path; rules
/// themselves live in Store globals, not in `moderation.json`.
pub struct VoiceModeration {
    data_dir: PathBuf,
    store: Arc<Mutex<Store>>,
    sink: Arc<dyn ActionSink>,
    operators: HashSet<String>,
    safety: Option<Arc<dyn SafetyHooks>>,
    recovery: Option<Arc<dyn RecoveryHooks>>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    rules: Mutex<RulesState>,
    last_result: Mutex<HashMap<String, String>>,
    cooldowns: Mutex<HashMap<String, i64>>,
    pending: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    preview_scores: Mutex<HashMap<String, HashMap<String, PreviewScore>>>,
    seen: Mutex<SeenFinals>,
    unverified: Mutex<HashSet<String>>,
}

impl VoiceModeration {
    pub fn new(
        data_dir: impl Into<PathBuf>,
        store: Arc<Mutex<Store>>,
        sink: Arc<dyn ActionSink>,
        operators: HashSet<String>,
    ) -> Self {
        Self {
            data_dir: data_dir.into(),
            store,
            sink,
            operators,
            safety: None,
            recovery: None,
            log: Arc::new(|_| {}),
            now: Arc::new(|| crate::brain::now_ms()),
            rules: Mutex::new(RulesState::default()),
            last_result: Mutex::new(HashMap::new()),
            cooldowns: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            preview_scores: Mutex::new(HashMap::new()),
            seen: Mutex::new(SeenFinals::default()),
            unverified: Mutex::new(HashSet::new()),
        }
    }

    /// Convenience constructor for the live Serenity runtime.
    pub fn with_http(
        data_dir: impl Into<PathBuf>,
        http: Arc<serenity::http::Http>,
        store: Arc<Mutex<Store>>,
        operators: HashSet<String>,
    ) -> Self {
        Self::new(data_dir, store, Arc::new(SerenitySink::new(http)), operators)
    }

    pub fn with_safety(mut self, safety: Arc<dyn SafetyHooks>) -> Self {
        self.safety = Some(safety);
        self
    }

    pub fn with_recovery(mut self, recovery: Arc<dyn RecoveryHooks>) -> Self {
        self.recovery = Some(recovery);
        self
    }

    pub fn with_logger(mut self, log: Arc<dyn Fn(&str) + Send + Sync>) -> Self {
        self.log = log;
        self
    }

    pub fn with_clock(mut self, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        self.now = now;
        self
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn lock_store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    fn load_rules(&self, guild_id: &str) -> Option<Value> {
        let value = match self.lock_store().globals(guild_id) {
            Ok(globals) => globals.get(RULES_KEY).cloned(),
            Err(_) => {
                (self.log)("[Moderation] Settings unreadable. Voice moderation is off.");
                None
            }
        };
        let settings = value?;
        match validate(&settings, &Value::Null) {
            Ok(settings) => Some(settings),
            Err(_) => {
                (self.log)("[Moderation] Invalid server rules disabled. Check Discord → Moderation in Studio.");
                None
            }
        }
    }

    /// Cached rules for one guild, loading and validating from Store globals
    /// on first use. Missing or invalid rules return `Value::Null`.
    pub fn rules(&self, guild_id: &str) -> Value {
        {
            let state = lock(&self.rules);
            if let Some(entry) = state.loaded.get(guild_id) {
                return entry.clone().unwrap_or(Value::Null);
            }
        }
        let loaded = self.load_rules(guild_id);
        let mut state = lock(&self.rules);
        match state.loaded.get(guild_id) {
            Some(entry) => entry.clone().unwrap_or(Value::Null),
            None => {
                state
                    .loaded
                    .insert(guild_id.to_string(), loaded.clone());
                loaded.unwrap_or(Value::Null)
            }
        }
    }

    /// Drop every cached rule so the next read comes from the Store.
    pub fn reload_rules(&self) {
        let mut state = lock(&self.rules);
        let guilds: Vec<String> = state.loaded.keys().cloned().collect();
        for guild in guilds {
            *state.generations.entry(guild).or_insert(0) += 1;
        }
        state.loaded.clear();
    }

    fn generation(&self, guild_id: &str) -> u64 {
        lock(&self.rules)
            .generations
            .get(guild_id)
            .copied()
            .unwrap_or(0)
    }

    fn generation_is(&self, guild_id: &str, expected: u64) -> bool {
        self.generation(guild_id) == expected
    }

    fn policy(&self, guild_id: &str) -> Value {
        self.safety
            .as_ref()
            .map(|safety| safety.policy(guild_id))
            .unwrap_or(Value::Null)
    }

    /// Persist validated rules for one guild. Mirrors the Studio save path:
    /// kick/ban need an explicit confirmation unless preview is on, and
    /// extending or disabling expiry first discards already expired points.
    pub fn save_rules(
        &self,
        guild_id: &str,
        settings: &Value,
        guild: &Value,
        confirm_destructive: bool,
    ) -> Result<Value, ModerationError> {
        if !is_snowflake(guild_id) {
            return Err(ModerationError::new("Choose an available server."));
        }
        let settings =
            validate(settings, guild).map_err(|error| ModerationError::new(error.message()))?;
        let destructive = !flag(&settings, "previewOnly")
            && active_actions(&settings)
                .iter()
                .any(|action| action == "kick" || action == "ban");
        if destructive && !confirm_destructive {
            return Err(ModerationError::new(
                "Confirm that Kiku may kick or ban a speaker on this server.",
            ));
        }
        let prior = self.rules(guild_id);
        let prior_reset = if prior.is_null() {
            None
        } else {
            prior
                .get("serious")
                .and_then(|serious| serious.get("resetMinutes"))
                .and_then(Value::as_i64)
        };
        let reset = settings
            .get("serious")
            .and_then(|serious| serious.get("resetMinutes"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if let Some(prior) = prior_reset {
            if reset == 0 || reset > prior {
                let store = self.lock_store();
                if store
                    .discard_expired_moderation_scores(guild_id, prior, (self.now)())
                    .is_err()
                {
                    return Err(ModerationError::new(
                        "Could not save the voice moderation settings.",
                    ));
                }
            }
        }
        {
            let mut store = self.lock_store();
            if store
                .set_global(guild_id, RULES_KEY, settings.clone())
                .is_err()
            {
                return Err(ModerationError::new(
                    "Could not save the voice moderation settings.",
                ));
            }
        }
        {
            let mut state = lock(&self.rules);
            state
                .loaded
                .insert(guild_id.to_string(), Some(settings.clone()));
            *state.generations.entry(guild_id.to_string()).or_insert(0) += 1;
        }
        lock(&self.preview_scores).remove(guild_id);
        lock(&self.last_result).remove(guild_id);
        Ok(settings)
    }

    /// Clear one stored point total by its opaque reset key. Only the given
    /// guild is touched, so a Studio reset cannot reach another server.
    pub fn reset_points(&self, guild_id: &str, key: &str) -> Result<bool, ModerationError> {
        if !is_snowflake(guild_id) {
            return Err(ModerationError::new("Choose an available server."));
        }
        let reset = {
            let store = self.lock_store();
            store.reset_moderation_score(guild_id, key)
        }
        .map_err(|_| ModerationError::new("Could not reset these points. Refresh and try again."))?;
        if !reset {
            return Err(ModerationError::new(
                "Could not reset these points. Refresh and try again.",
            ));
        }
        lock(&self.last_result).insert(
            guild_id.to_string(),
            "Serious · Points cleared".to_string(),
        );
        Ok(true)
    }

    pub fn last_result(&self, guild_id: &str) -> String {
        lock(&self.last_result)
            .get(guild_id)
            .cloned()
            .unwrap_or_default()
    }

    fn duplicate(&self, session: &str, user_id: &str, event_id: Option<&str>) -> bool {
        let Some(event_id) = event_id.filter(|id| !id.is_empty()) else {
            return false;
        };
        let id = format!("{session}\u{0}{user_id}:{event_id}");
        let mut seen = lock(&self.seen);
        if !seen.set.insert(id.clone()) {
            return true;
        }
        seen.order.push_back(id);
        if seen.order.len() > 2048 {
            if let Some(old) = seen.order.pop_front() {
                seen.set.remove(&old);
            }
        }
        false
    }

    /// Accept a final. `current` is normally the live mic/session guard; a
    /// plain JSON call uses the segment's `current` field (default `true`).
    pub async fn on_final(&self, segment: &Value) -> String {
        let current = segment
            .get("current")
            .or_else(|| {
                segment
                    .get("session")
                    .and_then(|session| session.get("current"))
            })
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let is_current = move || current;
        self.on_final_with(segment, &is_current).await
    }

    pub async fn on_final_with(
        &self,
        segment: &Value,
        is_current: &(dyn Fn() -> bool + Send + Sync),
    ) -> String {
        let Some(segment) = Segment::from_value(segment) else {
            return String::new();
        };
        let settings = self.rules(&segment.guild_id);
        if segment.text.is_empty() || !is_current() {
            return String::new();
        }
        let policy = self.policy(&segment.guild_id);
        let hit = if settings.is_null() {
            Value::Null
        } else {
            match_text(&settings, &segment.text)
        };
        if (hit.is_null() && !flag(&policy, "enabled"))
            || self.duplicate(
                &segment.session_key,
                &segment.user_id,
                segment.event_id.as_deref(),
            )
        {
            return String::new();
        }
        if hit.is_null() {
            if let Some(safety) = &self.safety {
                safety.observe(&segment.guild_id, &segment.user_id, &segment.text, &policy);
            }
            return String::new();
        }
        self.process_hit(&segment, settings, policy, &hit, is_current)
            .await
    }

    async fn process_hit(
        &self,
        segment: &Segment,
        settings: Value,
        policy: Value,
        hit: &Value,
        is_current: &(dyn Fn() -> bool + Send + Sync),
    ) -> String {
        let guild_id = segment.guild_id.as_str();
        let user_id = segment.user_id.as_str();
        let category = hit
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or("serious")
            .to_string();
        let hits = hit.get("hits").and_then(Value::as_i64).unwrap_or(0);
        if let Some(safety) = &self.safety {
            if !safety.allows(&policy, &segment.channel_id, &category) {
                return String::new();
            }
        }
        let key = format!("{guild_id}:{user_id}");
        let now = (self.now)();
        let generation = self.generation(guild_id);
        let rule = settings.get(category.as_str()).cloned().unwrap_or(Value::Null);
        let warning = text_field(&rule, "warning").to_string();
        let cooldown_seconds = settings
            .get("cooldownSeconds")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let expected_policy = policy.clone();
        let blocked = || -> Option<&'static str> {
            if category == "funny" {
                self.friendship_block(guild_id, user_id, &settings)
            } else {
                None
            }
        };
        let current = || -> bool {
            self.generation_is(guild_id, generation)
                && self.policy(guild_id) == expected_policy
                && (self.now)() - now < 10_000
                && is_current()
        };

        if let Some(reason) = blocked() {
            return self.report(
                guild_id,
                generation,
                &category,
                text_field(&rule, "action"),
                reason,
                "",
                &policy,
                user_id,
            );
        }
        if flag(&settings, "previewOnly") {
            if text_field(&rule, "action") != "points" {
                return self.report(
                    guild_id,
                    generation,
                    &category,
                    text_field(&rule, "action"),
                    "preview",
                    "",
                    &policy,
                    user_id,
                );
            }
            return self.preview_rule(guild_id, user_id, &rule, hits, now, generation, &policy);
        }

        {
            let mut cooldowns = lock(&self.cooldowns);
            cooldowns.retain(|_, until| *until > now);
        }
        let speaker_lock = {
            let mut pending = lock(&self.pending);
            pending
                .entry(key.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let busy = speaker_lock.try_lock().is_err();
        if text_field(&rule, "action") != "points" && (busy || self.cooldown_at(&key) > now) {
            return String::new();
        }
        let _serialized = speaker_lock.lock().await;
        if !current() {
            return String::new();
        }

        if category == "serious" {
            if let Some(safety) = &self.safety {
                if safety.hold(&policy, guild_id, user_id, &segment.text) {
                    let review_key = format!("{key}:review");
                    if self.cooldown_at(&review_key) > now {
                        return String::new();
                    }
                    self.set_cooldown(&review_key, now + cooldown_seconds.max(10) * 1000);
                    let valid = || current() && blocked().is_none();
                    let outcome = self
                        .perform(
                            segment,
                            &category,
                            &json!({"action": "count"}),
                            &warning,
                            hits,
                            &valid,
                        )
                        .await;
                    let result = if outcome == ActionOutcome::Applied {
                        "review".to_string()
                    } else {
                        outcome.as_str().to_string()
                    };
                    return self.report(
                        guild_id,
                        generation,
                        &category,
                        "review",
                        &result,
                        "",
                        &policy,
                        user_id,
                    );
                }
            }
        }

        if text_field(&rule, "action") == "points" {
            return self
                .score(
                    segment,
                    &settings,
                    &key,
                    hits,
                    now,
                    generation,
                    &policy,
                    &category,
                    &current,
                    &blocked,
                )
                .await;
        }

        self.set_cooldown(&key, now + cooldown_seconds * 1000);
        let valid = || current() && blocked().is_none();
        let outcome = self
            .perform(segment, &category, &rule, &warning, hits, &valid)
            .await;
        self.report(
            guild_id,
            generation,
            &category,
            text_field(&rule, "action"),
            outcome.as_str(),
            "",
            &policy,
            user_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    async fn score(
        &self,
        segment: &Segment,
        settings: &Value,
        key: &str,
        hits: i64,
        now: i64,
        generation: u64,
        policy: &Value,
        category: &str,
        current: &(dyn Fn() -> bool + Send + Sync),
        blocked: &(dyn Fn() -> Option<&'static str> + Send + Sync),
    ) -> String {
        let guild_id = segment.guild_id.as_str();
        let user_id = segment.user_id.as_str();
        let rule = settings.get("serious").cloned().unwrap_or(Value::Null);
        let warning = text_field(&rule, "warning").to_string();
        let reset_minutes = rule
            .get("resetMinutes")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let cooldown_seconds = settings
            .get("cooldownSeconds")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let read = || -> Option<i64> {
            self.lock_store()
                .moderation_score(guild_id, user_id, reset_minutes, now)
                .ok()
        };
        let Some(before) = read() else {
            return self.report(
                guild_id,
                generation,
                category,
                "points",
                "score-error",
                "",
                policy,
                user_id,
            );
        };
        let escalated = escalation(&rule, before, hits);
        let points = escalated
            .get("points")
            .and_then(Value::as_i64)
            .unwrap_or(before + hits);
        let step = escalated.get("step").cloned().unwrap_or(Value::Null);
        let reset = escalated.get("reset").and_then(Value::as_bool) == Some(true);
        let step_action = text_field(&step, "action").to_string();
        let repeat_key = if step.is_null() {
            String::new()
        } else {
            format!(
                "{key}:step:{}:{}",
                step.get("points").and_then(Value::as_i64).unwrap_or(0),
                step_action
            )
        };
        let cooling = !step.is_null() && self.cooldown_at(&repeat_key) > now;
        let choice = if !step.is_null() && !cooling {
            step.clone()
        } else {
            json!({"action": "count"})
        };
        let action = text_field(&choice, "action").to_string();
        let valid = || current() && blocked().is_none() && read() == Some(before);
        let outcome = self
            .perform(segment, category, &choice, &warning, points, &valid)
            .await;
        if outcome != ActionOutcome::Applied && outcome != ActionOutcome::AlreadySet {
            return self.report(
                guild_id,
                generation,
                category,
                &action,
                outcome.as_str(),
                "",
                policy,
                user_id,
            );
        }
        if !self.generation_is(guild_id, generation) {
            return String::new();
        }
        if read() != Some(before) {
            return String::new();
        }
        let saved = if reset && !cooling { 0 } else { points };
        let saved_ok = {
            let store = self.lock_store();
            store
                .set_moderation_score(guild_id, user_id, saved, now)
                .is_ok()
        };
        if !saved_ok {
            return self.report(
                guild_id,
                generation,
                category,
                &action,
                "save-error",
                "",
                policy,
                user_id,
            );
        }
        if !step.is_null() && !cooling {
            let until = now + cooldown_seconds * 1000;
            self.set_cooldown(&repeat_key, until);
            self.set_cooldown(key, until);
        }
        let label = point_label(points, reset && !cooling);
        let result = if cooling {
            "cooldown"
        } else {
            outcome.as_str()
        };
        self.report(
            guild_id,
            generation,
            category,
            if step.is_null() { "count" } else { &step_action },
            result,
            &label,
            policy,
            user_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn preview_rule(
        &self,
        guild_id: &str,
        user_id: &str,
        rule: &Value,
        hits: i64,
        now: i64,
        generation: u64,
        policy: &Value,
    ) -> String {
        let reset_minutes = rule
            .get("resetMinutes")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let (points, action, reset) = {
            let mut scores = lock(&self.preview_scores);
            let map = scores.entry(guild_id.to_string()).or_default();
            let previous = map.get(user_id).copied();
            let expired = previous
                .is_some_and(|score| reset_minutes > 0 && now - score.at >= reset_minutes * 60_000);
            let before = if expired {
                0
            } else {
                previous.map(|score| score.points).unwrap_or(0)
            };
            let escalated = escalation(rule, before, hits);
            let points = escalated
                .get("points")
                .and_then(Value::as_i64)
                .unwrap_or(before + hits);
            let step = escalated.get("step").cloned().unwrap_or(Value::Null);
            let reset = escalated.get("reset").and_then(Value::as_bool) == Some(true);
            let action = if step.is_null() {
                "count".to_string()
            } else {
                text_field(&step, "action").to_string()
            };
            if reset {
                map.remove(user_id);
            } else {
                map.insert(user_id.to_string(), PreviewScore { points, at: now });
            }
            (points, action, reset)
        };
        self.report(
            guild_id,
            generation,
            "serious",
            &action,
            "preview",
            &point_label(points, reset),
            policy,
            user_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    async fn perform(
        &self,
        segment: &Segment,
        category: &str,
        choice: &Value,
        warning: &str,
        points: i64,
        valid: &(dyn Fn() -> bool + Send + Sync),
    ) -> ActionOutcome {
        let action = text_field(choice, "action").to_string();
        let funny = category == "funny";
        let allowed = (action == "count" && !funny)
            || (funny && FUNNY_ACTIONS.contains(&action.as_str()))
            || (!funny && SERIOUS_ACTIONS.contains(&action.as_str()));
        if !allowed {
            return ActionOutcome::InvalidRule;
        }
        let timeout_minutes = choice
            .get("timeoutMinutes")
            .and_then(Value::as_i64)
            .unwrap_or(5);
        if action == "timeout" && !(1..=40320).contains(&timeout_minutes) {
            return ActionOutcome::InvalidRule;
        }
        let visible_warning = if action == "warn" {
            match warning_text(warning, points) {
                Some(message) => message,
                None => return ActionOutcome::InvalidRule,
            }
        } else {
            String::new()
        };
        let destination_id = text_field(choice, "channelId").to_string();
        if action == "move" && !is_snowflake(&destination_id) {
            return ActionOutcome::InvalidDestination;
        }
        if !valid() || segment.channel_id.is_empty() || !is_user_id(&segment.user_id) {
            return ActionOutcome::Inactive;
        }
        if segment.connected == Some(false) {
            return ActionOutcome::Inactive;
        }
        if let Some(mics) = &segment.mics {
            if !mics.iter().any(|mic| mic == &segment.user_id) {
                return ActionOutcome::Inactive;
            }
        }
        if self.operators.contains(&segment.user_id)
            || segment.bot_id.as_deref() == Some(segment.user_id.as_str())
        {
            return ActionOutcome::Protected;
        }
        let request = ModerationAction {
            guild_id: segment.guild_id.clone(),
            channel_id: segment.channel_id.clone(),
            user_id: segment.user_id.clone(),
            category: category.to_string(),
            action: action.clone(),
            destination_id,
            timeout_minutes,
            points,
            warning: visible_warning,
            until_ms: (self.now)() + timeout_minutes * 60_000,
        };
        if !valid() {
            return ActionOutcome::Inactive;
        }
        let outcome = if let Some(recovery) = &self.recovery {
            if matches!(action.as_str(), "mute" | "deafen" | "move") {
                recovery.apply(&request, &self.sink).await
            } else {
                self.sink.apply(&request).await
            }
        } else {
            self.sink.apply(&request).await
        };
        if !valid() {
            return ActionOutcome::Inactive;
        }
        outcome
    }

    fn friendship_block(
        &self,
        guild_id: &str,
        user_id: &str,
        settings: &Value,
    ) -> Option<&'static str> {
        let friendship = match self.lock_store().friendship(guild_id, user_id) {
            Ok(friendship) => friendship,
            Err(_) => return Some("unavailable"),
        };
        let Some(score) = friendship.get("score").and_then(Value::as_f64) else {
            return Some("unavailable");
        };
        let Some(banter) = friendship.get("banter").and_then(Value::as_bool) else {
            return Some("unavailable");
        };
        if !banter {
            return Some("banter-off");
        }
        let minimum = match text_field(settings, "funnyMinBond") {
            "acquaintance" => FRIENDSHIP_LEVELS.0,
            "friend" => FRIENDSHIP_LEVELS.1,
            "close" => FRIENDSHIP_LEVELS.2,
            _ => 0.0,
        };
        if score < minimum {
            return Some("below-minimum");
        }
        None
    }

    fn cooldown_at(&self, key: &str) -> i64 {
        lock(&self.cooldowns).get(key).copied().unwrap_or(0)
    }

    fn set_cooldown(&self, key: &str, until: i64) {
        lock(&self.cooldowns).insert(key.to_string(), until);
    }

    #[allow(clippy::too_many_arguments)]
    fn report(
        &self,
        guild_id: &str,
        generation: u64,
        category: &str,
        action: &str,
        result: &str,
        score: &str,
        policy: &Value,
        user_id: &str,
    ) -> String {
        let category = if category == "funny" {
            "Funny"
        } else {
            "Serious"
        };
        let summary = [category, score, action, outcome_label(result)]
            .iter()
            .filter(|part| !part.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" · ");
        if self.generation_is(guild_id, generation) {
            lock(&self.last_result).insert(guild_id.to_string(), summary.clone());
        }
        (self.log)(&format!("[Moderation] {summary}"));
        if matches!(result, "applied" | "review" | "already-set" | "cooldown") {
            if let Some(safety) = &self.safety {
                safety.record(guild_id, user_id, &summary, true, policy);
            }
        }
        summary
    }

    /// The speaking model receives only this tone cue, never a sanction.
    pub fn serious_tone(&self, guild_id: &str, text: &str, channel_id: &str) -> bool {
        let rules = self.rules(guild_id);
        !flag(&rules, "previewOnly") && self.serious_match_in(&rules, guild_id, text, channel_id)
    }

    pub fn serious_match(&self, guild_id: &str, text: &str, channel_id: &str) -> bool {
        let rules = self.rules(guild_id);
        self.serious_match_in(&rules, guild_id, text, channel_id)
    }

    fn serious_match_in(
        &self,
        rules: &Value,
        guild_id: &str,
        text: &str,
        channel_id: &str,
    ) -> bool {
        if rules.is_null() || text.is_empty() {
            return false;
        }
        if let Some(safety) = &self.safety {
            if !channel_id.is_empty()
                && !safety.allows(&safety.policy(guild_id), channel_id, "serious")
            {
                return false;
            }
        }
        match_text(rules, text)
            .get("category")
            .and_then(Value::as_str)
            == Some("serious")
    }

    /// Prompt-facing possibility notice. It must never claim that an action
    /// happened or will happen to a named speaker.
    pub fn notice(&self, guild_id: &str) -> String {
        let rules = self.rules(guild_id);
        if rules.is_null() {
            return String::new();
        }
        let actions = active_actions(&rules);
        if actions.is_empty() {
            return String::new();
        }
        if flag(&rules, "previewOnly") {
            return PREVIEW_NOTICE.to_string();
        }
        let serious = rules.get("serious").unwrap_or(&Value::Null);
        let scored = flag(serious, "enabled") && text_field(serious, "action") == "points";
        let list: Vec<&str> = actions
            .iter()
            .map(|action| match action.as_str() {
                "warn" => "ping and warn",
                "timeout" => "time out",
                other => other,
            })
            .collect();
        let tracked = if scored {
            " Kiku tracks moderation points on this server."
        } else {
            ""
        };
        format!(
            "Voice moderation is on.{tracked} Kiku may {} you when your speech matches a rule.",
            list.join(" or ")
        )
    }

    /// Mark the result of a forced bot-member refresh. A failed refresh keeps
    /// the permission report "unverified" so a later settings read cannot
    /// quietly restore stale green checks.
    pub fn refresh_bot(&self, guild_id: &str, bot_id: &str, fetched_member: &Value) -> bool {
        let ok = permission_snapshot(fetched_member, guild_id, bot_id);
        let mut unverified = lock(&self.unverified);
        if ok {
            unverified.remove(guild_id);
        } else {
            unverified.insert(guild_id.to_string());
        }
        ok
    }

    /// Advisory permission report for one guild page. Never cache or trust
    /// this when executing an action.
    pub fn permissions(&self, guild: &Value, rooms: &Value) -> Value {
        let guild_id = text_field(guild, "id");
        moderation_permissions(guild, rooms, self.is_unverified(guild_id))
    }

    fn is_unverified(&self, guild_id: &str) -> bool {
        lock(&self.unverified).contains(guild_id)
    }

    /// One Studio page: settings, permissions, bonds, points and last result.
    /// `guild` is the JSON view of a cached guild (id, name, channels or
    /// voiceChannels, and the member/permission snapshot used by
    /// [`crate::moderation_rules::moderation_permissions`]).
    pub fn page(&self, guild: &Value) -> Value {
        let guild_id = text_field(guild, "id");
        if guild_id.is_empty() {
            return Value::Null;
        }
        let settings = {
            let rules = self.rules(guild_id);
            if rules.is_null() {
                defaults()
            } else {
                rules
            }
        };
        let rooms = guild
            .get("voiceChannels")
            .cloned()
            .or_else(|| {
                guild
                    .get("channels")
                    .and_then(Value::as_array)
                    .map(|channels| {
                        Value::Array(
                            channels
                                .iter()
                                .filter(|channel| {
                                    channel.get("type").and_then(Value::as_i64) == Some(2)
                                })
                                .map(|channel| {
                                    json!({
                                        "id": channel.get("id").cloned().unwrap_or(Value::Null),
                                        "name": channel.get("name").cloned().unwrap_or(Value::Null),
                                        "guildId": guild_id,
                                        "permissions": channel.get("permissions").cloned().unwrap_or(Value::Null),
                                        "full": channel.get("full").cloned().unwrap_or(Value::Null),
                                    })
                                })
                                .collect(),
                        )
                    })
            })
            .unwrap_or(Value::Null);
        let permissions = self.permissions(guild, &rooms);
        let voice_channels: Vec<Value> = rooms
            .as_array()
            .map(|rooms| {
                rooms
                    .iter()
                    .filter_map(|room| {
                        room.get("id").and_then(Value::as_str).map(|id| {
                            json!({
                                "id": id,
                                "name": room.get("name").and_then(Value::as_str).unwrap_or(""),
                            })
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let reset = settings
            .get("serious")
            .and_then(|serious| serious.get("resetMinutes"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let bonds = self.lock_store().friendships(guild_id).unwrap_or_default();
        let points = self
            .lock_store()
            .moderation_scores(guild_id, reset, (self.now)())
            .unwrap_or_default();
        let last = self.last_result(guild_id);
        json!({
            "id": guild_id,
            "name": text_field(guild, "name"),
            "voiceChannels": voice_channels,
            "permissions": permissions,
            "settings": settings,
            "bonds": bonds,
            "points": points,
            "lastResult": last,
        })
    }

    /// Studio snapshot over every available guild page.
    pub fn pages(&self, guilds: &Value) -> Value {
        let servers: Vec<Value> = guilds
            .as_array()
            .map(|guilds| {
                guilds
                    .iter()
                    .filter(|guild| guild.get("available").and_then(Value::as_bool) == Some(true))
                    .filter_map(|guild| {
                        let page = self.page(guild);
                        (!page.is_null()).then_some(page)
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!({"ok": true, "servers": servers})
    }
}

/// Serenity REST adapter. Voice state changes go through the REST voice-state
/// endpoint; mute/deafen and timeouts use the member edit endpoint.
pub struct SerenitySink {
    http: Arc<serenity::http::Http>,
}

impl SerenitySink {
    pub fn new(http: Arc<serenity::http::Http>) -> Self {
        Self { http }
    }
}

fn guild_id(value: &str) -> Option<serenity::all::GuildId> {
    value
        .parse::<u64>()
        .ok()
        .map(serenity::all::GuildId::new)
}

fn user_id(value: &str) -> Option<serenity::all::UserId> {
    value
        .parse::<u64>()
        .ok()
        .map(serenity::all::UserId::new)
}

fn channel_id(value: &str) -> Option<serenity::all::ChannelId> {
    value
        .parse::<u64>()
        .ok()
        .map(serenity::all::ChannelId::new)
}

#[async_trait]
impl ActionSink for SerenitySink {
    async fn apply(&self, action: &ModerationAction) -> ActionOutcome {
        use serenity::all::{
            CreateAllowedMentions, CreateMessage, EditMember, MessageFlags, Timestamp,
        };

        if action.action == "count" {
            return ActionOutcome::Applied;
        }
        let (Some(guild), Some(user)) = (guild_id(&action.guild_id), user_id(&action.user_id))
        else {
            return ActionOutcome::Inactive;
        };
        let reason = format!("Kiku voice moderation ({})", action.category);
        let result: serenity::Result<()> = match action.action.as_str() {
            "warn" => {
                let Some(channel) = channel_id(&action.channel_id) else {
                    return ActionOutcome::Inactive;
                };
                let message = CreateMessage::new()
                    .content(format!("<@{}> {}", action.user_id, action.warning))
                    .allowed_mentions(CreateAllowedMentions::new().users([user]))
                    .flags(MessageFlags::SUPPRESS_EMBEDS);
                self.http
                    .send_message(channel, vec![], &message)
                    .await
                    .map(|_| ())
            }
            "timeout" => {
                let Ok(until) = Timestamp::from_millis(action.until_ms) else {
                    return ActionOutcome::InvalidRule;
                };
                let edit = EditMember::new().disable_communication_until_datetime(until);
                self.http
                    .edit_member(guild, user, &edit, Some(reason.as_str()))
                    .await
                    .map(|_| ())
            }
            "mute" => {
                let edit = EditMember::new().mute(true);
                self.http
                    .edit_member(guild, user, &edit, Some(reason.as_str()))
                    .await
                    .map(|_| ())
            }
            "deafen" => {
                let edit = EditMember::new().deafen(true);
                self.http
                    .edit_member(guild, user, &edit, Some(reason.as_str()))
                    .await
                    .map(|_| ())
            }
            "move" => {
                let Some(destination) = channel_id(&action.destination_id) else {
                    return ActionOutcome::InvalidDestination;
                };
                self.http
                    .edit_voice_state(guild, user, &json!({"channel_id": destination.get()}))
                    .await
            }
            "disconnect" => {
                self.http
                    .edit_voice_state(guild, user, &json!({"channel_id": Value::Null}))
                    .await
            }
            "kick" => {
                self.http
                    .kick_member(guild, user, Some(reason.as_str()))
                    .await
            }
            "ban" => {
                self.http
                    .ban_user(guild, user, 0, Some(reason.as_str()))
                    .await
            }
            _ => return ActionOutcome::InvalidRule,
        };
        match result {
            Ok(()) => ActionOutcome::Applied,
            Err(_) => ActionOutcome::DiscordError,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use tempfile::TempDir;

    use super::*;

    const GUILD: &str = "111111111111111111";
    const OTHER_GUILD: &str = "222222222222222222";
    const CHANNEL: &str = "333333333333333333";
    const SPEAKER: &str = "555555555555555555";
    const BOT: &str = "999999999999999999";
    const CODE: &str = "01";

    struct FakeSink {
        actions: Mutex<Vec<ModerationAction>>,
        outcomes: Mutex<HashMap<String, ActionOutcome>>,
        default: Mutex<ActionOutcome>,
        gate_action: Mutex<Option<String>>,
        gate: Mutex<Option<Arc<tokio::sync::Mutex<()>>>>,
        entered: Arc<tokio::sync::Notify>,
    }

    impl FakeSink {
        fn new() -> Self {
            Self {
                actions: Mutex::new(Vec::new()),
                outcomes: Mutex::new(HashMap::new()),
                default: Mutex::new(ActionOutcome::Applied),
                gate_action: Mutex::new(None),
                gate: Mutex::new(None),
                entered: Arc::new(tokio::sync::Notify::new()),
            }
        }

        fn actions(&self) -> Vec<ModerationAction> {
            self.actions.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ActionSink for FakeSink {
        async fn apply(&self, action: &ModerationAction) -> ActionOutcome {
            self.actions.lock().unwrap().push(action.clone());
            let gated = self.gate_action.lock().unwrap().as_deref()
                == Some(action.action.as_str());
            if gated {
                let gate = self.gate.lock().unwrap().clone();
                if let Some(gate) = gate {
                    self.entered.notify_one();
                    let _held = gate.lock().await;
                }
            }
            self.outcomes
                .lock()
                .unwrap()
                .get(&action.user_id)
                .copied()
                .unwrap_or(*self.default.lock().unwrap())
        }
    }

    struct Fixture {
        dir: TempDir,
        store: Arc<Mutex<Store>>,
        sink: Arc<FakeSink>,
        log: Arc<Mutex<Vec<String>>>,
        clock: Arc<Mutex<i64>>,
        moderation: Arc<VoiceModeration>,
    }

    impl Fixture {
        fn new() -> Self {
            Self::with_operators(HashSet::new())
        }

        fn with_operators(operators: HashSet<String>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(Mutex::new(Store::new(dir.path()).unwrap()));
            let sink = Arc::new(FakeSink::new());
            let log = Arc::new(Mutex::new(Vec::new()));
            let clock = Arc::new(Mutex::new(0_i64));
            let moderation = Arc::new(Self::build(
                &dir, &store, &sink, &log, &clock, operators,
            ));
            Self {
                dir,
                store,
                sink,
                log,
                clock,
                moderation,
            }
        }

        fn build(
            dir: &TempDir,
            store: &Arc<Mutex<Store>>,
            sink: &Arc<FakeSink>,
            log: &Arc<Mutex<Vec<String>>>,
            clock: &Arc<Mutex<i64>>,
            operators: HashSet<String>,
        ) -> VoiceModeration {
            let sink: Arc<dyn ActionSink> = sink.clone();
            let logger = log.clone();
            let clock = clock.clone();
            VoiceModeration::new(dir.path(), store.clone(), sink, operators)
                .with_logger(Arc::new(move |line: &str| {
                    logger.lock().unwrap().push(line.to_string());
                }))
                .with_clock(Arc::new(move || *clock.lock().unwrap()))
        }

        fn reload(&self) -> Arc<VoiceModeration> {
            Arc::new(Self::build(
                &self.dir,
                &self.store,
                &self.sink,
                &self.log,
                &self.clock,
                HashSet::new(),
            ))
        }

        fn now(&self) -> i64 {
            *self.clock.lock().unwrap()
        }

        fn advance(&self, ms: i64) {
            *self.clock.lock().unwrap() += ms;
        }

        fn save(&self, settings: &Value) -> Value {
            self.moderation
                .save_rules(GUILD, settings, &Value::Null, false)
                .unwrap()
        }

        fn reset_minutes(&self) -> i64 {
            self.moderation
                .rules(GUILD)
                .get("serious")
                .and_then(|serious| serious.get("resetMinutes"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
        }

        fn points(&self) -> Vec<Value> {
            self.store
                .lock()
                .unwrap()
                .moderation_scores(GUILD, self.reset_minutes(), self.now())
                .unwrap()
        }

        fn score(&self, user: &str) -> i64 {
            self.store
                .lock()
                .unwrap()
                .moderation_score(GUILD, user, self.reset_minutes(), self.now())
                .unwrap()
        }

        fn actions(&self) -> Vec<ModerationAction> {
            self.sink.actions()
        }

        fn logs(&self) -> String {
            self.log.lock().unwrap().join(" ")
        }

        async fn speak(
            &self,
            guild: &str,
            user: &str,
            text: &str,
            event: Option<&str>,
            current: bool,
        ) -> String {
            let segment = json!({
                "session": {"guildId": guild, "channelId": CHANNEL},
                "sessionId": "call",
                "userId": user,
                "text": text,
                "eventId": event,
                "current": current,
            });
            self.moderation.on_final(&segment).await
        }

        async fn say(&self, text: &str) -> String {
            self.speak(GUILD, SPEAKER, text, None, true).await
        }
    }

    fn points_rule() -> Value {
        let mut settings = defaults();
        settings["previewOnly"] = json!(false);
        settings["serious"]["enabled"] = json!(true);
        settings["serious"]["phrases"] = json!(["Idiot", "Du Idiot", "Dummkopf"]);
        settings
    }

    fn live_rules() -> Value {
        let mut rules = defaults();
        rules["previewOnly"] = json!(false);
        rules["cooldownSeconds"] = json!(30);
        rules["funnyMinBond"] = json!("anyone");
        rules["funny"]["enabled"] = json!(true);
        rules["funny"]["action"] = json!("move");
        rules["funny"]["channelId"] = json!(CHANNEL);
        rules["funny"]["phrases"] = json!(["Kiku Abflug", "Kiku eject me"]);
        rules["serious"]["enabled"] = json!(true);
        rules["serious"]["action"] = json!("mute");
        rules["serious"]["phrases"] = json!(["du Idiot", "you idiot"]);
        rules
    }

    fn level(points: i64, action: &str, timeout: i64) -> Value {
        json!({
            "enabled": true,
            "points": points,
            "action": action,
            "channelId": "",
            "timeoutMinutes": timeout,
        })
    }

    #[tokio::test]
    async fn voice_finals_escalate_from_warning_to_timeout_without_leaking_text() {
        let f = Fixture::with_operators(HashSet::from(["21".to_string()]));
        let mut settings = defaults();
        settings["previewOnly"] = json!(false);
        settings["cooldownSeconds"] = json!(60);
        settings["serious"]["enabled"] = json!(true);
        settings["serious"]["warning"] = json!("Please stop. Points {points}.");
        settings["serious"]["resetAfterLast"] = json!(false);
        settings["serious"]["steps"][1]["timeoutMinutes"] = json!(3);
        f.save(&settings);

        let segment = |event: &str, user: &str| {
            json!({
                "session": {"guildId": GUILD, "channelId": "30"},
                "sessionId": "call",
                "userId": user,
                "eventId": event,
                "text": "You idiot!",
                "mics": ["20", "21"],
                "current": true,
            })
        };

        let protected = f.moderation.on_final(&segment("a", "21")).await;
        assert!(protected.contains("protected"), "{protected}");
        assert!(f.points().is_empty());
        assert!(f.actions().is_empty());

        let segment_a = segment("a", "20");
        let segment_b = segment("b", "20");
        let first = f.moderation.on_final(&segment_a);
        let duplicate = f.moderation.on_final(&segment_a);
        let second = f.moderation.on_final(&segment_b);
        let (_, _, _) = tokio::join!(first, duplicate, second);

        let actions = f.actions();
        assert_eq!(actions.len(), 2, "{actions:?}");
        assert_eq!(actions[0].action, "warn");
        assert_eq!(actions[0].warning, "Please stop. Points 1.");
        assert_eq!(actions[1].action, "timeout");
        assert_eq!(actions[1].until_ms, f.now() + 180_000);
        assert_eq!(f.score("20"), 2);

        f.moderation.on_final(&segment("c", "20")).await;
        let writes = f
            .actions()
            .into_iter()
            .filter(|action| action.action != "count")
            .count();
        assert_eq!(writes, 2, "the repeated tier respects cooldown");
        assert_eq!(f.points()[0]["points"], json!(3));
        assert!(f.moderation.last_result(GUILD).contains("cooldown"));

        let logs = f.logs();
        assert!(!logs.to_lowercase().contains("idiot"));
        assert!(!logs.contains("Please stop"));
        assert!(!logs.contains("<@20>"));
    }

    #[tokio::test]
    async fn preview_simulates_escalation_without_touching_live_points() {
        let f = Fixture::new();
        let config = points_rule();
        f.save(&config);
        f.say("du Idiot").await;
        let before = f.points();
        assert_eq!(before[0]["points"], json!(1));

        let mut preview = config.clone();
        preview["previewOnly"] = json!(true);
        f.save(&preview);
        f.say("Idiot").await;
        assert_eq!(
            f.moderation.last_result(GUILD),
            "Serious · 1 point · warn · Preview only"
        );
        f.say("Dummkopf").await;
        assert_eq!(
            f.moderation.last_result(GUILD),
            "Serious · 2 points → 0 · timeout · Preview only"
        );
        f.say("Idiot").await;
        assert_eq!(f.points(), before, "preview never writes live totals");

        f.save(&preview);
        f.say("Idiot").await;
        assert_eq!(
            f.moderation.last_result(GUILD),
            "Serious · 1 point · warn · Preview only"
        );
        assert_eq!(f.actions().len(), 1);

        f.save(&config);
        f.say("Idiot").await;
        assert_eq!(f.actions()[1].action, "timeout");
        assert!(f.points().is_empty());
        let logs = f.logs();
        assert!(!logs.contains("Idiot") && !logs.contains("Dummkopf"));
        assert!(!logs.contains(SPEAKER));
    }

    #[tokio::test]
    async fn whole_word_hits_skip_levels_and_only_fire_the_highest_step() {
        let f = Fixture::new();
        let mut config = points_rule();
        config["serious"]["phrases"] = json!(["Idiot", "du", "DU IDIOT", "Du Idiot", "Dummkopf"]);
        config["serious"]["steps"] = json!([
            level(4, "mute", 5),
            {
                "enabled": false,
                "points": 3,
                "action": "deafen",
                "channelId": "",
                "timeoutMinutes": 5,
            },
            level(1, "warn", 5),
            level(2, "timeout", 17),
        ]);
        config["serious"]["resetAfterLast"] = json!(false);
        f.save(&config);
        let saved = f.reload().rules(GUILD);
        assert_eq!(
            saved["serious"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|step| step["points"].clone())
                .collect::<Vec<_>>(),
            vec![json!(1), json!(2), json!(3), json!(4)]
        );

        f.say("Idioten").await;
        assert!(f.actions().is_empty(), "whole words only");

        f.say("Du, IDIOT! Idiot. Dummkopf.").await;
        let actions = f.actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].action, "timeout");
        assert_eq!(actions[0].points, 3);
        assert_eq!(actions[0].timeout_minutes, 17);
        assert_eq!(f.score(SPEAKER), 3);

        f.say("Idiot").await;
        assert_eq!(f.actions()[1].action, "mute");
        f.say("Idiot").await;
        assert_eq!(f.actions()[2].action, "count", "the tier hits cooldown");
        assert_eq!(f.score(SPEAKER), 5);
        f.advance(60_000);
        f.say("Idiot").await;
        assert_eq!(f.actions()[3].action, "mute");
    }

    #[tokio::test]
    async fn custom_gaps_destinations_and_zero_cooldown_survive_reloading_rules() {
        let f = Fixture::new();
        let mut settings = points_rule();
        settings["cooldownSeconds"] = json!(0);
        settings["serious"]["resetMinutes"] = json!(2);
        settings["serious"]["resetAfterLast"] = json!(false);
        settings["serious"]["steps"] = json!([
            {
                "enabled": false,
                "points": 1,
                "action": "warn",
                "channelId": "",
                "timeoutMinutes": 5,
            },
            {
                "enabled": true,
                "points": 2,
                "action": "move",
                "channelId": CHANNEL,
                "timeoutMinutes": 5,
            },
            level(4, "disconnect", 5),
        ]);
        let saved = f.save(&settings);
        assert_eq!(saved, settings);
        assert_eq!(f.reload().rules(GUILD), settings);

        for _ in 0..5 {
            f.say("Du Idiot!").await;
        }
        let actions: Vec<String> = f.actions().iter().map(|action| action.action.clone()).collect();
        assert_eq!(
            actions,
            vec!["count", "move", "count", "disconnect", "disconnect"]
        );
        assert_eq!(f.actions()[1].destination_id, CHANNEL);
        assert_eq!(f.points()[0]["points"], json!(5));

        f.advance(120_000);
        assert!(f.points().is_empty());
        f.say("Idiot").await;
        assert_eq!(f.points()[0]["points"], json!(1));
    }

    #[tokio::test]
    async fn points_and_reset_keys_survive_reopening_and_stay_per_guild() {
        let f = Fixture::new();
        f.save(&points_rule());
        f.say("Idiot").await;
        let stored = f.points();
        let key = stored[0]["key"].as_str().unwrap().to_string();
        assert_eq!(stored[0]["points"], json!(1));

        let reopened = Store::new(f.dir.path()).unwrap();
        assert_eq!(
            reopened
                .moderation_score(GUILD, SPEAKER, 0, f.now())
                .unwrap(),
            1
        );
        drop(reopened);

        f.store
            .lock()
            .unwrap()
            .set_moderation_score(OTHER_GUILD, SPEAKER, 3, 0)
            .unwrap();
        assert!(f.moderation.reset_points(OTHER_GUILD, &key).is_err());
        assert_eq!(
            f.store
                .lock()
                .unwrap()
                .moderation_score(OTHER_GUILD, SPEAKER, 0, 0)
                .unwrap(),
            3
        );

        assert!(f.moderation.reset_points(GUILD, &key).unwrap());
        assert!(f.points().is_empty());
        assert_eq!(f.moderation.last_result(GUILD), "Serious · Points cleared");
        assert!(f.moderation.reset_points(GUILD, &key).is_err());
    }

    #[tokio::test]
    async fn manual_reset_cancels_a_pending_escalation() {
        let f = Fixture::new();
        let mut config = points_rule();
        config["serious"]["resetAfterLast"] = json!(false);
        f.save(&config);
        f.say("Idiot").await;
        assert_eq!(f.score(SPEAKER), 1);
        let key = f.points()[0]["key"].as_str().unwrap().to_string();

        let gate = Arc::new(tokio::sync::Mutex::new(()));
        let held = gate.lock().await;
        *f.sink.gate_action.lock().unwrap() = Some("timeout".to_string());
        *f.sink.gate.lock().unwrap() = Some(gate.clone());

        let flag = Arc::new(AtomicBool::new(true));
        let moderation = f.moderation.clone();
        let task_flag = flag.clone();
        let task = tokio::spawn(async move {
            let segment = json!({
                "session": {"guildId": GUILD, "channelId": CHANNEL},
                "sessionId": "call",
                "userId": SPEAKER,
                "text": "Idiot",
                "current": true,
            });
            let is_current = move || task_flag.load(Ordering::SeqCst);
            moderation.on_final_with(&segment, &is_current).await
        });
        f.sink.entered.notified().await;
        assert_eq!(f.score(SPEAKER), 1, "the pending action has not scored yet");

        assert!(f.moderation.reset_points(GUILD, &key).unwrap());
        flag.store(false, Ordering::SeqCst);
        drop(held);
        let summary = task.await.unwrap();
        assert!(summary.contains("Call or permissions changed"), "{summary}");
        assert!(f.points().is_empty());
    }

    #[tokio::test]
    async fn failed_or_protected_actions_never_advance_the_ladder() {
        for outcome in [
            ActionOutcome::Protected,
            ActionOutcome::Inactive,
            ActionOutcome::MissingPermission,
            ActionOutcome::DiscordError,
        ] {
            let f = Fixture::new();
            *f.sink.default.lock().unwrap() = outcome;
            f.save(&points_rule());
            f.say("Idiot").await;
            assert!(f.points().is_empty(), "{outcome:?} advanced the ladder");
        }
    }

    #[tokio::test]
    async fn funny_requires_a_full_utterance_and_serious_wins_overlaps() {
        let f = Fixture::new();
        let mut rules = live_rules();
        rules["funny"]["phrases"] =
            json!(["Kiku Abflug", "Kiku eject me", "you idiot", "Kiku tschüss"]);
        f.save(&rules);
        for text in [
            "er sagte Kiku Abflug",
            "Kiku Abflug Alex",
            "du Idiotisch",
            "you idiots",
            "Kiku, disconnect Alex",
            "Kiku, move <@123> to some channel",
        ] {
            f.say(text).await;
        }
        f.speak(OTHER_GUILD, SPEAKER, "du Idiot", None, true)
            .await;
        f.speak(GUILD, SPEAKER, "du Idiot", None, false).await;
        assert!(f.actions().is_empty());

        f.say("KIKU, tschu\u{0308}ss!").await;
        f.speak(GUILD, "666666666666666666", "You idiot.", None, true)
            .await;
        f.speak(GUILD, "777777777777777777", "HeY, DU – Idiot!", None, true)
            .await;
        let calls: Vec<(String, String, String)> = f
            .actions()
            .iter()
            .map(|action| {
                (
                    action.user_id.clone(),
                    action.category.clone(),
                    action.action.clone(),
                )
            })
            .collect();
        assert_eq!(
            calls,
            vec![
                (SPEAKER.to_string(), "funny".to_string(), "move".to_string()),
                (
                    "666666666666666666".to_string(),
                    "serious".to_string(),
                    "mute".to_string()
                ),
                (
                    "777777777777777777".to_string(),
                    "serious".to_string(),
                    "mute".to_string()
                ),
            ]
        );
    }

    #[tokio::test]
    async fn friendship_gates_funny_while_serious_still_applies() {
        let f = Fixture::new();
        let scope = format!("{GUILD}:{SPEAKER}");
        f.store
            .lock()
            .unwrap()
            .set_prefs(
                &scope,
                &json!({
                    "bond": {"sessions": 0, "seconds": 0, "familiarity": 29.9, "lastAt": null},
                    "banter": true,
                }),
            )
            .unwrap();
        let mut rules = live_rules();
        rules["funnyMinBond"] = json!("friend");
        f.save(&rules);
        f.say("Kiku Abflug").await;
        assert!(f.logs().contains("Below the friendship minimum"));
        assert!(f.actions().is_empty());

        f.store
            .lock()
            .unwrap()
            .set_prefs(&scope, &json!({"bond": {"familiarity": 30.0}}))
            .unwrap();
        f.say("Kiku Abflug").await;
        assert_eq!(f.actions()[0].category, "funny");

        let mut preview = rules.clone();
        preview["previewOnly"] = json!(true);
        f.save(&preview);
        assert!(!f.moderation.serious_tone(GUILD, "du Idiot", CHANNEL));
        f.save(&rules);
        assert!(f.moderation.serious_tone(GUILD, "hey du Idiot", CHANNEL));
        assert!(!f.moderation.serious_tone(OTHER_GUILD, "hey du Idiot", CHANNEL));

        f.advance(30_000);
        f.store
            .lock()
            .unwrap()
            .set_prefs(&scope, &json!({"banter": false}))
            .unwrap();
        f.say("Kiku Abflug").await;
        assert!(f.logs().contains("Banter off"));
        f.say("du Idiot").await;
        assert_eq!(
            f.actions().last().map(|action| action.category.as_str()),
            Some("serious")
        );
    }

    #[tokio::test]
    async fn a_broken_friendship_blocks_only_funny() {
        let f = Fixture::new();
        let mut rules = live_rules();
        rules["funnyMinBond"] = json!("friend");
        f.save(&rules);
        let scope = format!("{GUILD}:broken");
        f.store
            .lock()
            .unwrap()
            .set_prefs(&scope, &json!({"bond": {"sessions": "private"}}))
            .unwrap();
        f.speak(GUILD, "broken", "Kiku Abflug", None, true)
            .await;
        assert!(f.logs().contains("Friendship unavailable"));
        assert!(!f.logs().contains("private"));
        assert!(f.actions().is_empty());

        f.say("du Idiot").await;
        assert_eq!(f.actions()[0].category, "serious");
    }

    #[tokio::test]
    async fn switching_rules_off_keeps_configuration_and_silences_notice() {
        let f = Fixture::new();
        let mut rules = live_rules();
        rules["serious"]["enabled"] = json!(false);
        f.save(&rules);
        assert!(!f.moderation.serious_tone(GUILD, "du Idiot", CHANNEL));
        assert!(!f.moderation.notice(GUILD).contains("mute"));
        f.say("du Idiot").await;
        f.say("Kiku Abflug").await;
        let actions: Vec<String> = f.actions().iter().map(|action| action.action.clone()).collect();
        assert_eq!(actions, vec!["move"]);
        assert_eq!(f.reload().rules(GUILD)["serious"], rules["serious"]);
    }

    #[tokio::test]
    async fn duplicate_event_ids_count_once_but_new_segments_count_again() {
        let f = Fixture::new();
        let mut config = points_rule();
        config["serious"]["resetAfterLast"] = json!(false);
        f.save(&config);
        f.speak(GUILD, SPEAKER, "Du Idiot", Some("one"), true)
            .await;
        let repeated = f
            .speak(GUILD, SPEAKER, "Du Idiot", Some("one"), true)
            .await;
        assert_eq!(repeated, "");
        assert_eq!(f.score(SPEAKER), 1);
        f.speak(GUILD, SPEAKER, "Du Idiot", Some("two"), true)
            .await;
        assert_eq!(f.score(SPEAKER), 2);

        let f = Fixture::new();
        let mut config = points_rule();
        config["serious"]["resetAfterLast"] = json!(false);
        f.save(&config);
        f.say("Idiot").await;
        f.say("Idiot").await;
        assert_eq!(f.score(SPEAKER), 2, "no event id counts every delivery");
    }

    #[tokio::test]
    async fn destructive_steps_need_confirmation_and_preview_is_exempt() {
        let f = Fixture::new();
        let mut settings = points_rule();
        settings["serious"]["steps"] = json!([
            level(1, "warn", 5),
            {
                "enabled": true,
                "points": 2,
                "action": "kick",
                "channelId": "",
                "timeoutMinutes": 5,
            },
        ]);
        let mut preview = settings.clone();
        preview["previewOnly"] = json!(true);
        f.save(&preview);
        assert!(
            f.moderation
                .save_rules(GUILD, &settings, &Value::Null, false)
                .is_err()
        );
        f.moderation
            .save_rules(GUILD, &settings, &Value::Null, true)
            .unwrap();
        assert!(f.moderation.notice(GUILD).contains("kick"));
        f.say("Idiot").await;
        assert_eq!(f.points()[0]["points"], json!(1));
        f.say("Idiot").await;
        assert_eq!(f.actions().last().unwrap().action, "kick");
        assert!(f.points().is_empty(), "the last tier resets after it fires");
    }

    #[tokio::test]
    async fn notice_and_tone_only_offer_a_possibility() {
        let f = Fixture::new();
        assert_eq!(f.moderation.notice(GUILD), "");
        assert!(!f.moderation.serious_tone(GUILD, "du Idiot", CHANNEL));

        let mut preview = live_rules();
        preview["previewOnly"] = json!(true);
        f.save(&preview);
        assert_eq!(f.moderation.notice(GUILD), PREVIEW_NOTICE);
        assert!(!f.moderation.serious_tone(GUILD, "du Idiot", CHANNEL));

        f.save(&live_rules());
        let notice = f.moderation.notice(GUILD);
        assert_eq!(
            notice,
            "Voice moderation is on. Kiku may mute or move you when your speech matches a rule."
        );
        assert!(notice.contains("may"));
        assert!(f.moderation.serious_tone(GUILD, "hey du Idiot", CHANNEL));
        assert!(!f.moderation.serious_tone(OTHER_GUILD, "hey du Idiot", CHANNEL));

        let mut scored = points_rule();
        scored["previewOnly"] = json!(false);
        f.save(&scored);
        assert!(f
            .moderation
            .notice(GUILD)
            .contains("tracks moderation points"));
    }

    #[tokio::test]
    async fn permission_refresh_marks_failed_verification_unverified() {
        let f = Fixture::new();
        let member = json!({"id": BOT, "guildId": GUILD});
        assert!(f.moderation.refresh_bot(GUILD, BOT, &member));
        assert!(!f.moderation.refresh_bot(
            GUILD,
            BOT,
            &json!({"id": "123456789012345678", "guildId": GUILD})
        ));

        let guild = json!({
            "id": GUILD,
            "name": "Server",
            "available": true,
            "channels": [
                {"id": CHANNEL, "type": 2, "name": "Lounge"},
                {"id": CODE, "type": 0, "name": "Chat"},
            ],
        });
        let page = f.moderation.page(&guild);
        assert_eq!(page["id"], json!(GUILD));
        assert_eq!(
            page["voiceChannels"],
            json!([{"id": CHANNEL, "name": "Lounge"}])
        );
        assert_eq!(page["settings"]["previewOnly"], json!(true));
        assert_eq!(page["permissions"]["roles"]["status"], json!("unknown"));
        assert_eq!(page["points"], json!([]));

        let pages = f
            .moderation
            .pages(&json!([guild, {"id": OTHER_GUILD, "available": false}]));
        assert_eq!(pages["ok"], json!(true));
        assert_eq!(pages["servers"].as_array().unwrap().len(), 1);
    }
}