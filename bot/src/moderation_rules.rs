//! Voice moderation rules, ported from `src/moderation-rules.js`.
//!
//! Pure data handling: rule defaults, validation, phrase matching, point
//! escalation and the advisory permission report. Nothing here caches live
//! Discord state or performs a network call.

use std::cmp::Ordering;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use unicode_normalization::UnicodeNormalization;

pub const FUNNY_ACTIONS: [&str; 4] = ["move", "disconnect", "mute", "deafen"];
/// Actions a serious threshold may trigger (never `points` itself).
pub const SERIOUS_ACTIONS: [&str; 8] = [
    "move",
    "disconnect",
    "mute",
    "deafen",
    "warn",
    "timeout",
    "kick",
    "ban",
];
/// Top-level serious actions: the ladder plus every threshold action.
pub const SERIOUS_RULE_ACTIONS: [&str; 9] = [
    "move", "disconnect", "mute", "deafen", "warn", "timeout", "kick", "ban", "points",
];
pub const FRIENDSHIP_LEVELS: [&str; 4] = ["anyone", "acquaintance", "friend", "close"];
pub const COOLDOWNS: [i64; 6] = [0, 10, 30, 60, 120, 300];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RulesError(String);

impl RulesError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RulesError {}

type Result<T> = std::result::Result<T, RulesError>;

/// One of the two rule categories. The category only changes limits and the
/// action whitelist; both share the same phrase pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Category {
    Funny,
    Serious,
}

impl Category {
    fn name(self) -> &'static str {
        match self {
            Self::Funny => "funny",
            Self::Serious => "serious",
        }
    }
}

/// The JavaScript default rules object.
pub fn defaults() -> Value {
    json!({
        "funny": {
            "enabled": false,
            "action": "disconnect",
            "channelId": "",
            "phrases": ["Kiku eject me"],
        },
        "serious": {
            "enabled": false,
            "action": "points",
            "channelId": "",
            "phrases": ["you idiot"],
            "warning": "Please keep it respectful. You have {points} warning points.",
            "timeoutMinutes": 5,
            "resetMinutes": 1440,
            "resetAfterLast": true,
            "steps": [
                { "enabled": true, "points": 1, "action": "warn", "channelId": "", "timeoutMinutes": 5 },
                { "enabled": true, "points": 2, "action": "timeout", "channelId": "", "timeoutMinutes": 5 },
            ],
        },
        "funnyMinBond": "friend",
        "previewOnly": true,
        "cooldownSeconds": 60,
    })
}

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(RulesError::new(message))
}

/// Accept integer JSON numbers, including floats with no fractional part, the
/// way `Number.isInteger` does for a parsed JS payload.
fn as_integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                return Some(value);
            }
            let value = number.as_f64()?;
            if value.is_finite() && value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
                Some(value as i64)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn integer(value: &Value, min: i64, max: i64, label: &str) -> Result<i64> {
    match as_integer(value) {
        Some(value) if value >= min && value <= max => Ok(value),
        _ => fail(format!("{label} must be a whole number from {min} to {max}.")),
    }
}

fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

/// `rule?.key`: a missing rule or a non-object behaves like an empty object.
fn field<'a>(rule: &'a Value, key: &str) -> Option<&'a Value> {
    object(rule).and_then(|rule| rule.get(key))
}

/// `{ ...fallback, ...rule }.key`: a key present on the rule wins, even null.
fn merged<'a>(rule: &'a Value, fallback: &'a Value, key: &str) -> Option<&'a Value> {
    field(rule, key).or_else(|| field(fallback, key))
}

const DESTINATION_ERROR: &str = "Choose a voice channel on this server for each enabled move.";

fn destination(rule: &Value, active: bool, guild: &Value) -> Result<String> {
    if field(rule, "action").and_then(Value::as_str) != Some("move") {
        return Ok(String::new());
    }
    let id = match field(rule, "channelId") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(id)) => id.clone(),
        Some(_) => return fail(DESTINATION_ERROR),
    };
    let checked = active || !id.is_empty();
    if checked && !SNOWFLAKE.is_match(&id) {
        return fail(DESTINATION_ERROR);
    }
    if active && !guild.is_null() {
        let voice = guild
            .get("channels")
            .and_then(Value::as_array)
            .is_some_and(|channels| {
                channels
                    .iter()
                    .any(|channel| channel.get("id").and_then(Value::as_str) == Some(id.as_str())
                        && channel.get("type").and_then(Value::as_i64) == Some(2))
            });
        if !voice {
            return fail(DESTINATION_ERROR);
        }
    }
    Ok(id)
}

static SNOWFLAKE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{17,20}$").unwrap());
static WORD_SEPARATOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{M}\p{N}]+").unwrap());
static LETTER_OR_DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]").unwrap());

/// `NFKC`, lowercase, then collapse everything that is not a letter, mark or
/// digit into single spaces. Punctuation and emoji never split words but can
/// separate them.
fn words(text: &str) -> String {
    let normalized: String = text.nfkc().collect::<String>().to_lowercase();
    WORD_SEPARATOR.replace_all(&normalized, " ").trim().to_string()
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn rule_settings(
    rule: &Value,
    category: Category,
    fallback: &Value,
    guild: &Value,
) -> Result<Value> {
    let funny = category == Category::Funny;
    let limit = if funny { 12 } else { 50 };
    let name = category.name();

    // Saved v0.9 rules used the action itself as the on/off switch. Only the
    // original voice actions may be enabled implicitly by that format.
    let implied = field(rule, "action")
        .and_then(Value::as_str)
        .is_some_and(|action| FUNNY_ACTIONS.contains(&action));
    let enabled = match field(rule, "enabled") {
        None => implied,
        Some(Value::Bool(enabled)) => *enabled,
        Some(_) => return fail(format!("Choose a valid {name} action and switch setting.")),
    };
    let raw_action = field(rule, "action").and_then(Value::as_str);
    let action = if !enabled && raw_action == Some("off") {
        field(fallback, "action").and_then(Value::as_str)
    } else {
        raw_action
    };
    let allowed: &[&str] = if funny {
        &FUNNY_ACTIONS
    } else {
        &SERIOUS_RULE_ACTIONS
    };
    let action = match action {
        Some(action) if allowed.contains(&action) => action.to_string(),
        _ => return fail(format!("Choose a valid {name} action and switch setting.")),
    };

    let phrases = match field(rule, "phrases").and_then(Value::as_array) {
        Some(phrases) if phrases.len() <= limit && !(enabled && phrases.is_empty()) => phrases,
        _ => {
            return fail(format!(
                "Enter 1–{limit} phrases for the enabled {name} rule."
            ))
        }
    };
    let mut checked_phrases = Vec::with_capacity(phrases.len());
    for phrase in phrases {
        let Some(phrase) = phrase.as_str() else {
            return fail("Use 2–64 characters per phrase, including at least two letters or digits.");
        };
        let trimmed = phrase.trim();
        let words_phrase = words(phrase);
        if phrase.contains(',')
            || char_len(trimmed) > 64
            || LETTER_OR_DIGIT.find_iter(&words_phrase).count() < 2
        {
            return fail("Use 2–64 characters per phrase, including at least two letters or digits.");
        }
        checked_phrases.push(Value::String(trimmed.to_string()));
    }

    let mut result = Map::new();
    result.insert("enabled".to_string(), Value::Bool(enabled));
    result.insert("action".to_string(), Value::String(action.clone()));
    result.insert("phrases".to_string(), Value::Array(checked_phrases));
    result.insert(
        "channelId".to_string(),
        Value::String(destination(rule, enabled, guild)?),
    );
    if funny {
        return Ok(Value::Object(result));
    }

    let warning = merged(rule, fallback, "warning");
    let warning = match warning.and_then(Value::as_str) {
        Some(warning) if !warning.trim().is_empty() && char_len(warning.trim()) <= 300 => {
            warning.trim().to_string()
        }
        _ => {
            return fail("Enter a warning of 1–300 characters. Kiku adds the speaker mention.")
        }
    };
    let reset_after_last = match merged(rule, fallback, "resetAfterLast") {
        Some(Value::Bool(reset)) => *reset,
        _ => return fail("Choose a reset mode and configure 1–8 point thresholds."),
    };
    let steps = match merged(rule, fallback, "steps").and_then(Value::as_array) {
        Some(steps) if !steps.is_empty() && steps.len() <= 8 => steps,
        _ => return fail("Choose a reset mode and configure 1–8 point thresholds."),
    };
    let scoring = enabled && action == "points";
    let mut thresholds = std::collections::HashSet::new();
    let mut checked = Vec::with_capacity(steps.len());
    for step in steps {
        let step_enabled = match field(step, "enabled") {
            Some(Value::Bool(enabled)) => *enabled,
            _ => return fail("Choose an action and switch setting for each threshold."),
        };
        let step_action = match field(step, "action").and_then(Value::as_str) {
            Some(action) if SERIOUS_ACTIONS.contains(&action) => action.to_string(),
            _ => return fail("Choose an action and switch setting for each threshold."),
        };
        let points = integer(
            field(step, "points").unwrap_or(&Value::Null),
            1,
            1000,
            "Points",
        )?;
        if !thresholds.insert(points) {
            return fail("Use a different point total for each threshold.");
        }
        let channel_id = destination(step, scoring && step_enabled, guild)?;
        let timeout_minutes = match field(step, "timeoutMinutes") {
            None => 5,
            Some(value) => integer(value, 1, 40320, "Timeout in minutes")?,
        };
        checked.push(json!({
            "enabled": step_enabled,
            "points": points,
            "action": step_action,
            "channelId": channel_id,
            "timeoutMinutes": timeout_minutes,
        }));
    }
    checked.sort_by_key(|step| step.get("points").and_then(Value::as_i64).unwrap_or(0));
    if scoring
        && !checked
            .iter()
            .any(|step| step.get("enabled").and_then(Value::as_bool) == Some(true))
    {
        return fail("Enable at least one point threshold or turn off Serious.");
    }
    let reset_minutes = integer(
        merged(rule, fallback, "resetMinutes").unwrap_or(&Value::Null),
        0,
        525600,
        "Reset in minutes",
    )?;
    let timeout_minutes = integer(
        merged(rule, fallback, "timeoutMinutes").unwrap_or(&Value::Null),
        1,
        40320,
        "Timeout in minutes",
    )?;

    result.insert("warning".to_string(), Value::String(warning));
    result.insert("steps".to_string(), Value::Array(checked));
    result.insert("resetAfterLast".to_string(), Value::Bool(reset_after_last));
    result.insert("resetMinutes".to_string(), Value::Number(reset_minutes.into()));
    result.insert(
        "timeoutMinutes".to_string(),
        Value::Number(timeout_minutes.into()),
    );
    Ok(Value::Object(result))
}

/// Validate and normalize a Studio settings payload.
///
/// `guild` is `{"channels": [{"id": "...", "type": 2}]}`; `Value::Null` skips
/// the channel lookup, matching a missing Discord guild. Move destinations
/// must resolve to a `GuildVoice` channel (type `2`), as in the JS version.
pub fn validate(input: &Value, guild: &Value) -> Result<Value> {
    let preview_only = match field(input, "previewOnly") {
        Some(Value::Bool(preview)) => *preview,
        _ => return fail("Choose a preview mode and a supported cooldown."),
    };
    let cooldown = match field(input, "cooldownSeconds").and_then(as_integer) {
        Some(cooldown) if COOLDOWNS.contains(&cooldown) => cooldown,
        _ => return fail("Choose a preview mode and a supported cooldown."),
    };
    let funny_min_bond = match field(input, "funnyMinBond") {
        None => "friend",
        Some(Value::String(level)) if FRIENDSHIP_LEVELS.contains(&level.as_str()) => level.as_str(),
        _ => return fail("Choose a minimum friendship level for Funny."),
    };
    let base = defaults();
    let funny = rule_settings(
        field(input, "funny").unwrap_or(&Value::Null),
        Category::Funny,
        base.get("funny").unwrap_or(&Value::Null),
        guild,
    )?;
    let serious = rule_settings(
        field(input, "serious").unwrap_or(&Value::Null),
        Category::Serious,
        base.get("serious").unwrap_or(&Value::Null),
        guild,
    )?;
    Ok(json!({
        "funnyMinBond": funny_min_bond,
        "previewOnly": preview_only,
        "cooldownSeconds": cooldown,
        "funny": funny,
        "serious": serious,
    }))
}

fn enabled(value: &Value) -> bool {
    field(value, "enabled").and_then(Value::as_bool) == Some(true)
}

/// Every action a saved rule can actually trigger, deduplicated in rule order.
pub fn active_actions(settings: &Value) -> Vec<String> {
    let mut actions: Vec<String> = Vec::new();
    let push = |actions: &mut Vec<String>, action: &str| {
        if !actions.iter().any(|existing| existing == action) {
            actions.push(action.to_string());
        }
    };
    let serious = settings.get("serious").unwrap_or(&Value::Null);
    if enabled(serious) {
        if serious.get("action").and_then(Value::as_str) == Some("points") {
            if let Some(steps) = serious.get("steps").and_then(Value::as_array) {
                for step in steps {
                    if enabled(step) {
                        if let Some(action) = step.get("action").and_then(Value::as_str) {
                            push(&mut actions, action);
                        }
                    }
                }
            }
        } else if let Some(action) = serious.get("action").and_then(Value::as_str) {
            push(&mut actions, action);
        }
    }
    let funny = settings.get("funny").unwrap_or(&Value::Null);
    if enabled(funny) {
        if let Some(action) = funny.get("action").and_then(Value::as_str) {
            push(&mut actions, action);
        }
    }
    actions
}

fn phrase_tokens(phrase: &str) -> Vec<String> {
    words(phrase).split(' ').map(str::to_string).collect()
}

/// Match a transcript against both rules.
///
/// Each spoken occurrence counts once (hits are accumulated, not deduplicated
/// per phrase). At one position the longest phrase wins, so "du Idiot" takes
/// precedence over "du" or "Idiot" regardless of configuration order. Funny
/// only fires when the entire utterance equals a phrase.
pub fn match_text(settings: &Value, text: &str) -> Value {
    let serious = settings.get("serious").unwrap_or(&Value::Null);
    let funny = settings.get("funny").unwrap_or(&Value::Null);
    if !enabled(serious) && !enabled(funny) {
        return Value::Null;
    }
    let said = words(text);
    if enabled(serious) {
        let tokens: Vec<&str> = said.split(' ').collect();
        let mut phrases: Vec<Vec<String>> = serious
            .get("phrases")
            .and_then(Value::as_array)
            .map(|phrases| {
                phrases
                    .iter()
                    .filter_map(Value::as_str)
                    .map(phrase_tokens)
                    .collect()
            })
            .unwrap_or_default();
        phrases.sort_by(|a, b| b.len().cmp(&a.len()));
        let mut hits = 0_i64;
        let mut index = 0_usize;
        while index < tokens.len() {
            let found = phrases.iter().find(|phrase| {
                phrase
                    .iter()
                    .enumerate()
                    .all(|(offset, word)| tokens.get(index + offset) == Some(&word.as_str()))
            });
            if found.is_some() {
                hits += 1;
            }
            index += found.map_or(1, |phrase| phrase.len().max(1));
        }
        if hits > 0 {
            return json!({ "category": "serious", "hits": hits });
        }
    }
    if enabled(funny)
        && funny
            .get("phrases")
            .and_then(Value::as_array)
            .is_some_and(|phrases| {
                phrases
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|phrase| words(phrase) == said)
            })
    {
        return json!({ "category": "funny", "hits": 1 });
    }
    Value::Null
}

/// Advance a point ladder.
///
/// A single final can skip several levels; only the highest reached fires.
/// Gaps between thresholds just count. At the last enabled level the same step
/// may fire again until the points expire.
pub fn escalation(rule: &Value, before: i64, hits: i64) -> Value {
    let points = before.saturating_add(hits).min(1_000_000);
    let steps: Vec<&Value> = rule
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| steps.iter().filter(|step| enabled(step)).collect())
        .unwrap_or_default();
    let highest = steps.len().checked_sub(1);
    let mut chosen: Option<usize> = None;
    for (index, step) in steps.iter().enumerate().rev() {
        let threshold = step.get("points").and_then(Value::as_i64).unwrap_or(0);
        if threshold <= points && (threshold > before || Some(index) == highest) {
            chosen = Some(index);
            break;
        }
    }
    let reset = field(rule, "resetAfterLast").and_then(Value::as_bool) == Some(true) && chosen == highest;
    json!({
        "points": points,
        "step": chosen.map(|index| steps[index].clone()).unwrap_or(Value::Null),
        "reset": reset,
    })
}

/// Discord permission bits used by the report, kept local so the module has no
/// Serenity dependency. Values match `discord.js` `PermissionFlagsBits`.
pub mod permission {
    pub const KICK_MEMBERS: u64 = 1 << 1;
    pub const BAN_MEMBERS: u64 = 1 << 2;
    pub const ADMINISTRATOR: u64 = 1 << 3;
    pub const MANAGE_CHANNELS: u64 = 1 << 4;
    pub const MANAGE_GUILD: u64 = 1 << 5;
    pub const VIEW_CHANNEL: u64 = 1 << 10;
    pub const SEND_MESSAGES: u64 = 1 << 11;
    pub const MANAGE_MESSAGES: u64 = 1 << 13;
    pub const CONNECT: u64 = 1 << 20;
    pub const SPEAK: u64 = 1 << 21;
    pub const MUTE_MEMBERS: u64 = 1 << 22;
    pub const DEAFEN_MEMBERS: u64 = 1 << 23;
    pub const MOVE_MEMBERS: u64 = 1 << 24;
    pub const MANAGE_ROLES: u64 = 1 << 28;
    pub const MODERATE_MEMBERS: u64 = 1 << 40;

    pub const ACCESS: u64 = VIEW_CHANNEL | CONNECT;
    pub const PROTECTED: [u64; 11] = [
        ADMINISTRATOR,
        MANAGE_GUILD,
        MANAGE_ROLES,
        MANAGE_CHANNELS,
        MANAGE_MESSAGES,
        MODERATE_MEMBERS,
        BAN_MEMBERS,
        KICK_MEMBERS,
        MOVE_MEMBERS,
        MUTE_MEMBERS,
        DEAFEN_MEMBERS,
    ];
}

use permission::*;

const PROTECTED_MASK: u64 = ADMINISTRATOR
    | MANAGE_GUILD
    | MANAGE_ROLES
    | MANAGE_CHANNELS
    | MANAGE_MESSAGES
    | MODERATE_MEMBERS
    | BAN_MEMBERS
    | KICK_MEMBERS
    | MOVE_MEMBERS
    | MUTE_MEMBERS
    | DEAFEN_MEMBERS;

const ACTIONS: [&str; 9] = [
    "warn", "move", "disconnect", "mute", "deafen", "timeout", "kick", "ban", "points",
];
const UNKNOWN_DETAIL: &str = "Could not verify access. Refresh after Kiku reconnects.";
const ROLE_REQUIRED: &str = "Kiku’s role above the speaker";
const BOT_ONLY: &str = "Only lower roles qualify. Kiku protects owners, staff, bots and operators.";

fn channel_flag(action: &str) -> Option<u64> {
    match action {
        "warn" => Some(SEND_MESSAGES),
        "move" | "disconnect" => Some(MOVE_MEMBERS),
        "mute" => Some(MUTE_MEMBERS),
        "deafen" => Some(DEAFEN_MEMBERS),
        _ => None,
    }
}

fn guild_flag(action: &str) -> Option<u64> {
    match action {
        "timeout" => Some(MODERATE_MEMBERS),
        "kick" => Some(KICK_MEMBERS),
        "ban" => Some(BAN_MEMBERS),
        _ => None,
    }
}

fn label(flag: u64) -> &'static str {
    match flag {
        VIEW_CHANNEL => "View Channel",
        CONNECT => "Connect",
        SPEAK => "Speak",
        SEND_MESSAGES => "Send Messages",
        MOVE_MEMBERS => "Move Members",
        MUTE_MEMBERS => "Mute Members",
        DEAFEN_MEMBERS => "Deafen Members",
        MODERATE_MEMBERS => "Timeout Members",
        KICK_MEMBERS => "Kick Members",
        BAN_MEMBERS => "Ban Members",
        _ => "",
    }
}

fn required(action: &str, base: &[u64]) -> Vec<String> {
    let mut flags = base.to_vec();
    if let Some(flag) = channel_flag(action).or_else(|| guild_flag(action)) {
        flags.push(flag);
    }
    flags.iter().map(|flag| label(*flag).to_string()).collect()
}

#[derive(Debug, Clone)]
struct Verdict {
    status: &'static str,
    detail: String,
}

fn verdict(status: &'static str, detail: impl Into<String>) -> Verdict {
    Verdict {
        status,
        detail: detail.into(),
    }
}

fn bits(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(_) => {
            let value = as_integer(value?)?;
            u64::try_from(value).ok()
        }
        Value::String(text) => text.parse::<u64>().ok(),
        _ => None,
    }
}

fn role_bot_id(role: &Value) -> Option<&str> {
    role.get("botId")
        .and_then(Value::as_str)
        .or_else(|| role.get("tags")?.get("botId")?.as_str())
        .filter(|id| !id.is_empty())
}

fn role_id(role: &Value) -> &str {
    role.get("id").and_then(Value::as_str).unwrap_or("")
}

fn role_position(role: &Value) -> i64 {
    role.get("position").and_then(Value::as_i64).unwrap_or(0)
}

/// `Role#comparePositionTo`: raw position, then snowflake order as tie-break.
fn compare_positions(a: &Value, b: &Value) -> Ordering {
    role_position(a)
        .cmp(&role_position(b))
        .then_with(|| role_id(a).cmp(role_id(b)))
}

fn highest_role<'a>(
    roles: &'a [Value],
    everyone: &'a Value,
    me: &Map<String, Value>,
) -> Option<&'a Value> {
    let assigned: Vec<&str> = me
        .get("roleIds")
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut top: Option<&Value> = None;
    for role in roles {
        let is_everyone = std::ptr::eq(role, everyone);
        let in_member = is_everyone || assigned.contains(&role_id(role));
        if !in_member {
            continue;
        }
        top = Some(match top {
            None => role,
            Some(current) if compare_positions(role, current) == Ordering::Greater => role,
            Some(current) => current,
        });
    }
    top
}

/// Role hierarchy and protection checks. Returns `(blocked, verdict)`;
/// `blocked` downgrades every otherwise-ready action to the role warning.
fn role_order(roles: &[Value], everyone: &Value, me: &Map<String, Value>) -> Option<(bool, Verdict)> {
    let top = highest_role(roles, everyone, me)?;
    if compare_positions(top, everyone) != Ordering::Greater {
        return Some((
            true,
            verdict(
                "limited",
                "Move Kiku’s highest role above the roles it should moderate.",
            ),
        ));
    }
    if bits(everyone.get("permissions"))? & PROTECTED_MASK != 0 {
        return Some((
            true,
            verdict(
                "limited",
                "Everyone has moderation privileges. Kiku protects all speakers.",
            ),
        ));
    }
    for role in roles {
        if std::ptr::eq(role, top) || role_id(role) == role_id(top) {
            continue;
        }
        if role_bot_id(role).is_some() {
            continue;
        }
        if bits(role.get("permissions")).unwrap_or(0) & PROTECTED_MASK == 0
            && compare_positions(role, top) == Ordering::Greater
        {
            return Some((
                false,
                verdict(
                    "limited",
                    "Some roles outrank Kiku. Only members with lower roles can be moderated.",
                ),
            ));
        }
    }
    Some((false, verdict("ok", BOT_ONLY)))
}

fn has(permissions: u64, flag: u64) -> bool {
    permissions & ADMINISTRATOR != 0 || permissions & flag != 0
}

fn check(permissions: Option<u64>, flags: &[u64], at: &str) -> Verdict {
    let Some(permissions) = permissions else {
        return verdict("unknown", UNKNOWN_DETAIL);
    };
    let missing: Vec<&str> = flags
        .iter()
        .filter(|flag| !has(permissions, **flag))
        .map(|flag| label(*flag))
        .collect();
    if missing.is_empty() {
        verdict("ok", "")
    } else {
        verdict(
            "missing",
            format!("Missing {} {at}.", missing.join(", ")),
        )
    }
}

fn summarize(checks: &[Verdict], at: &str, ready: &str) -> Verdict {
    if checks.is_empty() {
        return verdict("limited", format!("No {at} available."));
    }
    let count = checks.iter().filter(|check| check.status == "ok").count();
    if count == checks.len() {
        return verdict("ok", ready);
    }
    if count > 0 {
        return verdict(
            "limited",
            format!("Access verified for {count} of {} {at}.", checks.len()),
        );
    }
    if checks.iter().any(|check| check.status == "unknown") {
        return verdict("unknown", UNKNOWN_DETAIL);
    }
    if let Some(limited) = checks.iter().find(|check| check.status == "limited") {
        return limited.clone();
    }
    if checks.iter().all(|check| check.detail == checks[0].detail) {
        return checks[0].clone();
    }
    verdict("missing", format!("No {at} have all the required permissions."))
}

fn describe(
    action: &str,
    value: &Verdict,
    blocked: bool,
    roles: &Verdict,
    base: &[u64],
) -> Value {
    let shown = if blocked && value.status == "ok" {
        roles
    } else {
        value
    };
    json!({
        "status": shown.status,
        "required": required(action, base),
        "detail": shown.detail,
    })
}

fn fallback_report(rooms: &[&Value]) -> Value {
    let base = [VIEW_CHANNEL, CONNECT];
    let mut actions = Map::new();
    for action in ACTIONS {
        actions.insert(
            action.to_string(),
            json!({
                "status": "unknown",
                "detail": UNKNOWN_DETAIL,
                "required": required(action, &base),
            }),
        );
    }
    let channels: Vec<Value> = rooms
        .iter()
        .map(|room| {
            let id = room.get("id").and_then(Value::as_str).unwrap_or("");
            json!({
                "id": id,
                "status": "unknown",
                "detail": UNKNOWN_DETAIL,
                "required": required("move", &base),
            })
        })
        .collect();
    json!({
        "actions": Value::Object(actions),
        "channels": channels,
        "sourceChannelId": "",
        "roles": {
            "status": "unknown",
            "detail": UNKNOWN_DETAIL,
            "required": [ROLE_REQUIRED],
        },
    })
}

fn build_report(guild_state: &Value, rooms: &[&Value]) -> Option<Value> {
    let guild = guild_state.as_object()?;
    if guild.get("available").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let guild_id = guild.get("id")?.as_str()?;
    let me = guild.get("me")?.as_object()?;
    let me_id = me.get("id")?.as_str()?;
    if me.get("guildId").and_then(Value::as_str) != Some(guild_id)
        || guild.get("clientUserId").and_then(Value::as_str) != Some(me_id)
        || me.get("partial").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let server = bits(me.get("permissions"))?;
    let roles = guild.get("roles")?.as_array()?;
    let everyone = roles.iter().find(|role| role_id(role) == guild_id)?;
    let (blocked, roles_verdict) = role_order(roles, everyone, me)?;

    let current = me
        .get("voiceChannelId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    if let Some(current) = current {
        if !rooms
            .iter()
            .any(|room| room.get("id").and_then(Value::as_str) == Some(current))
        {
            return None;
        }
    }
    let source_where = if current.is_some() {
        "in the current voice channel"
    } else {
        "in voice channels"
    };
    let base: Vec<u64> = if current.is_some() {
        vec![VIEW_CHANNEL, CONNECT]
    } else {
        vec![VIEW_CHANNEL, CONNECT, SPEAK]
    };

    struct Channel {
        id: String,
        permissions: Option<u64>,
        full: bool,
    }
    let channels: Vec<Channel> = rooms
        .iter()
        .map(|room| {
            let id = room.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let same_guild = room.get("guildId").and_then(Value::as_str) == Some(guild_id);
            Channel {
                id,
                permissions: if same_guild {
                    bits(room.get("permissions"))
                } else {
                    None
                },
                full: room.get("full").and_then(Value::as_bool) == Some(true),
            }
        })
        .collect();
    let sources: Vec<usize> = if let Some(current) = current {
        channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| channel.id == current)
            .map(|(index, _)| index)
            .collect()
    } else {
        (0..channels.len()).collect()
    };

    let mut actions = Map::new();
    let mut channel_rows: Vec<Value> = Vec::new();
    let mut destination_rows: Vec<Value> = Vec::new();
    for action in ACTIONS {
        if let Some(grant) = guild_flag(action) {
            if !has(server, grant) {
                let missing = verdict(
                    "missing",
                    format!("Missing {} on this server.", label(grant)),
                );
                actions.insert(
                    action.to_string(),
                    describe(action, &missing, blocked, &roles_verdict, &base),
                );
                continue;
            }
        }
        let mut flags = base.clone();
        if let Some(flag) = channel_flag(action) {
            flags.push(flag);
        }
        let checks: Vec<Verdict> = sources
            .iter()
            .map(|index| check(channels[*index].permissions, &flags, source_where))
            .collect();
        if action != "move" {
            let ready = match action {
                "points" => "Point counting is local. Check each enabled step separately.".to_string(),
                "warn" => "Kiku can mention the speaker. Notifications depend on their Discord settings.".to_string(),
                _ => format!("Bot permissions verified {source_where}."),
            };
            actions.insert(
                action.to_string(),
                describe(
                    action,
                    &summarize(&checks, "voice channels", &ready),
                    blocked,
                    &roles_verdict,
                    &base,
                ),
            );
            continue;
        }
        let destination_flags = [VIEW_CHANNEL, CONNECT, MOVE_MEMBERS];
        for target in &channels {
            let mut value = check(target.permissions, &destination_flags, "in the destination");
            if Some(target.id.as_str()) == current {
                value = verdict("limited", "The destination must differ from the current channel.");
            } else if value.status == "ok" {
                let others: Vec<Verdict> = sources
                    .iter()
                    .enumerate()
                    .filter(|(_, source)| channels[**source].id != target.id)
                    .map(|(position, _)| checks[position].clone())
                    .collect();
                value = summarize(
                    &others,
                    "other voice channels",
                    "Bot access verified. The speaker must also be able to join.",
                );
                if target.full && (value.status == "ok" || value.status == "limited") {
                    value = verdict("limited", "This destination is currently full.");
                }
            }
            let row = describe(action, &value, blocked, &roles_verdict, &base);
            let mut channel = Map::new();
            channel.insert("id".to_string(), Value::String(target.id.clone()));
            if let Some(fields) = row.as_object() {
                channel.extend(fields.clone());
            }
            channel_rows.push(Value::Object(channel));
            destination_rows.push(row);
        }
        let source = summarize(
            &checks,
            "voice channels",
            &format!("Bot permissions verified {source_where}."),
        );
        let destinations: Vec<Verdict> = channels
            .iter()
            .zip(destination_rows.iter())
            .filter(|(channel, _)| Some(channel.id.as_str()) != current)
            .map(|(_, row)| Verdict {
                status: status_of(row),
                detail: row.get("detail").and_then(Value::as_str).unwrap_or("").to_string(),
            })
            .collect();
        let moved = if source.status == "missing" {
            source
        } else {
            summarize(
                &destinations,
                "destinations",
                "Bot access verified. Speaker access is checked live.",
            )
        };
        actions.insert(
            "move".to_string(),
            describe("move", &moved, blocked, &roles_verdict, &base),
        );
    }

    Some(json!({
        "actions": Value::Object(actions),
        "channels": channel_rows,
        "sourceChannelId": current.unwrap_or(""),
        "roles": {
            "status": roles_verdict.status,
            "detail": roles_verdict.detail,
            "required": [ROLE_REQUIRED],
        },
    }))
}

fn status_of(row: &Value) -> &'static str {
    match row.get("status").and_then(Value::as_str) {
        Some("ok") => "ok",
        Some("missing") => "missing",
        Some("limited") => "limited",
        _ => "unknown",
    }
}

/// Advisory permission report, ported from `moderationPermissions`.
///
/// `guild_state` mirrors the cached guild:
///
/// ```text
/// {
///   "id": "...", "available": true, "clientUserId": "...",
///   "roles": [{ "id": "...", "position": 0, "permissions": "...", "botId": null }],
///   "me": {
///     "id": "...", "guildId": "...", "partial": false,
///     "permissions": "...", "roleIds": ["..."], "voiceChannelId": "..."
///   }
/// }
/// ```
///
/// `rooms` are already-resolved channel permissions:
/// `[{ "id": "...", "guildId": "...", "permissions": "...", "full": false }]`.
/// A missing `permissions` (or a foreign `guildId`) means "could not verify",
/// never "allowed". This function never caches and must not be trusted when
/// executing an action.
pub fn moderation_permissions(guild_state: &Value, rooms: &Value, unavailable: bool) -> Value {
    let rooms: Vec<&Value> = rooms.as_array().map(|rooms| rooms.iter().collect()).unwrap_or_default();
    if !unavailable {
        if let Some(report) = build_report(guild_state, &rooms) {
            return report;
        }
    }
    fallback_report(&rooms)
}

/// Pure replacement for the JS `refreshBot`.
///
/// Discord's forced member fetch happens in the live module; that module passes
/// the fetched member JSON here (or `Value::Null` when the read failed). True
/// only when the snapshot is the bot itself inside the expected guild.
pub fn permission_snapshot(fetched_member: &Value, guild_id: &str, bot_id: &str) -> bool {
    let Some(member) = fetched_member.as_object() else {
        return false;
    };
    member.get("id").and_then(Value::as_str) == Some(bot_id)
        && member.get("guildId").and_then(Value::as_str) == Some(guild_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUILD: &str = "111111111111111111";
    const BOT: &str = "333333333333333333";
    const CHANNEL: &str = "333333333333333333";
    const OTHER_ROOM: &str = "444444444444444444";
    const CHAT: &str = "666666666666666666";

    fn voice() -> u64 {
        MUTE_MEMBERS | DEAFEN_MEMBERS | SEND_MESSAGES | MOVE_MEMBERS
    }

    fn server() -> u64 {
        MODERATE_MEMBERS | KICK_MEMBERS | BAN_MEMBERS
    }

    /// The JS permission tests use View|Connect|Speak as baseline access.
    fn test_access() -> u64 {
        VIEW_CHANNEL | CONNECT | SPEAK
    }

    fn guild() -> Value {
        json!({
            "channels": [
                { "id": CHANNEL, "type": 2 },
                { "id": CHAT, "type": 0 },
            ]
        })
    }

    fn merge(target: &mut Value, updates: Value) {
        if let (Some(target), Some(updates)) = (target.as_object_mut(), updates.as_object()) {
            for (key, value) in updates {
                if value.is_object() && target.get(key).is_some_and(Value::is_object) {
                    merge(target.get_mut(key).unwrap(), value.clone());
                } else {
                    target.insert(key.clone(), value.clone());
                }
            }
        }
    }

    fn rules() -> Value {
        json!({
            "funny": {
                "enabled": true,
                "action": "move",
                "channelId": CHANNEL,
                "phrases": ["Kiku Abflug", "Kiku eject me"],
            },
            "serious": {
                "enabled": true,
                "action": "mute",
                "channelId": "",
                "phrases": ["du Idiot", "you idiot"],
                "warning": "Please keep it respectful. You have {points} warning points.",
                "timeoutMinutes": 5,
                "resetMinutes": 1440,
                "resetAfterLast": true,
                "steps": [
                    { "enabled": true, "points": 1, "action": "warn", "channelId": "", "timeoutMinutes": 5 },
                    { "enabled": true, "points": 2, "action": "timeout", "channelId": "", "timeoutMinutes": 5 },
                ],
            },
            "funnyMinBond": "friend",
            "previewOnly": false,
            "cooldownSeconds": 30,
        })
    }

    fn points_rule(overrides: Value) -> Value {
        let mut rule = defaults();
        rule["previewOnly"] = json!(false);
        rule["serious"]["enabled"] = json!(true);
        rule["serious"]["action"] = json!("points");
        rule["serious"]["phrases"] = json!(["Idiot", "Du Idiot", "Dummkopf"]);
        merge(&mut rule["serious"], overrides);
        rule
    }

    fn level(points: Value, action: &str) -> Value {
        json!({
            "enabled": true,
            "points": points,
            "action": action,
            "channelId": "",
            "timeoutMinutes": 5,
        })
    }

    fn problem(settings: &Value) -> String {
        validate(settings, &guild())
            .expect_err("settings should be rejected")
            .message()
            .to_string()
    }

    fn expect_error(patch: Value, needle: &str) {
        let message = problem(&points_rule(patch));
        assert!(message.contains(needle), "{message:?} should mention {needle:?}");
    }

    #[test]
    fn defaults_match_the_javascript_object() {
        let defaults = defaults();
        assert_eq!(
            defaults,
            json!({
                "funny": { "enabled": false, "action": "disconnect", "channelId": "", "phrases": ["Kiku eject me"] },
                "serious": {
                    "enabled": false, "action": "points", "channelId": "", "phrases": ["you idiot"],
                    "warning": "Please keep it respectful. You have {points} warning points.",
                    "timeoutMinutes": 5, "resetMinutes": 1440, "resetAfterLast": true,
                    "steps": [
                        { "enabled": true, "points": 1, "action": "warn", "channelId": "", "timeoutMinutes": 5 },
                        { "enabled": true, "points": 2, "action": "timeout", "channelId": "", "timeoutMinutes": 5 },
                    ],
                },
                "funnyMinBond": "friend", "previewOnly": true, "cooldownSeconds": 60,
            })
        );
    }

    #[test]
    fn validate_round_trips_a_full_payload() {
        assert_eq!(validate(&rules(), &guild()).unwrap(), rules());
    }

    #[test]
    fn validate_normalizes_switched_off_and_implicit_rules() {
        let old = json!({
            "funny": { "action": "off", "phrases": [] },
            "serious": { "action": "off", "phrases": [] },
            "funnyMinBond": "friend",
            "previewOnly": false,
            "cooldownSeconds": 30,
        });
        let saved = validate(&old, &guild()).expect("old rules stay loadable");
        assert_eq!(saved["funny"]["enabled"], json!(false));
        assert_eq!(saved["funny"]["action"], json!("disconnect"));
        assert_eq!(saved["serious"]["enabled"], json!(false));
        assert_eq!(saved["serious"]["action"], json!("points"));
        assert_eq!(saved["serious"]["steps"], defaults()["serious"]["steps"]);

        let mut legacy = rules();
        legacy["funny"].as_object_mut().unwrap().remove("enabled");
        legacy["serious"] = json!({
            "action": "mute",
            "channelId": "",
            "phrases": ["du Idiot", "you idiot"],
        });
        legacy.as_object_mut().unwrap().remove("funnyMinBond");
        assert_eq!(validate(&legacy, &guild()).unwrap(), rules());
    }

    #[test]
    fn validate_sorts_thresholds_and_keeps_zero_cooldown() {
        let settings = points_rule(json!({
            "resetMinutes": 2,
            "resetAfterLast": false,
            "steps": [
                level(json!(4), "disconnect"),
                { "enabled": false, "points": 3, "action": "deafen", "channelId": "", "timeoutMinutes": 5 },
                level(json!(1), "warn"),
                { "enabled": true, "points": 2, "action": "move", "channelId": CHANNEL, "timeoutMinutes": 5 },
            ],
        }));
        let mut settings = settings;
        settings["cooldownSeconds"] = json!(0);
        let saved = validate(&settings, &guild()).unwrap();
        assert_eq!(saved["cooldownSeconds"], json!(0));
        assert_eq!(
            saved["serious"]["steps"].as_array().unwrap().iter().map(|step| step["points"].clone()).collect::<Vec<_>>(),
            vec![json!(1), json!(2), json!(3), json!(4)]
        );
        assert_eq!(saved["serious"]["steps"][2]["enabled"], json!(false));
        assert_eq!(saved["serious"]["steps"][1]["action"], json!("move"));
    }

    #[test]
    fn validate_rejects_malformed_serious_rules() {
        let cases: Vec<(Value, &str)> = vec![
            (json!({ "enabled": "yes" }), "Choose a valid serious action and switch setting."),
            (json!({ "action": "off" }), "Choose a valid serious action and switch setting."),
            (json!({ "action": "count" }), "Choose a valid serious action and switch setting."),
            (json!({ "action": "unknown" }), "Choose a valid serious action and switch setting."),
            (json!({ "warning": " " }), "Enter a warning of 1–300 characters."),
            (json!({ "warning": "x".repeat(301) }), "Enter a warning of 1–300 characters."),
            (json!({ "timeoutMinutes": 0 }), "Timeout in minutes must be a whole number from 1 to 40320."),
            (json!({ "timeoutMinutes": 40321 }), "Timeout in minutes must be a whole number from 1 to 40320."),
            (json!({ "resetAfterLast": 1 }), "Choose a reset mode and configure 1–8 point thresholds."),
            (json!({ "resetMinutes": -1 }), "Reset in minutes must be a whole number from 0 to 525600."),
            (json!({ "resetMinutes": 525601 }), "Reset in minutes must be a whole number from 0 to 525600."),
            (json!({ "steps": [] }), "Choose a reset mode and configure 1–8 point thresholds."),
            (json!({ "steps": null }), "Choose a reset mode and configure 1–8 point thresholds."),
            (json!({ "steps": [null] }), "Choose an action and switch setting for each threshold."),
            (
                json!({ "steps": (1..=9).map(|points| level(json!(points), "mute")).collect::<Vec<_>>() }),
                "Choose a reset mode and configure 1–8 point thresholds.",
            ),
            (
                json!({ "steps": [level(json!(1), "warn"), level(json!(1), "mute")] }),
                "Use a different point total for each threshold.",
            ),
            (
                json!({ "steps": [{ "enabled": false, "points": 1, "action": "warn", "channelId": "", "timeoutMinutes": 5 }] }),
                "Enable at least one point threshold or turn off Serious.",
            ),
            (json!({ "steps": [level(json!(0), "mute")] }), "Points must be a whole number from 1 to 1000."),
            (json!({ "steps": [level(json!(1.5), "mute")] }), "Points must be a whole number from 1 to 1000."),
            (json!({ "steps": [level(json!(1001), "mute")] }), "Points must be a whole number from 1 to 1000."),
            (json!({ "steps": [level(json!(1), "points")] }), "Choose an action and switch setting for each threshold."),
            (
                json!({ "steps": [{ "enabled": true, "points": 1, "action": "timeout", "channelId": "", "timeoutMinutes": "10" }] }),
                "Timeout in minutes must be a whole number from 1 to 40320.",
            ),
            (
                json!({ "steps": [{ "enabled": true, "points": 1, "action": "timeout", "channelId": "", "timeoutMinutes": null }] }),
                "Timeout in minutes must be a whole number from 1 to 40320.",
            ),
            (
                json!({ "steps": [level(json!(1), "move")] }),
                DESTINATION_ERROR,
            ),
        ];
        for (patch, needle) in cases {
            expect_error(patch, needle);
        }
        let mut moved = points_rule(json!({ "steps": [level(json!(1), "move")] }));
        moved["serious"]["steps"][0]["channelId"] = json!(OTHER_ROOM);
        assert_eq!(problem(&moved), DESTINATION_ERROR);
        expect_error(json!({ "phrases": vec!["example"; 51] }), "Enter 1–50 phrases for the enabled serious rule.");
    }
    #[test]
    fn validate_rejects_malformed_funny_and_top_level_settings() {
        let top_level = [
            (json!({ "previewOnly": 0 }), "Choose a preview mode and a supported cooldown."),
            (json!({ "cooldownSeconds": -1 }), "Choose a preview mode and a supported cooldown."),
            (json!({ "cooldownSeconds": "60" }), "Choose a preview mode and a supported cooldown."),
            (json!({ "funnyMinBond": "stranger" }), "Choose a minimum friendship level for Funny."),
            (json!({ "funnyMinBond": ["friend"] }), "Choose a minimum friendship level for Funny."),
            (json!({ "funnyMinBond": "toString" }), "Choose a minimum friendship level for Funny."),
            (json!({ "serious": null }), "Choose a valid serious action and switch setting."),
        ];
        for (patch, needle) in top_level {
            let mut settings = rules();
            merge(&mut settings, patch);
            let message = problem(&settings);
            assert!(message.contains(needle), "{message:?} should mention {needle:?}");
        }

        let funny_fields = [
            json!({ "action": "kick" }),
            json!({ "channelId": "" }),
            json!({ "channelId": OTHER_ROOM }),
            json!({ "channelId": CHAT }),
            json!({ "phrases": ["x"] }),
            json!({ "phrases": [",,"] }),
            json!({ "phrases": ["!!!"] }),
            json!({ "phrases": ["a".repeat(65)] }),
            json!({ "phrases": [null] }),
            json!({ "phrases": [] }),
            json!({ "phrases": vec!["test"; 13] }),
        ];
        for patch in funny_fields {
            let mut settings = rules();
            merge(&mut settings["funny"], patch);
            assert!(!problem(&settings).is_empty());
        }
        let mut settings = rules();
        merge(&mut settings["funny"], json!({ "phrases": ["x"] }));
        assert_eq!(
            problem(&settings),
            "Use 2–64 characters per phrase, including at least two letters or digits."
        );
    }

    #[test]
    fn validate_trims_phrases_and_checks_move_destinations() {
        let mut settings = rules();
        settings["funny"]["phrases"] = json!(["  Kiku Abflug  ", "you idiot"]);
        let saved = validate(&settings, &guild()).unwrap();
        assert_eq!(saved["funny"]["phrases"], json!(["Kiku Abflug", "you idiot"]));

        let mut moving = rules();
        moving["serious"]["action"] = json!("move");
        moving["serious"]["channelId"] = json!(CHANNEL);
        assert_eq!(validate(&moving, &guild()).unwrap()["serious"]["channelId"], json!(CHANNEL));
        // Without guild data the channel existence check is skipped.
        assert!(validate(&moving, &Value::Null).is_ok());
        moving["serious"]["channelId"] = json!(OTHER_ROOM);
        assert_eq!(problem(&moving), DESTINATION_ERROR);
    }

    fn match_settings() -> Value {
        let mut settings = rules();
        settings["funny"]["phrases"] = json!([
            "Kiku Abflug",
            "Kiku eject me",
            "you idiot",
            "Kiku tschüss",
        ]);
        settings
    }

    #[test]
    fn match_serious_uses_whole_words_and_counts_occurrences() {
        let mut settings = points_rule(json!({
            "phrases": ["Idiot", "du", "DU IDIOT", "Du Idiot", "Dummkopf"],
        }));
        settings["serious"]["action"] = json!("mute");
        let settings = validate(&settings, &guild()).unwrap();
        assert_eq!(match_text(&settings, "Idioten"), Value::Null);
        assert_eq!(
            match_text(&settings, "Du, IDIOT! Idiot. Dummkopf."),
            json!({ "category": "serious", "hits": 3 })
        );
        assert_eq!(match_text(&settings, "Idiot"), json!({ "category": "serious", "hits": 1 }));
        // "du Idiot" wins the overlap even though the single words are listed.
        assert_eq!(
            match_text(&settings, "du Idiot"),
            json!({ "category": "serious", "hits": 1 })
        );
    }

    #[test]
    fn match_funny_needs_the_entire_utterance() {
        let settings = match_settings();
        for text in [
            "er sagte Kiku Abflug",
            "Kiku Abflug Alex",
            "du Idiotisch",
            "you idiots",
            "Kiku, disconnect Alex",
            "Kiku, move <@123> to some channel",
        ] {
            assert_eq!(match_text(&settings, text), Value::Null, "{text}");
        }
        assert_eq!(
            match_text(&settings, "KIKU, tschu\u{308}ss!"),
            json!({ "category": "funny", "hits": 1 })
        );
        // Serious is evaluated first and wins the overlap.
        assert_eq!(
            match_text(&settings, "You idiot."),
            json!({ "category": "serious", "hits": 1 })
        );
        assert_eq!(
            match_text(&settings, "HeY, DU – Idiot!"),
            json!({ "category": "serious", "hits": 1 })
        );

        let mut only_funny = settings.clone();
        only_funny["serious"]["enabled"] = json!(false);
        assert_eq!(
            match_text(&only_funny, "You idiot."),
            json!({ "category": "funny", "hits": 1 })
        );

        let mut disabled = settings;
        disabled["serious"]["enabled"] = json!(false);
        disabled["funny"]["enabled"] = json!(false);
        assert_eq!(match_text(&disabled, "you idiot"), Value::Null);
    }
    #[test]
    fn escalation_skips_levels_and_repeats_at_the_highest() {
        let rule = validate(
            &points_rule(json!({
                "resetAfterLast": false,
                "steps": [
                    { "enabled": true, "points": 4, "action": "mute", "channelId": "", "timeoutMinutes": 5 },
                    { "enabled": false, "points": 3, "action": "deafen", "channelId": "", "timeoutMinutes": 5 },
                    { "enabled": true, "points": 1, "action": "warn", "channelId": "", "timeoutMinutes": 5 },
                    { "enabled": true, "points": 2, "action": "timeout", "channelId": "", "timeoutMinutes": 17 },
                ],
            })),
            &guild(),
        )
        .unwrap()["serious"]
            .clone();

        let first = escalation(&rule, 0, 3);
        assert_eq!(first["points"], json!(3));
        assert_eq!(first["step"]["points"], json!(2));
        assert_eq!(first["step"]["action"], json!("timeout"));
        assert_eq!(first["step"]["timeoutMinutes"], json!(17));
        assert_eq!(first["reset"], json!(false));

        let reached = escalation(&rule, 3, 1);
        assert_eq!(reached["points"], json!(4));
        assert_eq!(reached["step"]["action"], json!("mute"));
        assert_eq!(reached["reset"], json!(false));

        let repeated = escalation(&rule, 4, 1);
        assert_eq!(repeated["points"], json!(5));
        assert_eq!(repeated["step"]["action"], json!("mute"));
    }

    #[test]
    fn escalation_counts_gaps_and_resets_at_the_last_level() {
        let gaps = validate(
            &points_rule(json!({
                "resetMinutes": 2,
                "resetAfterLast": false,
                "steps": [
                    { "enabled": false, "points": 1, "action": "warn", "channelId": "", "timeoutMinutes": 5 },
                    { "enabled": true, "points": 2, "action": "move", "channelId": CHANNEL, "timeoutMinutes": 5 },
                    { "enabled": true, "points": 4, "action": "disconnect", "channelId": "", "timeoutMinutes": 5 },
                ],
            })),
            &guild(),
        )
        .unwrap()["serious"]
            .clone();
        let at = |before| escalation(&gaps, before, 1);
        assert_eq!(at(0)["points"], json!(1));
        assert_eq!(at(0)["step"], Value::Null);
        assert_eq!(at(1)["step"]["action"], json!("move"));
        assert_eq!(at(2)["points"], json!(3));
        assert_eq!(at(2)["step"], Value::Null);
        assert_eq!(at(3)["step"]["action"], json!("disconnect"));
        assert_eq!(at(4)["points"], json!(5));
        assert_eq!(at(4)["step"]["action"], json!("disconnect"));

        let ladder = validate(&points_rule(json!({})), &guild()).unwrap()["serious"].clone();
        assert_eq!(escalation(&ladder, 0, 1)["reset"], json!(false));
        assert_eq!(escalation(&ladder, 1, 1)["reset"], json!(true));
        assert_eq!(escalation(&ladder, 5, 1)["points"], json!(6));
        assert_eq!(escalation(&ladder, 5, 1)["reset"], json!(true));
        assert_eq!(escalation(&ladder, 999_999, 5)["points"], json!(1_000_000));
        // The JS version compares two `undefined` values as equal.
        assert_eq!(escalation(&json!({ "steps": [], "resetAfterLast": true }), 0, 1)["reset"], json!(true));
    }

    #[test]
    fn active_actions_lists_enabled_serious_steps_then_funny() {
        assert!(active_actions(&defaults()).is_empty());

        let ladder = validate(&points_rule(json!({})), &guild()).unwrap();
        assert_eq!(active_actions(&ladder), vec!["warn", "timeout"]);

        let plain = rules();
        assert_eq!(active_actions(&plain), vec!["mute", "move"]);

        let dedupe = validate(
            &points_rule(json!({
                "steps": [
                    { "enabled": true, "points": 1, "action": "warn", "channelId": "", "timeoutMinutes": 5 },
                    { "enabled": true, "points": 2, "action": "mute", "channelId": "", "timeoutMinutes": 5 },
                ],
            })),
            &guild(),
        )
        .unwrap();
        assert_eq!(active_actions(&dedupe), vec!["warn", "mute"]);

        let mut off = rules();
        off["serious"]["enabled"] = json!(false);
        off["funny"]["enabled"] = json!(false);
        assert!(active_actions(&off).is_empty());
    }
    #[derive(Clone)]
    struct GuildState {
        connected: bool,
        available: bool,
        flags: u64,
        everyone: u64,
        source: Option<u64>,
        target: Option<u64>,
        other_position: i64,
        full: bool,
        has_me: bool,
        has_bot_role: bool,
    }

    impl Default for GuildState {
        fn default() -> Self {
            let flags = voice() | server();
            Self {
                connected: true,
                available: true,
                flags,
                everyone: test_access(),
                source: Some(test_access() | flags),
                target: Some(test_access() | flags),
                other_position: 1,
                full: false,
                has_me: true,
                has_bot_role: true,
            }
        }
    }

    impl GuildState {
        fn state(&self) -> Value {
            let mut roles = vec![
                json!({ "id": GUILD, "position": 0, "permissions": self.everyone.to_string() }),
                json!({ "id": "12", "name": "Private role name", "position": self.other_position, "permissions": "0" }),
            ];
            if self.has_bot_role {
                roles.insert(
                    1,
                    json!({ "id": "11", "name": "Kiku", "position": 2, "permissions": self.flags.to_string() }),
                );
            }
            let me = if self.has_me {
                json!({
                    "id": BOT,
                    "guildId": GUILD,
                    "partial": false,
                    "permissions": (self.everyone | self.flags).to_string(),
                    "roleIds": ["11"],
                    "voiceChannelId": if self.connected { json!("30") } else { Value::Null },
                })
            } else {
                Value::Null
            };
            json!({
                "id": GUILD,
                "available": self.available,
                "clientUserId": BOT,
                "roles": roles,
                "me": me,
            })
        }

        fn rooms(&self) -> Value {
            json!([
                { "id": "30", "guildId": GUILD, "permissions": self.source.map(|bits| bits.to_string()), "full": false },
                { "id": "31", "guildId": GUILD, "permissions": self.target.map(|bits| bits.to_string()), "full": self.full },
            ])
        }

        fn report(&self) -> Value {
            moderation_permissions(&self.state(), &self.rooms(), false)
        }
    }

    fn statuses(report: &Value) -> Vec<(String, String)> {
        report["channels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["id"].as_str().unwrap().to_string(),
                    row["status"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn permissions_report_ready_actions_without_leaking_ids() {
        let guild = GuildState::default();
        let report = guild.report();
        assert_eq!(report["sourceChannelId"], json!("30"));
        assert_eq!(report["roles"]["status"], json!("ok"));
        assert_eq!(report["roles"]["required"], json!(["Kiku’s role above the speaker"]));

        let mut keys: Vec<&str> = report["actions"].as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(
            keys,
            ["ban", "deafen", "disconnect", "kick", "move", "mute", "points", "timeout", "warn"]
        );
        for action in ACTIONS {
            let row = &report["actions"][action];
            assert_eq!(row["status"], json!("ok"), "{action}");
            let required: Vec<&str> = row["required"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            assert!(required.contains(&"View Channel"), "{action}");
            assert!(required.contains(&"Connect"), "{action}");
        }
        assert_eq!(
            report["actions"]["warn"]["required"],
            json!(["View Channel", "Connect", "Send Messages"])
        );
        assert!(report["actions"]["warn"]["detail"].as_str().unwrap().contains("Notifications depend"));
        assert!(report["actions"]["points"]["detail"].as_str().unwrap().contains("each enabled step"));
        assert_eq!(
            statuses(&report),
            vec![
                ("30".to_string(), "limited".to_string()),
                ("31".to_string(), "ok".to_string()),
            ]
        );
        let text = report.to_string();
        assert!(!text.contains(BOT));
        assert!(!text.contains("Private role name"));
    }

    #[test]
    fn permissions_keep_source_guild_and_destination_checks_separate() {
        let mut guild = GuildState::default();
        guild.flags = voice();
        guild.source = Some(
            (test_access() | voice()) & !(MUTE_MEMBERS | SEND_MESSAGES) | server(),
        );
        guild.target = Some((test_access() | voice() | server()) & !CONNECT);
        let report = guild.report();
        for (action, permission) in [
            ("mute", "Mute Members"),
            ("warn", "Send Messages"),
            ("timeout", "Timeout Members"),
            ("kick", "Kick Members"),
            ("ban", "Ban Members"),
            ("move", "Connect"),
        ] {
            let row = &report["actions"][action];
            assert_eq!(row["status"], json!("missing"), "{action}");
            assert!(row["detail"].as_str().unwrap().contains(permission), "{action}");
        }
        assert_eq!(report["channels"][1]["status"], json!("missing"));
        assert_eq!(report["actions"]["disconnect"]["status"], json!("ok"));
        assert_eq!(report["actions"]["deafen"]["status"], json!("ok"));

        let mut denied = GuildState::default();
        denied.source = Some(
            (test_access() | voice() | server()) & !(DEAFEN_MEMBERS | MOVE_MEMBERS),
        );
        let report = denied.report();
        for action in ["move", "disconnect", "deafen"] {
            assert_eq!(report["actions"][action]["status"], json!("missing"), "{action}");
        }
        assert!(report["channels"][1]["detail"]
            .as_str()
            .unwrap()
            .contains("current voice channel"));
    }

    #[test]
    fn permissions_without_a_voice_channel_need_speak_only_to_start() {
        let mut guild = GuildState::default();
        guild.connected = false;
        guild.target = Some((test_access() | voice() | server()) & !(SPEAK | SEND_MESSAGES));
        let report = guild.report();
        assert_eq!(report["sourceChannelId"], json!(""));
        assert_eq!(report["actions"]["warn"]["status"], json!("limited"));
        assert!(report["actions"]["warn"]["detail"].as_str().unwrap().contains("1 of 2"));
        assert_eq!(
            statuses(&report),
            vec![
                ("30".to_string(), "missing".to_string()),
                ("31".to_string(), "ok".to_string()),
            ]
        );

        let only_source = json!([
            { "id": "30", "guildId": GUILD, "permissions": guild.source.unwrap().to_string(), "full": false },
        ]);
        assert_eq!(
            moderation_permissions(&guild.state(), &only_source, false)["actions"]["warn"]["status"],
            json!("ok")
        );
        assert_eq!(
            moderation_permissions(&guild.state(), &json!([]), false)["actions"]["warn"]["status"],
            json!("limited")
        );
    }

    #[test]
    fn permissions_flag_full_destinations_and_role_order_independently() {
        let mut guild = GuildState::default();
        guild.other_position = 5;
        guild.full = true;
        let report = guild.report();
        assert_eq!(report["roles"]["status"], json!("limited"));
        assert_eq!(report["actions"]["move"]["status"], json!("limited"));
        assert!(report["channels"][1]["detail"].as_str().unwrap().contains("full"));

        guild.target = None;
        let report = guild.report();
        assert_eq!(report["actions"]["move"]["status"], json!("unknown"));
        assert_eq!(report["actions"]["disconnect"]["status"], json!("ok"));
        assert!(!report.to_string().contains("Private role name"));

        guild.has_me = false;
        let report = guild.report();
        for action in ACTIONS {
            assert_eq!(report["actions"][action]["status"], json!("unknown"), "{action}");
        }
        for row in report["channels"].as_array().unwrap() {
            assert_eq!(row["status"], json!("unknown"));
        }
        assert_eq!(report["roles"]["status"], json!("unknown"));
    }

    #[test]
    fn permissions_administrator_bypasses_channels_but_not_role_order() {
        let mut guild = GuildState::default();
        guild.flags = ADMINISTRATOR;
        guild.source = Some(ADMINISTRATOR);
        guild.target = Some(ADMINISTRATOR);
        let report = guild.report();
        for action in ACTIONS {
            assert_eq!(report["actions"][action]["status"], json!("ok"), "{action}");
        }

        guild.has_bot_role = false;
        let report = guild.report();
        assert_eq!(report["roles"]["status"], json!("limited"));
        assert_ne!(report["actions"]["points"]["status"], json!("ok"));
    }

    #[test]
    fn permissions_report_unknown_when_access_cannot_be_verified() {
        let guild = GuildState::default();
        let report = moderation_permissions(&guild.state(), &guild.rooms(), true);
        assert_eq!(report["sourceChannelId"], json!(""));
        for action in ACTIONS {
            assert_eq!(report["actions"][action]["status"], json!("unknown"), "{action}");
        }
        assert_eq!(
            report["actions"]["move"]["required"],
            json!(["View Channel", "Connect", "Move Members"])
        );
        assert_eq!(report["channels"][0]["status"], json!("unknown"));
        assert_eq!(report["roles"]["status"], json!("unknown"));

        let mut unavailable = guild.clone();
        unavailable.available = false;
        assert_eq!(
            moderation_permissions(&unavailable.state(), &unavailable.rooms(), false)["roles"]["status"],
            json!("unknown")
        );

        let mut stale = guild.state();
        stale["me"]["voiceChannelId"] = json!("99");
        assert_eq!(
            moderation_permissions(&stale, &guild.rooms(), false)["actions"]["warn"]["status"],
            json!("unknown")
        );

        let foreign = json!([
            { "id": "30", "guildId": "222222222222222222", "permissions": test_access().to_string(), "full": false },
        ]);
        assert_eq!(
            moderation_permissions(&guild.state(), &foreign, false)["actions"]["warn"]["status"],
            json!("unknown")
        );
    }

    #[test]
    fn permission_snapshot_validates_the_fetched_member() {
        assert!(permission_snapshot(&json!({ "id": BOT, "guildId": GUILD }), GUILD, BOT));
        assert!(!permission_snapshot(&Value::Null, GUILD, BOT));
        assert!(!permission_snapshot(&json!({ "id": BOT, "guildId": "222222222222222222" }), GUILD, BOT));
        assert!(!permission_snapshot(&json!({ "id": "999999999999999999", "guildId": GUILD }), GUILD, BOT));
    }

    #[test]
    fn permissions_treat_everyone_rights_as_blocked_and_staff_roles_as_safe() {
        let mut guild = GuildState::default();
        guild.everyone = test_access() | MUTE_MEMBERS;
        let report = guild.report();
        assert_eq!(report["roles"]["status"], json!("limited"));
        assert_eq!(
            report["roles"]["detail"],
            json!("Everyone has moderation privileges. Kiku protects all speakers.")
        );
        for action in ACTIONS {
            assert_eq!(report["actions"][action]["status"], json!("limited"), "{action}");
            assert_eq!(
                report["actions"][action]["detail"],
                json!("Everyone has moderation privileges. Kiku protects all speakers."),
                "{action}"
            );
        }

        // A higher role with staff permissions or a bot tag never outranks Kiku.
        for (field, value) in [
            ("permissions", json!(MUTE_MEMBERS.to_string())),
            ("botId", json!("999999999999999999")),
        ] {
            let mut state = GuildState::default().state();
            state["roles"][2]["position"] = json!(5);
            state["roles"][2][field] = value;
            let report = moderation_permissions(&state, &GuildState::default().rooms(), false);
            assert_eq!(report["roles"]["status"], json!("ok"), "{field}");
            assert_eq!(report["roles"]["detail"], json!(BOT_ONLY));
        }
    }
}