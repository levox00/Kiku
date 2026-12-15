//! Power, language and architecture settings, ported from `src/power-settings.js`.

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError(String);

impl SettingsError {
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SettingsError {}

type Result<T> = std::result::Result<T, SettingsError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(SettingsError(message.into()))
}

pub const LANGUAGES: [&str; 9] = ["de", "en", "es", "fr", "ja", "ko", "pt", "ru", "zh"];
pub const LANGUAGE_MODES: [&str; 10] = ["auto", "de", "en", "es", "fr", "ja", "ko", "pt", "ru", "zh"];
const DIALOG_GPU_LAYERS: [i64; 4] = [12, 22, 26, 99];
const DIALOG_BACKENDS: [&str; 4] = ["auto", "cpu", "cuda", "vulkan"];
const MAX_LISTEN_IDS: usize = 50;

pub const POWER_LIMITS: [(&str, i64, i64); 10] = [
    ("idleUnloadMinutes", 0, 240),
    ("callIdleMinutes", 0, 240),
    ("vramReserveMb", 0, 8192),
    ("minFreeVramMb", 0, 8192),
    ("pressureUtilPercent", 0, 100),
    ("pressureFreeVramMb", 0, 65536),
    ("pressureHits", 1, 10),
    ("restoreHits", 1, 10),
    ("downgradeCooldownMs", 0, 3_600_000),
    ("restoreCooldownMs", 0, 3_600_000),
];

fn label(key: &str) -> &'static str {
    match key {
        "idleUnloadMinutes" => "Idle unload minutes",
        "callIdleMinutes" => "Call idle minutes",
        "vramReserveMb" => "VRAM reserve (MiB)",
        "minFreeVramMb" => "Minimum free VRAM (MiB)",
        "pressureUtilPercent" => "Pressure GPU load (%)",
        "pressureFreeVramMb" => "Pressure free VRAM (MiB)",
        "pressureHits" => "Pressure hits before downgrade",
        "restoreHits" => "Calm hits before restore",
        "downgradeCooldownMs" => "Downgrade cooldown (ms)",
        "restoreCooldownMs" => "Restore cooldown (ms)",
        _ => "Setting",
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn clamp_int(value: &Value, min: i64, max: i64) -> Option<i64> {
    let number = number(value)?.round();
    if number.is_finite() && number >= min as f64 && number <= max as f64 {
        Some(number as i64)
    } else {
        None
    }
}

fn stored_string(value: Option<&Value>, fallback: &str, max: usize) -> String {
    match value.and_then(Value::as_str) {
        Some(text) if text.chars().count() <= max => text.to_string(),
        _ => fallback.to_string(),
    }
}

fn snowflake(value: &str) -> bool {
    (17..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn stored_ids(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(values)) = value else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for value in values {
        let text = match value {
            Value::String(text) => text.trim().to_string(),
            Value::Number(number) => number.to_string(),
            _ => continue,
        };
        if snowflake(&text) && !out.contains(&text) {
            out.push(text);
        }
        if out.len() >= MAX_LISTEN_IDS {
            break;
        }
    }
    out
}

fn bool_or(value: Option<&Value>, fallback: bool) -> bool {
    value.and_then(Value::as_bool).unwrap_or(fallback)
}

fn fallback_i64(fallback: &Value, key: &str) -> Option<f64> {
    fallback.get(key).and_then(number)
}

fn pick(raw: &Value, fallback: &Value, key: &str, default: i64) -> i64 {
    if let Some(value) = raw.get(key) {
        let limits = POWER_LIMITS.iter().find(|(name, _, _)| *name == key);
        if let Some((_, min, max)) = limits {
            if let Some(number) = clamp_int(value, *min, *max) {
                return number;
            }
        }
    }
    if let Some(number) = fallback_i64(fallback, key) {
        return number.round() as i64;
    }
    default
}

/// Normalize `control-settings.json` over the manager's current values.
pub fn power_settings(raw: &Value, fallback: &Value) -> Value {
    let raw = raw.as_object().cloned().unwrap_or_default();
    let fallback = fallback.as_object().cloned().unwrap_or_default();
    let raw_value = Value::Object(raw.clone());
    let fallback_value = Value::Object(fallback.clone());

    let idle_unload = pick(&raw_value, &fallback_value, "idleUnloadMinutes", 15);
    let call_idle = pick(&raw_value, &fallback_value, "callIdleMinutes", 5);
    let auto_downgrade = bool_or(
        raw.get("autoDowngrade"),
        bool_or(fallback.get("autoDowngrade"), true),
    );
    let language_mode = match raw.get("languageMode").and_then(Value::as_str) {
        Some(mode) if LANGUAGE_MODES.contains(&mode) => mode.to_string(),
        _ => "auto".to_string(),
    };
    let dialog_backend = match raw.get("dialogBackend").and_then(Value::as_str) {
        Some(backend) if DIALOG_BACKENDS.contains(&backend) => backend.to_string(),
        _ => "auto".to_string(),
    };
    let dialog_layers = match raw.get("dialogGpuLayers") {
        Some(Value::Number(number)) if number.as_i64().is_some_and(|value| DIALOG_GPU_LAYERS.contains(&value)) => number.as_i64().unwrap(),
        _ => 99,
    };
    let model_languages: Map<String, Value> = match raw.get("modelLanguages") {
        Some(Value::Object(map)) => map
            .iter()
            .filter(|(key, value)| !key.is_empty() && value.as_str().is_some_and(|v| LANGUAGE_MODES.contains(&v)))
            .take(500)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        _ => Map::new(),
    };
    let duplex = if let Some(value) = raw.get("duplex").and_then(Value::as_bool) {
        value
    } else if let Some(value) = raw.get("cascadeEnabled").and_then(Value::as_bool) {
        !value
    } else {
        false
    };

    json!({
        "idleUnloadMinutes": idle_unload,
        "callIdleMinutes": call_idle,
        "autoDowngrade": auto_downgrade,
        "asrSidecar": bool_or(raw.get("asrSidecar"), false),
        "targetUserId": raw.get("targetUserId").and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| value.is_empty() || snowflake(value))
            .unwrap_or(""),
        "listenAll": bool_or(raw.get("listenAll"), true),
        "listenUserIds": stored_ids(raw.get("listenUserIds")),
        "languageMode": language_mode,
        "dialogBackend": dialog_backend,
        "dialogGpuLayers": dialog_layers,
        "modelLanguages": model_languages,
        "duplex": duplex,
        "cascadeEnabled": !duplex,
        "cascadeAsrModel": stored_string(raw.get("cascadeAsrModel"), "parakeet-tdt-0.6b-v3:q8_0", 120),
        "cascadeDialogModel": stored_string(raw.get("cascadeDialogModel"), "Qwen3.5-4B-heretic-Q8_0", 120),
        "cascadeBrainModel": stored_string(raw.get("cascadeBrainModel"), "Qwen3.5-2B-Q8_0", 120),
        "cascadeTtsModel": stored_string(raw.get("cascadeTtsModel"), "Brain_Cascade_Starter/models/tts/de_DE-thorsten-medium.onnx", 120),
        "cascadeTtsVoice": stored_string(raw.get("cascadeTtsVoice"), "", 80),
        "cascadeLanguage": match raw.get("cascadeLanguage").and_then(Value::as_str) {
            Some(mode) if LANGUAGE_MODES.contains(&mode) => mode.to_string(),
            _ => "auto".to_string(),
        },
        "vramReserveMb": pick(&raw_value, &fallback_value, "vramReserveMb", 512),
        "minFreeVramMb": pick(&raw_value, &fallback_value, "minFreeVramMb", 1024),
        "pressureUtilPercent": pick(&raw_value, &fallback_value, "pressureUtilPercent", 90),
        "pressureFreeVramMb": pick(&raw_value, &fallback_value, "pressureFreeVramMb", 2048),
        "pressureHits": pick(&raw_value, &fallback_value, "pressureHits", 2),
        "restoreHits": pick(&raw_value, &fallback_value, "restoreHits", 4),
        "downgradeCooldownMs": pick(&raw_value, &fallback_value, "downgradeCooldownMs", 120_000),
        "restoreCooldownMs": pick(&raw_value, &fallback_value, "restoreCooldownMs", 60_000)
    })
}

fn validated_ids(value: &Value) -> Result<Vec<String>> {
    let Some(values) = value.as_array() else {
        return fail("Listening user IDs must be a list.");
    };
    let mut ids = Vec::new();
    for value in values {
        let text = match value {
            Value::String(text) => text.trim().to_string(),
            Value::Number(number) => number.to_string(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        if !text.is_empty() && !ids.contains(&text) {
            ids.push(text);
        }
    }
    if ids.len() > MAX_LISTEN_IDS {
        return fail(format!("At most {MAX_LISTEN_IDS} listening user IDs are allowed."));
    }
    for id in &ids {
        if !snowflake(id) {
            return fail("Every listening user ID must be a 17-20 digit Discord ID.");
        }
    }
    Ok(ids)
}

/// Apply a POST body over the current settings.
pub fn merge_power_settings(current: &Value, patch: &Value) -> Result<Value> {
    let mut next = current.clone();
    let Some(patch) = patch.as_object() else {
        return Ok(next);
    };
    let set = |next: &mut Value, key: &str, value: Value| {
        if let Some(object) = next.as_object_mut() {
            object.insert(key.to_string(), value);
        }
    };
    if let Some(backend) = patch.get("dialogBackend") {
        let value = backend.as_str().unwrap_or("");
        if !DIALOG_BACKENDS.contains(&value) {
            return fail("Choose Auto, CPU, CUDA or Vulkan for the dialog runtime.");
        }
        set(&mut next, "dialogBackend", Value::from(value));
    }
    if let Some(layers) = patch.get("dialogGpuLayers") {
        let valid = layers.as_i64().is_some_and(|value| DIALOG_GPU_LAYERS.contains(&value));
        if !valid {
            return fail("Choose 12, 22 or 26 layers, or full GPU offload.");
        }
        set(&mut next, "dialogGpuLayers", layers.clone());
    }
    for key in ["autoDowngrade", "asrSidecar", "listenAll"] {
        if let Some(value) = patch.get(key) {
            if !value.is_boolean() {
                let message = match key {
                    "autoDowngrade" => "Auto-downgrade must be true or false.",
                    "asrSidecar" => "ASR side channel must be true or false.",
                    _ => "Listen to everyone must be true or false.",
                };
                return fail(message);
            }
            set(&mut next, key, value.clone());
        }
    }
    if let Some(value) = patch.get("targetUserId") {
        let id = match value {
            Value::String(text) => text.trim().to_string(),
            Value::Null => String::new(),
            _ => value.to_string(),
        };
        if !id.is_empty() && !snowflake(&id) {
            return fail("Discord user ID must be 17-20 digits, or empty.");
        }
        set(&mut next, "targetUserId", Value::from(id));
    }
    if let Some(value) = patch.get("listenUserIds") {
        let ids = validated_ids(value)?;
        set(
            &mut next,
            "listenUserIds",
            Value::Array(ids.into_iter().map(Value::from).collect()),
        );
    }
    if let Some(value) = patch.get("languageMode") {
        let mode = value.as_str().unwrap_or("");
        if !LANGUAGE_MODES.contains(&mode) {
            return fail(format!("Language must be auto or one of: {}.", LANGUAGES.join(", ")));
        }
        set(&mut next, "languageMode", Value::from(mode));
    }
    for (key, max) in [
        ("cascadeAsrModel", 120),
        ("cascadeDialogModel", 120),
        ("cascadeBrainModel", 120),
        ("cascadeTtsModel", 120),
        ("cascadeTtsVoice", 80),
    ] {
        if let Some(value) = patch.get(key) {
            let value = match value {
                Value::String(text) => text.trim().to_string(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            if value.chars().count() > max {
                return fail(format!("{key} must be at most {max} characters."));
            }
            set(&mut next, key, Value::from(value));
        }
    }
    if let Some(value) = patch.get("cascadeLanguage") {
        let mode = value.as_str().unwrap_or("");
        if !LANGUAGE_MODES.contains(&mode) {
            return fail(format!("Cascade language must be auto or one of: {}.", LANGUAGES.join(", ")));
        }
        set(&mut next, "cascadeLanguage", Value::from(mode));
    }
    if let Some(value) = patch.get("cascadeEnabled") {
        if !value.is_boolean() {
            return fail("Cascade enabled must be true or false.");
        }
        let enabled = value.as_bool().unwrap_or(true);
        set(&mut next, "cascadeEnabled", Value::from(enabled));
        set(&mut next, "duplex", Value::from(!enabled));
    }
    if let Some(value) = patch.get("duplex") {
        if !value.is_boolean() {
            return fail("Duplex must be true or false.");
        }
        let duplex = value.as_bool().unwrap_or(false);
        set(&mut next, "duplex", Value::from(duplex));
        set(&mut next, "cascadeEnabled", Value::from(!duplex));
    }
    if let Some(value) = patch.get("modelLanguages") {
        let Some(map) = value.as_object() else {
            return fail("Per-model languages must be an object of modelId: language.");
        };
        if map.len() > 500 {
            return fail("Too many per-model language overrides (max 500).");
        }
        let mut out = Map::new();
        for (key, value) in map {
            if key.is_empty() || key.chars().count() > 120 {
                return fail("Invalid model id in per-model languages.");
            }
            let mode = value.as_str().unwrap_or("");
            if !LANGUAGE_MODES.contains(&mode) {
                return fail(format!("Language for {key} must be auto or one of: {}.", LANGUAGES.join(", ")));
            }
            out.insert(key.clone(), Value::from(mode));
        }
        set(&mut next, "modelLanguages", Value::Object(out));
    }
    for (key, min, max) in POWER_LIMITS {
        if let Some(value) = patch.get(key) {
            let Some(number) = clamp_int(value, min, max) else {
                return fail(format!("{} must be between {min} and {max}.", label(key)));
            };
            set(&mut next, key, Value::from(number));
        }
    }
    Ok(next)
}

/// An explicit per-model override wins; `auto` inherits the global mode.
pub fn effective_language(settings: &Value, model_id: &str) -> String {
    if let Some(override_language) = settings
        .get("modelLanguages")
        .and_then(|languages| languages.get(model_id))
        .and_then(Value::as_str)
    {
        if override_language != "auto" {
            return override_language.to_string();
        }
    }
    match settings.get("languageMode").and_then(Value::as_str).unwrap_or("auto") {
        "auto" => "auto".to_string(),
        mode => mode.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historic_idle_defaults_and_downgrade_knobs() {
        let settings = power_settings(&json!({}), &json!({}));
        assert_eq!(settings["idleUnloadMinutes"], 15);
        assert_eq!(settings["callIdleMinutes"], 5);
        assert_eq!(settings["autoDowngrade"], true);
        assert_eq!(settings["asrSidecar"], false);
        assert_eq!(settings["vramReserveMb"], 512);
        assert_eq!(settings["minFreeVramMb"], 1024);
        assert_eq!(settings["pressureUtilPercent"], 90);
        assert_eq!(settings["pressureFreeVramMb"], 2048);
        assert_eq!(settings["pressureHits"], 2);
        assert_eq!(settings["restoreHits"], 4);
    }

    #[test]
    fn stored_values_fall_back_and_fallback_values_win() {
        let settings = power_settings(
            &json!({"idleUnloadMinutes": 30, "callIdleMinutes": 7, "pressureHits": 0, "vramReserveMb": "x", "asrSidecar": "yes"}),
            &json!({"autoDowngrade": false, "vramReserveMb": 700}),
        );
        assert_eq!(settings["idleUnloadMinutes"], 30);
        assert_eq!(settings["callIdleMinutes"], 7);
        assert_eq!(settings["autoDowngrade"], false);
        assert_eq!(settings["vramReserveMb"], 700);
        assert_eq!(settings["pressureHits"], 2);
        assert_eq!(settings["asrSidecar"], false);
    }

    #[test]
    fn merge_validates_and_ignores_unknown_keys() {
        let base = power_settings(&json!({}), &json!({}));
        assert_eq!(merge_power_settings(&base, &json!({"autoDowngrade": false})).unwrap()["autoDowngrade"], false);
        assert_eq!(merge_power_settings(&base, &json!({"asrSidecar": true})).unwrap()["asrSidecar"], true);
        assert_eq!(merge_power_settings(&base, &json!({"vramReserveMb": 1024})).unwrap()["vramReserveMb"], 1024);
        assert!(merge_power_settings(&base, &json!({"pressureUtilPercent": 101})).unwrap_err().message().contains("between 0 and 100"));
        assert!(merge_power_settings(&base, &json!({"autoDowngrade": "yes"})).unwrap_err().message().contains("true or false"));
        assert_eq!(merge_power_settings(&base, &json!({"nonsense": 1})).unwrap(), base);
    }

    #[test]
    fn target_listening_and_language_validation() {
        let base = power_settings(&json!({}), &json!({}));
        assert_eq!(base["targetUserId"], "");
        let saved = merge_power_settings(&base, &json!({"targetUserId": "123456789012345678"})).unwrap();
        assert_eq!(saved["targetUserId"], "123456789012345678");
        assert!(merge_power_settings(&saved, &json!({"targetUserId": "123"})).is_err());
        let limited = merge_power_settings(
            &base,
            &json!({"listenAll": false, "listenUserIds": ["123456789012345678", "123456789012345678", "223456789012345678"]}),
        )
        .unwrap();
        assert_eq!(limited["listenAll"], false);
        assert_eq!(limited["listenUserIds"], json!(["123456789012345678", "223456789012345678"]));
        assert!(merge_power_settings(&base, &json!({"listenUserIds": ["123"]})).is_err());
        assert_eq!(effective_language(&json!({"languageMode": "auto"}), "haru"), "auto");
        let forced = merge_power_settings(&base, &json!({"languageMode": "de"})).unwrap();
        assert_eq!(effective_language(&forced, "haru"), "de");
        let overridden = merge_power_settings(&forced, &json!({"modelLanguages": {"haru": "en", "other": "auto"}})).unwrap();
        assert_eq!(effective_language(&overridden, "haru"), "en");
        assert_eq!(effective_language(&overridden, "other"), "de");
    }

    #[test]
    fn duplex_and_cascade_are_one_switch() {
        let defaults = power_settings(&json!({}), &json!({}));
        assert_eq!(defaults["duplex"], false);
        assert_eq!(defaults["cascadeEnabled"], true);
        let legacy = power_settings(&json!({"cascadeEnabled": false}), &json!({}));
        assert_eq!(legacy["duplex"], true);
        let duplex = merge_power_settings(&defaults, &json!({"duplex": true})).unwrap();
        assert_eq!(duplex["cascadeEnabled"], false);
        assert_eq!(merge_power_settings(&duplex, &json!({"cascadeEnabled": true})).unwrap()["duplex"], false);
        assert!(merge_power_settings(&defaults, &json!({"duplex": "yes"})).is_err());
    }

    #[test]
    fn dialog_offload_and_tts_defaults() {
        let defaults = power_settings(&json!({}), &json!({}));
        assert_eq!(defaults["dialogGpuLayers"], 99);
        assert_eq!(power_settings(&json!({"dialogGpuLayers": "26"}), &json!({}))["dialogGpuLayers"], 99);
        let updated = merge_power_settings(&defaults, &json!({"dialogBackend": "cuda", "dialogGpuLayers": 26})).unwrap();
        assert_eq!(updated["dialogGpuLayers"], 26);
        assert_eq!(power_settings(&updated, &json!({}))["dialogBackend"], "cuda");
        assert!(merge_power_settings(&updated, &json!({"dialogGpuLayers": 0})).is_err());
        assert!(defaults["cascadeTtsModel"].as_str().unwrap().ends_with("de_DE-thorsten-medium.onnx"));
    }
}