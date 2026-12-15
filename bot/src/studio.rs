//! Discord Studio pages and command surface, ported from `src/studio.js`.
//!
//! The module owns the page view models (plain `serde_json::Value` objects in
//! the shape produced by the Components V2 renderer), the slash command surface,
//! the stateless route/action table, and the personality/control helpers that
//! the Rune control bridge exposes. Transport is a trait so tests and the Rune
//! bridge can drive the pages with synthetic Discord-shaped payloads; the
//! Serenity adapter is a thin shell around the same core.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Map, Value};

use crate::brain::{self, Bond, Memory};
use crate::media::{Attachment, AudioFiles, MediaError};
use crate::store::{Store, StoreError};

pub const EPHEMERAL: u64 = 64;
pub const IS_COMPONENTS_V2: u64 = 32_768;
pub const ACCENT: u64 = 0x0078_78ba;

pub const COMMAND_NAMES: [&str; 7] = [
    "dashboard",
    "character",
    "voice",
    "personality",
    "memory",
    "settings",
    "model",
];

pub const TITLES: [(&str, &str); 7] = [
    ("dashboard", "Companion Dashboard"),
    ("character", "Character Studio"),
    ("voice", "Voice Studio"),
    ("personality", "Personality Studio"),
    ("memory", "Memory Studio"),
    ("settings", "Companion Settings"),
    ("model", "Model Studio"),
];

pub const PRESET_NAMES: [&str; 5] = ["warm", "tsundere", "chaotic", "calm", "mentor"];

pub fn title(key: &str) -> &'static str {
    TITLES
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, title)| *title)
        .unwrap_or("Companion")
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// A failure that is safe to show to the Discord user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserError {
    message: String,
    internal: Option<String>,
}

impl UserError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            internal: None,
        }
    }

    fn internal(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            internal: Some(detail.into()),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    fn internal_detail(&self) -> Option<&str> {
        self.internal.as_deref()
    }
}

impl fmt::Display for UserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for UserError {}

impl From<StoreError> for UserError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Message(message) => UserError::new(message),
            other => UserError::internal(
                "Operation failed. Check the local bot log and try again.",
                other.message(),
            ),
        }
    }
}

impl From<MediaError> for UserError {
    fn from(error: MediaError) -> Self {
        UserError::new(error.message())
    }
}

pub type Result<T> = std::result::Result<T, UserError>;

pub fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(UserError::new(message))
}

pub fn ensure(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        fail(message)
    }
}

// ---------------------------------------------------------------------------
// Small formatting helpers shared with the JS source
// ---------------------------------------------------------------------------

pub fn scope(guild_id: &str, user_id: &str) -> String {
    format!("{guild_id}:{user_id}")
}

pub fn cut(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn cut_value(value: Option<&Value>, max: usize) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(value) => cut(&value_string(value), max),
    }
}

fn value_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(value) => value.clone(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::Array(_) => "[]".to_string(),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

pub fn value_or<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|value| !value.is_null())
}

pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn truthy_at(value: &Value, key: &str) -> bool {
    value.get(key).is_some_and(truthy)
}

fn string_at(value: &Value, key: &str) -> String {
    value
        .get(key)
        .map(value_string)
        .unwrap_or_default()
}

fn optional_string_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(|value| match value {
        Value::String(value) => Some(value.clone()),
        Value::Null => None,
        other => Some(value_string(other)),
    })
}

fn number_at(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

fn title_case_label(key: &str) -> String {
    match key {
        "gpu" => "VRAM".to_string(),
        "vram" => "GPU".to_string(),
        "speakingStyle" => "Speaking style".to_string(),
        "otherName" => "Other person\u{2019}s name".to_string(),
        "responseLength" => "Response length".to_string(),
        "socialStyle" => "Introversion / extroversion".to_string(),
        "autoMemory" => "Automatic memory".to_string(),
        "confirmMemory" => "Confirm memory before saving".to_string(),
        "guidanceScale" => "Reference guidance".to_string(),
        "backchannel" => "Native backchannel frequency".to_string(),
        other => {
            let mut out = String::new();
            for (index, character) in other.chars().enumerate() {
                if index == 0 {
                    out.extend(character.to_uppercase());
                } else if character.is_uppercase() {
                    out.push(' ');
                    out.push(character);
                } else {
                    out.push(character);
                }
            }
            out
        }
    }
}

pub fn label(key: &str) -> String {
    title_case_label(key)
}

pub fn gb(bytes: f64) -> String {
    let bytes = if bytes.is_finite() { bytes.max(0.0) } else { 0.0 };
    if bytes >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", bytes / (1024.0 * 1024.0 * 1024.0))
    } else {
        let megabytes = (bytes / (1024.0 * 1024.0)).round().max(1.0);
        format!("{megabytes} MB")
    }
}

fn number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn iso_minute(milliseconds: i64) -> String {
    let seconds = milliseconds.div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let remainder = seconds.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days, for UTC timestamps without chrono.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}",
        y,
        m,
        d,
        remainder / 3600,
        (remainder % 3600) / 60
    )
}

// ---------------------------------------------------------------------------
// Components V2 renderer (port of `src/ui.js`)
// ---------------------------------------------------------------------------

const MAX_TEXT: usize = 3900;
const MAX_COMPONENTS: usize = 40;

fn text_component(content: impl Into<String>) -> Value {
    json!({"type": 10, "content": content.into()})
}

fn separator_component() -> Value {
    json!({"type": 14, "divider": true, "spacing": 1})
}

fn component_size(component: &Value) -> usize {
    if component.get("type").and_then(Value::as_u64) == Some(1) {
        1 + component
            .get("components")
            .and_then(Value::as_array)
            .map(|components| components.len())
            .unwrap_or(0)
    } else {
        1
    }
}

/// Render a page view and its controls into one Components V2 container.
///
/// `files` is the attachment list, used for media-gallery entries; only the
/// `name` field is needed for the URL.
pub fn render(view: &Value, controls: &[Value], files: &[Value], note: &str) -> Value {
    let title = view
        .get("title")
        .filter(|value| truthy(value))
        .map(|value| cut_value(Some(value), 250))
        .unwrap_or_default();
    let description = cut(&string_at(view, "description"), 3500);
    let fields: Vec<Value> = view
        .get("fields")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .take(12)
        .map(|field| {
            let value = field.get("value").cloned().unwrap_or(Value::Null);
            json!({
                "name": cut(&string_at(&field, "name"), 200),
                "value": if value.is_null() { "-".to_string() } else { cut(&value_string(&value), 900) }
            })
        })
        .collect();

    let mut blocks: Vec<Value> = Vec::new();
    for item in controls {
        if let Value::String(section) = item {
            let section = cut(section, 200);
            if !section.is_empty() {
                blocks.push(text_component(section));
            }
            continue;
        }
        let Some(components) = item.get("components").and_then(Value::as_array) else {
            continue;
        };
        if components.is_empty() {
            continue;
        }
        for component in components {
            if component.get("type").and_then(Value::as_u64) == Some(10) {
                blocks.push(component.clone());
            }
        }
        let rest: Vec<Value> = components
            .iter()
            .filter(|component| component.get("type").and_then(Value::as_u64) != Some(10))
            .cloned()
            .collect();
        for select in rest
            .iter()
            .filter(|component| component.get("type").and_then(Value::as_u64) == Some(3))
        {
            blocks.push(json!({"type": 1, "components": [select.clone()]}));
        }
        let others: Vec<Value> = rest
            .into_iter()
            .filter(|component| component.get("type").and_then(Value::as_u64) != Some(3))
            .collect();
        for chunk in others.chunks(5) {
            blocks.push(json!({"type": 1, "components": chunk.to_vec()}));
        }
    }
    for file in files.iter().take(4) {
        let name = cut(&string_at(file, "name"), 100);
        let name = if name.is_empty() { "file".to_string() } else { name };
        blocks.push(json!({"type": 13, "file": {"url": format!("attachment://{name}")}}));
    }

    let reserve: usize = if blocks.is_empty() {
        0
    } else {
        1 + blocks.iter().map(component_size).sum::<usize>()
    };
    let mut children: Vec<Value> = Vec::new();
    let mut text_left = MAX_TEXT;
    let mut head_left = MAX_COMPONENTS.saturating_sub(1 + reserve);
    let mut push = |content: String, children: &mut Vec<Value>, head_left: &mut usize, text_left: &mut usize| {
        if *head_left == 0 || *text_left == 0 {
            return false;
        }
        let content = cut(&content, 4000.min(*text_left));
        if content.is_empty() {
            return false;
        }
        *text_left = text_left.saturating_sub(content.chars().count());
        *head_left = head_left.saturating_sub(1);
        children.push(text_component(content));
        true
    };

    if !note.is_empty() {
        push(cut(note, 1800), &mut children, &mut head_left, &mut text_left);
    }
    if !title.is_empty() {
        push(format!("# {title}"), &mut children, &mut head_left, &mut text_left);
        if head_left > 0 {
            children.push(separator_component());
            head_left = head_left.saturating_sub(1);
        }
    }
    if !description.is_empty() {
        push(description, &mut children, &mut head_left, &mut text_left);
    }
    let mut used_fields = 0usize;
    for field in &fields {
        let content = format!(
            "\u{200B}**{}**\n{}",
            string_at(field, "name"),
            string_at(field, "value")
        );
        if !push(content, &mut children, &mut head_left, &mut text_left) {
            break;
        }
        used_fields += 1;
        if used_fields < fields.len() && head_left > 0 {
            children.push(separator_component());
            head_left = head_left.saturating_sub(1);
        }
    }
    if !blocks.is_empty() {
        children.push(separator_component());
    }
    for block in &blocks {
        if 1 + children.len() + component_size(block) > MAX_COMPONENTS {
            break;
        }
        children.push(block.clone());
    }

    let mut payload = Map::new();
    payload.insert(
        "components".to_string(),
        json!([{"type": 17, "accent_color": ACCENT, "components": children}]),
    );
    if blocks
        .iter()
        .any(|block| block.get("type").and_then(Value::as_u64) == Some(13))
    {
        payload.insert(
            "files".to_string(),
            Value::Array(files.iter().take(4).cloned().collect()),
        );
    }
    payload.insert("allowedMentions".to_string(), json!({"parse": []}));
    Value::Object(payload)
}

pub fn render_note(content: &str) -> Value {
    render(&json!({"description": content}), &[], &[], "")
}

// ---------------------------------------------------------------------------
// Page and embed helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Page {
    pub view: Value,
    pub components: Vec<Value>,
    pub files: Vec<Value>,
    pub content: String,
}

impl Page {
    pub fn with_content(mut self, content: impl Into<String>) -> Self {
        self.content = content.into();
        self
    }
}

pub fn row(components: Vec<Value>) -> Value {
    json!({"type": 1, "components": components})
}

pub fn f(name: &str, value: impl Into<String>) -> (String, String) {
    (name.to_string(), value.into())
}

/// Build an embed-shaped view model; the renderer turns it into text displays.
pub fn embed(title: &str, description: &str, fields: Vec<(String, String)>) -> Value {
    let title = cut(title, 256);
    let description = cut(if description.is_empty() { " " } else { description }, 4000);
    let mut budget = 3700i64 - title.chars().count() as i64 - description.chars().count() as i64;
    let mut out_fields = Vec::new();
    for (name, value) in fields.into_iter().take(20) {
        let name = cut(&name, 256);
        if budget <= name.chars().count() as i64 + 1 {
            break;
        }
        let value = cut(
            if value.is_empty() { "\u{2014}" } else { &value },
            (1000i64).min(budget - name.chars().count() as i64) as usize,
        );
        budget -= (name.chars().count() + value.chars().count()) as i64;
        out_fields.push(json!({"name": name, "value": value}));
    }
    json!({
        "title": title,
        "description": description,
        "color": 0x0078_78ba,
        "fields": out_fields,
    })
}

pub fn page(view: Value, components: Vec<Value>) -> Page {
    Page {
        view,
        components,
        files: Vec::new(),
        content: String::new(),
    }
}

pub fn note(content: &str) -> Page {
    Page {
        content: cut(content, 1900),
        ..Page::default()
    }
}

pub fn json_file(name: &str, value: &Value) -> Value {
    json!({
        "name": name,
        "text": serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_string()),
    })
}

pub fn binary_file(name: &str, bytes: Vec<u8>) -> Value {
    json!({"name": name, "bytes": bytes})
}

// ---------------------------------------------------------------------------
// Interaction transport
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InteractionKind {
    #[default]
    Slash,
    Button,
    Select,
    Modal,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UploadedFile {
    pub name: String,
    pub size: u64,
    pub url: String,
}

/// Raw interaction state. Tests and the Rune bridge fill this from Discord JSON;
/// the Serenity adapter builds it from `CommandInteraction`.
#[derive(Debug, Clone, Default)]
pub struct InteractionData {
    pub kind: InteractionKind,
    pub user_id: String,
    pub guild_id: String,
    pub admin: bool,
    pub command_name: String,
    pub subcommand: String,
    pub options: Map<String, Value>,
    pub custom_id: String,
    pub values: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub uploads: Vec<UploadedFile>,
    pub permission: bool,
    pub from_message: bool,
    pub message_id: String,
    pub deferred: bool,
    pub replied: bool,
    /// Test/bridge recording only; the real adapter ignores them.
    pub calls: Vec<String>,
    pub flags: Option<u64>,
    pub response: Option<Value>,
    pub modal: Option<Value>,
}

impl InteractionData {
    pub fn option(&self, name: &str) -> Option<&Value> {
        self.options.get(name).filter(|value| !value.is_null())
    }

    pub fn option_string(&self, name: &str) -> Option<String> {
        self.option(name).map(value_string)
    }

    pub fn option_i64(&self, name: &str) -> Option<i64> {
        self.option(name).and_then(Value::as_i64)
    }

    pub fn option_bool(&self, name: &str) -> Option<bool> {
        self.option(name).and_then(Value::as_bool)
    }

    pub fn attachment(&self, name: &str) -> Option<UploadedFile> {
        let value = self.option(name)?;
        Some(UploadedFile {
            name: string_at(value, "name"),
            size: value.get("size").and_then(Value::as_u64).unwrap_or(0),
            url: string_at(value, "url"),
        })
    }

    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.get(name).map(String::as_str)
    }
}

/// Transport used by the page layer. All methods receive the already-rendered
/// Components V2 payload; adapters only translate it to their Discord client.
#[async_trait]
pub trait Interaction: Send {
    fn data(&self) -> &InteractionData;
    fn data_mut(&mut self) -> &mut InteractionData;

    async fn reply(&mut self, payload: Value, ephemeral: bool) -> Result<()>;
    async fn defer_reply(&mut self, ephemeral: bool) -> Result<()>;
    async fn update(&mut self, payload: Value) -> Result<()>;
    async fn defer_update(&mut self) -> Result<()>;
    async fn edit_reply(&mut self, payload: Value) -> Result<()>;
    async fn show_modal(&mut self, modal: Value) -> Result<()>;
}

/// Recording transport for tests and for the bridge's dry-run mode.
#[derive(Debug, Clone, Default)]
pub struct MemoryInteraction {
    data: InteractionData,
}

impl MemoryInteraction {
    pub fn new(data: InteractionData) -> Self {
        Self { data }
    }

    pub fn raw_response(&self) -> Option<&Value> {
        self.data.response.as_ref()
    }
}

fn ensure_unanswered(replied: bool, deferred: bool, call: &str) -> Result<()> {
    if replied || deferred {
        return fail(format!("{call} was already answered."));
    }
    Ok(())
}

#[async_trait]
impl Interaction for MemoryInteraction {
    fn data(&self) -> &InteractionData {
        &self.data
    }

    fn data_mut(&mut self) -> &mut InteractionData {
        &mut self.data
    }

    async fn reply(&mut self, mut payload: Value, ephemeral: bool) -> Result<()> {
        self.data.calls.push("reply".to_string());
        ensure_unanswered(self.data.replied, self.data.deferred, "reply")?;
        if ephemeral {
            self.data.flags = Some(EPHEMERAL);
            if let Some(object) = payload.as_object_mut() {
                object.insert(
                    "flags".to_string(),
                    Value::from(EPHEMERAL | IS_COMPONENTS_V2),
                );
            }
        }
        self.data.replied = true;
        self.data.response = Some(payload);
        Ok(())
    }

    async fn defer_reply(&mut self, ephemeral: bool) -> Result<()> {
        self.data.calls.push("deferReply".to_string());
        ensure_unanswered(self.data.replied, self.data.deferred, "deferReply")?;
        self.data.deferred = true;
        if ephemeral {
            self.data.flags = Some(EPHEMERAL);
        }
        Ok(())
    }

    async fn update(&mut self, mut payload: Value) -> Result<()> {
        self.data.calls.push("update".to_string());
        ensure_unanswered(self.data.replied, self.data.deferred, "update")?;
        if let Some(object) = payload.as_object_mut() {
            object.insert("attachments".to_string(), Value::Array(Vec::new()));
        }
        self.data.replied = true;
        self.data.response = Some(payload);
        Ok(())
    }

    async fn defer_update(&mut self) -> Result<()> {
        self.data.calls.push("deferUpdate".to_string());
        ensure_unanswered(self.data.replied, self.data.deferred, "deferUpdate")?;
        self.data.deferred = true;
        Ok(())
    }

    async fn edit_reply(&mut self, mut payload: Value) -> Result<()> {
        self.data.calls.push("editReply".to_string());
        ensure(
            self.data.replied || self.data.deferred,
            "Interaction has not been acknowledged.",
        )?;
        if let Some(object) = payload.as_object_mut() {
            object.insert("attachments".to_string(), Value::Array(Vec::new()));
            object.insert("flags".to_string(), Value::from(IS_COMPONENTS_V2));
        }
        self.data.response = Some(payload);
        Ok(())
    }

    async fn show_modal(&mut self, modal: Value) -> Result<()> {
        self.data.calls.push("showModal".to_string());
        ensure_unanswered(self.data.replied, self.data.deferred, "showModal")?;
        self.data.modal = Some(modal);
        self.data.replied = true;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Stateless routes
// ---------------------------------------------------------------------------

const ROUTES: [&str; 68] = [
    "dashboard",
    "voiceStudio",
    "voiceManage",
    "profiles",
    "personality",
    "memories",
    "settings",
    "modelStudio",
    "modelDetail",
    "modelCompare",
    "diagnostics",
    "detail",
    "memoryDetail",
    "memoryStatsPage",
    "memoryContext",
    "memoryPeople",
    "coreMemoriesPage",
    "categories",
    "memoryBriefPage",
    "memoryCandidates",
    "weakMemories",
    "moodEditor",
    "bondPage",
    "friendBriefPage",
    "personalityHistory",
    "relatedMemories",
    "compare",
    "previewActiveVoice",
    "previewProfile",
    "manageProfiles",
    "modelActiveDetails",
    "exportPersonalBackup",
    "exportMemories",
    "activateProfile",
    "memoryReflect",
    "memoryConsolidate",
    "retrievalTest",
    "clearMemories",
    "callAction",
    "callJoin",
    "voiceUploadModal",
    "confirmVoicePreview",
    "modelRemove",
    "modelFallback",
    "modelAction",
    "memoriesPage",
    "acceptProposal",
    "rejectProposal",
    "acceptCandidate",
    "rejectCandidate",
    "togglePin",
    "toggleShare",
    "toggleAutoMemory",
    "toggleConfirmMemory",
    "createCharacterModal",
    "importCharacterModal",
    "addMemoryModal",
    "searchMemoriesModal",
    "clearMemoryModal",
    "editMemoryModal",
    "runAction",
    "confirmClearLearned",
    "confirmPruneLearned",
    "confirmResetBond",
    "clearEverything",
    "consolidateMemories",
    "exportPersonalBackupAlias",
    "importHelp",
];

const SELECTABLE: [&str; 20] = [
    "detail",
    "activateVoice",
    "profileAction",
    "editFieldModal",
    "restoreVersionConfirm",
    "pickCompare",
    "setAdaptationMode",
    "editStableModal",
    "personalityPreset",
    "learnedTrait",
    "proposal",
    "setMemoryLimit",
    "setMemoryChars",
    "memoryDetail",
    "openPerson",
    "confirmRestorePersonality",
    "memoryCandidate",
    "browseCategory",
    "settings",
    "modelPick",
];

const CONFIRMABLE: [&str; 8] = [
    "clearLearned",
    "pruneLearned",
    "forgetMemory",
    "applyPreset",
    "restorePersonality",
    "clearMemorySelection",
    "clearEverything",
    "consolidateMemories",
];

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        let keep = byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(byte);
        if keep {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn encode_route(prefix: &str, allow: &[&str], method: &str, args: &[Value]) -> Option<String> {
    if !allow.contains(&method) || args.len() > 4 {
        return None;
    }
    let mut encoded = Vec::new();
    for arg in args {
        match arg {
            Value::String(_) | Value::Number(_) | Value::Bool(_) => {}
            _ => return None,
        }
        let text = serde_json::to_string(arg).ok()?;
        if text.chars().count() > 40 {
            return None;
        }
        encoded.push(percent_encode(&text));
    }
    let id = if encoded.is_empty() {
        format!("{prefix}{method}")
    } else {
        format!("{prefix}{method}:{}", encoded.join(":"))
    };
    if id.chars().count() <= 100 {
        Some(id)
    } else {
        None
    }
}

fn decode_route(prefix: &str, allow: &[&str], id: &str) -> Option<(String, Vec<Value>)> {
    let rest = id.strip_prefix(prefix)?;
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.is_empty() || !allow.contains(&parts[0]) {
        return None;
    }
    let mut args = Vec::new();
    for part in parts.iter().skip(1) {
        let decoded = percent_decode(part)?;
        let value: Value = serde_json::from_str(&decoded).ok()?;
        match &value {
            Value::String(value) if value.chars().count() <= 40 => {}
            Value::Number(_) | Value::Bool(_) => {}
            _ => return None,
        }
        args.push(value);
    }
    if args.len() > 4 {
        return None;
    }
    Some((parts[0].to_string(), args))
}

#[derive(Debug, Clone)]
struct ActionSpec {
    method: String,
    args: Vec<Value>,
    select: bool,
}

impl ActionSpec {
    fn new(method: &str, args: Vec<Value>) -> Self {
        Self {
            method: method.to_string(),
            args,
            select: false,
        }
    }

    fn select(method: &str, args: Vec<Value>) -> Self {
        Self {
            method: method.to_string(),
            args,
            select: true,
        }
    }
}

#[derive(Debug, Clone)]
struct ActionEntry {
    user: String,
    guild: String,
    group: String,
    spec: ActionSpec,
    expires: i64,
}

// ---------------------------------------------------------------------------
// Runtime callback surface
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ChangeRequest {
    pub scope: String,
    pub guild_id: String,
    pub user_id: String,
    pub domain: String,
    pub snapshot: Value,
}

#[derive(Debug, Clone)]
pub struct PreviewRequest {
    pub guild_id: String,
    pub user_id: String,
    pub character: Value,
    pub personality: Value,
    pub voice: Value,
    pub reference: Vec<u8>,
    pub seconds: u32,
    pub play_in_channel: bool,
    pub bot_name: String,
}

#[derive(Debug, Clone)]
pub struct PreviewAudio {
    pub wav: Vec<u8>,
    pub played: bool,
}

#[async_trait]
pub trait ModelApi: Send + Sync {
    async fn list(&self) -> Result<Vec<Value>>;
    async fn current(&self) -> Result<Value>;
    async fn install(&self, id: &str) -> Result<Value>;
    async fn activate(&self, id: &str, force: bool) -> Result<Value>;
    async fn remove(&self, id: &str) -> Result<()>;
    async fn benchmark(&self, id: &str, request: &Value) -> Result<Value>;
    async fn set_auto_degrade(&self, on: bool) -> Result<()>;
}

#[async_trait]
pub trait StudioRuntime: Send + Sync {
    fn live_voice(&self) -> bool {
        false
    }
    fn supports_join_call(&self) -> bool {
        false
    }
    fn supports_preview(&self) -> bool {
        false
    }
    fn server_name(&self, _guild_id: &str) -> Option<String> {
        None
    }
    fn language_mode(&self) -> String {
        "auto".to_string()
    }
    fn voice_mode(&self) -> String {
        "duplex".to_string()
    }
    fn haru_ready(&self) -> Option<bool> {
        None
    }
    async fn status(&self, _guild_id: &str, _user_id: &str) -> Value {
        json!({})
    }
    async fn changed(&self, _request: ChangeRequest) -> Result<Option<bool>> {
        Ok(None)
    }
    async fn preview(&self, _request: PreviewRequest) -> Result<Option<PreviewAudio>> {
        Ok(None)
    }
    async fn can_play_in_voice(&self) -> bool {
        false
    }
    async fn join_call(&self, _guild_id: &str, _user_id: &str) -> Result<String> {
        fail("Live voice is not connected to this bot runtime.")
    }
    async fn leave_call(&self, _guild_id: &str, _user_id: &str) -> Result<String> {
        fail("Live voice is not connected to this bot runtime.")
    }
    fn reset_participation(&self, _guild_id: &str, _user_id: &str) {}
    fn models(&self) -> Option<Arc<dyn ModelApi>> {
        None
    }
    async fn setting_descriptors(&self, _guild_id: &str, _user_id: &str) -> Value {
        json!({})
    }
    async fn plan_setting(&self, _request: &Value) -> Result<Value> {
        fail("Runtime cannot change this setting safely.")
    }
    async fn apply_setting(&self, _request: &Value) -> Result<Value> {
        fail("Runtime cannot change this setting safely.")
    }
}

#[derive(Debug, Default)]
pub struct NullRuntime;

#[async_trait]
impl StudioRuntime for NullRuntime {}

pub type OperatorCheck = Arc<dyn Fn(&str) -> bool + Send + Sync>;
pub type StudioLog = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Clone)]
pub struct StudioOptions {
    pub runtime: Option<Arc<dyn StudioRuntime>>,
    pub audio: Option<AudioFiles>,
    pub is_operator: Option<OperatorCheck>,
    pub log: Option<StudioLog>,
    pub live_stats: bool,
    pub live_interval: u64,
}

impl Default for StudioOptions {
    fn default() -> Self {
        Self {
            runtime: None,
            audio: None,
            is_operator: None,
            log: None,
            live_stats: false,
            live_interval: 15_000,
        }
    }
}

#[derive(Clone)]
struct CallContext {
    user: String,
    guild: String,
    scope: String,
    admin: bool,
    operator: bool,
    from_message: bool,
    group: String,
    source_group: Option<String>,
    authorized: bool,
}

pub struct Studio {
    pub data_dir: PathBuf,
    pub store: Store,
    pub audio: AudioFiles,
    pub runtime: Arc<dyn StudioRuntime>,
    pub is_operator: OperatorCheck,
    pub log: StudioLog,
    pub live_stats: bool,
    pub live_interval: u64,
    actions: HashMap<String, ActionEntry>,
    action_order: Vec<String>,
    busy: HashSet<String>,
    page_busy: HashSet<String>,
}

struct Ctx<'a> {
    i: &'a mut dyn Interaction,
    c: CallContext,
}

impl Studio {
    pub fn new(data_dir: impl AsRef<Path>, options: StudioOptions) -> Result<Self> {
        let data_dir = data_dir.as_ref().to_path_buf();
        ensure(!data_dir.as_os_str().is_empty(), "A persistent data directory is required.")?;
        let store = Store::new(&data_dir)?;
        let audio = options
            .audio
            .unwrap_or_else(|| AudioFiles::new(data_dir.join("voices")));
        let runtime = options.runtime.unwrap_or_else(|| Arc::new(NullRuntime));
        let log = options.log.unwrap_or_else(|| Arc::new(|_| {}));
        let is_operator = options.is_operator.unwrap_or_else(|| Arc::new(|_| false));
        Ok(Self {
            data_dir,
            store,
            audio,
            runtime,
            is_operator,
            log,
            live_stats: options.live_stats,
            live_interval: options.live_interval,
            actions: HashMap::new(),
            action_order: Vec::new(),
            busy: HashSet::new(),
            page_busy: HashSet::new(),
        })
    }

    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self> {
        Self::new(data_dir, StudioOptions::default())
    }

    pub fn close(self) {
        self.store.close();
    }

    fn context(&self, data: &InteractionData) -> CallContext {
        CallContext {
            user: data.user_id.clone(),
            guild: data.guild_id.clone(),
            scope: scope(&data.guild_id, &data.user_id),
            admin: data.admin,
            operator: (self.is_operator)(&data.user_id),
            from_message: data.from_message,
            group: uuid::Uuid::new_v4().simple().to_string(),
            source_group: None,
            authorized: false,
        }
    }

    // -- action bookkeeping ------------------------------------------------

    fn register(&mut self, c: &CallContext, spec: ActionSpec) -> String {
        let now = brain::now_ms();
        self.prune_actions(now);
        while self.actions.len() >= 2000 {
            if let Some(oldest) = self.action_order.first().cloned() {
                self.action_order.remove(0);
                self.actions.remove(&oldest);
            } else {
                break;
            }
        }
        let id = format!("hst:{}", uuid::Uuid::new_v4().simple());
        self.actions.insert(
            id.clone(),
            ActionEntry {
                user: c.user.clone(),
                guild: c.guild.clone(),
                group: c.group.clone(),
                spec,
                expires: now + 10 * 60 * 1000,
            },
        );
        self.action_order.push(id.clone());
        id
    }

    fn prune_actions(&mut self, now: i64) {
        let expired: Vec<String> = self
            .actions
            .iter()
            .filter(|(_, entry)| entry.expires < now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &expired {
            self.actions.remove(id);
        }
        self.action_order.retain(|id| self.actions.contains_key(id));
    }

    fn invalidate(&mut self, group: Option<&str>) {
        let Some(group) = group else { return };
        let ids: Vec<String> = self
            .actions
            .iter()
            .filter(|(_, entry)| entry.group == group)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            self.actions.remove(id);
        }
        self.action_order.retain(|id| self.actions.contains_key(id));
    }

    fn button_route(&mut self, c: &CallContext, title: &str, method: &str, args: Vec<Value>, style: u64) -> Value {
        if let Some(id) = encode_route("hst:r:", &ROUTES, method, &args) {
            json!({"type": 2, "style": style, "label": cut(title, 80), "custom_id": id})
        } else {
            self.button_action(c, title, ActionSpec::new(method, args), style)
        }
    }

    fn button_action(
        &mut self,
        c: &CallContext,
        title: &str,
        spec: ActionSpec,
        style: u64,
    ) -> Value {
        let id = self.register(c, spec);
        json!({"type": 2, "style": style, "label": cut(title, 80), "custom_id": id})
    }

    fn select_route(
        &mut self,
        c: &CallContext,
        placeholder: &str,
        items: &[Value],
        method: &str,
        args: Vec<Value>,
    ) -> Result<Value> {
        self.select(c, placeholder, items, ActionSpec::select(method, args), true)
    }

    fn select_action(
        &mut self,
        c: &CallContext,
        placeholder: &str,
        items: &[Value],
        spec: ActionSpec,
    ) -> Result<Value> {
        self.select(c, placeholder, items, spec, false)
    }

    fn select(
        &mut self,
        c: &CallContext,
        placeholder: &str,
        items: &[Value],
        spec: ActionSpec,
        routed: bool,
    ) -> Result<Value> {
        ensure(!items.is_empty() && items.len() <= 25, "Invalid menu.")?;
        let custom_id = if routed {
            encode_route("hst:s:", &SELECTABLE, &spec.method, &spec.args)
                .unwrap_or_else(|| self.register(c, spec.clone()))
        } else {
            self.register(c, spec)
        };
        let options: Vec<Value> = items
            .iter()
            .map(|item| {
                let mut option = Map::new();
                option.insert("label".to_string(), Value::from(cut(&string_at(item, "label"), 100)));
                option.insert("value".to_string(), item.get("value").cloned().unwrap_or(Value::Null));
                if let Some(description) = item.get("description").filter(|value| truthy(value)) {
                    option.insert(
                        "description".to_string(),
                        Value::from(cut(&value_string(description), 100)),
                    );
                }
                if item.get("default").and_then(Value::as_bool) == Some(true) {
                    option.insert("default".to_string(), Value::Bool(true));
                }
                Value::Object(option)
            })
            .collect();
        Ok(json!({
            "type": 3,
            "custom_id": custom_id,
            "placeholder": cut(placeholder, 150),
            "min_values": 1,
            "max_values": 1,
            "options": options,
        }))
    }

    fn nav(&mut self, c: &CallContext) -> Value {
        row(vec![self.button_route(c, "Dashboard", "dashboard", vec![], 2)])
    }

    fn recovery_nav(&mut self, c: &CallContext) -> Value {
        row(vec![
            self.button_route(c, "Dashboard", "dashboard", vec![], 2),
            self.button_route(c, "Voice Studio", "voiceStudio", vec![], 2),
        ])
    }

    // -- send / defer ------------------------------------------------------

    async fn send(&mut self, ctx: &mut Ctx<'_>, page: Page) -> Result<()> {
        let view = if page.view.is_object()
            && !page.view.as_object().is_some_and(|object| object.is_empty())
        {
            page.view
        } else if !page.content.is_empty() {
            json!({"description": page.content})
        } else {
            json!({})
        };
        let note_text = if view.get("title").is_some() && !page.content.is_empty() {
            page.content.clone()
        } else {
            String::new()
        };
        let controls = if page.components.is_empty() {
            vec![self.recovery_nav(&ctx.c)]
        } else {
            page.components
        };
        let payload = render(&view, &controls, &page.files, &note_text);
        let deferred = ctx.i.data().deferred;
        let replied = ctx.i.data().replied;
        let from_message = ctx.c.from_message;
        if deferred || replied {
            ctx.i.edit_reply(payload).await?;
        } else if from_message {
            ctx.i.update(payload).await?;
        } else {
            ctx.i.reply(payload, true).await?;
        }
        self.invalidate(ctx.c.source_group.as_deref());
        ctx.c.source_group = None;
        Ok(())
    }

    async fn defer(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !ctx.i.data().deferred && !ctx.i.data().replied {
            if ctx.c.from_message {
                ctx.i.defer_update().await?;
            } else {
                ctx.i.defer_reply(true).await?;
            }
        }
        Ok(())
    }

    async fn changed(&mut self, ctx: &mut Ctx<'_>, domain: &str) -> Result<String> {
        self.defer(ctx).await?;
        let snapshot = self.store.snapshot(&ctx.c.scope)?;
        let request = ChangeRequest {
            scope: ctx.c.scope.clone(),
            guild_id: ctx.c.guild.clone(),
            user_id: ctx.c.user.clone(),
            domain: domain.to_string(),
            snapshot,
        };
        match self.runtime.changed(request).await {
            Ok(None) => Ok("Saved. Applied on the next session after host integration.".to_string()),
            Ok(Some(true)) => Ok("Saved and applied.".to_string()),
            Ok(Some(false)) => Ok("Saved; runtime application pending (next session or reload).".to_string()),
            Err(error) => {
                (self.log)(json!({
                    "event": "studio-error",
                    "type": "RuntimeError",
                    "message": cut(error.message(), 300),
                    "command": domain,
                }));
                Ok("Saved; the runtime could not apply the change. Reopen or restart the session.".to_string())
            }
        }
    }

    async fn locked<T>(
        &mut self,
        key: &str,
        run: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        ensure(
            !self.busy.contains(key),
            "An operation is already in progress. Try again shortly.",
        )?;
        self.busy.insert(key.to_string());
        let result = run.await;
        self.busy.remove(key);
        result
    }
    // -- command surface ---------------------------------------------------

    /// The seven guild commands from `studio.js`.
    pub fn commands() -> Vec<serenity::all::CreateCommand> {
        use serenity::all::{CommandOptionType, CreateCommand, CreateCommandOption};
        let string = |name: &str, description: &str, required: bool| {
            CreateCommandOption::new(CommandOptionType::String, name, description)
                .required(required)
        };
        let choice = |name: &str, description: &str, values: &[&str], required: bool| {
            let mut option =
                CreateCommandOption::new(CommandOptionType::String, name, description)
                    .required(required);
            for value in values {
                option = option.add_string_choice(*value, *value);
            }
            option
        };
        let attachment = |name: &str, description: &str, required: bool| {
            CreateCommandOption::new(CommandOptionType::Attachment, name, description)
                .required(required)
        };
        let boolean = |name: &str, description: &str, required: bool| {
            CreateCommandOption::new(CommandOptionType::Boolean, name, description)
                .required(required)
        };
        let integer = |name: &str, description: &str, min: i64, max: i64, required: bool| {
            CreateCommandOption::new(CommandOptionType::Integer, name, description)
                .min_int_value(min.max(0) as u64)
                .max_int_value(max.max(0) as u64)
                .required(required)
        };

        vec![
            CreateCommand::new("dashboard")
                .description("Companion Dashboard")
                .add_option(attachment(
                    "restore",
                    "Restore a personal backup JSON attachment",
                    false,
                )),
            CreateCommand::new("character")
                .description("Character Studio")
                .add_option(attachment(
                    "import_file",
                    "Import an exported character JSON attachment",
                    false,
                )),
            CreateCommand::new("personality")
                .description("Personality Studio")
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "studio",
                    "Open Personality Studio",
                ))
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "preset",
                        "Apply a personality preset",
                    )
                    .add_sub_option(choice(
                        "preset",
                        "Stable starting point; voice and memory stay unchanged",
                        &["warm", "tsundere", "chaotic", "calm", "mentor"],
                        true,
                    )),
                )
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "mode",
                        "Choose how learned behavior is proposed",
                    )
                    .add_sub_option(choice(
                        "mode",
                        "Manual never adapts; adaptive needs 3 observations; hybrid 5",
                        &["manual", "adaptive", "hybrid"],
                        true,
                    )),
                )
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "mood",
                        "Set or clear the current mood",
                    )
                    .add_sub_option(string("label", "Short label; leave empty to clear", false))
                    .add_sub_option(string("note", "Optional detail", false))
                    .add_sub_option(integer("energy", "Energy 0-100", 0, 100, false))
                    .add_sub_option(integer("warmth", "Warmth 0-100", 0, 100, false)),
                )
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "bond",
                        "View or reset your bond and manage banter across all servers on this Kiku installation.",
                    )
                    .add_sub_option(
                        CreateCommandOption::new(
                            CommandOptionType::String,
                            "action",
                            "Bond action",
                        )
                        .add_string_choice("Show", "show")
                        .add_string_choice("Reset across all servers", "reset"),
                    ),
                ),
            CreateCommand::new("settings").description("Companion Settings"),
            CreateCommand::new("voice")
                .description("Voice Studio")
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "studio",
                    "Open Voice Studio",
                ))
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "upload",
                        "Create a voice from a reference recording",
                    )
                    .add_sub_option(attachment(
                        "audio",
                        "WAV, MP3, FLAC, M4A, Ogg, WMA, WebM and more \u{00b7} Audio only",
                        true,
                    ))
                    .add_sub_option(boolean(
                        "permission",
                        "I have permission and the recording contains one speaker",
                        true,
                    ))
                    .add_sub_option(string("name", "Name for this voice", false)),
                )
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "preview",
                        "Preview the active voice",
                    )
                    .add_sub_option(boolean(
                        "channel",
                        "Play in your current voice channel (audible to others)",
                        false,
                    )),
                )
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "compare",
                    "Compare two saved voice profiles",
                ))
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "describe",
                    "Save a voice design description (metadata, not voice synthesis)",
                ))
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "import",
                        "Import voice metadata with a newly authorized audio file",
                    )
                    .add_sub_option(attachment(
                        "configuration",
                        "Exported voice JSON file",
                        true,
                    ))
                    .add_sub_option(attachment(
                        "audio",
                        "Authorized reference recording",
                        true,
                    ))
                    .add_sub_option(boolean(
                        "permission",
                        "I have permission and this is one speaker",
                        true,
                    )),
                ),
            CreateCommand::new("memory")
                .description("Memory Studio")
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "studio",
                    "Open Memory Studio",
                ))
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "add",
                        "Save one private memory",
                    )
                    .add_sub_option(string("content", "What to remember", true))
                    .add_sub_option(string(
                        "category",
                        "Group such as work, food or hobby",
                        false,
                    ))
                    .add_sub_option(choice(
                        "kind",
                        "Memory type",
                        &brain::MEMORY_KINDS,
                        false,
                    ))
                    .add_sub_option(integer("importance", "Importance 1-5", 1, 5, false))
                    .add_sub_option(string(
                        "about",
                        "Name of the person this is about",
                        false,
                    ))
                    .add_sub_option(
                        CreateCommandOption::new(
                            CommandOptionType::String,
                            "visibility",
                            "Who may receive it in group calls",
                        )
                        .add_string_choice("Private (default)", "private")
                        .add_string_choice("Shared with group calls", "group"),
                    ),
                )
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "search",
                        "Search your memories",
                    )
                    .add_sub_option(string("query", "Words to match", false))
                    .add_sub_option(string("category", "Exact category", false))
                    .add_sub_option(string("about", "Only memories about this person", false)),
                )
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "review",
                    "Review pending automatic memories",
                ))
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "reflect",
                    "Find repeated patterns and propose insights",
                ))
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "consolidate",
                    "Merge near-duplicates and reflect",
                ))
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "stats",
                    "Show memory statistics",
                ))
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "settings",
                    "Memory limits, budgets and capture rules",
                ))
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "people",
                    "Browse memories grouped by person",
                ))
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "core",
                    "Pinned and always-injected memories",
                ))
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "categories",
                    "Browse memory categories",
                ))
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "briefing",
                        "Preview the context used in calls",
                    )
                    .add_sub_option(string("query", "Optional retrieval query", false))
                    .add_sub_option(string("category", "Optional category filter", false)),
                )
                .add_option(CreateCommandOption::new(
                    CommandOptionType::SubCommand,
                    "export",
                    "Export your private memories",
                ))
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "import",
                        "Import your private memories",
                    )
                    .add_sub_option(attachment("file", "Exported memory JSON file", true)),
                )
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::SubCommand,
                        "clear",
                        "Delete memories by category, about, or all",
                    )
                    .add_sub_option(string("category", "Category to clear", false))
                    .add_sub_option(string("about", "Only memories about this person", false)),
                ),
            CreateCommand::new("model")
                .description("Model Studio")
                .add_option(string(
                    "model",
                    "Model id or name; leave empty to browse",
                    false,
                )),
        ]
    }

    // -- interaction entry point -------------------------------------------

    /// Handle one slash command or component interaction. Returns `false` for
    /// interactions that do not belong to Studio.
    pub async fn handle(&mut self, interaction: &mut dyn Interaction) -> Result<bool> {
        let data = interaction.data().clone();
        let slash = data.kind == InteractionKind::Slash
            && COMMAND_NAMES.contains(&data.command_name.as_str());
        let component = matches!(
            data.kind,
            InteractionKind::Button | InteractionKind::Select | InteractionKind::Modal
        ) && data.custom_id.starts_with("hst:");
        if !slash && !component {
            return Ok(false);
        }

        let mut ctx = Ctx {
            c: self.context(&data),
            i: interaction,
        };
        let result = self.handle_core(&mut ctx).await;
        match result {
            Ok(()) => Ok(true),
            Err(error) => {
                if let Some(detail) = error.internal_detail() {
                    (self.log)(json!({
                        "event": "studio-error",
                        "type": "Error",
                        "message": cut(detail, 300),
                        "command": if data.command_name.is_empty() { data.custom_id.clone() } else { data.command_name.clone() },
                    }));
                }
                let message = error.message().to_string();
                let authorized = ctx.c.authorized;
                if authorized {
                    let _ = self.send(&mut ctx, note(&message)).await;
                } else {
                    let payload = render(&json!({"description": message}), &[], &[], "");
                    let _ = ctx.i.reply(payload, true).await;
                }
                Ok(true)
            }
        }
    }

    async fn handle_core(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let data = ctx.i.data().clone();
        if data.kind == InteractionKind::Slash {
            ctx.c.authorized = true;
            self.store.bootstrap(&ctx.c.scope)?;
            return self.handle_slash(ctx, &data).await;
        }

        if data.kind == InteractionKind::Select {
            let Some((method, mut args)) = decode_route("hst:s:", &SELECTABLE, &data.custom_id)
            else {
                return fail("This control has expired or belongs to another user. Reopen Studio with /dashboard.");
            };
            let Some(value) = data.values.first().cloned() else {
                return fail("Invalid selection.");
            };
            let group = format!(
                "select:{}",
                if data.message_id.is_empty() {
                    data.custom_id.clone()
                } else {
                    data.message_id.clone()
                }
            );
            ensure(
                !self.page_busy.contains(&group),
                "This menu is already processing an action.",
            )?;
            self.page_busy.insert(group.clone());
            ctx.c.authorized = true;
            ctx.c.source_group = None;
            self.store.bootstrap(&ctx.c.scope)?;
            args.push(Value::from(value));
            let result = self.dispatch(ctx, &method, &args, None).await;
            self.page_busy.remove(&group);
            return result;
        }

        if data.kind == InteractionKind::Button {
            if let Some((method, args)) = decode_route("hst:r:", &ROUTES, &data.custom_id) {
                let group = format!(
                    "route:{}",
                    if data.message_id.is_empty() {
                        data.custom_id.clone()
                    } else {
                        data.message_id.clone()
                    }
                );
                ensure(
                    !self.page_busy.contains(&group),
                    "This menu is already processing an action.",
                )?;
                self.page_busy.insert(group.clone());
                ctx.c.authorized = true;
                ctx.c.source_group = None;
                self.store.bootstrap(&ctx.c.scope)?;
                let result = self.dispatch(ctx, &method, &args, None).await;
                self.page_busy.remove(&group);
                return result;
            }
        }

        let action = self.actions.get(&data.custom_id).cloned();
        let Some(action) = action else {
            return fail("This control has expired or belongs to another user. Reopen Studio with /dashboard.");
        };
        ensure(
            action.expires > brain::now_ms()
                && action.user == ctx.c.user
                && action.guild == ctx.c.guild,
            "This control has expired or belongs to another user. Reopen Studio with /dashboard.",
        )?;
        ensure(
            !self.page_busy.contains(&action.group),
            "This menu is already processing an action.",
        )?;
        self.page_busy.insert(action.group.clone());
        ctx.c.source_group = Some(action.group.clone());
        ctx.c.authorized = true;
        if data.kind == InteractionKind::Modal {
            self.actions.remove(&data.custom_id);
            self.action_order.retain(|id| id != &data.custom_id);
        }
        let extra = if action.spec.select {
            Some(Value::from(
                data.values
                    .first()
                    .cloned()
                    .ok_or_else(|| UserError::new("Invalid selection."))?,
            ))
        } else {
            None
        };
        let result = self
            .dispatch(ctx, &action.spec.method, &action.spec.args, extra)
            .await;
        self.page_busy.remove(&action.group);
        result
    }

    async fn handle_slash(&mut self, ctx: &mut Ctx<'_>, data: &InteractionData) -> Result<()> {
        match data.command_name.as_str() {
            "dashboard" => {
                if let Some(attachment) = data.attachment("restore") {
                    self.defer(ctx).await?;
                    let document = self.read_json_attachment(&attachment).await?;
                    let confirm = self.confirm_page(
                        ctx,
                        "Restore personal backup",
                        "Merge imported characters and memories and restore personality and privacy settings. The current voice stays unchanged.",
                        ActionSpec::new("restore_personal_backup", vec![document]),
                        ActionSpec::new("dashboard", vec![]),
                    )?;
                    return self.send(ctx, confirm).await;
                }
                self.dashboard(ctx, "").await
            }
            "character" => {
                if let Some(attachment) = data.attachment("import_file") {
                    self.defer(ctx).await?;
                    let document = self.read_json_attachment(&attachment).await?;
                    let profile = self.store.import(&ctx.c.scope, "character", &document)?;
                    let id = string_at(&profile, "id");
                    return self.detail(ctx, "character", &id, "").await;
                }
                self.profiles(ctx, "character", 0).await
            }
            "personality" => self.personality_command(ctx, data).await,
            "settings" => self.settings(ctx, "Conversation").await,
            "memory" => self.memory_command(ctx, data).await,
            "voice" => self.voice_command(ctx, data).await,
            "model" => {
                let requested = data.option_string("model").unwrap_or_default();
                self.model_studio(ctx, &requested, "").await
            }
            _ => Ok(()),
        }
    }

    // -- dispatch ----------------------------------------------------------

    async fn dispatch(
        &mut self,
        ctx: &mut Ctx<'_>,
        method: &str,
        args: &[Value],
        extra: Option<Value>,
    ) -> Result<()> {
        let arg_str = |index: usize| -> String {
            args.get(index).map(value_string).unwrap_or_default()
        };
        let arg_i64 = |index: usize| -> i64 {
            args.get(index).and_then(Value::as_i64).unwrap_or(0)
        };
        let arg_bool = |index: usize| -> bool {
            args.get(index).and_then(Value::as_bool).unwrap_or(false)
        };
        let extra_string = || value_string(extra.as_ref().unwrap_or(&Value::Null));
        match method {
            "dashboard" => self.dashboard(ctx, "").await,
            "voiceStudio" => self.voice_studio(ctx, 0, "").await,
            "voiceManage" => self.voice_manage(ctx, 0).await,
            "profiles" => self.profiles(ctx, &arg_str(0), arg_i64(1) as usize).await,
            "personality" => self.personality(ctx, &arg_str(0)).await,
            "memories" => self.memories_page(ctx, 0, "", "", "").await,
            "settings" => {
                let category = extra
                    .as_ref()
                    .map(value_string)
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| "Conversation".to_string());
                self.settings(ctx, &category).await
            }
            "modelStudio" => self.model_studio(ctx, "", "").await,
            "modelDetail" => self.model_detail(ctx, &arg_str(0)).await,
            "modelCompare" => self.model_compare(ctx).await,
            "diagnostics" => self.diagnostics(ctx).await,
            "detail" => self.detail(ctx, &arg_str(0), &arg_str(1), "").await,
            "memoryDetail" => self.memory_detail(ctx, &arg_str(0), "").await,
            "memoryStatsPage" => self.memory_stats_page(ctx, &arg_str(0)).await,
            "memoryContext" => self.memory_context(ctx).await,
            "memoryPeople" => self.memory_people(ctx).await,
            "coreMemoriesPage" => self.core_memories_page(ctx).await,
            "categories" => self.categories(ctx).await,
            "memoryBriefPage" => self.memory_brief_page(ctx, &arg_str(0), &arg_str(1)).await,
            "memoryCandidates" => self.memory_candidates(ctx).await,
            "weakMemories" => self.weak_memories(ctx).await,
            "moodEditor" => self.mood_editor(ctx).await,
            "bondPage" => self.bond_page(ctx).await,
            "friendBriefPage" => self.friend_brief_page(ctx).await,
            "personalityHistory" => self.personality_history(ctx).await,
            "relatedMemories" => self.related_memories(ctx, &arg_str(0)).await,
            "compare" => self.compare(ctx, "").await,
            "previewActiveVoice" => self.preview_active_voice(ctx).await,
            "previewProfile" => self.preview_profile(ctx, &arg_str(0), &arg_str(1)).await,
            "manageProfiles" => self.manage_profiles(ctx, &arg_str(0)).await,
            "modelActiveDetails" => self.model_active_details(ctx).await,
            "exportPersonalBackup" => self.export_personal_backup(ctx).await,
            "exportMemories" => self.export_memories(ctx).await,
            "activateProfile" => self.activate_profile(ctx, &arg_str(0), &arg_str(1)).await,
            "memoryReflect" => self.memory_reflect(ctx).await,
            "memoryConsolidate" => self.memory_consolidate(ctx).await,
            "retrievalTest" => self.retrieval_test(ctx, &arg_str(0), &arg_str(1)).await,
            "clearMemories" => self.clear_memories(ctx, &arg_str(0), &arg_str(1)).await,
            "callAction" => self.call_action(ctx, &arg_str(0)).await,
            "callJoin" => self.call_join(ctx).await,
            "voiceUploadModal" => self.voice_upload_modal(ctx).await,
            "confirmVoicePreview" => self.confirm_voice_preview(ctx).await,
            "modelRemove" => self.model_remove(ctx).await,
            "modelFallback" => self.model_fallback(ctx, arg_bool(0)).await,
            "modelAction" => self.model_action(ctx, &arg_str(0), &arg_str(1)).await,
            "memoriesPage" => {
                self.memories_page(
                    ctx,
                    arg_i64(0) as usize,
                    &arg_str(1),
                    &arg_str(2),
                    &arg_str(3),
                )
                .await
            }
            "acceptProposal" => self.accept_proposal(ctx, &arg_str(0)).await,
            "rejectProposal" => self.reject_proposal(ctx, &arg_str(0)).await,
            "acceptCandidate" => self.accept_candidate(ctx, &arg_str(0)).await,
            "rejectCandidate" => self.reject_candidate(ctx, &arg_str(0)).await,
            "togglePin" => self.toggle_pin(ctx, &arg_str(0)).await,
            "toggleShare" => self.toggle_share(ctx, &arg_str(0)).await,
            "toggleAutoMemory" => self.toggle_auto_memory(ctx).await,
            "toggleConfirmMemory" => self.toggle_confirm_memory(ctx).await,
            "createCharacterModal" => self.create_character_modal(ctx, &arg_str(0)).await,
            "importCharacterModal" => self.import_character_modal(ctx, &arg_str(0)).await,
            "addMemoryModal" => self.add_memory_modal(ctx).await,
            "searchMemoriesModal" => self.search_memories_modal(ctx).await,
            "clearMemoryModal" => self.clear_memory_modal(ctx).await,
            "editMemoryModal" => self.edit_memory_modal(ctx, &arg_str(0)).await,
            "runAction" => {
                ensure(
                    CONFIRMABLE.contains(&arg_str(0).as_str()),
                    "This action is no longer available.",
                )?;
                let rest = args.get(1..).unwrap_or(&[]);
                self.run_action(ctx, &arg_str(0), rest).await
            }
            "confirmClearLearned" => self.confirm_clear_learned(ctx).await,
            "confirmPruneLearned" => self.confirm_prune_learned(ctx).await,
            "confirmResetBond" => self.confirm_reset_bond(ctx).await,
            "clearEverything" => self.clear_everything(ctx).await,
            "consolidateMemories" => self.consolidate_memories(ctx).await,
            "importHelp" => self.import_help(ctx, arg_i64(0) as usize).await,
            "activateVoice" => {
                let offset = arg_i64(0) as usize;
                self.activate_voice(ctx, offset, &extra_string()).await
            }
            "profileAction" => {
                self.profile_action(ctx, &arg_str(0), &arg_str(1), &extra_string())
                    .await
            }
            "editFieldModal" => {
                self.edit_field_modal(ctx, &arg_str(0), &arg_str(1), &extra_string())
                    .await
            }
            "restoreVersionConfirm" => {
                self.restore_version_confirm(ctx, &arg_str(0), &arg_str(1), &extra_string())
                    .await
            }
            "pickCompare" => self.pick_compare(ctx, &arg_str(0), &extra_string()).await,
            "setAdaptationMode" => self.set_adaptation_mode(ctx, &extra_string()).await,
            "editStableModal" => self.edit_stable_modal(ctx, &extra_string()).await,
            "personalityPreset" => self.personality_preset(ctx, &extra_string()).await,
            "learnedTrait" => self.learned_trait(ctx, &extra_string()).await,
            "proposal" => self.proposal(ctx, &extra_string()).await,
            "setMemoryLimit" => self.set_memory_limit(ctx, &extra_string()).await,
            "setMemoryChars" => self.set_memory_chars(ctx, &extra_string()).await,
            "openPerson" => self.open_person(ctx, &extra_string()).await,
            "confirmRestorePersonality" => {
                self.confirm_restore_personality(ctx, &extra_string()).await
            }
            "memoryCandidate" => self.memory_candidate(ctx, &extra_string()).await,
            "browseCategory" => {
                self.memories_page(ctx, 0, "", &extra_string(), "").await
            }
            "modelPick" => self.model_pick(ctx, &extra_string()).await,
            "model_remove_pick" => {
                let id = extra_string();
                self.model_remove_confirm(ctx, &id).await
            }
            "retrieval_submit" => self.retrieval_submit(ctx).await,
            // Confirmed action names that are not page routes.
            "applyPreset" => self.apply_preset(ctx, &arg_str(0)).await,
            "restorePersonality" => self.restore_personality(ctx, &arg_str(0)).await,
            "clearLearned" => self.clear_learned(ctx).await,
            "pruneLearned" => self.prune_learned(ctx).await,
            "forgetMemory" => self.forget_memory(ctx, &arg_str(0)).await,
            "clearMemorySelection" => {
                self.clear_memory_selection(ctx, &arg_str(0), &arg_str(1)).await
            }
            "preview_active_confirm" => self.preview_active_confirm(ctx).await,
            "preview_channel_go" => {
                self.preview_channel_go(ctx, &arg_str(0), &arg_str(1)).await
            }
            "export_audio_confirm" => {
                self.export_audio_confirm(ctx, &arg_str(0), &arg_str(1)).await
            }
            "restore_version_go" => {
                self.restore_version_go(ctx, &arg_str(0), &arg_str(1), arg_i64(2), &arg_str(3))
                    .await
            }
            "edit_setting_pick" => {
                let key = extra_string();
                let descriptors = self
                    .runtime
                    .setting_descriptors(&ctx.c.guild, &ctx.c.user)
                    .await;
                let descriptor = descriptors
                    .get(&key)
                    .filter(|value| truthy(value))
                    .cloned()
                    .ok_or_else(|| UserError::new("Setting is no longer supported."))?;
                self.edit_setting(ctx, &key, &descriptor).await
            }
            // In-memory action handlers.
            "toggle_banter" => self.toggle_banter(ctx, arg_bool(0)).await,
            "reset_bond_confirm" => self.reset_bond_confirm(ctx).await,
            "delete_profile_confirm" => {
                self.delete_profile_confirm(ctx, &arg_str(0), &arg_str(1), arg_i64(2))
                    .await
            }
            "preview_channel_confirm" => {
                self.preview_channel_confirm(ctx, &arg_str(0), &arg_str(1))
                    .await
            }
            "guidance_submit" => {
                self.guidance_submit(ctx, &arg_str(0), &arg_str(1), arg_i64(2))
                    .await
            }
            "edit_field_submit" => {
                self.edit_field_submit(ctx, &arg_str(0), &arg_str(1), arg_i64(2), &arg_str(3))
                    .await
            }
            "learned_trait_submit" => self.learned_trait_submit(ctx, &arg_str(0)).await,
            "mood_submit" => self.mood_submit(ctx).await,
            "edit_stable_submit" => self.edit_stable_submit(ctx, &arg_str(0)).await,
            "create_character_submit" => self.create_character_submit(ctx, &arg_str(0)).await,
            "import_character_submit" => {
                self.import_character_submit(ctx, &arg_str(0)).await
            }
            "add_memory_submit" => self.add_memory_submit(ctx).await,
            "edit_memory_submit" => {
                self.edit_memory_submit(ctx, &arg_str(0), arg_i64(1)).await
            }
            "search_memories_submit" => self.search_memories_submit(ctx).await,
            "clear_memory_submit" => self.clear_memory_submit(ctx).await,
            "describe_voice_submit" => self.describe_voice_submit(ctx).await,
            "restore_personal_backup" => {
                let document = args.first().cloned().unwrap_or(Value::Null);
                self.restore_personal_backup(ctx, &document).await
            }
            "apply_preset_confirm" => self.apply_preset_confirm(ctx, &arg_str(0)).await,
            "edit_setting_apply" => self.edit_setting_apply(ctx, args).await,
            "apply_setting_confirm" => self.apply_setting_confirm(ctx, args).await,
            _ => fail("This control is no longer available."),
        }
    }

    async fn run_action(&mut self, ctx: &mut Ctx<'_>, method: &str, args: &[Value]) -> Result<()> {
        let id = args.first().map(value_string).unwrap_or_default();
        let category = args.get(1).map(value_string).unwrap_or_default();
        let about = args.get(2).map(value_string).unwrap_or_default();
        match method {
            "clearLearned" => self.clear_learned(ctx).await,
            "pruneLearned" => self.prune_learned(ctx).await,
            "forgetMemory" => self.forget_memory(ctx, &id).await,
            "applyPreset" => self.apply_preset(ctx, &id).await,
            "restorePersonality" => self.restore_personality(ctx, &id).await,
            "clearMemorySelection" => self.clear_memory_selection(ctx, &category, &about).await,
            "clearEverything" => self.clear_everything(ctx).await,
            "consolidateMemories" => self.consolidate_memories(ctx).await,
            _ => fail("This action is no longer available."),
        }
    }
    // -- storage and field helpers -----------------------------------------

    fn prefs(&self, scope: &str) -> Result<Value> {
        Ok(self.store.prefs(scope)?)
    }

    fn field_value<'a>(profile: &'a Value, key: &str) -> String {
        profile
            .get(key)
            .filter(|value| truthy(value))
            .map(value_string)
            .unwrap_or_else(|| "\u{2014}".to_string())
    }

    fn active(&self, ctx: &Ctx<'_>, kind: &str) -> Result<Value> {
        let prefs = self.prefs(&ctx.c.scope)?;
        let id = prefs
            .get(kind)
            .and_then(Value::as_str)
            .ok_or_else(|| UserError::new(format!("Select an active {kind} first.")))?;
        Ok(self.store.get(&ctx.c.scope, kind, id)?)
    }

    fn voice_list(&self, ctx: &Ctx<'_>) -> Result<Vec<Value>> {
        Ok(self
            .store
            .list(&ctx.c.scope, "voice", 0, 100, "", "")?
            .into_iter()
            .filter(|voice| {
                voice
                    .get("reference")
                    .is_some_and(|value| !value.is_null() && truthy(value))
                    && voice
                        .get("consent")
                        .and_then(|consent| consent.get("confirmed"))
                        .and_then(Value::as_bool)
                        == Some(true)
            })
            .collect())
    }

    fn memory_language(&self, ctx: &Ctx<'_>) -> String {
        self.memory_language_for(&ctx.c.scope)
    }

    fn memory_language_for(&self, scope: &str) -> String {
        let Ok(prefs) = self.store.prefs(scope) else {
            return "en".to_string();
        };
        let Some(id) = prefs.get("character").and_then(Value::as_str) else {
            return "en".to_string();
        };
        self.store
            .get(scope, "character", id)
            .ok()
            .and_then(|profile| {
                profile
                    .get("language")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .filter(|language| !language.is_empty())
            .unwrap_or_else(|| "en".to_string())
    }

    fn profile_name(&self, scope: &str, prefs: &Value, key: &str) -> String {
        prefs
            .get(key)
            .and_then(Value::as_str)
            .and_then(|id| self.store.get(scope, key, id).ok())
            .map(|profile| string_at(&profile, "name"))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Not selected".to_string())
    }

    // -- modal and confirmation helpers ------------------------------------

    fn confirm_page(
        &mut self,
        ctx: &mut Ctx<'_>,
        title: &str,
        description: &str,
        confirm: ActionSpec,
        cancel: ActionSpec,
    ) -> Result<Page> {
        let confirm_button = if ROUTES.contains(&confirm.method.as_str())
            && CONFIRMABLE.contains(&confirm.method.as_str())
        {
            let mut args = vec![Value::from(confirm.method.clone())];
            args.extend(confirm.args.clone());
            self.button_route(&ctx.c, "Confirm", "runAction", args, 4)
        } else {
            self.button_action(&ctx.c, "Confirm", confirm, 4)
        };
        let cancel_button = if ROUTES.contains(&cancel.method.as_str()) {
            self.button_route(&ctx.c, "Cancel", &cancel.method, cancel.args, 2)
        } else {
            self.button_action(&ctx.c, "Cancel", cancel, 2)
        };
        Ok(page(
            embed(title, description, vec![]),
            vec![row(vec![confirm_button, cancel_button])],
        ))
    }

    async fn modal(
        &mut self,
        ctx: &mut Ctx<'_>,
        title: &str,
        spec: ActionSpec,
        inputs: Vec<ModalInput>,
    ) -> Result<()> {
        ensure(inputs.len() <= 5, "A modal may have at most 5 inputs.")?;
        let custom_id = self.register(&ctx.c, spec);
        let components: Vec<Value> = inputs
            .iter()
            .map(|input| {
                let mut field = Map::new();
                field.insert("type".to_string(), Value::from(4));
                field.insert("custom_id".to_string(), Value::from(input.key.clone()));
                field.insert(
                    "label".to_string(),
                    Value::from(cut(input.label.as_deref().unwrap_or(&label(&input.key)), 45)),
                );
                field.insert("style".to_string(), Value::from(if input.long { 2 } else { 1 }));
                field.insert("required".to_string(), Value::Bool(input.required));
                field.insert(
                    "max_length".to_string(),
                    Value::from(input.max.min(4000)),
                );
                if !input.value.is_empty() {
                    field.insert(
                        "value".to_string(),
                        Value::from(cut(&input.value, input.max.min(4000))),
                    );
                }
                if !input.placeholder.is_empty() {
                    field.insert(
                        "placeholder".to_string(),
                        Value::from(cut(&input.placeholder, 100)),
                    );
                }
                row(vec![Value::Object(field)])
            })
            .collect();
        ctx.i
            .show_modal(json!({
                "title": cut(title, 45),
                "custom_id": custom_id,
                "components": components,
            }))
            .await
    }

    fn field_from_modal<'a>(&self, ctx: &'a Ctx<'_>, key: &str) -> String {
        ctx.i.data().field(key).unwrap_or("").to_string()
    }

    async fn read_json_attachment(&self, attachment: &UploadedFile) -> Result<Value> {
        ensure(
            attachment.size <= 8 * 1024 * 1024,
            "The JSON attachment is too large.",
        )?;
        let url = url::Url::parse(&attachment.url)
            .map_err(|_| UserError::new("Invalid Discord attachment."))?;
        ensure(
            url.scheme() == "https"
                && matches!(
                    url.host_str(),
                    Some("cdn.discordapp.com" | "media.discordapp.net")
                ),
            "Only Discord attachment URLs are accepted.",
        )?;
        let response = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|error| UserError::internal("Could not download the attachment.", error.to_string()))?
            .get(url)
            .send()
            .await
            .map_err(|error| UserError::internal("Could not download the attachment.", error.to_string()))?;
        ensure(response.status().is_success(), "Could not download the attachment.")?;
        let bytes = response
            .bytes()
            .await
            .map_err(|error| UserError::internal("Could not read the attachment.", error.to_string()))?;
        ensure(
            bytes.len() <= 8 * 1024 * 1024,
            "The JSON attachment is too large.",
        )?;
        serde_json::from_slice(&bytes).map_err(|_| UserError::new("Invalid JSON export file."))
    }

    // -- dashboard ---------------------------------------------------------

    async fn dashboard(&mut self, ctx: &mut Ctx<'_>, message: &str) -> Result<()> {
        self.defer(ctx).await?;
        let prefs = self.prefs(&ctx.c.scope)?;
        let status = self
            .runtime
            .status(&ctx.c.guild, &ctx.c.user)
            .await;
        let ready = match self.runtime.haru_ready() {
            Some(true) => "Ready",
            Some(false) => "Loading / unavailable",
            None => "Unknown",
        };
        let character = self.profile_name(&ctx.c.scope, &prefs, "character");
        let voice = self.profile_name(&ctx.c.scope, &prefs, "voice");
        let auto_memory = if truthy_at(&prefs, "autoMemory") {
            "Automatic enabled"
        } else {
            "Automatic disabled"
        };
        let mode = string_at(&prefs, "mode");
        let mut fields = vec![
            f("Character", character),
            f("Voice", voice),
            f("Memory", auto_memory),
            f("Adaptation", mode),
            f("Speech backend", ready),
        ];
        for key in ["llm", "audioModel", "voiceChannel", "conversation", "gpu", "vram", "loading"] {
            let value = status
                .get(key)
                .filter(|value| matches!(value, Value::String(_) | Value::Number(_)))
                .map(value_string)
                .unwrap_or_else(|| "Not reported".to_string());
            fields.push(f(&label(key), value));
        }

        let mut rows: Vec<Value> = Vec::new();
        if self.runtime.live_voice() {
            if truthy_at(&status, "inCall") && self.runtime.supports_join_call() {
                rows.push(row(vec![self.button_route(
                    &ctx.c,
                    "Leave call",
                    "callAction",
                    vec![Value::from("leave")],
                    4,
                )]));
            } else if self.runtime.supports_join_call()
                && status.get("canJoin").and_then(Value::as_bool) != Some(false)
            {
                let joined = prefs
                    .get("voice")
                    .is_some_and(truthy)
                    || string_at(&status, "voiceChannel") == "Group voice call";
                rows.push(row(vec![self.button_route(
                    &ctx.c,
                    if joined { "Join call" } else { "Set up voice" },
                    "callJoin",
                    vec![],
                    1,
                )]));
            }
        }
        rows.push(row(vec![
            self.button_route(&ctx.c, "Voice", "voiceStudio", vec![], 2),
            self.button_route(&ctx.c, "Character", "profiles", vec![Value::from("character")], 2),
            self.button_route(&ctx.c, "Personality", "personality", vec![], 2),
        ]));
        rows.push(row(vec![
            self.button_route(&ctx.c, "Memory", "memories", vec![], 2),
            self.button_route(&ctx.c, "Settings", "settings", vec![], 2),
            self.button_route(&ctx.c, "Model Studio", "modelStudio", vec![], 2),
            self.button_route(&ctx.c, "Diagnostics", "diagnostics", vec![], 2),
        ]));
        rows.push(row(vec![self.button_route(
            &ctx.c,
            "Personal backup",
            "exportPersonalBackup",
            vec![],
            2,
        )]));

        let description = format!(
            "Personal profile \u{2022} Private Discord controls{}",
            if self.runtime.live_voice() {
                "\nJoin a voice channel and click **Join call** or type **/join**. Kiku processes your microphone live without saving recordings. Use **/leave** to stop."
            } else {
                ""
            }
        );
        let view = embed(title("dashboard"), &description, fields);
        let mut page = page(view, rows);
        if !message.is_empty() {
            page.content = cut(message, 1500);
        }
        self.send(ctx, page).await
    }

    // -- model studio ------------------------------------------------------

    fn model_api(&self) -> Result<Arc<dyn ModelApi>> {
        self.runtime.models().ok_or_else(|| {
            UserError::new(
                "Model Studio is not connected to the model runtime. Start the bot with START.cmd.",
            )
        })
    }

    fn model_size(model: &Value) -> f64 {
        model
            .get("files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .map(|file| number_at(file, "size").unwrap_or(0.0))
                    .sum()
            })
            .unwrap_or(0.0)
    }

    fn model_state_of(model: &Value) -> &'static str {
        if model
            .get("support")
            .and_then(|support| support.get("status"))
            .and_then(Value::as_str)
            == Some("blocked")
        {
            "unavailable"
        } else if truthy_at(model, "active") {
            "active"
        } else if truthy_at(model, "loaded") {
            "loaded"
        } else if truthy_at(model, "installed") {
            "installed"
        } else {
            "download"
        }
    }

    async fn model_studio(
        &mut self,
        ctx: &mut Ctx<'_>,
        requested: &str,
        status: &str,
    ) -> Result<()> {
        self.defer(ctx).await?;
        let Some(api) = self.runtime.models() else {
            let nav = self.nav(&ctx.c);
            return self
                .send(
                    ctx,
                    page(
                        embed(
                            title("model"),
                            "Model switching is not connected to this bot runtime. Start the bot with START.cmd.",
                            vec![],
                        ),
                        vec![nav],
                    ),
                )
                .await;
        };
        let models = match api.list().await {
            Ok(models) => models,
            Err(_) => {
                let nav = self.nav(&ctx.c);
                return self
                    .send(
                        ctx,
                        page(
                            embed(
                                title("model"),
                                "The model runtime did not report its catalog. Open /model again after the bot finishes starting.",
                                vec![],
                            ),
                            vec![nav],
                        ),
                    )
                    .await;
            }
        };
        if !requested.is_empty() {
            let query = requested.trim().to_lowercase();
            let model = models.iter().find(|model| {
                string_at(model, "id") == query
                    || string_at(model, "short").to_lowercase() == query
                    || string_at(model, "label").to_lowercase() == query
            });
            let Some(model) = model else {
                return fail(format!(
                    "Unknown model \"{}\". Open /model to browse available models.",
                    cut(requested, 40)
                ));
            };
            let id = string_at(model, "id");
            return self.model_detail(ctx, &id).await;
        }

        let current = api.current().await.unwrap_or_else(|_| json!({"label": "Unknown", "loaded": false}));
        let active = models.iter().find(|model| truthy_at(model, "active"));
        let mut ordered = models.clone();
        ordered.sort_by(|a, b| {
            let active_order = truthy_at(b, "active").cmp(&truthy_at(a, "active"));
            active_order.then_with(|| truthy_at(b, "installed").cmp(&truthy_at(a, "installed")))
        });
        let options: Vec<Value> = ordered
            .iter()
            .take(25)
            .map(|model| {
                let label = format!(
                    "{}{}",
                    if truthy_at(model, "active") { "\u{2713} " } else { "" },
                    string_at(model, "label")
                );
                let mut description = format!(
                    "{} \u{00b7} {}",
                    string_at(model, "quantization"),
                    Self::model_state_of(model)
                );
                if model
                    .get("support")
                    .and_then(|support| support.get("status"))
                    .and_then(Value::as_str)
                    == Some("blocked")
                {
                    description.push_str(" \u{2014} no verified runtime");
                }
                json!({
                    "label": cut(&label, 100),
                    "value": model.get("id").cloned().unwrap_or(Value::Null),
                    "description": cut(&description, 100),
                    "default": truthy_at(model, "active"),
                })
            })
            .collect();

        let mut rows: Vec<Value> = Vec::new();
        if !options.is_empty() {
            rows.push(row(vec![self.select_route(
                &ctx.c,
                "Choose a model",
                &options,
                "modelPick",
                vec![],
            )?]));
        }
        let mut acts = Vec::new();
        if let Some(active) = active {
            if truthy_at(active, "loaded") {
                let id = string_at(active, "id");
                acts.push(self.button_route(
                    &ctx.c,
                    "Reload",
                    "modelAction",
                    vec![Value::from(id.clone()), Value::from("reload")],
                    2,
                ));
                acts.push(self.button_route(
                    &ctx.c,
                    "Benchmark",
                    "modelAction",
                    vec![Value::from(id), Value::from("benchmark")],
                    2,
                ));
            }
        }
        if models
            .iter()
            .any(|model| truthy_at(model, "installed") && !truthy_at(model, "active"))
        {
            acts.push(self.button_route(&ctx.c, "Remove model", "modelRemove", vec![], 2));
        }
        acts.push(self.button_route(&ctx.c, "Refresh", "modelStudio", vec![], 2));
        rows.push(row(acts.into_iter().take(5).collect()));
        let auto_degrade_off = current.get("autoDegrade").and_then(Value::as_bool) == Some(false);
        rows.push(row(vec![
            self.button_route(
                &ctx.c,
                if auto_degrade_off {
                    "Enable auto-fallback"
                } else {
                    "Disable auto-fallback"
                },
                "modelFallback",
                vec![Value::Bool(auto_degrade_off)],
                2,
            ),
            self.button_route(&ctx.c, "Compare", "modelCompare", vec![], 2),
            self.button_route(&ctx.c, "Details", "modelActiveDetails", vec![], 2),
            self.button_route(&ctx.c, "Dashboard", "dashboard", vec![], 2),
        ]));

        let bench = active
            .and_then(|active| active.get("benchmark"))
            .filter(|value| truthy(value));
        let measured = match bench {
            Some(bench) => format!(
                "RTF {} \u{00b7} first audio {} ms \u{00b7} P95 {} ms \u{00b7} GPU peak {} MiB",
                bench.get("rtf").map(value_string).unwrap_or_else(|| "?".to_string()),
                bench
                    .get("firstAudioMs")
                    .map(value_string)
                    .unwrap_or_else(|| "?".to_string()),
                bench
                    .get("frameMs")
                    .and_then(|frame| frame.get("p95"))
                    .map(value_string)
                    .unwrap_or_else(|| "?".to_string()),
                bench
                    .get("gpuPeak")
                    .and_then(|gpu| gpu.get("usedMax"))
                    .map(value_string)
                    .unwrap_or_else(|| "?".to_string()),
            ),
            None => "Not measured yet".to_string(),
        };
        let mut fields = vec![
            f(
                "Current",
                optional_string_at(&current, "label")
                    .or_else(|| active.map(|model| string_at(model, "label")))
                    .unwrap_or_else(|| "None".to_string()),
            ),
            f(
                "State",
                if truthy_at(&current, "loaded") {
                    "Loaded".to_string()
                } else if let Some(error) = optional_string_at(&current, "lastError") {
                    format!("Not loaded \u{2014} {error}")
                } else {
                    "Not loaded".to_string()
                },
            ),
            f(
                "Switching",
                if truthy_at(&current, "switching") {
                    "Yes \u{2014} one switch at a time"
                } else {
                    "No"
                },
            ),
            f(
                "Backend",
                active
                    .map(|model| {
                        format!(
                            "{} \u{00b7} {}",
                            string_at(model, "backend"),
                            string_at(model, "quantization")
                        )
                    })
                    .unwrap_or_else(|| "\u{2014}".to_string()),
            ),
            f("VRAM", {
                match current.get("gpu").filter(|value| truthy(value)) {
                    Some(gpu) => {
                        let used = number_at(gpu, "used").unwrap_or(0.0);
                        let total = number_at(gpu, "total").unwrap_or(0.0);
                        let percent = if total > 0.0 {
                            (used / total * 100.0).round()
                        } else {
                            0.0
                        };
                        format!(
                            "{} / {} MiB used ({}%) \u{00b7} {} MiB free \u{00b7} {}% GPU load",
                            number_text(used),
                            number_text(total),
                            number_text(percent),
                            number_text(number_at(gpu, "free").unwrap_or(0.0)),
                            number_text(number_at(gpu, "util").unwrap_or(0.0)),
                        )
                    }
                    None => "Not reported".to_string(),
                }
            }),
            f("Benchmark", measured),
            f(
                "Capabilities",
                active
                    .map(|model| {
                        let capabilities = model.get("capabilities").cloned().unwrap_or_default();
                        format!(
                            "Full duplex: {} \u{00b7} Voice cloning: {} \u{00b7} Character cards: {}",
                            if truthy_at(&capabilities, "fullDuplex") { "yes" } else { "no" },
                            if truthy_at(&capabilities, "voiceCloning") { "yes" } else { "no" },
                            if truthy_at(&capabilities, "characterCards") { "yes" } else { "no" },
                        )
                    })
                    .unwrap_or_else(|| "\u{2014}".to_string()),
            ),
            f(
                "Languages",
                active
                    .and_then(|model| model.get("languages").and_then(Value::as_array))
                    .map(|languages| {
                        languages
                            .iter()
                            .map(value_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_else(|| "\u{2014}".to_string()),
            ),
            f(
                "Licence",
                active
                    .and_then(|model| optional_string_at(model, "license"))
                    .unwrap_or_else(|| "\u{2014}".to_string()),
            ),
        ];
        if let Some(degraded) = current.get("degraded").filter(|value| truthy(value)) {
            fields.push(f(
                "Fallback active",
                format!(
                    "{} is loaded instead of {}. {}",
                    optional_string_at(degraded, "toLabel")
                        .or_else(|| optional_string_at(degraded, "to"))
                        .unwrap_or_default(),
                    optional_string_at(degraded, "fromLabel")
                        .or_else(|| optional_string_at(degraded, "from"))
                        .unwrap_or_default(),
                    string_at(degraded, "reason"),
                ),
            ));
        }
        fields.push(f(
            "Automatic fallback",
            format!(
                "{} - {}",
                if auto_degrade_off { "Off" } else { "On" },
                if auto_degrade_off {
                    "the saved selection stays loaded"
                } else {
                    "uses the saved model or a smaller installed quantization when VRAM is low; never a larger one"
                }
            ),
        ));
        let blocked: Vec<&Value> = models
            .iter()
            .filter(|model| {
                model
                    .get("support")
                    .and_then(|support| support.get("status"))
                    .and_then(Value::as_str)
                    == Some("blocked")
            })
            .collect();
        if !blocked.is_empty() {
            fields.push(f(
                "Not usable on this PC",
                blocked
                    .iter()
                    .map(|model| {
                        format!(
                            "{}: {}",
                            string_at(model, "short"),
                            model
                                .get("support")
                                .map(|support| string_at(support, "reason"))
                                .unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        let summary = models
            .iter()
            .map(|model| {
                format!(
                    "{} {} \u{2014} {}",
                    if truthy_at(model, "active") {
                        "\u{25b6}"
                    } else if truthy_at(model, "installed") {
                        "\u{2022}"
                    } else {
                        "\u{25cb}"
                    },
                    string_at(model, "label"),
                    Self::model_state_of(model),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut description = "One model is loaded at a time. Switching unloads the current model, verifies GPU memory release, loads the new model, and restores the previous model if loading fails. Characters, voices, memories and personality profiles are never changed by a model switch.".to_string();
        if !status.is_empty() {
            description.push_str("\n\n");
            description.push_str(status);
        }
        let mut fields_with_catalog = vec![f(
            "Catalogue",
            if summary.is_empty() {
                "No models reported".to_string()
            } else {
                summary
            },
        )];
        fields_with_catalog.extend(fields);
        self.send(
            ctx,
            page(
                embed(title("model"), &description, fields_with_catalog),
                rows,
            ),
        )
        .await
    }

    async fn model_compare(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.defer(ctx).await?;
        let api = self.model_api()?;
        let models = match api.list().await {
            Ok(models) => models,
            Err(_) => {
                let nav = self.nav(&ctx.c);
                return self
                    .send(
                        ctx,
                        page(
                            embed(
                                "Compare installed models",
                                "The model runtime did not report its catalog. Open /model again after the bot finishes starting.",
                                vec![],
                            ),
                            vec![nav],
                        ),
                    )
                    .await;
            }
        };
        let installed: Vec<&Value> = models
            .iter()
            .filter(|model| {
                truthy_at(model, "installed")
                    && matches!(
                        model
                            .get("support")
                            .and_then(|support| support.get("status"))
                            .and_then(Value::as_str),
                        Some("supported" | "experimental")
                    )
            })
            .collect();
        ensure(
            !installed.is_empty(),
            "No installed model is available to compare.",
        )?;
        let lines: Vec<String> = installed
            .iter()
            .map(|model| {
                let measured = match model.get("benchmark").filter(|value| truthy(value)) {
                    Some(bench) => format!(
                        "RTF {} \u{00b7} first audio {} ms \u{00b7} P50/P95/P99 {}/{}/{} ms \u{00b7} GPU peak {} MiB",
                        bench.get("rtf").map(value_string).unwrap_or_else(|| "?".to_string()),
                        bench.get("firstAudioMs").map(value_string).unwrap_or_else(|| "?".to_string()),
                        bench.get("frameMs").and_then(|frame| frame.get("p50")).map(value_string).unwrap_or_else(|| "?".to_string()),
                        bench.get("frameMs").and_then(|frame| frame.get("p95")).map(value_string).unwrap_or_else(|| "?".to_string()),
                        bench.get("frameMs").and_then(|frame| frame.get("p99")).map(value_string).unwrap_or_else(|| "?".to_string()),
                        bench.get("gpuPeak").and_then(|gpu| gpu.get("usedMax")).map(value_string).unwrap_or_else(|| "?".to_string()),
                    ),
                    None => "not measured yet".to_string(),
                };
                format!(
                    "{}{}\n{} \u{00b7} {} on disk \u{00b7} estimated {}\n{}",
                    string_at(model, "label"),
                    if truthy_at(model, "active") { " (active)" } else { "" },
                    string_at(model, "quantization"),
                    gb(number_at(model, "sizeOnDisk").unwrap_or(0.0)),
                    model
                        .get("vramEstimateMb")
                        .and_then(Value::as_f64)
                        .map(|value| format!("{} MiB", number_text(value)))
                        .unwrap_or_else(|| "-".to_string()),
                    measured,
                )
            })
            .collect();
        let compare_buttons = row(vec![
            self.button_route(&ctx.c, "Back to Model Studio", "modelStudio", vec![], 2),
            self.button_route(&ctx.c, "Dashboard", "dashboard", vec![], 2),
        ]);
        self.send(
            ctx,
            page(
                embed(
                    "Compare installed models",
                    &lines.join("\n\n"),
                    vec![f(
                        "Note",
                        "Estimates come from the catalog. Measurements are local runs with the authorized reference recording; they are not vendor claims.",
                    )],
                ),
                vec![compare_buttons],
            ),
        )
        .await
    }

    async fn model_detail(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        self.defer(ctx).await?;
        let api = self.model_api()?;
        let models = api.list().await?;
        let model = models
            .iter()
            .find(|model| string_at(model, "id") == id)
            .ok_or_else(|| UserError::new("Unknown model."))?;
        let usable = matches!(
            model
                .get("support")
                .and_then(|support| support.get("status"))
                .and_then(Value::as_str),
            Some("supported" | "experimental")
        );
        let size = Self::model_size(model);
        let mut fields = vec![
            f(
                "Status",
                if model
                    .get("support")
                    .and_then(|support| support.get("status"))
                    .and_then(Value::as_str)
                    == Some("blocked")
                {
                    "Unavailable on this PC"
                } else if truthy_at(model, "active") && truthy_at(model, "loaded") {
                    "Active and loaded"
                } else if truthy_at(model, "installed") {
                    "Installed, not loaded"
                } else {
                    "Download required"
                },
            ),
            f(
                "Why",
                model
                    .get("support")
                    .map(|support| string_at(support, "reason"))
                    .unwrap_or_default(),
            ),
            f("Download size", if size > 0.0 { gb(size) } else { "\u{2014}".to_string() }),
            f("Quantization", string_at(model, "quantization")),
            f("Backend", string_at(model, "backend")),
            f("Licence", string_at(model, "license")),
            f(
                "Languages",
                model
                    .get("languages")
                    .and_then(Value::as_array)
                    .map(|languages| languages.iter().map(value_string).collect::<Vec<_>>().join(", "))
                    .unwrap_or_else(|| "\u{2014}".to_string()),
            ),
            f(
                "Full duplex",
                if truthy_at(model.get("capabilities").unwrap_or(&Value::Null), "fullDuplex") { "Yes" } else { "No" },
            ),
            f(
                "Voice cloning",
                if truthy_at(model.get("capabilities").unwrap_or(&Value::Null), "voiceCloning") {
                    "Yes \u{2014} a reference recording is required"
                } else {
                    "No"
                },
            ),
            f(
                "Character cards",
                if truthy_at(model.get("capabilities").unwrap_or(&Value::Null), "characterCards") { "Yes" } else { "No" },
            ),
            f(
                "German",
                if truthy_at(model.get("capabilities").unwrap_or(&Value::Null), "german") { "Yes" } else { "No" },
            ),
            f(
                "Estimated VRAM",
                number_at(model, "vramEstimateMb")
                    .map(|value| format!("{:.1} GB", value / 1024.0))
                    .unwrap_or_else(|| "\u{2014}".to_string()),
            ),
        ];
        if let Some(bench) = model.get("benchmark").filter(|value| truthy(value)) {
            fields.push(f(
                "Measured",
                format!(
                    "RTF {} \u{00b7} first audio {} ms \u{00b7} P50/P95/P99 {}/{}/{} ms \u{00b7} GPU peak {} MiB",
                    bench.get("rtf").map(value_string).unwrap_or_else(|| "?".to_string()),
                    bench.get("firstAudioMs").map(value_string).unwrap_or_else(|| "?".to_string()),
                    bench.get("frameMs").and_then(|frame| frame.get("p50")).map(value_string).unwrap_or_else(|| "?".to_string()),
                    bench.get("frameMs").and_then(|frame| frame.get("p95")).map(value_string).unwrap_or_else(|| "?".to_string()),
                    bench.get("frameMs").and_then(|frame| frame.get("p99")).map(value_string).unwrap_or_else(|| "?".to_string()),
                    bench.get("gpuPeak").and_then(|gpu| gpu.get("usedMax")).map(value_string).unwrap_or_else(|| "?".to_string()),
                ),
            ));
        }
        let mut rows = Vec::new();
        if usable {
            if !truthy_at(model, "installed") {
                rows.push(row(vec![self.button_route(
                    &ctx.c,
                    &format!("Download {}", gb(size)),
                    "modelAction",
                    vec![Value::from(id), Value::from("install")],
                    1,
                )]));
            } else if !truthy_at(model, "active") {
                rows.push(row(vec![self.button_route(
                    &ctx.c,
                    "Switch to this model",
                    "modelAction",
                    vec![Value::from(id), Value::from("switch")],
                    1,
                )]));
            } else {
                rows.push(row(vec![
                    self.button_route(
                        &ctx.c,
                        "Reload",
                        "modelAction",
                        vec![Value::from(id), Value::from("reload")],
                        2,
                    ),
                    self.button_route(
                        &ctx.c,
                        "Benchmark",
                        "modelAction",
                        vec![Value::from(id), Value::from("benchmark")],
                        2,
                    ),
                ]));
            }
        }
        rows.push(row(vec![
            self.button_route(&ctx.c, "Back to Model Studio", "modelStudio", vec![], 2),
            self.button_route(&ctx.c, "Dashboard", "dashboard", vec![], 2),
        ]));
        let description = if usable {
            model
                .get("support")
                .map(|support| string_at(support, "reason"))
                .unwrap_or_default()
        } else {
            "This model cannot run here yet. No download or load control is shown.".to_string()
        };
        self.send(
            ctx,
            page(embed(&string_at(model, "label"), &description, fields), rows),
        )
        .await
    }

    async fn model_active_details(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let api = self.model_api()?;
        let models = api.list().await?;
        if let Some(model) = models.iter().find(|model| truthy_at(model, "active")) {
            let id = string_at(model, "id");
            self.model_detail(ctx, &id).await
        } else {
            self.model_studio(ctx, "", "").await
        }
    }

    async fn model_pick(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let api = self.model_api()?;
        let models = api.list().await?;
        let model = models.iter().find(|model| string_at(model, "id") == id);
        let usable = model.is_some_and(|model| {
            matches!(
                model
                    .get("support")
                    .and_then(|support| support.get("status"))
                    .and_then(Value::as_str),
                Some("supported" | "experimental")
            )
        });
        if model.is_some() && !usable {
            self.model_detail(ctx, id).await
        } else {
            self.model_action(ctx, id, "switch").await
        }
    }

    async fn model_action(&mut self, ctx: &mut Ctx<'_>, id: &str, action: &str) -> Result<()> {
        self.defer(ctx).await?;
        ensure(
            ctx.c.operator || ctx.c.admin,
            "Authorized bot operator or server administrator required to change the model.",
        )?;
        let api = self.model_api()?;
        let key = "model:switch";
        ensure(
            !self.busy.contains(key),
            "An operation is already in progress. Try again shortly.",
        )?;
        self.busy.insert(key.to_string());
        let result = self.model_action_inner(ctx, api, id, action).await;
        self.busy.remove(key);
        result
    }

    async fn model_action_inner(
        &mut self,
        ctx: &mut Ctx<'_>,
        api: Arc<dyn ModelApi>,
        id: &str,
        action: &str,
    ) -> Result<()> {
        let models = api.list().await?;
        let model = models
            .iter()
            .find(|model| string_at(model, "id") == id)
            .cloned()
            .ok_or_else(|| UserError::new("Unknown model."))?;
        ensure(
            matches!(
                model
                    .get("support")
                    .and_then(|support| support.get("status"))
                    .and_then(Value::as_str),
                Some("supported" | "experimental")
            ),
            format!(
                "{} cannot run on this PC: {}",
                string_at(&model, "label"),
                model
                    .get("support")
                    .map(|support| string_at(support, "reason"))
                    .unwrap_or_default()
            ),
        )?;
        if action == "benchmark" {
            ensure(
                truthy_at(&model, "active") && truthy_at(&model, "loaded"),
                "Load this model before benchmarking.",
            );
            let prefs = self.prefs(&ctx.c.scope)?;
            let Some(voice_id) = prefs.get("voice").and_then(Value::as_str) else {
                return fail(
                    "Upload a voice first. The benchmark uses your active voice for realistic conditioning.",
                );
            };
            let voice = self.store.get(&ctx.c.scope, "voice", voice_id)?;
            let reference = voice
                .get("reference")
                .and_then(Value::as_str)
                .filter(|reference| !reference.is_empty());
            let confirmed = voice
                .get("consent")
                .and_then(|consent| consent.get("confirmed"))
                .and_then(Value::as_bool)
                == Some(true);
            ensure(
                reference.is_some() && confirmed,
                "The active voice has no authorized reference recording.",
            )?;
            let bytes = self.audio.bytes(reference.unwrap()).await?;
            let character = self.active(ctx, "character").unwrap_or(Value::Null);
            let request = json!({
                "bytes": bytes,
                "card": character,
                "personality": prefs,
                "voice": voice,
            });
            let result = api.benchmark(id, &request).await?;
            let status = format!(
                "Benchmark saved: RTF {} \u{00b7} first audio {} ms \u{00b7} P50/P95/P99 {}/{}/{} ms \u{00b7} GPU peak {} MiB \u{00b7} {}s audio in {}s.",
                result.get("rtf").map(value_string).unwrap_or_else(|| "?".to_string()),
                result.get("firstAudioMs").map(value_string).unwrap_or_else(|| "?".to_string()),
                result.get("frameMs").and_then(|frame| frame.get("p50")).map(value_string).unwrap_or_else(|| "?".to_string()),
                result.get("frameMs").and_then(|frame| frame.get("p95")).map(value_string).unwrap_or_else(|| "?".to_string()),
                result.get("frameMs").and_then(|frame| frame.get("p99")).map(value_string).unwrap_or_else(|| "?".to_string()),
                result.get("gpuPeak").and_then(|gpu| gpu.get("usedMax")).map(value_string).unwrap_or_else(|| "?".to_string()),
                result.get("audioSec").map(value_string).unwrap_or_else(|| "?".to_string()),
                result.get("wallSec").map(value_string).unwrap_or_else(|| "?".to_string()),
            );
            return self.model_studio(ctx, "", &status).await;
        }
        if action == "reload" {
            ensure(
                truthy_at(&model, "active") && truthy_at(&model, "loaded"),
                "Only the loaded model can be reloaded.",
            );
        }
        if !truthy_at(&model, "installed") {
            let _ = api.install(id).await?;
            if action == "install" {
                return self
                    .model_studio(
                        ctx,
                        "",
                        &format!("{} downloaded and verified. Select it to switch.", string_at(&model, "label")),
                    )
                    .await;
            }
        }
        let result = api.activate(id, action == "reload").await?;
        let status = if truthy_at(&result, "degraded") {
            format!(
                "{} did not fit in the free VRAM. {} is loaded for now; the saved selection stays {}. Automatic fallback restores it when the GPU has headroom and never switches above it.",
                string_at(&model, "label"),
                result
                    .get("model")
                    .map(|model| string_at(model, "label"))
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| "A smaller model".to_string()),
                string_at(&model, "label"),
            )
        } else {
            format!(
                "{} is active. Characters, voices, memories and personality profiles are unchanged.",
                string_at(&model, "label")
            )
        };
        self.model_studio(ctx, "", &status).await
    }

    async fn model_fallback(&mut self, ctx: &mut Ctx<'_>, on: bool) -> Result<()> {
        self.defer(ctx).await?;
        ensure(
            ctx.c.operator || ctx.c.admin,
            "Authorized bot operator or server administrator required to change the model.",
        )?;
        let api = self.model_api()?;
        api.set_auto_degrade(on).await?;
        self.model_studio(
            ctx,
            "",
            if on {
                "Automatic fallback enabled. It only ever uses the saved model or a smaller installed quantization."
            } else {
                "Automatic fallback disabled. The saved selection stays loaded whenever it fits."
            },
        )
        .await
    }

    async fn model_remove(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.defer(ctx).await?;
        let api = self.model_api()?;
        let models: Vec<Value> = api
            .list()
            .await?
            .into_iter()
            .filter(|model| truthy_at(model, "installed") && !truthy_at(model, "active"))
            .collect();
        if models.is_empty() {
            return self
                .model_studio(ctx, "", "No downloaded model can be removed while it is active.")
                .await;
        }
        let items: Vec<Value> = models
            .iter()
            .take(25)
            .map(|model| {
                json!({
                    "label": string_at(model, "label"),
                    "value": model.get("id").cloned().unwrap_or(Value::Null),
                    "description": gb(number_at(model, "sizeOnDisk").unwrap_or(0.0)),
                })
            })
            .collect();
        let picker = self.select_action(
            &ctx.c,
            "Choose a downloaded model to remove",
            &items,
            ActionSpec::select("model_remove_pick", vec![]),
        )?;
        let nav = self.nav(&ctx.c);
        self.send(
            ctx,
            page(
                embed(
                    "Remove model",
                    "Only downloaded, inactive models are listed. Character and voice data are not affected; model files can be downloaded again later.",
                    vec![],
                ),
                vec![row(vec![picker]), nav],
            ),
        )
        .await
    }
    // -- settings ----------------------------------------------------------

    fn setting_keys(category: &str) -> Option<&'static [&'static str]> {
        const CONVERSATION: [&str; 7] = [
            "proactive",
            "spontaneousReactions",
            "responseFrequency",
            "silenceTolerance",
            "interruptionSensitivity",
            "cooldown",
            "groupParticipation",
        ];
        const AUDIO: [&str; 6] = [
            "inputSensitivity",
            "outputVolume",
            "buffering",
            "noiseReduction",
            "bargeInSensitivity",
            "maxSpeakingDuration",
        ];
        const BEHAVIOR: [&str; 4] = [
            "personalityAdaptation",
            "memoryCollection",
            "emotionalState",
            "initiative",
        ];
        const PERFORMANCE: [&str; 9] = [
            "llm",
            "audioModel",
            "quantization",
            "gpuUsage",
            "cpuOffloading",
            "contextLength",
            "temperature",
            "topK",
            "seed",
        ];
        const PRIVACY: [&str; 4] = [
            "memoryCollection",
            "recordingPersistence",
            "userPreferences",
            "dataRetention",
        ];
        match category {
            "Conversation" => Some(&CONVERSATION),
            "Audio" => Some(&AUDIO),
            "Behavior" => Some(&BEHAVIOR),
            "Performance" => Some(&PERFORMANCE),
            "Privacy" => Some(&PRIVACY),
            _ => None,
        }
    }

    fn setting_scope(&self, ctx: &Ctx<'_>, key: &str, descriptor: &Value) -> String {
        let scope_type = descriptor
            .get("scope")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if Self::setting_keys("Performance")
                    .is_some_and(|keys| keys.contains(&key))
                {
                    "bot".to_string()
                } else {
                    "guild".to_string()
                }
            });
        if scope_type == "bot" {
            "@bot".to_string()
        } else {
            ctx.c.guild.clone()
        }
    }

    fn may_edit(&self, ctx: &Ctx<'_>, key: &str, descriptor: &Value) -> bool {
        let scope_type = descriptor
            .get("scope")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if Self::setting_keys("Performance")
                    .is_some_and(|keys| keys.contains(&key))
                {
                    "bot".to_string()
                } else {
                    "guild".to_string()
                }
            });
        matches!(scope_type.as_str(), "bot" | "guild")
            && ctx.c.admin
            && (scope_type != "bot" || ctx.c.operator)
    }

    fn authorize_setting(&self, ctx: &Ctx<'_>, key: &str, descriptor: &Value) -> Result<()> {
        ensure(
            self.may_edit(ctx, key, descriptor),
            "Authorized bot operator or server administrator required.",
        )
    }

    fn parse_setting(descriptor: &Value, input: &str) -> Result<Value> {
        match descriptor.get("type").and_then(Value::as_str) {
            Some("boolean") => {
                ensure(
                    matches!(input, "true" | "false"),
                    "Enter true or false.",
                )?;
                Ok(Value::Bool(input == "true"))
            }
            Some("number") => {
                let trimmed = input.trim();
                ensure(!trimmed.is_empty(), "Enter a number.")?;
                let number: f64 = trimmed
                    .parse()
                    .map_err(|_| UserError::new("Enter a number."))?;
                ensure(number.is_finite(), "Enter a number.")?;
                let min = number_at(descriptor, "min").unwrap_or(f64::NEG_INFINITY);
                let max = number_at(descriptor, "max").unwrap_or(f64::INFINITY);
                let integer = truthy_at(descriptor, "integer");
                ensure(
                    number >= min && number <= max && (!integer || number.fract() == 0.0),
                    format!(
                        "Allowed: {}\u{2013}{}{}.",
                        number_text(min),
                        number_text(max),
                        if integer { " (integer)" } else { "" }
                    ),
                )?;
                Ok(serde_json::Number::from_f64(number)
                    .map(Value::Number)
                    .unwrap_or(Value::Null))
            }
            Some("enum") => {
                let choices = descriptor
                    .get("choices")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                ensure(
                    choices.iter().any(|choice| value_string(choice) == input),
                    "Select a listed value.",
                )?;
                Ok(Value::from(input))
            }
            _ => fail("Setting is not supported by this runtime."),
        }
    }

    async fn settings(&mut self, ctx: &mut Ctx<'_>, category: &str) -> Result<()> {
        self.defer(ctx).await?;
        let keys = Self::setting_keys(category)
            .ok_or_else(|| UserError::new("Invalid settings page."))?;
        let descriptors = self
            .runtime
            .setting_descriptors(&ctx.c.guild, &ctx.c.user)
            .await;
        let prefs = self.prefs(&ctx.c.scope)?;
        let personal = json!({
            "personalityAdaptation": prefs.get("mode").cloned().unwrap_or(Value::Null),
            "memoryCollection": prefs.get("autoMemory").cloned().unwrap_or(Value::Null),
            "userPreferences": "Private, per server and user",
        });
        let mut rows = vec![
            self.nav(&ctx.c),
            row(vec![self.select_route(
                &ctx.c,
                "Settings category",
                &Self::setting_keys("Conversation")
                    .unwrap_or_default()
                    .iter()
                    .map(|key| json!({"label": key, "value": key}))
                    .collect::<Vec<_>>(),
                "settings",
                vec![],
            )?]),
        ];
        let mut fields = Vec::new();
        for key in keys {
            let value = if personal.get(*key).is_some() {
                value_string(personal.get(*key).unwrap_or(&Value::Null))
            } else if let Some(descriptor) = descriptors.get(*key).filter(|value| truthy(value)) {
                let scope = self.setting_scope(ctx, key, descriptor);
                let current = self
                    .store
                    .globals(&scope)?
                    .get(*key)
                    .cloned()
                    .or_else(|| descriptor.get("current").cloned())
                    .unwrap_or_else(|| Value::from("Not reported"));
                format!(
                    "{}{}",
                    value_string(&current),
                    if truthy_at(descriptor, "reload") {
                        " \u{00b7} reload required"
                    } else {
                        ""
                    }
                )
            } else {
                "Not connected / unsupported".to_string()
            };
            fields.push(f(&label(key), value));
        }
        let editable: Vec<Value> = keys
            .iter()
            .filter(|key| {
                descriptors.get(**key).is_some_and(|descriptor| truthy(descriptor))
                    && self.may_edit(ctx, key, descriptors.get(**key).unwrap())
                    && personal.get(**key).is_none()
            })
            .map(|key| json!({"label": label(key), "value": key}))
            .collect();
        if !editable.is_empty() {
            let spec = ActionSpec::select("edit_setting_pick", vec![]);
            rows.push(row(vec![self.select_action(
                &ctx.c,
                "Edit supported global setting",
                &editable,
                spec,
            )?]));
        }
        if keys.contains(&"memoryCollection") || keys.contains(&"personalityAdaptation") {
            rows.push(row(vec![
                self.button_route(&ctx.c, "Personal behavior", "personality", vec![], 2),
                self.button_route(&ctx.c, "Memory settings", "memories", vec![], 2),
            ]));
        }
        let description = if ctx.c.admin {
            "Only runtime-supported controls can be changed. Bot-wide model changes also require operator authorization."
        } else {
            "Global changes require an administrator. Personal settings remain available."
        };
        self.send(
            ctx,
            page(
                embed(
                    &format!("{} \u{00b7} {category}", title("settings")),
                    description,
                    fields,
                ),
                rows,
            ),
        )
        .await
    }

    async fn edit_setting(&mut self, ctx: &mut Ctx<'_>, key: &str, descriptor: &Value) -> Result<()> {
        self.authorize_setting(ctx, key, descriptor)?;
        let details = match descriptor.get("type").and_then(Value::as_str) {
            Some("enum") => format!(
                "Choices: {}",
                descriptor
                    .get("choices")
                    .and_then(Value::as_array)
                    .map(|choices| choices.iter().map(value_string).collect::<Vec<_>>().join(", "))
                    .unwrap_or_default()
            ),
            Some("boolean") => "Enter true or false.".to_string(),
            _ => format!(
                "Range: {}\u{2013}{}",
                number_text(number_at(descriptor, "min").unwrap_or(0.0)),
                number_text(number_at(descriptor, "max").unwrap_or(0.0))
            ),
        };
        let scope = self.setting_scope(ctx, key, descriptor);
        let current = self
            .store
            .globals(&scope)?
            .get(key)
            .cloned()
            .or_else(|| descriptor.get("current").cloned())
            .unwrap_or_else(|| Value::from(""));
        let input = ModalInput::new("value", 150)
            .required(true)
            .value(&value_string(&current))
            .placeholder(&cut(&details, 100));
        self.modal(
            ctx,
            &format!("Edit {}", label(key)),
            ActionSpec::new(
                "edit_setting_apply",
                vec![Value::from(key), descriptor.clone()],
            ),
            vec![input],
        )
        .await
    }

    async fn edit_setting_apply(&mut self, ctx: &mut Ctx<'_>, args: &[Value]) -> Result<()> {
        let key = args.first().map(value_string).unwrap_or_default();
        let raw = self.field_from_modal(ctx, "value");
        let descriptors = self
            .runtime
            .setting_descriptors(&ctx.c.guild, &ctx.c.user)
            .await;
        let descriptor = descriptors
            .get(&key)
            .filter(|value| truthy(value))
            .cloned()
            .ok_or_else(|| UserError::new("Setting is no longer supported."))?;
        self.authorize_setting(ctx, &key, &descriptor)?;
        let value = Self::parse_setting(&descriptor, &raw)?;
        let plan = self
            .runtime
            .plan_setting(&json!({
                "guildId": ctx.c.guild,
                "key": key,
                "value": value,
                "scope": self.setting_scope(ctx, &key, &descriptor),
            }))
            .await?;
        ensure(
            plan.get("supported").and_then(Value::as_bool) == Some(true)
                && plan.get("description").and_then(Value::as_str).is_some(),
            "Runtime rejected the change.",
        )?;
        let description = format!(
            "{} \u{2192} {}\n{}\n{}",
            label(&key),
            value_string(&value),
            cut(&string_at(&plan, "description"), 1200),
            if truthy_at(&plan, "reload") {
                "A controlled model reload is required."
            } else {
                ""
            }
        );
        let confirmation = self.confirm_page(
            ctx,
            &format!("Apply {}", label(&key)),
            &description,
            ActionSpec::new(
                "apply_setting_confirm",
                vec![
                    Value::from(key),
                    value,
                    plan.get("description").cloned().unwrap_or(Value::Null),
                    Value::Bool(truthy_at(&plan, "reload")),
                    Value::from(raw),
                ],
            ),
            ActionSpec::new("settings", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn apply_setting_confirm(&mut self, ctx: &mut Ctx<'_>, args: &[Value]) -> Result<()> {
        let key = args.first().map(value_string).unwrap_or_default();
        let value = args.get(1).cloned().unwrap_or(Value::Null);
        let description = args.get(2).map(value_string).unwrap_or_default();
        let reload = args.get(3).and_then(Value::as_bool).unwrap_or(false);
        let raw = args.get(4).map(value_string).unwrap_or_default();
        let descriptors = self
            .runtime
            .setting_descriptors(&ctx.c.guild, &ctx.c.user)
            .await;
        let descriptor = descriptors
            .get(&key)
            .filter(|value| truthy(value))
            .cloned()
            .ok_or_else(|| UserError::new("Setting is no longer supported."))?;
        self.authorize_setting(ctx, &key, &descriptor)?;
        let scope = self.setting_scope(ctx, &key, &descriptor);
        ensure(
            Self::parse_setting(&descriptor, &raw).ok().as_ref() == Some(&value),
            "Setting changed; review again.",
        )?;
        let plan = self
            .runtime
            .plan_setting(&json!({
                "guildId": ctx.c.guild,
                "key": key,
                "value": value,
                "scope": scope,
            }))
            .await?;
        ensure(
            plan.get("supported").and_then(Value::as_bool) == Some(true)
                && string_at(&plan, "description") == description
                && truthy_at(&plan, "reload") == reload,
            "Model requirements changed. Review the setting again.",
        )?;
        let applied = self
            .runtime
            .apply_setting(&json!({
                "guildId": ctx.c.guild,
                "key": key,
                "value": value,
                "scope": scope,
                "plan": plan,
            }))
            .await?;
        ensure(
            applied.get("applied").and_then(Value::as_bool) == Some(true),
            "Runtime did not confirm the change; the setting was not persisted.",
        )?;
        self.store.set_global(&scope, &key, value)?;
        self.send(ctx, note("Applied and saved.")).await
    }

    async fn diagnostics(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.defer(ctx).await?;
        let info = self.runtime.status(&ctx.c.guild, &ctx.c.user).await;
        let nav = self.nav(&ctx.c);
        self.send(
            ctx,
            page(
                embed(
                    "Diagnostics",
                    "Only allowlisted status values are displayed. No tokens, raw logs or private configuration.",
                    vec![
                        f(
                            "Runtime integration",
                            if true { "Host callback registered" } else { "Host callback missing" },
                        ),
                        f(
                            "Voice preview",
                            if self.runtime.supports_preview() {
                                "Host preview registered"
                            } else {
                                "Not connected"
                            },
                        ),
                        f("GPU", cut(&string_at(&info, "gpu"), 200).if_empty("Not reported")),
                        f("VRAM", cut(&string_at(&info, "vram"), 200).if_empty("Not reported")),
                    ],
                ),
                vec![nav],
            ),
        )
        .await
    }

    // -- character and voice profiles --------------------------------------

    async fn profiles(&mut self, ctx: &mut Ctx<'_>, kind: &str, offset: usize) -> Result<()> {
        if kind == "voice" {
            return self.voice_studio(ctx, offset, "").await;
        }
        let prefs = self.prefs(&ctx.c.scope)?;
        let active = prefs.get(kind).and_then(Value::as_str).map(str::to_string);
        let items = self
            .store
            .list(&ctx.c.scope, kind, offset, 25, "", "")?;
        let mut rows = vec![self.nav(&ctx.c)];
        if !items.is_empty() {
            let options: Vec<Value> = items
                .iter()
                .map(|profile| {
                    let id = string_at(profile, "id");
                    json!({
                        "label": format!("{}{}", if active.as_deref() == Some(id.as_str()) { "\u{2713} " } else { "" }, string_at(profile, "name")),
                        "value": id,
                    })
                })
                .collect();
            rows.push(row(vec![self.select_route(
                &ctx.c,
                "Open saved profile",
                &options,
                "detail",
                vec![Value::from(kind)],
            )?]));
        }
        rows.push(row(vec![
            self.button_route(
                &ctx.c,
                "Create",
                "createCharacterModal",
                vec![Value::from(kind)],
                1,
            ),
            self.button_route(
                &ctx.c,
                "Import",
                "importCharacterModal",
                vec![Value::from(kind)],
                2,
            ),
        ]));
        if offset > 0 || items.len() == 25 {
            let mut buttons = Vec::new();
            if offset > 0 {
                buttons.push(self.button_route(
                    &ctx.c,
                    "Previous",
                    "profiles",
                    vec![Value::from(kind), Value::from(offset.saturating_sub(25) as i64)],
                    2,
                ));
            }
            if items.len() == 25 {
                buttons.push(self.button_route(
                    &ctx.c,
                    "Next page",
                    "profiles",
                    vec![Value::from(kind), Value::from((offset + 25) as i64)],
                    2,
                ));
            }
            rows.push(row(buttons));
        }
        let active_name = active
            .as_deref()
            .and_then(|id| self.store.get(&ctx.c.scope, kind, id).ok())
            .map(|profile| string_at(&profile, "name"))
            .unwrap_or_else(|| "Not selected".to_string());
        self.send(
            ctx,
            page(
                embed(
                    title(kind),
                    &format!(
                        "Saved profiles: page {}. Character selection is independent of voice.\nActive: {active_name}",
                        offset / 25 + 1
                    ),
                    vec![],
                ),
                rows,
            ),
        )
        .await
    }

    async fn voice_studio(&mut self, ctx: &mut Ctx<'_>, offset: usize, status: &str) -> Result<()> {
        let active_id = self
            .prefs(&ctx.c.scope)?
            .get("voice")
            .and_then(Value::as_str)
            .map(str::to_string);
        let all = self.voice_list(ctx)?;
        let active = active_id.as_deref().and_then(|id| {
            all.iter().find(|voice| string_at(voice, "id") == id).cloned()
        });
        let items: Vec<Value> = all.iter().skip(offset).take(25).cloned().collect();
        if offset > 0 && items.is_empty() {
            return Box::pin(self.voice_studio(ctx, offset.saturating_sub(25), status)).await;
        }
        let mut rows = Vec::new();
        if !items.is_empty() {
            let options: Vec<Value> = items
                .iter()
                .map(|voice| {
                    let id = string_at(voice, "id");
                    let is_active = active_id.as_deref() == Some(id.as_str());
                    json!({
                        "label": string_at(voice, "name"),
                        "value": id,
                        "description": if is_active { "Currently active" } else { "Activate this voice" },
                        "default": is_active,
                    })
                })
                .collect();
            rows.push(row(vec![self.select_route(
                &ctx.c,
                "Select active voice",
                &options,
                "activateVoice",
                vec![Value::from(offset as i64)],
            )?]));
        }
        let mut upload_row = vec![self.button_route(
            &ctx.c,
            "Upload voice",
            "voiceUploadModal",
            vec![],
            if active.is_some() { 2 } else { 1 },
        )];
        if active.is_some() {
            if self.runtime.supports_join_call() {
                upload_row.push(self.button_route(
                    &ctx.c,
                    "Join call",
                    "callAction",
                    vec![Value::from("join")],
                    1,
                ));
            }
            upload_row.push(self.button_route(&ctx.c, "Preview", "previewActiveVoice", vec![], 2));
            upload_row.push(self.button_route(
                &ctx.c,
                "Preview in call",
                "confirmVoicePreview",
                vec![],
                2,
            ));
        }
        rows.push(row(upload_row));
        if !all.is_empty() {
            let mut manage = vec![
                self.button_route(&ctx.c, "Manage profiles", "voiceManage", vec![], 2),
            ];
            if all.len() >= 2 {
                manage.push(self.button_route(&ctx.c, "Compare voices", "compare", vec![], 2));
            }
            manage.push(self.button_route(
                &ctx.c,
                "Import help",
                "importHelp",
                vec![Value::from(offset as i64)],
                2,
            ));
            rows.push(row(manage));
        }
        if offset > 0 || offset + 25 < all.len() {
            let mut buttons = Vec::new();
            if offset > 0 {
                buttons.push(self.button_route(
                    &ctx.c,
                    "Previous",
                    "voiceStudio",
                    vec![Value::from(offset.saturating_sub(25) as i64)],
                    2,
                ));
            }
            if offset + 25 < all.len() {
                buttons.push(self.button_route(
                    &ctx.c,
                    "Next page",
                    "voiceStudio",
                    vec![Value::from((offset + 25) as i64)],
                    2,
                ));
            }
            rows.push(row(buttons));
        }
        rows.push(self.nav(&ctx.c));

        let live_hint = if self.runtime.live_voice() {
            "\nFor a real conversation, click **Join call** or use **/join**. Previews only play a short sample."
        } else {
            ""
        };
        let architecture_hint = if self.runtime.voice_mode() == "cascade" {
            "\nThese profiles are for speech-to-speech. Cascade uses the TTS voice and presets selected in the desktop app under **Voices**."
        } else {
            ""
        };
        let description = if all.is_empty() {
            format!(
                "**No voice profiles yet.**\nClick **Upload voice**, choose a clean recording of one speaker ({} \u{00b7} Audio only \u{00b7} 3\u{2013}180 seconds), then confirm permission. Your first voice is activated automatically.\nIf the upload dialog is unavailable, use /voice upload.",
                crate::media::REFERENCE_FORMATS
            )
        } else if let Some(active) = &active {
            format!(
                "**Active voice: {}**\nSelect a different voice, listen to a private preview, or play a preview in your current voice channel.",
                string_at(active, "name")
            )
        } else {
            "**No active voice.**\nChoose a saved voice from the dropdown above the buttons.".to_string()
        };
        let mut page = page(
            embed(
                title("voice"),
                &format!("{description}{architecture_hint}{live_hint}"),
                vec![
                    f("Saved voices", all.len().to_string()),
                    f("Character", "Unchanged when switching voices"),
                ],
            ),
            rows,
        );
        if !status.is_empty() {
            page.content = cut(status, 1500);
        }
        self.send(ctx, page).await
    }

    async fn voice_manage(&mut self, ctx: &mut Ctx<'_>, offset: usize) -> Result<()> {
        let all = self.voice_list(ctx)?;
        let items: Vec<Value> = all.iter().skip(offset).take(25).cloned().collect();
        let mut rows = Vec::new();
        if !items.is_empty() {
            let options: Vec<Value> = items
                .iter()
                .map(|voice| json!({"label": string_at(voice, "name"), "value": string_at(voice, "id")}))
                .collect();
            rows.push(row(vec![self.select_route(
                &ctx.c,
                "Open saved profile",
                &options,
                "detail",
                vec![Value::from("voice")],
            )?]));
        }
        if offset > 0 || offset + 25 < all.len() {
            let mut buttons = Vec::new();
            if offset > 0 {
                buttons.push(self.button_route(
                    &ctx.c,
                    "Previous",
                    "voiceManage",
                    vec![Value::from(offset.saturating_sub(25) as i64)],
                    2,
                ));
            }
            if offset + 25 < all.len() {
                buttons.push(self.button_route(
                    &ctx.c,
                    "Next page",
                    "voiceManage",
                    vec![Value::from((offset + 25) as i64)],
                    2,
                ));
            }
            rows.push(row(buttons));
        }
        rows.push(row(vec![
            self.button_route(&ctx.c, "Back to Voice Studio", "voiceStudio", vec![], 2),
            self.button_route(&ctx.c, "Dashboard", "dashboard", vec![], 2),
        ]));
        self.send(
            ctx,
            page(
                embed(
                    "Manage voices",
                    "Select a profile to rename, edit, duplicate, export or delete it. Your active voice is not changed by opening a profile.",
                    vec![],
                ),
                rows,
            ),
        )
        .await
    }

    async fn detail(&mut self, ctx: &mut Ctx<'_>, kind: &str, id: &str, status: &str) -> Result<()> {
        let profile = self.store.get(&ctx.c.scope, kind, id)?;
        let active = self.prefs(&ctx.c.scope)?.get(kind).and_then(Value::as_str) == Some(id);
        let specs = Self::field_specs(kind);
        let mut fields: Vec<(String, String)> = specs
            .iter()
            .map(|(key, _)| f(&label(key), Self::field_value(&profile, key)))
            .collect();
        if kind == "voice" {
            let reference = profile
                .get("reference")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty());
            fields.push(f(
                "Reference",
                if let Some(reference) = reference {
                    let seconds = profile
                        .get("quality")
                        .and_then(|quality| quality.get("seconds"))
                        .map(value_string)
                        .unwrap_or_else(|| "?".to_string());
                    let _ = reference;
                    format!("{seconds} seconds \u{00b7} permission confirmed")
                } else {
                    "Missing".to_string()
                },
            ));
            fields.push(f(
                "Voice language",
                "Recording metadata only; conversation language is set in Character Studio.",
            ));
            fields.push(f(
                "Native guidance scale",
                profile
                    .get("native")
                    .and_then(|native| native.get("guidanceScale"))
                    .map(value_string)
                    .unwrap_or_else(|| "1.5".to_string()),
            ));
            fields.push(f(
                "Quality warnings",
                profile
                    .get("quality")
                    .and_then(|quality| quality.get("warnings"))
                    .and_then(Value::as_array)
                    .map(|warnings| warnings.iter().map(value_string).collect::<Vec<_>>().join("\n"))
                    .filter(|warnings| !warnings.is_empty())
                    .unwrap_or_else(|| "None reported".to_string()),
            ));
            fields.push(f(
                "Pitch and speed",
                "No native controls; external processing not enabled.",
            ));
        }
        let mut actions = vec![
            json!({"label": "Edit profile fields", "value": "edit"}),
            json!({"label": "Duplicate", "value": "copy"}),
            json!({"label": "Export configuration", "value": "export"}),
        ];
        if kind == "character" {
            actions.push(json!({"label": "Version history / revert", "value": "history"}));
        }
        if kind == "voice" {
            actions.push(json!({"label": "Preview as audio attachment", "value": "preview"}));
            actions.push(json!({"label": "Preview in your voice channel", "value": "channel"}));
            actions.push(json!({"label": "Reference guidance scale (native)", "value": "guidance"}));
            actions.push(json!({"label": "Export reference recording", "value": "audio"}));
        }
        if ctx.c.admin {
            actions.push(json!({"label": "Delete profile", "value": "delete"}));
        }
        let action_select = self.select_action(
            &ctx.c,
            "Profile actions",
            &actions,
            ActionSpec::select("profile_action", vec![Value::from(kind), Value::from(id)]),
        )?;
        let mut top = vec![
            self.button_route(
                &ctx.c,
                if active { "Active" } else { "Activate" },
                "activateProfile",
                vec![Value::from(kind), Value::from(id)],
                if active { 2 } else { 1 },
            ),
            self.button_route(
                &ctx.c,
                "Back",
                "manageProfiles",
                vec![Value::from(kind)],
                2,
            ),
        ];
        if kind == "voice" {
            top.push(self.button_route(
                &ctx.c,
                "Preview",
                "previewProfile",
                vec![Value::from(kind), Value::from(id)],
                2,
            ));
        }
        let mut page = page(
            embed(
                &string_at(&profile, "name"),
                if active { "Active profile" } else { "Saved profile" },
                fields,
            ),
            vec![
                self.nav(&ctx.c),
                row(top),
                row(vec![action_select]),
            ],
        );
        if !status.is_empty() {
            page.content = status.to_string();
        }
        self.send(ctx, page).await
    }

    async fn edit_fields(&mut self, ctx: &mut Ctx<'_>, kind: &str, id: &str) -> Result<()> {
        let profile = self.store.get(&ctx.c.scope, kind, id)?;
        let items: Vec<Value> = Self::field_specs(kind)
            .iter()
            .map(|(key, _)| json!({"label": label(key), "value": key}))
            .collect();
        let field_select = self.select_route(
            &ctx.c,
            "Choose field",
            &items,
            "editFieldModal",
            vec![Value::from(kind), Value::from(id)],
        )?;
        let buttons = row(vec![
            self.button_route(
                &ctx.c,
                "Back to profile",
                "detail",
                vec![Value::from(kind), Value::from(id)],
                2,
            ),
            self.button_route(&ctx.c, "Dashboard", "dashboard", vec![], 2),
        ]);
        self.send(
            ctx,
            page(
                embed(
                    &format!("Edit {}", string_at(&profile, "name")),
                    "Choose an individual field to edit. Other fields and the active voice/character are not changed.",
                    vec![],
                ),
                vec![row(vec![field_select]), buttons],
            ),
        )
        .await
    }

    async fn history(&mut self, ctx: &mut Ctx<'_>, kind: &str, id: &str) -> Result<()> {
        let profile = self.store.get(&ctx.c.scope, kind, id)?;
        let history = self.store.history(&ctx.c.scope, kind, id)?;
        let mut rows = Vec::new();
        if !history.is_empty() {
            let options: Vec<Value> = history
                .iter()
                .map(|entry| {
                    json!({
                        "label": format!(
                            "Version {} \u{00b7} {}",
                            entry.get("rev").map(value_string).unwrap_or_default(),
                            iso_minute(entry.get("updated").and_then(Value::as_i64).unwrap_or(0))
                        ),
                        "value": entry.get("rev").map(value_string).unwrap_or_default(),
                    })
                })
                .collect();
            rows.push(row(vec![self.select_route(
                &ctx.c,
                "Restore version",
                &options,
                "restoreVersionConfirm",
                vec![
                    Value::from(kind),
                    Value::from(id),
                    profile.get("rev").cloned().unwrap_or(Value::from(0)),
                ],
            )?]));
        }
        rows.push(self.nav(&ctx.c));
        self.send(
            ctx,
            page(
                embed(
                    "Version history",
                    if history.is_empty() {
                        "No earlier versions."
                    } else {
                        "Select a version to restore; the current version is retained in history."
                    },
                    vec![],
                ),
                rows,
            ),
        )
        .await
    }

    async fn restore_version_confirm(
        &mut self,
        ctx: &mut Ctx<'_>,
        kind: &str,
        id: &str,
        version: &str,
    ) -> Result<()> {
        let confirmation = self.confirm_page(
            ctx,
            "Restore version",
            &format!("Restore version {version}?"),
            ActionSpec::new(
                "restore_version_go",
                vec![
                    Value::from(kind),
                    Value::from(id),
                    Value::from(version.parse::<i64>().unwrap_or(0)),
                    Value::from(version),
                ],
            ),
            ActionSpec::new("detail", vec![Value::from(kind), Value::from(id)]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn compare(&mut self, ctx: &mut Ctx<'_>, first: &str) -> Result<()> {
        let voices: Vec<Value> = self
            .store
            .list(&ctx.c.scope, "voice", 0, 100, "", "")?
            .into_iter()
            .filter(|voice| {
                voice.get("reference").is_some_and(truthy)
                    && string_at(voice, "id") != first
            })
            .collect();
        let needed = if first.is_empty() { 2 } else { 1 };
        if voices.len() < needed {
            return self
                .voice_studio(ctx, 0, "Create at least two voice profiles to compare them.")
                .await;
        }
        let mut rows = Vec::new();
        let mut index = 0;
        while index < voices.len().min(100) {
            let options: Vec<Value> = voices
                .iter()
                .skip(index)
                .take(25)
                .map(|voice| json!({"label": string_at(voice, "name"), "value": string_at(voice, "id")}))
                .collect();
            rows.push(row(vec![self.select_route(
                &ctx.c,
                if first.is_empty() { "Choose A" } else { "Choose B" },
                &options,
                "pickCompare",
                vec![Value::from(first)],
            )?]));
            index += 25;
        }
        rows.push(row(vec![self.button_route(
            &ctx.c,
            "Back to Voice Studio",
            "voiceStudio",
            vec![],
            2,
        )]));
        self.send(
            ctx,
            page(
                embed(
                    "A/B voice comparison",
                    "Both previews use the same character. Exact wording is not guaranteed for speech-to-speech models.",
                    vec![],
                ),
                rows,
            ),
        )
        .await
    }

    async fn pick_compare(&mut self, ctx: &mut Ctx<'_>, first: &str, id: &str) -> Result<()> {
        if first.is_empty() {
            return self.compare(ctx, id).await;
        }
        let voices = vec![
            self.store.get(&ctx.c.scope, "voice", first)?,
            self.store.get(&ctx.c.scope, "voice", id)?,
        ];
        self.preview(ctx, &voices, false).await
    }

    async fn preview_active_voice(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let voice = self.active(ctx, "voice")?;
        self.preview(ctx, &[voice], false).await
    }

    async fn preview_profile(&mut self, ctx: &mut Ctx<'_>, _kind: &str, id: &str) -> Result<()> {
        let voice = self.store.get(&ctx.c.scope, "voice", id)?;
        self.preview(ctx, &[voice], false).await
    }

    async fn preview(
        &mut self,
        ctx: &mut Ctx<'_>,
        voices: &[Value],
        channel: bool,
    ) -> Result<()> {
        self.defer(ctx).await?;
        ensure(
            self.runtime.supports_preview(),
            "Voice preview is not connected to the selected runtime.",
        )?;
        if channel {
            ensure(
                self.runtime.can_play_in_voice().await,
                "Join an authorized voice channel first.",
            )?;
        }
        let key = "preview:gpu";
        ensure(
            !self.busy.contains(key),
            "An operation is already in progress. Try again shortly.",
        )?;
        self.busy.insert(key.to_string());
        let result = self.preview_inner(ctx, voices, channel).await;
        self.busy.remove(key);
        result
    }

    async fn preview_inner(
        &mut self,
        ctx: &mut Ctx<'_>,
        voices: &[Value],
        channel: bool,
    ) -> Result<()> {
        let base = self.active(ctx, "character").unwrap_or(Value::Null);
        let inherited = self.runtime.server_name(&ctx.c.guild);
        let mut character = base.clone();
        if let (Some(name), Some(object)) = (inherited.clone(), character.as_object_mut()) {
            object.insert("name".to_string(), Value::from(name));
        }
        let prefs = self.prefs(&ctx.c.scope)?;
        let mut personality = prefs.clone();
        if let Some(object) = personality.as_object_mut() {
            object.insert(
                "languageMode".to_string(),
                Value::from(self.runtime.language_mode()),
            );
        }
        let mut files = Vec::new();
        for (index, voice) in voices.iter().enumerate() {
            let id = string_at(voice, "id");
            let fresh = self.store.get(&ctx.c.scope, "voice", &id)?;
            let reference = fresh
                .get("reference")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| UserError::new("Voice has no authorized reference."))?;
            ensure(
                fresh
                    .get("consent")
                    .and_then(|consent| consent.get("confirmed"))
                    .and_then(Value::as_bool)
                    == Some(true),
                "Voice has no authorized reference.",
            )?;
            let bytes = self.audio.bytes(reference).await?;
            let audio = self
                .runtime
                .preview(PreviewRequest {
                    guild_id: ctx.c.guild.clone(),
                    user_id: ctx.c.user.clone(),
                    character: character.clone(),
                    personality: personality.clone(),
                    voice: fresh.clone(),
                    reference: bytes,
                    seconds: 12,
                    play_in_channel: channel,
                    bot_name: inherited
                        .clone()
                        .or_else(|| {
                            self.store
                                .identity()
                                .ok()
                                .and_then(|identity| optional_string_at(&identity, "name"))
                        })
                        .unwrap_or_else(|| "Kiku".to_string()),
                })
                .await?;
            let Some(audio) = audio else {
                return fail("Runtime did not return valid preview audio.");
            };
            ensure(
                audio.wav.len() > 44
                    && audio.wav.len() <= 8 * 1024 * 1024
                    && audio.wav.get(0..4) == Some(b"RIFF")
                    && audio.wav.get(8..12) == Some(b"WAVE"),
                "Runtime did not return valid preview audio.",
            )?;
            if channel {
                ensure(
                    audio.played,
                    "Runtime did not confirm voice channel playback.",
                )?;
            }
            files.push(binary_file(
                &format!("preview-{}.wav", (b'A' + index as u8) as char),
                audio.wav,
            ));
        }
        let description = voices
            .iter()
            .enumerate()
            .map(|(index, voice)| {
                format!(
                    "{}: {}",
                    (b'A' + index as u8) as char,
                    string_at(voice, "name")
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
            + if channel {
                "\nPlayback confirmed by host."
            } else {
                ""
            };
        let mut page = page(
            embed("Voice preview", &description, vec![]),
            vec![row(vec![
                self.button_route(&ctx.c, "Back to Voice Studio", "voiceStudio", vec![], 1),
                self.button_route(&ctx.c, "Dashboard", "dashboard", vec![], 2),
            ])],
        );
        page.files = files;
        self.send(ctx, page).await
    }

    async fn voice_upload_modal(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let custom_id = self.register(
            &ctx.c,
            ActionSpec::new("upload_voice_submit", vec![]),
        );
        let modal = json!({
            "title": "Upload a voice",
            "custom_id": custom_id,
            "components": [
                {"type": 18, "label": "Voice name (optional)", "component": {"type": 4, "custom_id": "name", "style": 1, "required": false, "max_length": 80, "placeholder": "e.g. Amy"}},
                {"type": 18, "label": "Reference recording", "description": format!("{} \u{00b7} Audio only \u{00b7} 3\u{2013}180 seconds \u{00b7} 20 MB max", crate::media::REFERENCE_FORMATS), "component": {"type": 19, "custom_id": "audio", "required": true, "min_values": 1, "max_values": 1}},
                {"type": 18, "label": "Voice permission", "description": "I have permission from the voice owner and this recording contains only one speaker.", "component": {"type": 23, "custom_id": "permission", "default": false}}
            ]
        });
        let result = ctx.i.show_modal(modal).await;
        if result.is_err() {
            self.actions.remove(&custom_id);
            self.action_order.retain(|id| id != &custom_id);
            if ctx.i.data().replied || ctx.i.data().deferred {
                return result;
            }
            return self
                .voice_studio(
                    ctx,
                    0,
                    "Upload dialog unavailable. Use /voice upload with an audio file and permission confirmation.",
                )
                .await;
        }
        Ok(())
    }

    async fn upload_voice_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let data = ctx.i.data().clone();
        ensure(
            data.uploads.len() == 1,
            "Select exactly one reference recording. You can also use /voice upload.",
        )?;
        let audio = data.uploads[0].clone();
        let name = data
            .field("name")
            .unwrap_or("")
            .trim()
            .to_string();
        let name = if name.is_empty() {
            cut(
                &audio
                    .name
                    .rsplit_once('.')
                    .map(|(stem, _)| stem.to_string())
                    .unwrap_or_else(|| audio.name.clone()),
                80,
            )
        } else {
            name
        };
        self.upload(
            ctx,
            &audio,
            data.permission,
            &json!({"name": name, "language": ""}),
            &json!({"guidanceScale": 1.5}),
        )
        .await
    }

    async fn upload(
        &mut self,
        ctx: &mut Ctx<'_>,
        attachment: &UploadedFile,
        consent: bool,
        data: &Value,
        native: &Value,
    ) -> Result<()> {
        self.defer(ctx).await?;
        let key = format!("upload:{}", ctx.c.scope);
        ensure(
            !self.busy.contains(&key),
            "An operation is already in progress. Try again shortly.",
        )?;
        self.busy.insert(key.clone());
        let result = async {
            let imported = self
                .audio
                .import(
                    &Attachment {
                        name: attachment.name.clone(),
                        size: attachment.size,
                        url: attachment.url.clone(),
                    },
                    consent,
                )
                .await?;
            let auto_activate = self
                .prefs(&ctx.c.scope)?
                .get("voice")
                .map(|value| !truthy(value))
                .unwrap_or(true);
            let extra = json!({
                "reference": imported.reference,
                "quality": imported.quality,
                "consent": imported.consent,
                "native": native,
                "post": {},
            });
            let profile = match self.store.create(&ctx.c.scope, "voice", data, &extra) {
                Ok(profile) => profile,
                Err(error) => {
                    let _ = self.audio.delete(&imported.reference).await;
                    return Err(UserError::from(error));
                }
            };
            if auto_activate {
                self.store.activate(&ctx.c.scope, "voice", &string_at(&profile, "id"))?;
                let _ = self.changed(ctx, "voice").await;
            }
            let name = string_at(&profile, "name");
            let status = if auto_activate {
                format!("Voice saved and activated: {name}.")
            } else {
                format!("Voice saved: {name}. Your existing active voice is unchanged.")
            };
            self.voice_studio(ctx, 0, &status).await
        }
        .await;
        self.busy.remove(&key);
        result
    }

    async fn activate_voice(&mut self, ctx: &mut Ctx<'_>, offset: usize, id: &str) -> Result<()> {
        self.store.activate(&ctx.c.scope, "voice", id)?;
        let _ = self.changed(ctx, "voice").await;
        self.voice_studio(ctx, offset, "Voice activated. Your character is unchanged.")
            .await
    }

    async fn confirm_voice_preview(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        if !truthy_at(&self.prefs(&ctx.c.scope)?, "voice") {
            return self
                .voice_studio(ctx, 0, "Upload or select a voice first.")
                .await;
        }
        let confirmation = self.confirm_page(
            ctx,
            "Play voice in your call",
            "The bot will join your current voice channel, play one sample, and leave. Everyone in the call can hear it.",
            ActionSpec::new("preview_active_confirm", vec![]),
            ActionSpec::new("voiceStudio", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn preview_channel_confirm(&mut self, ctx: &mut Ctx<'_>, kind: &str, id: &str) -> Result<()> {
        let confirmation = self.confirm_page(
            ctx,
            "Voice channel preview",
            "Anyone in your current voice channel can hear this recording.",
            ActionSpec::new(
                "preview_channel_go",
                vec![Value::from(kind), Value::from(id)],
            ),
            ActionSpec::new("detail", vec![Value::from(kind), Value::from(id)]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn profile_action(
        &mut self,
        ctx: &mut Ctx<'_>,
        kind: &str,
        id: &str,
        value: &str,
    ) -> Result<()> {
        let profile = self.store.get(&ctx.c.scope, kind, id)?;
        match value {
            "edit" => self.edit_fields(ctx, kind, id).await,
            "copy" => {
                let copy = self.store.duplicate(&ctx.c.scope, kind, id)?;
                let new_id = string_at(&copy, "id");
                self.detail(ctx, kind, &new_id, "").await
            }
            "export" => {
                let fresh = self.store.get(&ctx.c.scope, kind, id)?;
                let document = if kind == "voice" {
                    let mut data = Map::new();
                    for (key, _) in Self::field_specs("voice") {
                        data.insert(
                            (*key).to_string(),
                            fresh.get(*key).cloned().unwrap_or_else(|| Value::from("")),
                        );
                    }
                    json!({
                        "schema": 1,
                        "kind": "voice",
                        "data": Value::Object(data),
                        "native": fresh.get("native").cloned().unwrap_or_else(|| json!({})),
                        "post": fresh.get("post").cloned().unwrap_or_else(|| json!({})),
                    })
                } else {
                    self.store.export(&ctx.c.scope, kind, id)?
                };
                let mut export_page = page(
                    embed("Export", "Configuration only. Audio is not embedded.", vec![]),
                    Vec::new(),
                );
                export_page.files = vec![json_file(&format!("{kind}.json"), &document)];
                self.send(ctx, export_page).await
            }
            "history" => self.history(ctx, kind, id).await,
            "preview" => {
                let fresh = self.store.get(&ctx.c.scope, kind, id)?;
                self.preview(ctx, &[fresh], false).await
            }
            "channel" => {
                let fresh = self.store.get(&ctx.c.scope, kind, id)?;
                let confirmation = self.confirm_page(
                    ctx,
                    "Voice channel preview",
                    "Anyone in your current voice channel can hear this recording.",
                    ActionSpec::new(
                        "preview_channel_go",
                        vec![Value::from(kind), Value::from(id)],
                    ),
                    ActionSpec::new("detail", vec![Value::from(kind), Value::from(id)]),
                )?;
                let _ = fresh;
                self.send(ctx, confirmation).await
            }
            "guidance" => {
                let revision = profile.get("rev").and_then(Value::as_i64).unwrap_or(0);
                let value = profile
                    .get("native")
                    .and_then(|native| native.get("guidanceScale"))
                    .map(value_string)
                    .unwrap_or_else(|| "1.5".to_string());
                self.modal(
                    ctx,
                    "Native reference guidance",
                    ActionSpec::new(
                        "guidance_submit",
                        vec![Value::from(kind), Value::from(id), Value::from(revision)],
                    ),
                    vec![ModalInput::new("scale", 8)
                        .required(true)
                        .value(&value)],
                )
                .await
            }
            "audio" => {
                let confirmation = self.confirm_page(
                    ctx,
                    "Export private reference",
                    "Only export recordings you have permission to share.",
                    ActionSpec::new(
                        "export_audio_confirm",
                        vec![Value::from(kind), Value::from(id)],
                    ),
                    ActionSpec::new("detail", vec![Value::from(kind), Value::from(id)]),
                )?;
                self.send(ctx, confirmation).await
            }
            "delete" => {
                let revision = profile.get("rev").and_then(Value::as_i64).unwrap_or(0);
                let confirmation = self.confirm_page(
                    ctx,
                    "Delete profile",
                    &format!(
                        "Delete {}? This removes its history and active selection.",
                        string_at(&profile, "name")
                    ),
                    ActionSpec::new(
                        "delete_profile_confirm",
                        vec![Value::from(kind), Value::from(id), Value::from(revision)],
                    ),
                    ActionSpec::new("detail", vec![Value::from(kind), Value::from(id)]),
                )?;
                self.send(ctx, confirmation).await
            }
            _ => fail("Unknown profile action."),
        }
    }

    async fn delete_profile_confirm(
        &mut self,
        ctx: &mut Ctx<'_>,
        kind: &str,
        id: &str,
        revision: i64,
    ) -> Result<()> {
        self.ensure_admin(ctx)?;
        let old = self.store.remove(&ctx.c.scope, kind, id, revision)?;
        if kind == "voice" {
            if let Some(reference) = old.get("reference").and_then(Value::as_str) {
                let still_used = self
                    .store
                    .list(&ctx.c.scope, "voice", 0, 100, "", "")?
                    .iter()
                    .any(|voice| voice.get("reference").and_then(Value::as_str) == Some(reference));
                if !still_used {
                    let _ = self.audio.delete(reference).await;
                }
            }
        }
        let message = self.changed(ctx, kind).await?;
        if kind == "voice" {
            self.voice_studio(ctx, 0, &message).await
        } else {
            self.profiles(ctx, kind, 0).await
        }
    }

    fn ensure_admin(&self, ctx: &Ctx<'_>) -> Result<()> {
        ensure(ctx.c.admin, "Administrator permission required.")
    }

    async fn edit_field_modal(
        &mut self,
        ctx: &mut Ctx<'_>,
        kind: &str,
        id: &str,
        key: &str,
    ) -> Result<()> {
        let profile = self.store.get(&ctx.c.scope, kind, id)?;
        let Some((_, max)) = Self::field_specs(kind)
            .iter()
            .find(|(name, _)| *name == key)
        else {
            return fail("Unknown profile field.");
        };
        let placeholder = match key {
            "language" => "de, en, es, pt, fr, zh, ja, ru, ko",
            "backchannel" => "low / mid / high",
            "gender" => "female / male / empty",
            _ => "",
        };
        let revision = profile.get("rev").and_then(Value::as_i64).unwrap_or(0);
        self.modal(
            ctx,
            &format!("Edit {}", label(key)),
            ActionSpec::new(
                "edit_field_submit",
                vec![
                    Value::from(kind),
                    Value::from(id),
                    Value::from(revision),
                    Value::from(key),
                ],
            ),
            vec![ModalInput::new(key, *max)
                .long(*max > 100)
                .required(key == "name")
                .value(&string_at(&profile, key))
                .placeholder(placeholder)],
        )
        .await
    }

    async fn edit_field_submit(
        &mut self,
        ctx: &mut Ctx<'_>,
        kind: &str,
        id: &str,
        revision: i64,
        key: &str,
    ) -> Result<()> {
        let value = self.field_from_modal(ctx, key);
        self.store.update(
            &ctx.c.scope,
            kind,
            id,
            &json!({key: value}),
            revision,
            &json!({}),
        )?;
        let message = self.changed(ctx, kind).await?;
        self.detail(ctx, kind, id, &message).await
    }

    async fn guidance_submit(
        &mut self,
        ctx: &mut Ctx<'_>,
        kind: &str,
        id: &str,
        revision: i64,
    ) -> Result<()> {
        let raw = self.field_from_modal(ctx, "scale");
        let scale: f64 = raw
            .trim()
            .parse()
            .map_err(|_| UserError::new("Enter a number from 1 to 2."))?;
        ensure(
            !raw.trim().is_empty() && scale.is_finite() && (1.0..=2.0).contains(&scale),
            "Enter a number from 1 to 2.",
        )?;
        self.store.update(
            &ctx.c.scope,
            kind,
            id,
            &json!({}),
            revision,
            &json!({"native": {"guidanceScale": scale}}),
        )?;
        let message = self.changed(ctx, kind).await?;
        self.detail(ctx, kind, id, &message).await
    }

    async fn describe_voice_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let profile = self.active(ctx, "voice")?;
        let description = self.field_from_modal(ctx, "description");
        let revision = profile.get("rev").and_then(Value::as_i64).unwrap_or(0);
        self.store.update(
            &ctx.c.scope,
            "voice",
            &string_at(&profile, "id"),
            &json!({"description": description}),
            revision,
            &json!({}),
        )?;
        self.send(
            ctx,
            note("Description saved as metadata only. A reference recording is required; this description does not synthesize or change the voice."),
        )
        .await
    }

    async fn voice_command(&mut self, ctx: &mut Ctx<'_>, data: &InteractionData) -> Result<()> {
        match data.subcommand.as_str() {
            "studio" => self.profiles(ctx, "voice", 0).await,
            "upload" => {
                let Some(audio) = data.attachment("audio") else {
                    return fail("Attach a reference recording.");
                };
                let stem = audio
                    .name
                    .rsplit_once('.')
                    .map(|(stem, _)| stem.to_string())
                    .unwrap_or_else(|| audio.name.clone());
                let name = data
                    .option_string("name")
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| cut(&stem, 80));
                let permission = data.option_bool("permission").unwrap_or(false);
                self.upload(
                    ctx,
                    &audio,
                    permission,
                    &json!({"name": name, "language": "en"}),
                    &json!({"guidanceScale": 1.5}),
                )
                .await
            }
            "import" => {
                self.defer(ctx).await?;
                let Some(configuration) = data.attachment("configuration") else {
                    return fail("Attach the exported voice JSON file.");
                };
                let document = self.read_json_attachment(&configuration).await?;
                ensure(
                    document.get("schema").and_then(Value::as_i64) == Some(1)
                        && document.get("kind").and_then(Value::as_str) == Some("voice")
                        && document.get("data").is_some_and(Value::is_object),
                    "Invalid voice export.",
                )?;
                let scale = document
                    .get("native")
                    .and_then(|native| native.get("guidanceScale"))
                    .and_then(Value::as_f64)
                    .unwrap_or(1.5);
                ensure(
                    (1.0..=2.0).contains(&scale),
                    "Invalid guidance scale.",
                )?;
                ensure(
                    document
                        .get("post")
                        .and_then(Value::as_object)
                        .map(|post| post.is_empty())
                        .unwrap_or(true),
                    "Unsupported external audio processing settings.",
                )?;
                let Some(audio) = data.attachment("audio") else {
                    return fail("Attach an authorized reference recording.");
                };
                let permission = data.option_bool("permission").unwrap_or(false);
                let voice_data = document.get("data").cloned().unwrap_or_else(|| json!({}));
                self.upload(
                    ctx,
                    &audio,
                    permission,
                    &voice_data,
                    &json!({"guidanceScale": scale}),
                )
                .await
            }
            "preview" => {
                if !truthy_at(&self.prefs(&ctx.c.scope)?, "voice") {
                    return self
                        .voice_studio(ctx, 0, "Upload or select a voice first.")
                        .await;
                }
                if data.option_bool("channel") == Some(true) {
                    return self.confirm_voice_preview(ctx).await;
                }
                self.preview_active_voice(ctx).await
            }
            "compare" => self.compare(ctx, "").await,
            "describe" => {
                if !truthy_at(&self.prefs(&ctx.c.scope)?, "voice") {
                    return self
                        .voice_studio(
                            ctx,
                            0,
                            "Upload or select a voice first. A text description alone does not create a voice.",
                        )
                        .await;
                }
                self.modal(
                    ctx,
                    "Describe a voice",
                    ActionSpec::new("describe_voice_submit", vec![]),
                    vec![ModalInput::new("description", 500)
                        .long(true)
                        .required(true)],
                )
                .await
            }
            _ => self.profiles(ctx, "voice", 0).await,
        }
    }

    async fn import_help(&mut self, ctx: &mut Ctx<'_>, offset: usize) -> Result<()> {
        self.voice_studio(
            ctx,
            offset,
            "Use /voice import with a voice configuration JSON and an authorized audio recording.",
        )
        .await
    }
    // -- personality studio ------------------------------------------------

    async fn personality(&mut self, ctx: &mut Ctx<'_>, status: &str) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        let proposals = self
            .store
            .list(&ctx.c.scope, "proposal", 0, 25, "", "")?;
        let mut rows = vec![
            self.nav(&ctx.c),
            row(vec![self.select_route(
                &ctx.c,
                "Adaptation mode",
                &["manual", "adaptive", "hybrid"]
                    .iter()
                    .map(|value| json!({"label": label(value), "value": value}))
                    .collect::<Vec<_>>(),
                "setAdaptationMode",
                vec![],
            )?]),
            row(vec![self.select_route(
                &ctx.c,
                "Edit stable personality",
                &Self::field_specs("personality")
                    .iter()
                    .map(|(key, _)| json!({"label": label(key), "value": key}))
                    .collect::<Vec<_>>(),
                "editStableModal",
                vec![],
            )?]),
            row(vec![
                self.button_route(&ctx.c, "Change history", "personalityHistory", vec![], 2),
                self.button_route(&ctx.c, "Clear learned layer", "confirmClearLearned", vec![], 2),
                self.button_route(&ctx.c, "Prune stale", "confirmPruneLearned", vec![], 2),
            ]),
        ];
        let adaptive = prefs.get("adaptive").cloned().unwrap_or_else(|| json!({}));
        let learned_keys: Vec<String> = adaptive
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .filter(|(_, value)| truthy(value))
                    .map(|(key, _)| key.clone())
                    .collect()
            })
            .unwrap_or_default();
        let preset_items: Vec<Value> = PRESET_NAMES
            .iter()
            .map(|name| {
                let values = brain::preset_personality(name)
                    .map(|preset| {
                        preset
                            .values()
                            .map(value_string)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                json!({
                    "label": label(name),
                    "value": name,
                    "description": cut(&values, 100),
                })
            })
            .collect();
        let preset_select = Some(self.select_route(
            &ctx.c,
            "Apply personality preset",
            &preset_items,
            "personalityPreset",
            vec![],
        )?);
        let trait_select = if learned_keys.is_empty() {
            None
        } else {
            let items: Vec<Value> = learned_keys
                .iter()
                .map(|key| {
                    json!({
                        "label": label(key),
                        "value": key,
                        "description": cut(&string_at(&adaptive, key), 100),
                    })
                })
                .collect();
            Some(self.select_route(&ctx.c, "Edit learned trait", &items, "learnedTrait", vec![])?)
        };
        let mut extra_row = Vec::new();
        if let Some(select) = preset_select {
            extra_row.push(select);
        }
        if let Some(select) = trait_select {
            extra_row.push(select);
        }
        extra_row.push(self.button_route(&ctx.c, "Bond", "bondPage", vec![], 2));
        extra_row.push(self.button_route(&ctx.c, "Memory limits", "memoryContext", vec![], 2));
        rows.push(row(extra_row));
        if !proposals.is_empty() {
            let items: Vec<Value> = proposals
                .iter()
                .map(|proposal| {
                    json!({
                        "label": cut(&string_at(proposal, "reason"), 100),
                        "value": string_at(proposal, "id"),
                    })
                })
                .collect();
            rows.push(row(vec![self.select_route(
                &ctx.c,
                "Review proposed change",
                &items,
                "proposal",
                vec![],
            )?]));
        }

        let stable = prefs.get("stable").cloned().unwrap_or_else(|| json!({}));
        let summary = |layer: &Value| {
            layer
                .as_object()
                .map(|object| {
                    object
                        .iter()
                        .filter(|(_, value)| truthy(value))
                        .map(|(key, value)| format!("{}: {}", label(key), value_string(value)))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "Not configured".to_string())
        };
        let adaptive_meta = prefs
            .get("adaptiveMeta")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let learned = adaptive
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .filter(|(_, value)| truthy(value))
                    .map(|(key, value)| {
                        let meta = adaptive_meta.get(key).filter(|value| truthy(value));
                        let extra = meta.map(|meta| {
                            let confidence = number_at(meta, "confidence").unwrap_or(0.6);
                            let age = number_at(meta, "updated")
                                .map(|updated| ((brain::now_ms() as f64 - updated) / 86_400_000.0).round() as i64);
                            format!(
                                " ({}%{})",
                                (confidence * 100.0).round(),
                                age.map(|age| format!(", {age}d")).unwrap_or_default()
                            )
                        });
                        format!(
                            "{}: {}{}",
                            label(key),
                            value_string(value),
                            extra.unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Not configured".to_string());
        let bond = prefs
            .get("bond")
            .cloned()
            .and_then(|value| serde_json::from_value::<Bond>(value).ok())
            .unwrap_or_default();
        let bond = brain::bond_after_idle(&bond, brain::now_ms());
        let mood = prefs.get("mood").cloned().unwrap_or(Value::Null);
        let stats = self.store.memory_stats(&ctx.c.scope)?;
        let brain_fields = vec![
            f("Role", "Friend in a live call: warm, direct, casual"),
            f(
                "Active memories",
                format!(
                    "{} ({} insights, {} superseded)",
                    number_text(number_at(&stats, "active").unwrap_or(0.0)),
                    number_text(number_at(&stats, "insights").unwrap_or(0.0)),
                    number_text(number_at(&stats, "superseded").unwrap_or(0.0)),
                ),
            ),
            f(
                "Recall strength",
                format!(
                    "{} average retrievability",
                    number_text(number_at(&stats, "averageRetrievability").unwrap_or(0.0))
                ),
            ),
            f(
                "Bond",
                if bond.sessions != 0 {
                    format!(
                        "Across all servers \u{00b7} {} sessions \u{00b7} {} min \u{00b7} {} \u{00b7} {} / 100",
                        bond.sessions,
                        (bond.seconds as f64 / 60.0).round() as i64,
                        brain::familiarity_label(bond.familiarity, "en"),
                        number_text(bond.familiarity),
                    )
                } else {
                    "No sessions recorded".to_string()
                },
            ),
            f(
                "Mood",
                mood
                    .get("label")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .map(|label| {
                        let note = mood.get("note").and_then(Value::as_str).unwrap_or("");
                        if note.is_empty() {
                            label.to_string()
                        } else {
                            format!("{label} - {note}")
                        }
                    })
                    .unwrap_or_else(|| "Neutral".to_string()),
            ),
        ];
        let mut fields = vec![
            f("Stable foundation", summary(&stable)),
            f("Learned layer", learned),
            f("Pending proposals", proposals.len().to_string()),
        ];
        fields.extend(brain_fields);
        let description = format!(
            "Mode: {}. Adaptive: 3 distinct observations; hybrid: 5. All learned changes require approval; the stable foundation always takes precedence. Manual mode excludes the learned layer.",
            string_at(&prefs, "mode")
        );
        rows.push(row(vec![
            self.button_route(&ctx.c, "Memory brain", "memoryStatsPage", vec![], 2),
            self.button_route(&ctx.c, "Mood", "moodEditor", vec![], 2),
            self.button_route(&ctx.c, "Friend prompt", "friendBriefPage", vec![], 2),
        ]));
        let mut page = page(embed(title("personality"), &description, fields), rows);
        if !status.is_empty() {
            page.content = status.to_string();
        }
        self.send(ctx, page).await
    }

    async fn personality_command(&mut self, ctx: &mut Ctx<'_>, data: &InteractionData) -> Result<()> {
        match data.subcommand.as_str() {
            "preset" => {
                let name = data.option_string("preset").unwrap_or_default();
                self.personality_preset(ctx, &name).await
            }
            "mode" => {
                let mode = data.option_string("mode").unwrap_or_default();
                ensure(
                    matches!(mode.as_str(), "manual" | "adaptive" | "hybrid"),
                    "Unknown adaptation mode.",
                )?;
                self.store
                    .personality(&ctx.c.scope, &json!({"mode": mode}))?;
                let status = self.changed(ctx, "personality").await?;
                self.personality(ctx, &status).await
            }
            "mood" => self.mood_command(ctx, data).await,
            "bond" => {
                if data.option_string("action").as_deref() == Some("reset") {
                    self.confirm_reset_bond(ctx).await
                } else {
                    self.bond_page(ctx).await
                }
            }
            _ => self.personality(ctx, "").await,
        }
    }

    async fn personality_preset(&mut self, ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
        let normalized = name.to_lowercase();
        ensure(
            PRESET_NAMES.contains(&normalized.as_str()),
            "Unknown personality preset.",
        )?;
        let confirmation = self.confirm_page(
            ctx,
            &format!("Apply {normalized} preset"),
            "Replaces every stable personality field. Voice, memories, mood and learned behavior stay unchanged.",
            ActionSpec::new("applyPreset", vec![Value::from(normalized.clone())]),
            ActionSpec::new("personality", vec![]),
        )?;
        let mut confirmation = confirmation;
        confirmation.view = embed(
            &format!("Apply {normalized} preset"),
            "Replaces every stable personality field. Voice, memories, mood and learned behavior stay unchanged.",
            vec![],
        );
        self.send(ctx, confirmation).await
    }

    async fn apply_preset_confirm(&mut self, ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
        self.store.personality_preset(&ctx.c.scope, name)?;
        let status = self.changed(ctx, "personality").await?;
        self.personality(ctx, &status).await
    }

    async fn apply_preset(&mut self, ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
        self.store.personality_preset(&ctx.c.scope, name)?;
        let status = self.changed(ctx, "personality").await?;
        self.personality(ctx, &status).await
    }

    async fn set_adaptation_mode(&mut self, ctx: &mut Ctx<'_>, value: &str) -> Result<()> {
        ensure(
            matches!(value, "manual" | "adaptive" | "hybrid"),
            "Unknown adaptation mode.",
        )?;
        self.store
            .personality(&ctx.c.scope, &json!({"mode": value}))?;
        let status = self.changed(ctx, "personality").await?;
        self.send(ctx, note(&status)).await
    }

    async fn edit_stable_modal(&mut self, ctx: &mut Ctx<'_>, key: &str) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        let stable = prefs.get("stable").cloned().unwrap_or_else(|| json!({}));
        let Some((_, max)) = Self::field_specs("personality")
            .iter()
            .find(|(name, _)| *name == key)
        else {
            return fail("Unknown personality trait.");
        };
        self.modal(
            ctx,
            &format!("Edit {}", label(key)),
            ActionSpec::new("edit_stable_submit", vec![Value::from(key)]),
            vec![ModalInput::new(key, *max)
                .long(true)
                .value(&string_at(&stable, key))],
        )
        .await
    }

    async fn edit_stable_submit(&mut self, ctx: &mut Ctx<'_>, key: &str) -> Result<()> {
        let value = self.field_from_modal(ctx, key);
        self.store
            .personality(&ctx.c.scope, &json!({"stable": {key: value}}))?;
        let status = self.changed(ctx, "personality").await?;
        self.send(ctx, note(&status)).await
    }

    async fn learned_trait(&mut self, ctx: &mut Ctx<'_>, key: &str) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        ensure(
            Self::field_specs("personality")
                .iter()
                .any(|(name, _)| *name == key),
            "Unknown personality trait.",
        )?;
        let adaptive = prefs.get("adaptive").cloned().unwrap_or_else(|| json!({}));
        let meta = prefs
            .get("adaptiveMeta")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let confidence = ((meta
            .get(key)
            .and_then(|entry| entry.get("confidence"))
            .and_then(Value::as_f64)
            .unwrap_or(0.7))
            * 100.0)
            .round();
        self.modal(
            ctx,
            "Edit learned trait",
            ActionSpec::new("learned_trait_submit", vec![Value::from(key)]),
            vec![
                ModalInput::new("value", 400)
                    .long(true)
                    .value(&string_at(&adaptive, key))
                    .placeholder("Leave empty to remove this trait"),
                ModalInput::new("confidence", 3)
                    .value(&number_text(confidence))
                    .placeholder("Confidence 0-100"),
            ],
        )
        .await
    }

    async fn learned_trait_submit(&mut self, ctx: &mut Ctx<'_>, key: &str) -> Result<()> {
        let value = self.field_from_modal(ctx, "value");
        let confidence: f64 = self
            .field_from_modal(ctx, "confidence")
            .parse()
            .map_err(|_| UserError::new("Confidence must be 0-100."))?;
        ensure(
            confidence.fract() == 0.0 && (0.0..=100.0).contains(&confidence),
            "Confidence must be 0-100.",
        )?;
        self.store.set_learned_trait(
            &ctx.c.scope,
            key,
            &value,
            confidence / 100.0,
        )?;
        self.personality(
            ctx,
            if value.trim().is_empty() {
                "Learned trait removed."
            } else {
                "Learned trait saved."
            },
        )
        .await
    }

    async fn personality_history(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let history = self.store.personality_history(&ctx.c.scope)?;
        let mut rows = Vec::new();
        if !history.is_empty() {
            let items: Vec<Value> = history
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    let body = entry.get("body").cloned().unwrap_or_default();
                    json!({
                        "label": format!(
                            "{}. {} \u{00b7} {}",
                            index + 1,
                            iso_minute(entry.get("updated").and_then(Value::as_i64).unwrap_or(0)),
                            string_at(&body, "mode")
                        ),
                        "value": string_at(entry, "id"),
                    })
                })
                .collect();
            rows.push(row(vec![self.select_route(
                &ctx.c,
                "Restore personality snapshot",
                &items,
                "confirmRestorePersonality",
                vec![],
            )?]));
        }
        rows.push(self.nav(&ctx.c));
        self.send(
            ctx,
            page(
                embed(
                    "Personality history",
                    if history.is_empty() {
                        "No changes recorded."
                    } else {
                        "Choose a previous snapshot to restore."
                    },
                    vec![],
                ),
                rows,
            ),
        )
        .await
    }

    async fn proposal(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let proposal = self.store.get(&ctx.c.scope, "proposal", id)?;
        let changes = proposal
            .get("changes")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let fields: Vec<(String, String)> = changes
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(key, value)| f(&label(key), value_string(value)))
                    .collect()
            })
            .unwrap_or_default();
        let proposal_buttons = row(vec![
            self.button_route(
                &ctx.c,
                "Approve learned change",
                "acceptProposal",
                vec![Value::from(id)],
                3,
            ),
            self.button_route(
                &ctx.c,
                "Reject",
                "rejectProposal",
                vec![Value::from(id)],
                4,
            ),
        ]);
        self.send(
            ctx,
            page(
                embed(
                    "Review adaptation",
                    &string_at(&proposal, "reason"),
                    fields,
                ),
                vec![proposal_buttons],
            ),
        )
        .await
    }

    async fn accept_proposal(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        self.store.resolve_proposal(&ctx.c.scope, id, true)?;
        let status = self.changed(ctx, "personality").await?;
        self.send(ctx, note(&status)).await
    }

    async fn reject_proposal(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        self.store.resolve_proposal(&ctx.c.scope, id, false)?;
        self.personality(ctx, "").await
    }

    async fn confirm_restore_personality(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let confirmation = self.confirm_page(
            ctx,
            "Restore personality",
            "The active character and voice are retained.",
            ActionSpec::new("restorePersonality", vec![Value::from(id)]),
            ActionSpec::new("personalityHistory", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn restore_personality(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        self.store.revert_personality(&ctx.c.scope, id)?;
        let status = self.changed(ctx, "personality").await?;
        self.send(ctx, note(&status)).await
    }

    async fn clear_learned(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.store
            .personality(&ctx.c.scope, &json!({"adaptive": {}}))?;
        let status = self.changed(ctx, "personality").await?;
        self.send(ctx, note(&status)).await
    }

    async fn prune_learned(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let result = self.store.personality_decay(&ctx.c.scope, 45)?;
        let status = if number_at(&result, "removed").unwrap_or(0.0) > 0.0 {
            format!(
                "Removed {} stale trait(s); {} remain.",
                number_text(number_at(&result, "removed").unwrap_or(0.0)),
                number_text(number_at(&result, "remaining").unwrap_or(0.0))
            )
        } else {
            "No stale learned traits.".to_string()
        };
        self.personality(ctx, &status).await
    }

    async fn confirm_clear_learned(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let confirmation = self.confirm_page(
            ctx,
            "Clear learned personality",
            "Stable personality is retained.",
            ActionSpec::new("clearLearned", vec![]),
            ActionSpec::new("personality", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn confirm_prune_learned(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let confirmation = self.confirm_page(
            ctx,
            "Prune learned personality",
            "Removes learned traits with no new evidence for 45 days. Stable personality, voice and memories stay.",
            ActionSpec::new("pruneLearned", vec![]),
            ActionSpec::new("personality", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn mood_editor(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mood = self
            .prefs(&ctx.c.scope)?
            .get("mood")
            .cloned()
            .unwrap_or(Value::Null);
        self.modal(
            ctx,
            "Current mood",
            ActionSpec::new("mood_submit", vec![]),
            vec![
                ModalInput::new("label", 40)
                    .value(&string_at(&mood, "label"))
                    .placeholder("Leave empty to clear the mood"),
                ModalInput::new("note", 200)
                    .long(true)
                    .value(&string_at(&mood, "note")),
                ModalInput::new("energy", 3)
                    .value(&number_text(number_at(&mood, "energy").unwrap_or(50.0)))
                    .placeholder("Energy 0-100"),
                ModalInput::new("warmth", 3)
                    .value(&number_text(number_at(&mood, "warmth").unwrap_or(50.0)))
                    .placeholder("Warmth 0-100"),
            ],
        )
        .await
    }

    async fn mood_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let label_text = self.field_from_modal(ctx, "label");
        let label_text = label_text.trim().to_string();
        if label_text.is_empty() {
            self.store.set_mood(&ctx.c.scope, None)?;
            return self.personality(ctx, "Mood cleared.").await;
        }
        let energy: i64 = self
            .field_from_modal(ctx, "energy")
            .trim()
            .parse()
            .map_err(|_| UserError::new("Energy must be 0-100."))?;
        let warmth: i64 = self
            .field_from_modal(ctx, "warmth")
            .trim()
            .parse()
            .map_err(|_| UserError::new("Warmth must be 0-100."))?;
        ensure((0..=100).contains(&energy), "Energy must be 0-100.")?;
        ensure((0..=100).contains(&warmth), "Warmth must be 0-100.")?;
        self.store.set_mood(
            &ctx.c.scope,
            Some(json!({
                "label": label_text,
                "note": self.field_from_modal(ctx, "note"),
                "energy": energy,
                "warmth": warmth,
            })),
        )?;
        self.personality(ctx, "Mood saved.").await
    }

    async fn mood_command(&mut self, ctx: &mut Ctx<'_>, data: &InteractionData) -> Result<()> {
        let label_text = data
            .option_string("label")
            .unwrap_or_default()
            .trim()
            .to_string();
        if label_text.is_empty() {
            self.store.set_mood(&ctx.c.scope, None)?;
            let status = self.changed(ctx, "personality").await?;
            return self.personality(ctx, &status).await;
        }
        let energy = data.option_i64("energy").unwrap_or(50);
        let warmth = data.option_i64("warmth").unwrap_or(50);
        self.store.set_mood(
            &ctx.c.scope,
            Some(json!({
                "label": label_text,
                "note": data.option_string("note").unwrap_or_default(),
                "energy": energy,
                "warmth": warmth,
            })),
        )?;
        let status = self.changed(ctx, "personality").await?;
        self.personality(ctx, &status).await
    }

    async fn bond_page(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        let bond = prefs
            .get("bond")
            .cloned()
            .and_then(|value| serde_json::from_value::<Bond>(value).ok())
            .unwrap_or_default();
        let bond = brain::bond_after_idle(&bond, brain::now_ms());
        let banter = prefs.get("banter").and_then(Value::as_bool).unwrap_or(true);
        let fields = vec![
            f("Score", format!("{} / 100", number_text(bond.familiarity))),
            f("Level", brain::familiarity_label(bond.familiarity, "en")),
            f("Sessions", bond.sessions.to_string()),
            f("Minutes", ((bond.seconds as f64 / 60.0).round() as i64).to_string()),
            f(
                "Last session",
                bond.last_at
                    .map(|value| format!("<t:{}:f>", value / 1000))
                    .unwrap_or_else(|| "Never".to_string()),
            ),
            f(
                "Banter across all servers",
                format!(
                    "{} for you. Turning it off blocks Funny actions and asks Kiku to avoid teasing. Rejoin a Duplex call to update the voice prompt. Serious rules still apply.",
                    if banter { "On" } else { "Off" }
                ),
            ),
        ];
        let toggle = self.button_action(
            &ctx.c,
            if banter { "Disable banter" } else { "Enable banter" },
            ActionSpec::new("toggle_banter", vec![Value::Bool(!banter)]),
            if banter { 2 } else { 1 },
        );
        let view = embed(
            "Familiarity bond",
            "Your friendship score, call totals and banter preference follow your Discord account across all servers on this Kiku installation. Conversations and moderation rules stay separate on each server.\n\nYour score grows with active call time and starts falling after three days away. At 30 points Kiku may tease you if you play along. The bot operator can see your score, call totals and banter setting in Studio.",
            fields,
        );
        let reset_bond = self.button_route(&ctx.c, "Reset bond", "confirmResetBond", vec![], 4);
        let personality = self.button_route(&ctx.c, "Personality", "personality", vec![], 2);
        let nav = self.nav(&ctx.c);
        self.send(
            ctx,
            page(
                view,
                vec![
                    row(vec![toggle, reset_bond, personality]),
                    nav,
                ],
            ),
        )
        .await
    }

    async fn toggle_banter(&mut self, ctx: &mut Ctx<'_>, enabled: bool) -> Result<()> {
        self.store
            .set_prefs(&ctx.c.scope, &json!({"banter": enabled}))?;
        let _ = self.changed(ctx, "personality").await;
        self.bond_page(ctx).await
    }

    async fn confirm_reset_bond(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let confirmation = self.confirm_page(
            ctx,
            "Reset bond",
            "Reset your friendship score, sessions and minutes to zero across all servers on this Kiku installation? This cannot be undone. Your banter preference and the memories and personality on each server stay the same.",
            ActionSpec::new("reset_bond_confirm", vec![]),
            ActionSpec::new("bondPage", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn reset_bond_confirm(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.store.reset_bond(&ctx.c.scope)?;
        self.runtime
            .reset_participation(&ctx.c.guild, &ctx.c.user);
        let _ = self.changed(ctx, "personality").await;
        self.bond_page(ctx).await
    }

    async fn friend_brief_page(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        let language = self.memory_language(ctx);
        let identity = self.store.identity()?;
        let mut name = string_at(&identity, "name");
        if let Some(id) = prefs.get("character").and_then(Value::as_str) {
            if let Ok(profile) = self.store.get(&ctx.c.scope, "character", id) {
                let candidate = string_at(&profile, "name");
                if !candidate.is_empty() {
                    name = candidate;
                }
            }
        }
        if let Some(server) = self.runtime.server_name(&ctx.c.guild) {
            name = server;
        }
        let stable = prefs.get("stable").cloned().unwrap_or_else(|| json!({}));
        let adaptive = if prefs.get("mode").and_then(Value::as_str) == Some("manual") {
            json!({})
        } else {
            prefs.get("adaptive").cloned().unwrap_or_else(|| json!({}))
        };
        let stable_map = stable.as_object().cloned().unwrap_or_default();
        let adaptive_map = adaptive.as_object().cloned().unwrap_or_default();
        let bond = prefs
            .get("bond")
            .cloned()
            .and_then(|value| serde_json::from_value::<Bond>(value).ok())
            .unwrap_or_default();
        let mood = prefs.get("mood").cloned();
        let language_mode = self.runtime.language_mode();
        let role = brain::personality_brief(&brain::PersonalityOptions {
            language: &language,
            stable: &stable_map,
            adaptive: &adaptive_map,
            mood: mood.as_ref().filter(|value| truthy(value)),
            bond: Some(bond),
            banter: prefs.get("banter").and_then(Value::as_bool).unwrap_or(true),
            serious: false,
            group: false,
            name: &name,
            language_mode: &language_mode,
            include_language: true,
        });
        let brief = self.store.memory_briefing(
            &ctx.c.scope,
            "",
            "",
            "",
            "",
            "",
            &language,
            None,
            None,
            false,
        )?;
        let brief_buttons = row(vec![
            self.button_route(&ctx.c, "Personality", "personality", vec![], 2),
            self.button_route(&ctx.c, "Memory Studio", "memories", vec![], 2),
        ]);
        let nav = self.nav(&ctx.c);
        self.send(
            ctx,
            page(
                embed(
                    "Friend brief",
                    "This is the context that turns the model from an assistant into a friend in the call. It is rebuilt from the character, bond, mood and remembered facts for every session.",
                    vec![
                        f("Role and behavior", role),
                        f(
                            "Memory",
                            optional_string_at(&brief, "text")
                                .filter(|value| !value.is_empty())
                                .unwrap_or_else(|| "No memory yet.".to_string()),
                        ),
                        f("Rule", "No service tone, no help menu, no invented shared history"),
                    ],
                ),
                vec![brief_buttons, nav],
            ),
        )
        .await
    }

    async fn memory_context(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        let view = embed(
            "Memory context",
            "Controls how much of your private memory is injected into a call. Group calls only receive entries marked Shared, labelled by participant. Character and voice cards are unaffected.",
            vec![
                f(
                    "Memory limit",
                    format!(
                        "{} entries",
                        number_text(number_at(&prefs, "memoryLimit").unwrap_or(8.0))
                    ),
                ),
                f(
                    "Character budget",
                    format!(
                        "{} characters",
                        number_text(number_at(&prefs, "memoryChars").unwrap_or(900.0))
                    ),
                ),
                f(
                    "Retrieval",
                    "Relevance, importance, recency and usage; pinned and person-linked memories get a small bonus",
                ),
                f("Private call", "Your full briefing and your caller name"),
                f(
                    "Group call",
                    "Only Shared entries, labelled with the participant they belong to",
                ),
            ],
        );
        let limit_items: Vec<Value> = [4, 6, 8, 10, 12, 16]
            .iter()
            .map(|value| json!({"label": format!("{value} entries"), "value": value.to_string()}))
            .collect();
        let char_items: Vec<Value> = [400, 600, 900, 1200]
            .iter()
            .map(|value| json!({"label": format!("{value} characters"), "value": value.to_string()}))
            .collect();
        let limit_row = row(vec![self.select_route(
            &ctx.c,
            "Memory limit per call",
            &limit_items,
            "setMemoryLimit",
            vec![],
        )?]);
        let char_row = row(vec![self.select_route(
            &ctx.c,
            "Character budget",
            &char_items,
            "setMemoryChars",
            vec![],
        )?]);
        let actions = row(vec![
            self.button_route(&ctx.c, "Memory Studio", "memories", vec![], 2),
            self.button_route(&ctx.c, "Back to Personality", "personality", vec![], 2),
            self.nav(&ctx.c),
        ]);
        self.send(ctx, page(view, vec![limit_row, char_row, actions])).await
    }

    async fn set_memory_limit(&mut self, ctx: &mut Ctx<'_>, value: &str) -> Result<()> {
        self.store.set_prefs(
            &ctx.c.scope,
            &json!({"memoryLimit": value.parse::<i64>().unwrap_or(8)}),
        )?;
        self.memory_context(ctx).await
    }

    async fn set_memory_chars(&mut self, ctx: &mut Ctx<'_>, value: &str) -> Result<()> {
        self.store.set_prefs(
            &ctx.c.scope,
            &json!({"memoryChars": value.parse::<i64>().unwrap_or(900)}),
        )?;
        self.memory_context(ctx).await
    }
    // -- memory studio -----------------------------------------------------

    async fn memory_command(&mut self, ctx: &mut Ctx<'_>, data: &InteractionData) -> Result<()> {
        match data.subcommand.as_str() {
            "add" => {
                let kind = data.option_string("kind").unwrap_or_else(|| "fact".to_string());
                ensure(
                    brain::MEMORY_KINDS.contains(&kind.as_str()),
                    "Unknown memory type.",
                )?;
                let result = self.store.remember(
                    &ctx.c.scope,
                    &json!({
                        "content": data.option_string("content").unwrap_or_default(),
                        "category": data.option_string("category").filter(|value| !value.is_empty()).unwrap_or_else(|| "general".to_string()),
                        "kind": kind,
                        "importance": data.option_i64("importance").unwrap_or(3),
                        "about": data.option_string("about").unwrap_or_default(),
                        "visibility": data.option_string("visibility").filter(|value| !value.is_empty()).unwrap_or_else(|| "private".to_string()),
                    }),
                    "manual",
                )?;
                let id = result
                    .get("memory")
                    .map(|memory| string_at(memory, "id"))
                    .unwrap_or_default();
                let status = match result.get("state").and_then(Value::as_str) {
                    Some("merged") => "Merged with a similar memory.",
                    _ => "Saved as a private memory. Toggle Share in group to include it in group calls.",
                };
                self.memory_detail(ctx, &id, status).await
            }
            "search" => {
                self.memories_page(
                    ctx,
                    0,
                    &data.option_string("query").unwrap_or_default(),
                    &data.option_string("category").unwrap_or_default(),
                    &data.option_string("about").unwrap_or_default(),
                )
                .await
            }
            "review" => self.memory_candidates(ctx).await,
            "reflect" => self.memory_reflect(ctx).await,
            "consolidate" => self.memory_consolidate(ctx).await,
            "stats" => self.memory_stats_page(ctx, "").await,
            "settings" => self.memory_context(ctx).await,
            "people" => self.memory_people(ctx).await,
            "core" => self.core_memories_page(ctx).await,
            "categories" => self.categories(ctx).await,
            "briefing" => {
                self.memory_brief_page(
                    ctx,
                    &data.option_string("query").unwrap_or_default(),
                    &data.option_string("category").unwrap_or_default(),
                )
                .await
            }
            "export" => self.export_memories(ctx).await,
            "import" => {
                self.defer(ctx).await?;
                let Some(file) = data.attachment("file") else {
                    return fail("Attach an exported memory JSON file.");
                };
                let document = self.read_json_attachment(&file).await?;
                let imported = self.store.import_memories(&ctx.c.scope, &document)?;
                self.memories(
                    ctx,
                    0,
                    "",
                    "",
                    "",
                    &format!("Imported {} memories into your own profile.", imported.len()),
                )
                .await
            }
            "clear" => {
                self.clear_memories(
                    ctx,
                    &data.option_string("category").unwrap_or_default(),
                    &data.option_string("about").unwrap_or_default(),
                )
                .await
            }
            _ => self.memories_page(ctx, 0, "", "", "").await,
        }
    }

    async fn memories_page(
        &mut self,
        ctx: &mut Ctx<'_>,
        offset: usize,
        query: &str,
        category: &str,
        about: &str,
    ) -> Result<()> {
        self.memories(ctx, offset, query, category, about, "").await
    }

    async fn memories(
        &mut self,
        ctx: &mut Ctx<'_>,
        offset: usize,
        query: &str,
        category: &str,
        about: &str,
        status: &str,
    ) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        let mut rows_data = self
            .store
            .list(&ctx.c.scope, "memory", 0, 1000, query, category)?;
        if !about.is_empty() {
            rows_data.retain(|row| string_at(row, "about") == about);
        }
        let page_rows: Vec<Value> = rows_data.iter().skip(offset).take(25).cloned().collect();
        let stats = self.store.memory_stats(&ctx.c.scope)?;
        let mut rows = vec![self.nav(&ctx.c)];
        if !page_rows.is_empty() {
            let items: Vec<Value> = page_rows
                .iter()
                .map(|memory| {
                    let description = format!(
                        "Importance {}/5{}{}{}",
                        memory.get("importance").map(value_string).unwrap_or_else(|| "3".to_string()),
                        if string_at(memory, "about").is_empty() {
                            String::new()
                        } else {
                            format!(" - about {}", string_at(memory, "about"))
                        },
                        if string_at(memory, "visibility") == "group" {
                            " - shared"
                        } else {
                            ""
                        },
                        if truthy_at(memory, "pinned") { " - pinned" } else { "" },
                    );
                    json!({
                        "label": cut(&format!(
                            "{} - {}: {}",
                            memory.get("kind").map(value_string).unwrap_or_else(|| "fact".to_string()),
                            string_at(memory, "category"),
                            string_at(memory, "content")
                        ), 100),
                        "value": string_at(memory, "id"),
                        "description": cut(&description, 100),
                    })
                })
                .collect();
            rows.push(row(vec![self.select_route(
                &ctx.c,
                "Open a memory",
                &items,
                "memoryDetail",
                vec![],
            )?]));
        }
        let auto_memory = truthy_at(&prefs, "autoMemory");
        let confirm_memory = truthy_at(&prefs, "confirmMemory");
        rows.push(Value::from("\u{1F9E0} **Memory**"));
        rows.push(row(vec![
            self.button_route(&ctx.c, "Add", "addMemoryModal", vec![], 1),
            self.button_route(&ctx.c, "Search", "searchMemoriesModal", vec![], 2),
            self.button_route(&ctx.c, "Briefing", "memoryBriefPage", vec![], 2),
        ]));
        rows.push(Value::from("\u{1F4CA} **Overview**"));
        rows.push(row(vec![
            self.button_route(&ctx.c, "Stats", "memoryStatsPage", vec![], 2),
            self.button_route(&ctx.c, "Pending", "memoryCandidates", vec![], 2),
            self.button_route(&ctx.c, "People", "memoryPeople", vec![], 2),
            self.button_route(&ctx.c, "Core", "coreMemoriesPage", vec![], 2),
            self.button_route(&ctx.c, "Categories", "categories", vec![], 2),
        ]));
        rows.push(Value::from("\u{2699}\u{FE0F} **Settings**"));
        rows.push(row(vec![
            self.button_route(&ctx.c, "Settings", "memoryContext", vec![], 2),
            self.button_route(
                &ctx.c,
                if auto_memory { "Auto memory: ON" } else { "Auto memory: OFF" },
                "toggleAutoMemory",
                vec![],
                if auto_memory { 3 } else { 2 },
            ),
            self.button_route(
                &ctx.c,
                if confirm_memory {
                    "Confirm saving: ON"
                } else {
                    "Confirm saving: OFF"
                },
                "toggleConfirmMemory",
                vec![],
                2,
            ),
        ]));
        rows.push(Value::from("\u{1F9F9} **Cleanup**"));
        rows.push(row(vec![
            self.button_route(&ctx.c, "Export", "exportMemories", vec![], 2),
            self.button_route(&ctx.c, "Clear category", "clearMemoryModal", vec![], 2),
            self.button_route(&ctx.c, "Clear all", "clearMemories", vec![Value::from(""), Value::from("")], 4),
        ]));
        if offset > 0 || rows_data.len() > 25 {
            let mut buttons = Vec::new();
            if offset > 0 {
                buttons.push(self.button_route(
                    &ctx.c,
                    "Previous",
                    "memoriesPage",
                    vec![
                        Value::from(offset.saturating_sub(25) as i64),
                        Value::from(query),
                        Value::from(category),
                        Value::from(about),
                    ],
                    2,
                ));
            }
            if rows_data.len() > offset + 25 {
                buttons.push(self.button_route(
                    &ctx.c,
                    "Next",
                    "memoriesPage",
                    vec![
                        Value::from((offset + 25) as i64),
                        Value::from(query),
                        Value::from(category),
                        Value::from(about),
                    ],
                    2,
                ));
            }
            rows.push(row(buttons));
        }
        let boundary = if self.runtime.voice_mode() == "cascade" {
            "\nThis Discord Memory Studio is separate from Cascade Brain. Entries here are not automatically used or deleted by the Brain."
        } else {
            ""
        };
        let description = format!(
            "Private per server and user. {}; confirmation {}. Only entries marked Shared are visible to other participants in group calls; nothing else leaves your profile.{boundary}{}{}{}\nPage {}.",
            if auto_memory {
                "Automatic capture is on"
            } else {
                "Automatic capture is off"
            },
            if confirm_memory { "on" } else { "off" },
            if query.is_empty() {
                String::new()
            } else {
                format!("\nSearch: {query}")
            },
            if category.is_empty() {
                String::new()
            } else {
                format!("\nCategory: {category}")
            },
            if about.is_empty() {
                String::new()
            } else {
                format!("\nAbout: {about}")
            },
            offset / 25 + 1
        );
        let fields = vec![
            f(
                "Active",
                format!(
                    "{} of {}",
                    number_text(number_at(&stats, "active").unwrap_or(0.0)),
                    number_text(number_at(&stats, "total").unwrap_or(0.0))
                ),
            ),
            f("Insights", number_text(number_at(&stats, "insights").unwrap_or(0.0))),
            f("Superseded", number_text(number_at(&stats, "superseded").unwrap_or(0.0))),
            f(
                "Shared",
                number_text(
                    stats
                        .get("visibility")
                        .and_then(|visibility| visibility.get("group"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                ),
            ),
            f("Pinned", number_text(number_at(&stats, "pinned").unwrap_or(0.0))),
            f(
                "Recall now",
                number_text(number_at(&stats, "averageRetrievability").unwrap_or(0.0)),
            ),
            f(
                "Pending suggestions",
                number_text(number_at(&stats, "candidates").unwrap_or(0.0)),
            ),
            f(
                "Types",
                stats
                    .get("kinds")
                    .and_then(Value::as_object)
                    .map(|kinds| {
                        kinds
                            .iter()
                            .map(|(kind, count)| format!("{kind} {}", value_string(count)))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|types| !types.is_empty())
                    .unwrap_or_else(|| "None".to_string()),
            ),
        ];
        let mut page = page(embed(title("memory"), &description, fields), rows);
        if !status.is_empty() {
            page.content = status.to_string();
        }
        self.send(ctx, page).await
    }

    async fn memory_stats_page(&mut self, ctx: &mut Ctx<'_>, status: &str) -> Result<()> {
        let stats = self.store.memory_stats(&ctx.c.scope)?;
        let categories = stats
            .get("categories")
            .and_then(Value::as_object)
            .map(|categories| {
                let mut entries: Vec<(String, f64)> = categories
                    .iter()
                    .map(|(key, value)| (key.clone(), value.as_f64().unwrap_or(0.0)))
                    .collect();
                entries.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                entries
                    .into_iter()
                    .take(12)
                    .map(|(key, count)| format!("{key}: {}", number_text(count)))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "No memories yet".to_string());
        let view = embed(
            "Memory brain",
            "Counts are private to you. Facts are reconciled on write, decay without recall, and strengthen when recalled. Superseded rows stay as history and never enter a briefing.",
            vec![
                f(
                    "Active",
                    format!(
                        "{} of {}",
                        number_text(number_at(&stats, "active").unwrap_or(0.0)),
                        number_text(number_at(&stats, "total").unwrap_or(0.0))
                    ),
                ),
                f(
                    "Insights",
                    format!(
                        "{} learned patterns",
                        number_text(number_at(&stats, "insights").unwrap_or(0.0))
                    ),
                ),
                f(
                    "Superseded / expired",
                    format!(
                        "{} / {}",
                        number_text(number_at(&stats, "superseded").unwrap_or(0.0)),
                        number_text(number_at(&stats, "expired").unwrap_or(0.0))
                    ),
                ),
                f(
                    "Linked",
                    format!(
                        "{} associated memories",
                        number_text(number_at(&stats, "linked").unwrap_or(0.0))
                    ),
                ),
                f(
                    "Recall now",
                    format!(
                        "{} average retrievability",
                        number_text(number_at(&stats, "averageRetrievability").unwrap_or(0.0))
                    ),
                ),
                f(
                    "Strength",
                    format!(
                        "{} average days",
                        number_text(number_at(&stats, "averageStrength").unwrap_or(0.0))
                    ),
                ),
                f(
                    "Shared",
                    format!(
                        "{} marked for group calls",
                        number_text(
                            stats
                                .get("visibility")
                                .and_then(|visibility| visibility.get("group"))
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0)
                        )
                    ),
                ),
                f("Pinned", number_text(number_at(&stats, "pinned").unwrap_or(0.0))),
                f(
                    "Average importance",
                    number_text(number_at(&stats, "averageImportance").unwrap_or(0.0)),
                ),
                f(
                    "By type",
                    stats
                        .get("kinds")
                        .and_then(Value::as_object)
                        .map(|kinds| {
                            kinds
                                .iter()
                                .map(|(kind, count)| format!("{kind}: {}", value_string(count)))
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| "None".to_string()),
                ),
                f("By category", categories),
                f(
                    "Pending suggestions",
                    number_text(number_at(&stats, "candidates").unwrap_or(0.0)),
                ),
            ],
        );
        let rows = vec![
            row(vec![
                self.button_route(&ctx.c, "Reflect", "memoryReflect", vec![], 2),
                self.button_route(&ctx.c, "Consolidate", "memoryConsolidate", vec![], 2),
                self.button_route(&ctx.c, "Weak", "weakMemories", vec![], 2),
                self.button_route(&ctx.c, "Pending", "memoryCandidates", vec![], 2),
            ]),
            row(vec![
                self.button_route(&ctx.c, "Briefing", "memoryBriefPage", vec![], 2),
                self.button_route(&ctx.c, "Settings", "memoryContext", vec![], 2),
                self.button_route(&ctx.c, "People", "memoryPeople", vec![], 2),
                self.button_route(&ctx.c, "Core", "coreMemoriesPage", vec![], 2),
                self.button_route(&ctx.c, "Categories", "categories", vec![], 2),
            ]),
            row(vec![self.button_route(&ctx.c, "Back", "memories", vec![], 2)]),
            self.nav(&ctx.c),
        ];
        let mut page = page(view, rows);
        if !status.is_empty() {
            page.content = status.to_string();
        }
        self.send(ctx, page).await
    }

    async fn memory_people(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        struct Person {
            name: String,
            count: usize,
            shared: usize,
            pinned: usize,
            updated: i64,
            last: String,
        }
        let mut people: Vec<Person> = Vec::new();
        for row in self.store.list(&ctx.c.scope, "memory", 0, 1000, "", "")? {
            let name = string_at(&row, "about");
            if name.is_empty() {
                continue;
            }
            let updated = row.get("updated").and_then(Value::as_i64).unwrap_or(0);
            let index = people.iter().position(|person| person.name == name);
            let person = if let Some(index) = index {
                &mut people[index]
            } else {
                people.push(Person {
                    name: name.clone(),
                    count: 0,
                    shared: 0,
                    pinned: 0,
                    updated: 0,
                    last: String::new(),
                });
                people.last_mut().expect("person")
            };
            person.count += 1;
            if string_at(&row, "visibility") == "group" {
                person.shared += 1;
            }
            if truthy_at(&row, "pinned") {
                person.pinned += 1;
            }
            if updated > person.updated {
                person.updated = updated;
                person.last = string_at(&row, "content");
            }
        }
        people.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.updated.cmp(&a.updated))
        });
        people.truncate(25);
        let picker = if people.is_empty() {
            None
        } else {
            let items: Vec<Value> = people
                .iter()
                .map(|person| {
                    json!({
                        "label": cut(&person.name, 100),
                        "value": person.name,
                        "description": cut(&format!(
                            "{} memories{}{} \u{00b7} {}",
                            person.count,
                            if person.shared > 0 { format!(" \u{00b7} {} shared", person.shared) } else { String::new() },
                            if person.pinned > 0 { format!(" \u{00b7} {} pinned", person.pinned) } else { String::new() },
                            person.last
                        ), 100),
                    })
                })
                .collect();
            Some(self.select_route(&ctx.c, "Open a person", &items, "openPerson", vec![])?)
        };
        let mut controls = Vec::new();
        if let Some(picker) = picker {
            controls.push(row(vec![picker]));
        }
        controls.push(row(vec![
            self.button_route(&ctx.c, "Memory Studio", "memories", vec![], 2),
            self.button_route(&ctx.c, "Back", "memoryStatsPage", vec![], 2),
        ]));
        controls.push(self.nav(&ctx.c));
        self.send(
            ctx,
            page(
                embed(
                    "People in your memory",
                    "Rows linked to a person through the About field. This is how the brain can recall someone when their name comes up. Group calls still receive only Shared rows, always labelled.",
                    vec![
                        f("People", people.len().to_string()),
                        f(
                            "Most mentioned",
                            people
                                .iter()
                                .take(5)
                                .map(|person| format!("{} ({})", person.name, person.count))
                                .collect::<Vec<_>>()
                                .join(", ")
                                .if_empty("None"),
                        ),
                        f("Rule", "Private rows never reach group calls"),
                    ],
                ),
                controls,
            ),
        )
        .await
    }

    async fn core_memories_page(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let rows = self.store.list(&ctx.c.scope, "memory", 0, 1000, "", "")?;
        let memories: Vec<Memory> = rows
            .iter()
            .filter_map(|row| Memory::from_value(row).ok())
            .filter_map(|memory| memory.normalize().ok())
            .collect();
        let core = brain::core_memories(&memories, 25, brain::now_ms());
        let picker = if core.is_empty() {
            None
        } else {
            let items: Vec<Value> = core
                .iter()
                .map(|memory| {
                    json!({
                        "label": cut(&memory.content, 100),
                        "value": memory.id,
                        "description": cut(&format!(
                            "{} \u{00b7} {} \u{00b7} {}",
                            if memory.pinned { "Pinned" } else { "Boundary" },
                            memory.category,
                            if memory.kind.is_empty() { "fact" } else { &memory.kind }
                        ), 100),
                    })
                })
                .collect();
            Some(self.select_route(&ctx.c, "Open a core memory", &items, "memoryDetail", vec![])?)
        };
        let mut controls = Vec::new();
        if let Some(picker) = picker {
            controls.push(row(vec![picker]));
        }
        controls.push(row(vec![
            self.button_route(&ctx.c, "Memory Studio", "memories", vec![], 2),
            self.button_route(&ctx.c, "Back", "memoryStatsPage", vec![], 2),
        ]));
        controls.push(self.nav(&ctx.c));
        self.send(
            ctx,
            page(
                embed(
                    "Core memory",
                    "Pinned rows and high-importance boundaries are always injected into the briefing, ahead of relevance-ranked recall. Keep this list short: it costs context in every call.",
                    vec![
                        f("Core entries", core.len().to_string()),
                        f("Rule", "Pinned or boundary (importance 4+)"),
                        f("Budget", "First 4 are injected"),
                    ],
                ),
                controls,
            ),
        )
        .await
    }

    async fn categories(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut groups: Vec<(String, usize)> = Vec::new();
        for row in self.store.list(&ctx.c.scope, "memory", 0, 1000, "", "")? {
            let category = string_at(&row, "category");
            if let Some(entry) = groups.iter_mut().find(|(name, _)| *name == category) {
                entry.1 += 1;
            } else {
                groups.push((category, 1));
            }
        }
        groups.truncate(25);
        let mut controls = Vec::new();
        if !groups.is_empty() {
            let items: Vec<Value> = groups
                .iter()
                .map(|(category, count)| json!({"label": format!("{category} ({count})"), "value": category}))
                .collect();
            controls.push(row(vec![self.select_route(
                &ctx.c,
                "Browse category",
                &items,
                "browseCategory",
                vec![],
            )?]));
        }
        controls.push(self.nav(&ctx.c));
        self.send(
            ctx,
            page(
                embed(
                    "Memory categories",
                    if groups.is_empty() {
                        "No memories yet."
                    } else {
                        "Select a category. Use Search / category for additional categories."
                    },
                    vec![],
                ),
                controls,
            ),
        )
        .await
    }

    async fn weak_memories(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let rows = self.store.list(&ctx.c.scope, "memory", 0, 1000, "", "")?;
        let memories: Vec<Memory> = rows
            .iter()
            .filter_map(|row| Memory::from_value(row).ok())
            .filter_map(|memory| memory.normalize().ok())
            .collect();
        let weak = brain::eviction_candidates(&memories, 25, brain::now_ms());
        let picker = if weak.is_empty() {
            None
        } else {
            let items: Vec<Value> = weak
                .iter()
                .map(|candidate| {
                    json!({
                        "label": cut(&format!("{}: {}", candidate.memory.category, candidate.memory.content), 100),
                        "value": candidate.memory.id,
                        "description": format!("Heat {} \u{00b7} importance {}/5", candidate.heat, number_text(candidate.memory.importance)),
                    })
                })
                .collect();
            Some(self.select_route(&ctx.c, "Open a weak memory", &items, "memoryDetail", vec![])?)
        };
        let mut controls = Vec::new();
        if let Some(picker) = picker {
            controls.push(row(vec![picker]));
        }
        controls.push(row(vec![self.button_route(&ctx.c, "Back", "memoryStatsPage", vec![], 2)]));
        controls.push(self.nav(&ctx.c));
        self.send(
            ctx,
            page(
                embed(
                    "Weak memories",
                    "Ranked by heat: importance, freshness and reinforcement. These fade first. Review one to pin it, edit it or forget it.",
                    vec![],
                ),
                controls,
            ),
        )
        .await
    }

    async fn memory_brief_page(&mut self, ctx: &mut Ctx<'_>, query: &str, category: &str) -> Result<()> {
        let language = self.memory_language(ctx);
        let brief = self.store.memory_briefing(
            &ctx.c.scope,
            query,
            category,
            "",
            "",
            "",
            &language,
            None,
            None,
            false,
        )?;
        let list = brief
            .get("rows")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        let score = Memory::from_value(row)
                            .ok()
                            .map(|memory| brain::retrievability(&memory, brain::now_ms()))
                            .unwrap_or(0.0);
                        format!(
                            "- {:.0}% [{}] {}{}",
                            score * 100.0,
                            row.get("kind").map(value_string).unwrap_or_else(|| "fact".to_string()),
                            string_at(row, "content"),
                            if string_at(row, "about").is_empty() {
                                String::new()
                            } else {
                                format!(" (about {})", string_at(row, "about"))
                            }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "No memory fits this query.".to_string());
        let text = optional_string_at(&brief, "text")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Empty; no suitable memory.".to_string());
        let ids = brief
            .get("ids")
            .and_then(Value::as_array)
            .map(|ids| ids.len())
            .unwrap_or(0);
        let brief_buttons = row(vec![
            self.button_route(
                &ctx.c,
                "Test retrieval",
                "retrievalTest",
                vec![Value::from(query), Value::from(category)],
                2,
            ),
            self.button_route(&ctx.c, "Back", "memories", vec![], 2),
        ]);
        self.send(
            ctx,
            page(
                embed(
                    "Memory briefing",
                    "Private calls receive your full briefing. Group calls receive only entries marked Shared, labelled with the participant they belong to; no raw memories are shared.",
                    vec![
                        f("Private briefing", text),
                        f("Selected entries", ids.to_string()),
                        f("Ranked", cut(&list, 900)),
                        f("Group rule", "Only Shared entries, only in group calls, always labelled"),
                    ],
                ),
                vec![brief_buttons],
            ),
        )
        .await
    }

    async fn retrieval_test(&mut self, ctx: &mut Ctx<'_>, query: &str, category: &str) -> Result<()> {
        self.modal(
            ctx,
            "Test memory retrieval",
            ActionSpec::new("retrieval_submit", vec![]),
            vec![
                ModalInput::new("query", 200)
                    .value(query)
                    .placeholder("What would the user say?"),
                ModalInput::new("category", 80).value(category),
            ],
        )
        .await
    }

    async fn retrieval_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let query = self.field_from_modal(ctx, "query");
        let category = self.field_from_modal(ctx, "category");
        self.memory_brief_page(ctx, &query, &category).await
    }

    async fn memory_candidates(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let now = brain::now_ms();
        let rows: Vec<Value> = self
            .store
            .list(&ctx.c.scope, "memoryCandidate", 0, 25, "", "")?
            .into_iter()
            .filter(|row| row.get("updated").and_then(Value::as_i64).unwrap_or(0) >= now - 86_400_000)
            .collect();
        let mut controls = Vec::new();
        if !rows.is_empty() {
            let items: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let candidate = row.get("candidate").cloned().unwrap_or_else(|| json!({}));
                    json!({
                        "label": cut(&format!(
                            "{} - {}: {}",
                            candidate.get("kind").map(value_string).unwrap_or_else(|| "fact".to_string()),
                            string_at(&candidate, "category"),
                            string_at(&candidate, "content")
                        ), 100),
                        "value": string_at(row, "id"),
                        "description": if string_at(&candidate, "source") == "reflection" { "Reflection insight" } else { "Suggested fact" },
                    })
                })
                .collect();
            controls.push(row(vec![self.select_route(
                &ctx.c,
                "Review suggestion",
                &items,
                "memoryCandidate",
                vec![],
            )?]));
        }
        controls.push(self.nav(&ctx.c));
        self.send(
            ctx,
            page(
                embed(
                    "Pending memories",
                    "Approve or reject suggested memories. Suggestions expire after 24 hours. Insight suggestions are patterns found across at least three memories and are never trusted automatically.",
                    vec![],
                ),
                controls,
            ),
        )
        .await
    }

    async fn memory_candidate(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let candidate = self.store.get(&ctx.c.scope, "memoryCandidate", id)?;
        let memory = candidate.get("candidate").cloned().unwrap_or_else(|| json!({}));
        let kind = string_at(&memory, "kind");
        let links = memory
            .get("links")
            .and_then(Value::as_array)
            .map(|links| links.len())
            .unwrap_or(0);
        let save_button = self.button_route(&ctx.c, "Save", "acceptCandidate", vec![Value::from(id)], 3);
        let reject_button = self.button_route(&ctx.c, "Reject", "rejectCandidate", vec![Value::from(id)], 4);
        self.send(
            ctx,
            page(
                embed(
                    if kind == "insight" {
                        "Save this insight?"
                    } else {
                        "Save this memory?"
                    },
                    &string_at(&memory, "content"),
                    vec![
                        f("Category", string_at(&memory, "category")),
                        f("Type", if kind.is_empty() { "fact".to_string() } else { kind }),
                        f("Source", string_at(&memory, "source").if_empty("candidate")),
                        f(
                            "Importance",
                            format!("{}/5", memory.get("importance").map(value_string).unwrap_or_else(|| "3".to_string())),
                        ),
                        f(
                            "Confidence",
                            format!("{}%", (number_at(&memory, "confidence").unwrap_or(1.0) * 100.0).round()),
                        ),
                        f(
                            "Cluster",
                            optional_string_at(&memory, "cluster").filter(|value| !value.is_empty()).unwrap_or_else(|| "None".to_string()),
                        ),
                        f("Linked", format!("{links} memories")),
                    ],
                ),
                vec![row(vec![save_button, reject_button])],
            ),
        )
        .await
    }

    async fn memory_detail(&mut self, ctx: &mut Ctx<'_>, id: &str, status: &str) -> Result<()> {
        let memory = self.store.get(&ctx.c.scope, "memory", id)?;
        let now = brain::now_ms();
        let shared = string_at(&memory, "visibility") == "group";
        let valid = if truthy_at(&memory, "supersededBy") {
            "Superseded".to_string()
        } else if memory
            .get("validTo")
            .and_then(Value::as_i64)
            .is_some_and(|value| value <= now)
            || memory
                .get("expiresAt")
                .and_then(Value::as_i64)
                .is_some_and(|value| value <= now)
        {
            "Expired".to_string()
        } else if let Some(valid_to) = memory.get("validTo").and_then(Value::as_i64) {
            format!("Valid until {}", &iso_minute(valid_to)[..10])
        } else {
            "Active".to_string()
        };
        let fields = vec![
            f("Category", string_at(&memory, "category")),
            f("Type", string_at(&memory, "kind").if_empty("fact")),
            f(
                "Importance",
                format!("{}/5", memory.get("importance").map(value_string).unwrap_or_else(|| "3".to_string())),
            ),
            f(
                "Confidence",
                format!("{}%", (number_at(&memory, "confidence").unwrap_or(1.0) * 100.0).round()),
            ),
            f(
                "About",
                string_at(&memory, "about").if_empty("Not linked to a person"),
            ),
            f(
                "Visibility",
                if shared { "Shared with group calls" } else { "Private" },
            ),
            f("Pinned", if truthy_at(&memory, "pinned") { "Yes" } else { "No" }),
            f("Source", string_at(&memory, "source").if_empty("manual")),
            f(
                "Recall now",
                format!(
                    "{}%",
                    (Memory::from_value(&memory)
                        .ok()
                        .map(|memory| brain::retrievability(&memory, now))
                        .unwrap_or(0.0)
                        * 100.0)
                        .round()
                ),
            ),
            f(
                "Strength",
                memory
                    .get("strength")
                    .and_then(Value::as_f64)
                    .map(|value| format!("{value:.1} days"))
                    .unwrap_or_else(|| "default".to_string()),
            ),
            f(
                "Usage",
                format!(
                    "{} recalls",
                    number_text(number_at(&memory, "useCount").unwrap_or(0.0))
                ),
            ),
            f(
                "Links",
                format!(
                    "{} associated",
                    memory
                        .get("links")
                        .and_then(Value::as_array)
                        .map(|links| links.len())
                        .unwrap_or(0)
                ),
            ),
            f(
                "Keywords",
                memory
                    .get("keywords")
                    .and_then(Value::as_array)
                    .map(|keywords| keywords.iter().map(value_string).collect::<Vec<_>>().join(", "))
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| "None".to_string()),
            ),
            f("Valid", valid),
            f(
                "Updated",
                iso_minute(memory.get("updated").and_then(Value::as_i64).unwrap_or(0)),
            ),
        ];
        let mut second_row = Vec::new();
        if let Some(replacement) = memory
            .get("supersededBy")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        {
            second_row.push(self.button_route(
                &ctx.c,
                "Open replacement",
                "memoryDetail",
                vec![Value::from(replacement)],
                2,
            ));
        }
        second_row.push(self.button_action(
            &ctx.c,
            "Forget",
            ActionSpec::new(
                "forgetMemory",
                vec![Value::from(id)],
            ),
            4,
        ));
        second_row.push(self.button_route(&ctx.c, "Back", "memories", vec![], 2));
        let mut page = page(
            embed(
                if truthy_at(&memory, "supersededBy") {
                    "Previous memory (superseded)"
                } else {
                    "Private memory"
                },
                &string_at(&memory, "content"),
                fields,
            ),
            vec![
                row(vec![
                    self.button_route(
                        &ctx.c,
                        if truthy_at(&memory, "pinned") { "Unpin" } else { "Pin" },
                        "togglePin",
                        vec![Value::from(id)],
                        3,
                    ),
                    self.button_route(
                        &ctx.c,
                        "Edit",
                        "editMemoryModal",
                        vec![Value::from(id)],
                        2,
                    ),
                    self.button_route(
                        &ctx.c,
                        if shared { "Make private" } else { "Share in group" },
                        "toggleShare",
                        vec![Value::from(id)],
                        if shared { 2 } else { 3 },
                    ),
                    self.button_route(
                        &ctx.c,
                        "Related",
                        "relatedMemories",
                        vec![Value::from(id)],
                        2,
                    ),
                ]),
                row(second_row),
            ],
        );
        if !status.is_empty() {
            page.content = status.to_string();
        }
        self.send(ctx, page).await
    }

    async fn related_memories(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let base = self.store.get(&ctx.c.scope, "memory", id)?;
        let links: Vec<String> = base
            .get("links")
            .and_then(Value::as_array)
            .map(|links| links.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let base_category = string_at(&base, "category");
        let base_about = string_at(&base, "about");
        let mut related: Vec<(Value, f64)> = self
            .store
            .list(&ctx.c.scope, "memory", 0, 1000, "", "")?
            .into_iter()
            .filter(|row| string_at(row, "id") != id)
            .filter(|row| {
                links.contains(&string_at(row, "id"))
                    || string_at(row, "category") == base_category
                    || (!base_about.is_empty() && string_at(row, "about") == base_about)
            })
            .map(|row| {
                let score = if links.contains(&string_at(&row, "id")) {
                    1.0
                } else {
                    let wording = brain::similarity(&string_at(&base, "content"), &string_at(&row, "content"));
                    if !base_about.is_empty() && string_at(&row, "about") == base_about {
                        wording.max(0.6)
                    } else {
                        wording
                    }
                };
                (row, score)
            })
            .collect();
        related.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        related.truncate(25);
        let picker = if related.is_empty() {
            None
        } else {
            let items: Vec<Value> = related
                .iter()
                .map(|(row, score)| {
                    json!({
                        "label": cut(&string_at(row, "content"), 100),
                        "value": string_at(row, "id"),
                        "description": format!("{}%{}", (score * 100.0).round(), if string_at(row, "about").is_empty() { String::new() } else { format!(" - about {}", string_at(row, "about")) }),
                    })
                })
                .collect();
            Some(self.select_route(&ctx.c, "Open related memory", &items, "memoryDetail", vec![])?)
        };
        let mut controls = Vec::new();
        if let Some(picker) = picker {
            controls.push(row(vec![picker]));
        }
        controls.push(row(vec![
            self.button_route(&ctx.c, "Back", "memoryDetail", vec![Value::from(id)], 2),
            self.nav(&ctx.c),
        ]));
        self.send(
            ctx,
            page(
                embed(
                    "Related memories",
                    if related.is_empty() {
                        "No related memories yet."
                    } else {
                        "Same category or same person, ranked by wording overlap."
                    },
                    vec![],
                ),
                controls,
            ),
        )
        .await
    }
    async fn clear_memories(&mut self, ctx: &mut Ctx<'_>, category: &str, about: &str) -> Result<()> {
        let boundary = " This only changes Discord Memory Studio entries; separate Cascade Brain memories are not deleted.";
        let description = if !category.is_empty() || !about.is_empty() {
            format!(
                "Delete your memories matching {}{}{}?{boundary}",
                if category.is_empty() { String::new() } else { format!("category {category}") },
                if !category.is_empty() && !about.is_empty() { " and " } else { "" },
                if about.is_empty() { String::new() } else { format!("person {about}") },
            )
        } else {
            format!(
                "Delete every private memory and pending suggestion in Discord Memory Studio? This cannot be undone. Personality and voice stay.{boundary}"
            )
        };
        let (title_text, confirm) = if category.is_empty() && about.is_empty() {
            ("Clear all memories", ActionSpec::new("clearEverything", vec![]))
        } else {
            (
                "Clear memories",
                ActionSpec::new(
                    "clearMemorySelection",
                    vec![Value::from(category), Value::from(about)],
                ),
            )
        };
        let confirmation = self.confirm_page(
            ctx,
            title_text,
            &description,
            confirm,
            ActionSpec::new("memories", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn clear_memory_selection(&mut self, ctx: &mut Ctx<'_>, category: &str, about: &str) -> Result<()> {
        let mut removed = 0;
        let rows = self.store.list(&ctx.c.scope, "memory", 0, 1000, "", category)?;
        for row in rows {
            if !about.is_empty() && string_at(&row, "about") != about {
                continue;
            }
            let id = string_at(&row, "id");
            let revision = row.get("rev").and_then(Value::as_i64).unwrap_or(0);
            self.store.remove(&ctx.c.scope, "memory", &id, revision)?;
            removed += 1;
        }
        self.memories(ctx, 0, "", "", "", &format!("Deleted {removed} memories."))
            .await
    }

    async fn clear_everything(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let removed = self.store.clear_all_memories(&ctx.c.scope)?;
        self.memories(ctx, 0, "", "", "", &format!("Deleted {removed} memories."))
            .await
    }

    async fn consolidate_memories(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let language = self.memory_language(ctx);
        let result = self.store.consolidate(&ctx.c.scope, &language)?;
        let status = format!(
            "Merged {}, created {} insight suggestion(s). {} weak memories can be reviewed.",
            number_text(number_at(&result, "merged").unwrap_or(0.0)),
            number_text(number_at(&result, "insights").unwrap_or(0.0)),
            result
                .get("weak")
                .and_then(Value::as_array)
                .map(|weak| weak.len())
                .unwrap_or(0),
        );
        self.memory_stats_page(ctx, &status).await
    }

    async fn memory_reflect(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let language = self.memory_language(ctx);
        let result = self.store.reflect(&ctx.c.scope, 3, 4, &language)?;
        let created = number_at(&result, "created").unwrap_or(0.0);
        let status = if created > 0.0 {
            format!(
                "{} insight suggestion(s) across {} cluster(s). Review them under Pending.",
                number_text(created),
                number_text(number_at(&result, "clusters").unwrap_or(0.0))
            )
        } else {
            "No new cluster reached the threshold; existing insight candidates already cover this pattern."
                .to_string()
        };
        self.memory_stats_page(ctx, &status).await
    }

    async fn memory_consolidate(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let confirmation = self.confirm_page(
            ctx,
            "Consolidate memory",
            "Merges near-duplicate memories and proposes insight candidates. Nothing is deleted; weak memories are only listed for review.",
            ActionSpec::new("consolidateMemories", vec![]),
            ActionSpec::new("memoryStatsPage", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn add_memory_modal(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let kinds = brain::MEMORY_KINDS.join(", ");
        self.modal(
            ctx,
            "Add a memory",
            ActionSpec::new("add_memory_submit", vec![]),
            vec![
                ModalInput::new("category", 80)
                    .required(true)
                    .value("general"),
                ModalInput::new("content", 1000)
                    .required(true)
                    .long(true),
                ModalInput::new("kind", 20)
                    .value("fact")
                    .placeholder(&kinds),
                ModalInput::new("importance", 1)
                    .value("3")
                    .placeholder("1-5"),
                ModalInput::new("about", 80)
                    .placeholder("Optional: name of the person this is about"),
            ],
        )
        .await
    }

    async fn add_memory_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let importance: i64 = self
            .field_from_modal(ctx, "importance")
            .trim()
            .parse()
            .map_err(|_| UserError::new("Importance must be 1-5."))?;
        ensure((1..=5).contains(&importance), "Importance must be 1-5.")?;
        let kind = self.field_from_modal(ctx, "kind").trim().to_string();
        ensure(
            brain::MEMORY_KINDS.contains(&kind.as_str()),
            format!("Type: {}.", brain::MEMORY_KINDS.join(", ")),
        )?;
        let result = self.store.remember(
            &ctx.c.scope,
            &json!({
                "category": self.field_from_modal(ctx, "category"),
                "content": self.field_from_modal(ctx, "content"),
                "importance": importance,
                "kind": kind,
                "about": self.field_from_modal(ctx, "about"),
                "visibility": "private",
            }),
            "manual",
        )?;
        let id = result
            .get("memory")
            .map(|memory| string_at(memory, "id"))
            .unwrap_or_default();
        let status = match result.get("state").and_then(Value::as_str) {
            Some("merged") => "Merged with a similar memory.",
            Some("superseded") => "Saved and replaced an older fact about this person.",
            Some("duplicate") => "Already known; nothing changed.",
            _ => "Saved. Toggle Share in group to include it in group calls.",
        };
        self.memory_detail(ctx, &id, status).await
    }

    async fn edit_memory_modal(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let memory = self.store.get(&ctx.c.scope, "memory", id)?;
        let revision = memory.get("rev").and_then(Value::as_i64).unwrap_or(0);
        self.modal(
            ctx,
            "Edit memory",
            ActionSpec::new(
                "edit_memory_submit",
                vec![Value::from(id), Value::from(revision)],
            ),
            vec![
                ModalInput::new("category", 80)
                    .required(true)
                    .value(&string_at(&memory, "category")),
                ModalInput::new("content", 1000)
                    .required(true)
                    .long(true)
                    .value(&string_at(&memory, "content")),
                ModalInput::new("importance", 1)
                    .value(&memory.get("importance").map(value_string).unwrap_or_else(|| "3".to_string()))
                    .placeholder("1-5"),
                ModalInput::new("about", 80)
                    .value(&string_at(&memory, "about"))
                    .placeholder("Person this is about"),
                ModalInput::new("visibility", 7)
                    .value(&string_at(&memory, "visibility").if_empty("private"))
                    .placeholder("private or group"),
            ],
        )
        .await
    }

    async fn edit_memory_submit(&mut self, ctx: &mut Ctx<'_>, id: &str, revision: i64) -> Result<()> {
        let importance: i64 = self
            .field_from_modal(ctx, "importance")
            .trim()
            .parse()
            .map_err(|_| UserError::new("Importance must be 1-5."))?;
        ensure((1..=5).contains(&importance), "Importance must be 1-5.")?;
        let visibility = self.field_from_modal(ctx, "visibility").trim().to_string();
        ensure(
            matches!(visibility.as_str(), "private" | "group"),
            "Visibility: private or group.",
        )?;
        self.store.update(
            &ctx.c.scope,
            "memory",
            id,
            &json!({
                "category": self.field_from_modal(ctx, "category"),
                "content": self.field_from_modal(ctx, "content"),
                "importance": importance,
                "about": self.field_from_modal(ctx, "about"),
                "visibility": visibility,
            }),
            revision,
            &json!({}),
        )?;
        self.memory_detail(ctx, id, "Saved.").await
    }

    async fn search_memories_modal(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.modal(
            ctx,
            "Search memories",
            ActionSpec::new("search_memories_submit", vec![]),
            vec![
                ModalInput::new("query", 150),
                ModalInput::new("category", 80).placeholder("Exact category, or leave empty"),
                ModalInput::new("about", 80).placeholder("Only memories about this person"),
            ],
        )
        .await
    }

    async fn search_memories_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.memories(
            ctx,
            0,
            &self.field_from_modal(ctx, "query"),
            &self.field_from_modal(ctx, "category"),
            &self.field_from_modal(ctx, "about"),
            "",
        )
        .await
    }

    async fn clear_memory_modal(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.modal(
            ctx,
            "Clear memory category",
            ActionSpec::new("clear_memory_submit", vec![]),
            vec![
                ModalInput::new("category", 80).required(true),
                ModalInput::new("about", 80).placeholder("Optional: only this person"),
            ],
        )
        .await
    }

    async fn clear_memory_submit(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        self.clear_memories(
            ctx,
            &self.field_from_modal(ctx, "category"),
            &self.field_from_modal(ctx, "about"),
        )
        .await
    }

    async fn open_person(&mut self, ctx: &mut Ctx<'_>, name: &str) -> Result<()> {
        self.memories(ctx, 0, "", "", name, "").await
    }

    async fn forget_memory(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        self.store.forget_memory(&ctx.c.scope, id)?;
        self.memories(ctx, 0, "", "", "", "Memory forgotten.")
            .await
    }

    async fn accept_candidate(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        self.store.resolve_memory(&ctx.c.scope, id, true)?;
        self.memories(ctx, 0, "", "", "", "").await
    }

    async fn reject_candidate(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        self.store.resolve_memory(&ctx.c.scope, id, false)?;
        self.memories(ctx, 0, "", "", "", "").await
    }

    async fn toggle_pin(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let memory = self.store.get(&ctx.c.scope, "memory", id)?;
        let pinned = truthy_at(&memory, "pinned");
        self.store.pin_memory(&ctx.c.scope, id, !pinned)?;
        self.memory_detail(
            ctx,
            id,
            if pinned { "Unpinned." } else { "Pinned." },
        )
        .await
    }

    async fn toggle_share(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let memory = self.store.get(&ctx.c.scope, "memory", id)?;
        let shared = string_at(&memory, "visibility") == "group";
        let revision = memory.get("rev").and_then(Value::as_i64).unwrap_or(0);
        self.store.update(
            &ctx.c.scope,
            "memory",
            id,
            &json!({"visibility": if shared { "private" } else { "group" }}),
            revision,
            &json!({}),
        )?;
        self.memory_detail(
            ctx,
            id,
            if shared {
                "Now private."
            } else {
                "Shared with group calls."
            },
        )
        .await
    }

    async fn toggle_auto_memory(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        self.store.set_prefs(
            &ctx.c.scope,
            &json!({"autoMemory": !truthy_at(&prefs, "autoMemory")}),
        )?;
        let status = self.changed(ctx, "autoMemory").await?;
        self.memories(ctx, 0, "", "", "", &status).await
    }

    async fn toggle_confirm_memory(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        self.store.set_prefs(
            &ctx.c.scope,
            &json!({"confirmMemory": !truthy_at(&prefs, "confirmMemory")}),
        )?;
        self.memories(ctx, 0, "", "", "", "").await
    }

    async fn export_memories(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut export_page = page(
            embed(
                "Private memory export",
                "Only your own memories are included.",
                vec![],
            ),
            Vec::new(),
        );
        export_page.files = vec![json_file("memories.json", &self.store.export_memories(&ctx.c.scope)?)];
        self.send(ctx, export_page).await
    }

    async fn export_personal_backup(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let mut export_page = page(
            embed(
                "Personal backup",
                "Includes character profiles, memory, adaptation and privacy. Voice references are exported separately from Voice Studio. Restore using /dashboard restore.",
                vec![],
            ),
            Vec::new(),
        );
        export_page.files = vec![json_file(
            "personal-backup.json",
            &self.store.export_personal(&ctx.c.scope)?,
        )];
        self.send(ctx, export_page).await
    }

    async fn restore_personal_backup(&mut self, ctx: &mut Ctx<'_>, document: &Value) -> Result<()> {
        let result = self.store.import_personal(&ctx.c.scope, document)?;
        let status = format!(
            "Imported {} characters and {} memories. {}",
            number_text(number_at(&result, "characters").unwrap_or(0.0)),
            number_text(number_at(&result, "memories").unwrap_or(0.0)),
            self.changed(ctx, "restore").await?
        );
        self.send(ctx, note(&status)).await
    }

    async fn activate_profile(&mut self, ctx: &mut Ctx<'_>, kind: &str, id: &str) -> Result<()> {
        self.store.activate(&ctx.c.scope, kind, id)?;
        let message = self.changed(ctx, kind).await?;
        self.detail(ctx, kind, id, &message).await
    }

    async fn manage_profiles(&mut self, ctx: &mut Ctx<'_>, kind: &str) -> Result<()> {
        if kind == "voice" {
            self.voice_manage(ctx, 0).await
        } else {
            self.profiles(ctx, kind, 0).await
        }
    }

    async fn export_audio_confirm(&mut self, ctx: &mut Ctx<'_>, kind: &str, id: &str) -> Result<()> {
        let profile = self.store.get(&ctx.c.scope, kind, id)?;
        let reference = profile
            .get("reference")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| UserError::new("Voice has no authorized reference."))?;
        let bytes = self.audio.bytes(reference).await?;
        let mut export_page = page(
            embed(
                "Reference recording",
                "Private attachment. Discord stores uploaded files.",
                vec![],
            ),
            Vec::new(),
        );
        export_page.files = vec![binary_file("reference.wav", bytes)];
        self.send(ctx, export_page).await
    }

    async fn preview_active_confirm(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let voice = self.active(ctx, "voice")?;
        self.preview(ctx, &[voice], true).await
    }

    async fn preview_channel_go(&mut self, ctx: &mut Ctx<'_>, kind: &str, id: &str) -> Result<()> {
        let profile = self.store.get(&ctx.c.scope, kind, id)?;
        self.preview(ctx, &[profile], true).await
    }

    async fn restore_version_go(
        &mut self,
        ctx: &mut Ctx<'_>,
        kind: &str,
        id: &str,
        revision: i64,
        version: &str,
    ) -> Result<()> {
        let current = self.store.get(&ctx.c.scope, kind, id)?;
        ensure(
            current.get("rev").and_then(Value::as_i64) == Some(revision),
            "Profile changed; reopen history.",
        )?;
        self.store.revert(
            &ctx.c.scope,
            kind,
            id,
            version.parse::<i64>().unwrap_or(0),
        )?;
        let status = self.changed(ctx, kind).await?;
        self.send(ctx, note(&status)).await
    }

    async fn create_character_modal(&mut self, ctx: &mut Ctx<'_>, kind: &str) -> Result<()> {
        self.modal(
            ctx,
            "Create character",
            ActionSpec::new("create_character_submit", vec![Value::from(kind)]),
            vec![
                ModalInput::new("name", 80).required(true),
                ModalInput::new("description", 650).long(true),
            ],
        )
        .await
    }

    async fn create_character_submit(&mut self, ctx: &mut Ctx<'_>, kind: &str) -> Result<()> {
        let profile = self.store.create(
            &ctx.c.scope,
            kind,
            &json!({
                "name": self.field_from_modal(ctx, "name"),
                "description": self.field_from_modal(ctx, "description"),
            }),
            &json!({}),
        )?;
        let id = string_at(&profile, "id");
        self.detail(ctx, kind, &id, "").await
    }

    async fn import_character_modal(&mut self, ctx: &mut Ctx<'_>, kind: &str) -> Result<()> {
        self.modal(
            ctx,
            "Import character",
            ActionSpec::new("import_character_submit", vec![Value::from(kind)]),
            vec![ModalInput::new("json", 4000).long(true).required(true)],
        )
        .await
    }

    async fn import_character_submit(&mut self, ctx: &mut Ctx<'_>, kind: &str) -> Result<()> {
        let document: Value = serde_json::from_str(&self.field_from_modal(ctx, "json"))
            .map_err(|_| UserError::new("Invalid JSON."))?;
        let profile = self.store.import(&ctx.c.scope, kind, &document)?;
        let id = string_at(&profile, "id");
        self.detail(ctx, kind, &id, "").await
    }
}

// ---------------------------------------------------------------------------
// Field lists and modal inputs
// ---------------------------------------------------------------------------

fn field_specs(kind: &str) -> &'static [(&'static str, usize)] {
    match kind {
        "character" => &[
            ("name", 80),
            ("description", 650),
            ("traits", 350),
            ("speakingStyle", 350),
            ("humor", 250),
            ("expression", 250),
            ("behavior", 350),
            ("interests", 250),
            ("dislikes", 250),
            ("relationship", 350),
            ("situation", 350),
            ("gender", 40),
            ("backchannel", 10),
            ("language", 10),
            ("otherName", 80),
        ],
        "personality" => &[
            ("traits", 350),
            ("expression", 250),
            ("humor", 250),
            ("formality", 200),
            ("socialStyle", 200),
            ("initiative", 200),
            ("responseLength", 200),
            ("habits", 300),
            ("vocabulary", 300),
            ("boundaries", 450),
            ("spontaneity", 200),
        ],
        "voice" => &[
            ("name", 80),
            ("description", 500),
            ("language", 10),
            ("speakingStyle", 250),
            ("emotion", 250),
        ],
        _ => &[],
    }
}

impl Studio {
    fn field_specs(kind: &str) -> &'static [(&'static str, usize)] {
        field_specs(kind)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ModalInput {
    pub key: String,
    pub label: Option<String>,
    pub max: usize,
    pub long: bool,
    pub required: bool,
    pub value: String,
    pub placeholder: String,
}

impl ModalInput {
    pub fn new(key: &str, max: usize) -> Self {
        Self {
            key: key.to_string(),
            label: None,
            max,
            long: false,
            required: false,
            value: String::new(),
            placeholder: String::new(),
        }
    }

    pub fn long(mut self, long: bool) -> Self {
        self.long = long;
        self
    }

    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    pub fn value(mut self, value: &str) -> Self {
        self.value = value.to_string();
        self
    }

    pub fn placeholder(mut self, placeholder: &str) -> Self {
        self.placeholder = placeholder.to_string();
        self
    }
}

trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: &str) -> String {
        if self.is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}
impl Studio {
    async fn call_join(&mut self, ctx: &mut Ctx<'_>) -> Result<()> {
        let prefs = self.prefs(&ctx.c.scope)?;
        let status = self.runtime.status(&ctx.c.guild, &ctx.c.user).await;
        if truthy_at(&prefs, "voice") || string_at(&status, "voiceChannel") == "Group voice call" {
            self.call_action(ctx, "join").await
        } else {
            self.voice_studio(ctx, 0, "").await
        }
    }

    async fn call_action(&mut self, ctx: &mut Ctx<'_>, action: &str) -> Result<()> {
        ensure(
            self.runtime.supports_join_call(),
            "Live voice is not connected to this bot runtime.",
        )?;
        self.defer(ctx).await?;
        let message = if action == "join" {
            self.runtime.join_call(&ctx.c.guild, &ctx.c.user).await?
        } else {
            self.runtime.leave_call(&ctx.c.guild, &ctx.c.user).await?
        };
        self.dashboard(ctx, &message).await
    }

    async fn model_remove_confirm(&mut self, ctx: &mut Ctx<'_>, id: &str) -> Result<()> {
        let api = self.model_api()?;
        let models = api.list().await?;
        let model = models
            .iter()
            .find(|model| string_at(model, "id") == id)
            .cloned()
            .ok_or_else(|| UserError::new("Unknown model."))?;
        let confirmation = self.confirm_page(
            ctx,
            "Remove model",
            &format!(
                "Delete {} ({}) from disk?",
                string_at(&model, "label"),
                gb(number_at(&model, "sizeOnDisk").unwrap_or(0.0))
            ),
            ActionSpec::new(
                "model_remove_go",
                vec![Value::from(id), Value::from(string_at(&model, "label"))],
            ),
            ActionSpec::new("modelRemove", vec![]),
        )?;
        self.send(ctx, confirmation).await
    }

    async fn model_remove_go(&mut self, ctx: &mut Ctx<'_>, id: &str, label: &str) -> Result<()> {
        self.model_api()?.remove(id).await?;
        self.model_studio(ctx, "", &format!("{label} removed.")).await
    }
}

// ---------------------------------------------------------------------------
// Public command and control helpers
// ---------------------------------------------------------------------------

/// Free builder for the seven guild commands.
pub fn commands() -> Vec<serenity::all::CreateCommand> {
    Studio::commands()
}

fn clean_scope(scope: Option<&str>) -> Result<String> {
    let value = scope.unwrap_or("@bot").trim().to_string();
    ensure(
        !value.is_empty() && value.chars().count() <= 64,
        "Invalid scope.",
    )?;
    Ok(value)
}

fn personality_summary(body: &Value) -> String {
    let mut parts = vec![
        body.get("mode")
            .and_then(Value::as_str)
            .unwrap_or("manual")
            .to_string(),
    ];
    for key in ["stable", "adaptive"] {
        if let Some(object) = body.get(key).and_then(Value::as_object) {
            for (name, value) in object {
                if truthy(value) {
                    parts.push(format!(
                        "{name}: {}",
                        cut(&value_string(value), 40)
                    ));
                }
            }
        }
    }
    cut(&parts.join(" \u{00b7} "), 200)
}

/// The control bridge's personality view, over a Store.
pub fn personality_view(store: &Store, scope: Option<&str>) -> Result<Value> {
    let sandbox = clean_scope(scope)?;
    let prefs = store.prefs(&sandbox)?;
    let history: Vec<Value> = store
        .personality_history(&sandbox)?
        .into_iter()
        .map(|row| {
            let body = row.get("body").cloned().unwrap_or_else(|| json!({}));
            json!({
                "id": row.get("id").cloned().unwrap_or(Value::Null),
                "updated": row.get("updated").cloned().unwrap_or(Value::Null),
                "mode": body.get("mode").cloned().unwrap_or_else(|| prefs.get("mode").cloned().unwrap_or(Value::from("manual"))),
                "summary": personality_summary(&body),
            })
        })
        .collect();
    let bond = prefs
        .get("bond")
        .filter(|value| truthy(value))
        .cloned()
        .and_then(|value| serde_json::from_value::<Bond>(value).ok())
        .map(|bond| serde_json::to_value(brain::bond_after_idle(&bond, brain::now_ms())).unwrap_or(Value::Null));
    Ok(json!({
        "scope": sandbox,
        "mode": prefs.get("mode").cloned().unwrap_or(Value::from("manual")),
        "stable": prefs.get("stable").cloned().unwrap_or_else(|| json!({})),
        "adaptive": prefs.get("adaptive").cloned().unwrap_or_else(|| json!({})),
        "adaptiveMeta": prefs.get("adaptiveMeta").cloned().unwrap_or_else(|| json!({})),
        "mood": prefs.get("mood").cloned().unwrap_or(Value::Null),
        "bond": bond.unwrap_or(Value::Null),
        "presets": PRESET_NAMES,
        "history": history,
    }))
}

/// POST /api/personality: validate mode/stable, then apply mood separately.
pub fn apply_personality(store: &mut Store, patch: &Value, scope: Option<&str>) -> Result<Value> {
    let sandbox = clean_scope(scope)?;
    ensure(patch.is_object(), "Nothing to change. Send mode, stable or mood.")?;
    let mut next = Map::new();
    if patch.get("mode").is_some() {
        let mode = patch.get("mode").and_then(Value::as_str).unwrap_or("");
        ensure(
            matches!(mode, "manual" | "adaptive" | "hybrid"),
            "Unknown personality mode. Use manual, adaptive or hybrid.",
        )?;
        next.insert("mode".to_string(), Value::from(mode));
    }
    if patch.get("stable").is_some() {
        let stable = patch.get("stable").cloned().unwrap_or(Value::Null);
        ensure(
            stable.is_object() && !stable.is_array(),
            "Stable personality must be an object of fields.",
        )?;
        next.insert("stable".to_string(), stable);
    }
    ensure(
        !next.is_empty() || patch.get("mood").is_some(),
        "Nothing to change. Send mode, stable or mood.",
    )?;
    if !next.is_empty() {
        store.personality(&sandbox, &Value::Object(next))?;
    }
    if patch.get("mood").is_some() {
        let mood = patch.get("mood").cloned().unwrap_or(Value::Null);
        if mood.is_null() {
            store.set_mood(&sandbox, None)?;
        } else {
            store.set_mood(&sandbox, Some(mood))?;
        }
    }
    personality_view(store, Some(&sandbox))
}

/// POST /api/personality/revert.
pub fn revert_personality(store: &mut Store, id: &str, scope: Option<&str>) -> Result<Value> {
    let sandbox = clean_scope(scope)?;
    ensure(
        !id.is_empty() && id.chars().count() <= 64,
        "A history id is required.",
    )?;
    store.revert_personality(&sandbox, id)?;
    personality_view(store, Some(&sandbox))
}

/// Structured GPU block for the control bridge.
pub fn gpu_stats(gpu: Option<&Value>) -> Value {
    let Some(gpu) = gpu.filter(|value| truthy(value)) else {
        return Value::Null;
    };
    let mut out = Map::new();
    for key in ["used", "total", "free", "util"] {
        if let Some(value) = gpu.get(key) {
            out.insert(key.to_string(), value.clone());
        }
    }
    out.insert(
        "temp".to_string(),
        gpu.get("temp").cloned().unwrap_or(Value::Null),
    );
    Value::Object(out)
}

fn json_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Structured companion to the human-readable status strings.
pub fn model_state(input: &Value) -> Value {
    let health = input.get("health").filter(|value| truthy(value));
    let manager = input.get("manager").filter(|value| truthy(value));
    let active = health
        .and_then(|health| health.get("active"))
        .filter(|value| !value.is_null())
        .cloned()
        .or_else(|| manager.and_then(|manager| manager.get("current")).cloned())
        .unwrap_or_else(|| json!({}));
    let client = manager.and_then(|manager| manager.get("client"));
    let loaded = client.is_some_and(json_truthy);
    let switching = manager
        .and_then(|manager| manager.get("switching"))
        .is_some_and(json_truthy);
    let last_error = manager
        .and_then(|manager| manager.get("lastError"))
        .cloned()
        .unwrap_or(Value::Null);
    let gpu = health
        .and_then(|health| health.get("gpu"))
        .filter(|value| !value.is_null())
        .or_else(|| manager.and_then(|manager| manager.get("gpu")))
        .cloned()
        .unwrap_or(Value::Null);
    json!({
        "id": active.get("id").cloned().unwrap_or(Value::Null),
        "label": active.get("label").cloned().unwrap_or(Value::Null),
        "loaded": loaded,
        "switching": switching,
        "loading": switching && !loaded,
        "lastError": last_error,
        "gpu": gpu,
    })
}

/// The control bar describes the bot globally, including a separate preview.
pub fn control_call_status(current: &Value, preview: Option<&Value>) -> Value {
    if json_truthy(&current.get("inCall").cloned().unwrap_or(Value::Bool(false)))
        || preview.is_none()
        || preview.is_some_and(|preview| json_truthy(&preview.get("aborted").cloned().unwrap_or(Value::Bool(false))))
    {
        return current.clone();
    }
    let preview = preview.expect("preview");
    let mut next = current.as_object().cloned().unwrap_or_default();
    next.insert("inCall".to_string(), Value::Bool(true));
    next.insert("ready".to_string(), Value::Bool(false));
    next.insert("voiceChannel".to_string(), Value::from("Voice preview"));
    next.insert("conversation".to_string(), Value::from("Voice preview"));
    next.insert("state".to_string(), Value::from("Preview"));
    next.insert(
        "guildId".to_string(),
        preview.get("guildId").cloned().unwrap_or(Value::Null),
    );
    next.insert(
        "channelId".to_string(),
        preview.get("channelId").cloned().unwrap_or(Value::Null),
    );
    next.insert("canJoin".to_string(), Value::Bool(false));
    Value::Object(next)
}

// ---------------------------------------------------------------------------
// Serenity adapter
// ---------------------------------------------------------------------------

/// Text-only Serenity transport for the core handler. The Rune control bridge
/// consumes the full Components V2 payload directly; this adapter exists for
/// the guild bot and flattens the same page into message content until the
/// component build is wired into `discord.rs`.
struct SerenityBuffer {
    data: InteractionData,
}

#[async_trait]
impl Interaction for SerenityBuffer {
    fn data(&self) -> &InteractionData {
        &self.data
    }

    fn data_mut(&mut self) -> &mut InteractionData {
        &mut self.data
    }

    async fn reply(&mut self, payload: Value, ephemeral: bool) -> Result<()> {
        self.data.calls.push("reply".to_string());
        if ephemeral {
            self.data.flags = Some(EPHEMERAL);
        }
        self.data.replied = true;
        self.data.response = Some(payload);
        Ok(())
    }

    async fn defer_reply(&mut self, ephemeral: bool) -> Result<()> {
        self.data.calls.push("deferReply".to_string());
        self.data.deferred = true;
        if ephemeral {
            self.data.flags = Some(EPHEMERAL);
        }
        Ok(())
    }

    async fn update(&mut self, mut payload: Value) -> Result<()> {
        self.data.calls.push("update".to_string());
        if let Some(object) = payload.as_object_mut() {
            object.insert("attachments".to_string(), Value::Array(Vec::new()));
        }
        self.data.replied = true;
        self.data.response = Some(payload);
        Ok(())
    }

    async fn defer_update(&mut self) -> Result<()> {
        self.data.calls.push("deferUpdate".to_string());
        self.data.deferred = true;
        Ok(())
    }

    async fn edit_reply(&mut self, mut payload: Value) -> Result<()> {
        self.data.calls.push("editReply".to_string());
        if let Some(object) = payload.as_object_mut() {
            object.insert("attachments".to_string(), Value::Array(Vec::new()));
            object.insert("flags".to_string(), Value::from(IS_COMPONENTS_V2));
        }
        self.data.response = Some(payload);
        Ok(())
    }

    async fn show_modal(&mut self, modal: Value) -> Result<()> {
        self.data.calls.push("showModal".to_string());
        self.data.modal = Some(modal);
        self.data.replied = true;
        Ok(())
    }
}

fn flatten_payload_text(value: &Value, out: &mut Vec<String>) {
    if let Some(components) = value.get("components").and_then(Value::as_array) {
        for component in components {
            if component.get("type").and_then(Value::as_u64) == Some(10) {
                if let Some(content) = component.get("content").and_then(Value::as_str) {
                    out.push(content.to_string());
                }
            }
            flatten_payload_text(component, out);
        }
    }
    if let Some(content) = value.get("content").and_then(Value::as_str) {
        out.push(content.to_string());
    }
}

/// Handle one Serenity command. Returns `false` for unrelated commands.
pub async fn handle_serenity(
    studio: &mut Studio,
    ctx: &serenity::all::Context,
    command: &serenity::all::CommandInteraction,
) -> bool {
    use serenity::all::{
        CommandDataOptionValue, CreateInteractionResponse, CreateInteractionResponseMessage,
    };
    let mut options = Map::new();
    let mut subcommand = String::new();
    fn value_of(value: &CommandDataOptionValue) -> Option<Value> {
        match value {
            CommandDataOptionValue::String(value) => Some(Value::from(value.clone())),
            CommandDataOptionValue::Integer(value) => Some(Value::from(*value)),
            CommandDataOptionValue::Boolean(value) => Some(Value::from(*value)),
            CommandDataOptionValue::Number(value) => Some(Value::from(*value)),
            _ => None,
        }
    }
    fn collect(options: &[serenity::all::CommandDataOption], out: &mut Map<String, Value>) {
        for option in options {
            if let Some(value) = value_of(&option.value) {
                out.insert(option.name.clone(), value);
            }
        }
    }
    if let Some(first) = command.data.options.first() {
        if let CommandDataOptionValue::SubCommand(sub) = &first.value {
            subcommand = first.name.clone();
            collect(sub, &mut options);
        } else {
            collect(&command.data.options, &mut options);
        }
    }
    let admin = command.member.as_ref().is_some_and(|member| {
        member
            .permissions
            .is_some_and(|permissions| permissions.administrator())
    });
    let data = InteractionData {
        kind: InteractionKind::Slash,
        user_id: command.user.id.get().to_string(),
        guild_id: command
            .guild_id
            .map(|guild| guild.get().to_string())
            .unwrap_or_default(),
        admin,
        command_name: command.data.name.clone(),
        subcommand,
        options,
        from_message: false,
        ..InteractionData::default()
    };
    let mut buffer = SerenityBuffer {
        data: data.clone(),
    };
    let handled = studio.handle(&mut buffer).await.unwrap_or(false);
    if !handled {
        return false;
    }
    let mut texts = Vec::new();
    if let Some(response) = &buffer.data.response {
        flatten_payload_text(response, &mut texts);
    }
    let content = if texts.is_empty() {
        "Operation failed. Check the local bot log and try again.".to_string()
    } else {
        texts.join("\n\n")
    };
    let message = CreateInteractionResponseMessage::new()
        .content(content)
        .ephemeral(true);
    let _ = command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Message(message),
        )
        .await;
    true
}