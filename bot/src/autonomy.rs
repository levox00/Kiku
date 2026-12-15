//! Conversation autonomy, ported from `src/autonomy.js` and
//! `src/autonomy-page.js`.
//!
//! Decisions are pure: the live host supplies the current room, the settings
//! lookups and the optional friendship/mood signals. Nothing here resolves a
//! Discord object or performs a write, so every rule is testable without a
//! gateway.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;
use unicode_normalization::UnicodeNormalization;

use crate::call_questions::call_question;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutonomyError(String);

impl AutonomyError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AutonomyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AutonomyError {}

type Result<T> = std::result::Result<T, AutonomyError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(AutonomyError::new(message))
}

fn ensure(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        fail(message)
    }
}

fn option(id: impl Into<String>, label: impl Into<String>) -> Value {
    json!({"id": id.into(), "label": label.into()})
}

fn toggle(key: &str, label: &str, help: &str, default: bool) -> Value {
    json!({"type":"toggle","key":key,"label":label,"help":help,"default":default})
}

fn number(key: &str, label: &str, help: &str, default: i64, min: i64, max: i64) -> Value {
    json!({"type":"number","key":key,"label":label,"help":help,"default":default,"min":min,"max":max})
}

fn input(
    key: &str,
    label: &str,
    help: &str,
    default: &str,
    maxlength: usize,
    multiline: bool,
) -> Value {
    json!({"type":if multiline {"multiline"} else {"text"},"key":key,"label":label,"help":help,
        "default":default,"maxLength":maxlength})
}

fn select(key: &str, label: &str, help: &str, options: Vec<Value>) -> Value {
    let default = options
        .first()
        .and_then(|option| option.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    json!({"type":"select","key":key,"label":label,"help":help,"default":default,"options":options})
}

/// The Studio schema for the Autonomy page. Field order mirrors the JS page.
pub fn autonomy_page() -> Value {
    json!({
        "id":"autonomy",
        "title":"Autonomy",
        "description":"Choose when Kiku speaks, which tools she can use and how long her voice actions last on this server.",
        "sections":[
            {
                "title":"Conversation",
                "description":"Applies to Cascade voice calls. Commands and moderation always run first.",
                "fields":[
                    toggle("enabled","Enable Autonomy","Controls optional initiative, style, tools and timers. Group replies also work with Autonomy off.",false),
                    select("turns","Group replies","Balanced uses names and recent spoken replies to interpret “you”. Only when addressed requires a call name. Every turn bypasses group filtering.",vec![
                        option("balanced","Balanced"), option("direct","Only when addressed"), option("all","Every turn")
                    ]),
                    input("alias","Extra call name","Optional nickname alongside Kiku. Voice commands still start with Kiku.","",32,false),
                    number("talk","Join other remarks (%)","Chance of commenting on a group remark in Balanced mode. Kiku skips turns addressed to someone else.",35,0,100),
                    number("gap","Time between comments (s)","Minimum gap before joining in again without a direct question.",8,0,300),
                    toggle("listen","Skip short acknowledgements","Let “mhm” and similar responses pass in solo and Balanced calls.",true)
                ]
            },
            {
                "title":"Conversation tools",
                "description":"After a pause, the configured text model sees recent remarks and may choose one tool. Enable Events and say “Kiku events on”. Everyone in a call must opt in.",
                "fields":[
                    select("tools","Tool mode","Preview records decisions here. Suggest sends confirmation cards. Automatic also allows the direct actions selected below.",vec![
                        option("off","Off"),option("preview","Preview only"),option("suggest","Suggest actions"),option("auto","Automatic")
                    ]),
                    toggle("toolVoice","Cascade voice","Use final speech from the current call. AI Actions also requires Voice requests and Natural requests.",false),
                    toggle("toolChat","Channel chat","Consider ordinary messages by opted-in authors. Requires Chat, Include ordinary messages, Chat mentions and Natural requests.",false),
                    number("toolTurns","Recent remarks","Keep this many short remarks in memory for up to one minute. Chat history stays with one author and channel.",4,1,8),
                    number("toolPause","Pause before choosing (s)","Wait for a break. New speech cancels the pending decision.",4,1,20),
                    number("toolCooldown","Action interval (s)","Minimum time between choices on this server. Each feature keeps its own limits.",60,5,3600),
                    number("toolLimit","Action limit","Maximum per call or per ten minutes of chat on this server.",4,1,30)
                ]
            },
            {
                "title":"Direct actions",
                "description":"Automatic mode only. Enable each feature on its own page too. Personal changes and reminders still need confirmation.",
                "fields":[
                    toggle("autoPoll","Publish polls","Post a vote with choices from the conversation in the same channel.",false),
                    toggle("autoRoom","Create private rooms","Create a private room for the speaker or current call. Nobody is moved.",false),
                    toggle("autoTeams","Teams and move invitations","Post teams or invite volunteers to move. Each person still opts in.",false),
                    toggle("autoSound","Play sounds","Choose a Soundboard slot with reaction phrases. Requires automatic reactions, friendship and permission to play.",false),
                    toggle("autoGame","Suggest games","Offer a game from Gaming to an opted-in player.",false)
                ]
            },
            {
                "title":"Context moderation",
                "description":"Cascade voice only. An exact rule always takes priority. Context can flag the latest speaker once. Preview never changes points or Discord.",
                "fields":[
                    toggle("contextSerious","Recognize targeted abuse","Use the enabled Serious rule or one point for a personal insult. The model can misread context. Test in Preview first.",false),
                    toggle("contextFunny","Recognize playful challenges","Use the enabled Funny rule for a willing speaker. Friendship and banter settings apply.",false),
                    toggle("contextLive","Apply context matches","Requires Automatic mode and live Moderation rules. Voice mutes, deafens and moves require matching recovery timers. Kicks and bans always stay in review.",false),
                    toggle("contextRemoval","Allow disconnects and timeouts","Also allow these configured outcomes for context matches. Leave off to hold them for review.",false)
                ]
            },
            {
                "title":"Initiative",
                "description":"Needs Events enabled and “Kiku events on” from every listener. Shared Events limits still apply.",
                "fields":[
                    toggle("proactive","Start conversations","After a quiet spell, try one short line about the last remark using the configured dialogue model.",false),
                    number("quiet","Silence before speaking (s)","Wait after the latest audible activity. The longer Events wait wins.",45,15,3600),
                    number("cooldown","Minimum interval (s)","Time between spontaneous lines. The longer Events cooldown wins.",300,60,86400),
                    number("limit","Maximum per call","Counts all spontaneous lines, including Events. The smaller limit wins.",3,1,20),
                    number("chance","Spontaneity (%)","Chance per new topic. Kiku never keeps rolling during the same silence.",65,0,100),
                    input("starters","Your conversation starters","Optional alternative to generated lines. One per line, up to 180 characters each.","",900,true)
                ]
            },
            {
                "title":"Personality",
                "description":"Fine-tune spoken replies alongside your character in Personality.",
                "fields":[
                    toggle("expressive","Companion style","Keep replies conversational and skip routine offers of help.",true),
                    select("stance","Opinions","How readily Kiku takes a side.",vec![option("casual","Share a preference"),option("strong","Speak her mind"),option("neutral","Stay neutral")]),
                    select("length","Reply length","Guidance for the dialogue model.",vec![option("short","One short reaction"),option("natural","Conversational"),option("detail","Explain when useful")]),
                    toggle("questions","Ask follow-up questions","Only when the answer would add something.",false)
                ]
            },
            {
                "title":"Social behavior",
                "description":"Friendship follows each person across servers. Their banter opt-out always wins.",
                "fields":[
                    select("teasing","Teasing","Only with friends who play along. Serious moments take priority.",vec![option("gentle","Gentle"),option("dry","Dry wit"),option("off","Off")]),
                    number("bond","Minimum friendship","Required for teasing and spontaneous inside jokes.",30,30,100),
                    toggle("mood","Adapt to mood","Use volunteered moods from Relationships and respond gently to distress.",true),
                    toggle("jokes","Recall inside jokes","Initiative can use a saved Relationships joke once per call, only for the same consenting audience.",false)
                ]
            },
            {
                "title":"Moderation recovery",
                "description":"Only new live actions by Kiku qualify. Leaving or changing channels cancels the return. Check pending actions below before switching off.",
                "fields":[
                    select("scope","Eligible rules","Applies to enabled timers, including actions in points steps.",vec![option("funny","Funny only"),option("serious","Serious only"),option("both","Funny and Serious")]),
                    toggle("mute","Automatically unmute","Remove a server mute. Personal microphone settings stay untouched.",false),
                    number("muteSeconds","Mute duration (s)","From the successful action.",15,5,86400),
                    toggle("deafen","Automatically undeafen","Clear only Kiku’s own server deafen.",false),
                    number("deafenSeconds","Deafen duration (s)","From the successful action.",15,5,86400),
                    toggle("move","Return to original channel","Only if the member stayed at the destination and both still have access.",false),
                    number("moveSeconds","Return after (s)","From the successful move.",30,5,86400),
                    toggle("resume","Resume after restart","Requires View Audit Log and matching evidence after a gap. Uncertain actions need manual review.",true)
                ]
            }
        ]
    })
}

/// Every field of the Autonomy schema, flattened in page order.
pub fn fields() -> Vec<Value> {
    autonomy_page()
        .get("sections")
        .and_then(Value::as_array)
        .map(|sections| {
            sections
                .iter()
                .filter_map(|section| section.get("fields").and_then(Value::as_array))
                .flat_map(|fields| fields.iter().cloned())
                .collect()
        })
        .unwrap_or_default()
}

/// Settings defaults derived from the schema. Every optional feature is off.
pub fn default_settings() -> Value {
    let mut out = Map::new();
    for field in fields() {
        if let (Some(key), Some(default)) = (
            field.get("key").and_then(Value::as_str),
            field.get("default"),
        ) {
            out.insert(key.to_string(), default.clone());
        }
    }
    Value::Object(out)
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn is_format_char(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn allowed_text(text: &str, maxlength: usize, multiline: bool) -> bool {
    char_len(text) <= maxlength
        && !text.chars().any(|c| {
            (c.is_control() && !(multiline && matches!(c, '\n' | '\r')))
                || matches!(c, '<' | '>' | '@')
                || is_format_char(c)
        })
        && (multiline || !text.contains(['\r', '\n']))
}

/// Validate and normalize one Autonomy payload over the schema defaults.
///
/// `loading` mirrors the control page: missing keys receive defaults, while a
/// save must contain exactly the visible keys (no client-invented settings).
pub fn sanitize_settings(source: &Value, loading: bool) -> Result<Value> {
    let Some(source) = source.as_object() else {
        return fail("Expected a page of settings.");
    };
    let schema = fields();
    if !loading {
        let allowed: std::collections::HashSet<&str> = schema
            .iter()
            .filter_map(|field| field.get("key").and_then(Value::as_str))
            .collect();
        ensure(
            source.len() == allowed.len() && source.keys().all(|key| allowed.contains(key.as_str())),
            "Refresh the page before saving.",
        )?;
    }
    let mut clean = Map::new();
    for field in &schema {
        let key = field.get("key").and_then(Value::as_str).unwrap_or("");
        let label = field.get("label").and_then(Value::as_str).unwrap_or(key);
        let kind = field.get("type").and_then(Value::as_str).unwrap_or("");
        let value = match (loading, source.get(key)) {
            (_, Some(value)) => value.clone(),
            (true, None) => field.get("default").cloned().unwrap_or(Value::Null),
            (false, None) => return fail(format!("Check {label}.")),
        };
        let value = match kind {
            "toggle" => {
                ensure(value.is_boolean(), format!("Check {label}."))?;
                value
            }
            "number" => {
                let min = field.get("min").and_then(Value::as_i64).unwrap_or(0);
                let max = field.get("max").and_then(Value::as_i64).unwrap_or(0);
                let valid = value
                    .as_i64()
                    .is_some_and(|number| (min..=max).contains(&number));
                ensure(
                    valid,
                    format!("{label} must be a whole number between {min} and {max}."),
                )?;
                value
            }
            "select" => {
                let text = value.as_str().unwrap_or("");
                let options = field.get("options").and_then(Value::as_array);
                ensure(
                    options.is_some_and(|options| {
                        options
                            .iter()
                            .any(|option| option.get("id").and_then(Value::as_str) == Some(text))
                    }),
                    format!("Choose an available option for {label}."),
                )?;
                value
            }
            "text" | "multiline" => {
                let text = value.as_str().unwrap_or("");
                let maxlength = field.get("maxLength").and_then(Value::as_u64).unwrap_or(0) as usize;
                ensure(
                    value.is_string() && allowed_text(text, maxlength, kind == "multiline"),
                    format!("Check {label} (up to {maxlength} characters)."),
                )?;
                Value::from(text.trim())
            }
            _ => return fail(format!("Check {label}.")),
        };
        clean.insert(key.to_string(), value);
    }
    Ok(Value::Object(clean))
}

pub fn validate_autonomy(value: &Value) -> Result<Value> {
    let value = sanitize_settings(value, false)?;
    let settings = AutonomySettings::from_value(&value);
    if !settings.alias.is_empty() {
        static ALIAS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^[\p{L}\p{N}][\p{L}\p{M}\p{N} '-]*$").expect("alias regex")
        });
        ensure(
            ALIAS.is_match(&settings.alias),
            "Use a spoken name without mentions or links.",
        )?;
    }
    for line in settings.starters.split(['\r', '\n']) {
        ensure(
            char_len(line) <= 180
                && !line.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '@'))
                && !line.to_lowercase().contains("http://")
                && !line.to_lowercase().contains("https://"),
            "Keep each starter under 181 characters without mentions or links.",
        )?;
    }
    Ok(value)
}

fn string(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

fn integer(value: &Value, key: &str, fallback: i64) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(fallback)
}

fn decimal(value: &Value, key: &str, fallback: f64) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(fallback)
}

/// Typed view of the Autonomy settings used by the decision engine.
#[derive(Debug, Clone)]
pub struct AutonomySettings {
    pub enabled: bool,
    pub turns: String,
    pub alias: String,
    pub talk: f64,
    pub gap: i64,
    pub listen: bool,
    pub tools: String,
    pub tool_voice: bool,
    pub tool_chat: bool,
    pub tool_turns: i64,
    pub tool_pause: i64,
    pub tool_cooldown: i64,
    pub tool_limit: i64,
    pub auto_poll: bool,
    pub auto_room: bool,
    pub auto_teams: bool,
    pub auto_sound: bool,
    pub auto_game: bool,
    pub context_serious: bool,
    pub context_funny: bool,
    pub context_live: bool,
    pub context_removal: bool,
    pub proactive: bool,
    pub quiet: i64,
    pub cooldown: i64,
    pub limit: i64,
    pub chance: f64,
    pub starters: String,
    pub expressive: bool,
    pub stance: String,
    pub length: String,
    pub questions: bool,
    pub teasing: String,
    pub bond: f64,
    pub mood: bool,
    pub jokes: bool,
    pub scope: String,
    pub mute: bool,
    pub mute_seconds: i64,
    pub deafen: bool,
    pub deafen_seconds: i64,
    pub move_member: bool,
    pub move_seconds: i64,
    pub resume: bool,
}

impl Default for AutonomySettings {
    fn default() -> Self {
        Self::from_value(&default_settings())
    }
}

impl AutonomySettings {
    pub fn from_value(value: &Value) -> Self {
        Self {
            enabled: flag(value, "enabled"),
            turns: string(value, "turns"),
            alias: string(value, "alias"),
            talk: decimal(value, "talk", 35.0),
            gap: integer(value, "gap", 8),
            listen: value.get("listen").and_then(Value::as_bool).unwrap_or(true),
            tools: string(value, "tools"),
            tool_voice: flag(value, "toolVoice"),
            tool_chat: flag(value, "toolChat"),
            tool_turns: integer(value, "toolTurns", 4),
            tool_pause: integer(value, "toolPause", 4),
            tool_cooldown: integer(value, "toolCooldown", 60),
            tool_limit: integer(value, "toolLimit", 4),
            auto_poll: flag(value, "autoPoll"),
            auto_room: flag(value, "autoRoom"),
            auto_teams: flag(value, "autoTeams"),
            auto_sound: flag(value, "autoSound"),
            auto_game: flag(value, "autoGame"),
            context_serious: flag(value, "contextSerious"),
            context_funny: flag(value, "contextFunny"),
            context_live: flag(value, "contextLive"),
            context_removal: flag(value, "contextRemoval"),
            proactive: flag(value, "proactive"),
            quiet: integer(value, "quiet", 45),
            cooldown: integer(value, "cooldown", 300),
            limit: integer(value, "limit", 3),
            chance: decimal(value, "chance", 65.0),
            starters: string(value, "starters"),
            expressive: value
                .get("expressive")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            stance: string(value, "stance"),
            length: string(value, "length"),
            questions: flag(value, "questions"),
            teasing: string(value, "teasing"),
            bond: decimal(value, "bond", 30.0),
            mood: value.get("mood").and_then(Value::as_bool).unwrap_or(true),
            jokes: flag(value, "jokes"),
            scope: string(value, "scope"),
            mute: flag(value, "mute"),
            mute_seconds: integer(value, "muteSeconds", 15),
            deafen: flag(value, "deafen"),
            deafen_seconds: integer(value, "deafenSeconds", 15),
            move_member: flag(value, "move"),
            move_seconds: integer(value, "moveSeconds", 30),
            resume: value.get("resume").and_then(Value::as_bool).unwrap_or(true),
        }
    }
}

/// One member of the live voice room. Names are only addressing evidence and
/// never authorize a command or a memory lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomMember {
    pub id: String,
    pub display_name: String,
    pub global_name: String,
    pub username: String,
    pub bot: bool,
}

impl RoomMember {
    pub fn new(id: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            global_name: String::new(),
            username: String::new(),
            bot: false,
        }
    }

    fn names(&self) -> [&str; 3] {
        [
            self.display_name.as_str(),
            self.global_name.as_str(),
            self.username.as_str(),
        ]
    }
}

/// The room facts needed for one decision. There is no Discord handle here.
#[derive(Debug, Clone)]
pub struct CallView {
    pub session_id: String,
    pub guild_id: String,
    pub channel_id: String,
    pub pipeline: String,
    /// Whether the model pipeline treats the call as a group call.
    pub group: bool,
    /// Voice members when the host has a cached member list. `None` means the
    /// member list is unavailable, which conservatively keeps group filtering.
    pub members: Option<Vec<RoomMember>>,
    pub bot_id: String,
}

impl Default for CallView {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            guild_id: String::new(),
            channel_id: String::new(),
            pipeline: "cascade".to_string(),
            group: true,
            members: None,
            bot_id: String::new(),
        }
    }
}

/// The host's read-only signals. Implementations commonly wrap the Store, the
/// moderation rules and the relationship settings.
pub trait AutonomySignals: Send + Sync {
    /// Voluntarily shared mood label for this person (`happy`, `low`, ...).
    fn mood(&self, _guild_id: &str, _user_id: &str) -> String {
        String::new()
    }

    /// Store friendship: `{"score": 0-100, "banter": bool}`.
    fn friendship(&self, _guild_id: &str, _user_id: &str) -> Value {
        json!({"score":0,"banter":true})
    }

    /// The enabled Serious rule (or context match) for this utterance.
    fn serious(&self, _guild_id: &str, _text: &str, _channel_id: &str) -> bool {
        false
    }

    fn event_enabled(&self, _guild_id: &str) -> bool {
        false
    }

    fn server_name(&self, _guild_id: &str) -> String {
        String::new()
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoSignals;

impl AutonomySignals for NoSignals {}

#[derive(Debug, Clone)]
struct CallState {
    last: f64,
    focus: Option<String>,
    until: f64,
    candidate: Option<String>,
    topic: Option<ProactiveTopic>,
    controller: Option<CancellationToken>,
}

impl Default for CallState {
    fn default() -> Self {
        Self {
            last: f64::NEG_INFINITY,
            focus: None,
            until: 0.0,
            candidate: None,
            topic: None,
            controller: None,
        }
    }
}

/// A remark held in RAM for one optional Initiative attempt. It is never a
/// command and never a persistence candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct ProactiveTopic {
    pub guild_id: String,
    pub user_id: String,
    pub text: String,
    pub at: f64,
}

/// One participation decision. `listen_only` is the JS boolean return value:
/// true means the speech is audible but must not start a reply.
#[derive(Debug, Clone, PartialEq)]
pub struct ListenDecision {
    pub listen_only: bool,
    pub reason: String,
    pub trace: Option<&'static str>,
    pub direct: bool,
    pub follow: bool,
    pub group: bool,
    pub candidate: bool,
    pub proactive: Option<ProactiveTopic>,
}

impl ListenDecision {
    fn silent() -> Self {
        Self {
            listen_only: false,
            reason: String::new(),
            trace: None,
            direct: false,
            follow: false,
            group: false,
            candidate: false,
            proactive: None,
        }
    }

    pub fn listens_only(&self) -> bool {
        self.listen_only
    }
}

pub type SettingsHook = Arc<dyn Fn(&str) -> Value + Send + Sync>;
pub type NowHook = Arc<dyn Fn() -> f64 + Send + Sync>;
pub type RandomHook = Arc<dyn Fn() -> f64 + Send + Sync>;
pub type ReportHook = Arc<dyn Fn(&str, &str, &str) + Send + Sync>;
pub type IdentityHook = Arc<dyn Fn() -> String + Send + Sync>;

/// Participation state for live Cascade calls.
///
/// The optional hooks default to the page defaults, the wall clock and a
/// host-supplied random source. Tests inject fixed values and never need
/// Discord.
pub struct ConversationAutonomy {
    settings: SettingsHook,
    signals: Arc<dyn AutonomySignals>,
    now: NowHook,
    random: RandomHook,
    identity: IdentityHook,
    report: ReportHook,
    calls: Mutex<HashMap<String, CallState>>,
    current: Mutex<Option<String>>,
}

impl ConversationAutonomy {
    pub fn new(settings: SettingsHook, signals: Arc<dyn AutonomySignals>) -> Self {
        Self {
            settings,
            signals,
            now: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_millis() as f64)
                    .unwrap_or(0.0)
            }),
            random: Arc::new(|| {
                use std::hash::{BuildHasher, Hasher};
                let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
                hasher.write_u64(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_nanos() as u64)
                        .unwrap_or(0),
                );
                (hasher.finish() % 10_000) as f64 / 10_000.0
            }),
            identity: Arc::new(|| "Kiku".to_string()),
            report: Arc::new(|_, _, _| {}),
            calls: Mutex::new(HashMap::new()),
            current: Mutex::new(None),
        }
    }

    pub fn with_hooks(
        mut self,
        now: NowHook,
        random: RandomHook,
        identity: IdentityHook,
        report: ReportHook,
    ) -> Self {
        self.now = now;
        self.random = random;
        self.identity = identity;
        self.report = report;
        self
    }

    pub fn enter(&self, session_id: &str) {
        if let Ok(mut current) = self.current.lock() {
            *current = Some(session_id.to_string());
        }
    }

    pub fn leave(&self, session_id: &str) {
        if let Ok(mut current) = self.current.lock() {
            if current.as_deref() == Some(session_id) {
                *current = None;
            }
        }
        self.audience_changed(session_id);
    }

    pub fn current(&self) -> Option<String> {
        self.current.lock().ok().and_then(|current| current.clone())
    }

    pub fn settings_for(&self, guild_id: &str) -> AutonomySettings {
        AutonomySettings::from_value(&(self.settings)(guild_id))
    }

    fn now_ms(&self) -> f64 {
        (self.now)()
    }

    /// Cancel a pending decision and the one-attempt topic in the live call.
    pub fn interrupt(&self) {
        let Some(call) = self.current() else {
            return;
        };
        let mut calls = match self.calls.lock() {
            Ok(calls) => calls,
            Err(_) => return,
        };
        let Some(state) = calls.get_mut(&call) else {
            return;
        };
        state.topic = None;
        if let Some(controller) = state.controller.take() {
            controller.cancel();
        }
    }

    /// A room or audience change retires every temporary address rule.
    pub fn audience_changed(&self, session_id: &str) {
        let state = self
            .calls
            .lock()
            .ok()
            .and_then(|mut calls| calls.remove(session_id));
        if let Some(controller) = state.and_then(|state| state.controller) {
            controller.cancel();
        }
    }

    /// Only an audible reply from the current call establishes a follow-up
    /// window. A cancelled draft cannot claim "you".
    pub fn spoke(&self, session_id: &str, user_id: &str) {
        if self.current().as_deref() != Some(session_id) || user_id.is_empty() {
            return;
        }
        let Ok(mut calls) = self.calls.lock() else {
            return;
        };
        let Some(state) = calls.get_mut(session_id) else {
            return;
        };
        if state.candidate.as_deref() != Some(user_id) {
            return;
        }
        state.focus = Some(user_id.to_string());
        state.until = self.now_ms() + 20_000.0;
    }

    fn state_update<F: FnOnce(&mut CallState)>(&self, session_id: &str, update: F) {
        if let Ok(mut calls) = self.calls.lock() {
            update(calls.entry(session_id.to_string()).or_default());
        }
    }

    pub fn friendship(&self, guild_id: &str, user_id: &str) -> Value {
        (self.signals).friendship(guild_id, user_id)
    }

    pub fn friend(&self, guild_id: &str, user_id: &str, cfg: &AutonomySettings) -> bool {
        let bond = self.friendship(guild_id, user_id);
        bond.get("banter").and_then(Value::as_bool) == Some(true)
            && bond.get("score").and_then(Value::as_f64).unwrap_or(0.0) >= cfg.bond
    }

    /// `true` is the allow path (also for an empty guild, matching solo calls).
    pub fn allow_banter(&self, guild_id: Option<&str>, user_id: &str, utterance: &str) -> bool {
        let Some(guild_id) = guild_id else {
            return true;
        };
        let cfg = self.settings_for(guild_id);
        !cfg.enabled
            || (cfg.teasing != "off"
                && !distress(&words(utterance))
                && !sensitive(&(self.signals).mood(guild_id, user_id))
                && self.friend(guild_id, user_id, &cfg))
    }

    /// The spoken-style suffix for a Cascade reply. Chat and serious turns get
    /// no companion instruction.
    pub fn style(
        &self,
        guild_id: Option<&str>,
        user_id: &str,
        utterance: &str,
        serious: bool,
        source: &str,
    ) -> String {
        let Some(guild_id) = guild_id.filter(|id| !id.is_empty()) else {
            return String::new();
        };
        if source == "chat" || user_id.is_empty() {
            return String::new();
        }
        let cfg = self.settings_for(guild_id);
        if !cfg.enabled || !cfg.expressive || serious {
            return String::new();
        }
        let mood = (self.signals).mood(guild_id, user_id);
        if distress(&words(utterance)) || sensitive(&mood) {
            return if cfg.mood {
                "Be gentle. Listen, acknowledge the feeling and skip jokes, advice and teasing."
            } else {
                "No jokes or teasing."
            }
            .to_string();
        }
        let mut parts = vec!["Talk like a friend. Skip offers of assistance.".to_string()];
        parts.push(
            match cfg.stance.as_str() {
                "strong" => "Take a side. Disagree kindly when warranted.",
                "neutral" => "Stay neutral.",
                _ => "Have personal preferences.",
            }
            .to_string(),
        );
        parts.push(
            match cfg.length.as_str() {
                "short" => "Use one short spoken reaction.",
                "detail" => "Explain when useful.",
                _ => "Use a natural conversational rhythm.",
            }
            .to_string(),
        );
        parts.push(
            if cfg.questions {
                "Ask only genuine follow-ups."
            } else {
                "Avoid routine follow-up questions."
            }
            .to_string(),
        );
        parts.push(
            if cfg.teasing != "off" && self.friend(guild_id, user_id, &cfg) {
                if cfg.teasing == "dry" {
                    "Use dry wit only if reciprocated."
                } else {
                    "Keep any mutual teasing gentle."
                }
            } else {
                "Do not tease."
            }
            .to_string(),
        );
        if cfg.mood && mood == "happy" {
            parts.push("Match the cheerful energy.".to_string());
        }
        parts.join(" ").trim().to_string()
    }

    /// The complete `listenOnly` decision from the JS engine.
    pub fn listen_only(
        &self,
        call: &CallView,
        user_id: &str,
        text: &str,
        is_current: &dyn Fn() -> bool,
        trace: Option<&dyn Fn(&str)>,
    ) -> ListenDecision {
        let mut out = ListenDecision::silent();
        if self.current().as_deref() != Some(call.session_id.as_str())
            || call.pipeline != "cascade"
            || user_id.is_empty()
        {
            return out;
        }
        let cfg = self.settings_for(&call.guild_id);
        if !cfg.enabled && !call.group {
            return out;
        }
        if !is_current() {
            out.listen_only = true;
            return out;
        }
        self.interrupt();
        let normalized = words(text);
        let line = start(&normalized);
        let now = self.now_ms();
        let others: Vec<&RoomMember> = call
            .members
            .as_ref()
            .map(|members| {
                members
                    .iter()
                    .filter(|member| {
                        member.id != user_id && member.id != call.bot_id && !member.bot
                    })
                    .collect()
            })
            .unwrap_or_default();
        let group = call.group && (call.members.is_none() || !others.is_empty());
        let group_filter = group && cfg.turns != "all";
        let named_other = group
            && others.iter().any(|member| {
                member
                    .names()
                    .iter()
                    .filter(|name| !name.is_empty())
                    .any(|name| calls_name(&line, &words(name), text))
            });
        let mut names: Vec<String> = vec!["kiku".to_string()];
        let server = (self.signals).server_name(&call.guild_id);
        if !server.is_empty() {
            names.push(words(&server));
        }
        if cfg.enabled && !cfg.alias.is_empty() {
            names.push(words(&cfg.alias));
        }
        let identity = (self.identity)();
        if !identity.is_empty() {
            names.push(words(&identity));
        }
        names.retain(|name| !name.is_empty());
        names.dedup();

        let explicit = names.iter().any(|name| {
            calls_name(&line, name, text)
                || (!named_other
                    && (line.starts_with(&format!("du heißt selber {name} "))
                        || line == format!("du heißt selber {name}")
                        || line == format!("your name is {name}")))
        });
        // Parakeet can clip the first consonant; only accept that variant at a
        // clear address boundary, never over a real member.
        let clipped = LazyLock::new(|| Regex::new(r"(?i)^iku\b[!,?]").expect("clipped name"));
        let direct = explicit || (!named_other && clipped.is_match(text.trim()));
        let other = !direct && named_other;
        static FILLER_YES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:ja|jo|yeah|yes|yup|jap|genau|right|danke|thanks)$")
                .expect("filler regex")
        });
        let filler = acknowledgement().is_match(&normalized) || FILLER_YES.is_match(&normalized);
        let check = !named_other && !call_question(&line, "").is_empty();
        let state = self
            .calls
            .lock()
            .ok()
            .and_then(|calls| calls.get(&call.session_id).cloned())
            .unwrap_or_default();
        let follow = state.focus.as_deref() == Some(user_id)
            && now < state.until
            && !other
            && (second_person().is_match(&line)
                || correction().is_match(&line)
                || text.trim().ends_with('?'));
        let ambiguous = second_person().is_match(&line) && !follow && !check;
        let serious = cfg.enabled
            && ((self.signals).serious(&call.guild_id, text, &call.channel_id)
                || distress(&normalized));

        let mut reason = String::new();
        let stale_focus = other
            || state.focus.as_deref() != Some(user_id)
            || now >= state.until;
        if !direct {
            if group_filter && other {
                reason = "Another listener was addressed".to_string();
            } else if group_filter && cfg.turns == "direct" {
                reason = "Waiting for a direct request".to_string();
            } else if group_filter && ambiguous {
                reason = "Unclear who was addressed".to_string();
            } else if group_filter && laugh().is_match(&normalized) {
                reason = "Laughter".to_string();
            } else if (!group || group_filter) && cfg.listen && filler {
                reason = "Short acknowledgement".to_string();
            } else if group_filter
                && !check
                && !follow
                && !serious
                && !question().is_match(&line)
                && !text.trim().ends_with('?')
            {
                if !cfg.enabled || now - state.last < cfg.gap as f64 * 1000.0 {
                    reason = "Giving others a turn".to_string();
                } else if (self.random)() * 100.0 >= cfg.talk {
                    reason = "Listening to the group".to_string();
                }
            }
        }
        let candidate = reason.is_empty();
        self.state_update(&call.session_id, |next| {
            if stale_focus {
                next.focus = None;
            }
            next.candidate = if reason.is_empty() {
                Some(user_id.to_string())
            } else {
                None
            };
            if reason.is_empty() {
                next.last = now;
            }
        });
        let trace_name = if group {
            Some(if !reason.is_empty() {
                if other {
                    "address-other"
                } else if ambiguous {
                    "address-unclear"
                } else {
                    "address-listen"
                }
            } else if direct {
                "address-bot"
            } else if follow {
                "address-followup"
            } else {
                "address-room"
            })
        } else {
            None
        };
        if let (Some(trace), Some(name)) = (trace, trace_name) {
            trace(name);
        }
        out.trace = trace_name;
        out.direct = direct;
        out.follow = follow;
        out.group = group;
        out.candidate = candidate;
        out.reason = reason.clone();
        if !cfg.enabled {
            out.listen_only = !reason.is_empty();
            return out;
        }
        let report_text = if !reason.is_empty() {
            reason.clone()
        } else if direct {
            "Direct request".to_string()
        } else if follow {
            "Follow-up".to_string()
        } else {
            "Joining the conversation".to_string()
        };
        (self.report)(&call.guild_id, "autonomy", &report_text);

        if cfg.proactive
            && !check
            && !serious
            && !other
            && !ambiguous
            && !laugh().is_match(&normalized)
            && !filler
            && !direct
            && !normalized.is_empty()
            && (self.signals).event_enabled(&call.guild_id)
        {
            let topic = ProactiveTopic {
                guild_id: call.guild_id.clone(),
                user_id: user_id.to_string(),
                text: text.trim().chars().take(320).collect(),
                at: now,
            };
            self.state_update(&call.session_id, |next| {
                next.topic = Some(topic.clone());
            });
            out.proactive = Some(topic);
        }
        out.listen_only = !reason.is_empty();
        out
    }

    /// Take (and clear) the one pending Initiative topic for this call.
    pub fn take_topic(&self, session_id: &str) -> Option<ProactiveTopic> {
        let mut calls = self.calls.lock().ok()?;
        let state = calls.get_mut(session_id)?;
        state.topic.take()
    }

    pub fn has_topic(&self, session_id: &str) -> bool {
        self.calls
            .lock()
            .ok()
            .and_then(|calls| calls.get(session_id).map(|state| state.topic.is_some()))
            .unwrap_or(false)
    }

    /// Install the cancellation token for a pending initiative attempt. When
    /// the call ends or the audience changes, the token is cancelled.
    pub fn set_controller(&self, session_id: &str, controller: CancellationToken) {
        self.state_update(session_id, |state| state.controller = Some(controller));
    }

    pub fn clear_controller(&self, session_id: &str) {
        self.state_update(session_id, |state| state.controller = None);
    }
}

fn sensitive(mood: &str) -> bool {
    matches!(mood, "low" | "stressed" | "tired")
}

static ACKNOWLEDGEMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:m+h+m*|h+m+|aha|uh huh|ähm|äh|yep|jep|okay|ok|ach so|alles klar|got it)$")
        .expect("acknowledgement regex")
});
fn acknowledgement() -> &'static Regex {
    &ACKNOWLEDGEMENT
}

static QUESTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:wer|was|wo|wann|warum|wieso|wie|welche\p{L}*|sollen|should|what|when|who|where|why|how|anyone|jemand)\b")
        .expect("question regex")
});
fn question() -> &'static Regex {
    &QUESTION
}

static DISTRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:mir geht (?:es |s )?(?:heute |echt |sehr |richtig )*(?:schlecht|mies)|ich bin (?:echt |sehr )?(?:traurig|gestresst)|i (?:feel|am) (?:awful|sad|stressed)|kein spaß|hör auf|stop teasing)\b")
        .expect("distress regex")
});
fn distress(line: &str) -> bool {
    DISTRESS.is_match(line)
}

static SECOND_PERSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:du|dir|dich|dein(?:e|en|em|er|es)?|you|your|yours|youre)\b")
        .expect("second person regex")
});
fn second_person() -> &'static Regex {
    &SECOND_PERSON
}
static CORRECTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:nein|no|i meant|ich meinte|korrektur|actually|warum|why|doch|und|and|what|was|wieso|wie bitte)\b")
        .expect("correction regex")
});
fn correction() -> &'static Regex {
    &CORRECTION
}
static LAUGH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:ha|he|hi)(?: *(?:ha|he|hi))+$").expect("laugh regex")
});
fn laugh() -> &'static Regex {
    &LAUGH
}
static THIRD_PERSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:hat|ist|war|kann|soll|meint|sagt|sagte|fragt|heißt|is|was|said|says|asked|has|should)\b")
        .expect("third person regex")
});

/// NFKC, lowercase and collapse punctuation into single spaces.
pub fn words(text: &str) -> String {
    static SEPARATOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[^\p{L}\p{M}\p{N}]+").expect("word separator"));
    let normalized: String = text.nfkc().collect::<String>().to_lowercase();
    SEPARATOR.replace_all(&normalized, " ").trim().to_string()
}

fn addressed(line: &str, name: &str) -> bool {
    !name.is_empty()
        && (line == name
            || line.starts_with(&format!("{name} "))
            || line.ends_with(&format!(" {name}")))
}

fn start(line: &str) -> String {
    static GREETING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:hey|hi|hallo|okay|ok|yo) ").expect("greeting regex")
    });
    GREETING.replace(line, "").to_string()
}

fn calls_name(line: &str, name: &str, text: &str) -> bool {
    if name.is_empty() || !addressed(line, name) {
        return false;
    }
    if line == name {
        return true;
    }
    if let Some(rest) = line.strip_prefix(&format!("{name} ")) {
        static PUNCT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:(?:hey|hi|hallo)[, ]+)?[^,?!]+[,!]").expect("punctuation regex")
        });
        return !THIRD_PERSON.is_match(rest)
            || SECOND_PERSON.is_match(rest)
            || PUNCT.is_match(text.trim());
    }
    // “Wer ist Kiku?” and “I spoke to Sam” are mentions.
    static MENTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:ist|heißt|über|mit|von|is|about|to|called|like)$")
            .expect("mention regex")
    });
    let before = line.strip_suffix(name).unwrap_or(line).trim_end();
    !MENTION.is_match(before)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    #[derive(Default)]
    struct TestSignals {
        mood: StdMutex<String>,
        serious: StdMutex<bool>,
        events: StdMutex<bool>,
        friendship: StdMutex<Value>,
    }

    impl AutonomySignals for TestSignals {
        fn mood(&self, _guild: &str, _user: &str) -> String {
            self.mood.lock().unwrap().clone()
        }
        fn friendship(&self, _guild: &str, _user: &str) -> Value {
            self.friendship.lock().unwrap().clone()
        }
        fn serious(&self, _guild: &str, _text: &str, _channel: &str) -> bool {
            *self.serious.lock().unwrap()
        }
        fn event_enabled(&self, _guild: &str) -> bool {
            *self.events.lock().unwrap()
        }
    }

    fn settings_hook(settings: Value) -> (SettingsHook, Arc<StdMutex<Value>>) {
        let shared = Arc::new(StdMutex::new(settings));
        let hook = {
            let shared = shared.clone();
            Arc::new(move |_guild: &str| shared.lock().unwrap().clone()) as SettingsHook
        };
        (hook, shared)
    }

    fn autonomy(settings: Value, now: f64) -> ConversationAutonomy {
        let (hook, _) = settings_hook(settings);
        ConversationAutonomy::new(hook, Arc::new(TestSignals::default())).with_hooks(
            Arc::new(move || now),
            Arc::new(|| 0.0),
            Arc::new(|| "Kiku".to_string()),
            Arc::new(|_, _, _| {}),
        )
    }

    fn call(group: bool, members: Option<Vec<RoomMember>>) -> CallView {
        CallView {
            session_id: "s1".to_string(),
            guild_id: "g1".to_string(),
            channel_id: "c1".to_string(),
            pipeline: "cascade".to_string(),
            group,
            members,
            bot_id: "99".to_string(),
        }
    }

    fn group_members() -> Option<Vec<RoomMember>> {
        Some(vec![
            RoomMember::new("20", "Alex"),
            RoomMember::new("21", "Sam"),
        ])
    }

    #[test]
    fn page_contains_every_documented_field_and_defaults_are_safe() {
        let page = autonomy_page();
        assert_eq!(page["id"], "autonomy");
        assert_eq!(fields().len(), 44);
        let defaults = default_settings();
        assert_eq!(defaults["enabled"], false);
        assert_eq!(defaults["turns"], "balanced");
        assert_eq!(defaults["talk"], 35);
        assert_eq!(defaults["listen"], true);
        assert_eq!(defaults["teasing"], "gentle");
        assert_eq!(defaults["scope"], "funny");
        assert_eq!(defaults["resume"], true);
        for field in fields() {
            let key = field["key"].as_str().unwrap();
            assert_eq!(defaults.get(key), field.get("default"), "{key}");
        }
    }

    #[test]
    fn validation_accepts_defaults_and_rejects_alias_starters_and_ranges() {
        let defaults = default_settings();
        assert_eq!(validate_autonomy(&defaults).unwrap(), defaults);
        let mut bad = defaults.clone();
        bad["alias"] = json!("bad <@1>");
        assert!(validate_autonomy(&bad).is_err());
        let mut bad = defaults.clone();
        bad["talk"] = json!(101);
        assert!(validate_autonomy(&bad).is_err());
        let mut bad = defaults.clone();
        bad["starters"] = json!("hello\nhttps://example.org");
        assert!(validate_autonomy(&bad).is_err());
        let mut extra = defaults.clone();
        extra["nonsense"] = json!(true);
        assert!(validate_autonomy(&extra).is_err());
        let mut crlf = defaults.clone();
        crlf["starters"] = json!("one line
second line");
        assert!(validate_autonomy(&crlf).is_ok());
        assert!(sanitize_settings(&json!({}), true).is_ok());
    }

    #[test]
    fn direct_address_and_open_questions_start_a_reply() {
        let mut settings = default_settings();
        settings["enabled"] = json!(true);
        let a = autonomy(settings, 1_000.0);
        a.enter("s1");
        let c = call(false, Some(Vec::new()));
        let direct = a.listen_only(&c, "20", "Hey Kiku, how are you?", &|| true, None);
        assert!(!direct.listens_only());
        assert!(direct.direct);
        let question = a.listen_only(&c, "20", "What is everyone playing?", &|| true, None);
        assert!(!question.listens_only());
        let filler = a.listen_only(&c, "20", "mhm", &|| true, None);
        assert!(filler.listens_only());
        assert_eq!(filler.reason, "Short acknowledgement");
    }

    #[test]
    fn another_listener_and_ambiguous_you_are_listened_to() {
        let a = autonomy(default_settings(), 1_000.0);
        a.enter("s1");
        let c = call(true, group_members());
        let other = a.listen_only(&c, "20", "Hey Sam, are you there?", &|| true, None);
        assert!(other.listens_only());
        assert_eq!(other.reason, "Another listener was addressed");
        assert_eq!(other.trace, Some("address-other"));
        let ambiguous = a.listen_only(&c, "20", "Can you pass the salt?", &|| true, None);
        assert!(ambiguous.listens_only());
        assert_eq!(ambiguous.reason, "Unclear who was addressed");
    }

    #[test]
    fn follow_up_window_requires_an_audible_reply_from_the_candidate() {
        let a = autonomy(default_settings(), 1_000.0);
        a.enter("s1");
        let c = call(true, group_members());
        let first = a.listen_only(&c, "20", "Kiku, tell us a joke", &|| true, None);
        assert!(!first.listens_only());
        a.spoke("s1", "21");
        let wrong = a.listen_only(&c, "20", "What did you mean?", &|| true, None);
        assert!(wrong.listens_only());
        let again = a.listen_only(&c, "20", "Kiku, tell us a joke", &|| true, None);
        assert!(!again.listens_only());
        a.spoke("s1", "20");
        let follow = a.listen_only(&c, "20", "What did you mean?", &|| true, None);
        assert!(!follow.listens_only());
        assert!(follow.follow);
    }

    #[test]
    fn interrupt_and_audience_change_clear_state() {
        let mut settings = default_settings();
        settings["enabled"] = json!(true);
        let a = autonomy(settings, 1_000.0);
        a.enter("s1");
        let c = call(false, Some(Vec::new()));
        a.listen_only(&c, "20", "Kiku are you there", &|| true, None);
        assert!(a.calls.lock().unwrap().contains_key("s1"));
        a.interrupt();
        assert!(!a.has_topic("s1"));
        a.audience_changed("s1");
        assert!(!a.calls.lock().unwrap().contains_key("s1"));
    }

    #[test]
    fn disabled_autonomy_keeps_group_listening_but_allows_direct_replies() {
        let a = autonomy(default_settings(), 1_000.0);
        a.enter("s1");
        let solo = call(false, Some(Vec::new()));
        assert!(!a
            .listen_only(&solo, "20", "Kiku hello", &|| true, None)
            .listens_only());
        assert!(!a.listen_only(&solo, "20", "just talking", &|| true, None).listen_only);
        let group = call(true, group_members());
        let missed = a.listen_only(&group, "20", "just talking", &|| true, None);
        assert!(missed.listens_only());
    }

    #[test]
    fn banter_and_style_respect_friendship_mood_and_distress() {
        let mut settings = default_settings();
        settings["enabled"] = json!(true);
        let (hook, _) = settings_hook(settings);
        let signals = Arc::new(TestSignals::default());
        *signals.friendship.lock().unwrap() = json!({"score":60,"banter":true});
        let a = ConversationAutonomy::new(hook, signals.clone());
        assert!(a.allow_banter(Some("g1"), "20", "hello"));
        assert!(a.style(Some("g1"), "20", "hello", false, "voice").contains("gentle"));
        *signals.friendship.lock().unwrap() = json!({"score":60,"banter":false});
        assert!(!a.allow_banter(Some("g1"), "20", "hello"));
        *signals.mood.lock().unwrap() = "low".to_string();
        assert!(a
            .style(Some("g1"), "20", "hello", false, "voice")
            .contains("Be gentle"));
        assert!(!a.allow_banter(Some("g1"), "20", "hello"));
        *signals.mood.lock().unwrap() = "happy".to_string();
        assert!(a.style(Some("g1"), "20", "hello", true, "voice").is_empty());
        assert!(a.style(Some("g1"), "20", "hello", false, "chat").is_empty());
        assert!(a.allow_banter(None, "20", "hello"));
    }

    #[test]
    fn initiative_topic_is_gated_by_events_and_marked_data_only() {
        let mut settings = default_settings();
        settings["enabled"] = json!(true);
        settings["proactive"] = json!(true);
        let (hook, _) = settings_hook(settings);
        let signals = Arc::new(TestSignals::default());
        let a = ConversationAutonomy::new(hook, signals.clone());
        a.enter("s1");
        let group = call(true, group_members());
        assert!(a
            .listen_only(&group, "20", "I like tea", &|| true, None)
            .proactive
            .is_none());
        *signals.events.lock().unwrap() = true;
        let decision = a.listen_only(&group, "20", "I like tea", &|| true, None);
        assert_eq!(decision.proactive.as_ref().unwrap().text, "I like tea");
        assert_eq!(a.take_topic("s1").unwrap().user_id, "20");
        assert!(!a.has_topic("s1"));
    }
}