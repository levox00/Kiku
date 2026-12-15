//! Voice moderation planning and timed recovery, ported from
//! `src/voice-actions.js` and `src/voice-recovery.js`.
//!
//! The module owns validation and state transitions only. A live host converts
//! [`VoiceWrite`] into a Serenity call and feeds the resulting guild snapshot
//! back in as [`serde_json::Value`]. Tests therefore never touch a gateway.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Value};
use serenity::all::Permissions;
use sha2::{Digest, Sha256};

pub const VOICE_ACTIONS: [&str; 4] = ["move", "disconnect", "mute", "deafen"];
pub const SERIOUS_ONLY: [&str; 5] = ["count", "warn", "timeout", "kick", "ban"];
pub const ACCESS_NAMES: [&str; 2] = ["view_channel", "connect"];
pub const PROTECTED_NAMES: [&str; 11] = [
    "administrator",
    "manage_guild",
    "manage_roles",
    "manage_channels",
    "manage_messages",
    "moderate_members",
    "ban_members",
    "kick_members",
    "move_members",
    "mute_members",
    "deafen_members",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceError(String);

impl VoiceError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VoiceError {}

/// Permission names and their exact Serenity / Discord bit values.
pub fn permission_bits(name: &str) -> Option<u64> {
    let bits = match name {
        "create_instant_invite" => Permissions::CREATE_INSTANT_INVITE,
        "kick_members" => Permissions::KICK_MEMBERS,
        "ban_members" => Permissions::BAN_MEMBERS,
        "administrator" => Permissions::ADMINISTRATOR,
        "manage_channels" => Permissions::MANAGE_CHANNELS,
        "manage_guild" => Permissions::MANAGE_GUILD,
        "add_reactions" => Permissions::ADD_REACTIONS,
        "view_audit_log" => Permissions::VIEW_AUDIT_LOG,
        "priority_speaker" => Permissions::PRIORITY_SPEAKER,
        "stream" => Permissions::STREAM,
        "view_channel" => Permissions::VIEW_CHANNEL,
        "send_messages" => Permissions::SEND_MESSAGES,
        "send_tts_messages" => Permissions::SEND_TTS_MESSAGES,
        "manage_messages" => Permissions::MANAGE_MESSAGES,
        "embed_links" => Permissions::EMBED_LINKS,
        "attach_files" => Permissions::ATTACH_FILES,
        "read_message_history" => Permissions::READ_MESSAGE_HISTORY,
        "mention_everyone" => Permissions::MENTION_EVERYONE,
        "use_external_emojis" => Permissions::USE_EXTERNAL_EMOJIS,
        "view_guild_insights" => Permissions::VIEW_GUILD_INSIGHTS,
        "connect" => Permissions::CONNECT,
        "speak" => Permissions::SPEAK,
        "mute_members" => Permissions::MUTE_MEMBERS,
        "deafen_members" => Permissions::DEAFEN_MEMBERS,
        "move_members" => Permissions::MOVE_MEMBERS,
        "use_voice_activation" => Permissions::USE_VAD,
        "change_nickname" => Permissions::CHANGE_NICKNAME,
        "manage_nicknames" => Permissions::MANAGE_NICKNAMES,
        "manage_roles" => Permissions::MANAGE_ROLES,
        "manage_webhooks" => Permissions::MANAGE_WEBHOOKS,
        "manage_expressions" => Permissions::MANAGE_GUILD_EXPRESSIONS,
        "use_application_commands" => Permissions::USE_APPLICATION_COMMANDS,
        "request_to_speak" => Permissions::REQUEST_TO_SPEAK,
        "manage_events" => Permissions::MANAGE_EVENTS,
        "manage_threads" => Permissions::MANAGE_THREADS,
        "create_public_threads" => Permissions::CREATE_PUBLIC_THREADS,
        "create_private_threads" => Permissions::CREATE_PRIVATE_THREADS,
        "send_messages_in_threads" => Permissions::SEND_MESSAGES_IN_THREADS,
        "use_embedded_activities" => Permissions::USE_EMBEDDED_ACTIVITIES,
        "moderate_members" => Permissions::MODERATE_MEMBERS,
        "view_creator_monetization_analytics" => Permissions::VIEW_CREATOR_MONETIZATION_ANALYTICS,
        "use_soundboard" => Permissions::USE_SOUNDBOARD,
        "create_guild_expressions" => Permissions::CREATE_GUILD_EXPRESSIONS,
        "create_events" => Permissions::CREATE_EVENTS,
        "use_external_sounds" => Permissions::USE_EXTERNAL_SOUNDS,
        "send_voice_messages" => Permissions::SEND_VOICE_MESSAGES,
        _ => return None,
    };
    Some(bits.bits())
}

/// The four voice-audit actions as a JSON map, matching `voicePermissions`.
pub fn voice_permissions() -> Value {
    let mut out = serde_json::Map::new();
    for action in VOICE_ACTIONS {
        let name = match action {
            "move" | "disconnect" => "move_members",
            "mute" => "mute_members",
            "deafen" => "deafen_members",
            _ => continue,
        };
        out.insert(action.to_string(), json!(permission_bits(name)));
    }
    Value::Object(out)
}

/// Protected moderation/admin bits from `protectedPermissions`.
pub fn protected_permissions() -> Value {
    Value::Array(
        PROTECTED_NAMES
            .iter()
            .filter_map(|name| permission_bits(name))
            .map(|bits| json!(bits))
            .collect(),
    )
}

/// Access bits from `access`: View Channel and Connect.
pub fn access_permissions() -> Value {
    Value::Array(
        ACCESS_NAMES
            .iter()
            .filter_map(|name| permission_bits(name))
            .map(|bits| json!(bits))
            .collect(),
    )
}

fn as_bits(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.parse::<u64>().ok(),
        _ => None,
    }
}

fn bits_of(value: &Value, key: &str) -> Permissions {
    Permissions::from_bits_truncate(as_bits(value.get(key)).unwrap_or(0))
}

fn id_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn bool_of(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

fn labels(permissions: Permissions, names: &[&str]) -> Vec<&'static str> {
    names
        .iter()
        .filter_map(|name| {
            let bits = permission_bits(name)?;
            (permissions.bits() & bits != 0).then_some(match *name {
                "view_channel" => "View Channel",
                "connect" => "Connect",
                "send_messages" => "Send Messages",
                "move_members" => "Move Members",
                "mute_members" => "Mute Members",
                "deafen_members" => "Deafen Members",
                "moderate_members" => "Timeout Members",
                "kick_members" => "Kick Members",
                "ban_members" => "Ban Members",
                _ => "Permission",
            })
        })
        .collect()
}

fn has(permissions: Permissions, required: &[&str]) -> bool {
    permissions.contains(Permissions::ADMINISTRATOR)
        || required.iter().all(|name| {
            permission_bits(name).is_some_and(|bits| permissions.bits() & bits != 0)
        })
}

/// The action-specific permission name (`warn` uses Send Messages).
pub fn required_permission(action: &str) -> Option<&'static str> {
    match action {
        "move" | "disconnect" => Some("move_members"),
        "mute" => Some("mute_members"),
        "deafen" => Some("deafen_members"),
        "warn" => Some("send_messages"),
        "timeout" => Some("moderate_members"),
        "kick" => Some("kick_members"),
        "ban" => Some("ban_members"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceActionStatus {
    Applied,
    InvalidRule,
    Inactive,
    Protected,
    MissingPermission,
    InvalidDestination,
    AlreadySet,
    DiscordError,
    Unavailable,
}

impl VoiceActionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::InvalidRule => "invalid-rule",
            Self::Inactive => "inactive",
            Self::Protected => "protected",
            Self::MissingPermission => "missing-permission",
            Self::InvalidDestination => "invalid-destination",
            Self::AlreadySet => "already-set",
            Self::DiscordError => "discord-error",
            Self::Unavailable => "unavailable",
        }
    }
}

impl fmt::Display for VoiceActionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct VoiceActionRequest {
    pub action: String,
    pub category: String,
    pub user_id: String,
    /// Move destination. Ignored by every other action.
    pub channel_id: String,
    pub warning: String,
    pub points: Option<i64>,
    pub timeout_minutes: Option<i64>,
    pub operators: HashSet<String>,
    pub now_ms: i64,
    /// The host's live-policy guard (`isCurrent`).
    pub is_current: bool,
}

impl Default for VoiceActionRequest {
    fn default() -> Self {
        Self {
            action: String::new(),
            category: String::new(),
            user_id: String::new(),
            channel_id: String::new(),
            warning: String::new(),
            points: None,
            timeout_minutes: None,
            operators: HashSet::new(),
            now_ms: 0,
            is_current: true,
        }
    }
}

impl VoiceActionRequest {
    pub fn new(action: &str, category: &str, user_id: &str) -> Self {
        Self {
            action: action.to_string(),
            category: category.to_string(),
            user_id: user_id.to_string(),
            ..Self::default()
        }
    }
}

/// One confirmed Discord write. A host may ignore fields that do not apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceWrite {
    Move { user_id: String, channel_id: String },
    Disconnect { user_id: String },
    Mute { user_id: String, muted: bool },
    Deafen { user_id: String, deafened: bool },
    Warn { channel_id: String, user_id: String, content: String },
    Timeout { user_id: String, until_ms: i64 },
    Kick { user_id: String },
    Ban { user_id: String },
}

/// A validated plan. `write: None` with `Applied` is the `count` action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoicePlan {
    pub status: VoiceActionStatus,
    pub write: Option<VoiceWrite>,
    pub required: Vec<&'static str>,
    pub detail: String,
    pub reason: String,
    pub timed: bool,
}

impl VoicePlan {
    fn rejected(status: VoiceActionStatus, detail: impl Into<String>) -> Self {
        Self {
            status,
            write: None,
            required: Vec::new(),
            detail: detail.into(),
            reason: String::new(),
            timed: false,
        }
    }

    fn applied(write: Option<VoiceWrite>, reason: String, timed: bool) -> Self {
        Self {
            status: VoiceActionStatus::Applied,
            write,
            required: Vec::new(),
            detail: String::new(),
            reason,
            timed,
        }
    }
}

fn overwrite_bits(overwrite: &Value) -> (u64, u64) {
    (
        as_bits(overwrite.get("allow")).unwrap_or(0),
        as_bits(overwrite.get("deny")).unwrap_or(0),
    )
}

fn role_ids(value: &Value) -> Vec<String> {
    value
        .get("roleIds")
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn roles(snapshot: &Value) -> Vec<&Value> {
    snapshot
        .get("roles")
        .and_then(Value::as_array)
        .map(|roles| roles.iter().collect())
        .unwrap_or_default()
}

fn everyone_role<'a>(snapshot: &'a Value, roles: &[&'a Value]) -> Option<&'a Value> {
    let guild_id = id_of(snapshot, "guildId");
    roles
        .iter()
        .copied()
        .find(|role| id_of(role, "id") == guild_id)
}

fn role_permissions(role: &Value) -> Permissions {
    bits_of(role, "permissions")
}

/// Discord's role union plus channel overwrite order (`@everyone`, roles,
/// member). Owner and Administrator keep every bit.
pub fn effective_permissions(snapshot: &Value, member: &Value, channel: Option<&Value>) -> Permissions {
    let bot_id = id_of(snapshot, "botId");
    let owner_id = id_of(snapshot, "ownerId");
    let user_id = id_of(member, "id");
    if !bot_id.is_empty() && user_id == owner_id {
        return Permissions::all();
    }
    let all_roles = roles(snapshot);
    let assigned: HashSet<String> = role_ids(member).into_iter().collect();
    let mut base = bits_of(member, "permissions");
    for role in &all_roles {
        if id_of(role, "id") == id_of(snapshot, "guildId")
            || assigned.contains(&id_of(role, "id"))
        {
            base |= role_permissions(role);
        }
    }
    if base.contains(Permissions::ADMINISTRATOR) {
        return Permissions::all();
    }
    let Some(channel) = channel else {
        return base;
    };
    let Some(overwrites) = channel.get("overwrites").and_then(Value::as_array) else {
        return base;
    };
    let guild_id = id_of(snapshot, "guildId");
    let apply = |permissions: Permissions, allow: u64, deny: u64| {
        Permissions::from_bits_truncate(
            (permissions.bits() & !deny) | allow,
        )
    };
    let mut result = base;
    for overwrite in overwrites {
        let kind = overwrite.get("type").and_then(Value::as_u64).unwrap_or(0);
        let target = id_of(overwrite, "id");
        if kind == 0 && target == guild_id {
            let (allow, deny) = overwrite_bits(overwrite);
            result = apply(result, allow, deny);
        }
    }
    let mut role_allow = 0_u64;
    let mut role_deny = 0_u64;
    for overwrite in overwrites {
        if overwrite.get("type").and_then(Value::as_u64) != Some(0) {
            continue;
        }
        let target = id_of(overwrite, "id");
        if target != guild_id && assigned.contains(&target) {
            let (allow, deny) = overwrite_bits(overwrite);
            role_allow |= allow;
            role_deny |= deny;
        }
    }
    result = apply(result, role_allow, role_deny);
    for overwrite in overwrites {
        if overwrite.get("type").and_then(Value::as_u64) == Some(1)
            && id_of(overwrite, "id") == user_id
        {
            let (allow, deny) = overwrite_bits(overwrite);
            result = apply(result, allow, deny);
        }
    }
    result
}

fn role_position(role: &Value) -> i64 {
    role.get("position").and_then(Value::as_i64).unwrap_or(0)
}

fn compare_roles(a: &Value, b: &Value) -> std::cmp::Ordering {
    role_position(a)
        .cmp(&role_position(b))
        .then_with(|| id_of(a, "id").cmp(&id_of(b, "id")))
}

fn top_role<'a>(snapshot: &'a Value, member: &'a Value, all: &[&'a Value]) -> Option<&'a Value> {
    let assigned: HashSet<String> = role_ids(member).into_iter().collect();
    let guild_id = id_of(snapshot, "guildId");
    let mut top: Option<&Value> = None;
    for role in all {
        if id_of(role, "id") != guild_id && !assigned.contains(&id_of(role, "id")) {
            continue;
        }
        top = Some(match top {
            None => role,
            Some(current) if compare_roles(role, current).is_gt() => role,
            Some(current) => current,
        });
    }
    top
}

/// Role ordering and protected-role checks. `None` means the hierarchy is
/// incomplete and the action must be treated as inactive.
fn hierarchy_block(snapshot: &Value) -> Option<bool> {
    let all = roles(snapshot);
    let me = snapshot.get("me")?;
    let member = snapshot.get("member")?;
    let everyone = everyone_role(snapshot, &all)?;
    let top = top_role(snapshot, me, &all)?;
    if !compare_roles(top, everyone).is_gt() {
        return Some(true);
    }
    if role_permissions(everyone).bits() & protected_mask() != 0 {
        return Some(true);
    }
    for role in &all {
        if id_of(role, "id") == id_of(top, "id") {
            continue;
        }
        if role.get("botId").and_then(Value::as_str).is_some_and(|id| !id.is_empty()) {
            continue;
        }
        if role_permissions(role).bits() & protected_mask() != 0
            && compare_roles(role, top).is_gt()
        {
            return Some(true);
        }
    }
    let member_top = top_role(snapshot, member, &all)?;
    Some(!compare_roles(top, member_top).is_gt())
}

fn protected_mask() -> u64 {
    PROTECTED_NAMES
        .iter()
        .filter_map(|name| permission_bits(name))
        .fold(0, |mask, bits| mask | bits)
}

fn snowflake(value: &str) -> bool {
    (1..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

static CONTROL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Bidi_Control}]").expect("control regex"));

/// Render the warning template exactly as the JS action plan does.
pub fn warning_text(warning: &str, points: Option<i64>) -> String {
    if warning.chars().count() > 300 {
        return String::new();
    }
    let mut text = warning.to_string();
    if text.contains("{points}") {
        let Some(points) = points.filter(|points| *points >= 0) else {
            return String::new();
        };
        text = text.replace("{points}", &points.to_string());
    }
    CONTROL
        .replace_all(&text, " ")
        .trim()
        .to_string()
        .replace('@', "＠")
}

/// Validate a request against a guild snapshot and return the exact write.
///
/// Snapshot shape (all IDs are strings):
/// ```json
/// {
///   "guildId":"10", "ownerId":"90", "botId":"99", "available":true,
///   "me":{"id":"99","roleIds":["11"],"permissions":"0"},
///   "member":{"id":"20","bot":false,"system":false,"manageable":true,
///             "roleIds":["12"],"communicationDisabledUntil":0},
///   "roles":[{"id":"10","position":0,"permissions":"1049600"},
///            {"id":"11","position":2,"permissions":"0"},
///            {"id":"12","position":1,"permissions":"0"}],
///   "session":{"guildId":"10","channelId":"30","closed":false,
///              "setupPending":false,"connectionReady":true,"mic":true},
///   "voice":{"channelId":"30","botChannelId":"30","serverMute":false,
///            "serverDeaf":false,"sessionId":"..."},
///   "sourceChannel":{"id":"30","guildId":"10","type":2,"overwrites":[]},
///   "destinationChannel":{"id":"31","guildId":"10","type":2,"overwrites":[]}
/// }
/// ```
pub fn plan_voice_action(snapshot: &Value, request: &VoiceActionRequest) -> VoicePlan {
    let action = request.action.as_str();
    let valid_action = VOICE_ACTIONS.contains(&action)
        || (request.category == "serious" && SERIOUS_ONLY.contains(&action));
    if !valid_action || !matches!(request.category.as_str(), "funny" | "serious") {
        return VoicePlan::rejected(VoiceActionStatus::InvalidRule, "Choose a valid action and category.");
    }
    if action == "timeout"
        && !request
            .timeout_minutes
            .is_some_and(|minutes| (1..=40320).contains(&minutes))
    {
        return VoicePlan::rejected(VoiceActionStatus::InvalidRule, "Timeout must be 1–40320 minutes.");
    }
    let message = if action == "warn" {
        warning_text(&request.warning, request.points)
    } else {
        String::new()
    };
    if action == "warn" && message.is_empty() {
        return VoicePlan::rejected(VoiceActionStatus::InvalidRule, "Enter a warning of 1–300 characters.");
    }

    let guild_id = id_of(snapshot, "guildId");
    let bot_id = id_of(snapshot, "botId");
    let session = snapshot.get("session").unwrap_or(&Value::Null);
    let voice = snapshot.get("voice").unwrap_or(&Value::Null);
    let me = snapshot.get("me").unwrap_or(&Value::Null);
    let member = snapshot.get("member").unwrap_or(&Value::Null);
    let source = snapshot.get("sourceChannel").unwrap_or(&Value::Null);
    let mic = bool_of(session, "mic");
    if !bool_of(snapshot, "available")
        || !snowflake(&request.user_id)
        || !snowflake(&guild_id)
        || !snowflake(&bot_id)
        || id_of(session, "guildId") != guild_id
        || bool_of(session, "closed")
        || bool_of(session, "setupPending")
        || !bool_of(session, "connectionReady")
        || !mic
        || id_of(voice, "channelId") != id_of(session, "channelId")
        || id_of(voice, "botChannelId") != id_of(session, "channelId")
        || id_of(member, "id") != request.user_id
        || id_of(me, "id") != bot_id
    {
        return VoicePlan::rejected(VoiceActionStatus::Inactive, "The speaker is no longer in this call.");
    }
    if request.user_id == bot_id
        || request.operators.contains(&request.user_id)
        || request.user_id == id_of(snapshot, "ownerId")
    {
        return VoicePlan::rejected(VoiceActionStatus::Protected, "The guild owner, staff and operators are protected.");
    }
    if !request.is_current {
        return VoicePlan::rejected(VoiceActionStatus::Inactive, "The call changed while checking permissions.");
    }
    if id_of(source, "id") != id_of(session, "channelId")
        || id_of(source, "guildId") != guild_id
        || source.get("type").and_then(Value::as_i64) != Some(2)
    {
        return VoicePlan::rejected(VoiceActionStatus::Inactive, "The voice channel is unavailable.");
    }
    let hierarchy = match hierarchy_block(snapshot) {
        Some(blocked) => blocked,
        None => {
            return VoicePlan::rejected(VoiceActionStatus::Inactive, "The member hierarchy is incomplete.")
        }
    };
    if hierarchy {
        return VoicePlan::rejected(VoiceActionStatus::Protected, "Kiku's role must sit above the speaker.");
    }
    let member_base = effective_permissions(snapshot, member, None);
    if bool_of(member, "bot")
        || bool_of(member, "system")
        || member.get("manageable").and_then(Value::as_bool) == Some(false)
        || member_base.bits() & protected_mask() != 0
    {
        return VoicePlan::rejected(VoiceActionStatus::Protected, "Kiku protects owners, staff, bots and operators.");
    }
    let source_member = effective_permissions(snapshot, member, Some(source));
    if source_member.bits() & protected_mask() != 0 {
        return VoicePlan::rejected(VoiceActionStatus::Protected, "The speaker has moderation privileges here.");
    }
    if action == "count" {
        return VoicePlan::applied(None, String::new(), false);
    }
    let required = required_permission(action).unwrap_or("");
    let source_bot = effective_permissions(snapshot, me, Some(source));
    let mut needed = vec!["view_channel", "connect"];
    if !required.is_empty() {
        needed.push(required);
    }
    if !has(source_bot, &needed) {
        let missing = labels(
            Permissions::from_bits_truncate(
                needed
                    .iter()
                    .filter_map(|name| permission_bits(name))
                    .fold(0, |mask, bits| mask | bits)
                    & !source_bot.bits(),
            ),
            &needed,
        );
        let detail = if missing.is_empty() {
            "Missing View Channel, Connect or moderation permission.".to_string()
        } else {
            format!("Missing {} in the voice channel.", missing.join(", "))
        };
        let mut plan = VoicePlan::rejected(VoiceActionStatus::MissingPermission, detail);
        plan.required = needed;
        return plan;
    }

    let reason = format!("Kiku voice moderation ({})", request.category);
    let mut timed = false;
    let write = match action {
        "move" => {
            let target = snapshot.get("destinationChannel").unwrap_or(&Value::Null);
            if id_of(target, "id") != request.channel_id
                || id_of(target, "guildId") != guild_id
                || target.get("type").and_then(Value::as_i64) != Some(2)
                || id_of(target, "id") == id_of(source, "id")
                || bool_of(target, "full")
            {
                return VoicePlan::rejected(
                    VoiceActionStatus::InvalidDestination,
                    "Choose another voice channel with free space.",
                );
            }
            let target_bot = effective_permissions(snapshot, me, Some(target));
            let target_member = effective_permissions(snapshot, member, Some(target));
            if !has(target_bot, &["view_channel", "connect", "move_members"])
                || !has(target_member, &["view_channel", "connect"])
            {
                return VoicePlan::rejected(
                    VoiceActionStatus::MissingPermission,
                    "Kiku or the speaker cannot access the destination.",
                );
            }
            timed = true;
            VoiceWrite::Move {
                user_id: request.user_id.clone(),
                channel_id: request.channel_id.clone(),
            }
        }
        "disconnect" => VoiceWrite::Disconnect {
            user_id: request.user_id.clone(),
        },
        "mute" => {
            if voice.get("serverMute").and_then(Value::as_bool) == Some(true) {
                return VoicePlan::rejected(VoiceActionStatus::AlreadySet, "The speaker is already muted.");
            }
            timed = true;
            VoiceWrite::Mute {
                user_id: request.user_id.clone(),
                muted: true,
            }
        }
        "deafen" => {
            if voice.get("serverDeaf").and_then(Value::as_bool) == Some(true) {
                return VoicePlan::rejected(VoiceActionStatus::AlreadySet, "The speaker is already deafened.");
            }
            timed = true;
            VoiceWrite::Deafen {
                user_id: request.user_id.clone(),
                deafened: true,
            }
        }
        "warn" => VoiceWrite::Warn {
            channel_id: id_of(session, "channelId"),
            user_id: request.user_id.clone(),
            content: format!("<@{}> {}", request.user_id, message),
        },
        "timeout" => {
            let minutes = request.timeout_minutes.unwrap_or(0);
            let until = request.now_ms + minutes * 60_000;
            if member
                .get("communicationDisabledUntil")
                .and_then(Value::as_i64)
                .is_some_and(|current| current >= until)
            {
                return VoicePlan::rejected(
                    VoiceActionStatus::AlreadySet,
                    "A longer timeout already applies.",
                );
            }
            if member.get("moderatable").and_then(Value::as_bool) == Some(false) {
                return VoicePlan::rejected(
                    VoiceActionStatus::MissingPermission,
                    "Kiku cannot time out this member.",
                );
            }
            VoiceWrite::Timeout {
                user_id: request.user_id.clone(),
                until_ms: until,
            }
        }
        "kick" => {
            if member.get("kickable").and_then(Value::as_bool) == Some(false) {
                return VoicePlan::rejected(
                    VoiceActionStatus::MissingPermission,
                    "Kiku cannot kick this member.",
                );
            }
            VoiceWrite::Kick {
                user_id: request.user_id.clone(),
            }
        }
        "ban" => {
            if member.get("bannable").and_then(Value::as_bool) == Some(false) {
                return VoicePlan::rejected(
                    VoiceActionStatus::MissingPermission,
                    "Kiku cannot ban this member.",
                );
            }
            VoiceWrite::Ban {
                user_id: request.user_id.clone(),
            }
        }
        _ => {
            return VoicePlan::rejected(VoiceActionStatus::InvalidRule, "Choose a valid action.");
        }
    };
    VoicePlan::applied(Some(write), reason, timed)
}

/// Live host boundary for one validated action. refresh must return a fresh
/// guild snapshot after the member fetch; write performs exactly one Discord
/// call and maps any REST failure to an error string.
#[async_trait]
pub trait VoiceActionHost: Send + Sync {
    async fn refresh(&self) -> std::result::Result<Value, String>;
    async fn write(&self, plan: &VoicePlan) -> std::result::Result<(), String>;
}

/// Plan, recheck against a fresh snapshot and perform at most one write.
pub async fn apply_voice_action(
    snapshot: &Value,
    request: &VoiceActionRequest,
    host: &dyn VoiceActionHost,
) -> VoicePlan {
    let plan = plan_voice_action(snapshot, request);
    if plan.status != VoiceActionStatus::Applied || plan.write.is_none() {
        return plan;
    }
    let fresh = match host.refresh().await {
        Ok(fresh) => fresh,
        Err(_) => {
            return VoicePlan::rejected(
                VoiceActionStatus::DiscordError,
                "Discord lookup failed. No action was taken.",
            )
        }
    };
    let plan = plan_voice_action(&fresh, request);
    if plan.status != VoiceActionStatus::Applied || plan.write.is_none() {
        return plan;
    }
    match host.write(&plan).await {
        Ok(()) => plan,
        Err(_) => VoicePlan::rejected(
            VoiceActionStatus::DiscordError,
            "Discord write failed. No retry is queued.",
        ),
    }
}

// -------------------------------------------------------------------------
// Timed recovery
// -------------------------------------------------------------------------

const FIVE_MINUTES: i64 = 300_000;
const OBSERVE_WINDOW: i64 = 5_000;
const READY_WINDOW: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryStatus {
    Waiting,
    Reconnecting,
    Restoring,
    Completed,
    Expired,
    GivenUp,
    Cancelled,
}

impl RecoveryStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Reconnecting => "reconnecting",
            Self::Restoring => "restoring",
            Self::Completed => "completed",
            Self::Expired => "expired",
            Self::GivenUp => "gave-up",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A persisted timer. No transcript, member name or message content is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryJob {
    pub id: String,
    pub guild_id: String,
    pub user_id: String,
    pub bot_id: String,
    pub category: String,
    pub action: String,
    pub session: String,
    pub source: String,
    pub destination: String,
    pub muted: bool,
    pub deaf: bool,
    pub created: i64,
    pub due: Option<i64>,
    pub status: RecoveryStatus,
    pub attempts: u32,
    pub max_attempts: u32,
    pub last_error: String,
}

impl RecoveryJob {
    pub fn label(&self) -> &'static str {
        match self.action.as_str() {
            "mute" => "Unmute",
            "deafen" => "Undeafen",
            _ => "Return",
        }
    }

    pub fn reason(&self) -> String {
        format!("Kiku voice moderation ({}) #{}", self.category, self.id)
    }

    /// Persisted form for a host-side SQLite table. Contains no message text.
    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id, "guild": self.guild_id, "user": self.user_id,
            "bot": self.bot_id, "category": self.category, "action": self.action,
            "session": self.session, "source": self.source,
            "destination": self.destination, "muted": self.muted,
            "deaf": self.deaf, "created": self.created, "due": self.due,
            "status": self.status.as_str(), "attempts": self.attempts,
            "maxAttempts": self.max_attempts, "lastError": self.last_error,
        })
    }
}

/// The reserved result of a timed action. `job` is `None` when the action is
/// untimed; the host still performs the original write.
#[derive(Debug, Clone)]
pub struct RecoveryStart {
    pub timed: bool,
    pub job: Option<RecoveryJob>,
    pub due: Option<i64>,
    pub status: VoiceActionStatus,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct RecoveryAttempt {
    pub id: String,
    pub guild_id: String,
    pub user_id: String,
    pub action: String,
    pub source: String,
    pub destination: String,
    pub attempt: u32,
    pub after_gap: bool,
    pub reason: String,
}

pub type RecoverySettingsHook = std::sync::Arc<dyn Fn(&str) -> Value + Send + Sync>;

fn session_key(value: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    let digest = Sha256::digest(value.as_bytes());
    Some(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn expected(job: &RecoveryJob, voice: &Value) -> bool {
    session_key(&id_of(voice, "sessionId")).as_deref() == Some(job.session.as_str())
        && id_of(voice, "channelId") == job.destination
        && voice.get("serverMute").and_then(Value::as_bool).unwrap_or(false)
            == (job.action == "mute" || job.muted)
        && voice.get("serverDeaf").and_then(Value::as_bool).unwrap_or(false)
            == (job.action == "deafen" || job.deaf)
}

fn cfg_enabled(cfg: &Value, action: &str, category: &str) -> bool {
    let enabled = bool_of(cfg, "enabled");
    let action_on = bool_of(cfg, action);
    let scope = cfg.get("scope").and_then(Value::as_str).unwrap_or("funny");
    enabled && action_on && (scope == "both" || scope == category)
}

fn seconds(cfg: &Value, action: &str) -> i64 {
    cfg.get(&format!("{action}Seconds"))
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(5, 86_400)
}

/// In-memory timer lifecycle. A host can snapshot [`VoiceRecovery::jobs`] into
/// SQLite and restore jobs with [`VoiceRecovery::restore_job`]; restoring never
/// marks a job observed, so a restart always requires independent evidence.
pub struct VoiceRecovery {
    settings: RecoverySettingsHook,
    now: std::sync::Arc<dyn Fn() -> i64 + Send + Sync>,
    jobs: Mutex<HashMap<String, RecoveryJob>>,
    finished: Mutex<HashMap<String, Value>>,
    observed: Mutex<HashSet<String>>,
    pending: Mutex<HashSet<String>>,
    last: Mutex<HashMap<String, String>>,
    guild_available: Mutex<HashMap<String, bool>>,
    max_attempts: u32,
    closed: Mutex<bool>,
}

impl VoiceRecovery {
    pub fn new(settings: RecoverySettingsHook, now: std::sync::Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            settings,
            now,
            jobs: Mutex::new(HashMap::new()),
            finished: Mutex::new(HashMap::new()),
            observed: Mutex::new(HashSet::new()),
            pending: Mutex::new(HashSet::new()),
            last: Mutex::new(HashMap::new()),
            guild_available: Mutex::new(HashMap::new()),
            max_attempts: 3,
            closed: Mutex::new(false),
        }
    }

    pub fn max_attempts(mut self, attempts: u32) -> Self {
        self.max_attempts = attempts.max(1);
        self
    }

    pub fn close(&self) {
        if let Ok(mut closed) = self.closed.lock() {
            *closed = true;
        }
        self.gap();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.lock().map(|closed| *closed).unwrap_or(true)
    }

    fn now_ms(&self) -> i64 {
        (self.now)()
    }

    fn note(&self, guild: &str, message: impl Into<String>) {
        let message = message.into();
        if let Ok(mut last) = self.last.lock() {
            last.insert(guild.to_string(), message);
        }
    }

    pub fn note_text(&self, guild: &str) -> Option<String> {
        self.last.lock().ok().and_then(|last| last.get(guild).cloned())
    }

    pub fn set_guild_available(&self, guild: &str, available: bool) {
        if let Ok(mut map) = self.guild_available.lock() {
            map.insert(guild.to_string(), available);
        }
    }

    /// Snapshot fields accepted by [`VoiceRecovery::apply`].
    pub fn snapshot(snapshot: &Value) -> Value {
        json!({
            "guild": id_of(snapshot, "guildId"),
            "user": id_of(snapshot.get("member").unwrap_or(&Value::Null), "id"),
            "bot": id_of(snapshot, "botId"),
            "session": id_of(snapshot.get("voice").unwrap_or(&Value::Null), "sessionId"),
            "channel": id_of(snapshot.get("voice").unwrap_or(&Value::Null), "channelId"),
            "muted": snapshot.get("voice").and_then(|voice| voice.get("serverMute")).cloned().unwrap_or(json!(false)),
            "deaf": snapshot.get("voice").and_then(|voice| voice.get("serverDeaf")).cloned().unwrap_or(json!(false)),
        })
    }

    /// Reserve a timer before its Discord write. The host must call
    /// [`VoiceRecovery::confirm`] only after the write succeeds.
    pub fn apply(
        &self,
        snapshot: &Value,
        action: &str,
        category: &str,
        destination: &str,
    ) -> RecoveryStart {
        let guild = id_of(snapshot, "guildId");
        let cfg = (self.settings)(&guild);
        if !matches!(action, "mute" | "deafen" | "move") || !cfg_enabled(&cfg, action, category) {
            return RecoveryStart {
                timed: false,
                job: None,
                due: None,
                status: VoiceActionStatus::Applied,
                note: String::new(),
            };
        }
        let voice = snapshot.get("voice").unwrap_or(&Value::Null);
        let user = id_of(snapshot.get("member").unwrap_or(&Value::Null), "id");
        let bot = id_of(snapshot, "botId");
        let raw_session = id_of(voice, "sessionId");
        let session = match session_key(&raw_session) {
            Some(session) => session,
            None => {
                self.note(&guild, "Timed action skipped. Voice session unavailable.");
                return RecoveryStart {
                    timed: false,
                    job: None,
                    due: None,
                    status: VoiceActionStatus::Inactive,
                    note: "Voice session unavailable.".to_string(),
                };
            }
        };
        if self.is_closed()
            || !voice.get("serverMute").is_some_and(Value::is_boolean)
            || !voice.get("serverDeaf").is_some_and(Value::is_boolean)
            || id_of(snapshot.get("session").unwrap_or(&Value::Null), "guildId") != guild
            || user.is_empty()
            || bot.is_empty()
        {
            self.note(&guild, "Timed action skipped. Voice session unavailable.");
            return RecoveryStart {
                timed: false,
                job: None,
                due: None,
                status: VoiceActionStatus::Inactive,
                note: "Voice session unavailable.".to_string(),
            };
        }
        let source = id_of(voice, "channelId");
        let destination = if action == "move" {
            destination.to_string()
        } else {
            source.clone()
        };
        let id = uuid::Uuid::new_v4().to_string();
        let job = RecoveryJob {
            id: id.clone(),
            guild_id: guild.clone(),
            user_id: user,
            bot_id: bot,
            category: category.to_string(),
            action: action.to_string(),
            session,
            source,
            destination,
            muted: voice
                .get("serverMute")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            deaf: voice
                .get("serverDeaf")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            created: self.now_ms(),
            due: None,
            status: RecoveryStatus::Waiting,
            attempts: 0,
            max_attempts: self.max_attempts,
            last_error: String::new(),
        };
        {
            let Ok(mut jobs) = self.jobs.lock() else {
                return RecoveryStart {
                    timed: false,
                    job: None,
                    due: None,
                    status: VoiceActionStatus::Unavailable,
                    note: "Could not save the timer.".to_string(),
                };
            };
            if jobs
                .values()
                .any(|existing| existing.guild_id == job.guild_id && existing.user_id == job.user_id && existing.action == job.action)
            {
                self.note(&guild, "Timed action skipped. A timer already exists.");
                return RecoveryStart {
                    timed: false,
                    job: None,
                    due: None,
                    status: VoiceActionStatus::Unavailable,
                    note: "A timer already exists.".to_string(),
                };
            }
            jobs.insert(id.clone(), job.clone());
        }
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(id);
        }
        RecoveryStart {
            timed: true,
            job: Some(job),
            due: None,
            status: VoiceActionStatus::Applied,
            note: String::new(),
        }
    }

    /// Arm a reserved job after the Discord write succeeded.
    pub fn confirm(&self, id: &str) -> Option<RecoveryJob> {
        let guild = {
            let mut jobs = self.jobs.lock().ok()?;
            let job = jobs.get_mut(id)?;
            let cfg = (self.settings)(&job.guild_id);
            let due = self.now_ms() + seconds(&cfg, &job.action) * 1000;
            job.due = Some(due);
            job.status = RecoveryStatus::Waiting;
            let guild = job.guild_id.clone();
            let copy = job.clone();
            self.note(&guild, format!("{} scheduled.", copy.label()));
            Some(copy)
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(id);
        }
        guild
    }

    /// A failed write retires the reservation; it is never replayed.
    pub fn fail(&self, id: &str, message: &str) {
        if let Some(job) = self.remove_job(id, RecoveryStatus::Cancelled, message) {
            self.note(&job.guild_id, format!("{} · {message}", job.label()));
        }
    }

    fn remove_job(&self, id: &str, status: RecoveryStatus, message: &str) -> Option<RecoveryJob> {
        if let Ok(mut observed) = self.observed.lock() {
            observed.remove(id);
        }
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(id);
        }
        let mut jobs = self.jobs.lock().ok()?;
        let mut job = jobs.remove(id)?;
        job.status = status;
        job.last_error = message.to_string();
        if let Ok(mut finished) = self.finished.lock() {
            finished.insert(
                id.to_string(),
                json!({
                    "id": job.id, "action": job.action, "status": job.status.as_str(),
                    "attempts": job.attempts, "maxAttempts": job.max_attempts,
                    "due": job.due,
                }),
            );
        }
        Some(job)
    }

    fn finish(&self, job: &RecoveryJob, status: RecoveryStatus, message: &str) {
        if self.remove_job(&job.id, status, message).is_some() {
            self.note(&job.guild_id, format!("{} · {message}", job.label()));
        }
    }

    /// Snapshot every job for persistence.
    pub fn jobs(&self) -> Vec<RecoveryJob> {
        self.jobs
            .lock()
            .map(|jobs| jobs.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Restore one persisted job after a restart. Observed evidence is never
    /// restored, so the host must verify the audit log before a return.
    pub fn restore_job(&self, job: RecoveryJob) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.insert(job.id.clone(), job);
        }
    }

    /// Feed a gateway `voiceStateUpdate` pair.
    pub fn observe(&self, before: &Value, after: &Value) {
        let guild = id_of(after, "guildId");
        let user = id_of(after, "id");
        if guild.is_empty() || user.is_empty() {
            return;
        }
        let unchanged = id_of(before, "channelId") == id_of(after, "channelId")
            && id_of(before, "sessionId") == id_of(after, "sessionId")
            && before.get("serverMute") == after.get("serverMute")
            && before.get("serverDeaf") == after.get("serverDeaf");
        if unchanged {
            return;
        }
        let jobs: Vec<RecoveryJob> = self
            .jobs()
            .into_iter()
            .filter(|job| job.guild_id == guild && job.user_id == user)
            .collect();
        let now = self.now_ms();
        for job in jobs {
            if !expected(&job, after) {
                self.finish(&job, RecoveryStatus::Cancelled, "Voice state changed. No return.");
                continue;
            }
            let recent = now - job.created <= OBSERVE_WINDOW;
            let before_matches = id_of(before, "channelId") == job.source
                && session_key(&id_of(before, "sessionId")).as_deref() == Some(job.session.as_str())
                && before.get("serverMute").and_then(Value::as_bool).unwrap_or(false) == job.muted
                && before.get("serverDeaf").and_then(Value::as_bool).unwrap_or(false) == job.deaf;
            if self
                .pending
                .lock()
                .map(|pending| pending.contains(&job.id))
                .unwrap_or(false)
                && recent
                && before_matches
            {
                if let Ok(mut observed) = self.observed.lock() {
                    observed.insert(job.id);
                }
            }
        }
    }

    /// A shard reconnect invalidated the uninterrupted observation window.
    pub fn gap(&self) {
        if let Ok(mut observed) = self.observed.lock() {
            observed.clear();
        }
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
    }

    pub fn unavailable(&self, guild: &str) {
        if let Ok(mut observed) = self.observed.lock() {
            observed.retain(|id| {
                self.jobs
                    .lock()
                    .ok()
                    .and_then(|jobs| jobs.get(id).map(|job| job.guild_id != guild))
                    .unwrap_or(false)
            });
        }
        if let Ok(mut pending) = self.pending.lock() {
            pending.retain(|id| {
                self.jobs
                    .lock()
                    .ok()
                    .and_then(|jobs| jobs.get(id).map(|job| job.guild_id != guild))
                    .unwrap_or(false)
            });
        }
    }

    /// Cancel jobs whose timer or scope was switched off.
    pub fn reconfigure(&self, guild: &str, cfg: &Value) {
        let jobs: Vec<RecoveryJob> = self
            .jobs()
            .into_iter()
            .filter(|job| job.guild_id == guild)
            .collect();
        for job in jobs {
            if !cfg_enabled(cfg, &job.action, &job.category) {
                self.finish(&job, RecoveryStatus::Cancelled, "Timer disabled. Check Discord manually.");
            }
        }
    }

    /// The jobs whose timer is ready, or expired, in due order.
    pub fn tick(&self) -> Vec<RecoveryAttempt> {
        if self.is_closed() {
            return Vec::new();
        }
        let now = self.now_ms();
        let mut jobs: Vec<RecoveryJob> = self.jobs();
        jobs.sort_by_key(|job| job.due.unwrap_or(i64::MAX));
        let mut attempts = Vec::new();
        for mut job in jobs {
            let Some(due) = job.due else {
                if now - job.created > READY_WINDOW {
                    self.finish(&job, RecoveryStatus::Expired, "Expired. Check Discord manually.");
                }
                continue;
            };
            if now < due {
                continue;
            }
            if now - due > FIVE_MINUTES {
                self.finish(&job, RecoveryStatus::Expired, "Expired. Check Discord manually.");
                continue;
            }
            let available = self
                .guild_available
                .lock()
                .ok()
                .and_then(|map| map.get(&job.guild_id).copied())
                .unwrap_or(true);
            if !available {
                job.attempts += 1;
                if job.attempts >= job.max_attempts {
                    self.finish(&job, RecoveryStatus::GivenUp, "Kiku could not rejoin. Check Discord manually.");
                } else {
                    if let Ok(mut jobs) = self.jobs.lock() {
                        if let Some(current) = jobs.get_mut(&job.id) {
                            current.attempts = job.attempts;
                            current.status = RecoveryStatus::Reconnecting;
                            current.last_error = "Waiting for Discord.".to_string();
                        }
                    }
                    self.note(
                        &job.guild_id,
                        format!("{} · reconnecting ({}/{}).", job.label(), job.attempts, job.max_attempts),
                    );
                }
                continue;
            }
            job.attempts += 1;
            if job.attempts > job.max_attempts {
                self.finish(&job, RecoveryStatus::GivenUp, "Gave up after repeated attempts. Check Discord manually.");
                continue;
            }
            let observed = self
                .observed
                .lock()
                .map(|observed| observed.contains(&job.id))
                .unwrap_or(false);
            if let Ok(mut jobs) = self.jobs.lock() {
                if let Some(current) = jobs.get_mut(&job.id) {
                    current.attempts = job.attempts;
                    current.status = RecoveryStatus::Restoring;
                }
            }
            attempts.push(RecoveryAttempt {
                id: job.id.clone(),
                guild_id: job.guild_id.clone(),
                user_id: job.user_id.clone(),
                action: job.action.clone(),
                source: job.source.clone(),
                destination: job.destination.clone(),
                attempt: job.attempts,
                after_gap: !observed,
                reason: job.reason(),
            });
        }
        attempts
    }

    /// Complete one attempt from [`VoiceRecovery::tick`].
    pub fn complete(&self, id: &str, success: bool, message: &str) {
        let Some(job) = self
            .jobs
            .lock()
            .ok()
            .and_then(|jobs| jobs.get(id).cloned())
        else {
            return;
        };
        if success {
            self.finish(&job, RecoveryStatus::Completed, message);
        } else if job.attempts >= job.max_attempts {
            self.finish(&job, RecoveryStatus::GivenUp, message);
        } else {
            if let Ok(mut jobs) = self.jobs.lock() {
                if let Some(current) = jobs.get_mut(id) {
                    current.status = RecoveryStatus::Reconnecting;
                    current.last_error = message.to_string();
                }
            }
            self.note(&job.guild_id, format!("{} · {message}", job.label()));
        }
    }

    /// A row list for Server activity, with no channel, user or session IDs.
    pub fn rows(&self, guild: &str) -> Value {
        let now = self.now_ms();
        let mut jobs: Vec<RecoveryJob> = self
            .jobs()
            .into_iter()
            .filter(|job| job.guild_id == guild)
            .collect();
        jobs.sort_by_key(|job| job.due.unwrap_or(i64::MAX));
        let mut rows = vec![json!({"label":"Pending returns","detail":jobs.len().to_string()})];
        let cfg = (self.settings)(guild);
        if bool_of(&cfg, "enabled") && bool_of(&cfg, "proactive") {
            // The host adds the Events hint; this module only reports timers.
        }
        if let Some(last) = self
            .last
            .lock()
            .ok()
            .and_then(|last| last.get(guild).cloned())
        {
            rows.push(json!({"label":"Last recovery","detail":last}));
        }
        for job in jobs.iter().take(40) {
            let detail = match (job.status.clone(), job.due) {
                (RecoveryStatus::Reconnecting, _) => format!(
                    "Reconnecting ({}/{}). Waiting for Discord",
                    job.attempts, job.max_attempts
                ),
                (RecoveryStatus::Restoring, _) => "Restoring at refresh".to_string(),
                (_, Some(due)) => format!(
                    "Due in {} s at refresh",
                    ((due - now) as f64 / 1000.0).ceil().max(0.0) as i64
                ),
                _ => "Waiting for Discord".to_string(),
            };
            rows.push(json!({
                "label": format!("{} · {}", job.label(), job.category),
                "detail": detail,
            }));
        }
        Value::Array(rows)
    }

    /// Current lifecycle status for one job, including a terminal result after
    /// the active timer was removed.
    pub fn status(&self, id: &str) -> Option<Value> {
        self.jobs
            .lock()
            .ok()
            .and_then(|jobs| {
                jobs.get(id).map(|job| {
                    json!({
                        "id": job.id, "action": job.action, "status": job.status.as_str(),
                        "attempts": job.attempts, "maxAttempts": job.max_attempts,
                        "due": job.due,
                    })
                })
            })
            .or_else(|| {
                self.finished
                    .lock()
                    .ok()
                    .and_then(|finished| finished.get(id).cloned())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn snapshot() -> Value {
        json!({
            "guildId":"10", "ownerId":"90", "botId":"99", "available":true,
            "me":{"id":"99","roleIds":["11"],"permissions":"0"},
            "member":{"id":"20","bot":false,"system":false,"manageable":true,
                "roleIds":["12"],"communicationDisabledUntil":0},
            "roles":[
                {"id":"10","position":0,"permissions":(Permissions::VIEW_CHANNEL.bits() | Permissions::CONNECT.bits()).to_string()},
                {"id":"11","position":2,"permissions":(Permissions::MOVE_MEMBERS.bits() | Permissions::MUTE_MEMBERS.bits() | Permissions::DEAFEN_MEMBERS.bits() | Permissions::SEND_MESSAGES.bits() | Permissions::MODERATE_MEMBERS.bits() | Permissions::KICK_MEMBERS.bits() | Permissions::BAN_MEMBERS.bits()).to_string()},
                {"id":"12","position":1,"permissions":"0"}
            ],
            "session":{"guildId":"10","channelId":"30","closed":false,"setupPending":false,"connectionReady":true,"mic":true},
            "voice":{"channelId":"30","botChannelId":"30","serverMute":false,"serverDeaf":false,"sessionId":"s1"},
            "sourceChannel":{"id":"30","guildId":"10","type":2,"overwrites":[]},
            "destinationChannel":{"id":"31","guildId":"10","type":2,"overwrites":[]}
        })
    }

    fn request(action: &str) -> VoiceActionRequest {
        let mut request = VoiceActionRequest::new(action, "funny", "20");
        request.channel_id = "31".to_string();
        request.now_ms = 100_000;
        request
    }

    #[test]
    fn permission_maps_use_serenity_bits() {
        let map = voice_permissions();
        assert_eq!(map["move"], Permissions::MOVE_MEMBERS.bits());
        assert_eq!(map["disconnect"], Permissions::MOVE_MEMBERS.bits());
        assert_eq!(map["mute"], Permissions::MUTE_MEMBERS.bits());
        assert_eq!(map["deafen"], Permissions::DEAFEN_MEMBERS.bits());
        assert!(protected_permissions().as_array().unwrap().contains(&json!(Permissions::ADMINISTRATOR.bits())));
        assert_eq!(access_permissions(), json!([Permissions::VIEW_CHANNEL.bits(), Permissions::CONNECT.bits()]));
    }

    #[test]
    fn plans_only_the_current_speaker_and_rejects_invalid_rules() {
        let s = snapshot();
        for action in ["move", "disconnect", "mute", "deafen"] {
            let plan = plan_voice_action(&s, &request(action));
            assert_eq!(plan.status, VoiceActionStatus::Applied, "{action}");
            assert!(plan.write.is_some());
        }
        for action in ["off", "ban", "toString", "count"] {
            assert_eq!(
                plan_voice_action(&s, &request(action)).status,
                VoiceActionStatus::InvalidRule
            );
        }
        let mut serious = request("warn");
        serious.category = "serious".to_string();
        serious.warning = "Please stop. {points} points.".to_string();
        serious.points = Some(2);
        let plan = plan_voice_action(&s, &serious);
        assert_eq!(plan.write, Some(VoiceWrite::Warn {
            channel_id: "30".to_string(), user_id: "20".to_string(),
            content: "<@20> Please stop. 2 points.".to_string(),
        }));
    }

    #[test]
    fn protects_owners_staff_bots_and_operators() {
        let s = snapshot();
        let mut plan = request("move");
        plan.operators.insert("20".to_string());
        assert_eq!(plan_voice_action(&s, &plan).status, VoiceActionStatus::Protected);
        let mut owner = snapshot();
        owner["ownerId"] = json!("20");
        assert_eq!(plan_voice_action(&owner, &request("move")).status, VoiceActionStatus::Protected);
        let mut bot = snapshot();
        bot["member"]["bot"] = json!(true);
        assert_eq!(plan_voice_action(&bot, &request("move")).status, VoiceActionStatus::Protected);
        let mut higher = snapshot();
        higher["member"]["roleIds"] = json!(["13"]);
        higher["roles"].as_array_mut().unwrap().push(json!({"id":"13","position":3,"permissions":"0"}));
        assert_eq!(plan_voice_action(&higher, &request("move")).status, VoiceActionStatus::Protected);
    }

    #[test]
    fn channel_overwrites_cannot_be_bypassed() {
        let mut source = snapshot();
        source["sourceChannel"]["overwrites"] = json!([
            {"type":1,"id":"99","allow":"0","deny":Permissions::MUTE_MEMBERS.bits().to_string()}
        ]);
        assert_eq!(plan_voice_action(&source, &request("mute")).status, VoiceActionStatus::MissingPermission);
        let mut target = snapshot();
        target["destinationChannel"]["overwrites"] = json!([
            {"type":1,"id":"20","allow":"0","deny":Permissions::CONNECT.bits().to_string()}
        ]);
        assert_eq!(plan_voice_action(&target, &request("move")).status, VoiceActionStatus::MissingPermission);
    }

    #[test]
    fn rejects_inactive_calls_bad_destinations_and_existing_flags() {
        let mut disconnected = snapshot();
        disconnected["session"]["connectionReady"] = json!(false);
        assert_eq!(plan_voice_action(&disconnected, &request("move")).status, VoiceActionStatus::Inactive);
        let mut muted = snapshot();
        muted["voice"]["serverMute"] = json!(true);
        assert_eq!(plan_voice_action(&muted, &request("mute")).status, VoiceActionStatus::AlreadySet);
        for channel in ["30", "32", "not-here"] {
            let mut request = request("move");
            request.channel_id = channel.to_string();
            assert_eq!(plan_voice_action(&snapshot(), &request).status, VoiceActionStatus::InvalidDestination);
        }
    }

    #[test]
    fn warnings_never_ping_anyone_but_the_speaker_and_timeouts_never_shorten() {
        let text = warning_text("Stop @everyone <@21> {points}", Some(2));
        assert_eq!(text, "Stop ＠everyone <＠21> 2");
        assert_eq!(warning_text("x".repeat(301).as_str(), None), "");
        assert_eq!(warning_text("{points}", None), "");
        let mut timeout = request("timeout");
        timeout.category = "serious".to_string();
        for minutes in [None, Some(0), Some(40321)] {
            timeout.timeout_minutes = minutes;
            assert_eq!(plan_voice_action(&snapshot(), &timeout).status, VoiceActionStatus::InvalidRule);
        }
        timeout.timeout_minutes = Some(10);
        assert_eq!(
            plan_voice_action(&snapshot(), &timeout).write,
            Some(VoiceWrite::Timeout { user_id: "20".to_string(), until_ms: 700_000 })
        );
        let mut longer = snapshot();
        longer["member"]["communicationDisabledUntil"] = json!(2_000_000);
        assert_eq!(plan_voice_action(&longer, &timeout).status, VoiceActionStatus::AlreadySet);
    }

    fn recovery(_snapshot: &Value) -> (Arc<Mutex<Value>>, Arc<Mutex<i64>>, VoiceRecovery) {
        let cfg = Arc::new(Mutex::new(json!({
            "enabled":true, "scope":"funny", "mute":true, "deafen":true,
            "move":true, "muteSeconds":5, "deafenSeconds":7,
            "moveSeconds":9, "resume":true, "proactive":false
        })));
        let settings = {
            let cfg = cfg.clone();
            Arc::new(move |_guild: &str| cfg.lock().unwrap().clone()) as RecoverySettingsHook
        };
        let now = Arc::new(Mutex::new(100_000_i64));
        let clock = now.clone();
        let recovery = VoiceRecovery::new(
            settings,
            Arc::new(move || *now.lock().unwrap()),
        );
        (cfg, clock, recovery)
    }

    fn voice_state(channel: &str, mute: bool, deaf: bool) -> Value {
        json!({"guildId":"10","id":"20","channelId":channel,"sessionId":"s1","serverMute":mute,"serverDeaf":deaf})
    }

    #[test]
    fn recovery_reserves_arms_observes_and_completes_once() {
        let (_, now, recovery) = recovery(&snapshot());
        let start = recovery.apply(&snapshot(), "mute", "funny", "31");
        assert!(start.timed);
        assert_eq!(start.status, VoiceActionStatus::Applied);
        let job = start.job.unwrap();
        assert_eq!(recovery.rows("10")[0]["detail"], "1");
        recovery.observe(
            &voice_state("30", false, false),
            &voice_state("30", true, false),
        );
        let armed = recovery.confirm(&job.id).unwrap();
        assert_eq!(armed.due, Some(105_000));
        *now.lock().unwrap() = 105_000;
        let attempts = recovery.tick();
        assert_eq!(attempts.len(), 1);
        assert!(!attempts[0].after_gap);
        recovery.complete(&job.id, true, "Unmute completed.");
        assert!(recovery.jobs().is_empty());
        assert_eq!(recovery.rows("10")[0]["detail"], "0");
        assert!(recovery.note_text("10").unwrap().contains("completed"));
    }

    #[test]
    fn recovery_cancels_on_manual_changes_and_disabled_timers() {
        let (cfg, _, recovery) = recovery(&snapshot());
        let start = recovery.apply(&snapshot(), "mute", "funny", "31").job.unwrap();
        recovery.confirm(&start.id);
        recovery.observe(
            &voice_state("30", true, false),
            &voice_state("30", false, false),
        );
        assert!(recovery.jobs().is_empty());
        assert!(recovery.note_text("10").unwrap().contains("No return"));

        let start = recovery.apply(&snapshot(), "deafen", "funny", "31").job.unwrap();
        cfg.lock().unwrap()["enabled"] = json!(false);
        recovery.reconfigure("10", &cfg.lock().unwrap().clone());
        assert_eq!(recovery.status(&start.id).unwrap()["status"], "cancelled");
    }

    #[test]
    fn recovery_gives_up_after_reconnect_attempts_and_expires_old_jobs() {
        let (_, now, recovery) = recovery(&snapshot());
        let start = recovery.apply(&snapshot(), "mute", "funny", "31").job.unwrap();
        recovery.confirm(&start.id);
        *now.lock().unwrap() = 105_000;
        recovery.set_guild_available("10", false);
        for _ in 0..3 {
            recovery.tick();
        }
        assert!(recovery.status(&start.id).is_some_and(|value| value["status"] == "gave-up"));

        *now.lock().unwrap() = 100_000;
        let start = recovery.apply(&snapshot(), "move", "funny", "31").job.unwrap();
        recovery.confirm(&start.id);
        assert_eq!(recovery.status(&start.id).unwrap()["due"], 109_000);
        *now.lock().unwrap() = 109_000;
        recovery.set_guild_available("10", true);
        let attempts = recovery.tick();
        assert_eq!(attempts.len(), 1);
        assert!(attempts[0].after_gap);
        recovery.complete(&start.id, true, "Return completed.");
        assert!(recovery.jobs().is_empty());

        let start = recovery.apply(&snapshot(), "deafen", "funny", "31").job.unwrap();
        recovery.confirm(&start.id);
        *now.lock().unwrap() = 116_000 + 300_001;
        let stale = recovery.tick();
        assert!(stale.is_empty());
        assert_eq!(recovery.status(&start.id).unwrap()["status"], "expired");
    }

    struct TestHost {
        fresh: Value,
        writes: Arc<Mutex<usize>>,
        fail: bool,
    }

    #[async_trait]
    impl VoiceActionHost for TestHost {
        async fn refresh(&self) -> std::result::Result<Value, String> {
            if self.fail {
                Err("offline".to_string())
            } else {
                Ok(self.fresh.clone())
            }
        }
        async fn write(&self, _plan: &VoicePlan) -> std::result::Result<(), String> {
            *self.writes.lock().unwrap() += 1;
            Ok(())
        }
    }

    #[tokio::test]
    async fn apply_rechecks_the_snapshot_and_writes_at_most_once() {
        let writes = Arc::new(Mutex::new(0));
        let host = TestHost {
            fresh: snapshot(),
            writes: writes.clone(),
            fail: false,
        };
        let plan = apply_voice_action(&snapshot(), &request("mute"), &host).await;
        assert_eq!(plan.status, VoiceActionStatus::Applied);
        assert_eq!(*writes.lock().unwrap(), 1);
        let host = TestHost {
            fresh: snapshot(),
            writes: writes.clone(),
            fail: true,
        };
        let plan = apply_voice_action(&snapshot(), &request("mute"), &host).await;
        assert_eq!(plan.status, VoiceActionStatus::DiscordError);
        assert_eq!(*writes.lock().unwrap(), 1);
    }

    #[test]
    fn rows_never_include_member_channels_or_audit_nonces() {
        let (_, _, recovery) = recovery(&snapshot());
        recovery.apply(&snapshot(), "move", "funny", "31");
        let rows = recovery.rows("10");
        let text = rows.to_string();
        assert!(!text.contains("20"));
        assert!(!text.contains("31"));
        assert!(!text.contains("s1"));
        assert!(text.contains("Pending returns"));
    }
}