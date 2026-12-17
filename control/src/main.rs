//! Kiku – a native, graphite control surface for the Discord companion.
//! Built with Rune (https://github.com/anomalyco/rune) on a wgpu renderer.

#![forbid(unsafe_code)]
// The Windows launcher uses the dev build as well.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod brain;
mod bridge;
mod brain_ui;
mod graph;
mod controls;
mod model_selection;
mod model_tasks;
#[cfg(windows)]
mod caption;
mod recommendations;
mod navigation;
mod dashboard;
mod local_audio;
mod local_call;
mod local_memory;
mod persona;
mod conversation;
mod kiku_lab;
use navigation::{Destination, nav_item, title as page_title};
mod dropdown;
mod api_keys;
mod channel_debug;
mod speech_api;
mod fish_voice;
mod conversation_rating;
mod voice_roles;
use fish_voice::{DRAMA_MODEL, DRAMA_VOICE, S2_MODEL, S2_VOICE};
mod moderation;
mod integrations;
mod discord_bot;
mod discord_setup;
mod updates;
mod waifu;
mod waifu_service;
mod mouse;
use controls::{accent_button, pressable};
use dropdown::Field;
mod portraits;
mod tint;

use rune::tok::{motion, type_};
use rune::{AppSpec, Curve, Cx, Easing, El, Icon, LoopSpec, PointerEvent, TextEdit, Transition, Tx, col, el, icon, oklch, oklcha, row, text, text_input};

use std::collections::HashMap;


// Neutral surfaces keep the selected accent independent of the window chrome.
pub(crate) fn base() -> rune::Color { oklch(0.13, 0.0, 0.0) }
pub(crate) fn panel() -> rune::Color { oklch(0.17, 0.0, 0.0) }
pub(crate) fn card_top() -> rune::Color { oklch(0.22, 0.0, 0.0) }
pub(crate) fn card_bottom() -> rune::Color { oklch(0.185, 0.0, 0.0) }
pub(crate) fn raised() -> rune::Color { oklch(0.265, 0.0, 0.0) }
pub(crate) fn line() -> rune::Color { oklcha(0.89, 0.0, 0.0, 0.13) }
pub(crate) fn rim() -> rune::Color { oklcha(0.95, 0.0, 0.0, 0.17) }
pub(crate) fn rim_low() -> rune::Color { oklcha(0.95, 0.0, 0.0, 0.06) }
pub(crate) fn ink() -> rune::Color { oklch(0.975, 0.0, 0.0) }
pub(crate) fn muted() -> rune::Color { oklch(0.79, 0.0, 0.0) }
pub(crate) fn dim() -> rune::Color { oklch(0.675, 0.0, 0.0) }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SettingsSection {
    #[default]
    Appearance,
    Connection,
    Voice,
    ApiKeys,
    Runtime,
    Debug,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Overview,
    Call,
    Moderation,
    Chat,
    Actions,
    Gaming,
    Events,
    Soundboard,
    Relationships,
    Autonomy,
    Models,
    TestCenter,
    Voices,
    Brain,
    Personality,
    Waifu,
    Settings,
    Logs,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Call => "Call",
            Tab::Moderation => "Moderation",
            Tab::Chat => "Chat",
            Tab::Actions => "AI Actions",
            Tab::Gaming => "Gaming",
            Tab::Events => "Events",
            Tab::Soundboard => "Soundboard",
            Tab::Relationships => "Relationships",
            Tab::Autonomy => "Autonomy",
            Tab::Models => "Models",
            Tab::TestCenter => "Test Center",
            Tab::Voices => "Voices",
            Tab::Brain => "Brain",
            Tab::Personality => "Personality",
            Tab::Waifu => "Kiku Waifu",
            Tab::Settings => "Settings",
            Tab::Logs => "Logs",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TestCenterView {
    #[default]
    VoiceTest,
    LoadedModels,
}

// Everything fetched from the bot's bridge (docs/BRIDGE.md).
#[derive(Default)]
struct Snapshot {
    gpu: String,
    model: String,
    call: String,
    log: Vec<String>,
    error: String,
}

struct ChannelRow {
    guild_id: String,
    id: String,
    name: String,
    members: String,
}

struct ServerRow {
    name: String,
    members: u64,
    channels: Vec<ChannelRow>,
}

struct SettingRow {
    key: String,
    value: String,
    detail: String,
}

#[derive(Default)]
struct ModelRow {
    id: String,
    label: String,
    detail: String,
    active: bool,
    loaded: bool,
    installed: bool,
    languages: String,
    /// Whether the local adapter needed to run installed weights is ready.
    runtime_ready: Option<bool>,
    /// Architectures this model supports; empty means the bridge did not say (show all).
    pipelines: Vec<String>,
    /// A cascade component (ASR, dialog, brain, TTS) rather than a whole S2S model.
    component: bool,
    /// Cascade role, e.g. `asr`, `dialog`, `brain`, `tts`.
    role: String,
    /// Local model path, shown quietly.
    path: String,
    support: String,
    support_reason: String,
    configuration_issue: String,
    resources: serde_json::Value,
    external: bool,
    vram_estimate_mb: Option<u64>,
    benchmark: serde_json::Value,
}

struct Recommendation {
    result: serde_json::Value,
    pipeline: String,
    models: Vec<String>,
    reason: String,
    vram_mb: Option<u64>,
}

struct HistoryRow {
    id: String,
    label: String,
    at: u64,
}

/// Editable stable-layer fields, in display order.
const STABLE_FIELDS: [&str; 11] = [
    "traits", "expression", "humor", "formality", "socialStyle", "initiative",
    "responseLength", "habits", "vocabulary", "boundaries", "spontaneity",
];

struct PersonalityForm {
    profile: persona::Character,
    loaded: bool,
    dirty: bool,
    saved_fields: serde_json::Value,
    rewrite: persona::Rewrite,
    mode: String,
    preset: String,
    presets: Vec<(String, String, Option<serde_json::Value>)>,
    mood_label: String,
    mood_note: String,
    mood_energy: u32,
    mood_warmth: u32,
    fields: Vec<(&'static str, TextEdit)>,
    adaptive: Vec<String>,
    bond: String,
    history: Vec<HistoryRow>,
    notice: String,
    error: String,
}

impl Default for PersonalityForm {
    fn default() -> Self {
        Self {
            profile: persona::Character::default(),
            loaded: false,
            dirty: false,
            saved_fields: serde_json::Value::Null,
            rewrite: persona::Rewrite::default(),
            mode: "manual".into(),
            preset: String::new(),
            presets: Vec::new(),
            mood_label: String::new(),
            mood_note: String::new(),
            mood_energy: 50,
            mood_warmth: 50,
            fields: STABLE_FIELDS.iter().map(|key| (*key, TextEdit::new(""))).collect(),
            adaptive: Vec::new(),
            bond: String::new(),
            history: Vec::new(),
            notice: String::new(),
            error: String::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogFilter { All, Compact, Moe }

struct State {
    updates: updates::Updates,
    discord: discord_bot::Bot,
    local: local_call::Local,
    lab: kiku_lab::Lab,
    tab: Tab,
    history: navigation::History,
    waifu: waifu::Companion,
    snap: Snapshot,
    models: Vec<ModelRow>,
    // Only one reconnect probe may be outstanding while the host is offline.
    reconnect: Option<std::thread::JoinHandle<bool>>,
    offline: bool,
    settings: Vec<SettingRow>,
    servers: Vec<ServerRow>,
    target_user: TextEdit,
    notices: Vec<String>,
    status_notice: String,
    unload_pending: bool,
    unload_next_poll: f64,
    voice_configured: bool,
    voice_name: String,
    tts_view: serde_json::Value,
    api_keys: api_keys::Keys,
    channel_debug:channel_debug::DebugView,
    api_voice: speech_api::VoiceForm,
    conversation: conversation::Form,
    tts_transcript: TextEdit,
    tts_preset_name: TextEdit,
    tts_edit_model: String,
    tts_reference_editor: Option<bool>,
    tts_choose: bool,
    tts_notice: String,
    tts_save: Option<std::thread::JoinHandle<(serde_json::Value, Result<serde_json::Value, String>)>>,
    idle_unload: u32,
    call_idle: u32,
    call_idle_ms: u64,
    model_loaded: bool,
    model_switching: bool,
    model_loading: bool,
    model_last_error: String,
    model_job: serde_json::Value,
    model_job_poll: f64,
    model_job_unreachable: bool,
    model_job_dismissed: u64,
    resident_models: serde_json::Value,
    resident_notice: String,
    test_center_view: TestCenterView,
    settings_section: SettingsSection,
    moderation: moderation::Moderation,
    integrations: integrations::Integrations,
    recommendations_open: bool,
    advisor: recommendations::Advisor,
    model_action_notice: String,
    model_choices: HashMap<String, String>,
    model_task: Option<model_tasks::Task>,
    model_routing: serde_json::Value,
    dialog_filter: DialogFilter,
    rating_sort: Option<conversation_rating::Metric>,
    model_group_limits: HashMap<String, usize>,
    model_group_info: Option<String>,
    test_choices: HashMap<String, String>,
    test_audio_path: String,
    test_status: serde_json::Value,
    live_timing: serde_json::Value,
    test_notice: String,
    asr_sidecar: bool,
    tint: tint::Tint,
    animations: bool,
    motion_save_failed: bool,
    light: mouse::Light,
    last_poll: f64,
    poll_step: u8,
    /// false = 3-layer cascade, true = semi-full-duplex (see docs/PIPELINES.md).
    duplex: bool,
    joined: bool,
    vram_used_gb: f32,
    vram_total_gb: f32,
    gpu_reading_valid: bool,
    models_valid: bool,
    gpu_load: f32,
    gpu_temp: Option<f32>,
    model: &'static str,
    /// Live Brain event log and derived graph, shared by polling and SSE.
    brain: brain::Reducer,
    /// Brain workspace state: graph engine, inspector, activity, menus.
    brain_ui: brain_ui::BrainUi,
    brain_stream: Option<bridge::BrainStream>,
    brain_live: bool,
    identity_name: String,
    identity_traits: Vec<String>,
    identity_mood: String,
    identity_loaded: bool,
    name_input: TextEdit,
    personality: PersonalityForm,
    recommend: Option<Recommendation>,
    preferred_model: String,
    auto_downgrade: bool,
    dropdown: Option<dropdown::Open>,
    dialog_backend: String,
    dialog_backend_notice: String,
    dialog_gpu_layers: u64,
    vram_reserve: u32,
    // Persisted Discord user ID (GET/POST /api/target-user).
    target_loaded: bool,
    target_touched: bool,
    target_saved: String,
    target_seen: String,
    target_failed: Option<String>,
    local_memory: local_memory::Memory,
    target_changed_at: f64,
    target_hint: String,
    // Live call details from /api/status (or a join response).
    call_channel: String,
    call_people: Vec<String>,
    call_started_at: u64,
    /// Polls to trust the join response over a stale /api/status.
    join_grace: u8,
    // Listening allow-list (GET/POST /api/listen) and member search.
    listen_all: bool,
    listen_ids: Vec<String>,
    listen_names: std::collections::BTreeMap<String, String>,
    listen_loaded: bool,
    listen_dirty: bool,
    listen_edited_at: Option<std::time::Instant>,
    listen_saved: String,
    listen_failed: String,
    listen_hint: String,
    member_query: TextEdit,
    member_results: Vec<MemberRow>,
    member_last_query: String,
    member_search_at: Option<std::time::Instant>,
    member_searched: String,
}

impl Default for State {
    fn default() -> Self {
        // Demo values until the bridge (docs/BRIDGE.md) provides live data.
        Self {
            discord: discord_bot::Bot::default(),
            updates: updates::Updates::default(),
            local: local_call::Local::default(),
            lab: kiku_lab::Lab::default(),
            tab: Tab::Overview,
            history: navigation::History::default(),
            waifu: waifu::Companion::default(),
            snap: Snapshot::default(),
            models: Vec::new(),
            reconnect: None,
            offline: false,
            settings: Vec::new(),
            servers: Vec::new(),
            target_user: TextEdit::new(""),
            notices: Vec::new(),
            status_notice: String::new(),
            unload_pending: false,
            unload_next_poll: 0.0,
            voice_configured: false,
            voice_name: String::new(),
            tts_view: serde_json::Value::Null,
            api_keys: api_keys::Keys::default(),
            channel_debug:channel_debug::DebugView::default(),
            api_voice: speech_api::VoiceForm::new(),
            conversation: conversation::Form::default(),
            tts_transcript: TextEdit::new(""),
            tts_preset_name: TextEdit::new(""),
            tts_edit_model: String::new(),
            tts_reference_editor: None,
            tts_choose: false,
            tts_notice: String::new(),
            tts_save: None,
            idle_unload: 15,
            call_idle: 5,
            call_idle_ms: 0,
            model_loaded: false,
            model_switching: false,
            model_loading: false,
            model_last_error: String::new(),
            model_job: serde_json::Value::Null,
            model_job_poll: -1.0e9,
            model_job_unreachable: false,
            model_job_dismissed: 0,
            resident_models: serde_json::Value::Null,
            resident_notice: String::new(),
            test_center_view: TestCenterView::default(),
            settings_section: SettingsSection::default(),
            moderation: moderation::Moderation::default(),
            integrations: integrations::Integrations::default(),
            recommendations_open: false,
            advisor: recommendations::Advisor::default(),
            model_action_notice: String::new(),
            model_choices: HashMap::new(),
            model_task: Some(model_tasks::Task::Overview),
            model_routing: serde_json::Value::Null,
            dialog_filter: DialogFilter::All,
            rating_sort: None,
            model_group_limits: HashMap::new(),
            model_group_info: None,
            test_choices: HashMap::new(),
            test_audio_path: String::new(),
            test_status: serde_json::Value::Null,
            live_timing: serde_json::Value::Null,
            test_notice: String::new(),
            asr_sidecar: false,
            tint: tint::Tint::default(),
            animations: true,
            motion_save_failed: false,
            light: mouse::Light::default(),
            last_poll: -1.0e9,
            poll_step: 0,
            duplex: false,
            joined: false,
            // Live values start empty; the bridge fills them on the first pull.
            vram_used_gb: 0.0,
            vram_total_gb: 0.0,
            gpu_reading_valid: false,
            models_valid: false,
            gpu_load: 0.0,
            gpu_temp: None,
            model: "",
            brain: brain::Reducer::new(),
            brain_ui: brain_ui::BrainUi::default(),
            brain_stream: None,
            brain_live: false,
            identity_name: String::new(),
            identity_traits: Vec::new(),
            identity_mood: String::new(),
            identity_loaded: false,
            name_input: TextEdit::new(""),
            personality: PersonalityForm::default(),
            recommend: None,
            preferred_model: String::new(),
            auto_downgrade: false,
            dropdown: None,
            dialog_backend: "auto".into(),
            dialog_backend_notice: String::new(),
            dialog_gpu_layers: 99,
            vram_reserve: 0,
            target_loaded: false,
            target_touched: false,
            target_saved: String::new(),
            target_seen: String::new(),
            target_failed: None,
            local_memory: local_memory::Memory::default(),
            target_changed_at: 0.0,
            target_hint: String::new(),
            call_channel: String::new(),
            call_people: Vec::new(),
            call_started_at: 0,
            join_grace: 0,
            listen_all: true,
            listen_ids: Vec::new(),
            listen_names: std::collections::BTreeMap::new(),
            listen_loaded: false,
            listen_dirty: false,
            listen_edited_at: None,
            listen_saved: String::new(),
            listen_failed: String::new(),
            listen_hint: String::new(),
            member_query: TextEdit::new(""),
            member_results: Vec::new(),
            member_last_query: String::new(),
            member_search_at: None,
            member_searched: String::new(),
        }
    }
}

// Use the same flowing GPU field as the Brain canvas throughout the app.
#[derive(Clone, Copy)]
enum Surface {
    Panel(f32),
    Navigation,
    Inspector,
}

fn surface(s: &State, style: Surface, idle: bool, key: &str) -> El {
    let (radius, side) = match style {
        Surface::Panel(radius) => (radius, 0.0),
        Surface::Navigation => (0.0, 1.0),
        Surface::Inspector => (0.0, -1.0),
    };
    let [r, g, b] = s.tint.shader_rgb();
    let spot = mouse::local(s, key);
    let shader = rune::ElementShader::new(rune::ShaderSpec::new(concat!(include_str!("ripple.wgsl"), "\n", include_str!("surface.wgsl"))))
        .uniform_vec4([r, g, b, radius])
        .uniform_vec4([side, spot.xy[0], spot.xy[1], spot.strength])
        .uniform_vec4([spot.trail[0], spot.trail[1], 0.0, 0.0])
        .uniform_vec4(spot.ripple)
        .clock(idle);
    el().key(key.to_owned()).absolute(0.0, 0.0).w_full().h_full().shader(shader)
}

fn panel_surface(s: &State, radius: f32, key: &str) -> El {
    surface(s, Surface::Panel(radius), false, key)
}

fn ribbon_layer(s: &State, motion: bool, banner: bool, key: &'static str) -> El {
    let spot = if motion { mouse::local(s, key) } else { mouse::Spot::default() };
    let [r, g, b] = s.tint.shader_rgb();
    let shader = rune::ElementShader::new(rune::ShaderSpec::new(concat!(include_str!("ripple.wgsl"), "\n", include_str!("ribbons.wgsl"))))
        .uniform_vec4([spot.xy[0], spot.xy[1], spot.strength, if motion { 1.0 } else { 0.0 }])
        .uniform_vec4([r, g, b, if banner { 1.0 } else { 0.0 }])
        .uniform_vec4([spot.trail[0], spot.trail[1], spot.pull[0], spot.pull[1]])
        .uniform_vec4(spot.ripple)
        .clock(motion);
    el().key(key).absolute(0.0, 0.0).w_full().h_full().shader(shader)
}

// Pulls the bot's live state from the local bridge. Localhost HTTP takes a few
// milliseconds, so it runs directly in the press handler.
fn refresh_status(st: &mut State) {
    match bridge::get("/api/status") {
        Ok(v) => {
            // Structured GPU telemetry: gpuStats (new), then the gpu object
            // (older bridge); a bare string is kept only for display.
            let gpu = if v["gpuStats"].is_object() { &v["gpuStats"] } else { &v["gpu"] };
            st.snap.gpu = match &v["gpu"] {
                serde_json::Value::String(raw) => raw.clone(),
                _ => String::new(),
            };
            st.gpu_reading_valid = false;
            if let Some(obj) = gpu.as_object() {
                let used_value = obj.get("used").and_then(|x| x.as_f64());
                let total_value = obj.get("total").and_then(|x| x.as_f64());
                st.gpu_reading_valid = used_value.is_some_and(|x| x.is_finite() && x >= 0.0)
                    && total_value.is_some_and(|x| x.is_finite() && x > 0.0);
                let used = used_value.unwrap_or(0.0);
                let total = total_value.unwrap_or(0.0);
                st.vram_used_gb = (used / 1024.0) as f32;
                st.vram_total_gb = (total / 1024.0) as f32;
                st.gpu_load = obj.get("util").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                st.gpu_temp = obj.get("temp").and_then(|x| x.as_f64()).map(|t| t as f32);
            }
            // Model state: the structured modelState first, then the old model object.
            let model = if v["modelState"].is_object() { &v["modelState"] } else { &v["model"] };
            st.snap.model = model["label"].as_str().unwrap_or("").to_string();
            st.model_loaded = model["loaded"].as_bool().unwrap_or(false);
            st.model_switching = model["switching"].as_bool().unwrap_or(false);
            st.model_loading = model["loading"].as_bool().unwrap_or(false);
            st.model_last_error = model["lastError"].as_str().unwrap_or("").to_string();
            if v["localOnly"] == true { st.local.selected = true; }
            if v["brainBuilding"] == false { st.conversation.builder_idle(); }
            apply_call(st, &v["call"]);
            st.waifu.observe_call(&v["call"], v["join"]["pending"] == true);
            if v["join"]["pending"].as_bool() == Some(true) {
                st.notices = if st.local.active { vec![] } else { vec!["Loading models and joining the call…".into()] };
            } else if let Some(error) = v["join"]["error"].as_str().filter(|x| !x.is_empty()) {
                st.notices = vec![error.to_string()];
            } else if v["call"]["inCall"].as_bool() == Some(true) && st.notices.first().is_some_and(|x| x.contains("joining the call") || x.contains("10060")) {
                st.notices.clear();
            }
            let in_call = v["call"]["inCall"].as_bool().unwrap_or(false);
            if st.join_grace > 0 {
                // A join response just said we are in: ignore a stale poll or
                // two until /api/status catches up.
                st.join_grace -= 1;
                if in_call {
                    st.joined = true;
                    st.join_grace = 0;
                }
            } else {
                st.joined = in_call;
            }
            st.voice_configured = v["voice"]["configured"].as_bool().unwrap_or(false);
            st.voice_name = v["voice"]["name"].as_str().unwrap_or("").to_string();
            st.snap.error.clear();
        }
        Err(e) => { st.gpu_reading_valid = false; st.snap.error = e; },
    }
}

fn refresh_log(st: &mut State) {
    match bridge::get("/api/log?lines=60") {
        Ok(v) => {
            st.snap.log = v["lines"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            st.snap.error.clear();
        }
        Err(e) => st.snap.error = e,
    }
}
fn refresh_models(st: &mut State) {
    match bridge::get("/api/models") {
        Ok(v) => {
            st.conversation.status = v["conversation"].clone();
            st.model_routing = v["routing"].clone();
            st.conversation.assigned = v["routing"]["dedicated"].clone();
            st.conversation.persona_model = v["personaModel"].clone();
            st.models_valid = v["models"].is_array();
            let rows = v["models"].as_array().cloned().unwrap_or_default();
            st.models = rows.iter().filter_map(|m| {
                let id = m["id"].as_str()?.to_string();
                let langs = m["languages"].as_array().map(|l| l.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(",")).unwrap_or_default();
                Some(ModelRow {
                    id,
                    label: m["label"].as_str().unwrap_or("?").to_string(),
                    detail: format!("{} · {}{}{}{}", m["backend"].as_str().unwrap_or("-"), m["quantization"].as_str().unwrap_or("-"), if langs.is_empty() { String::new() } else { format!(" · {langs}") }, if m["support"]["status"].as_str() == Some("experimental") { " · experimental" } else { "" }, m["license"].as_str().map(|license| format!(" · {license}")).unwrap_or_default()),
                    languages: langs,
                    active: m["active"].as_bool().unwrap_or(false),
                    loaded: m["loaded"].as_bool().unwrap_or(false),
                    installed: m["installed"].as_bool().unwrap_or(false),
                    runtime_ready: m["runtimeReady"].as_bool(),
                    pipelines: m["pipelines"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                    // Older bridges do not send these: the UI then just shows the flat roster.
                    component: m["component"].as_bool().unwrap_or(false),
                    role: m["role"].as_str().unwrap_or("").to_string(),
                    path: m["path"].as_str().unwrap_or("").to_string(),
                    support: m["support"]["status"].as_str().unwrap_or("").to_string(),
                    support_reason: m["support"]["reason"].as_str().unwrap_or("").to_string(),
                    configuration_issue: m["configurationIssue"].as_str().unwrap_or("").to_string(),
                    resources: m["resources"].clone(),
                    external: m["external"].as_bool().unwrap_or(false),
                    vram_estimate_mb: m["vramEstimateMb"].as_u64(),
                    benchmark: m["benchmark"].clone(),
                })
            }).collect();
            // The bridge may embed the recommendation in the roster response.
            if st.preferred_model.is_empty() { if let Some(rec) = parse_recommend(&v["recommend"], pipeline_name(st.duplex)) {
                st.recommend = Some(rec);
            }}
            st.snap.error.clear();
        }
        Err(e) => { st.models_valid = false; st.snap.error = e; },
    }
}

fn refresh_model_job(st: &mut State) {
    if let Ok(job) = bridge::get("/api/models/jobs") {
        st.model_job_unreachable = false;
        if job["running"].as_bool() != Some(true) && job["finished"].as_u64().is_some_and(|at| at == st.model_job_dismissed) { return; }
        let completed = st.model_job["running"].as_bool() == Some(true) && job["phase"].as_str() == Some("done");
        st.model_job = job;
        if completed {
            let action = st.model_job["action"].as_str().unwrap_or("").to_string();
            let id = st.model_job["id"].as_str().unwrap_or("").to_string();
            refresh_models(st);
            refresh_tts(st);
            if action == "load" && (id.starts_with("asr-") || id.starts_with("dialog-")) { set_recommend_anchor(st, &id); }
        }
    } else if st.model_job["running"].as_bool() == Some(true) {
        st.model_job_unreachable = true;
    }
}

// The bridge starts the load and returns at once; the status pull right after
// shows "switching" and the next Refresh shows the outcome.
fn switch_model(st: &mut State, id: &str) {
    st.model_action_notice.clear();
    match bridge::post("/api/models/activate", &serde_json::json!({ "id": id })) {
        Ok(_) => {
            st.snap.error.clear();
            refresh_status(st);
            refresh_models(st);
        }
        Err(e) => { st.model_action_notice = e.clone(); st.snap.error = e; },
    }
}
fn run_model_job(st: &mut State, action: &str, id: &str) {
    if st.brain_ui.dev { return; }
    st.model_action_notice.clear();
    match bridge::post("/api/models/jobs", &serde_json::json!({"action": action, "id": id})) {
        Ok(job) => { st.model_job = job; st.model_job_poll = -1.0e9; st.model_job_unreachable = false; st.model_job_dismissed = 0; st.snap.error.clear(); }
        Err(e) => { st.model_action_notice = e.clone(); st.snap.error = e; },
    }
}

pub(crate) fn ago(at: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let secs = now.saturating_sub(at) / 1000;
    if secs < 60 { format!("{secs}s ago") } else if secs < 3600 { format!("{}m ago", secs / 60) } else { format!("{}h ago", secs / 3600) }
}

fn refresh_servers(st: &mut State) {
    match bridge::get("/api/servers") {
        Ok(v) => {
            st.servers = v["servers"].as_array().cloned().unwrap_or_default().iter().map(|g| ServerRow {
                name: g["name"].as_str().unwrap_or("?").to_string(),
                members: g["members"].as_u64().unwrap_or(0),
                channels: g["voiceChannels"].as_array().cloned().unwrap_or_default().iter().map(|c| ChannelRow {
                    guild_id: g["id"].as_str().unwrap_or("").to_string(),
                    id: c["id"].as_str().unwrap_or("").to_string(),
                    name: c["name"].as_str().unwrap_or("?").to_string(),
                    members: c["members"].as_array().map(|a| a.iter().filter_map(|m| m["name"].as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default(),
                }).collect(),
            }).collect();
            st.snap.error.clear();
        }
        Err(e) => st.snap.error = e,
    }
}

fn name_list(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::Array(items) => items.iter().filter_map(|x| {
            x.as_str().map(str::to_string)
                .or_else(|| x["displayName"].as_str().map(str::to_string))
                .or_else(|| x["name"].as_str().map(str::to_string))
                .or_else(|| x["username"].as_str().map(str::to_string))
        }).collect(),
        serde_json::Value::String(s) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

// Consume the call object from /api/status or a join response, defensively:
// older bridges only send voiceChannel/conversation/inCall.
fn apply_call(st: &mut State, call: &serde_json::Value) {
    if !call.is_object() {
        return;
    }
    st.local.observe(call);
    if let Some(channel) = call["voiceChannel"].as_str() {
        st.call_channel = channel.to_string();
    }
    if let Some(conversation) = call["conversation"].as_str() {
        st.snap.call = conversation.to_string();
    }
    let people = call.get("participants").or_else(|| call.get("people")).or_else(|| call.get("members"));
    if let Some(people) = people {
        st.call_people = name_list(people);
    }
    if let Some(started) = call["startedAt"].as_u64() {
        st.call_started_at = started;
    }
}

fn call_duration(s: &State) -> String {
    if s.call_started_at == 0 {
        return "–".to_string();
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    // Accept seconds or milliseconds from the bridge.
    let started = if s.call_started_at > 100_000_000_000 { s.call_started_at } else { s.call_started_at * 1000 };
    let secs = now.saturating_sub(started) / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn in_call_details(s: &State) -> El {
    col().w_full().gap(3.0)
        .child(metric("Channel", if s.call_channel.is_empty() { "–".to_string() } else { s.call_channel.clone() }))
        .child(metric("Participants", if s.call_people.is_empty() { "–".to_string() } else { s.call_people.join(", ") }))
        .child(metric("Duration", call_duration(s)))
        .child(metric("Conversation", if s.snap.call.is_empty() { "idle".to_string() } else { s.snap.call.clone() }))
}
fn notices(v: &serde_json::Value) -> Vec<String> {
    v["notices"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

fn open_connection(st: &mut State) {
    Destination::Settings(SettingsSection::Connection).visit(st);
}

// Join the call of the Discord user typed into Settings; without an id the
// Settings page opens so one can be entered.
fn join_user(st: &mut State) {
    let id = st.target_user.text.trim().to_string();
    if id.is_empty() {
        // Settings only when there is no call to act on.
        if !st.joined {
            open_connection(st);
        }
        return;
    }
    match bridge::post("/api/call/join", &serde_json::json!({ "userId": id })) {
        Ok(v) => {
            st.joined = v["call"]["inCall"].as_bool().unwrap_or(false);
            st.join_grace = if st.joined { 3 } else { 0 };
            st.notices = notices(&v);
            apply_call(st, &v["call"]);
        }
        Err(e) => {
            // Not in a call: offer the server/channel picker instead.
            st.notices = vec![e];
            if !st.joined {
                Destination::Page(Tab::Call).visit(st);
                refresh_servers(st);
            }
        }
    }
}

fn join_channel(st: &mut State, guild: &str, channel: &str) {
    match bridge::post("/api/call/join", &serde_json::json!({ "guildId": guild, "channelId": channel })) {
        Ok(v) => {
            st.joined = v["call"]["inCall"].as_bool().unwrap_or(false);
            st.join_grace = if st.joined { 3 } else { 0 };
            st.notices = notices(&v);
            apply_call(st, &v["call"]);
        }
        Err(e) => st.notices = vec![e],
    }
    refresh_servers(st);
}

fn leave_call(st: &mut State) {
    let path=if st.local.active {"/api/call/local/end"} else {"/api/call/leave"};
    match bridge::post(path, &serde_json::json!({})) {
        Ok(v) => {
            st.joined = v["call"]["inCall"].as_bool().unwrap_or(false);
            st.join_grace = 0;
            if !st.joined {
                st.snap.call.clear();
                st.call_channel.clear();
                st.call_people.clear();
                st.call_started_at = 0;
            }
            apply_call(st, &v["call"]);
            st.notices = notices(&v);
            st.status_notice = st.notices.first().cloned().unwrap_or_else(|| if st.joined { "Call is still active.".into() } else { "Left the call.".into() });
        }
        Err(e) => { st.status_notice = format!("Could not leave call: {e}"); st.notices = vec![e]; }
    }
}
fn refresh_power(st: &mut State) {
    match bridge::get("/api/power") {
        Ok(v) => {
            st.idle_unload = v["idleUnloadMinutes"].as_u64().unwrap_or(0) as u32;
            st.call_idle = v["callIdleMinutes"].as_u64().unwrap_or(0) as u32;
            st.call_idle_ms = v["callIdleMs"].as_u64().unwrap_or(0);
            st.model_loaded = v["modelLoaded"].as_bool().unwrap_or(st.model_loaded);
            st.auto_downgrade = v["autoDowngrade"].as_bool().unwrap_or(false);
            st.asr_sidecar = v["asrSidecar"].as_bool().unwrap_or(false);
            st.duplex = v["duplex"].as_bool().unwrap_or(st.duplex);
            st.dialog_backend = v["dialogBackend"].as_str().unwrap_or("auto").to_string();
            st.dialog_gpu_layers = v["dialogGpuLayers"].as_u64().unwrap_or(99);
            st.vram_reserve = v["vramReserveMb"].as_u64().unwrap_or(0) as u32;
        }
        Err(e) => st.snap.error = e,
    }
}

fn set_dialog_backend(st: &mut State, backend: &'static str) {
    match bridge::post("/api/power", &serde_json::json!({"dialogBackend": backend})) {
        Ok(_) => { st.dialog_backend_notice = "Saved for the next dialog model load.".into(); refresh_power(st); refresh_models(st); }
        Err(e) => st.dialog_backend_notice = e,
    }
}

fn set_dialog_gpu_layers(st: &mut State, layers: u64) {
    match bridge::post("/api/power", &serde_json::json!({"dialogGpuLayers": layers})) {
        Ok(_) => { st.dialog_backend_notice = "Saved for the next dialog model load.".into(); refresh_power(st); }
        Err(e) => st.dialog_backend_notice = e,
    }
}

fn set_asr_sidecar(st: &mut State) {
    match bridge::post("/api/power", &serde_json::json!({"asrSidecar": !st.asr_sidecar})) {
        Ok(_) => { st.snap.error.clear(); refresh_power(st); }
        Err(e) => st.snap.error = e,
    }
}

fn set_power(st: &mut State, field: &'static str, delta: i64) {
    let current = if field == "idleUnloadMinutes" { st.idle_unload } else { st.call_idle } as i64;
    let next = (current + delta).clamp(0, 240) as u32;
    let mut body = serde_json::Map::new();
    body.insert(field.to_string(), serde_json::json!(next));
    match bridge::post("/api/power", &serde_json::Value::Object(body)) {
        Ok(_) => { st.snap.error.clear(); refresh_power(st); }
        Err(e) => st.snap.error = e,
    }
}

fn valid_discord_id(id: &str) -> bool {
    (17..=20).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

fn target_save_due(s: &State, current: &str, now: f64) -> bool {
    current != s.target_saved
        && s.target_failed.as_deref() != Some(current)
        && now - s.target_changed_at >= 1.0
        && (!current.is_empty() || s.target_touched)
}

// Persist the Discord user ID: load the saved value once, then save it about a
// second after typing stops. The field is never overwritten while edited.
fn sync_target_user(s: &mut State, now: f64) {
    if !s.target_loaded {
        if let Ok(v) = bridge::get("/api/target-user") {
            s.local_memory.receive(&v);
            let saved = v["userId"].as_str().unwrap_or("").trim().to_string();
            s.target_saved = saved.clone();
            s.target_seen = s.target_user.text.trim().to_string();
            if !s.target_touched {
                s.target_user = TextEdit::new(&saved);
                s.target_seen = saved;
            }
        }
        // One attempt; a missing endpoint must not hit the bridge every frame.
        s.target_loaded = true;
    }
    let current = s.target_user.text.trim().to_string();
    if s.target_seen != current {
        s.target_seen = current.clone();
        s.target_changed_at = now;
        s.target_failed = None;
    }
    if !current.is_empty() && !valid_discord_id(&current) {
        s.target_hint = "invalid Discord id".to_string();
        return;
    }
    if s.target_hint == "invalid Discord id" {
        s.target_hint.clear();
    }
    if !target_save_due(s, &current, now) { return; }
    match bridge::post("/api/target-user", &serde_json::json!({ "userId": current.clone() })) {
        Ok(v) => {
            s.local_memory.receive(&v);
            s.target_saved = current;
            s.target_hint = "saved".to_string();
        }
        Err(e) => {
            s.target_failed = Some(current);
            s.target_hint = format!("save failed: {e}");
        }
    }
}

fn step_button(s: &State, label: &'static str, field: &'static str, delta: i64) -> El {
    controls::compact(s, &format!("step-{field}-{delta}"), false, el().size(28.0, 28.0).radius(8.0).center()
        .on_press(move |st: &mut State| set_power(st, field, delta))
        .child(text(label).font(type_::LABEL).color(ink())))
}

fn reserve_button(s: &State, label: &'static str, delta: i64) -> El {
    controls::compact(s, &format!("reserve-{delta}"), false, el().size(28.0, 28.0).radius(8.0).center()
        .on_press(move |st: &mut State| set_reserve(st, delta))
        .child(text(label).font(type_::LABEL).color(ink())))
}

fn stepper_row(s: &State, title: &'static str, value: u32, field: &'static str) -> El {
    row().w_full().center().flex_wrap()
        .child(text(title).font(type_::BODY).color(ink()).min_w(0.0).max_lines(1).truncate())
        .child(el().grow(1.0).min_w(8.0))
        .child(row().center().gap(8.0)
            .child(step_button(s, "−", field, -1))
            .child(text(format!("{value} min")).font(type_::LABEL).color(muted()))
            .child(step_button(s, "+", field, 1)))
}
fn refresh_settings(st: &mut State) {
    match bridge::get("/api/settings") {
        Ok(v) => {
            st.local_memory.receive(&v);
            st.settings = v["settings"].as_array().cloned().unwrap_or_default().iter().map(|x| SettingRow {
                key: x["key"].as_str().unwrap_or("?").to_string(),
                value: match &x["current"] {
                    serde_json::Value::Null => "not set".to_string(),
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                },
                detail: format!("{} · {}{}", x["type"].as_str().unwrap_or("string"), x["scope"].as_str().unwrap_or("bot"),
                    if x["reload"].as_bool().unwrap_or(false) { " · needs reload" } else { "" }),
            }).collect();
            st.snap.error.clear();
        }
        Err(e) => st.snap.error = e,
    }
}

fn refresh_tts(st: &mut State) {
    match bridge::get_private("/api/tts") {
        Ok(v) => { st.tts_view = v; speech_api::sync(st); }
        Err(_) => st.tts_view = serde_json::Value::Null,
    }
}
fn update_tts(st: &mut State, body: serde_json::Value) {
    if st.brain_ui.dev || st.tts_save.is_some() { return; }
    st.tts_notice = match body["action"].as_str() {
        Some("import") => "Converting reference audio…",
        Some("drama-storage") => "Updating SSD options…",
        _ => "Saving voice selection…",
    }.into();
    st.model_action_notice = st.tts_notice.clone();
    st.tts_save = Some(std::thread::spawn(move || {
        let result = bridge::save_voice(&body);
        (body, result)
    }));
}

fn poll_voice_save(st: &mut State, tx: &mut Tx) -> bool {
    let Some(job) = &st.tts_save else { return false; };
    if !job.is_finished() {
        tx.wake_after(std::time::Duration::from_millis(80));
        return false;
    }
    let (body, result) = st.tts_save.take().unwrap().join()
        .unwrap_or_else(|_| (serde_json::Value::Null, Err("Voice selection could not be saved.".into())));
    let chosen = if body["action"].as_str() == Some("model") { body["id"].as_str().map(|id| format!("tts-{id}")) } else { None };
    match result {
        Ok(v) => {
            st.tts_view = v;
            if matches!(body["action"].as_str(), Some("import" | "prompt-save"))
                && body["name"] == st.tts_preset_name.text && body["text"] == st.tts_transcript.text {
                st.tts_transcript = TextEdit::new("");
                st.tts_preset_name = TextEdit::new("");
            }
            if matches!(body["action"].as_str(), Some("model" | "api" | "lab")) {
                st.test_choices.remove("tts");
                st.tts_edit_model = st.tts_view["model"].as_str().unwrap_or_default().to_owned();
                st.tts_choose = false;
            }
            st.tts_notice = if body["action"] == "drama-storage" { String::new() } else { "Voice selection saved.".into() };
            st.model_action_notice.clear();
            refresh_models(st);
            if let Some(id) = chosen { set_recommend_anchor(st, &id); }
        }
        Err(e) => { if body["action"]=="api" { st.api_voice.alert=e.clone(); } st.tts_notice = e.clone(); st.model_action_notice = e; },
    }
    true
}

const AUDIO_FILE_HINT: &str = "Choose one audio track without video. Kiku detects the format and converts a local copy for the model.";

// No extension filter. The host checks the contents, including recordings without a suffix.
fn audio_file_button(
    s: &State, key: &str, title: &'static str, enabled: bool,
    on_pick: impl Fn(&mut State, Result<String, String>) + Clone + 'static,
) -> El {
    let button = row().h(33.0).px(12.0).gap(8.0).radius(8.0).center_y().fill(raised()).border(1.0, line())
        .role("button").label(title)
        .child(icon(&ICON_VOICE,16.0).color(muted()))
        .child(text(title).font(type_::LABEL).color(if enabled { ink() } else { dim() }));
    if !enabled { return button; }
    controls::button(s, key, button.focusable(true).press_on_return().on_press_tx(move |_: &mut State, tx: &mut Tx| {
        let options = rune::FileDialogOptions { title: title.into(), ..Default::default() }.add_to_recent(false);
        let picked = on_pick.clone();
        tx.open_file(options, move |st: &mut State, result, _| match result {
            Ok(Some(path)) => picked(st, path.into_os_string().into_string()
                .map_err(|_| "Choose a recording with a valid Unicode file name.".into())),
            Ok(None) => {},
            Err(e) => picked(st, Err(e.to_string())),
        });
    }))
}

fn tts_card(s: &State) -> El {
    let mut body = col().w_full().gap(10.0)
        .child(text(if s.joined { "Switching a Cascade model stops the current reply. The call stays connected." } else { "Changes apply to the next sentence" }).font(type_::LABEL).color(muted()).w_full());
    if let Some(models) = s.tts_view["models"].as_array() {
        let edit_model = if s.tts_edit_model.is_empty() { s.tts_view["model"].as_str().unwrap_or("amy") } else { &s.tts_edit_model };
        let key = if s.tts_choose { "voices-done" } else { "voices-choose" };
        let label = if s.tts_choose { "Done" } else { "Choose local voice" };
        let mut sources = row().w_full().flex_wrap().gap(8.0).center_y().child(controls::button(s,key,row().h(32.0).px(11.0).gap(8.0).radius(8.0).center()
            .role("button").label(label).focusable(true).press_on_return().expanded(s.tts_choose)
            .on_press(|st: &mut State| st.tts_choose = !st.tts_choose)
            .child(text(label).font(type_::LABEL).color(ink()))
            .child(icon(&controls::CHEVRON,14.0).color(muted())
                .rotate(if s.tts_choose { std::f32::consts::PI } else { 0.0 }).rotate_motion(motion::SNAPPY))));
        for model in models.iter().filter(|model| model["api"].is_object()) {
            let id = model["id"].as_str().unwrap_or_default().to_owned();
            let title = model["label"].as_str().unwrap_or("Speech API").to_owned();
            let open = !s.tts_choose && edit_model == id;
            let selected = s.tts_view["model"] == id;
            let color = if open { base() } else { ink() };
            let key = format!("tts-edit-{id}");
            let mut tab = row().h(32.0).px(12.0).gap(5.0).radius(8.0).center().role("button")
                .label(if selected { format!("{title} · Selected voice") } else { title.clone() })
                .focusable(true).press_on_return()
                .on_press(move |st: &mut State| speech_api::edit(st,&id));
            if selected { tab = tab.child(icon(&controls::CHECK, 14.).color(color).a11y_hidden()); }
            let tab = controls::tab(s, &key, open, tab.child(text(title).font(type_::LABEL).color(color)));
            sources = sources.child(model_selection::outline(s, tab, selected && !open, 8.));
        }
        body = body.child(sources);
        if s.tts_choose || s.tts_view["model"] != edit_model {
            if let Some(active) = models.iter().find(|m| m["id"] == s.tts_view["model"]) {
                body = body.child(text(format!("Active · {}",active["label"].as_str().unwrap_or("Voice")))
                    .font(type_::LABEL).color(muted()).w_full().max_lines(2));
            }
        }
        for model in models {
            if model["id"]=="kiku-lab" || (s.tts_choose && model["api"].is_object()) { continue; }
            if !s.tts_choose && model["id"].as_str() != Some(edit_model) { continue; }
            let id = model["id"].as_str().unwrap_or("").to_string();
            let selected = s.tts_view["model"].as_str() == Some(id.as_str());
            let available = model["available"].as_bool().unwrap_or(false);
            let reference = model["reference"].as_bool().unwrap_or(false);
            let label = model["label"].as_str().unwrap_or("Voice").to_string();
            let detail = model["detail"].as_str().unwrap_or("").to_string();
            let mut item = row().w_full().center().flex_wrap().gap(8.0).padding(10.0).radius(9.0).fill(panel());
            if selected { item = item.child(model_selection::marker(s, "voice", &id, &label)); }
            item = item.child(col().grow(1.0).min_w(0.0).gap(2.0)
                    .child(text(label).font(type_::BODY).color(ink()))
                    .child(text(detail).font(type_::LABEL).color(dim()).w_full().max_lines(2).truncate()));
            if s.tts_choose && (reference || model["prompt"].as_bool() == Some(true)) {
                let edit_id = id.clone();
                item = item.child(controls::button(s,&format!("tts-edit-{id}"),el().h(28.0).px(10.0).radius(7.0).center()
                    .on_press(move |st: &mut State| { st.tts_reference_editor = None; st.tts_edit_model = edit_id.clone(); st.tts_choose = false; st.tts_notice.clear(); st.tts_preset_name = TextEdit::new(""); st.tts_transcript = TextEdit::new(""); })
                    .child(text(if edit_model == id { "Editing presets" } else { "Voice presets" }).font(type_::LABEL).color(ink()))));
            }
            if let Some(button) = kiku_lab::link(s,&id,false) { item = item.child(button); }
            if selected && (!fish_voice::local_voice(&id) || available) { item = item.child(text("Active").font(type_::LABEL).color(ink())); }
            else if model["api"].is_object() {
                item = item.child(text("Editing").font(type_::LABEL).color(dim()));
            }
            else if available {
                let use_id = id.clone();
                item = item.child(controls::button(s,&format!("tts-use-{id}"),el().h(28.0).px(12.0).radius(7.0).center()
                    .role("button").label("Use local voice").focusable(true).press_on_return()
                    .on_press(move |st: &mut State| update_tts(st, serde_json::json!({"action":"model","id":use_id})))
                    .child(text("Use").font(type_::LABEL).color(ink()))));
            } else if fish_voice::local_voice(&id) && (model["installed"] == true || model["external"] == true) {
                item = item.child(text("Unavailable").font(type_::LABEL).color(muted()));
            } else if let Some(download_id) = model["downloadId"].as_str().map(str::to_string) {
                let installed = s.models.iter().find(|row| row.id == download_id).is_some_and(|row| row.installed);
                if installed {
                    item = item.child(text("Runtime unavailable · see setup").font(type_::LABEL).color(dim()));
                } else {
                    item = item.child(model_action_button(s, &format!("tts-download-{id}"), "Download", s.model_job["running"] != true,
                        move |st| {
                            run_model_job(st, "download", &download_id);
                            st.tts_notice = st.model_action_notice.clone();
                        }));
                }
            } else { item = item.child(text("Not installed").font(type_::LABEL).color(dim())); }
            if fish_voice::local_voice(&id) {
                item = item.child(fish_voice::notice("tts",&id,&model["resources"],model["installed"].as_bool().unwrap_or(available),
                    model["runtimeReady"].as_bool(),model["external"] == true));
            }
            if let Some(row)=s.models.iter().find(|m|m.id==format!("tts-{id}")) {
                if !model["api"].is_object() && !fish_voice::local_voice(&id) && row.vram_estimate_mb.is_some() {
                    item=item.child(text(model_vram_label(row)).font(micro_tok()).color(muted()));
                }
                if row.active && available && !model["api"].is_object() && row.id!="tts-kiku-lab" && row.installed && row.runtime_ready!=Some(false) {
                    let target=row.id.clone();
                    item=item.child(model_action_button(s,&format!("voice-speed-{id}"),"Speed test",!s.joined && s.model_job["running"]!=true,
                        move |st|run_model_job(st,"benchmark",&target)));
                }
            }
            item = model_selection::outline(s, item, selected, 9.);
            body = body.child(item.key(format!("voice-item-{id}")).transition(page_transition(!s.animations)));
        }
        if let Some(model) = models.iter().find(|m| !s.tts_choose && m["id"].as_str() == Some(edit_model)) {
            let name = model["label"].as_str().unwrap_or("Voice");
            let dual = model["reference"] == true && model["prompt"] == true;
            let reference_active = dual && s.tts_view["voxMode"] == "reference";
            let editing_reference = dual && s.tts_reference_editor.unwrap_or(reference_active);
            if dual {
                let mut modes = row().w_full().flex_wrap().center_y().gap(8.0);
                for (want_reference, label, key) in [(false, "Voice Design", "tts-design-tab"), (true, "Reference audio", "tts-reference-tab")] {
                    let current = editing_reference == want_reference;
                    modes = modes.child(controls::button(s, key, el().h(32.0).px(12.0).radius(8.0).center()
                        .fill(if current { raised() } else { panel() }).border(1.0, if current { rim() } else { line() })
                        .on_press(move |st: &mut State| st.tts_reference_editor = Some(want_reference))
                        .child(text(label).font(type_::LABEL).color(if current { ink() } else { muted() }))));
                }
                let current = if reference_active { "Active · Reference audio" } else { "Active · Voice Design" };
                body = body.child(modes.child(text(current).font(type_::LABEL).color(muted())));
                if !editing_reference && (reference_active || s.tts_view["activePrompts"][edit_model].is_string()) {
                    body = body.child(controls::button(s, "tts-default-design", el().h(30.0).px(12.0).self_start().radius(8.0).center()
                        .on_press(|st: &mut State| update_tts(st,serde_json::json!({"action":"default-design","model":"voxcpm2"})))
                        .child(text("Use built-in voice").font(type_::LABEL).color(ink()))));
                }
            }
            if model["api"].is_object() {
                body = body.child(speech_api::editor(s,model));
            } else if editing_reference || (!dual && model["reference"].as_bool() == Some(true)) {
                let needs_transcript = model["transcriptRequired"].as_bool().unwrap_or(edit_model != "moss" && edit_model != "chatterbox-turbo");
                let recording_hint = if edit_model == "chatterbox-turbo" { "Over 5 seconds, up to 30 seconds · 20 MB max" } else { "1–30 seconds · 20 MB max" };
                body = body.child(text(format!("{name} · voice presets")).font(type_::BODY).color(ink()))
                    .child(text(recording_hint).font(type_::LABEL).color(muted()).w_full().max_lines(2))
                    .child(text(AUDIO_FILE_HINT).font(type_::LABEL).color(muted()).w_full().max_lines(5))
                    .child(text(if needs_transcript { "Enter the exact words spoken in the recording." } else { "No transcript is needed for this model." }).font(type_::LABEL).color(dim()))
                    .child(text("Preset name").font(type_::LABEL).color(muted()))
                    .child(el().w_full().h(34.0).px(10.0).radius(8.0).fill(panel()).border(1.0,line()).center_y()
                        .child(text_input(&s.tts_preset_name,type_::BODY).key("tts-preset-name").label("Preset name").color(ink()).w_full().single_line().on_edit(|st: &mut State| &mut st.tts_preset_name)));
                if needs_transcript {
                    body = body.child(text("Words spoken in the recording").font(type_::LABEL).color(muted()))
                        .child(el().w_full().h(34.0).px(10.0).radius(8.0).fill(panel()).border(1.0,line()).center_y()
                        .child(text_input(&s.tts_transcript,type_::BODY).key("tts-transcript").label("Exact words in the recording").color(ink()).w_full().single_line().on_edit(|st: &mut State| &mut st.tts_transcript)));
                }
                let target = edit_model.to_string();
                body = body.child(audio_file_button(s, "tts-add-reference", "Add reference audio", s.tts_save.is_none(),
                    move |st, result| match result {
                        Ok(path) => update_tts(st, serde_json::json!({"action":"import","model":target,"path":path,"name":st.tts_preset_name.text,"text":st.tts_transcript.text})),
                        Err(e) => st.tts_notice = e,
                    }).self_start());
                if let Some(refs) = s.tts_view["references"].as_array() {
                    body = body.child(text("Saved reference voices").font(type_::BODY).color(ink()));
                    if !refs.iter().any(|r| r["model"].as_str().unwrap_or("").is_empty() || r["model"].as_str() == Some(edit_model)) {
                        body = body.child(text("No reference voices saved for this model yet.").font(type_::LABEL).color(dim()));
                    }
                    for reference in refs.iter().filter(|r| r["model"].as_str().unwrap_or("").is_empty() || r["model"].as_str() == Some(edit_model)) {
                        let id = reference["id"].as_str().unwrap_or("").to_string();
                        let active = (!dual || reference_active) && s.tts_view["activeReferences"][edit_model].as_str() == Some(id.as_str());
                        let title = reference["name"].as_str().unwrap_or("Recording").to_string();
                        let transcript = reference["text"].as_str().unwrap_or("").to_string();
                        let target = edit_model.to_string();
                        let mut item = row().w_full().center().gap(8.0).padding(9.0).radius(8.0).fill(panel())
                            .child(col().grow(1.0).min_w(0.0).child(text(title).font(type_::BODY).color(ink()).w_full().max_lines(1).truncate())
                                .child(text(transcript).font(type_::LABEL).color(dim()).w_full().max_lines(1).truncate()));
                        if active { item = item.child(text("Selected").font(type_::LABEL).color(ink())); }
                        else { item = item.child(pressable(el().h(28.0).px(10.0).radius(7.0).center().fill(raised()).border(1.0,line())
                            .on_press(move |st: &mut State| update_tts(st,serde_json::json!({"action":"reference","model":target,"id":id})))
                            .child(text("Select").font(type_::LABEL).color(ink())))); }
                        body = body.child(item);
                    }
                }
            } else if model["prompt"].as_bool() == Some(true) {
                body = body.child(text(format!("{name} · voice descriptions")).font(type_::BODY).color(ink()))
                    .child(text(if dual { "Save a description to use it. Try a warm, calm voice with a gentle pace." } else { "Describe the English voice and save it under a name." }).font(type_::LABEL).color(dim()))
                    .child(text("Preset name").font(type_::LABEL).color(muted()))
                    .child(el().w_full().h(34.0).px(10.0).radius(8.0).fill(panel()).border(1.0,line()).center_y()
                        .child(text_input(&s.tts_preset_name,type_::BODY).key("tts-prompt-name").label("Preset name").color(ink()).w_full().single_line().on_edit(|st: &mut State| &mut st.tts_preset_name)))
                    .child(text("Voice description").font(type_::LABEL).color(muted()))
                    .child(el().w_full().h(34.0).px(10.0).radius(8.0).fill(panel()).border(1.0,line()).center_y()
                        .child(text_input(&s.tts_transcript,type_::BODY).key("tts-prompt-text").label("Voice description").color(ink()).w_full().single_line().on_edit(|st: &mut State| &mut st.tts_transcript)));
                let target = edit_model.to_string();
                body = body.child(controls::button(s,"tts-save-prompt",el().h(30.0).px(12.0).self_start().radius(8.0).center().fill(raised()).border(1.0,line())
                    .on_press(move |st: &mut State| {
                        update_tts(st,serde_json::json!({"action":"prompt-save","model":target,"name":st.tts_preset_name.text,"text":st.tts_transcript.text}));
                    }).child(text("Save voice preset").font(type_::LABEL).color(ink()))));
                if let Some(presets) = s.tts_view["promptPresets"].as_array() {
                    for preset in presets.iter().filter(|p| p["model"].as_str() == Some(edit_model)) {
                        let id = preset["id"].as_str().unwrap_or("").to_string();
                        let active = !reference_active && s.tts_view["activePrompts"][edit_model].as_str() == Some(id.as_str());
                        let title = preset["name"].as_str().unwrap_or("Voice").to_string();
                        let description = preset["text"].as_str().unwrap_or("").to_string();
                        let target = edit_model.to_string();
                        let mut item = row().w_full().center().gap(8.0).padding(9.0).radius(8.0).fill(panel())
                            .child(col().grow(1.0).min_w(0.0).child(text(title).font(type_::BODY).color(ink()).w_full().max_lines(1).truncate())
                                .child(text(description).font(type_::LABEL).color(dim()).w_full().max_lines(2).truncate()));
                        if active { item = item.child(text("Selected").font(type_::LABEL).color(ink())); }
                        else { item = item.child(pressable(el().h(28.0).px(10.0).radius(7.0).center().fill(raised()).border(1.0,line())
                            .on_press(move |st: &mut State| update_tts(st,serde_json::json!({"action":"prompt-select","model":target,"id":id})))
                            .child(text("Select").font(type_::LABEL).color(ink())))); }
                        body = body.child(item);
                    }
                }
            } else if fish_voice::local_voice(edit_model) {
                body = body.child(text(format!("Local {} accepts plain text only.",fish_voice::name(edit_model)))
                    .key(format!("tts-{}-plain",fish_voice::key(edit_model))).font(type_::LABEL).color(dim()).w_full().max_lines(3));
                if s.tts_view["model"] == edit_model && s.tts_view["fishSettings"].is_object() {
                    body = body.child(fish_voice::settings(s, edit_model));
                }
            } else {
                body = body.child(text("This voice uses a fixed speaker. Reference audio and voice description prompts are not supported.").font(type_::LABEL).color(dim()).w_full().max_lines(3).truncate());
            }
        }
    } else { body = body.child(text("Restart the bot to connect the TTS controls.").font(type_::LABEL).color(dim())); }
    if !s.tts_notice.is_empty() { body = body.child(text(s.tts_notice.clone()).font(type_::LABEL).color(muted()).w_full().max_lines(3).truncate()); }
    card(s, "CASCADE VOICE",body)
}
// The polling fallback feeds the same reducer as the SSE stream, so both
// paths produce identical state and overlapping events are deduplicated by seq.
fn refresh_events(st: &mut State) {
    if !brain_ui::retry_ready(st) {
        return;
    }
    let since = st.brain.since();
    match bridge::brain_events(since, 200) {
        Ok(v) => {
            if let Some(rows) = v["events"].as_array() {
                for row in rows {
                    if let Some(ev) = brain::BrainEvent::from_json(row) {
                        if st.brain.push(ev.clone()) {
                            brain_ui::observe(st, &ev);
                        }
                    }
                }
                brain_ui::mark_ok(st);
                st.brain_ui.origin = "events";
            }
            st.snap.error.clear();
        }
        Err(e) => {
            brain_ui::mark_fail(st, e.clone());
            st.snap.error = e;
        }
    }
}

// Drain the background SSE reader on the UI thread; never blocks.
fn drain_brain(st: &mut State) -> bool {
    let Some(stream) = st.brain_stream.as_ref() else { return false };
    let msgs = stream.drain();
    if msgs.is_empty() {
        return false;
    }
    for msg in msgs {
        match msg {
            bridge::BrainMsg::Connected => st.brain_live = true,
            bridge::BrainMsg::Disconnected => { st.brain_live = false; brain_ui::invalidate_scope(st); },
            bridge::BrainMsg::Event(ev) => {
                if matches!(ev.kind.as_str(), "scope_reset" | "ScopeReset") { brain_ui::invalidate_scope(st); }
                if st.brain.push(ev.clone()) {
                    brain_ui::observe(st, &ev);
                }
            }
        }
    }
    true
}

pub(crate) fn string_list(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::Array(items) => items.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        serde_json::Value::Object(map) => map.values().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        serde_json::Value::String(s) => vec![s.clone()],
        _ => Vec::new(),
    }
}

pub(crate) fn value_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

// Flatten one level of an object into "key: value" lines for read-only cards.
pub(crate) fn flatten_pairs(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::Object(map) => map.iter().map(|(k, val)| format!("{k}: {}", value_text(val))).collect(),
        serde_json::Value::Array(items) => items.iter().map(value_text).collect(),
        serde_json::Value::Null => Vec::new(),
        other => vec![value_text(other)],
    }
}

fn pipeline_name(duplex: bool) -> &'static str {
    if duplex { "semi-full-duplex" } else { "cascade" }
}

fn pipeline_label(duplex: bool) -> &'static str {
    if duplex { "Semi-full-duplex" } else { "3-layer cascade" }
}

fn pipeline_hint(duplex: bool) -> &'static str {
    if duplex {
        "One speech-to-speech model listens and speaks"
    } else {
        "Speech recognition → Conversation → Voice"
    }
}

fn temp_text(s: &State) -> String {
    s.gpu_temp.map(|t| format!("{t:.0} °C")).unwrap_or_else(|| "–".to_string())
}

fn vram_text(s: &State) -> String {
    if s.vram_total_gb > 0.0 {
        format!("{:.1} / {:.1} GB", s.vram_used_gb, s.vram_total_gb)
    } else if !s.snap.gpu.is_empty() {
        s.snap.gpu.clone()
    } else {
        "–".to_string()
    }
}

fn model_text(s: &State) -> String {
    if voice_roles::shared(s,"dialog") && let Some(m)=voice_roles::lab(s) {
        return m.label.clone();
    }
    let m = if s.snap.model.is_empty() { s.model } else { s.snap.model.as_str() };
    if m.is_empty() { "none".to_string() } else { m.to_string() }
}

fn parse_recommend(v: &serde_json::Value, pipeline: &str) -> Option<Recommendation> {
    if v.is_null() {
        return None;
    }
    let node = if v.get("models").is_some() { v } else { v.get(pipeline)? };
    let models: Vec<String> = match node.get("models") {
        Some(serde_json::Value::Array(items)) => items.iter().filter_map(|m| {
            m.as_str().map(str::to_string)
                .or_else(|| m.get("id").and_then(|x| x.as_str()).map(str::to_string))
                .or_else(|| m.get("label").and_then(|x| x.as_str()).map(str::to_string))
        }).collect(),
        _ => Vec::new(),
    };
    Some(Recommendation {
        result: node.clone(),
        pipeline: pipeline.to_string(),
        models,
        reason: node.get("reason").or_else(|| node.get("why")).and_then(|x| x.as_str()).unwrap_or("").to_string(),
        vram_mb: node.get("vramMb").or_else(|| node.get("vram")).or_else(|| node.get("estimatedVramMb")).or_else(|| node.get("vramEstimateMb")).and_then(|x| x.as_u64()),
    })
}

fn refresh_recommend(st: &mut State) {
    recommendations::refresh(st);
}

fn set_recommend_anchor(st: &mut State, id: &str) {
    st.preferred_model = id.to_string();
    refresh_recommend(st);
}

fn set_duplex(st: &mut State, value: bool) {
    if st.duplex == value {
        return;
    }
    match bridge::post("/api/power", &serde_json::json!({"duplex": value})) {
        Ok(result) => {
            st.duplex = result["duplex"].as_bool().unwrap_or(value);
            st.snap.error.clear();
            refresh_models(st);
            refresh_recommend(st);
        }
        Err(error) => st.snap.error = error,
    }
}

fn refresh_identity(st: &mut State) {
    let Ok(v) = bridge::get("/api/identity") else { return };
    st.identity_name = v["name"].as_str().unwrap_or("").to_string();
    st.identity_traits = string_list(&v["traits"]);
    st.identity_mood = match &v["mood"] {
        serde_json::Value::String(mood) => mood.clone(),
        other => other["label"].as_str().or_else(|| other["note"].as_str()).unwrap_or("").to_string(),
    };
    if !st.identity_loaded {
        st.name_input = TextEdit::new(&st.identity_name);
        st.identity_loaded = true;
    }
    st.brain.set_self(&st.identity_name);
}

fn save_identity_name(st: &mut State) {
    let name = st.name_input.text.trim().to_string();
    if name.is_empty() {
        st.notices = vec!["The AI name must not be empty.".to_string()];
        return;
    }
    match bridge::post("/api/identity", &serde_json::json!({ "name": name.clone() })) {
        Ok(v) => {
            st.identity_name = v["name"].as_str().unwrap_or(name.as_str()).to_string();
            st.brain.set_self(&st.identity_name);
            st.snap.error.clear();
            st.notices = vec!["Name saved.".to_string()];
        }
        Err(e) => st.notices = vec![e],
    }
}

fn refresh_personality(st: &mut State) {
    // The poll rebuild must never clobber what the user is typing.
    if st.personality.changed() { return; }
    let v = match bridge::get_private("/api/personality") {
        Ok(v) => v,
        Err(e) => {
            if !st.personality.loaded {
                st.personality.error = e;
            }
            return;
        }
    };
    load_personality(&mut st.personality, &v);
}

fn load_personality(form: &mut PersonalityForm, v: &serde_json::Value) {
    form.sync_character(v);
    if let Some(mode) = v["mode"].as_str() {
        form.mode = mode.to_string();
    }
    form.presets = match &v["presets"] {
        serde_json::Value::Array(items) => items.iter().filter_map(|p| match p {
            serde_json::Value::String(s) => Some((s.clone(), s.clone(), None)),
            serde_json::Value::Object(o) => {
                let id = o.get("id").and_then(|x| x.as_str()).or_else(|| o.get("name").and_then(|x| x.as_str()))?.to_string();
                let label = o.get("label").and_then(|x| x.as_str()).unwrap_or(id.as_str()).to_string();
                Some((id, label, o.get("stable").cloned()))
            }
            _ => None,
        }).collect(),
        serde_json::Value::Object(map) => map.iter().map(|(k, val)| (k.clone(), k.clone(), Some(val.clone()))).collect(),
        _ => Vec::new(),
    };
    let stable = &v["stable"];
    form.saved_fields = stable.clone();
    for (key, edit) in form.fields.iter_mut() {
        let value = value_text(&stable[*key]);
        if edit.text != value { *edit = TextEdit::new(&value); }
    }
    let mood = &v["mood"];
    form.mood_label = mood["label"].as_str().or_else(|| mood.as_str()).unwrap_or("").to_string();
    form.mood_note = mood["note"].as_str().unwrap_or("").to_string();
    form.mood_energy = mood["energy"].as_u64().unwrap_or(50).min(100) as u32;
    form.mood_warmth = mood["warmth"].as_u64().unwrap_or(50).min(100) as u32;
    let bond = &v["bond"];
    form.bond = if bond.is_object() {
        format!(
            "familiarity {:.0} · {} sessions · {} min",
            bond["familiarity"].as_f64().unwrap_or(0.0),
            bond["sessions"].as_u64().unwrap_or(0),
            bond["seconds"].as_u64().unwrap_or(0) / 60
        )
    } else {
        value_text(bond)
    };
    form.adaptive = flatten_pairs(&v["adaptive"]);
    for line in flatten_pairs(&v["adaptiveMeta"]) {
        form.adaptive.push(format!("meta · {line}"));
    }
    form.history = v["history"].as_array().map(|items| items.iter().filter_map(|h| {
        let id = h["id"].as_str().map(str::to_string).or_else(|| h["id"].as_u64().map(|n| n.to_string()))?;
        let label = h["summary"].as_str().or_else(|| h["label"].as_str()).or_else(|| h["mood"].as_str()).or_else(|| h["note"].as_str()).unwrap_or("change").to_string();
        let at = h["at"].as_u64().or_else(|| h["updated"].as_u64()).unwrap_or(0);
        Some(HistoryRow { id, label, at })
    }).collect()).unwrap_or_default();
    form.loaded = true;
    form.dirty = false;
    form.error.clear();
}

fn save_personality(st: &mut State) {
    if st.brain_ui.dev || !st.personality.changed() { return; }
    let body = st.personality.patch();
    match bridge::post("/api/personality", &body) {
        Ok(v) => {
            load_personality(&mut st.personality, &v);
            st.personality.notice = "Saved.".to_string();
        }
        Err(e) => {
            st.personality.error = e;
            st.personality.notice.clear();
        }
    }
}

fn revert_personality(st: &mut State, id: &str) {
    if st.personality.changed() {
        st.personality.error = "Save or discard your draft before reverting.".into();
        return;
    }
    match bridge::post("/api/personality/revert", &serde_json::json!({ "id": id, "revision": st.personality.profile.revision })) {
        Ok(v) => {
            load_personality(&mut st.personality, &v);
            st.personality.notice = "Reverted.".to_string();
        }
        Err(e) => st.personality.error = e,
    }
}

fn apply_preset(st: &mut State, index: usize) {
    let Some((_, label, stable)) = st.personality.presets.get(index).cloned() else { return };
    st.personality.preset = label;
    st.personality.dirty = true;
    if let Some(serde_json::Value::Object(map)) = stable {
        for (key, edit) in st.personality.fields.iter_mut() {
            if let Some(value) = map.get(*key) {
                *edit = TextEdit::new(&value_text(value));
            }
        }
    }
}

fn set_personality_mode(st: &mut State, mode: &str) {
    st.personality.mode = mode.to_string();
    st.personality.dirty = true;
}

fn adjust_mood(st: &mut State, field: &str, delta: i64) {
    if st.personality.mood_label.is_empty() { st.personality.mood_label = "Neutral".into(); }
    let value = if field == "energy" { &mut st.personality.mood_energy } else { &mut st.personality.mood_warmth };
    *value = (*value as i64 + delta).clamp(0, 100) as u32;
    st.personality.dirty = true;
}

fn model_state(s: &State) -> (String, bool) {
    if !s.model_last_error.is_empty() {
        ("ERROR".to_string(), false)
    } else if s.model_switching {
        ("SWITCHING…".to_string(), true)
    } else if s.model_loading {
        ("LOADING…".to_string(), true)
    } else if voice_roles::shared(s,"dialog") {
        ("SHARED".to_string(),true)
    } else if s.model_loaded {
        ("IN VRAM".to_string(), true)
    } else {
        ("NOT LOADED".to_string(), false)
    }
}

fn model_state_badge(s: &State) -> El {
    let (label, hot) = model_state(s);
    row().center().gap(8.0)
        .child(dashboard::badge(label,hot))
        .child(text(vram_text(s)).font(type_::LABEL).color(dim()))
}

fn unload_model(st: &mut State) {
    match bridge::post("/api/models/unload", &serde_json::json!({})) {
        Ok(v) => {
            if v["started"].as_bool() == Some(true) {
                st.unload_pending = true;
                st.unload_next_poll = 0.0;
                st.status_notice = "Unloading models…".into();
                st.notices = vec![st.status_notice.clone()];
                return;
            }
            st.notices = notices(&v);
            st.status_notice = v["message"].as_str().map(str::to_string).or_else(|| st.notices.first().cloned()).unwrap_or_else(|| "Older bot: only its speech model was unloaded. Restart the bot for full model control.".into());
            if st.notices.is_empty() { st.notices.push(st.status_notice.clone()); }
            st.snap.error.clear();
            refresh_status(st);
            refresh_models(st);
        }
        Err(e) => {
            st.notices = vec![e.clone()];
            st.status_notice = format!("Could not unload: {e}");
            st.snap.error = e;
        }
    }
}

fn poll_unload(st: &mut State, now: f64) -> bool {
    if !st.unload_pending || now < st.unload_next_poll { return false; }
    st.unload_next_poll = now + 1.0;
    match bridge::get("/api/models/unload/status") {
        Ok(v) => {
            let mut message = v["message"].as_str().filter(|s| !s.is_empty()).unwrap_or("Unloading models…").to_string();
            if let Some(warnings) = v["warnings"].as_array() {
                for warning in warnings.iter().filter_map(|w| w.as_str()).filter(|w| !w.is_empty()) {
                    message.push_str(" · ");
                    message.push_str(warning);
                }
            }
            st.status_notice = message;
            if v["done"].as_bool() == Some(true) {
                st.unload_pending = false;
                st.notices = vec![st.status_notice.clone()];
                refresh_status(st);
                refresh_models(st);
            }
        }
        Err(e) => st.status_notice = format!("Unload status unavailable; retrying: {e}"),
    }
    true
}

fn unload_button(s: &State, key: &'static str, compact: bool) -> El {
    let enabled = !s.model_switching && !s.unload_pending;
    let mut button = row().key(key).h(30.0).px(if compact {7.0} else {10.0}).gap(7.0).radius(8.0).center()
        .role("button").label("Unload").aria_disabled(!enabled).fill(if enabled { raised() } else { panel() })
        .border(1.0, line());
    if enabled {
        button = controls::button(s, key, button.focusable(true).on_press(|st:&mut State| if !st.brain_ui.dev { unload_model(st) }));
    }
    let fg=if enabled { ink() } else { dim() };
    if !compact { button = button.child(icon(&navigation::EJECT,14.0).color(fg)); }
    button.child(text("Unload").font(type_::LABEL).color(fg))
}

fn set_reserve(st: &mut State, delta: i64) {
    let next = (st.vram_reserve as i64 + delta).clamp(0, 65536) as u32;
    match bridge::post("/api/power", &serde_json::json!({ "vramReserveMb": next })) {
        Ok(_) => {
            st.snap.error.clear();
            refresh_power(st);
        }
        Err(e) => st.snap.error = e,
    }
}

fn toggle_auto_downgrade(st: &mut State) {
    let next = !st.auto_downgrade;
    match bridge::post("/api/power", &serde_json::json!({ "autoDowngrade": next })) {
        Ok(_) => {
            st.auto_downgrade = next;
            st.snap.error.clear();
            refresh_power(st);
        }
        Err(e) => st.snap.error = e,
    }
}

fn chip(label: &'static str, value: String, accent: bool) -> El {
    col().gap(2.0)
        .child(text(label).font(type_::LABEL).color(dim()))
        .child(text(value).font(type_::LABEL).color(if accent { ink() } else { muted() }).max_lines(1).truncate())
}

#[derive(Debug, PartialEq)]
enum StackVram {
    Unknown,
    Incomplete,
    Estimate { used_gb: f32, additional_gb: f32, total_gb: f32, reserve_gb: f32 },
}

/// Live GPU usage already contains loaded models and other applications. Only
/// add estimates for selected components that are not loaded, never subtract
/// external allocations or assume that an unknown model costs zero.
fn stack_vram(s: &State) -> StackVram {
    if !s.gpu_reading_valid || !s.models_valid || s.vram_total_gb <= 0.0 || s.model_switching || s.model_loading
        || (s.model_job["running"].as_bool() == Some(true) && matches!(s.model_job["action"].as_str(), Some("load" | "disable"))) {
        return StackVram::Unknown;
    }
    let selected: Vec<&ModelRow> = if s.uses_duplex() {
        let rows: Vec<_> = s.models.iter().filter(|m| !m.component && m.active).collect();
        if rows.len() != 1 { return StackVram::Incomplete; }
        rows
    } else {
        let mut rows = Vec::new();
        for role in [0, 1, 3] {
            if role == 1 && voice_roles::shared(s,"dialog") { continue; }
            let matching: Vec<_> = s.models.iter().filter(|m| m.component && m.active && role_rank(&m.role) == role).collect();
            if matching.len() != 1 { return StackVram::Incomplete; }
            rows.push(matching[0]);
        }
        rows
    };
    let mut additional_mb = 0u64;
    for model in selected {
        if !model.loaded {
            let Some(mb) = model.vram_estimate_mb else { return StackVram::Unknown; };
            additional_mb = additional_mb.saturating_add(mb);
        }
    }
    StackVram::Estimate { used_gb: s.vram_used_gb, additional_gb: additional_mb as f32 / 1024.0,
        total_gb: s.vram_total_gb, reserve_gb: s.vram_reserve as f32 / 1024.0 }
}

fn stack_vram_presentation(s: &State) -> (String, String, rune::Color) {
    let architecture = if s.uses_duplex() { "Speech-to-speech" } else { "Cascade" };
    match stack_vram(s) {
        StackVram::Unknown => ("Stack VRAM: unknown".into(), "GPU telemetry or a model estimate is unavailable; fit cannot be determined.".into(), dim()),
        StackVram::Incomplete => ("Stack VRAM: select models".into(), format!("Select {} to estimate VRAM.", if s.uses_duplex() { "a speech-to-speech model" } else { "speech recognition, conversation and voice models" }), dim()),
        StackVram::Estimate { used_gb, additional_gb, total_gb, reserve_gb } => {
            let projected = used_gb + additional_gb;
            let (label, color) = if projected > total_gb { ("over", oklch(0.73, 0.15, 25.0)) }
                else if projected + reserve_gb > total_gb { ("reserve low", oklch(0.82, 0.12, 80.0)) }
                else if projected / total_gb >= 0.85 { ("tight", oklch(0.82, 0.12, 80.0)) }
                else { ("fits", oklch(0.78, 0.11, 150.0)) };
            let text = format!("Stack ~{projected:.1}/{total_gb:.1} GB · {label}");
            let description = format!("{architecture} estimate: {used_gb:.1} GB currently used plus {additional_gb:.1} GB for selected models not loaded. Reserve: {reserve_gb:.1} GB. This is not a guarantee or installation check.");
            (text, description, if s.tint.monochrome() { ink() } else { color })
        }
    }
}

fn model_vram_label(model: &ModelRow) -> String {
    match model.vram_estimate_mb {
        Some(0) => "VRAM ~0 GB".into(),
        Some(mb) => format!("VRAM ~{:.1} GB", mb as f32 / 1024.0),
        None => "VRAM unknown".into(),
    }
}

// GPU and VRAM stay visible even when the status strip gets narrow.
fn gpu_block(s: &State, compact: bool) -> El {
    let (stack, description, color) = stack_vram_presentation(s);
    let vram = if s.gpu_reading_valid { vram_text(s) } else { "–".into() };
    let gpu_line = if !s.gpu_reading_valid { "GPU unavailable".into() } else if compact { format!("GPU {:.0}% · VRAM {vram}", s.gpu_load) }
        else { format!("GPU {:.0}% · {} · VRAM {vram}", s.gpu_load, temp_text(s).replace(' ', "")) };
    col().gap(1.0)
        .child(text(gpu_line).font(type_::LABEL).color(muted()))
        .child(text(stack.clone()).key("stack-vram").label(stack).description(description).font(type_::LABEL).color(color))
}

static ICON_KIKU: Icon = Icon { name: "kiku-mark", view: 96.0, body: include_str!("../../assets/kiku-mark-body.svg") };

fn status_strip(s: &State, width: f32) -> El {
    let compact = width < 860.0;
    let narrow = width < 700.0;
    let model = model_text(s);
    let call = if s.local.selected {
        if s.local.ready { "Local · Live" } else if s.local.active { "Local · Starting" } else { "Local · Off" }
    } else if s.joined { "Discord · Live" } else { "Discord" };
    let mut strip = row().w_full().h(58.0).px(if narrow { 10.0 } else { 22.0 }).center().gap(if narrow { 4.0 } else { 14.0 })
        .fill(panel())
        .border_gradient(1.0, rim(), rim_low())
        .child(panel_surface(s, 0.0, "status-surface"))
        .child({
            let version = text(updates::current()).key("studio-version")
                .font(rune::TextStyle::new(11.0, 550.0)).color(muted());
            let logo = icon(&ICON_KIKU, if width < 540.0 { 24.0 } else { 32.0 }).color(s.tint.accent());
            if width < 540.0 {
                col().center().gap(2.0).child(logo).child(version)
            } else {
                let mut name = row().center_y().gap(6.0)
                    .child(text("Kiku").font(rune::TextStyle::new(19.0,680.0)).color(ink()));
                if !compact {
                    name = name.child(text("Studio").font(rune::TextStyle::new(19.0,420.0)).color(muted()));
                }
                row().center().gap(8.0).child(logo).child(col().gap(1.0).child(name).child(version))
            }
        })
        .child(navigation::history_buttons(s))
        .child(el().grow(1.0).min_w(0.0))
        .child(gpu_block(s, compact).min_w(0.0));
    if width >= 1200.0 {
        strip = strip.child(chip("MODEL", model, false).max_w(240.0));
    }
    let color=if s.joined {s.tint.accent()} else {ink()};
    let mut mode=row().h(30.).px(if narrow {6.} else {10.}).gap(6.).radius(8.).center()
        .role("button").label(format!("Call mode · {call}")).focusable(true)
        .on_press(|st:&mut State| Destination::Page(Tab::Call).visit(st))
        .child(icon(if s.local.selected {&ICON_MIC} else {&navigation::SERVERS},15.).color(color));
    let short=if s.local.selected {if s.local.ready {"Live"} else {"Local"}} else {"Discord"};
    mode=mode.child(text(if width>=580. || (width>=480. && !s.joined) {call} else {short}).font(type_::LABEL).color(color));
    strip=strip.child(controls::button(s,"status-call-mode",mode));
    if s.joined {
        let mut leave = row().h(30.0).px(if narrow { 7.0 } else { 10.0 }).gap(7.0).radius(8.0).center()
            .role("button").label("Leave call").focusable(true)
            .on_press(|st:&mut State| if !st.brain_ui.dev {leave_call(st)});
        if !narrow { leave=leave.child(icon(&navigation::HANG_UP,15.0).color(ink())); }
        strip = strip.child(controls::button(s, "status-leave", leave
            .child(text(if narrow {"Leave"}else{"Leave call"}).font(type_::LABEL).color(ink()))));
    }
    strip = strip.child(unload_button(s, "status-unload",narrow));
    if width >= 1050.0 {
        strip = strip.child(controls::button(s, "status-refresh", row().h(30.0).px(11.0).gap(7.0).radius(8.0).center()
            .label("Refresh status").role("button").focusable(true)
            .on_press(|st:&mut State| if !st.brain_ui.dev {refresh_status(st)})
            .child(icon(&controls::REFRESH, 14.0).color(ink()))
            .child(text("Refresh").font(type_::LABEL).color(ink()))));
    }
    strip
}

fn status_notice(s: &State) -> El {
    if s.status_notice.is_empty() { return el().size(0.0, 0.0); }
    row().w_full().px(12.0).py(7.0).center().gap(8.0).fill(panel())
        .child(col().grow(1.0).min_w(0.0).max_h(90.0).scroll(rune::ScrollSpec::default())
            .child(text(s.status_notice.clone()).font(type_::LABEL).color(ink()).w_full()))
        .child(controls::button(s, "status-dismiss", el().h(24.0).px(8.0).radius(6.0).center().fill(raised()).border(1.0,line())
            .on_press(|st: &mut State| st.status_notice.clear())
            .child(text("Dismiss").font(type_::LABEL).color(ink()))))
}

// Monochrome stroke icons (SVG bodies rendered by Rune's icon()).
static ICON_OVERVIEW: Icon = Icon { name: "overview", view: 16.0, body: r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2" stroke="currentColor" fill="none"/><path d="M2.5 6.5h11M6.5 6.5v7" stroke="currentColor"/>"# };
static ICON_MIC: Icon = Icon { name: "recognition-mic", view: 16.0, body: r#"<rect x="6" y="2" width="4" height="8" rx="2" stroke="currentColor" fill="none"/><path d="M4 8a4 4 0 0 0 8 0M8 12v2" stroke="currentColor" fill="none"/>"# };
static ICON_TEST_CENTER: Icon = Icon { name: "test-center", view: 16.0, body: r#"<path d="M3 8h2l1.5-4 3 8 1.5-4h2" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"# };
static ICON_MODELS: Icon = Icon { name: "models", view: 16.0, body: r#"<path d="M8 2 14 5.5 8 9 2 5.5 8 2ZM2 8.5 8 12l6-3.5" stroke="currentColor" fill="none"/>"# };
static ICON_BRAIN: Icon = Icon { name: "brain", view: 16.0, body: r#"<circle cx="8" cy="8" r="2" stroke="currentColor" fill="none"/><circle cx="3" cy="4" r="1.3" stroke="currentColor" fill="none"/><circle cx="13" cy="5" r="1.3" stroke="currentColor" fill="none"/><circle cx="12" cy="12" r="1.3" stroke="currentColor" fill="none"/><path d="M4.2 4.9 6.4 6.9M11.8 5.9 9.6 7.2M9.4 9.4l1.8 1.8" stroke="currentColor"/>"# };
static ICON_PERSONALITY: Icon = Icon { name: "personality", view: 16.0, body: r#"<circle cx="8" cy="5" r="2.6" stroke="currentColor" fill="none"/><path d="M3.4 13.2c.6-2.6 2.3-3.7 4.6-3.7s4 1.1 4.6 3.7" stroke="currentColor" fill="none"/>"# };
static ICON_SETTINGS: Icon = Icon { name: "settings", view: 16.0, body: r#"<path d="M3 5h3M9 5h4M3 11h6M12 11h1" stroke="currentColor"/><circle cx="7.5" cy="5" r="1.5" stroke="currentColor" fill="none"/><circle cx="10.5" cy="11" r="1.5" stroke="currentColor" fill="none"/>"# };
static ICON_LOGS: Icon = Icon { name: "logs", view: 16.0, body: r#"<rect x="3" y="2" width="10" height="12" rx="1.5" stroke="currentColor" fill="none"/><path d="M5.5 5.5h5M5.5 8h5M5.5 10.5h3" stroke="currentColor"/>"# };

fn tab_icon(tab: Tab) -> &'static Icon {
    match tab {
        Tab::Overview => &ICON_OVERVIEW,
        Tab::Call => &navigation::PHONE,
        Tab::Moderation => &moderation::SHIELD,
        Tab::Chat => &integrations::CHAT,
        Tab::Actions => &integrations::ACTIONS,
        Tab::Gaming => &integrations::GAMING,
        Tab::Events => &integrations::EVENTS,
        Tab::Soundboard => &integrations::SOUNDBOARD,
        Tab::Relationships => &integrations::RELATIONSHIPS,
        Tab::Autonomy => &integrations::AUTONOMY,
        Tab::Models => &ICON_MODELS,
        Tab::TestCenter => &ICON_TEST_CENTER,
        Tab::Voices => &ICON_VOICE,
        Tab::Brain => &ICON_BRAIN,
        Tab::Personality => &ICON_PERSONALITY,
        Tab::Waifu => &waifu::MARK,
        Tab::Settings => &ICON_SETTINGS,
        Tab::Logs => &ICON_LOGS,
    }
}

fn sidebar_width(compact: bool, rail: bool) -> f32 {
    if rail { 66.0 } else if compact { 188.0 } else { 226.0 }
}

fn sidebar(s: &State, compact: bool, rail: bool, height: f32, idle: bool) -> El {
    // Keep Settings and Logs reachable even when the middle groups must scroll.
    let short = height < 1080.0;
    let minimal = height < 700.0;
    let row_height = if minimal { 44.0 } else { 50.0 };
    let group = || col().w_full().gap(4.0);
    let mut items = group();
    let mut app = group();
    for (index, &(caption, tabs)) in navigation::GROUPS.iter().enumerate() {
        let mut section = group();
        if rail || minimal {
            if index > 0 {
                section = section.child(el().w_full().h(1.0).my(if minimal { 1.0 } else { 5.0 }).fill(line()));
            }
        } else {
            section = section.child(text(caption).font(rune::TextStyle::new(11.5, 650.0)).color(dim())
                .px(12.0).pt(if short { 4.0 } else { 15.0 }).pb(if short { 1.0 } else { 5.0 }));
        }
        for tab in tabs { section = section.child(nav_item(*tab, s, rail, row_height, idle)); }
        if tabs.contains(&Tab::Settings) { app = section; } else { items = items.child(section); }
    }
    let name = if s.identity_name.is_empty() { "Kiku" } else { &s.identity_name };
    let mut identity = row().w_full().center().gap(10.0)
        .child(el().size(34.0, 34.0).radius(17.0).center().fill(raised()).border(1.0, rim())
            .child(text(name.chars().next().unwrap_or('K').to_uppercase().to_string()).font(type_::TITLE).color(s.tint.accent())));
    let mut status = row().w_full().center().gap(9.0)
        .child(icon(&navigation::SERVERS, 18.0).color(if s.tab == Tab::TestCenter && s.test_center_view == TestCenterView::LoadedModels { s.tint.accent() } else { muted() }));
    if !rail {
        identity = identity.px(8.0).justify_start()
            .child(col().grow(1.0).min_w(0.0).gap(2.0)
                .child(text(name.to_string()).font(type_::TITLE).color(ink()).w_full().max_lines(1).truncate())
                .child(text("Companion").font(type_::LABEL).color(dim())));
        let count = s.resident_models["models"].as_array().map(|m| match m.len() {
            1 => "1 worker".to_string(),
            n => format!("{n} workers"),
        }).unwrap_or_else(|| "Test Center".into());
        status = status.px(if compact { 9.0 } else { 12.0 }).justify_start().child(col().grow(1.0).min_w(0.0).gap(3.0)
            .child(text("Loaded models").font(type_::LABEL).color(ink()).w_full().max_lines(1).truncate())
            .child(text(count).font(type_::LABEL).color(dim())));
        if !compact { status = status.child(icon(&navigation::ARROW, 13.0).color(muted())); }
    }
    col().w(sidebar_width(compact, rail))
        .h_full().min_h(0.0).py(if short { 9.0 } else { 16.0 }).px(if rail { 9.0 } else { 12.0 }).gap(if short { 4.0 } else { 10.0 })
        .fill(panel()).border(1.0, line())
        .child(surface(s, Surface::Navigation, idle, "navigation-texture"))
        .child(if height < 770.0 { el().size(0.0, 0.0) } else { identity })
        .child(col().key("sidebar-scroll").w_full().grow(1.0).min_h(0.0).scroll(rune::ScrollSpec::default()).scroll_edge_fade(10.0).child(items.py(6.0)))
        .child(app)
        .child(pressable(el().key("resident-nav").role("button").label("Loaded models").focusable(true).press_on_return().focus_ring(1.0,1.0,s.tint.accent())
            .on_hover_change(move |st:&mut State,inside,_| if rail { navigation::hint(st,"resident-nav",inside) })
            .w_full().h(if rail || minimal { 38.0 } else if short { 48.0 } else { 60.0 }).radius(10.0).center().fill(card_bottom().alpha(0.45)).border(1.0, line())
            .on_press(|st: &mut State| Destination::Tests(TestCenterView::LoadedModels).visit(st))
            .child(status)))
}

fn card_frame(s: &State, title: &str) -> El {
    col().w_full().radius(14.0)
        .fill(panel())
        .gradient(card_top(), card_bottom())
        .radial_gradient([0.0, 0.0], [520.0, 300.0], [
            (0.0, oklcha(0.98, 0.0, 0.0, 0.055)),
            (1.0, oklcha(0.0, 0.0, 0.0, 0.0)),
        ])
        .border_gradient(1.0, rim(), rim_low())
        .shadow(8.0, 24.0, oklcha(0.0, 0.0, 0.0, 0.45))
        .padding(18.0).gap(12.0)
        .child(panel_surface(s, 14.0, &format!("card-surface-{title}")))
}

fn card(s: &State, title: impl Into<String>, body: El) -> El {
    let title = title.into();
    card_frame(s,&title)
        .child(text(title).font(rune::TextStyle::new(11.0, 640.0)).color(muted()))
        .child(body)
}

/// A titled block inside a card, without a second card frame.
fn card_inner(title: &str) -> El {
    let mut block = col().w_full().gap(8.0);
    if !title.is_empty() {
        block = block.child(text(title).font(type_::LABEL).color(dim()));
    }
    block
}

fn metric(name: &'static str, value: String) -> El {
    row().w_full()
        .child(text(name).font(type_::BODY).color(muted()))
        .child(el().grow(1.0).min_w(8.0))
        // A long value (participants, channel) shrinks and ellipsizes instead
        // of pushing the row past the window.
        .child(text(value).font(type_::LABEL).color(ink()).min_w(0.0).max_lines(1).truncate())
}

fn switch(s: &State, key: &str, on: bool, label: &str, press: impl Fn(&mut State) + 'static) -> El {
    let knob = el().key(format!("{key}-knob")).size(18.0, 18.0).radius(9.0)
        .gradient(if on { raised() } else { ink() }, if on { base() } else { dim() })
        .shadow(1.0, 3.0, base().alpha(0.54))
        .absolute(2.0, 2.0).offset(if on { 16.0 } else { 0.0 }, 0.0)
        .offset_motion(motion::SNAPPY);
    el().key(key).role("switch").label(label).checked(on).focusable(true)
        .size(38.0, 22.0).radius(11.0)
        .fill(if on { s.tint.accent() } else { raised() })
        .border(1.0, line())
        .motion(motion::SNAPPY)
        .on_press(press)
        .cursor(rune::Cursor::Pointer)
        .hover_border(s.tint.accent().alpha(0.66))
        .press_scale(0.94)
        .shader(controls::finish(s, key, if on { controls::Finish::Accent } else { controls::Finish::Graphite }, 11.0, false))
        .child(knob)
}

// A segmented meter: 14 GPU-painted cells, filled ones lit from the top.
fn meter(s: &State, ratio: f32) -> El {
    let filled = (ratio.clamp(0.0, 1.0) * 14.0).round() as usize;
    let mut bar = row().w_full().h(10.0).gap(4.0);
    for k in 0..14 {
        let on = k < filled;
        bar = bar.child(el().grow(1.0).h(10.0).radius(3.0)
            .fill(if on { s.tint.accent() } else { raised() }));
    }
    bar.key("vram-meter").shader(controls::finish(s, "vram-meter", controls::Finish::Accent, 3.0, false))
}

/// One rule for every call button, so the Overview card and the Call page
/// always agree: leave while in a call, join the configured user, else open
/// Settings to configure one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CallAction {
    Local,
    Leave,
    JoinUser,
    OpenSettings,
}

fn call_action(s: &State) -> CallAction {
    if s.joined {
        CallAction::Leave
    } else if s.local.selected {
        CallAction::Local
    } else if valid_discord_id(s.target_user.text.trim()) {
        CallAction::JoinUser
    } else {
        CallAction::OpenSettings
    }
}

fn run_call_action(st: &mut State) {
    match call_action(st) {
        CallAction::Leave => leave_call(st),
        CallAction::Local => local_call::start(st),
        CallAction::JoinUser => join_user(st),
        CallAction::OpenSettings => open_connection(st),
    }
}

/// Reuse the same stage names and glyphs on the dashboard, library and worker list.
fn model_role_display(role:&str) -> (&str,&'static Icon) {
    match role_rank(role) {
        0 => (Field::Recognition.label(),Field::Recognition.glyph("")),
        1 => (Field::Conversation.label(),Field::Conversation.glyph("")),
        2 => ("Brain builder",&ICON_BRAIN),
        3 => (Field::Voice.label(),Field::Voice.glyph("")),
        4 => ("Embeddings",&ICON_EMBED),
        _ if role=="speech-to-speech" => ("Speech to speech",&ICON_DUPLEX),
        _ => (if role.is_empty() {"Component"}else {role},&ICON_MODELS),
    }
}

fn role_rank(role: &str) -> usize {
    let role = role.to_ascii_lowercase();
    match role.as_str() {
        "asr" | "stt" | "speech-to-text" => 0,
        "dialog" | "dialogue" | "llm" | "dialog-llm" | "text" => 1,
        "brain" | "memory" | "brain-llm" => 2,
        "tts" | "voice" | "speech" => 3,
        "embedding" => 4,
        _ => 5,
    }
}

/// Cascade components of the merged roster, in pipeline order.
fn cascade_components(s: &State) -> Vec<&ModelRow> {
    let mut rows: Vec<&ModelRow> = s
        .models
        .iter()
        .filter(|m| m.component && (m.pipelines.is_empty() || m.pipelines.iter().any(|p| p == "cascade")))
        .collect();
    rows.sort_by(|a, b| role_rank(&a.role).cmp(&role_rank(&b.role)).then_with(|| a.label.cmp(&b.label)));
    rows
}

/// Real state of a model: never a guessed one.
fn model_status(m: &ModelRow) -> (&'static str, bool) {
    if m.installed && m.runtime_ready == Some(false) {
        ("RUNTIME MISSING", false)
    } else if m.loaded {
        ("LOADED", true)
    } else if m.active && m.installed {
        ("SELECTED", false)
    } else if m.installed {
        ("INSTALLED", false)
    } else {
        ("MISSING", false)
    }
}

fn status_chip(m: &ModelRow) -> El {
    let (label, hot) = model_status(m);
    dashboard::badge(label,hot)
}

fn micro_tok() -> rune::TextStyle {
    rune::TextStyle::new(10.0, 500.0)
}

// A common action area keeps selection and benchmarking in consistent places.
// A download icon is offered only for entries with an actual installer.
static ICON_DOWNLOAD: Icon = Icon { name: "model-download", view: 16.0, body: r#"<path d="M8 2.5v7m-3-3 3 3 3-3M3 11v2h10v-2" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"# };
static ICON_VOICE: Icon = Icon { name: "model-voice", view: 16.0, body: r#"<path d="M2 7h2l3-3v8l-3-3H2zM10 5c1.6 1.6 1.6 4.4 0 6M12 3.5c2.5 2.5 2.5 6.5 0 9" stroke="currentColor" stroke-linecap="round" fill="none"/>"# };
static ICON_EMBED: Icon = Icon { name: "model-embed", view: 16.0, body: r#"<path d="M4 4 12 4 8 12zM4 4 8 8 12 4M8 8v4" stroke="currentColor" stroke-linejoin="round" fill="none"/>"# };
static ICON_DUPLEX: Icon = Icon { name: "model-duplex", view: 16.0, body: r#"<path d="M3 5h9M9 2l3 3-3 3M13 11H4m3-3-3 3 3 3" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"# };

fn can_download(m: &ModelRow) -> bool {
    !m.installed && !m.external && matches!(m.support.as_str(), "supported" | "experimental" | "download-only")
        && (!m.id.starts_with("tts-") || m.id.starts_with("tts-qwen-") || m.id.starts_with("tts-piper-")
            || m.id.starts_with("tts-kokoro-") || matches!(m.id.as_str(), "tts-chatterbox-turbo" | "tts-voxcpm2") || fish_voice::local_model(&m.id))
        && !m.id.starts_with("embedding-")
}

fn model_action_button(s: &State, key: &str, label: &str, enabled: bool, action: impl Fn(&mut State) + 'static) -> El {
    let primary=matches!(key,"test-run"|"tts-api-use"|"conversation-use");
    let fg=if primary && enabled {base()} else if enabled {ink()} else {dim()};
    let glyph=match label {
        "Unload"=>Some(&navigation::EJECT),
        "Speed test"|"Test latency"|"Test full voice flow"|"Testing…"=>Some(&ICON_TEST_CENTER),
        "Voice presets"=>Some(&ICON_VOICE),
        _=>None,
    };
    let mut button = row().key(key).h(if primary {34.0}else{28.0}).gap(6.0).px(10.0).radius(7.0).center().border(1.0,line())
        .fill(if enabled {raised()}else{panel()}).role("button")
        .label(label.to_string()).aria_disabled(!enabled);
    if let Some(glyph)=glyph { button=button.child(icon(glyph,15.0).color(fg)); }
    button=button.child(text(label.to_string()).font(type_::LABEL).color(fg));
    if label=="Voice presets" {button=button.child(icon(&navigation::ARROW,13.0).color(fg));}
    if !enabled { return button; }
    button = button.focusable(true).press_on_return().on_press(action);
    if primary { accent_button(s,button,false,key) }
    else { controls::compact(s,key,false,button) }
}

fn download_fraction(job: &serde_json::Value) -> Option<f32> {
    if job["phase"].as_str() == Some("done") { return Some(1.0); }
    job["percent"].as_f64().filter(|n| n.is_finite()).map(|n| (n as f32).clamp(0.0, 1.0))
}

fn download_bytes(bytes: f64) -> String {
    if bytes >= 1024.0 * 1024.0 * 1024.0 { format!("{:.2} GB", bytes / (1024.0 * 1024.0 * 1024.0)) }
    else { format!("{:.1} MB", bytes.max(0.0) / (1024.0 * 1024.0)) }
}

fn download_phase(job: &serde_json::Value) -> &'static str {
    match job["phase"].as_str().unwrap_or("") {
        "done" => "Downloaded",
        "error" => "Download failed",
        "verify" | "installed" => "Checking files",
        "runtime" => "Preparing runtime",
        "download" if job["file"].as_str().is_some() => "Downloading",
        _ => "Preparing download",
    }
}

fn download_progress_bar(job: &serde_json::Value, animations: bool, key: String) -> El {
    let progress = download_fraction(job);
    let mut bar = row().key(key.clone()).role("progressbar")
        .label(format!("{}: {}", job["label"].as_str().unwrap_or("Model"), download_phase(job)))
        .range_value(progress.map(|p| p as f64 * 100.0).unwrap_or(f64::NAN), 0.0, 100.0)
        .w_full().h(4.0).radius(2.0).fill(oklch(0.24, 0.0, 0.0)).clip_rounded(2.0);
    if let Some(value) = progress {
        let value=value.clamp(0.0,1.0);
        if value > 0.0 {
            let mut fill=el().key(format!("{key}-fill")).grow(value).h(4.0).radius(2.0).fill(ink());
            if animations { fill=fill.motion(motion::SMOOTH); }
            bar=bar.child(fill);
        }
        if value < 1.0 { bar=bar.child(el().grow(1.0-value).h(4.0)); }
    } else {
        let mut glint=el().w(44.0).h(4.0).radius(2.0).fill(oklch(0.72, 0.0, 0.0));
        if animations { glint=glint.looping(LoopSpec::slide(1.8,[0.0,0.0],[90.0,0.0])); }
        bar=bar.child(glint);
    }
    bar
}

fn download_detail(job: &serde_json::Value) -> String {
    if job["phase"].as_str() == Some("error") { return job["error"].as_str().unwrap_or("Download failed. Try again.").to_string(); }
    if job["phase"].as_str() == Some("done") { return "Ready to use".into(); }
    let mut parts=Vec::new();
    if let Some(received)=job["received"].as_f64().filter(|n|n.is_finite() && *n>=0.0) {
        let mut size=download_bytes(received);
        if let Some(total)=job["total"].as_f64().filter(|n|n.is_finite() && *n>0.0) { size.push_str(&format!(" / {}",download_bytes(total))); }
        parts.push(size);
    }
    if let Some(speed)=job["bytesPerSecond"].as_f64().filter(|n|n.is_finite() && *n>0.0) { parts.push(format!("{}/s",download_bytes(speed))); }
    if let (Some(index),Some(total))=(job["fileIndex"].as_u64(),job["fileCount"].as_u64()) { if total>1 { parts.push(format!("File {index}/{total}")); } }
    parts.join(" · ")
}

fn same_download_family(job: &serde_json::Value, model: &ModelRow) -> bool {
    if !show_download_rail(job) { return false; }
    let id=job["id"].as_str().unwrap_or("");
    if id==model.id { return true; }
    matches!((model_family(id),model_family(&model.id)),(Some(a),Some(b)) if a.0==b.0)
}

fn download_card_status(s: &State, model: &ModelRow) -> El {
    if !same_download_family(&s.model_job,model) { return el().size(0.0,0.0); }
    let job=&s.model_job;
    let phase=if s.model_job_unreachable { "Connection lost" } else { download_phase(job) };
    let title=job["label"].as_str().unwrap_or("Model");
    let percent=if job["phase"].as_str()==Some("error") { String::new() } else { download_fraction(job).map(|p|format!("{:.0}%",p*100.0)).unwrap_or_else(|| "…".into()) };
    let detail=if s.model_job_unreachable { "Last known progress · reconnecting".into() } else { download_detail(job) };
    let mut panel=col().key(format!("download-card-{}",model.id)).w_full().padding(8.0).gap(6.0).radius(7.0)
        .fill(oklch(0.16,0.0,0.0)).border(1.0,rim())
        .child(row().w_full().center().gap(6.0)
            .child(text(format!("{phase} · {title}")).font(type_::LABEL).color(ink()).grow(1.0).min_w(0.0).max_lines(1).truncate())
            .child(text(percent).font(type_::LABEL).color(muted())));
    if job["phase"].as_str()!=Some("error") { panel=panel.child(download_progress_bar(job,s.animations,format!("download-card-bar-{}",model.id))); }
    if !detail.is_empty() { panel=panel.child(text(detail).font(micro_tok()).color(muted()).w_full().max_lines(2).truncate()); }
    panel
}

fn show_download_rail(job: &serde_json::Value) -> bool {
    if job["action"].as_str()!=Some("download") { return false; }
    if job["running"].as_bool()==Some(true) || job["phase"].as_str()==Some("error") { return true; }
    if job["phase"].as_str()!=Some("done") { return false; }
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_millis() as u64).unwrap_or(0);
    job["finished"].as_u64().is_some_and(|at|now.saturating_sub(at)<8000)
}

fn download_rail(s: &State) -> El {
    let job=&s.model_job;
    if !show_download_rail(job) { return el().size(0.0,0.0); }
    let phase=if s.model_job_unreachable { "Connection lost" } else { download_phase(job) };
    let label=job["label"].as_str().unwrap_or("Model");
    let percent=if job["phase"].as_str()==Some("error") { String::new() } else { download_fraction(job).map(|p|format!("{:.0}%",p*100.0)).unwrap_or_else(|| "…".into()) };
    let detail=if s.model_job_unreachable { "Last known progress · reconnecting".into() } else { download_detail(job) };
    let mut heading=row().w_full().center().gap(8.0)
        .child(text(format!("{phase} · {label}")).key("download-rail-title").font(type_::LABEL).color(ink()).grow(1.0).min_w(0.0).max_lines(1).truncate())
        .child(text(detail).key("download-rail-detail").font(micro_tok()).color(muted()).grow(1.0).min_w(0.0).max_lines(1).truncate())
        .child(text(percent).key("download-rail-percent").font(type_::LABEL).color(ink()));
    if job["running"].as_bool()!=Some(true) {
        heading=heading.child(pressable(el().size(20.0,20.0).radius(5.0).center().label("Dismiss download status")
            .on_press(|st: &mut State| { st.model_job_dismissed=st.model_job["finished"].as_u64().unwrap_or(0);st.model_job=serde_json::Value::Null; })
            .child(text("×").font(type_::LABEL).color(muted()))));
    }
    let mut rail=col().key("download-rail").w_full().px(14.0).py(7.0).gap(5.0).fill(panel()).border(1.0,line())
        .transition(Transition::opacity()).child(heading);
    if job["phase"].as_str()!=Some("error") { rail=rail.child(download_progress_bar(job,s.animations,"download-rail-bar".into())); }
    rail
}

fn text_runtime_hint(backend: &str) -> &'static str {
    match backend {
        "vulkan" => r"Run .\setup\install-llama-vulkan.ps1",
        "cuda" => r"Install the CUDA build of llama.cpp in vendor\llama.cpp or switch to CPU.",
        _ => r"Install the CPU runtime in PowerShell with .\setup\install-nerve-dialog.ps1",
    }
}

/// Stable model identity and separate download, use, and benchmark actions.
fn model_tile(s: &State, m: &ModelRow, title: &str, variants: El, cascade: bool, pipeline: &str) -> El {
    let supported = matches!(m.support.as_str(), "supported" | "experimental");
    let unsupported = !cascade && !m.pipelines.is_empty() && !m.pipelines.iter().any(|p| p == pipeline);
    let is_tts = m.id.starts_with("tts-");
    let is_asr = m.id.starts_with("asr-");
    let is_embedding = m.id.starts_with("embedding-");
    let is_text = m.id.starts_with("dialog-") || m.id.starts_with("brain-");
    let actionable = !cascade || is_tts || is_asr || is_embedding || is_text;
    let busy_job = s.model_job["running"].as_bool() == Some(true);
    let ready = m.installed && m.runtime_ready != Some(false) && supported && !unsupported;
    let paused = s.joined && s.resident_models["requirements"].as_array().is_some_and(|rows| rows.iter().any(|r|
        r["id"].as_str()==Some(m.id.as_str()) && r["state"]=="paused"));
    let use_label = if paused { "Load" } else if m.loaded || (m.active && (is_tts || is_asr || is_embedding)) { "Selected" } else if m.active { "Load" } else { "Use" };
    let call_matches = !s.joined || if s.resident_models["pipeline"].as_str().unwrap_or(pipeline_name(s.uses_duplex()))=="cascade" {
        cascade
    } else { !cascade || is_asr || is_embedding || m.id.starts_with("brain-") };
    let routed = matches!(m.role.as_str(), "dialog" | "brain") && voice_roles::shared(s, &m.role);
    let api_routed = m.role=="dialog" && !s.conversation.status["active"].is_null();
    let conversation_brain = m.role=="brain" && s.model_routing["brain"]==true;
    let managed = conversation_brain || (m.role=="dialog" && s.conversation.status["locked"]==true)
        || (m.role=="brain" && s.model_routing["externalBrain"]==true);
    let use_enabled = !managed && !routed && !api_routed && ready && actionable && use_label != "Selected" && !busy_job && call_matches
        && !s.unload_pending && !s.model_switching && s.resident_models["unloadJob"]["running"]!=true;
    let can_benchmark = ready && actionable && !busy_job && !s.joined && !m.id.starts_with("tts-api-") && if is_asr { true } else if is_tts || is_embedding { m.active } else { m.loaded };
    let mut heading = row().w_full().items_start().gap(6.0);
    if m.active { heading = heading.child(model_selection::marker(s, "model", &m.id, &m.label)); }
    heading = heading.child(text(title.to_string()).font(type_::BODY).color(ink()).grow(1.0).min_w(0.0).max_lines(2).truncate());
    if can_download(m) {
        let id = m.id.clone();
        let enabled = !busy_job;
        let mut action = el().key(format!("model-download-{}", m.id)).size(26.0,26.0).radius(6.0).center()
            .label(format!("Download {}", m.label)).description("Download this model")
            .aria_disabled(!enabled)
            .child(icon(&ICON_DOWNLOAD, 16.0).color(if enabled { muted() } else { dim() }));
        if enabled { action = controls::compact(s, &format!("model-download-{}", m.id), false, action.on_press(move |st: &mut State| run_model_job(st, "download", &id))); }
        heading = heading.child(action);
    }
    let (state, hot) = model_status(m);
    let detail = m.detail.split(" · ").take(2).collect::<Vec<_>>().join(" · ");
    let status_line = row().w_full().center().gap(6.0)
        .child(dashboard::badge(state,hot))
        .child(el().grow(1.0))
        .child(text(detail).font(micro_tok()).color(dim()).min_w(0.0).max_lines(1).truncate());
    let id = m.id.clone();
    let voice_id = m.id.trim_start_matches("tts-").to_string();
    let use_action = move |st: &mut State| {
        if is_tts { update_tts(st,serde_json::json!({"action":"model","id":voice_id})); }
        else if cascade { run_model_job(st,"load",&id); }
        else { switch_model(st,&id); }
    };
    let id = m.id.clone();
    let mut actions = row().w_full().center().gap(6.0).flex_wrap();
    let mut action_count = 0;
    if m.installed && m.support != "download-only" && use_label != "Selected" {
        actions = actions.child(model_action_button(s, &format!("model-use-{}", m.id), use_label,use_enabled,use_action));
        action_count += 1;
    }
    if can_benchmark {
        actions = actions.child(model_action_button(s, &format!("model-speed-{}", m.id), "Speed test", true,move |st: &mut State| run_model_job(st,"benchmark",&id)));
        action_count += 1;
    }
    if is_tts {
        let voice_id = m.id.trim_start_matches("tts-").to_string();
        let supports_presets = s.tts_view["models"].as_array().is_some_and(|models| models.iter().any(|v| v["id"].as_str() == Some(&voice_id) && (v["reference"].as_bool() == Some(true) || v["prompt"].as_bool() == Some(true))));
        if let Some(button) = kiku_lab::link(s,&voice_id,true) { actions = actions.child(button); action_count += 1; }
        if m.id.starts_with("tts-api-") {
            actions = actions.child(model_action_button(s,&format!("model-api-{}",m.id),"API settings",true,
                move |st: &mut State| {
                    speech_api::edit(st,&voice_id);
                    Destination::Voices(false).visit(st);
                }));
            action_count += 1;
        } else if supports_presets {
            actions = actions.child(model_action_button(s, &format!("model-voice-presets-{}", m.id), "Voice presets",true,move |st: &mut State| {
                st.tts_reference_editor = None; st.tts_edit_model = voice_id.clone(); st.tts_choose = false; st.tts_notice.clear();
                st.tts_preset_name = TextEdit::new(""); st.tts_transcript = TextEdit::new("");
                Destination::Voices(false).visit(st);
            }));
            action_count += 1;
        }
    }
    if is_embedding && m.active {
        let id=m.id.clone();
        actions=actions.child(model_action_button(s, &format!("model-disable-{}",m.id), "Disable",!busy_job&&!s.joined,move |st| run_model_job(st,"disable",&id)));
        action_count += 1;
    }
    let mut card = col().key(format!("{}-{}", if cascade {"cascade"} else {"model"}, m.id)).w_full().padding(11.0).gap(8.0).radius(9.0)
        .fill(panel()).border(1.0, if m.active || m.loaded { rim() } else { line() })
        .child(panel_surface(s, 9.0, &format!("model-surface-{pipeline}-{}", m.id)))
        .child(heading).child(variants).child(status_line);
    if let (Some(bytes), Some(source), Some(full)) = (
        m.resources["downloadBytes"].as_u64(), m.resources["source"].as_str(),
        m.resources["fullGpuMiB"].as_u64(),
    ) {
        let file = format!("{:.2} GB · {source}", bytes as f64 / 1e9);
        let memory = format!("Full GPU ~{:.1} GiB", full as f64 / 1024.0);
        card = card.child(text(file).font(type_::LABEL).color(ink()));
        if let Some(experts) = m.resources["experts"].as_str() {
            card = card.child(text(format!("MoE · {experts} experts active")).font(micro_tok()).color(muted()));
        }
        card = card.child(text(memory).font(micro_tok()).color(muted()));
        if m.resources["autoCpu"] == true {
            card = card.child(text("Auto uses CPU · High RAM use").font(micro_tok()).color(ink()).w_full().max_lines(2));
        }
    } else if m.support != "download-only" && !fish_voice::local_model(&m.id) {
        card = card.child(text(model_vram_label(m)).font(micro_tok()).color(muted()));
    }
    if api_routed {
        card = card.child(text("API active · Choose Use local replies in Conversation").font(type_::LABEL).color(muted()).w_full().max_lines(4));
    }
    if conversation_brain {
        card = card.child(text("Choose Local builder in Models → Brain builder to use this model.").font(type_::LABEL).color(muted()).w_full().max_lines(4));
    } else if managed {
        card = card.child(text("An external endpoint manages this task. Change the endpoint settings to use a local model.").font(type_::LABEL).color(muted()).w_full().max_lines(4));
    }
    if routed {
        card = card.child(text("Shared by the Lab voice · Change voice to use a dedicated model").font(type_::LABEL).color(muted()).w_full().max_lines(4));
    }
    let ranked = m.role == "dialog" && s.rating_sort.is_some();
    if m.role == "dialog" { card = card.child(conversation_rating::card(s, m)); }
    if same_download_family(&s.model_job,m) && (!ranked || s.model_job["id"] == m.id.as_str()) {
        card=card.child(download_card_status(s,m));
    }
    if m.id.starts_with("tts-api-") {
        card = card.child(text("Online speech · Charges may apply").font(micro_tok()).color(muted()).w_full());
    } else if fish_voice::local_model(&m.id) {
        card = card.child(fish_voice::notice("model",m.id.trim_start_matches("tts-"),&m.resources,m.installed,m.runtime_ready,m.external));
    } else if m.runtime_ready == Some(false) {
        let hint = if m.id == "asr-parakeet-redux" { "Runtime missing · run setup/install-redux.ps1" }
            else if model_tasks::parakeet(&m.id) { "Run setup/install-parakeet.ps1" }
            else if m.id == "asr-nemotron35-stream" { "Run setup/install-nemotron.ps1" }
            else if m.id == "tts-voxcpm2" { "Run setup/install-voxcpm2.ps1" }
            else if is_text { text_runtime_hint(&s.dialog_backend) }
            else if m.id == "tts-chatterbox-turbo" { "Runtime missing · see VOICE-MODELS.md" }
            else if m.id.starts_with("tts-kokoro-") { "Runtime missing · install sherpa-onnx" }
            else { "Runtime missing" };
        card = card.child(text(hint).font(micro_tok()).color(muted()).w_full().max_lines(if is_text { 4 } else { 2 }).truncate());
    } else if unsupported {
        card = card.child(text("Switch architecture to use").font(micro_tok()).color(dim()));
    } else if m.support == "download-only" || m.id == "moshiko" {
        let details = m.support_reason.lines().fold(col().gap(2.0).w_full(), |details, line| {
            details.child(text(line.to_string()).font(micro_tok()).color(muted()).w_full().truncate())
        });
        card = card.child(details);
    } else if m.support == "blocked" && !m.support_reason.is_empty() {
        card = card.child(text(m.support_reason.clone()).font(micro_tok()).color(dim()).w_full().max_lines(2).truncate());
    } else if !m.installed && !can_download(m) {
        card = card.child(text("Files or runtime missing").font(micro_tok()).color(dim()));
    }
    if is_asr && !m.languages.is_empty() {
        let language = match m.languages.as_str() {
            "en" => "English", "de" => "German", "de,en"|"en,de" => "English and German", other => other,
        };
        card = card.child(text(language.to_owned()).font(type_::LABEL).color(muted()).w_full());
    }
    if model_tasks::parakeet(&m.id) && m.support != "blocked" && !m.support_reason.is_empty() {
        card = card.child(text(m.support_reason.clone()).font(type_::LABEL).color(muted()).w_full().wrap_anywhere());
    }
    if m.active && !m.configuration_issue.is_empty() {
        card = card.child(text(m.configuration_issue.clone()).font(type_::LABEL).color(muted()).w_full().max_lines(3).truncate());
    }
    if actionable && action_count > 0 { card = card.child(actions); }
    if let Some(rtf) = m.benchmark["rtf"].as_f64() {
        card=card.child(text(format!("RTF {rtf:.2}")).font(micro_tok()).color(dim()));
    } else if let Some(rate) = m.benchmark["tokensPerSecond"].as_f64() {
        card=card.child(text(format!("{rate:.1} tokens/s")).font(micro_tok()).color(dim()));
    }
    model_selection::outline(s, card, m.active, 9.)
}

/// Keep local paths legible on Windows and Unix without exposing long folders.
fn model_filename(path: &str) -> Option<String> {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).find(|part| !part.is_empty()).map(str::to_string)
}

/// Family membership is explicitly mapped from catalog IDs: only real
/// combinations can be selected, and each chip owns one exact model ID.
fn model_family(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    if id.starts_with("dialog-moe-") {
        let (key, edition) = id.rsplit_once('-')?;
        let (family, title) = match key {
            "dialog-moe-granite-tiny" => ("dialog-moe-granite-tiny", "Granite 4.0 H Tiny"),
            "dialog-moe-lfm-8b" => ("dialog-moe-lfm-8b", "LFM2.5 8B A1B"),
            "dialog-moe-lfm-24b" => ("dialog-moe-lfm-24b", "LFM2.5 24B A2B"),
            "dialog-moe-gemma-26b" => ("dialog-moe-gemma-26b", "Gemma 4 26B A4B IT"),
            "dialog-moe-qwen-30b" => ("dialog-moe-qwen-30b", "Qwen3 30B A3B"),
            _ => return None,
        };
        let label = match edition {
            "original" => "Original",
            "unsloth" => "Unsloth",
            "abliterated" => "Abliterated",
            _ => return None,
        };
        return Some((family, title, label));
    }
    match id {
        "dialog-minicpm5-2b-original" => Some(("dialog-minicpm5-2b", "MiniCPM5 2B", "Original")),
        "dialog-minicpm5-2b-abliterated" => Some(("dialog-minicpm5-2b", "MiniCPM5 2B", "Abliterated")),
        "dialog-minicpm5-2b-heretic" => Some(("dialog-minicpm5-2b", "MiniCPM5 2B", "Heretic")),
        "dialog-ministral3-3b-original" => Some(("dialog-ministral3-3b", "Ministral 3 3B Instruct", "Original")),
        "dialog-ministral3-3b-unsloth" => Some(("dialog-ministral3-3b", "Ministral 3 3B Instruct", "Unsloth")),
        "dialog-ministral3-3b-abliterated" => Some(("dialog-ministral3-3b", "Ministral 3 3B Instruct", "Abliterated")),
        "dialog-ministral3-3b" => Some(("dialog-ministral3-3b", "Ministral 3 3B Instruct", "Original Q8")),
        "dialog-granite42-3b-original" => Some(("dialog-granite42-3b", "Granite 4.2 3B", "Original")),
        "dialog-granite42-3b-abliterated" => Some(("dialog-granite42-3b", "Granite 4.2 3B", "Abliterated")),
        "dialog-lfm3-1.7b-original" => Some(("dialog-lfm3-1.7b", "LFM3 1.7B", "Original")),
        "dialog-lfm3-1.7b-abliterated" => Some(("dialog-lfm3-1.7b", "LFM3 1.7B", "Abliterated")),
        "dialog-lfm3-1.7b-uncensored" => Some(("dialog-lfm3-1.7b", "LFM3 1.7B", "Uncensored")),
        "dialog-qwen35-4b-q6" => Some(("dialog-qwen35-4b", "Qwen3.5 4B", "Standard · Q6_K")),
        "dialog-qwen35-4b-abliterated-q6" => Some(("dialog-qwen35-4b", "Qwen3.5 4B", "Abliterated · Q6_K")),
        "dialog-qwen35-4b-q8" => Some(("dialog-qwen35-4b", "Qwen3.5 4B", "Standard · Q8_0")),
        "dialog-qwen35-heretic" => Some(("dialog-qwen35-4b", "Qwen3.5 4B", "Heretic · Q8_0")),
        "dialog-gemma3-4b" => Some(("dialog-gemma3-4b", "Gemma 3 4B IT", "Standard · Q8_0")),
        "dialog-gemma3-4b-heretic-q8" => Some(("dialog-gemma3-4b", "Gemma 3 4B IT", "Heretic · Q8_0")),
        "dialog-gemma3-4b-heretic-q4" => Some(("dialog-gemma3-4b", "Gemma 3 4B IT", "Heretic · Q4_K_M")),
        "dialog-qwen3-4b-instruct" => Some(("dialog-qwen3-4b", "Qwen3 4B Instruct 2507", "Standard · Q6_K")),
        "dialog-qwen3-4b-heretic-q6" => Some(("dialog-qwen3-4b", "Qwen3 4B Instruct 2507", "Heretic · Q6_K")),
        "dialog-qwen3-4b-heretic-q4" => Some(("dialog-qwen3-4b", "Qwen3 4B Instruct 2507", "Heretic · Q4_K_M")),
        "dialog-qwen35-9b-q4" => Some(("dialog-qwen35-9b", "Qwen3.5 9B", "Standard · Q4_K_M")),
        "dialog-qwen35-9b-heretic-q4" => Some(("dialog-qwen35-9b", "Qwen3.5 9B", "Heretic · Q4_K_M")),
        "tts-kokoro-heart" => Some(("tts-kokoro", "Kokoro 82M", "Heart")),
        "tts-kokoro-bella" => Some(("tts-kokoro", "Kokoro 82M", "Bella")),
        "tts-kokoro-nova" => Some(("tts-kokoro", "Kokoro 82M", "Nova")),
        "brain-qwen35-2b-q6" => Some(("brain-qwen35-2b", "Qwen3.5 2B", "Standard · Q6_K")),
        "brain-qwen35-2b-q8" => Some(("brain-qwen35-2b", "Qwen3.5 2B", "gguf · Q8_0")),
        "brain-qwen35-2b-q8-unsloth" => Some(("brain-qwen35-2b", "Qwen3.5 2B", "Unsloth · Q8_0")),
        "haru-q6" => Some(("haru-4b", "Haru 4B", "Q6_K")),
        _ => None,
    }
}

fn compact_dialog_family(key: &str) -> bool {
    matches!(key, "dialog-lfm3-1.7b" | "dialog-minicpm5-2b" | "dialog-ministral3-3b" | "dialog-granite42-3b")
}

/// Resolve a stale selection to an actual member without inventing a model.
fn chosen_model<'a>(s: &State, family: &str, members: &[(&'a ModelRow, String)]) -> &'a ModelRow {
    let chosen = s.model_choices.get(family).and_then(|id| members.iter().find(|(m, _)| &m.id == id));
    chosen.or_else(|| members.iter().find(|(m, _)| m.active))
        .or_else(|| members.iter().find(|(m, _)| m.installed))
        .unwrap_or(&members[0]).0
}

/// A family tile always displays the state and actions of its selected ID.
fn family_tile(s: &State, key: &str, title: &str, members: &[(&ModelRow, String)], cascade: bool, pipeline: &str) -> El {
    let selected = chosen_model(s, key, members);
    let mut chips = row().w_full().gap(4.0).flex_wrap();
    if members.len() > 1 {
        for (model, label) in members {
            let chip = if model.id == "dialog-ministral3-3b-original" { "Original Q4" } else { label.as_str() };
            chips = chips.child(model_selection::variant(s, key, model, chip, model.id == selected.id));
        }
    }
    model_tile(s, selected, title, chips, cascade, pipeline)
}

/// Calculate columns from the usable model-card width, including the sidebar,
/// page padding, card padding and a small scrollbar allowance. Explicit rows
/// avoid Rune flex items shrinking into unreadably narrow tiles before wrapping.
fn model_grid_columns(window_width: f32, compact: bool) -> usize {
    let sidebar = sidebar_width(compact, window_width < 670.0);
    let available = (window_width - sidebar - 52.0 - 36.0 - 12.0).max(0.0);
    (((available + 8.0) / 248.0).floor() as usize).clamp(1, 3)
}

fn model_grid<'a>(s: &State, models: impl IntoIterator<Item = &'a ModelRow>, cascade: bool, pipeline: &str, columns: usize) -> El {
    let mut groups: Vec<(String, String, Vec<(&ModelRow, String)>)> = Vec::new();
    for model in models {
        let (key, title, option) = match model_family(&model.id) {
            Some((key,title,option)) => (key.to_string(),title.to_string(),option.to_string()),
            None => (model.id.clone(),model.label.clone(),model.label.clone()),
        };
        if let Some((_, _, members)) = groups.iter_mut().find(|(existing, _, _)| existing == &key) {
            members.push((model,option));
        } else {
            groups.push((key,title,vec![(model,option)]));
        }
    }
    for (key, _, members) in &mut groups {
        if key.starts_with("dialog-moe-") || compact_dialog_family(key) {
            members.sort_by_key(|(_, label)| match label.as_str() {
                "Original" => 0, "Original Q8" => 1, "Unsloth" => 2, "Abliterated" => 3, _ => 4,
            });
        }
    }
    let columns = columns.clamp(1, 3);
    // Each column owns its own vertical flow. A taller family never stretches
    // its neighbours or pushes unrelated cards down to the same height.
    let mut grid = row().w_full().items_start().gap(8.0);
    for column in 0..columns {
        let mut stack = col().grow(1.0).min_w(0.0).gap(8.0);
        for (index, (key, title, members)) in groups.iter().enumerate() {
            if index % columns == column { stack = stack.child(family_tile(s, key, title, members, cascade, pipeline)); }
        }
        grid = grid.child(stack);
    }
    grid
}

fn model_group_description(title: &str) -> &'static str {
    match title {
        "Speech recognition" => "Turns spoken audio into text for the conversation.",
        "Conversation" => "Understands the transcript and generates a character's reply.",
        "Brain builder" => "Extracts and organizes memories and relationships from conversations.",
        "Voice" => "Turns the character's reply into spoken audio.",
        "Embeddings" => "Finds related memories by meaning, even when the words differ.",
        "Speech to speech" => "Processes spoken input and produces spoken output in one voice model.",
        "External audio models" => "Optional downloads for a separate runtime. See the model guide for setup.",
        _ => "Additional components available to the voice system.",
    }
}

fn model_group(s: &State, title: &str, kind: &str, symbol: &'static Icon, models: &[&ModelRow], cascade: bool, pipeline: &str, columns: usize) -> El {
    let compact = |m: &ModelRow| model_family(&m.id).is_some_and(|(key, _, _)| compact_dialog_family(key));
    let has_compact = title == "Conversation" && models.iter().any(|m| compact(m));
    let has_moe = title == "Conversation" && models.iter().any(|m| m.id.starts_with("dialog-moe-"));
    let filter = match s.dialog_filter {
        DialogFilter::Compact if has_compact => DialogFilter::Compact,
        DialogFilter::Moe if has_moe => DialogFilter::Moe,
        _ => DialogFilter::All,
    };
    let mut families: Vec<String> = Vec::new();
    // Keep active and installed choices visible, even as the catalog grows.
    let mut sorted = models.to_vec();
    match filter {
        DialogFilter::Compact => sorted.retain(|m| compact(m)),
        DialogFilter::Moe => sorted.retain(|m| m.id.starts_with("dialog-moe-")),
        DialogFilter::All => {}
    }
    let installed = sorted.iter().filter(|m| m.installed && !m.id.starts_with("tts-api-")).count();
    sorted.sort_by_key(|m| {
        let bytes = if filter != DialogFilter::All { m.resources["downloadBytes"].as_u64() } else { None };
        (!m.active, !m.installed, bytes)
    });
    for model in &sorted {
        let key = model_family(&model.id).map(|(key, _, _)| key.to_string()).unwrap_or_else(|| model.id.clone());
        if !families.contains(&key) { families.push(key); }
    }
    let limit = *s.model_group_limits.get(title).unwrap_or(&6);
    let shown: Vec<_> = sorted.iter().copied().filter(|m| {
        let key = model_family(&m.id).map(|(key, _, _)| key).unwrap_or(&m.id);
        families.iter().take(limit).any(|family| family == key)
    }).collect();
    let info_open = s.model_group_info.as_deref() == Some(title);
    let info_key = title.to_string();
    let outside_key = info_key.clone();
    let trigger_key = format!("model-info-{title}");
    let mut info_button = el().key(trigger_key).size(20.0,20.0).radius(10.0).center().border(1.0,line())
        .label(format!("About {title}")).description(model_group_description(title)).expanded(info_open)
        .on_press(move |st: &mut State| {
            st.model_group_info = if st.model_group_info.as_deref() == Some(&info_key) { None } else { Some(info_key.clone()) };
        })
        .child(text("i").font(micro_tok()).color(muted()));
    if info_open {
        info_button = info_button.on_any_press(move |st: &mut State, _, p: PointerEvent, _| {
            if (p.x < 0.0 || p.y < 0.0 || p.x > p.w || p.y > p.h) && st.model_group_info.as_deref() == Some(&outside_key) {
                st.model_group_info = None;
            }
        });
    }
    let more_key = title.to_string();
    let mut group = col().w_full().gap(9.0)
        .child(row().w_full().center().gap(8.0)
            .child(el().size(26.0,26.0).radius(7.0).center().fill(raised()).child(icon(symbol,14.0).color(muted())))
            .child(text(title.to_string()).font(type_::BODY).color(ink()))
            .child(text(format!("({kind})")).font(type_::LABEL).color(dim()))
            .child(pressable(info_button))
            .child(el().grow(1.0))
            .child(text(format!("{installed} installed")).font(micro_tok()).color(dim())));
    if title == "Conversation" {
        let mut filters = row().w_full().gap(6.0).flex_wrap();
        for (key, label, option, visible) in [
            ("dialog-all", "All models", DialogFilter::All, true),
            ("dialog-compact", "1–3B", DialogFilter::Compact, has_compact),
            ("dialog-moe", "Mixture of Experts", DialogFilter::Moe, has_moe),
        ] {
            if !visible { continue; }
            let active = filter == option;
            filters = filters.child(controls::tab(s, key, active, el().h(28.0).px(10.0).radius(7.0).center()
                .label(label).on_press(move |st: &mut State| st.dialog_filter = option)
                .child(text(label).font(type_::LABEL).color(if active { base() } else { ink() }))));
        }
        group = group.child(filters.child(el().grow(1.0)).child(conversation_rating::toggle(s)));
        if let Some(metric) = s.rating_sort {
            return group.child(conversation_rating::ranking(s, sorted, metric, pipeline, columns));
        }
    }
    group = group.child(model_grid(s, shown.iter().copied(), cascade, pipeline, columns));
    if families.len() > limit {
        group = group.child(controls::button(s, &format!("model-more-{title}"), el().h(30.0).px(12.0).self_start().radius(7.0).center().fill(raised())
            .on_press(move |st: &mut State| { let n = st.model_group_limits.entry(more_key.clone()).or_insert(6); *n += 6; })
            .child(text(format!("Show more models ({})", families.len() - limit)).font(type_::LABEL).color(ink()))));
    }
    group
}

/// Group the cascade library by responsibility instead of mixing every model
/// into one long stack. The backing roster remains the source of all statuses.
fn component_library(s: &State, columns: usize) -> El {
    // Voice downloads and presets live together under Voices. Routing rows are not downloads.
    let mut components: Vec<_> = s.models.iter().filter(|m| m.component && role_rank(&m.role)!=3 && !m.id.starts_with("lab-shared-") && m.id != "conversation-api").collect();
    components.sort_by(|a, b| role_rank(&a.role).cmp(&role_rank(&b.role)).then_with(|| a.label.cmp(&b.label)));
    let groups = [
        (0, Field::Recognition.label(), "STT", Field::Recognition.glyph("")),
        (1, Field::Conversation.label(), "Text model", Field::Conversation.glyph("")),
        (2, "Brain builder", "Text model", &ICON_BRAIN),
        (4, "Embeddings", "Embedding model", &ICON_EMBED),
        (5, "Other components", "Other", &ICON_MODELS),
    ];
    let mut list = col().w_full().gap(16.0);
    let mut count = 0;
    for (rank, title, kind, symbol) in groups {
        if s.model_task.is_some_and(|task| !task.includes(rank)) { continue; }
        let rows: Vec<_> = components.iter().copied().filter(|m| role_rank(&m.role) == rank).collect();
        if !rows.is_empty() {
            count += rows.len();
            list = list.child(model_group(s, title, kind, symbol, &rows, true, pipeline_name(s.uses_duplex()), columns));
        }
    }
    if count == 0 {
        list = list.child(text("No components reported. Start the bot, then refresh.").font(type_::BODY).color(muted()));
    }
    list
}

fn models_list(s: &State, columns: usize) -> El {
    if s.model_task.is_some() { return el().size(0.,0.); }
    let pipeline = pipeline_name(s.uses_duplex());
    let rows: Vec<_> = s.models.iter().filter(|m| !m.component && m.support != "download-only").collect();
    let external: Vec<_> = s.models.iter().filter(|m| m.support == "download-only").collect();
    let mut list = col().w_full().gap(8.0);
    if rows.is_empty() {
        if s.uses_duplex() {
            list = list.child(text("No speech-to-speech models reported. Check your installation and refresh.").font(type_::BODY).color(muted()).w_full().max_lines(3));
        }
    } else {
        list = list.child(model_group(s, "Speech to speech", "S2S", &ICON_DUPLEX, &rows, false, pipeline, columns));
    }
    if !external.is_empty() {
        list = list.child(model_group(s, "External audio models", "External runtime", &ICON_MODELS, &external, false, pipeline, columns));
    }
    if !s.snap.error.is_empty() {
        list = list.child(text(s.snap.error.clone()).font(type_::LABEL).color(muted()));
    }
    list
}

fn models_card(s: &State, columns: usize) -> El {
    let mut body=col().w_full().gap(12.0)
        .child(row().w_full().center().gap(10.0).flex_wrap()
            .child(model_state_badge(s))
            .child(el().grow(1.0))
            .child(navigation::link(s,"library-loaded-models",Destination::Tests(TestCenterView::LoadedModels)))
            .child(unload_button(s, "models-unload",false)));
    if !s.model_action_notice.is_empty() {
        body=body.child(text(s.model_action_notice.clone()).font(type_::LABEL).color(ink()).w_full().max_lines(3).truncate());
    }
    if !s.model_last_error.is_empty() {
        body=body.child(text(s.model_last_error.clone()).font(type_::LABEL).color(muted()).w_full().max_lines(2).truncate());
    }
    if let Some(phase) = s.model_job["phase"].as_str().filter(|_|s.model_job["action"].as_str()!=Some("download")) {
        let label = s.model_job["label"].as_str().unwrap_or("Model");
        let detail = if phase == "error" { s.model_job["error"].as_str().unwrap_or("Operation failed.").to_string() }
            else if phase == "done" { format!("{label} · complete") }
            else if let Some(percent) = s.model_job["percent"].as_f64() { format!("{label} · {phase} {:.0}%", percent * 100.0) }
            else { format!("{label} · {phase}…") };
        body=body.child(text(detail).font(type_::LABEL).color(muted()).w_full().max_lines(2).truncate());
    }
    body=body.child(text(if voice_roles::shared(s,"dialog") { "Speech recognition → Lab voice · Shared conversation".to_owned() } else { format!("{} · {}",pipeline_label(s.uses_duplex()),pipeline_hint(s.uses_duplex())) }).font(type_::LABEL).color(dim()).w_full().max_lines(3))
        .child(if s.uses_duplex() {
            card_inner("").child(models_list(s, columns)).child(component_library(s, columns))
        } else {
            card_inner("").child(component_library(s, columns)).child(models_list(s, columns))
        });
    card(s,if s.model_task.is_some() { "LOCAL MODELS" } else { "MODEL LIBRARY" },body).key("model-library-card")
}

fn refresh_resident(st: &mut State) {
    match bridge::get_private("/api/models/resident") {
        Ok(value) => st.resident_models = value,
        Err(_) => st.resident_models = serde_json::Value::Null,
    }
}

fn unload_resident(st: &mut State, id: &str) {
    if st.brain_ui.dev { return; }
    st.resident_notice.clear();
    match bridge::post("/api/models/resident/unload", &serde_json::json!({"id": id})) {
        Ok(_) => refresh_resident(st),
        Err(error) => st.resident_notice = error,
    }
}

fn resume_call_models(st: &mut State) {
    if st.brain_ui.dev { return; }
    st.resident_notice.clear();
    match bridge::post("/api/models/resident/resume", &serde_json::json!({})) {
        Ok(_) => refresh_resident(st),
        Err(error) => st.resident_notice = error,
    }
}

fn resident_requirement(state: &str) -> &'static str {
    match state {
        "missing_selection" => "Choose a model",
        "missing_files" => "Download required",
        "missing_runtime" => "Runtime missing",
        "unsupported" => "Runtime not supported",
        "needs_voice" => "Voice preset required",
        "paused" => "Paused after unload",
        "loaded" => "Loaded",
        "on_demand" => "Starts when needed",
        "not_loaded" => "Not loaded",
        _ => "Status unknown",
    }
}

fn resident_memory(model: &serde_json::Value) -> String {
    let source = model["memorySource"].as_str().unwrap_or("unknown");
    match (source, model["memoryMb"].as_f64(), model["estimateMb"].as_f64()) {
        ("measured", Some(mb), _) => format!("{:.2} GB VRAM · measured", mb / 1024.0),
        ("cpu", _, _) => "CPU · 0 GB VRAM".into(),
        (_, _, Some(mb)) => format!("~{:.1} GB VRAM · estimate", mb / 1024.0),
        _ => "VRAM unknown".into(),
    }
}

fn resident_card(s: &State) -> El {
    let value = &s.resident_models;
    let library=navigation::link(s,"workers-library",Destination::Page(Tab::Models));
    if value.is_null() {
        return card(s, "LOADED MODELS", col().w_full().gap(4.0)
            .child(text("Live model status is unavailable.").font(type_::LABEL).color(muted()))
            .child(text("Check the bot connection or restart it after updating.").font(type_::LABEL).color(dim()))
            .child(library.self_start())).key("loaded-models-card").transition(Transition::none());
    }
    let running = value["unloadJob"]["running"].as_bool() == Some(true);
    let busy = running || s.unload_pending || s.model_switching || s.model_job["running"]==true;
    let phase = value["state"].as_str().unwrap_or("");
    let summary = match phase {
        "blocked" => "Setup incomplete · responses may be unavailable",
        "paused" => "Paused after unload",
        "warming" => "Models are starting",
        "ready" | "configured" => "Configured · models may start on demand",
        "standby" => "Selected models are not all loaded",
        _ => "Status unavailable",
    };
    let mut body = col().w_full().gap(8.0)
        .child(row().w_full().center_y().gap(12.0).flex_wrap()
            .child(text(summary).font(type_::BODY).color(ink()).grow(1.0).min_w(160.0).max_lines(3))
            .child(library))
        .child(text("GPU memory is measured per process when available. Other values are estimates.").font(type_::LABEL).color(muted()).w_full().max_lines(3));
    if s.joined {
        let roles = value["pausedRoles"].as_array().is_some_and(|items| !items.is_empty());
        let hint = if roles { "Call connected. Resume the selected models here or choose replacements in Models." }
            else if phase=="paused" { "Call connected. Load a speech model in Models to resume." }
            else { "The call stays connected. Unloading a voice stage stops the current reply." };
        body = body.child(text(hint).font(type_::LABEL).color(muted()).w_full().max_lines(4));
        if roles {
            body = body.child(model_action_button(s,"resume-call-models","Resume models",
                !busy && value["canResume"]==true,resume_call_models).self_start());
        }
    }
    if let Some(requirements) = value["requirements"].as_array() {
        for required in requirements {
            let role = required["role"].as_str().unwrap_or("");
            let label = required["label"].as_str().unwrap_or("No model selected");
            let status = resident_requirement(required["state"].as_str().unwrap_or(""));
            let (title,glyph)=model_role_display(role);
            body = body.child(row().w_full().center().gap(8.0).flex_wrap()
                .child(icon(glyph,16.0).color(muted()))
                .child(text(title.to_string()).font(type_::LABEL).color(dim()))
                .child(text(label.to_string()).font(type_::LABEL).color(muted()).grow(1.0).min_w(0.0).max_lines(1).truncate())
                .child(text(status).font(type_::LABEL).color(ink())));
        }
    }
    let models = value["models"].as_array();
    if models.is_none_or(|rows| rows.is_empty()) {
        body = body.child(text("No active model workers detected.").font(type_::LABEL).color(dim()));
    }
    if let Some(models) = models {
        for model in models {
            let label = model["label"].as_str().unwrap_or("Model").to_string();
            let id = model["id"].as_str().unwrap_or("").to_string();
            let memory = resident_memory(model);
            let reason = model["reason"].as_str().unwrap_or("").to_string();
            let enabled = model["unloadable"].as_bool() == Some(true) && !busy;
            let mut item = row().w_full().center().gap(12.0).padding(10.0).radius(8.0).fill(panel())
                .child(icon(model_role_display(model["role"].as_str().unwrap_or("")).1,18.0).color(s.tint.accent()))
                .child(col().grow(1.0).min_w(0.0).gap(3.0)
                    .child(text(label).font(type_::BODY).color(ink()).w_full().max_lines(1).truncate())
                    .child(text(memory).font(type_::LABEL).color(muted()))
                    .child(if reason.is_empty() { el().size(0.0,0.0) } else { text(reason).font(type_::LABEL).color(dim()).w_full().max_lines(2).truncate() }));
            if !id.is_empty() { item = item.child(model_action_button(s, &format!("unload-resident-{id}"), "Unload",enabled,move |st: &mut State| unload_resident(st, &id))); }
            body = body.child(item);
        }
    }
    if running {
        let message = if value["unloadJob"]["phase"]=="resuming" { "Resuming models…" } else { "Unloading model…" };
        body = body.child(text(message).font(type_::LABEL).color(muted()));
    }
    if value["unloadJob"]["phase"].as_str() == Some("error") {
        body = body.child(text(value["unloadJob"]["error"].as_str().unwrap_or("Unload failed.").to_string()).font(type_::LABEL).color(ink()).w_full().max_lines(3).truncate());
    }
    if !s.resident_notice.is_empty() { body = body.child(text(s.resident_notice.clone()).font(type_::LABEL).color(ink()).w_full().max_lines(3).truncate()); }
    card(s, "LOADED MODELS", body).key("loaded-models-card").transition(Transition::none())
}

fn refresh_test_studio(st: &mut State) {
    if let Ok(v) = bridge::get_private("/api/live-timing") { st.live_timing = v["timing"].clone(); }
    if let Ok(status) = bridge::get_private("/api/test-studio") {
        let completed = st.test_status["running"].as_bool() == Some(true) && status["phase"].as_str() == Some("done");
        let dialog = status["models"]["dialogId"].as_str().unwrap_or("").to_string();
        st.test_status = status;
        if completed && !dialog.is_empty() { refresh_models(st); set_recommend_anchor(st, &dialog); }
    }
}

fn test_role_key(role: usize) -> &'static str {
    match role { 0 => "asr", 1 => "dialog", _ => "tts" }
}

fn test_eligible(m: &ModelRow, role: usize) -> bool {
    m.component && role_rank(&m.role) == role && m.installed && m.runtime_ready != Some(false)
        && matches!(m.support.as_str(), "supported" | "experimental")
}

fn test_selected(s: &State, role: usize) -> Option<&ModelRow> {
    let key = test_role_key(role);
    let candidates: Vec<_> = s.models.iter().filter(|m| test_eligible(m, role)).collect();
    // Missing local Fish workers must never reroute a test to an API.
    if role == 1 && s.models.iter().any(|m|m.id=="conversation-api" && m.active) {
        return candidates.into_iter().find(|m|m.id=="conversation-api");
    }
    if role == 3 && let Some(local) = fish_voice::selected_test(s) {
        return candidates.into_iter().find(|m| m.id == local);
    }
    s.test_choices.get(key).and_then(|id| candidates.iter().find(|m| &m.id == id).copied())
        .or_else(|| candidates.iter().find(|m| m.active || m.loaded).copied())
        .or_else(|| candidates.iter().find(|m| !fish_voice::local_model(&m.id)).copied())
}

fn test_stat(label: &'static str, value: String) -> El {
    col().w(148.0).padding(10.0).gap(4.0).radius(8.0).fill(panel())
        .child(text(label).font(type_::LABEL).color(dim()))
        .child(text(value).font(type_::BODY).color(ink()))
}

fn test_studio_card(s: &State) -> El {
    let running = s.test_status["running"].as_bool() == Some(true);
    let mut body = col().w_full().gap(10.0)
        .child(text("Test up to 120 seconds of speech. Timing includes speech recognition startup and excludes Discord, recording, voice detection and streaming overlap.").font(type_::LABEL).color(muted()).w_full().max_lines(5))
        .child(text("The chosen conversation model and voice become active.").font(type_::LABEL).color(muted()).w_full().max_lines(3));
    body = body.child(row().w_full().gap(12.0).flex_wrap()
        .child(dropdown::select(s, Field::Recognition))
        .child(dropdown::select(s, Field::Conversation))
        .child(dropdown::select(s, Field::Voice)));
    let audio_status = model_filename(&s.test_audio_path).unwrap_or_else(|| {
        if s.test_status["defaultWavExists"] == true { "Using configured test audio" } else { "No recording selected" }.into()
    });
    let choose = audio_file_button(s, "test-wav", "Choose test audio", !running, |st, result| match result {
        Ok(path) => { st.test_audio_path = path; st.test_notice.clear(); },
        Err(e) => st.test_notice = e,
    });
    body = body.child(text(AUDIO_FILE_HINT).font(type_::LABEL).color(muted()).w_full().max_lines(5))
        .child(row().w_full().center_y().gap(12.0).flex_wrap().child(choose)
            .child(text(audio_status).font(type_::LABEL).color(dim()).min_w(0.0).max_lines(1).truncate()));
    let ids = (test_selected(s, 0), test_selected(s, 1), test_selected(s, 3));
    if ids.2.is_none() && let Some(local) = fish_voice::selected_test(s) {
        let id = local.trim_start_matches("tts-");
        body = body.child(text(format!("Local {} is unavailable. Check setup in Voices or choose another voice.",fish_voice::name(id)))
            .key(format!("test-{}-unavailable",fish_voice::key(id))).font(type_::LABEL).color(muted()).w_full().max_lines(6));
    }
    let enabled = !s.brain_ui.dev && !s.test_status.is_null() && !running && !s.joined && s.model_job["running"].as_bool() != Some(true) && ids.0.is_some() && ids.1.is_some() && ids.2.is_some();
    if let (Some(asr), Some(dialog), Some(tts)) = ids {
        if tts.id.starts_with("tts-api-") {
            body = body.child(text(format!("{} receives the generated reply text. Provider charges may apply.",tts.label))
                .key("test-api-notice").font(type_::LABEL).color(muted()).w_full().max_lines(6));
        } else if fish_voice::local_model(&tts.id) {
            body = body.child(fish_voice::notice("test",tts.id.trim_start_matches("tts-"),&tts.resources,tts.installed,tts.runtime_ready,tts.external));
        }
        let (asr, dialog, tts) = (asr.id.clone(), dialog.id.clone(), tts.id.clone());
        body = body.child(model_action_button(s, "test-run", if running { "Testing…" } else { "Test full voice flow" }, enabled, move |st: &mut State| {
            let mut req = serde_json::json!({"asrId":asr,"dialogId":dialog,"ttsId":tts});
            // The bridge keeps its original field name for compatibility.
            if !st.test_audio_path.is_empty() { req["wavPath"] = serde_json::json!(st.test_audio_path); }
            match bridge::post("/api/test-studio", &req) { Ok(v) => { st.test_status = v; st.test_notice.clear(); }, Err(e) => st.test_notice = e }
        }).self_start());
    }
    if s.test_status.is_null() { body = body.child(text("Restart the Kiku bot to enable the voice speed test.").font(type_::LABEL).color(muted())); }
    if s.joined { body = body.child(text("Leave the call to run the test.").font(type_::LABEL).color(muted())); }
    if !s.test_notice.is_empty() { body = body.child(text(s.test_notice.clone()).font(type_::LABEL).color(ink()).w_full().max_lines(5)); }
    let phase = s.test_status["phase"].as_str().unwrap_or("");
    if phase == "error" { body = body.child(text(s.test_status["error"].as_str().unwrap_or("Test failed.").to_string()).font(type_::LABEL).color(ink()).w_full()); }
    else if running { body = body.child(text(format!("Running: {phase}…")).font(type_::LABEL).color(muted())); }
    else if phase == "done" {
        let r = &s.test_status["result"];
        let tested = &s.test_status["models"];
        let labels: Vec<String> = ["asrId", "dialogId", "ttsId"].iter().filter_map(|key| tested[*key].as_str()).map(|id| s.models.iter().find(|m| m.id == id).map(|m| m.label.clone()).unwrap_or_else(|| id.to_string())).collect();
        if !labels.is_empty() { body = body.child(text(format!("Last test: {}", labels.join(" → "))).font(type_::LABEL).color(muted()).w_full()); }
        let seconds = |key| r[key].as_f64().map(|n| format!("{n:.2} s")).unwrap_or_else(|| "–".into());
        body = body.child(row().w_full().gap(8.0).flex_wrap()
            .child(test_stat("To first audio", seconds("firstAudioSec")))
            .child(test_stat("Full output", seconds("totalSec")))
            .child(test_stat("Speech recognition", seconds("asrSec")))
            .child(test_stat("Reply", seconds("dialogSec")))
            .child(test_stat("Voice to first audio", seconds("ttsFirstSec"))));
    }
    if !s.live_timing.is_null() {
        let t = &s.live_timing;
        let value = |key| t[key].as_f64().map(|ms| format!("{:.2} s", ms / 1000.0)).unwrap_or_else(|| "–".into());
        let phase = t["phase"].as_str().unwrap_or("processing");
        body = body.child(text(format!("Last Discord turn · {phase}")).font(type_::BODY).color(ink()))
            .child(text("Speech-end timing is estimated from local packet arrival when supported. Discord network playback is not measured.").font(type_::LABEL).color(muted()).w_full())
            .child(row().w_full().gap(8.0).flex_wrap()
                .child(test_stat("Speech end to transcript · est.", value("audioReceiveToTranscriptMs")))
                .child(test_stat("First text", value("transcriptToFirstTokenMs")))
                .child(test_stat("First voice frame", value("transcriptToFirstTtsMs")))
                .child(test_stat("Bot output queue", value("transcriptToFirstPlayoutMs"))));
    }
    card(s, "TEST SETUP", body).key("voice-speed-card").transition(Transition::none())
}

fn readable_lines(value: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in value.split_whitespace() {
        if !line.is_empty() && line.chars().count() + word.chars().count() + 1 > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() { line.push(' '); }
        line.push_str(word);
    }
    if !line.is_empty() { lines.push(line); }
    lines
}

fn test_center_page(s: &State, reduced: bool) -> El {
    let sections = [TestCenterView::VoiceTest,TestCenterView::LoadedModels].map(Destination::Tests);
    let body=match s.test_center_view { TestCenterView::VoiceTest => test_studio_card(s), TestCenterView::LoadedModels => resident_card(s) };
    navigation::section_page(s,&sections,body,reduced)
}

fn recommendations_section(s: &State) -> El {
    recommendations::section(s)
}

/// Compact "what runs the voice right now" card for the Overview page.
fn ribbon_banner(s: &State, reduced: bool, content: El) -> El {
    let idle = s.animations && !reduced;
    let banner = el().w_full().radius(15.0).clip_rounded(15.0).border(1.0, rim());
    let banner = if idle {
        banner.on_drag(mouse::drag_banner)
            .cursor(if s.light.grabbing() { rune::Cursor::Grabbing } else { rune::Cursor::Grab })
    } else { banner };
    banner
        .child(ribbon_layer(s, idle, true, "wave-banner"))
        .child(content)
}

fn notices_card(s: &State) -> El {
    if s.notices.is_empty() {
        return el().size(0.0, 0.0);
    }
    let mut list = col().w_full().gap(4.0);
    for n in &s.notices {
        list = list.child(text(n.clone()).font(type_::BODY).color(muted()));
    }
    card(s, "LAST RESULT", list)
}

fn call_page(s: &State, reduced: bool) -> El {
    let page=col().w_full().gap(16.0)
        .child(page_title(Tab::Call,""))
        .child(dashboard::session(s,reduced));
    let mut page=model_tasks::with_warnings(s,page).child(local_call::switcher(s));
    if s.local.selected { return local_call::page(s,page); }
    let mut servers = col().w_full().gap(12.0)
        .child(row().w_full().center_y().gap(8.0)
            .child(text("Voice channels").font(rune::TextStyle::new(16.0,620.0)).color(ink()))
            .child(el().grow(1.0))
            .child(controls::button(s,"refresh-channels",row().role("button").label("Refresh channels").focusable(true).h(32.0).px(11.0).gap(7.0).radius(8.0).center()
                .on_press(|st:&mut State| if !st.brain_ui.dev { refresh_servers(st) })
                .child(icon(&controls::REFRESH,14.0).color(ink()))
                .child(text("Refresh").font(type_::LABEL).color(ink())))));
    if s.servers.is_empty() {
        servers = servers.child(text("No servers loaded. Start the bot and refresh the channel list.").font(type_::BODY).color(muted()).w_full().max_lines(3));
    } else {
        for g in &s.servers {
            let mut channels = col().w_full().gap(6.0);
            if g.channels.is_empty() {
                channels = channels.child(text("No voice channels the bot can see.").font(type_::LABEL).color(dim()));
            }
            for c in &g.channels {
                let gid = c.guild_id.clone();
                let cid = c.id.clone();
                channels = channels.child(row().w_full().center().padding(9.0).radius(8.0).fill(panel()).flex_wrap()
                    .gradient(oklcha(0.98, 0.0, 0.0, 0.03), oklcha(0.0, 0.0, 0.0, 0.0))
                    .child(col().gap(1.0).grow(1.0).min_w(0.0)
                        .child(text(c.name.clone()).font(type_::BODY).color(ink()).w_full().max_lines(1).truncate())
                        .child(text(if c.members.is_empty() { "empty".to_string() } else { c.members.clone() }).font(type_::LABEL).color(dim()).w_full().max_lines(1).truncate()))
                    .child(controls::compact(s,&format!("channel-{}-{}",g.name,c.id),false,
                        row().role("button").label(format!("Join {}",c.name)).focusable(true).h(30.0).gap(7.0).px(10.0).radius(7.0).center()
                        .on_press(move |st: &mut State| if !st.brain_ui.dev { join_channel(st, &gid, &cid) })
                        .child(icon(&navigation::PHONE,15.0).color(ink()))
                        .child(text("Join").font(type_::LABEL).color(ink())))));
            }
            servers = servers.child(card(s, format!("{} · {} members", g.name, g.members), channels));
        }
    }
    if s.joined {
        page = page.child(card(s,"CALL DETAILS",in_call_details(s)));
    } else {
        let mut details = row().w_full().center_y().gap(18.0).flex_wrap();
        for (glyph,title,value) in [(&ICON_PERSONALITY,"Target user",if s.target_user.text.trim().is_empty(){"Not set".to_string()}else{s.target_user.text.clone()}),
            (&ICON_DUPLEX,"Voice pipeline",pipeline_label(s.uses_duplex()).to_string())] {
            details=details.child(row().gap(7.0).center_y().child(icon(glyph,15.0).color(muted()))
                .child(text(title).font(type_::LABEL).color(dim())).child(text(value).font(type_::LABEL).color(ink()).max_lines(1).truncate()));
        }
        page = page.child(details);
    }
    if !s.notices.is_empty() { page = page.child(notices_card(s)); }
    page.child(servers)
}

fn logs_page(s: &State) -> El {
    let body = if s.snap.log.is_empty() {
        text("No log loaded yet. Press Reload log.").font(type_::BODY).color(muted())
    } else {
        text(s.snap.log.join("\n")).font(type_::MONO_CAPTION).color(muted())
    };
    col().w_full().gap(18.0)
        .child(page_title(Tab::Logs, "data/run.log from the bot"))
        .child(card(s, "BOT LOG", col().w_full().gap(12.0)
            .child(row().w_full().center()
                .child(text(format!("{} lines", s.snap.log.len())).font(type_::LABEL).color(dim()))
                .child(el().grow(1.0))
                .child(controls::button(s,"reload-log",row().h(30.0).px(12.0).gap(7.0).radius(8.0).center()
                    .focusable(true).label("Reload log").role("button")
                    .on_press(|st:&mut State| if !st.brain_ui.dev {refresh_log(st)})
                    .child(icon(&controls::REFRESH,14.0).color(ink()))
                    .child(text("Reload log").font(type_::LABEL).color(ink())))))
            .child(body)))
}
struct MemberRow {
    id: String,
    name: String,
    username: String,
    server: String,
}

fn is_snowflake(id: &str) -> bool {
    (17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

fn listen_key(all: bool, ids: &[String]) -> String {
    format!("{all}:{}", ids.join(","))
}

fn mark_listen(st: &mut State) {
    st.listen_dirty = true;
    st.listen_edited_at = Some(std::time::Instant::now());
    st.listen_hint.clear();
}

fn toggle_listen_all(st: &mut State) {
    st.listen_all = !st.listen_all;
    mark_listen(st);
}

fn listen_add(st: &mut State, id: &str) {
    let id = id.trim();
    if id.is_empty() || st.listen_ids.iter().any(|x| x == id) {
        return;
    }
    st.listen_ids.push(id.to_string());
    mark_listen(st);
}

fn listen_remove(st: &mut State, id: &str) {
    st.listen_ids.retain(|x| x != id);
    mark_listen(st);
}

// Load the allow-list once, then save edits a second after they stop.
fn sync_listen(st: &mut State) {
    if !st.listen_loaded {
        if let Ok(v) = bridge::get("/api/listen") {
            let all = v["all"].as_bool().unwrap_or(true);
            let ids = string_list(&v["ids"]);
            st.listen_saved = listen_key(all, &ids);
            if !st.listen_dirty {
                st.listen_all = all;
                st.listen_ids = ids;
            }
        }
        st.listen_loaded = true;
    }
    let Some(at) = st.listen_edited_at else { return };
    if at.elapsed() < std::time::Duration::from_secs(1) {
        return;
    }
    st.listen_edited_at = None;
    let key = listen_key(st.listen_all, &st.listen_ids);
    if key == st.listen_saved {
        st.listen_dirty = false;
        return;
    }
    if key == st.listen_failed {
        return;
    }
    match bridge::post("/api/listen", &serde_json::json!({ "all": st.listen_all, "ids": st.listen_ids })) {
        Ok(_) => {
            st.listen_saved = key;
            st.listen_dirty = false;
            st.listen_hint = "saved".to_string();
        }
        Err(e) => {
            st.listen_failed = key;
            st.listen_hint = format!("save failed: {e}");
        }
    }
}

fn encode_query(raw: &str) -> String {
    let mut out = String::new();
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn parse_members(v: &serde_json::Value) -> Vec<MemberRow> {
    let items = v.as_array()
        .or_else(|| v["members"].as_array())
        .or_else(|| v["results"].as_array())
        .cloned()
        .unwrap_or_default();
    items.iter().filter_map(|m| {
        if let Some(id) = m.as_str() {
            return Some(MemberRow { id: id.to_string(), name: id.to_string(), username: String::new(), server: String::new() });
        }
        let id = m["id"].as_str().or_else(|| m["userId"].as_str())?.to_string();
        Some(MemberRow {
            id,
            name: m["displayName"].as_str().or_else(|| m["name"].as_str()).or_else(|| m["globalName"].as_str()).unwrap_or("").to_string(),
            username: m["username"].as_str().unwrap_or("").to_string(),
            server: m["server"].as_str().or_else(|| m["guild"].as_str()).or_else(|| m["guildName"].as_str()).unwrap_or("").to_string(),
        })
    }).collect()
}

// Member search: 300 ms after typing stops, then GET /api/members?q=.
fn sync_member_search(st: &mut State) {
    let query = st.member_query.text.trim().to_string();
    if query != st.member_last_query {
        st.member_last_query = query;
        st.member_search_at = Some(std::time::Instant::now());
        return;
    }
    let Some(at) = st.member_search_at else { return };
    if at.elapsed() < std::time::Duration::from_millis(300) {
        return;
    }
    st.member_search_at = None;
    if query.is_empty() || query == st.member_searched {
        return;
    }
    match bridge::get(&format!("/api/members?q={}", encode_query(&query))) {
        Ok(v) => {
            st.member_searched = query;
            st.member_results = parse_members(&v);
            for m in &st.member_results {
                let label = if m.name.is_empty() { m.username.clone() } else { m.name.clone() };
                if !label.is_empty() {
                    st.listen_names.insert(m.id.clone(), label);
                }
            }
        }
        Err(e) => st.listen_hint = format!("member search: {e}"),
    }
}

fn listening_card(s: &State) -> El {
    let mut body = col().w_full().gap(12.0)
        .child(row().w_full().center().flex_wrap()
            .child(col().gap(2.0).grow(1.0).min_w(0.0)
                .child(text("Listen to everyone").font(type_::BODY).color(ink()).w_full().max_lines(1).truncate())
                .child(text("Automatically hear eligible group members. Turn off for listed speakers using /join.").font(type_::LABEL).color(dim()).w_full().max_lines(3).truncate()))
            .child(switch(s, "listen-all", s.listen_all, "Listen to everyone", toggle_listen_all)));
    if s.listen_all {
        body = body.child(text("Tell everyone first. Brain saves transcripts by default. /callstatus memory:false stops saving. /leave stops listening.").font(type_::LABEL).color(dim()).w_full().max_lines(3).truncate());
    } else {
        let mut list = col().w_full().gap(5.0);
        if s.listen_ids.is_empty() {
            list = list.child(text("Nobody allow-listed yet - add a user below.").font(type_::BODY).color(muted()));
        }
        for id in &s.listen_ids {
            let lid = id.clone();
            let name = s.listen_names.get(id).cloned().unwrap_or_default();
            list = list.child(row().key(format!("listen-{id}")).w_full().center().padding(8.0).radius(7.0).fill(panel())
                .transition(Transition::offset(0.0, 8.0).combined(Transition::opacity()))
                .transition_motion(Curve::tween(0.18, Easing::EASE_OUT), Curve::tween(0.12, Easing::EASE_IN))
                .child(col().gap(1.0)
                    .child(text(if name.is_empty() { id.clone() } else { name }).font(type_::LABEL).color(ink()))
                    .child(text(id.clone()).font(type_::LABEL).color(dim())))
                .child(el().grow(1.0))
                .child(pressable(el().h(24.0).px(9.0).radius(6.0).center().fill(raised()).border(1.0, line())
                    .on_press(move |st: &mut State| listen_remove(st, &lid))
                    .child(text("Remove").font(type_::LABEL).color(ink())))));
        }
        body = body.child(list)
            .child(el().w_full().h(32.0).px(10.0).radius(8.0).fill(panel()).border(1.0, line()).center_y()
                .child(text_input(&s.member_query, type_::BODY).key("member-search").label("Search members").color(ink())
                    .w_full().single_line()
                    .on_edit(|st: &mut State| &mut st.member_query)));
        let query = s.member_query.text.trim().to_string();
        if is_snowflake(&query) {
            let raw = query.clone();
            body = body.child(row().w_full().center().padding(8.0).radius(7.0).fill(panel())
                .child(text(format!("Add raw id {query}")).font(type_::LABEL).color(ink()))
                .child(el().grow(1.0))
                .child(pressable(el().h(24.0).px(9.0).radius(6.0).center().fill(raised()).border(1.0, line())
                    .on_press(move |st: &mut State| listen_add(st, &raw))
                    .child(text("Add").font(type_::LABEL).color(ink())))));
        }
        if !s.member_results.is_empty() {
            let mut results = col().w_full().gap(3.0);
            for m in &s.member_results {
                let mid = m.id.clone();
                results = results.child(row().w_full().center().padding(7.0).radius(6.0).fill(panel())
                    .child(col().gap(1.0)
                        .child(text(if m.name.is_empty() { m.id.clone() } else { m.name.clone() }).font(type_::LABEL).color(ink()))
                        .child(text(format!("@{}{}", m.username, if m.server.is_empty() { String::new() } else { format!(" · {}", m.server) })).font(type_::LABEL).color(dim())))
                    .child(el().grow(1.0))
                    .child(pressable(el().h(24.0).px(9.0).radius(6.0).center().fill(raised()).border(1.0, line())
                        .on_press(move |st: &mut State| listen_add(st, &mid))
                        .child(text("Add").font(type_::LABEL).color(ink())))));
            }
            body = body.child(results);
        }
    }
    if !s.listen_hint.is_empty() {
        body = body.child(text(s.listen_hint.clone()).font(type_::LABEL).color(dim()));
    }
    card(s, "LISTENING", body)
}
fn settings_page(s: &State, reduced: bool) -> El {
    use SettingsSection::*;
    let sections = [Appearance, Connection, Voice, ApiKeys, Runtime, Debug].map(Destination::Settings);
    let body = match s.settings_section {
        Appearance => appearance_settings(s, reduced),
        Connection => connection_settings(s),
        Voice => voice_settings(s),
        ApiKeys => api_keys::settings(s),
        Runtime => runtime_settings(s),
        Debug => channel_debug::settings(s),
    };
    navigation::section_page(s,&sections,body,reduced)
}

fn appearance_settings(s: &State, reduced: bool) -> El {
    let motion = col().w_full().padding(22.0).gap(10.0)
        .child(text("Idle animations").font(rune::TextStyle::new(20.0, 620.0)).color(ink()))
        .child(row().center_y().gap(10.0)
            .child(switch(s, "animations", s.animations, "Idle animations", tint::toggle_motion))
            .child(text(if s.motion_save_failed { "Could not save setting" } else if reduced { "System motion reduced" } else if s.animations { "On" } else { "Off" })
                .font(type_::BODY).color(muted())));
    col().w_full().gap(18.0)
        .child(ribbon_banner(s, reduced, motion))
        .child(waifu::call_view::preference(s))
        .child(card(s, "COLOR", tint::picker(s)))
}

fn connection_settings(s: &State) -> El {
    let refresh = controls::button(s, "refresh-all", row().h(30.0).gap(7.0).px(12.0).radius(8.0).center().fill(raised()).border(1.0, line())
        .on_press(|st: &mut State| { if st.brain_ui.dev { return; } refresh_status(st); refresh_servers(st); refresh_models(st); refresh_settings(st); refresh_events(st); refresh_identity(st); refresh_personality(st); refresh_power(st); refresh_tts(st); })
        .child(icon(&controls::REFRESH,14.0).color(ink()))
        .child(text("Refresh everything").font(type_::LABEL).color(ink())));
    let connection = col().w_full().gap(10.0)
        .child(metric("Bridge", if s.brain_ui.dev { "Demo".into() } else { bridge::endpoint_url() }))
        .child(metric("Bridge token file", if s.brain_ui.dev { "Unavailable in demo".into() } else { bridge::token_path() }))
        .child(metric("Last update", if s.brain_ui.dev { "Demo".into() } else if s.snap.error.is_empty() { "reachable".to_string() } else { s.snap.error.clone() }))
        .child(row().w_full().center().child(el().grow(1.0)).child(refresh));
    let target = col().w_full().gap(10.0)
        .child(text("Discord user ID").font(type_::BODY).color(ink()))
        .child(el().w_full().h(34.0).px(10.0).radius(8.0).fill(panel()).border(1.0, line()).center_y()
            .child(text_input(&s.target_user, type_::BODY).key("target-user").label("Discord user ID").color(ink())
                .w_full().single_line()
                .on_edit(|st: &mut State| {
                    st.target_touched = true;
                    &mut st.target_user
                })))
        .child(row().w_full().center_y().gap(8.0)
            .child(text(if !s.target_hint.is_empty(){s.target_hint.clone()}
                else if s.target_saved.is_empty(){"Saves automatically".into()}else{"Saved".into()})
                .font(type_::LABEL).color(muted()).grow(1.0).min_w(0.0).max_lines(3))
            .child(navigation::link(s,"target-call",Destination::Page(Tab::Call))))
        .child(text("Join user connects to this person’s current voice channel. You can also choose a channel on the Call page.").font(type_::LABEL).color(dim()).w_full().max_lines(4));
    col().w_full().gap(16.0)
        .child(card(s, "TARGET USER", target.child(local_memory::settings(s))))
        .child(discord_setup::card(s))
        .child(card(s, "CONNECTION", connection))
        .child(listening_card(s))
}

fn voice_settings(s: &State) -> El {
    let voice = if s.voice_configured {
        format!("{} – ready for calls", s.voice_name)
    } else {
        "No voice set yet. Open Voices to choose one.".to_string()
    };
    let voice_card = col().w_full().gap(10.0)
        .child(metric("Active voice", voice))
        .child(text("Choose a voice before joining a call from Overview.").font(type_::BODY).color(muted()));
    col().w_full().gap(16.0)
        .child(card(s, "VOICE", voice_card))
        .child(card(s, "FULL-DUPLEX MEMORY", row().w_full().center().gap(10.0).flex_wrap()
            .child(col().grow(1.0).min_w(0.0).gap(3.0)
                .child(text("Transcription for the shared Brain and voice rules").font(type_::BODY).color(ink()).w_full())
                .child(text("Enables local speech recognition in duplex calls. Manage voice rules under Discord → Moderation. Reconnect after changing transcription.").font(type_::LABEL).color(dim()).w_full().max_lines(4).truncate()))
            .child(switch(s, "asr-sidecar", s.asr_sidecar, "Full-duplex transcription", set_asr_sidecar))))
        .child(card(s, "VOICE PRESETS", row().w_full().center().gap(12.0)
            .child(text("Manage named reference recordings and voice descriptions.").font(type_::LABEL).color(muted()).grow(1.0))
            .child(navigation::link(s,"open-voices",Destination::Page(Tab::Voices)))))
}

fn runtime_settings(s: &State) -> El {
    let mut list = col().w_full().gap(6.0);
    if s.settings.is_empty() {
        list = list.child(text("No runtime settings reported. Start the bot, then press Refresh.").font(type_::BODY).color(muted()).w_full().max_lines(3));
    } else {
        for r in &s.settings {
            let row_el = row().w_full().center().padding(11.0).radius(9.0).fill(panel())
                .gradient(oklcha(0.98, 0.0, 0.0, 0.03), oklcha(0.0, 0.0, 0.0, 0.0))
                .child(col().gap(2.0)
                    .child(text(r.key.clone()).font(type_::BODY).color(ink()))
                    .child(text(r.detail.clone()).font(type_::LABEL).color(dim())))
                .child(el().grow(1.0))
                .child(text(r.value.clone()).font(type_::LABEL).color(muted()));
            list = list.child(row_el);
        }
    }
    let power_card = col().w_full().gap(12.0)
        .child(stepper_row(s, "Unload the model when idle", s.idle_unload, "idleUnloadMinutes"))
        .child(stepper_row(s, "Leave the call after inactivity", s.call_idle, "callIdleMinutes"))
        .child(text(format!("Model loaded: {}. Call idle: {}s. 0 minutes disables a limit; the model is unloaded and VRAM released as soon as the call ends by timeout.", if s.model_loaded { "yes" } else { "no" }, s.call_idle_ms / 1000)).font(type_::LABEL).color(dim()).w_full().max_lines(6));
    let cpu_dialog = s.dialog_backend == "cpu";
    let mut selectors = row().w_full().gap(16.0).flex_wrap()
        .child(dropdown::select(s, Field::Backend));
    if !cpu_dialog {
        selectors = selectors.child(dropdown::select(s, Field::Layers));
    }
    let runtime_card = col().w_full().gap(12.0)
        .child(selectors)
        .child(text(if cpu_dialog { "CPU only · 2 generation threads · 4 prompt threads" }
            else { "Layers outside the GPU limit run on the CPU." }).font(type_::LABEL).color(muted()).w_full().max_lines(3))
        .child(text("Leave the call and unload the dialog and Brain models before switching. Speech recognition and voice synthesis use their own runtimes.").font(type_::LABEL).color(dim()).w_full().max_lines(5))
        .child(text(if s.dialog_backend_notice.is_empty() { "The selected runtime must be installed and detect its device.".to_string() } else { s.dialog_backend_notice.clone() }).font(type_::LABEL).color(muted()).w_full().max_lines(5));
    let headroom = col().w_full().gap(12.0)
        .child(row().w_full().center().flex_wrap()
            .child(col().gap(2.0).grow(1.0).min_w(0.0)
                .child(text("Downgrade models under GPU pressure").font(type_::BODY).color(ink()).w_full().max_lines(1).truncate())
                .child(text("When VRAM runs low, step down to a smaller model instead of failing the call.").font(type_::LABEL).color(dim()).w_full().max_lines(2).truncate()))
            .child(switch(s, "auto-downgrade", s.auto_downgrade, "Automatic downgrade", toggle_auto_downgrade)))
        .child(row().w_full().center().flex_wrap()
            .child(text("Reserve VRAM for other apps").font(type_::BODY).color(ink()).min_w(0.0).max_lines(1).truncate())
            .child(el().grow(1.0).min_w(8.0))
            .child(row().center().gap(8.0)
                .child(reserve_button(s, "−", -512))
                .child(text(format!("{} MB", s.vram_reserve)).font(type_::LABEL).color(muted()))
                .child(reserve_button(s, "+", 512))))
        .child(text(format!("Keeps {} MB free before a model is considered too large. 0 disables the reserve.", s.vram_reserve)).font(type_::LABEL).color(dim()).w_full().max_lines(3));
    col().w_full().gap(16.0)
        .child(card(s, "DIALOG RUNTIME", runtime_card))
        .child(updates::settings(s))
        .child(card(s, "GPU HEADROOM", headroom))
        .child(card(s, "IDLE & POWER", power_card))
        .child(card(s, "RUNTIME SETTINGS", list))
}

fn mood_stepper(s: &State, field: &'static str, value: u32) -> El {
    row().center().gap(6.0)
        .child(text(field).font(type_::LABEL).color(dim()))
        .child(controls::compact(s, &format!("mood-{field}--5"), false, el().size(24.0, 24.0).radius(7.0).center()
            .on_press(move |st: &mut State| adjust_mood(st, field, -5))
            .child(text("−").font(type_::LABEL).color(ink()))))
        .child(text(format!("{value}")).font(type_::LABEL).color(ink()))
        .child(controls::compact(s, &format!("mood-{field}-5"), false, el().size(24.0, 24.0).radius(7.0).center()
            .on_press(move |st: &mut State| adjust_mood(st, field, 5))
            .child(text("+").font(type_::LABEL).color(ink()))))
}

fn personality_page(s: &State, compact: bool) -> El {
    let form = &s.personality;
    let identity = col().w_full().gap(10.0)
        .child(metric("Name", if s.identity_name.is_empty() { "not set".to_string() } else { s.identity_name.clone() }))
        .child(el().w_full().h(34.0).px(10.0).radius(8.0).fill(panel()).border(1.0, line()).center_y()
            .child(text_input(&s.name_input, type_::BODY).key("identity-name").label("AI name").color(ink())
                .w_full().single_line()
                .on_edit(|st: &mut State| &mut st.name_input)))
        .child(row().w_full().center().gap(10.0).flex_wrap()
            .child(text("Set a different name under Server profile.").font(type_::LABEL).color(dim()).min_w(0.0).wrap_anywhere())
            .child(el().grow(1.0).min_w(8.0))
            .child(controls::button(s, "save-name", el().h(30.0).px(12.0).radius(8.0).center()
                .on_press(save_identity_name)
                .child(text("Save name").font(type_::LABEL).color(ink())))));
    let mut modes = row().w_full().gap(6.0).flex_wrap();
    for mode in ["manual", "adaptive", "hybrid"] {
        let active = form.mode == mode;
        modes = modes.child(controls::tab(s, &format!("persona-{mode}"), active, el().h(30.0).px(12.0).radius(8.0).center()
            .on_press(move |st: &mut State| set_personality_mode(st, mode))
            .child(text(mode).font(type_::LABEL).color(if active { base() } else { ink() }))));
    }
    let mut presets = col().w_full().gap(4.0);
    if form.presets.is_empty() {
        presets = presets.child(text("No presets reported.").font(type_::LABEL).color(dim()));
    } else {
        for (i, (_, label, _)) in form.presets.iter().enumerate() {
            let selected = form.preset == label.as_str();
            presets = presets.child(pressable(row().w_full().center().padding(8.0).radius(7.0)
                .fill(if selected { raised() } else { panel() })
                .on_press(move |st: &mut State| apply_preset(st, i))
                .child(text(label.clone()).font(type_::LABEL).color(if selected { ink() } else { muted() }))
                .child(el().grow(1.0))
                .child(text(if selected { "selected" } else { "" }).font(type_::LABEL).color(dim()))));
        }
    }
    let core = col().w_full().gap(10.0)
        .child(text("Mode").font(type_::LABEL).color(dim()))
        .child(modes)
        .child(text("Presets").font(type_::LABEL).color(dim()))
        .child(presets);
    let per_row = if compact { 1 } else { 2 };
    let mut grid = col().w_full().gap(12.0);
    let mut start = 1; // The first field (traits) has its own prompt editor.
    while start < form.fields.len() {
        let mut r = row().w_full().gap(14.0);
        for i in start..(start + per_row).min(form.fields.len()) {
            let (key, edit) = &form.fields[i];
            let idx = i;
            r = r.child(col().grow(1.0).gap(5.0)
                .child(text(*key).font(type_::LABEL).color(dim()))
                .child(el().w_full().h(64.0).padding(8.0).radius(8.0).fill(panel()).border(1.0, line())
                    .child(text_input(edit, type_::BODY).key(format!("trait-{key}")).label(*key).color(ink()).w_full()
                        .on_edit(move |st: &mut State| &mut st.personality.fields[idx].1))));
        }
        grid = grid.child(r);
        start += per_row;
    }
    let mood = col().w_full().gap(12.0)
        .child(row().w_full().center().gap(12.0).flex_wrap()
            .child(col().gap(2.0)
                .child(text(if form.mood_label.is_empty() { "mood".to_string() } else { form.mood_label.clone() }).font(type_::BODY).color(ink()))
                .child(text(if form.mood_note.is_empty() { "no note".to_string() } else { form.mood_note.clone() }).font(type_::LABEL).color(dim())))
            .child(el().grow(1.0))
            .child(mood_stepper(s, "energy", form.mood_energy))
            .child(mood_stepper(s, "warmth", form.mood_warmth)))
        .child(el().w_full().h(1.0).fill(line()))
        .child(row().w_full().center()
            .child(text("Bond").font(type_::LABEL).color(dim()))
            .child(el().grow(1.0))
            .child(text(if form.bond.is_empty() { "–".to_string() } else { form.bond.clone() }).font(type_::LABEL).color(muted())));
    let mut learned = col().w_full().gap(4.0);
    if form.adaptive.is_empty() {
        learned = learned.child(text("Nothing learned yet.").font(type_::BODY).color(muted()));
    } else {
        for line in &form.adaptive {
            learned = learned.child(text(line.clone()).font(type_::LABEL).color(muted()));
        }
    }
    let mut history = col().w_full().gap(4.0);
    if form.history.is_empty() {
        history = history.child(text("No history yet.").font(type_::BODY).color(muted()));
    } else {
        for h in &form.history {
            let id = h.id.clone();
            history = history.child(row().w_full().center().padding(8.0).radius(7.0).fill(panel())
                .child(col().gap(1.0)
                    .child(text(h.label.clone()).font(type_::LABEL).color(ink()))
                    .child(text(if h.at > 0 { ago(h.at) } else { String::new() }).font(type_::LABEL).color(dim())))
                .child(el().grow(1.0))
                .child(pressable(el().h(24.0).px(9.0).radius(6.0).center().fill(raised()).border(1.0, line())
                    .on_press(move |st: &mut State| revert_personality(st, &id))
                    .child(text("Revert").font(type_::LABEL).color(ink())))));
        }
    }
    col().w_full().gap(18.0)
        .child(persona::editor(s))
        .child(card(s, "DEFAULT IDENTITY", identity))
        .child(card(s, "CORE", core))
        .child(card(s, "TRAITS · STABLE LAYER", grid))
        .child(card(s, "MOOD & BOND", mood))
        .child(card(s, "LEARNED · ADAPTIVE LAYER", learned))
        .child(card(s, "HISTORY", history))
        .child(persona::save_row(s, "save-persona-footer"))
}

fn page_transition(reduced: bool) -> Transition {
    if reduced { Transition::none() } else { Transition::offset(0.0, 8.0).combined(Transition::opacity()) }
}

fn content(s: &State, compact: bool, cx: &mut Cx<State>) -> El {
    if waifu::call_view::visible(s) {
        return waifu::call_view::view(s, cx);
    }
    let columns = model_grid_columns(cx.window_size().0, compact);
    let page = match s.tab {
        Tab::Overview => dashboard::overview(s, cx.system_reduced_motion(),cx.window_size().0),
        Tab::Call => call_page(s,cx.system_reduced_motion()),
        Tab::Moderation => integrations::moderation_page(s, cx.window_size().0, cx.system_reduced_motion()),
        Tab::Chat | Tab::Actions | Tab::Gaming | Tab::Events | Tab::Soundboard | Tab::Relationships | Tab::Autonomy =>
            integrations::page(s, cx.window_size()),
        Tab::Models => kiku_lab::models(s, columns),
        Tab::TestCenter => test_center_page(s,cx.system_reduced_motion()),
        Tab::Voices => kiku_lab::voices(s,columns),
        Tab::Brain => return brain_ui::workspace(s, cx, compact),
        Tab::Personality => integrations::personality(s, compact, cx.window_size().0, cx.system_reduced_motion()),
        Tab::Waifu => waifu::page(s, cx.window_size().0, cx.system_reduced_motion()),
        Tab::Settings => settings_page(s, cx.system_reduced_motion()),
        Tab::Logs => logs_page(s),
    };
    // Pages cross-fade on navigation instead of snapping. min_w(0) is the
    // one rule that keeps a page from pushing the sidebar around: the column
    // may always shrink to the space the row gives it, and its own content
    // wraps or ellipsizes inside.
    let fixed = matches!(s.tab,Tab::Settings | Tab::TestCenter | Tab::Moderation | Tab::Personality) || integrations::page_id(s.tab).is_some();
    let frame = col().grow(1.0).min_w(0.0).h_full().padding(if cx.window_size().0<670.0{16.0}else{26.0}).gap(18.0);
    let frame = if fixed {frame} else {frame.scroll(rune::ScrollSpec::default())};
    frame.key(kiku_lab::page_key(s))
        .transition(page_transition(cx.system_reduced_motion()))
        .transition_motion(Curve::tween(0.18, Easing::EASE_OUT), Curve::tween(0.12, Easing::EASE_IN))
        .child(page)
}

fn model_info_tooltip(s: &State) -> El {
    let Some(title) = s.model_group_info.as_deref() else { return el().size(0.0, 0.0) };
    let mut tooltip = col().key("model-info-tooltip").role("tooltip").transition(Transition::none())
        .anchored_fit(format!("model-info-{title}"), rune::Side::Bottom, rune::Align::Start, 7.0)
        .w(266.0).padding(10.0).gap(3.0).radius(8.0).fill(raised()).border(1.0, rim())
        .on_escape(|st: &mut State, _| st.model_group_info = None);
    for line in readable_lines(model_group_description(title), 34) {
        tooltip = tooltip.child(text(line).font(type_::LABEL).color(ink()));
    }
    tooltip
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (width, height) = cx.window_size();
    cx.reduced_motion(!s.animations || cx.system_reduced_motion());
    #[cfg(windows)]
    {
        cx.set_titlebar(rune::Titlebar::new(if width < 680.0 { 32.0 } else { 58.0 }));
        cx.caption_color(ink());
    }
    let chrome = cx.chrome_insets();
    let inset = chrome.leading + chrome.trailing;
    let narrow_frame = inset > 0.0 && width < 680.0;
    let top = if narrow_frame { 32.0 } else { 0.0 };
    let header = if narrow_frame {
        col().w_full()
            .child(el().w_full().h(top).window_drag().fill(panel()))
            .child(status_strip(s, width))
    } else if inset > 0.0 {
        el().w_full().pl(chrome.leading).pr(chrome.trailing).window_drag().fill(panel())
            .child(status_strip(s, width - inset))
    } else {
        status_strip(s, width)
    };
    #[cfg(windows)]
    let header = caption::decorate(header, chrome);
    let compact = width < 860.0;
    let idle = if s.tab == Tab::Brain { brain_ui::idle_enabled(s, cx.system_reduced_motion()) }
        else { s.animations && !cx.system_reduced_motion() };
    // Both the graph and the live avatar paint their own backgrounds.
    let local_background = s.tab == Tab::Brain || waifu::call_view::visible(s);
    let root = col().key("studio-workspace").w_full().h_full().fill(base())
        .on_key_preview(navigation::keyboard)
        .on_any_press(move |st: &mut State, button, ev, tx| {
            if idle && button == rune::PointerButton::Primary {
                st.light.press([ev.window_x, ev.window_y]);
                tx.wake_after(std::time::Duration::from_millis(16));
            }
        })
        // Pointer tracking lives on the root: the foreground covers the backdrop.
        .on_pointer_move_local(move |st: &mut State, ev: PointerEvent, tx: &mut Tx| {
            if !idle || ev.touch() {
                st.light = mouse::Light::default();
                return;
            }
            st.light.track([ev.window_x, ev.window_y]);
            tx.wake_after(std::time::Duration::from_millis(16));
        })
        .on_hover_change(|st: &mut State, inside: bool, tx: &mut Tx| {
            if !inside {
                st.tint.clear_preview();
                st.light.leave();
                tx.wake_after(std::time::Duration::from_millis(16));
            }
        })
        .child(if local_background { el().size(0.0, 0.0) } else { ribbon_layer(s, idle, false, "global-background") })
        .child(col().w_full().h_full().min_h(0.0)
            .child(header)
            .child(download_rail(s))
            .child(status_notice(s))
            .child(discord_setup::notice(s))
            .child(row().w_full().grow(1.0).min_h(0.0)
                .child(sidebar(s, compact, width < 670.0, height - top, idle))
                .child(content(s, compact, cx))))
        .child(model_info_tooltip(s))
        .child(navigation::tooltip(s,width < 670.0));
    let root = moderation::overlay(s, dropdown::overlay(s, root, idle), width, height);
    let root = speech_api::overlay(s,root,width);
    let root = updates::overlay(s, root, width, height);
    discord_setup::overlay(s, root, width, height)
}

// One pull at startup so the first frame already shows the bot's real state;
// the Refresh control updates it later. A missing bridge leaves the defaults.
fn initial() -> State {
    let mut s = State::default();
    // Capture synthetic scenes without starting the real event stream or using local preferences.
    if cfg!(debug_assertions) && std::env::args().zip(std::env::args().skip(1)).any(|(arg, scene)| {
        if arg == "--scene" && matches!(scene.as_str(),"task-picker"|"model-tasks"|"model-shared"|"model-dialog"|"model-missing") { return true; }
        if arg == "--scene" && matches!(scene.as_str(),"api-keys"|"channel-debug"|"persona-preview"|"conversation-api") { return true; }
        if arg == "--scene" && matches!(scene.as_str(), "update-preview" | "kiku-lab" | "kiku-lab-voice") { return true; }
        if arg == "--scene" && matches!(scene.as_str(), "moderation-permissions" | "voice-api" | "lab-routing" | "qwen35-editions" | "dialog-ratings" | "compact-models" | "lfm3-models" | "moe-models" | "voice-openrouter" | "voice-drama" | "voice-s2-pro" | "voice-fish-settings" | "voice-fish-ssd" | "call-models" | "brain-folders" | "brain-vocabulary" | "brain-queue" | "brain-live" | "brain-live-mono" | "brain-folder-detail") { return true; }
        arg == "--scene" && matches!(scene.as_str(), "brain-rich" | "brain-person" | "brain-details" | "appearance" | "moderation" | "integrations" | "waifu" | "studio" | "test-preview" | "local-call" | "discord-call" | "workspace-preview" | "model-advisor" | "advisor-filters" | "voice-design" | "voice-reference" | "discord-setup" | "discord-later" | "discord-connection")
    }) {
        s.brain_ui.dev = true;
        return s;
    }
    s.waifu.load();
    s.lab = kiku_lab::load();
    s.tint = tint::Tint::load();
    s.animations = tint::load_motion();
    // HARU_POINTER=x,y pins the eased pointer for headless snapshot checks.
    if let Ok(pos) = std::env::var("HARU_POINTER") {
        let mut it = pos.split(',');
        if let (Some(x), Some(y)) = (it.next().and_then(|v| v.parse::<f32>().ok()), it.next().and_then(|v| v.parse::<f32>().ok())) {
            let (w, h) = window_size();
            if x.is_finite() && y.is_finite() { s.light.track([x * w, y * h]); }
        }
    }
    // The SSE reader reconnects on its own in the background; polling covers
    // the time until it is connected (and the case where it never is).
    s.brain_stream = Some(bridge::BrainStream::start(0));
    refresh_status(&mut s);
    if s.snap.error.starts_with("bridge offline:") {
        s.offline = true;
        s.brain_ui.last_error = s.snap.error.clone();
    } else {
        load_studio(&mut s);
    }
    discord_bot::init(&mut s);
    updates::init(&mut s);
    s
}

fn load_studio(s: &mut State) {
    refresh_models(s);
    refresh_model_job(s);
    refresh_resident(s);
    refresh_events(s);
    refresh_settings(s);
    refresh_tts(s);
    refresh_power(s);
    refresh_recommend(s);
    refresh_test_studio(s);
    refresh_servers(s);
    refresh_identity(s);
    refresh_personality(s);
    let self_name = if s.identity_name.is_empty() { "Kiku".to_string() } else { s.identity_name.clone() };
    s.brain.set_self(&self_name);
}

// Live stats: the runtime calls this while the window is open. One local
// request per second in rotation (status, events, power, models) keeps the
// main thread blocked for a few milliseconds instead of a burst.
fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let changed = poll_studio(s, now, tx) | discord_bot::poll(s, now, tx) | local_call::poll(s,tx)
        | moderation::poll_permissions(s, tx) | recommendations::poll(s, tx)
        | integrations::poll_profile(s, tx) | updates::poll(s,tx) | kiku_lab::poll(s,tx);
    let changed = changed | api_keys::poll(s, tx);
    // Check after both the viewer and the bot. Either one can end the preview.
    waifu::call_view::sync(s, tx) || changed
}

fn poll_studio(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    dropdown::validate(s);
    let mut changed = s.animations && s.light.step(now);
    if s.brain_ui.dev {
        if changed { tx.wake_after(std::time::Duration::from_millis(16)); }
        return changed | brain_ui::tick(s, now, tx, s.tab == Tab::Brain);
    }
    changed |= poll_voice_save(s, tx);
    changed |= persona::poll(s, tx);
    changed |= conversation::poll(s, tx);
    changed |= speech_api::poll(s,tx);
    changed |= waifu::poll(s, tx);
    changed |= drain_brain(s);
    if s.offline {
        // Do not block each animation frame on a succession of failed localhost reads.
        if s.reconnect.as_ref().is_some_and(|job| job.is_finished()) {
            let ready = s.reconnect.take().is_some_and(|job| job.join().unwrap_or(false));
            if ready {
                s.offline = false;
                refresh_status(s);
                load_studio(s);
                changed = true;
            }
        }
        if s.offline {
            if s.reconnect.is_none() && now - s.last_poll >= 1.0 {
                s.last_poll = now;
                s.reconnect = Some(std::thread::spawn(|| bridge::get("/api/status").is_ok()));
            }
            tx.wake_after(std::time::Duration::from_millis(if changed { 16 } else { 350 }));
            return changed | brain_ui::tick(s, now, tx, s.tab == Tab::Brain);
        }
    }
    changed |= poll_unload(s, now);
    if s.model_job["running"].as_bool() == Some(true) {
        if now - s.model_job_poll >= 0.5 {
            s.model_job_poll = now;
            refresh_model_job(s);
            changed = true;
        }
        tx.wake_after(std::time::Duration::from_millis(250));
    }
    if changed {
        tx.wake_after(std::time::Duration::from_millis(16));
    }
    sync_target_user(s, now);
    sync_listen(s);
    sync_member_search(s);
    let on_brain = s.tab == Tab::Brain;
    changed |= brain_ui::tick(s, now, tx, on_brain);
    tx.wake_after(std::time::Duration::from_secs(1));
    if now - s.last_poll < 1.0 {
        return changed;
    }
    s.last_poll = now;
    // GPU, model and call state every second; the slower endpoints rotate.
    refresh_status(s);
    if s.snap.error.starts_with("bridge offline:") {
        s.offline = true;
        s.brain_ui.last_error = s.snap.error.clone();
        return true;
    }
    s.poll_step = (s.poll_step + 1) % 4;
    match s.poll_step {
        0 => if !s.brain_live { refresh_events(s) },
        1 => {refresh_power(s); local_memory::refresh(s); if s.tab==Tab::Settings && s.settings_section==SettingsSection::Debug {channel_debug::refresh(s);}},
        2 => { refresh_models(s); if s.model_job["running"].as_bool() != Some(true) { refresh_model_job(s); } refresh_resident(s); if s.joined || matches!(s.tab, Tab::Call | Tab::TestCenter | Tab::Settings | Tab::Voices | Tab::Models | Tab::Overview) { refresh_tts(s); } if s.tab == Tab::TestCenter { refresh_test_studio(s); } },
        _ => refresh_personality(s),
    }
    brain_ui::refresh(s);
    true
}
// Synthetic events and a matching-size sample snapshot for isolated preview scenes.
// The data lives only in the in-memory reducer for this run.
fn seed_folders(s: &mut State) {
    use serde_json::json;
    s.brain_ui.dev=true;
    s.brain_ui.origin="demo";
    s.identity_name="Kiku".into();
    s.tab=Tab::Brain;
    let mut nodes=vec![json!({"id":"person:Alex","kind":"person","label":"Alex"})];
    let mut edges=Vec::new();
    for (topic, sub, facts) in [
        ("Projects","Kiku",vec!["Building a local voice assistant","Uses English and German","Prefers a natural voice"]),
        ("Profile","Hardware",vec!["Uses a desktop computer","Has a 12 GB graphics card"]),
        ("Interests","Music",vec!["Plays bass","Collects jazz records"]),
        ("Preferences","",vec!["Prefers concise replies","Likes examples"]),
    ] {
        let parent=format!("folder:{topic}");
        nodes.push(json!({"id":parent,"label":topic,"kind":"topic","subtype":"folder","weight":facts.len()}));
        edges.push(json!({"from":"person:Alex","to":parent,"kind":"has_folder"}));
        let branch=if sub.is_empty() { parent } else {
            let id=format!("folder:{sub}");
            nodes.push(json!({"id":id,"label":sub,"kind":"topic","subtype":"subfolder","weight":facts.len()}));
            edges.push(json!({"from":parent,"to":id,"kind":"has_folder"}));
            id
        };
        for (i,label) in facts.iter().enumerate() {
            let id=format!("memory:{topic}-{i}");
            nodes.push(json!({"id":id,"label":label,"kind":"memory","status":if i==2 {"review"} else {"active"}}));
            edges.push(json!({"from":branch,"to":id,"kind":"folder_memory"}));
        }
    }
    s.brain.apply_snapshot(&json!({"revision":16,"nodes":nodes,"edges":edges}));
    s.brain.set_self("Kiku");
    s.brain_ui.portraits.demo();
}

fn seed_brain(s: &mut State) {
    let demo: Vec<serde_json::Value> = vec![
        serde_json::json!({"type": "MemoryCreated", "id": "mem_demo_01", "kind": "memory", "scope": "demo", "category": "preference", "refs": ["person:Alex"], "changed": ["text", "category"]}),
        serde_json::json!({"type": "MemoryCreated", "id": "mem_demo_02", "kind": "memory", "scope": "demo", "changed": ["text"]}),
        serde_json::json!({"type": "MemoryCreated", "id": "mem_demo_03", "kind": "memory", "scope": "demo", "category": "fact", "refs": ["person:Alex"], "changed": ["text", "about"]}),
        serde_json::json!({"type": "EntityCreated", "id": "p_demo_alex", "kind": "person", "scope": "demo", "changed": ["name"]}),
        serde_json::json!({"type": "MemoryCreated", "id": "mem_demo_04", "kind": "memory", "scope": "demo", "changed": ["text"]}),
        serde_json::json!({"type": "MemoryRetrieved", "ids": ["mem_demo_01", "mem_demo_02"], "count": 2, "query": "rust project", "scope": "demo"}),
        serde_json::json!({"type": "MemoryUpdated", "id": "mem_demo_01", "kind": "memory", "scope": "demo", "changed": ["text"]}),
        serde_json::json!({"type": "PersonSeen", "person": "Alex", "scope": "demo"}),
        serde_json::json!({"type": "MemoryCreated", "id": "mem_demo_05", "kind": "memory", "scope": "demo", "category": "project", "refs": ["person:Mika"], "changed": ["text", "category"]}),
        serde_json::json!({"type": "MemoryRetrieved", "ids": ["mem_demo_03", "mem_demo_04", "mem_demo_05"], "count": 3, "query": "voice settings", "category": "preferences", "scope": "demo"}),
        serde_json::json!({"type": "MemoryArchived", "id": "mem_demo_03", "kind": "memory", "scope": "demo"}),
        serde_json::json!({"type": "EntityCreated", "id": "p_demo_mika", "kind": "person", "scope": "demo", "changed": ["name"]}),
        serde_json::json!({"type": "MemoryCreated", "id": "mem_demo_06", "kind": "memory", "scope": "demo", "changed": ["text"]}),
        serde_json::json!({"type": "PersonSeen", "person": "Mika", "scope": "demo"}),
        serde_json::json!({"type": "MemoryUpdated", "id": "mem_demo_04", "kind": "memory", "scope": "demo", "changed": ["category", "confidence"]}),
        serde_json::json!({"type": "MemoryRetrieved", "ids": ["mem_demo_01", "mem_demo_04"], "count": 2, "query": "haru", "scope": "demo"}),
        serde_json::json!({"type": "MemoryDeleted", "id": "mem_demo_02", "kind": "memory", "count": 1, "scope": "demo"}),
        serde_json::json!({"type": "EntityCreated", "id": "p_demo_sam", "kind": "person", "scope": "demo", "changed": ["name"]}),
        serde_json::json!({"type": "MemoryCreated", "id": "mem_demo_07", "kind": "memory", "scope": "demo", "changed": ["text"]}),
        serde_json::json!({"type": "PersonSeen", "person": "Sam", "scope": "demo"}),
        serde_json::json!({"type": "ConversationSummarized", "scope": "demo", "summary": "Alex: Hey Haru, can you join the call? Haru: Joining now - I can hear the whole channel. Mika: The voice sounds crisp today. Haru: Thanks - the new pipeline keeps the room tone low. Sam: Could you remember that I prefer short answers? Haru: Noted: short answers for Sam."}),
        serde_json::json!({"type": "MemoryUpdated", "id": "mem_demo_05", "kind": "memory", "scope": "demo", "changed": ["validTo"]}),
        serde_json::json!({"type": "MemoryRetrieved", "ids": ["mem_demo_05", "mem_demo_06", "mem_demo_07"], "count": 3, "query": "discord call", "scope": "demo"}),
        serde_json::json!({"type": "MemoryCreated", "id": "mem_demo_08", "kind": "memory", "scope": "demo", "category": "interest", "refs": ["person:Sam"], "changed": ["text", "category"]}),
        serde_json::json!({"type": "MemoryDeleted", "ids": ["mem_demo_06", "mem_demo_07"], "kind": "memory", "count": 2, "reason": "demo cleanup", "scope": "demo"}),
    ];
    for (i, mut ev) in demo.into_iter().enumerate() {
        ev["seq"] = serde_json::json!(i as u64 + 1);
        ev["at"] = serde_json::json!(1_796_671_200_000u64 + i as u64 * 900);
        if let Some(ev) = brain::BrainEvent::from_json(&ev) {
            s.brain.push(ev);
        }
    }
    // Fill the self card the same way a loaded identity would.
    s.identity_name = "Kiku".to_string();
    s.identity_traits = vec!["warm".to_string(), "curious".to_string(), "direct".to_string()];
    s.identity_mood = "calm · focused".to_string();
    s.identity_loaded = true;
    s.name_input = TextEdit::new(&s.identity_name);
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for (name, memories) in [
        ("Alex", ["Rust", "Piano", "Short replies", "Cycling", "Design", "Jazz"]),
        ("Sam", ["Illustration", "Synths", "Tea", "Hiking", "Podcasts", "Design"]),
        ("Mika", ["Bouldering", "Cameras", "Travel", "Board games", "Coffee", "Film"]),
        ("Robin", ["Drawing", "Books", "Iced tea", "Gardening", "Sketching", "Cinema"]),
        ("Jules", ["Cooking", "Pottery", "Espresso", "Sailing", "Photography", "Skiing"]),
        ("Noa", ["History", "Go", "Decaf", "Climbing", "Languages", "Poetry"]),
    ] {
        let person = format!("person:{name}");
        nodes.push(serde_json::json!({"id":person,"kind":"person","label":name}));
        for (i, label) in memories.iter().enumerate() {
            let id = format!("memory:{name}-{i}");
            let category = ["fact", "interest", "preference"][i % 3];
            let review = name == "Sam" && i == 2;
            nodes.push(serde_json::json!({"id":id,"kind":"memory","label":label,"category":category,
                "status":if review { "review" } else { "active" }}));
            edges.push(serde_json::json!({"from":person,"to":id,"kind":"memory"}));
        }
    }
    s.brain.apply_snapshot(&serde_json::json!({"revision":25,"nodes":nodes,"edges":edges}));
    s.brain.set_self(&s.identity_name);
    s.brain_ui.portraits.demo();
    s.brain_ui.origin = "demo";
    s.brain_ui.dev = true;
    s.tab = Tab::Brain;

}
// Exercise the installed-model selectors without a bridge, recordings or model files.
fn seed_test_center(s: &mut State) {
    s.brain_ui.dev = true;
    s.tab = Tab::TestCenter;
    s.test_center_view = TestCenterView::VoiceTest;
    s.test_status = serde_json::json!({"running":false});
    s.test_notice = "Demo models · voice testing is disabled in this preview.".into();
    for (role, labels) in [
        ("asr", &["Whisper Small", "Whisper Base"][..]),
        ("dialog", &["Qwen3.5 4B", "Qwen3.5 2B", "Qwen3.5 0.8B"][..]),
        ("tts", &["Piper", "Chatterbox"][..]),
    ] {
        for (i, label) in labels.iter().enumerate() {
            s.models.push(ModelRow {
                id:format!("demo-{role}-{i}"), label:label.to_string(), role:role.into(),
                component:true, active:i==0, installed:true, support:"supported".into(),
                ..Default::default()
            });
        }
    }
}

fn seed_call_models(s: &mut State) {
    seed_workspace(s);
    s.identity_name="Kiku".into();
    s.tab=Tab::TestCenter;
    s.test_center_view=TestCenterView::LoadedModels;
    s.joined=true;
    s.resident_models=serde_json::json!({
        "state":"paused","pipeline":"cascade","callActive":true,"pausedRoles":["tts"],"canResume":true,
        "requirements":[
            {"id":"asr-demo","label":"Parakeet Redux","role":"asr","state":"loaded"},
            {"id":"dialog-demo","label":"Qwen3.5 4B","role":"dialog","state":"loaded"},
            {"id":"tts-demo","label":"VoxCPM2","role":"tts","state":"paused"}],
        "models":[
            {"id":"asr-demo","label":"Parakeet Redux","role":"asr","device":"cpu","memorySource":"cpu","unloadable":true},
            {"id":"dialog-demo","label":"Qwen3.5 4B","role":"dialog","device":"gpu","estimateMb":3400,"unloadable":true}]
    });
}

// A populated, clearly marked workspace for layout and navigation checks only.
fn seed_moe(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Models;
    s.duplex = false;
    s.dialog_filter = DialogFilter::Moe;
    s.model_task = None;
    s.models.clear();
    let catalog: serde_json::Value = serde_json::from_str(include_str!("../../src/models/moe.json")).unwrap();
    for group in catalog.as_array().unwrap() { seed_dialog_family(s, group); }
}

fn seed_lfm3(s: &mut State) {
    seed_moe(s);
    s.dialog_filter = DialogFilter::All;
    s.models.retain(|m| m.id.starts_with("dialog-moe-lfm-8b"));
    let family: serde_json::Value = serde_json::from_str(include_str!("../../src/models/lfm3.json")).unwrap();
    seed_dialog_family(s, &family);
    for model in &mut s.models {
        model.installed = model.id.starts_with("dialog-lfm3-");
    }
}

fn seed_compact_models(s: &mut State) {
    seed_lfm3(s);
    s.dialog_filter = DialogFilter::Compact;
    let catalog: serde_json::Value = serde_json::from_str(include_str!("../../src/models/compact.json")).unwrap();
    for family in catalog.as_array().unwrap() { seed_dialog_family(s, family); }
}

fn seed_dialog_family(s: &mut State, group: &serde_json::Value) {
    for item in group["variants"].as_array().unwrap() {
        let family = group["family"].as_str().unwrap();
        let edition = item["edition"].as_str().unwrap();
        let quant = item["quantization"].as_str().unwrap();
        let bytes = item["size"].as_u64().unwrap();
        let source = item["repo"].as_str().unwrap().split('/').next().unwrap();
        s.models.push(ModelRow {
            id:item["id"].as_str().map(str::to_owned).unwrap_or_else(|| format!("{family}-{}", edition.to_lowercase())),
            label:format!("{} · {edition} · {quant}", group["title"].as_str().unwrap()),
            detail:format!("llama.cpp · {quant}"), component:true, role:"dialog".into(),
            support:"experimental".into(), runtime_ready:Some(true), pipelines:vec!["cascade".into()],
            resources:serde_json::json!({"source":source, "downloadBytes":bytes, "experts":group["experts"],
                "fullGpuMiB":item["vramEstimateMb"].as_u64().unwrap_or(bytes.div_ceil(256 << 20)*256+2048), "autoCpu":bytes>(12_u64 << 30)}),
            ..Default::default()
        });
    }
}

fn seed_workspace(s:&mut State) {
    seed_brain(s);
    seed_test_center(s);
    s.tab=Tab::Overview;
    s.models_valid=true;
    s.model_loaded=true;
    s.snap.model="Qwen3.5 4B".into();
    for m in &mut s.models {
        m.loaded=m.active && m.role!="tts";
        if m.role=="tts" {m.vram_estimate_mb=Some(0);}
    }
    s.resident_models=serde_json::json!({"state":"configured","models":[
        {"label":"Whisper Small","role":"asr"},{"label":"Qwen3.5 4B","role":"dialog"}
    ]});
    s.gpu_reading_valid=true;
    s.vram_total_gb=12.0;
    s.vram_used_gb=5.4;
    s.gpu_temp=Some(46.0);
    s.gpu_load=18.0;
    s.servers=vec![ServerRow{
        name:"Demo server".into(),members:6,
        channels:[("Lounge","Alex, Robin"),("Studio","Sam"),("Quiet room","")].into_iter().map(|(name,members)|ChannelRow{
            guild_id:"demo".into(),id:name.into(),name:name.into(),members:members.into(),
        }).collect(),
    }];
}

fn seed_vox(s: &mut State) {
    seed_voice_api(s);
    let mut models = s.tts_view["models"].as_array().cloned().unwrap_or_default();
    models.push(serde_json::json!({"id":"voxcpm2","label":"VoxCPM2","detail":"English and German · CUDA · Voice Design or reference audio",
            "available":true,"reference":true,"transcriptRequired":false,"prompt":true}));
    s.tts_view = serde_json::json!({
        "model":"voxcpm2", "voxMode":"design",
        "models":models,
        "references":[], "activeReferences":{}, "activePrompts":{"voxcpm2":"studio"},
        "promptPresets":[{"model":"voxcpm2","name":"Studio","text":"A warm, expressive voice with a relaxed conversational pace.","id":"studio"}]
    });
}

fn seed_voice_drama(s: &mut State) {
    seed_vox(s);
    s.tts_choose = true;
    s.tts_view["models"].as_array_mut().unwrap().push(serde_json::json!({
        "id":DRAMA_VOICE, "label":"Kiku Echo Studio · Drama 3", "detail":"CUDA · 40 layers · FP8 + BF16",
        "available":true, "installed":true, "runtimeReady":true, "reference":false, "prompt":false
    }));
    s.models.push(ModelRow {
        id: DRAMA_MODEL.into(), label: "Kiku Echo Studio · Drama 3".into(), role: "tts".into(),
        component: true, installed: true, runtime_ready: Some(true), support: "experimental".into(),
        ..Default::default()
    });
}

fn seed_fish_settings(s: &mut State) {
    seed_voice_drama(s);
    s.tts_choose = false;
    s.tts_view["model"] = DRAMA_VOICE.into();
    s.tts_view["fishSettings"] = serde_json::json!({
        "conversation":true, "brain":false, "sharedTextAvailable":false,
        "dialogStatus":"Qwen3 0.6B FP32 · Selected", "brainStatus":"Qwen3.5 2B Q6_K · Selected",
        "split":false, "ready":1, "prepared":1, "drives":null, "cacheDrives":["E:"]
    });
}

fn seed_fish_ssd(s: &mut State) {
    seed_fish_settings(s);
    let data = &mut s.tts_view["fishSettings"];
    data["ready"] = 0.into();
    data["prepared"] = 0.into();
    data["storage"] = serde_json::json!({"state":"ready","offers":[{"letter":"E","freeGiB":156}]});
}

fn seed_voice_s2(s: &mut State) {
    seed_voice_drama(s);
    s.tts_view["models"].as_array_mut().unwrap().push(serde_json::json!({
        "id":S2_VOICE, "label":"Kiku Wave Pro · S2-Pro", "detail":"CUDA · 36 + 4 layers · FP16 + BF16 DAC",
        "available":false, "installed":false, "runtimeReady":true, "reference":false, "prompt":false,
        "downloadId":S2_MODEL
    }));
    s.models.push(ModelRow {
        id: S2_MODEL.into(), label: "Kiku Wave Pro · S2-Pro".into(), role: "tts".into(),
        component: true, installed: false, runtime_ready: Some(true), support: "experimental".into(),
        ..Default::default()
    });
}

fn seed_voice_api(s: &mut State) {
    seed_workspace(s);
    s.identity_name = "Kiku".into();
    s.tab = Tab::Voices;
    s.tts_view = serde_json::json!({
        "model":"api-fish","models":[
            {"id":"api-fish","label":"Fish Audio API","available":true,
                "detail":"s2-pro · Online · English and German",
                "api":{"models":["s2-pro","drama-3","s2.1-pro","s3-pro","s3-pro-free"],
                    "model":"s2-pro","voice":"demo-studio","keyName":"KIKU_FISH_API_KEY","configured":true}},
            {"id":"api-openrouter","label":"OpenRouter API","available":false,
                "detail":"Online · Languages vary by voice",
                "api":{"models":["google/gemini-2.5-flash-tts"],"model":"google/gemini-2.5-flash-tts","voice":"","keyName":"KIKU_OPENROUTER_API_KEY","configured":false}},
            {"id":"api-elevenlabs","label":"ElevenLabs API","available":false,
                "detail":"eleven_flash_v2_5 · Online · English and German",
                "api":{"models":["eleven_flash_v2_5","eleven_multilingual_v2","eleven_turbo_v2_5"],
                    "model":"eleven_flash_v2_5","voice":"","keyName":"KIKU_ELEVENLABS_API_KEY","configured":false}},
            {"id":"amy","label":"Amy","available":true,"detail":"English (US) · Piper · female"}
        ]
    });
    speech_api::sync(s);
    speech_api::preview(s);
}

// HARU_WINDOW=800x480 lets a resize be checked headlessly.
fn window_size() -> (f32, f32) {
    let raw = std::env::var("HARU_WINDOW").unwrap_or_default();
    let mut it = raw.split('x');
    match (it.next().and_then(|w| w.parse().ok()), it.next().and_then(|h| h.parse().ok())) {
        (Some(w), Some(h)) => (w, h),
        _ => (1100.0, 720.0),
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--local-audio") => return local_audio::worker(&args.next().unwrap_or_default(),&args.next().unwrap_or_else(||"default".into())),
        Some("--list-local-inputs") => {
            println!("{}", serde_json::json!(local_audio::inputs()));
            return;
        }
        _ => {}
    }
    discord_bot::prepare_directory();
    #[cfg(windows)]
    rune::set_app_icon_resource(1);
    let spec = AppSpec::<State> {
        poll: Some(poll),
        scenes: &[
            ("call", |s| { s.tab = Tab::Call; s.joined = true; }),
            ("cascade", |s| { s.duplex = false; s.tab = Tab::Models; }),
            ("brain", |s| s.tab = Tab::Brain),
            ("overview", |s| s.tab = Tab::Overview),
            ("models", |s| s.tab = Tab::Models),
            ("kiku-lab", |s| kiku_lab::preview(s,false)),
            ("kiku-lab-voice", |s| kiku_lab::preview(s,true)),
            ("test-center", |s| s.tab = Tab::TestCenter),
            ("personality", |s| s.tab = Tab::Personality),
            ("persona-preview", persona::preview),
            ("conversation-api", conversation::preview),
            ("task-picker", model_tasks::preview_picker),
            ("model-tasks", model_tasks::preview),
            ("model-missing", model_tasks::preview_missing),
            ("model-dialog", |s| {
                conversation_rating::qwen_preview(s);
                s.models.push(ModelRow {id:"brain-qwen35-2b-q6".into(), role:"brain".into(),
                    label:"Qwen3.5 2B · Q6_K".into(), active:true, installed:true, component:true, ..Default::default()});
                s.model_task = Some(model_tasks::Task::Conversation);
                let label = s.models.iter().find(|m| m.active && m.role=="dialog").map(|m| &m.label);
                s.model_routing = serde_json::json!({"tools":true,"brain":false,"brainManaged":true,
                    "target":{"key":"local:demo","label":label}});
            }),
            ("model-shared", model_tasks::preview_shared),
            ("logs", |s| s.tab = Tab::Logs),
            ("brain-panel", |s| { s.tab = Tab::Brain; s.brain_ui.panel = Some(brain_ui::Panel::Controls); }),
            ("brain-filter", |s| { s.tab = Tab::Brain; s.brain_ui.panel = Some(brain_ui::Panel::Filter); }),
            ("brain-inspector", |s| { s.tab = Tab::Brain; s.brain_ui.inspector_open = true; }),
            ("brain-activity", |s| { s.tab = Tab::Brain; s.brain_ui.drawer = true; }),
            ("brain-rich", seed_brain),
            ("brain-folders", seed_folders),
            ("brain-vocabulary", brain_ui::preview_vocabulary),
            ("brain-queue", brain_ui::preview_queue),
            ("brain-live", brain_ui::preview_live),
            ("brain-live-mono", brain_ui::preview_live),
            ("brain-folder-detail", |s| {
                seed_folders(s);
                s.brain_ui.level=brain_ui::FocusLevel::Folder("person:Alex".into(),vec!["folder:Projects".into(),"folder:Kiku".into()]);
                s.brain_ui.level_pending=true;
                s.brain_ui.view.subgraph_fade=1.0;
            }),
            ("brain-details", |s| { seed_brain(s); s.brain_ui.inspector_open = true; }),
            ("studio", |s| { seed_brain(s); s.tab = Tab::Overview; }),
            ("appearance", |s| { seed_brain(s); s.tab = Tab::Settings; }),
            ("moderation", moderation::seed),
            ("moderation-permissions", moderation::seed_permissions),
            ("integrations", integrations::seed),
            ("waifu", |s| { seed_workspace(s); s.tab = Tab::Waifu; }),
            ("test-preview", seed_test_center),
            ("call-models", seed_call_models),
            ("workspace-preview", seed_workspace),
            ("local-call", local_call::preview),
            ("update-preview", updates::preview),
            ("discord-call", |s| {seed_workspace(s); s.tab=Tab::Call;}),
            ("model-advisor", recommendations::seed),
            ("advisor-filters", |s| { recommendations::seed(s); s.advisor.filters = true; }),
            ("voice-design", seed_vox),
            ("api-keys", api_keys::preview),
            ("channel-debug",channel_debug::preview),
            ("voice-api", seed_voice_api),
            ("dialog-ratings", conversation_rating::preview),
            ("qwen35-editions", conversation_rating::qwen_preview),
            ("lab-routing", voice_roles::preview),
            ("compact-models", seed_compact_models),
            ("lfm3-models", seed_lfm3),
            ("moe-models", |s| {
                seed_moe(s);
                for (family, edition) in [("dialog-moe-lfm-8b", "unsloth"), ("dialog-moe-gemma-26b", "abliterated")] {
                    s.model_choices.insert(family.into(), format!("{family}-{edition}"));
                }
            }),
            ("voice-openrouter", speech_api::preview_router),
            ("voice-drama", seed_voice_drama),
            ("voice-fish-settings", seed_fish_settings),
            ("voice-fish-ssd", seed_fish_ssd),
            ("voice-s2-pro", seed_voice_s2),
            ("voice-reference", |s| { seed_vox(s); s.tts_reference_editor = Some(true); }),
            ("discord-setup", |s| { local_call::preview(s); s.tab=Tab::Overview; discord_bot::open(s); }),
            ("discord-later", |s| { seed_workspace(s); discord_bot::later(s); }),
            ("discord-connection", |s| {
                seed_workspace(s);
                s.tab = Tab::Settings;
                s.settings_section = SettingsSection::Connection;
                s.discord.has_token = true;
                s.discord.ready = true;
                s.discord.managed = true;
                s.discord.status = "Online".into();
            }),
            ("brain-person", |s| {
                seed_brain(s);
                s.brain_ui.level = brain_ui::FocusLevel::Person("person:Alex".to_string());
                s.brain_ui.level_pending = true;
                // The scene shows the level fully entered (no entry fade).
                s.brain_ui.view.subgraph_fade = 1.0;
            }),
            ("settings", |s| s.tab = Tab::Settings),
            ("voices", |s| s.tab = Tab::Voices),
        ],
        ..AppSpec::new("Kiku Studio", window_size(), initial, view)
    };
    // Managed hosts can defer shutdown while a call or job is in progress.
    let app = rune::App::new(spec);
    #[cfg(windows)]
    let app = app.titlebar(rune::Titlebar::new(58.0));
    app
        .on_close(|st: &mut State, _: &mut Tx| {
            st.waifu.close();
            st.lab.save_changes();
            if !st.brain_ui.dev { discord_bot::close(st); }
        })
        .run();
}

#[cfg(test)]
mod status_tests {
    use super::*;

    #[test]
    fn info_tooltip_is_anchored_and_dismisses_without_moving_content() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            col().size(600.0, 400.0)
                .child(model_group(s, "Embeddings", "Embedding model", &ICON_EMBED, &[], true, "cascade", 1))
                .child(el().key("after-group").size(30.0, 20.0))
                .child(model_info_tooltip(s))
        }
        let mut rt = rune::Runtime::new(State::default(), scene, (600.0, 400.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        let trigger = rt.presented("model-info-Embeddings").unwrap().0;
        let following = rt.presented("after-group").unwrap().0;
        let (x, y) = (trigger[0] + trigger[2] * 0.5, trigger[1] + trigger[3] * 0.5);
        rt.pointer_down(x, y); rt.pointer_up(x, y); rt.frame(0.1);
        let tip = rt.presented("model-info-tooltip").expect("tooltip shown").0;
        assert_eq!(rt.presented("after-group").unwrap().0, following);
        assert!(tip[1] >= trigger[1] + trigger[3]);
        rt.pointer_down(590.0, 380.0); rt.pointer_up(590.0, 380.0); rt.frame(0.2);
        assert!(rt.state.model_group_info.is_none());
        assert!(rt.presented("model-info-tooltip").is_none());
        rt.pointer_down(x, y); rt.pointer_up(x, y); rt.frame(0.1);
        assert!(rt.presented("model-info-tooltip").is_some());
        rt.pointer_down(x, y); rt.pointer_up(x, y); rt.frame(0.1);
        assert!(rt.state.model_group_info.is_none());
        assert!(rt.presented("model-info-tooltip").is_none());
    }

    #[test]
    fn selected_model_is_not_reported_running_after_unload() {
        let mut model = ModelRow { id: "model".into(), label: "Model".into(), detail: String::new(),
            active: true, loaded: false, installed: true, runtime_ready: None, pipelines: Vec::new(), component: false,
            role: String::new(), path: String::new(), support: String::new(), support_reason: String::new(), configuration_issue: String::new(), ..Default::default() };
        assert_eq!(model_status(&model), ("SELECTED", false));
        model.loaded = true;
        assert_eq!(model_status(&model), ("LOADED", true));
        model.loaded = false;
        model.runtime_ready = Some(false);
        assert_eq!(model_status(&model), ("RUNTIME MISSING", false));
        model.installed = false;
        assert_eq!(model_status(&model), ("MISSING", false));
    }

    #[test]
    fn missing_text_runtime_hint_matches_the_selected_backend() {
        assert_eq!(text_runtime_hint("auto"), text_runtime_hint("cpu"));
        assert!(text_runtime_hint("cpu").contains(r".\setup\install-nerve-dialog.ps1"));
        assert!(text_runtime_hint("vulkan").contains("install-llama-vulkan.ps1"));
        assert!(text_runtime_hint("cuda").contains("CUDA build"));
    }

    fn variant(id: &str, active: bool, installed: bool) -> ModelRow {
        ModelRow { id:id.into(), label:id.into(), detail:String::new(), active, loaded:false, installed,
            runtime_ready:None, pipelines:Vec::new(), component:true, role:"dialog".into(), path:String::new(),
            support:"experimental".into(), support_reason:String::new(), configuration_issue:String::new(), ..Default::default() }
    }

    #[test]
    fn family_options_are_actual_ids_and_select_their_own_status() {
        let q6 = variant("dialog-qwen35-4b-q6", true, true);
        let q8 = variant("dialog-qwen35-4b-q8", false, false);
        let heretic = variant("dialog-qwen35-heretic", false, true);
        let members = vec![(&q6,"Q6".into()),(&q8,"Q8".into()),(&heretic,"Heretic".into())];
        let mut state = State::default();
        assert_eq!(chosen_model(&state,"family",&members).id,q6.id);
        state.model_choices.insert("family".into(),heretic.id.clone());
        assert_eq!(chosen_model(&state,"family",&members).id,heretic.id);
        state.model_choices.insert("family".into(),q8.id.clone());
        assert_eq!(chosen_model(&state,"family",&members).id,q8.id);
        assert_eq!(model_status(chosen_model(&state,"family",&members)),("MISSING",false));
        state.model_choices.insert("family".into(),"nonexistent".into());
        assert_eq!(chosen_model(&state,"family",&members).id,q6.id);
        assert_eq!(model_family(&q6.id).unwrap().0,model_family(&heretic.id).unwrap().0);
        assert_eq!(model_family("dialog-qwen35-9b-q4").unwrap().0, model_family("dialog-qwen35-9b-heretic-q4").unwrap().0);
        assert_ne!(model_family("brain-qwen35-2b-q8").unwrap().2,model_family("brain-qwen35-2b-q8-unsloth").unwrap().2);
        assert!(model_family("tts-qwen-design").is_none());
    }

    #[test]
    fn test_studio_respects_selection_and_installed_runtime() {
        let mut s = State::default();
        let mut first = variant("dialog-first", true, true);
        let mut second = variant("dialog-second", false, true);
        first.role = "dialog".into(); second.role = "dialog".into();
        s.models = vec![first, second];
        assert_eq!(test_selected(&s, 1).unwrap().id, "dialog-first");
        s.test_choices.insert("dialog".into(), "dialog-second".into());
        assert_eq!(test_selected(&s, 1).unwrap().id, "dialog-second");
        s.models[1].runtime_ready = Some(false);
        assert_eq!(test_selected(&s, 1).unwrap().id, "dialog-first");
    }

    #[test]
    fn connected_model_controls_fit_and_offer_resume_for_a_paused_stage() {
        fn scene(s: &State, _: &mut Cx<State>) -> El { col().w_full().child(resident_card(s)) }
        for width in [420.0, 1180.0] {
            let mut s=State::default();
            seed_call_models(&mut s);
            let mut rt=rune::Runtime::new(s,scene,(width,1100.0),rune::Env::new(true,1.0));
            rt.frame(0.0);
            for key in ["unload-resident-asr-demo","unload-resident-dialog-demo","resume-call-models"] {
                let rect=rt.presented(key).unwrap_or_else(||panic!("missing {key}")).0;
                assert!(rect[0]>=0.0 && rect[0]+rect[2]<=width+1.0,"{key} at {width}: {rect:?}");
            }
            rt.update(|st,_|st.joined=false);
            rt.frame(0.1);
            rt.frame(1.0);
            assert!(rt.presented("resume-call-models").is_none());
        }
    }

    #[test]
    fn empty_recommendation_preserves_reason_and_actual_vram_field() {
        let rec = parse_recommend(&serde_json::json!({"models":[],"why":"Not enough VRAM", "vramEstimateMb":123}), "cascade").unwrap();
        assert!(rec.models.is_empty());
        assert_eq!(rec.reason, "Not enough VRAM");
        assert_eq!(rec.vram_mb, Some(123));
    }

    #[test]
    fn settings_navigation_and_join_shortcut_reach_their_controls() {
        let mut s = State::default();
        s.brain_ui.dev = true;
        s.tab = Tab::Settings;
        let mut rt = rune::Runtime::new(s, view, (1100.0, 900.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("tint-field").is_some());
        assert!(rt.presented("target-user").is_none());
        assert!(rt.presented("settings-Moderation").is_none());
        for (i, (key, control)) in [
            ("settings-Runtime", "dialog-backend"),
            ("settings-Voice", "asr-sidecar"),
            ("settings-Connection", "listen-all"),
            ("settings-Appearance", "animations"),
        ].iter().enumerate() {
            let [x, y, w, h] = rt.presented(key).unwrap().0;
            rt.pointer_down(x + w * 0.5, y + h * 0.5);
            rt.pointer_up(x + w * 0.5, y + h * 0.5);
            rt.frame(i as f64 + 0.1);
            rt.frame(i as f64 + 0.8);
            assert!(rt.presented(control).is_some(), "{control}");
        }
        rt.update(|st, _| join_user(st));
        rt.frame(5.0);
        assert!(rt.presented("target-user").is_some());
    }

    #[test]
    fn workspace_pages_keep_catalog_tests_and_loaded_models_separate() {
        fn scene(s: &State, cx: &mut Cx<State>) -> El { content(s, false, cx) }
        let s = State::default();
        let mut rt = rune::Runtime::new(s, scene, (1100.0,1600.0), rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("model-library-card").is_none());
        assert!(rt.presented("voice-speed-card").is_none());
        assert!(rt.presented("overview-loaded-models").is_some());
        rt.update(|st, _| st.tab = Tab::Models); rt.frame(0.1);
        assert!(rt.presented("model-library-card").is_some());
        assert!(rt.presented("voice-speed-card").is_none());
        assert!(rt.presented("loaded-models-card").is_none());
        rt.update(|st, _| { st.tab = Tab::TestCenter; st.test_center_view = TestCenterView::VoiceTest; }); rt.frame(0.1);
        assert!(rt.presented("voice-speed-card").is_some());
        assert!(rt.presented("loaded-models-card").is_none());
        rt.update(|st, _| st.test_center_view = TestCenterView::LoadedModels); rt.frame(0.1);
        assert!(rt.presented("loaded-models-card").is_some());
        assert!(rt.presented("voice-speed-card").is_none());
    }

    #[test]
    fn audio_pickers_allow_any_suffix_and_preserve_selection_on_cancel() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            let card = if s.tab == Tab::Voices { tts_card(s) } else { test_studio_card(s) };
            col().w_full().child(card)
        }
        for width in [340.0, 900.0] {
            for (key, title) in [("tts-add-reference", "Add reference audio"), ("test-wav", "Choose test audio")] {
                let mut s = State::default();
                if key == "tts-add-reference" {
                    seed_vox(&mut s);
                    s.tts_reference_editor = Some(true);
                } else {
                    seed_test_center(&mut s);
                }
                s.animations = width > 400.0;
                let mut rt = rune::Runtime::new(s, scene, (width, 1200.0), rune::Env::new(true, 1.0));
                rt.frame(0.0);
                let open = |rt: &mut rune::Runtime<State>, time| {
                    let [x, y, w, h] = rt.presented(key).expect(key).0;
                    assert!(x >= 0.0 && x + w <= width + 1.0, "{key} at {width}");
                    rt.pointer_down(x + w * 0.5, y + h * 0.5);
                    rt.pointer_up(x + w * 0.5, y + h * 0.5);
                    rt.frame(time);
                    let (_, options) = rt.file_dialog().expect(key);
                    assert_eq!(options.title, title);
                    assert!(options.filters.is_empty());
                    assert!(!options.add_to_recent);
                };
                open(&mut rt, 0.2);
                if key == "test-wav" {
                    for (i, path) in [r"C:\Kiku demo\Stimme.Über.WMA", r"C:\Kiku demo\音声"].iter().enumerate() {
                        rt.resolve_file_dialog(Some((*path).into())).unwrap();
                        rt.frame(0.4 + i as f64);
                        assert_eq!(rt.state.test_audio_path, *path);
                        open(&mut rt, 0.6 + i as f64);
                    }
                }
                let previous = rt.state.test_audio_path.clone();
                rt.resolve_file_dialog(None).unwrap();
                assert_eq!(rt.state.test_audio_path, previous);
                assert!(rt.state.tts_save.is_none());
            }
        }
    }

    #[test]
    fn voice_and_test_actions_keep_compact_width() {
        fn test_scene(s: &State, _: &mut Cx<State>) -> El { col().size(900.0,1000.0).child(test_studio_card(s)) }
        fn voice_scene(s: &State, _: &mut Cx<State>) -> El { col().size(900.0,1000.0).child(tts_card(s)) }
        let mut s = State::default();
        s.test_status = serde_json::json!({"running":false});
        for (id, role) in [("asr-test", "asr"), ("dialog-test", "dialog"), ("tts-test", "tts")] {
            let mut m = variant(id, true, true); m.role = role.into(); s.models.push(m);
        }
        let mut rt = rune::Runtime::new(s, test_scene, (900.0,1000.0), rune::Env::new(true,1.0));
        rt.frame(0.0);
        let run = rt.presented("test-run").expect("test action").0;
        assert!(run[2] < 240.0, "test action unexpectedly wide: {run:?}");
        let mut s = State::default();
        s.tts_view = serde_json::json!({"model":"moss", "models":[{"id":"moss","label":"MOSS","reference":true,"transcriptRequired":false,"available":true}], "references":[]});
        let mut rt = rune::Runtime::new(s, voice_scene, (900.0,1000.0), rune::Env::new(true,1.0));
        rt.frame(0.0);
        let choose = rt.presented("voices-choose").expect("choose action").0;
        let add = rt.presented("tts-add-reference").expect("reference action").0;
        assert!(choose[2] < 260.0, "voice chooser unexpectedly wide: {choose:?}");
        assert!(add[2] < 240.0, "reference action unexpectedly wide: {add:?}");
    }

    fn press_edition(rt: &mut rune::Runtime<State>, key: &str, time: f64) {
        let [x,y,w,h] = rt.presented(key).expect(key).0;
        rt.pointer_move(x+w/2.0,y+h/2.0);
        rt.pointer_down(x+w/2.0,y+h/2.0);
        rt.pointer_up(x+w/2.0,y+h/2.0);
        rt.frame(time);
        rt.frame(time+0.5);
    }

    #[test]
    fn compact_dialog_cards_expose_only_listed_choices_and_keep_legacy_q8() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            let refs: Vec<_> = s.models.iter().collect();
            col().size(850.0,1300.0).child(model_group(s,"Conversation","Text model",&ICON_MODELS,&refs,true,"cascade",2))
        }
        let mut s = State::default();
        seed_compact_models(&mut s);
        let mut ids = Vec::new();
        for m in &s.models {
            let (family, title, edition) = model_family(&m.id).unwrap();
            if !compact_dialog_family(family) { continue; }
            assert!(m.label.starts_with(&format!("{title} · {edition} · ")));
            ids.push(m.id.clone());
        }
        assert_eq!(ids.len(), 12);
        s.models.reverse();
        let mut rt = rune::Runtime::new(s,scene,(850.0,1300.0),rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("variant-dialog-moe-lfm-8b-original").is_none());
        assert!(rt.presented("variant-dialog-minicpm5-2b-unsloth").is_none());
        for (index, id) in ids.iter().enumerate() {
            press_edition(&mut rt, &format!("variant-{id}"), index as f64 + 1.0);
            let action = if id.starts_with("dialog-lfm3-") { "use" } else { "download" };
            assert!(rt.presented(&format!("model-{action}-{id}")).is_some(), "{id}");
        }
        press_edition(&mut rt, "variant-dialog-ministral3-3b-abliterated", 13.0);
        press_edition(&mut rt, "dialog-moe", 14.0);
        assert!(rt.presented("variant-dialog-moe-lfm-8b-original").is_some());
        assert!(rt.presented("variant-dialog-ministral3-3b").is_none());
        press_edition(&mut rt, "dialog-compact", 15.0);
        assert!(rt.presented("model-download-dialog-ministral3-3b-abliterated").is_some());
    }

    #[test]
    fn lfm3_editions_select_separate_files_and_stay_out_of_the_moe_filter() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            let refs: Vec<_> = s.models.iter().collect();
            col().size(340.0,1100.0).child(model_group(s,"Conversation","Text model",&ICON_MODELS,&refs,true,"cascade",1))
        }
        let mut s = State::default();
        seed_lfm3(&mut s);
        let mut count = 0;
        for m in s.models.iter_mut().filter(|m| m.id.starts_with("dialog-lfm3-")) {
            let (family, title, edition) = model_family(&m.id).unwrap();
            assert!(m.label.starts_with(&format!("{title} · {edition} · ")));
            assert_eq!(m.id,format!("{family}-{}",edition.to_lowercase()));
            m.installed = edition != "Uncensored";
            count += 1;
        }
        assert_eq!(count, 3);
        s.models.reverse();
        let mut rt = rune::Runtime::new(s,scene,(340.0,1100.0),rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("model-use-dialog-lfm3-1.7b-original").is_some());
        press_edition(&mut rt, "variant-dialog-lfm3-1.7b-abliterated", 1.0);
        assert!(rt.presented("model-use-dialog-lfm3-1.7b-abliterated").is_some());
        press_edition(&mut rt, "variant-dialog-lfm3-1.7b-uncensored", 2.0);
        assert!(rt.presented("model-download-dialog-lfm3-1.7b-uncensored").is_some());
        press_edition(&mut rt, "dialog-moe", 3.0);
        assert!(rt.presented("variant-dialog-lfm3-1.7b-uncensored").is_none());
        assert!(rt.presented("variant-dialog-moe-lfm-8b-original").is_some());
    }

    #[test]
    fn moe_filter_and_edition_switch_target_only_the_chosen_download() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            let refs: Vec<_> = s.models.iter().collect();
            col().size(900.0,1400.0).child(model_group(s,"Conversation","Text model",&ICON_MODELS,&refs,true,"cascade",3))
        }
        let mut s = State::default();
        seed_moe(&mut s);
        assert_eq!(s.models.len(), 15);
        for m in &s.models {
            let (key,title,edition) = model_family(&m.id).unwrap();
            assert!(m.label.starts_with(&format!("{title} · {edition} · ")));
            assert_eq!(m.id,format!("{key}-{}",edition.to_lowercase()));
            assert!(can_download(m));
        }
        s.models.reverse();
        s.models.push(variant("dialog-other",true,true));
        let mut rt = rune::Runtime::new(s,scene,(900.0,1400.0),rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("cascade-dialog-other").is_none());
        assert!(rt.presented("model-download-dialog-moe-lfm-8b-original").is_some());
        press_edition(&mut rt, "variant-dialog-moe-lfm-8b-unsloth", 1.0);
        assert!(rt.presented("model-download-dialog-moe-lfm-8b-original").is_none());
        assert!(rt.presented("model-download-dialog-moe-lfm-8b-unsloth").is_some());
        press_edition(&mut rt, "variant-dialog-moe-lfm-8b-abliterated", 2.0);
        assert!(rt.presented("model-download-dialog-moe-lfm-8b-abliterated").is_some());
        press_edition(&mut rt, "dialog-all", 3.0);
        assert!(rt.presented("cascade-dialog-other").is_some());
    }

    #[test]
    fn more_models_is_compact_and_reveals_remaining_cards() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            let refs: Vec<_> = s.models.iter().collect();
            col().size(900.0,1400.0).child(model_group(s, "Conversation", "Text model", &ICON_MODELS, &refs, true, "cascade", 1))
        }
        let mut s = State::default();
        for i in 0..8 { s.models.push(variant(&format!("dialog-example-{i}"), false, false)); }
        let mut rt = rune::Runtime::new(s, scene, (900.0,1400.0), rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("cascade-dialog-example-7").is_none());
        let button = rt.presented("model-more-Conversation").expect("more action").0;
        assert!(button[2] < 240.0, "more action unexpectedly wide: {button:?}");
        let (x,y) = (button[0] + button[2] * 0.5, button[1] + button[3] * 0.5);
        rt.pointer_down(x,y); rt.pointer_up(x,y); rt.frame(0.1);
        assert!(rt.presented("cascade-dialog-example-7").is_some());
    }

    #[test]
    fn speech_api_chooser_separates_local_models_and_does_not_activate_on_edit() {
        fn scene(s: &State, _: &mut Cx<State>) -> El { col().w_full().child(tts_card(s)) }
        for width in [340.0, 900.0] {
            let mut s = State::default();
            seed_voice_api(&mut s);
            s.animations = false;
            let mut rt = rune::Runtime::new(s, scene, (width,1050.0), rune::Env::new(true,1.0));
            rt.frame(0.0);
            for name in ["tts-edit-api-openrouter","tts-api-search","tts-api-fetch","tts-api-pick-demo-river","tts-api-notice","tts-api-voice","tts-api-use","tts-api-model-drama-3","tts-edit-api-elevenlabs"] {
                let [x,_,w,_] = rt.presented(name).expect(name).0;
                assert!(x >= 0.0 && x+w <= width + 1.0,"{name} extends outside {width}");
            }
            assert!(rt.presented("tts-add-reference").is_none());
            assert!(rt.presented("tts-download-api-fish").is_none());
            if width>800. {
                rt.click("tts-api-pick-demo-river");
                rt.frame(0.05);
                assert!(speech_api::draft_matches(&rt.state,"demo-river"));
                assert_eq!(rt.state.tts_view["models"][0]["api"]["voice"],"demo-studio");
            }
            let [x,y,w,h] = rt.presented("tts-edit-api-elevenlabs").unwrap().0;
            rt.pointer_down(x+w/2.0,y+h/2.0);
            rt.pointer_up(x+w/2.0,y+h/2.0);
            rt.frame(0.1);
            rt.frame(0.5);
            assert_eq!(rt.state.tts_edit_model,"api-elevenlabs");
            assert_eq!(rt.state.tts_view["model"],"api-fish");
            assert!(rt.presented("tts-api-model-eleven_flash_v2_5").is_some());
            assert!(rt.presented("tts-api-model-drama-3").is_none());
            rt.update(|st,_| st.tts_choose = true);
            rt.frame(0.6);
            rt.frame(1.0);
            assert!(rt.presented("tts-use-amy").is_some());
            assert!(rt.presented("tts-use-api-fish").is_none());
            assert!(rt.presented("tts-api-use").is_none());
        }
    }

    #[test]
    fn local_drama_is_opt_in_and_separate_from_fish_api() {
        fn scene(s: &State, _: &mut Cx<State>) -> El { col().w_full().child(tts_card(s)) }
        for width in [340.0, 900.0] {
            let mut s = State::default();
            seed_voice_drama(&mut s);
            s.animations = false;
            let mut rt = rune::Runtime::new(s, scene, (width, 1200.0), rune::Env::new(true, 1.0));
            rt.frame(0.0);
            assert_eq!(rt.state.tts_view["model"], "voxcpm2");
            for key in ["tts-use-drama-3", "tts-drama-notice", "tts-edit-api-fish"] {
                let [x, _, w, h] = rt.presented(key).expect(key).0;
                assert!(x >= 0.0 && x + w <= width + 1.0 && h > 0.0, "{key} at {width}");
            }
            if width < 400.0 {
                assert!(rt.presented("tts-drama-notice").unwrap().0[3] > 24.0, "VRAM warning must wrap");
            }
            assert!(rt.presented("tts-drama-setup").is_none());
            assert!(rt.presented("tts-edit-drama-3").is_none());
            assert!(rt.presented("tts-api-model-drama-3").is_none());
            rt.update(|st, _| {
                st.tts_view["model"] = DRAMA_VOICE.into();
                st.tts_choose = false;
            });
            rt.frame(0.1);
            rt.frame(0.5);
            assert!(rt.presented("tts-drama-plain").is_some());
            for key in ["tts-use-drama-3", "tts-api-voice", "tts-add-reference", "tts-prompt-text"] {
                assert!(rt.presented(key).is_none(), "{key}");
            }
            let [x,y,w,h] = rt.presented("tts-edit-api-fish").unwrap().0;
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            rt.frame(0.6);
            rt.frame(1.0);
            assert_eq!(rt.state.tts_view["model"], DRAMA_VOICE);
            assert!(rt.presented("tts-api-model-drama-3").is_some());
            assert!(rt.presented("tts-drama-notice").is_none());
        }
    }

    #[test]
    fn fish_settings_show_separate_roles_and_storage_only_for_drama() {
        fn scene(s: &State, _: &mut Cx<State>) -> El { col().w_full().child(tts_card(s)) }
        for width in [340.0, 900.0] {
            let mut s = State::default();
            seed_fish_settings(&mut s);
            s.animations = false;
            let mut rt = rune::Runtime::new(s, scene, (width, 1600.0), rune::Env::new(true, 1.0));
            rt.frame(0.0);
            for key in ["fish-split-0", "fish-split-1", "fish-storage-status", "fish-brain-0",
                        "fish-brain-1", "fish-conversation-0", "fish-conversation-1", "fish-brain-status"] {
                let [x, _, w, h] = rt.presented(key).expect(key).0;
                assert!(x >= 0.0 && x + w <= width + 1.0 && h > 0.0, "{key} at {width}");
            }
            rt.update(|st,_| seed_fish_ssd(st));
            rt.frame(0.1);
            rt.frame(0.5);
            for key in ["fish-storage-prepare-E", "fish-storage-later-"] {
                let [x, _, w, h] = rt.presented(key).expect(key).0;
                assert!(x >= 0.0 && x + w <= width + 1.0 && h > 0.0, "{key} at {width}");
            }
            assert!(rt.presented("fish-split-1").is_none());
            rt.update(|st,_| {
                st.tts_view["model"] = S2_VOICE.into();
                st.tts_view["models"].as_array_mut().unwrap().push(serde_json::json!({
                    "id":S2_VOICE, "available":true, "label":"S2-Pro"
                }));
            });
            rt.frame(0.6);
            rt.frame(1.0);
            assert!(rt.presented("fish-brain-status").is_some());
            assert!(rt.presented("fish-storage-status").is_none());
        }
    }

    #[test]
    fn local_drama_distinguishes_download_runtime_and_ready() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            let m = s.models.last().unwrap();
            col().w_full().child(tts_card(s)).child(model_tile(s, m, &m.label, el(), true, "cascade"))
        }
        for (installed, runtime) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut s = State::default();
            seed_voice_drama(&mut s);
            let m = s.models.last_mut().unwrap();
            m.installed = installed;
            m.runtime_ready = Some(runtime);
            let ready = installed && runtime;
            assert_eq!(can_download(m), !installed);
            assert_eq!(test_eligible(m, 3), ready);
            let voice = s.tts_view["models"].as_array_mut().unwrap().last_mut().unwrap();
            voice["installed"] = installed.into();
            voice["runtimeReady"] = runtime.into();
            voice["available"] = ready.into();
            voice["downloadId"] = DRAMA_MODEL.into();
            let mut rt = rune::Runtime::new(s, scene, (340.0, 1400.0), rune::Env::new(true, 1.0));
            rt.frame(0.0);
            assert_eq!(rt.presented("tts-download-drama-3").is_some(), !installed);
            assert_eq!(rt.presented("model-download-tts-drama-3").is_some(), !installed);
            assert_eq!(rt.presented("tts-drama-setup").is_some(), !ready);
            assert_eq!(rt.presented("model-drama-setup").is_some(), !ready);
            assert_eq!(rt.presented("tts-use-drama-3").is_some(), ready);
            assert!(rt.presented("model-drama-notice").is_some());
            assert!(rt.presented("model-api-tts-drama-3").is_none());
        }
    }

    #[test]
    fn local_s2_separates_ram_and_ssd_offload_and_does_not_send_tests_to_the_api() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            col().w_full().child(tts_card(s))
                .child(model_tile(s,s.models.last().unwrap(),"S2-Pro",el(),true,"cascade"))
        }
        for width in [340.0, 900.0] {
            let mut s = State::default();
            seed_voice_s2(&mut s);
            s.animations = false;
            let mut rt = rune::Runtime::new(s, scene, (width, 2200.0), rune::Env::new(true,1.0));
            rt.frame(0.0);
            for name in ["tts-download-s2-pro","model-download-tts-s2-pro","tts-drama-placement","tts-s2-placement","model-s2-placement"] {
                let [x,_,w,h] = rt.presented(name).expect(name).0;
                assert!(x>=0.0 && x+w<=width+1.0 && h>0.0, "{name} at {width}");
            }
            assert!(rt.presented("tts-api-model-s2-pro").is_none());
            assert!(rt.presented("tts-use-s2-pro").is_none());
            rt.update(|st,_| {
                st.models.last_mut().unwrap().external = true;
                st.tts_view["models"].as_array_mut().unwrap().last_mut().unwrap()["external"] = true.into();
            });
            rt.frame(0.2);
            rt.frame(0.6);
            for id in ["tts-download-s2-pro","model-download-tts-s2-pro","tts-use-s2-pro"] {
                assert!(rt.presented(id).is_none());
            }
            rt.update(|st,_| {
                st.models.last_mut().unwrap().installed = true;
                let voice=st.tts_view["models"].as_array_mut().unwrap().last_mut().unwrap();
                voice["installed"] = true.into();
                voice["available"] = true.into();
            });
            rt.frame(0.8);
            rt.frame(1.0);
            assert!(rt.presented("tts-use-s2-pro").is_some());
            assert_eq!(rt.state.tts_view["model"],"voxcpm2");
            rt.update(|st,_| { st.test_choices.insert("tts".into(), S2_MODEL.into()); });
            assert_eq!(test_selected(&rt.state,3).unwrap().id,S2_MODEL);
            rt.update(|st,_| st.models.last_mut().unwrap().runtime_ready=Some(false));
            assert!(test_selected(&rt.state,3).is_none());
        }
    }

    #[test]
    fn test_center_warns_before_running_local_drama() {
        fn scene(s: &State, _: &mut Cx<State>) -> El { col().w_full().child(test_studio_card(s)) }
        let mut s = State::default();
        seed_test_center(&mut s);
        let current = s.models.iter_mut().find(|m| m.role == "tts" && m.active).unwrap();
        current.id = "tts-api-fish".into();
        let mut drama = variant(DRAMA_MODEL, false, true);
        drama.role = "tts".into();
        drama.runtime_ready = Some(true);
        s.models.insert(0, drama);
        assert_eq!(test_selected(&s, 3).unwrap().id, "tts-api-fish");
        s.test_choices.insert("tts".into(), DRAMA_MODEL.into());
        let mut rt = rune::Runtime::new(s, scene, (430.0, 1200.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("test-drama-notice").is_some());
        assert!(rt.presented("test-api-notice").is_none());
        rt.update(|st, _| st.models[0].runtime_ready = Some(false));
        rt.frame(0.1);
        rt.frame(0.5);
        assert!(test_selected(&rt.state, 3).is_none());
        assert!(rt.presented("test-drama-unavailable").is_some());
        assert!(rt.presented("test-run").is_none());
        assert!(rt.presented("test-api-notice").is_none());
        assert!(rt.presented("test-drama-notice").is_none());
        let [x,y,w,h] = rt.presented("test-tts").unwrap().0;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(0.6);
        assert!(rt.state.dropdown.is_some(), "Users must still be able to pick another voice");
        rt.update(|st, _| {
            st.test_choices.clear();
            for model in st.models.iter_mut().filter(|m| m.role == "tts") {
                model.active = model.id == DRAMA_MODEL;
            }
        });
        assert!(test_selected(&rt.state, 3).is_none());
    }

    #[test]
    fn api_voice_tests_have_an_explicit_notice_and_no_local_speed_test() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            col().w_full().child(model_tile(s,&s.models[2],"Voice API",el(),true,"cascade"))
                .child(test_studio_card(s))
        }
        let mut s = State::default();
        s.test_status = serde_json::json!({"running":false});
        for (id,role) in [("asr-test","asr"),("dialog-test","dialog"),("tts-api-fish","tts"),("tts-amy","tts")] {
            let mut m = variant(id, id != "tts-amy", true);
            m.role = role.into();
            s.models.push(m);
        }
        let mut rt = rune::Runtime::new(s, scene, (620.0,1200.0), rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("test-api-notice").is_some());
        assert!(rt.presented("model-speed-tts-api-fish").is_none());
        assert!(rt.presented("model-api-tts-api-fish").is_some());
        rt.update(|st,_| { st.test_choices.insert("tts".into(),"tts-amy".into()); });
        rt.frame(0.1);
        rt.frame(0.5);
        assert_eq!(test_selected(&rt.state,3).unwrap().id,"tts-amy");
        assert!(rt.presented("test-api-notice").is_none());
    }

    #[test]
    fn selected_voice_card_avoids_duplicate_selected_button_and_links_presets() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            col().size(600.0,400.0).child(model_tile(s, &s.models[0], "MOSS", el(), true, "cascade"))
        }
        let mut s = State::default();
        let mut model = variant("tts-moss", true, true); model.role = "tts".into(); s.models.push(model);
        s.tts_view = serde_json::json!({"models":[{"id":"moss","reference":true}]});
        let mut rt = rune::Runtime::new(s, scene, (600.0,400.0), rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("model-use-tts-moss").is_none());
        assert!(rt.presented("model-voice-presets-tts-moss").is_some());
        assert!(rt.presented("model-speed-tts-moss").is_some());
    }

    #[test]
    fn voice_editor_uses_each_models_real_capabilities() {
        fn scene(s: &State, _: &mut Cx<State>) -> El { col().size(800.0,700.0).child(tts_card(s)) }
        let mut s = State::default();
        s.tts_view = serde_json::json!({"model":"moss", "models":[
            {"id":"moss","label":"MOSS","reference":true,"transcriptRequired":false,"available":true},
            {"id":"zipvoice","label":"ZipVoice","reference":true,"transcriptRequired":true,"available":true},
            {"id":"qwen-design","label":"Qwen VoiceDesign","prompt":true,"available":true}
        ], "references":[], "promptPresets":[]});
        s.tts_edit_model = "moss".into();
        let mut rt = rune::Runtime::new(s, scene, (800.0,700.0), rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("tts-add-reference").is_some());
        assert!(rt.presented("tts-transcript").is_none());
        rt.update(|st, _| st.tts_edit_model = "zipvoice".into()); rt.frame(0.1);
        assert!(rt.presented("tts-add-reference").is_some());
        assert!(rt.presented("tts-transcript").is_some());
        rt.update(|st, _| st.tts_edit_model = "qwen-design".into()); rt.frame(0.1);
        assert!(rt.presented("tts-prompt-name").is_some());
        assert!(rt.presented("tts-prompt-text").is_some());
        rt.update(|st, _| { seed_vox(st); st.tts_edit_model.clear(); }); rt.frame(0.2);
        assert!(rt.presented("tts-default-design").is_some());
        assert!(rt.presented("tts-prompt-text").is_some());
        assert!(rt.presented("tts-add-reference").is_none());
        rt.update(|st, _| st.tts_reference_editor = Some(true)); rt.frame(0.3);
        assert!(rt.presented("tts-add-reference").is_some());
        assert!(rt.presented("tts-transcript").is_none());
        assert!(rt.presented("tts-prompt-text").is_none());
    }

    #[test]
    fn resident_memory_distinguishes_measured_cpu_and_estimated() {
        assert_eq!(resident_memory(&serde_json::json!({"memorySource":"measured","memoryMb":2048})), "2.00 GB VRAM · measured");
        assert_eq!(resident_memory(&serde_json::json!({"memorySource":"cpu","memoryMb":0})), "CPU · 0 GB VRAM");
        assert_eq!(resident_memory(&serde_json::json!({"memorySource":"unknown","estimateMb":3072})), "~3.0 GB VRAM · estimate");
        assert_eq!(resident_memory(&serde_json::json!({"memorySource":"unknown"})), "VRAM unknown");
        assert_eq!(resident_requirement("on_demand"), "Starts when needed");
        assert_eq!(resident_requirement("unsupported"), "Runtime not supported");
    }

    #[test]
    fn stack_estimate_counts_current_usage_and_only_unloaded_selected_models() {
        let mut s = State::default();
        s.gpu_reading_valid = true; s.models_valid = true;
        s.vram_used_gb = 2.0; s.vram_total_gb = 12.0; s.vram_reserve = 512;
        let mut asr = variant("asr-cpu", true, true); asr.role = "asr".into(); asr.vram_estimate_mb = Some(0);
        let mut dialog = variant("dialog-4b", true, true); dialog.role = "dialog".into(); dialog.vram_estimate_mb = Some(4608);
        let mut voice = variant("tts-voice", true, true); voice.role = "tts".into(); voice.vram_estimate_mb = Some(3072);
        s.models = vec![asr, dialog, voice];
        assert_eq!(stack_vram(&s), StackVram::Estimate { used_gb: 2.0, additional_gb: 7.5, total_gb: 12.0, reserve_gb: 0.5 });
        assert!(stack_vram_presentation(&s).0.contains("fits"));
        s.models[1].loaded = true;
        assert_eq!(stack_vram(&s), StackVram::Estimate { used_gb: 2.0, additional_gb: 3.0, total_gb: 12.0, reserve_gb: 0.5 });
        s.vram_used_gb = 8.0;
        assert!(stack_vram_presentation(&s).0.contains("tight"));
        s.vram_used_gb = 9.5;
        assert!(stack_vram_presentation(&s).0.contains("over"));
        s.vram_used_gb = 8.75; s.vram_reserve = 512;
        assert!(stack_vram_presentation(&s).0.contains("reserve low"));
        s.models[2].vram_estimate_mb = None;
        assert_eq!(stack_vram(&s), StackVram::Unknown);
        s.models[2].active = false;
        assert_eq!(stack_vram(&s), StackVram::Incomplete);
        s.gpu_reading_valid = false;
        assert_eq!(stack_vram(&s), StackVram::Unknown);
    }

    #[test]
    fn speech_to_speech_estimate_tracks_only_active_model() {
        let mut s = State::default();
        s.duplex = true; s.gpu_reading_valid = true; s.models_valid = true;
        s.vram_used_gb = 1.0; s.vram_total_gb = 12.0;
        let mut speech = variant("haru-q6", true, true);
        speech.component = false; speech.vram_estimate_mb = Some(8192);
        s.models.push(speech);
        assert_eq!(stack_vram(&s), StackVram::Estimate { used_gb: 1.0, additional_gb: 8.0, total_gb: 12.0, reserve_gb: 0.0 });
        s.models[0].loaded = true;
        assert_eq!(stack_vram(&s), StackVram::Estimate { used_gb: 1.0, additional_gb: 0.0, total_gb: 12.0, reserve_gb: 0.0 });
    }

    #[test]
    fn stack_estimate_and_unload_remain_visible_in_narrow_header() {
        fn scene(s: &State, cx: &mut Cx<State>) -> El { status_strip(s, cx.window_size().0) }
        for width in [420.0, 480.0, 600.0, 800.0, 1100.0] {
            let mut s = State::default(); s.joined = true; s.duplex = true;
            s.gpu_reading_valid = true; s.models_valid = true;
            s.vram_used_gb = 2.0; s.vram_total_gb = 12.0;
            let mut model = variant("haru-q6", true, true); model.component = false; model.vram_estimate_mb = Some(8192); s.models.push(model);
            let mut rt = rune::Runtime::new(s, scene, (width, 100.0), rune::Env::new(true, 1.0));
            rt.frame(0.0);
            let status = rt.presented("stack-vram").expect("stack estimate exists").0;
            let unload = rt.presented("status-unload").expect("unload exists").0;
            let leave = rt.presented("status-leave").expect("leave exists").0;
            assert!(status[0] >= 0.0 && status[0] + status[2] <= width, "status outside {width}: {status:?}");
            assert!(status[0] + status[2] <= unload[0] + 1.0, "status overlaps unload at {width}: {status:?}, {unload:?}");
            assert!(leave[0] + leave[2] <= width, "leave outside {width}: {leave:?}");
        }
    }

    #[test]
    fn model_columns_follow_available_width() {
        assert_eq!(model_grid_columns(420.0, true), 1);
        assert_eq!(model_grid_columns(700.0, true), 1);
        assert_eq!(model_grid_columns(860.0, false), 2);
        assert_eq!(model_grid_columns(1100.0, false), 3);
        assert_eq!(model_grid_columns(1400.0, false), 3);
    }

    fn grid_test_state() -> State {
        let mut state = State::default();
        for id in ["asr-a", "asr-b", "asr-c", "asr-d"] {
            let mut item = variant(id, false, false);
            item.role = "asr".into();
            state.models.push(item);
        }
        state
    }

    fn grid_test_view(state: &State, cx: &mut Cx<State>) -> El {
        let width = cx.window_size().0;
        let compact = width < 860.0;
        let sidebar = sidebar_width(compact, width < 670.0);
        let usable = (width - sidebar - 52.0 - 36.0 - 12.0).max(0.0);
        col().w(usable).child(model_grid(state, state.models.iter(), true, "cascade", model_grid_columns(width, compact)))
    }

    #[test]
    fn model_grid_renders_readable_equal_width_rows_headlessly() {
        for width in [420.0, 700.0, 860.0, 1100.0] {
            let mut rt = rune::App::new(AppSpec::new("grid test", (width, 800.0), grid_test_state, grid_test_view))
                .headless_runtime((width, 800.0), rune::Env::new(true, 1.0));
            rt.frame(0.0);
            let elements = rt.elements();
            let rect = |id: &str| elements.iter().find(|e| e.key.as_deref() == Some(id)).unwrap().target;
            let cards = [rect("cascade-asr-a"), rect("cascade-asr-b"), rect("cascade-asr-c"), rect("cascade-asr-d")];
            let cols = model_grid_columns(width, width < 860.0);
            assert!(cards[0][2] > 100.0, "{width}: {:?}", cards[0]);
            if cols > 1 { assert!(cards[0][2] >= 230.0, "{width}: {:?}", cards[0]); }
            for i in 1..cols {
                assert!((cards[i][1] - cards[0][1]).abs() < 1.0, "{width}: {cards:?}");
                assert!((cards[i][2] - cards[0][2]).abs() < 1.0, "{width}: {cards:?}");
            }
            assert!(cards[cols][1] > cards[0][1], "{width}: {cards:?}");
        }
    }

    fn masonry_test_state() -> State {
        let mut state = State::default();
        for id in ["brain-qwen35-2b-q6", "brain-qwen35-2b-q8", "brain-qwen35-2b-q8-unsloth", "asr-a", "asr-b", "asr-c", "asr-d", "asr-e"] {
            state.models.push(variant(id, false, false));
        }
        state
    }

    #[test]
    fn taller_family_does_not_stretch_neighbouring_cards() {
        let width=1100.0;
        let mut rt = rune::App::new(AppSpec::new("masonry test", (width, 800.0), masonry_test_state, grid_test_view))
            .headless_runtime((width, 800.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        let elements=rt.elements();
        let rect=|id: &str| elements.iter().find(|e| e.key.as_deref() == Some(id)).unwrap().target;
        let family=rect("cascade-brain-qwen35-2b-q6");
        let short=rect("cascade-asr-a");
        let under_short=rect("cascade-asr-d");
        assert!(family[3] > short[3] + 10.0, "{family:?} {short:?}");
        assert!((under_short[1] - (short[1] + short[3] + 8.0)).abs() < 1.0, "{short:?} {under_short:?}");
        assert!(under_short[1] < family[1] + family[3], "{family:?} {under_short:?}");
    }

    #[test]
    fn download_affordance_requires_a_real_installer() {
        let mut model=variant("tts-qwen-0.6b",false,false);
        assert!(can_download(&model));
        model.id="tts-voxcpm2".into(); assert!(can_download(&model));
        model.id="tts-amy".into(); assert!(!can_download(&model));
        model.id="embedding-e5-small".into(); assert!(!can_download(&model));
        model.id="asr-parakeet-v3".into(); assert!(can_download(&model));
        model.support="blocked".into(); assert!(!can_download(&model));
        model.support="supported".into(); model.installed=true; assert!(!can_download(&model));
    }

    #[test]
    fn download_progress_uses_real_total_and_handles_unknown_size() {
        let job=serde_json::json!({"action":"download","phase":"download","running":true,"received":536870912u64,"total":1073741824u64,"percent":0.5,"bytesPerSecond":1048576,"fileIndex":2,"fileCount":4});
        assert_eq!(download_fraction(&job),Some(0.5));
        assert_eq!(download_detail(&job),"512.0 MB / 1.00 GB · 1.0 MB/s · File 2/4");
        assert_eq!(download_phase(&serde_json::json!({"phase":"verify"})),"Checking files");
        assert_eq!(download_fraction(&serde_json::json!({"percent":null})),None);
        assert_eq!(download_fraction(&serde_json::json!({"phase":"done"})),Some(1.0));
    }

    #[test]
    fn download_feedback_stays_in_family_card_and_global_rail() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            col().w_full().child(download_rail(s)).child(model_grid(s,s.models.iter(),true,"cascade",1))
        }
        let mut state=State::default();
        for id in ["brain-qwen35-2b-q6","brain-qwen35-2b-q8","asr-a"] { state.models.push(variant(id,false,false)); }
        state.model_job=serde_json::json!({"id":"brain-qwen35-2b-q8","label":"Qwen 2B Q8","action":"download","running":true,"phase":"download","percent":0.42,"received":42,"total":100});
        let mut rt=rune::Runtime::new(state,scene,(760.0,720.0),rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("download-rail").is_some());
        assert!(rt.presented("download-rail-bar").is_some());
        assert!(rt.presented("download-card-brain-qwen35-2b-q6").is_some(),"a different selected quantization keeps the family download visible");
        assert!(rt.presented("download-card-asr-a").is_none());
    }

    #[test]
    fn download_rail_fits_narrow_windows_and_shows_actual_fraction() {
        fn scene(s: &State, _: &mut Cx<State>) -> El { download_rail(s) }
        for width in [420.0, 700.0, 1100.0] {
            let mut s=State::default(); s.animations=false;
            s.model_job=serde_json::json!({"action":"download","id":"m","label":"A very long model name that must fit in the available space","running":true,"phase":"download","percent":0.42,"received":420,"total":1000});
            let mut rt=rune::Runtime::new(s,scene,(width,100.0),rune::Env::new(true,1.0)); rt.frame(0.0);
            let title=rt.presented("download-rail-title").unwrap().0;
            let detail=rt.presented("download-rail-detail").unwrap().0;
            let percent=rt.presented("download-rail-percent").unwrap().0;
            let bar=rt.presented("download-rail-bar").unwrap().0;
            let fill=rt.presented("download-rail-bar-fill").unwrap().0;
            assert!(title[0]+title[2] <= detail[0]+1.0 && detail[0]+detail[2] <= percent[0]+1.0 && percent[0]+percent[2] <= width, "{width}: {title:?} {detail:?} {percent:?}");
            assert!((fill[2]/bar[2]-0.42).abs()<0.02, "{width}: {fill:?} {bar:?}");
        }
    }

    #[test]
    fn download_rail_retains_failures_but_expires_successes() {
        let error=serde_json::json!({"action":"download","running":false,"phase":"error","error":"Network failed"});
        assert!(show_download_rail(&error));
        assert_eq!(download_detail(&error),"Network failed");
        let old=serde_json::json!({"action":"download","running":false,"phase":"done","finished":1});
        assert!(!show_download_rail(&old));
        assert!(!show_download_rail(&serde_json::json!({"action":"load","running":true})));
    }

    #[test]
    fn model_file_labels_handle_both_path_separators() {
        assert_eq!(model_filename("C:\\weights\\qwen.gguf").as_deref(),Some("qwen.gguf"));
        assert_eq!(model_filename("/models/qwen/" ).as_deref(),Some("qwen"));
        assert_eq!(model_filename(""),None);
    }
}
