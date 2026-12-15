//! Model recommendation engine, ported from `src/recommend.js`,
//! `src/recommendation-service.js` and `src/apply-recommendation.js`.
//!
//! The engine ranks a snapshot of the Studio roster. It never probes, downloads
//! models, loads weights, updates preferences or touches transcripts. Rows are
//! plain `serde_json::Value` objects so the caller decides where they come
//! from (catalog, studio roster or tests).
//!
//! `recommend` mirrors the JavaScript function, `runtime_rows` installs the
//! effective device/runtime fields, `create_recommendation_handler` is the
//! transport-free bridge handler, and `apply_cascade_selection` writes a
//! complete cascade choice through a small [`CascadeHost`] seam instead of
//! touching live manager objects directly.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt::Write as FmtWrite;
use std::fs;
use std::io::Write as IoWrite;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// Languages the built-in duplex runtime advertises, in catalog order.
pub const LANGUAGES: [&str; 9] = ["de", "en", "es", "fr", "ja", "ko", "pt", "ru", "zh"];

/// The three conversational layers of the cascade.
pub const CASCADE_ROLES: [&str; 3] = ["asr", "dialog", "tts"];

/// Default local dialogue brain (also a Nerve component).
pub const DEFAULT_DIALOG_ID: &str = "dialog-qwen3-0.6b-f32";

/// The Nerve stack, preferred when everything else is comparable.
const NERVE: [&str; 3] = ["asr-nemotron35-stream", DEFAULT_DIALOG_ID, "tts-voxcpm2"];

const PROFILES: [&str; 4] = ["balanced", "responsive", "voice", "gaming"];
const VOICE_MODES: [&str; 4] = ["any", "design", "reference", "both"];
const SPEAKER_MODES: [&str; 2] = ["solo", "group"];
const PIPELINES: [&str; 2] = ["semi-full-duplex", "cascade"];

// ------------------------------ JSON helpers ------------------------------

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn is_true(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Bool(true)))
}

fn is_false(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Bool(false)))
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn number_field(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

fn cap_flag(value: &Value, key: &str) -> bool {
    truthy(value.get("capabilities").and_then(|caps| caps.get(key)))
}

fn nonnegative(value: Option<f64>) -> bool {
    value.map(|n| n.is_finite() && n >= 0.0).unwrap_or(false)
}

fn positive(value: Option<f64>) -> bool {
    value.map(|n| n.is_finite() && n > 0.0).unwrap_or(false)
}

/// `Number(value)` coercion for the few places the JavaScript code accepted a
/// numeric string (the configured reserve).
fn js_number(value: Option<&Value>) -> f64 {
    match value {
        None | Some(Value::Null) => 0.0,
        Some(Value::Bool(flag)) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                0.0
            } else {
                trimmed.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Some(_) => f64::NAN,
    }
}

/// Serialize a number the way JavaScript prints it: integers without `.0`.
fn number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.0e15 {
        json!(value as i64)
    } else if value.is_finite() {
        json!(value)
    } else {
        Value::Null
    }
}

fn number_or_null(value: Option<f64>) -> Value {
    match value {
        Some(n) => number(n),
        None => Value::Null,
    }
}

fn js_number_text(value: f64) -> String {
    if !value.is_finite() {
        return if value.is_nan() {
            "NaN".to_string()
        } else if value > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    if value == 0.0 {
        return "0".to_string();
    }
    if value.fract() == 0.0 && value.abs() < 9.0e15 {
        return format!("{}", value as i64);
    }
    format!("{value}")
}

fn gigabytes(mb: f64) -> String {
    if mb < 1024.0 {
        format!("{} MiB", js_number_text(mb))
    } else {
        format!("{:.1} GiB", mb / 1024.0)
    }
}

fn label_of(model: &Value) -> String {
    match str_field(model, "label") {
        Some(label) if !label.is_empty() => label.to_string(),
        _ => str_field(model, "id").unwrap_or_default().to_string(),
    }
}

fn role_label(role: &str) -> &'static str {
    match role {
        "asr" => "ASR",
        "dialog" => "dialog",
        "tts" => "TTS",
        "s2s" => "speech-to-speech",
        _ => "",
    }
}

fn native_asr(model: &Value) -> bool {
    str_field(model, "id") == Some("asr-nemotron35-stream")
        || str_field(model, "backend") == Some("nemotron-stream")
}

fn is_nerve(id: &str) -> bool {
    NERVE.contains(&id)
}

// ------------------------------ model roles -------------------------------

/// Resolve the conversational role of a roster row.
pub fn model_role(model: &Value) -> Option<String> {
    if let Some(role) = model.get("role").or_else(|| model.get("pipelineRole")) {
        if truthy(Some(role)) {
            return Some(match role {
                Value::String(text) => text.clone(),
                Value::Number(_) | Value::Bool(_) => role.to_string(),
                _ => String::new(),
            });
        }
    }
    if cap_flag(model, "asr") || cap_flag(model, "speechToText") {
        return Some("asr".to_string());
    }
    if cap_flag(model, "tts") || cap_flag(model, "textToSpeech") {
        return Some("tts".to_string());
    }
    if cap_flag(model, "fullDuplex") || cap_flag(model, "speechToSpeech") {
        return Some("s2s".to_string());
    }
    // A background memory builder has an explicit 'brain' role, so only a
    // capability left over from a partial roster reaches this branch.
    if cap_flag(model, "brain") || cap_flag(model, "textGeneration") || cap_flag(model, "llm") {
        return Some("dialog".to_string());
    }
    None
}

fn is_usable(model: &Value) -> bool {
    matches!(
        model.get("support").and_then(|support| support.get("status")).and_then(Value::as_str),
        Some("supported") | Some("experimental")
    )
}

// __APPEND__