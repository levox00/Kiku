//! Desktop control API routes, ported from the handler map in
//! `setup/studio-host.mjs`.
//!
//! The module owns no transport. [`Host::routes`] returns a [`Routes`] map
//! that can be handed to [`crate::bridge::ControlBridge`] (which already
//! enforces the bearer token for non-GET requests and private GET reads).
//! [`Host::handle`] is the same map as one callable entry point for tests and
//! embedding.
//!
//! Discord itself is behind [`DiscordSource`]. The desktop host uses the
//! cached guilds and member search of `client`; tests use a small synthetic
//! source. Modules that have not landed in Rust yet answer with an explicit
//! `{"ok":false,"error":"Not ported: ..."}` object instead of panicking.

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::http::header::{CACHE_CONTROL, CONNECTION, CONTENT_TYPE};
use axum::http::{Method, Response, StatusCode};
use futures_util::stream::{self, Stream};
use serde_json::{json, Map, Value};
use tokio::sync::watch;

use crate::bridge::{
    event_frame, parse_since, BridgeRequest, EventSource, Reply, Routes, SSE_HEARTBEAT,
    SSE_REPLAY_BATCH,
};
use crate::conversation_api::ConversationApi;
use crate::model_catalog;
use crate::model_manager::{is_usable, ActivateOptions, ModelJobs, ModelManager};
use crate::runtime::Runtime;
use crate::settings;
use crate::studio;

/// The synthetic guild/owner pair used by microphone calls (`src/local-call.js`).
pub const LOCAL_SERVER: &str = "00000000000000000";
/// The synthetic speaker used when no Discord target user is configured.
pub const LOCAL_SPEAKER: &str = "00000000000000001";

/// Every route this module registers.
pub const ROUTES: [&str; 32] = [
    "/api/status",
    "/api/settings",
    "/api/power",
    "/api/language",
    "/api/identity",
    "/api/personality",
    "/api/personality/revert",
    "/api/servers",
    "/api/members",
    "/api/target-user",
    "/api/listen",
    "/api/call/join",
    "/api/call/leave",
    "/api/call/local",
    "/api/call/local/end",
    "/api/tts",
    "/api/channel-debug",
    "/api/models",
    "/api/models/activate",
    "/api/models/remove",
    "/api/models/jobs",
    "/api/models/resident",
    "/api/models/resident/resume",
    "/api/models/resident/unload",
    "/api/models/unload",
    "/api/models/unload/status",
    "/api/models/recommend",
    "/api/brain/graph",
    "/api/brain/events/stream",
    "/api/waifu/drive",
    "/api/test-studio",
    "/api/live-timing",
];

// ---------------------------------------------------------------------------
// Discord and channel-debug seams
// ---------------------------------------------------------------------------

/// The Discord facts the control routes need.
///
/// Server rows use the shape of the JavaScript handler map: `id`, `name`,
/// `icon`, `members` and `voiceChannels` with `id`, `name` and `members`.
/// Voice join/leave stay optional so a local-only host needs no gateway.
#[async_trait]
pub trait DiscordSource: Send + Sync {
    /// Cached guilds, including voice channels and their members.
    fn servers(&self) -> Vec<Value> {
        Vec::new()
    }

    /// Cross-guild member search (see `crate::members`).
    fn members(&self, _query: &str) -> Vec<Value> {
        Vec::new()
    }

    /// First configured operator, used by the default Brain scope.
    fn operator(&self) -> Option<String> {
        None
    }

    /// Whether a user may run operator-only actions.
    fn is_operator(&self, _user_id: &str) -> bool {
        false
    }

    /// Human-readable channel name for diagnostics.
    fn channel_name(&self, guild_id: &str, channel_id: &str) -> Option<String> {
        find_server(&self.servers(), guild_id)
            .and_then(|server| find_channel(&server, channel_id))
            .and_then(|channel| {
                channel
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
    }

    /// Start a Discord voice call. The default is the honest unsupported path.
    async fn join_call(
        &self,
        _guild_id: &str,
        _channel_id: &str,
        _user_id: &str,
    ) -> Result<String, String> {
        Err("Not ported: Discord voice join".to_string())
    }

    /// Accept a hang-up on the Discord side.
    async fn leave_call(&self) -> Result<String, String> {
        Err("Not ported: Discord voice leave".to_string())
    }
}

/// A source for a local-only host with no Discord gateway.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoDiscord;

#[async_trait]
impl DiscordSource for NoDiscord {}

/// Optional `src/channel-debug.js` adapter. The Rust module is still a
/// placeholder, so the route is exposed as a seam until it lands.
pub trait ChannelDebugSource: Send + Sync {
    fn handle(&self, request: &BridgeRequest) -> Reply;
}

// ---------------------------------------------------------------------------
// Host
// ---------------------------------------------------------------------------

type SharedState = Arc<Mutex<Value>>;

/// Shared state behind the control routes.
pub struct Host {
    pub runtime: Arc<Runtime>,
    pub data_dir: PathBuf,
    pub guild_id: String,
    pub local_only: bool,
    pub discord: Arc<dyn DiscordSource>,
    pub channel_debug: Option<Arc<dyn ChannelDebugSource>>,
    /// A voice preview owns the current audio output.
    pub preview: AtomicBool,
    /// A preview, test or another direct model operation is running.
    pub active: AtomicBool,
    started: Instant,
    power: Mutex<Value>,
    join: SharedState,
    unload: SharedState,
    pub model_jobs: Arc<ModelJobs>,
    brain_events: Option<Arc<dyn EventSource>>,
    brain_shutdown: watch::Sender<bool>,
}

impl Host {
    /// Build a host over an existing runtime.
    pub fn new(
        runtime: Arc<Runtime>,
        data_dir: impl Into<PathBuf>,
        guild_id: impl Into<String>,
        discord: Arc<dyn DiscordSource>,
    ) -> Self {
        let data_dir = data_dir.into();
        let raw = read_power_file(&data_dir);
        let power = settings::power_settings(&raw, &runtime.manager.pressure_settings());
        let (brain_shutdown, _) = watch::channel(false);
        Self {
            model_jobs: Arc::new(ModelJobs::new(runtime.manager.clone())),
            runtime,
            data_dir,
            guild_id: guild_id.into(),
            local_only: false,
            discord,
            channel_debug: None,
            preview: AtomicBool::new(false),
            active: AtomicBool::new(false),
            started: Instant::now(),
            power: Mutex::new(power),
            join: Arc::new(Mutex::new(json!({
                "pending": false,
                "error": "",
                "message": ""
            }))),
            unload: Arc::new(Mutex::new(json!({"running": false}))),
            brain_events: None,
            brain_shutdown,
        }
    }

    /// A host without a Discord gateway (`KIKU_LOCAL_HOST=1`).
    pub fn local(runtime: Arc<Runtime>, data_dir: impl Into<PathBuf>) -> Self {
        let mut host = Self::new(runtime, data_dir, LOCAL_SERVER, Arc::new(NoDiscord));
        host.local_only = true;
        host
    }

    pub fn with_local_only(mut self, local_only: bool) -> Self {
        self.local_only = local_only;
        self
    }

    pub fn with_channel_debug(mut self, channel_debug: Arc<dyn ChannelDebugSource>) -> Self {
        self.channel_debug = Some(channel_debug);
        self
    }

    /// Serve `/api/brain/events/stream` from a [`crate::bridge::EventSource`].
    pub fn with_brain_events(mut self, source: Arc<dyn EventSource>) -> Self {
        self.brain_events = Some(source);
        self
    }

    /// Register the bridge's native SSE route when a bridge is available.
    /// The map also serves the route itself for embedded hosts.
    pub fn register_brain_events(&self, bridge: &crate::bridge::ControlBridge) {
        if let Some(source) = self.brain_events.clone() {
            bridge.register_brain_events(source);
        }
    }

    /// End any open brain SSE stream, like `brainEvents.close()`.
    pub fn close_brain_streams(&self) {
        let _ = self.brain_shutdown.send(true);
    }

    /// Whether a direct model/test/voice operation currently owns the host.
    pub fn active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::SeqCst);
    }

    pub fn previewing(&self) -> bool {
        self.preview.load(Ordering::SeqCst)
    }

    pub fn set_preview(&self, preview: bool) {
        self.preview.store(preview, Ordering::SeqCst);
    }

    /// Current join job (`{pending,error,message}`).
    pub fn join_state(&self) -> Value {
        self.join
            .lock()
            .map(|state| state.clone())
            .unwrap_or_else(|error| error.into_inner().clone())
    }

    fn set_join(&self, value: Value) {
        let mut state = self.join.lock().unwrap_or_else(|error| error.into_inner());
        *state = value;
    }

    fn power_value(&self) -> Value {
        self.power
            .lock()
            .map(|power| power.clone())
            .unwrap_or_else(|error| error.into_inner().clone())
    }

    fn set_power(&self, value: Value) {
        let mut power = self.power.lock().unwrap_or_else(|error| error.into_inner());
        *power = value;
    }

    fn owner(&self, power: &Value) -> String {
        power
            .get("targetUserId")
            .and_then(Value::as_str)
            .filter(|value| is_snowflake(value))
            .unwrap_or(LOCAL_SPEAKER)
            .to_string()
    }

    fn local_scope(&self, power: &Value) -> String {
        let owner = self.owner(power);
        let guild = if owner != LOCAL_SPEAKER && is_snowflake(&self.guild_id) {
            self.guild_id.as_str()
        } else {
            LOCAL_SERVER
        };
        format!("{guild}:{owner}")
    }

    /// `defaultBrainScope()`: the operator profile on a Discord host, the
    /// microphone owner on a local host.
    fn default_scope(&self) -> String {
        let power = self.power_value();
        if self.local_only {
            return self.local_scope(&power);
        }
        format!(
            "{}:{}",
            self.guild_id,
            self.discord.operator().unwrap_or_default()
        )
    }

    async fn busy(&self) -> bool {
        if self.active() {
            return true;
        }
        if self.runtime.live.busy().await || self.runtime.manager.switching() {
            return true;
        }
        if self.model_jobs.status().get("running").and_then(Value::as_bool) == Some(true) {
            return true;
        }
        self.unload_running()
    }

    fn unload_running(&self) -> bool {
        self.unload
            .lock()
            .map(|state| state.get("running").and_then(Value::as_bool) == Some(true))
            .unwrap_or(false)
    }

    fn unload_status(&self) -> Value {
        self.unload
            .lock()
            .map(|state| state.clone())
            .unwrap_or_else(|error| error.into_inner().clone())
    }

    async fn local_memory_status(&self, power: &Value) -> Value {
        let owner = self.owner(power);
        let user_id = if owner == LOCAL_SPEAKER {
            String::new()
        } else {
            owner.clone()
        };
        let guild = if owner != LOCAL_SPEAKER && is_snowflake(&self.guild_id) {
            self.guild_id.clone()
        } else {
            LOCAL_SERVER.to_string()
        };
        let scope = format!("{guild}:{owner}");
        if guild != LOCAL_SERVER {
            return json!({
                "userId": user_id,
                "available": false,
                "enabled": false,
                "reason": "Manage personal memory with /callstatus in Discord."
            });
        }
        let store = self.runtime.store.lock().await;
        if store.profile_revoked(&scope, &owner).unwrap_or(false) {
            return json!({
                "userId": user_id,
                "available": false,
                "enabled": false,
                "reason": "Memory permission has been revoked for this profile."
            });
        }
        let enabled = store
            .prefs(&scope)
            .ok()
            .and_then(|prefs| prefs.get("autoMemory").and_then(Value::as_bool))
            == Some(true);
        json!({
            "userId": user_id,
            "available": true,
            "enabled": enabled,
            "reason": ""
        })
    }

    // -- route map ----------------------------------------------------------

    /// The complete control handler map, compatible with
    /// [`crate::bridge::ControlBridge`].
    pub fn routes(self: &Arc<Self>) -> Routes {
        let mut routes = Routes::new();
        for path in ROUTES {
            let host = self.clone();
            routes.insert(path, move |request: BridgeRequest| {
                let host = host.clone();
                async move { host.handle(request).await }
            });
        }
        routes
    }

    /// Dispatch one request. The bridge already rejects unauthorized requests
    /// before calling a handler; the same guard is repeated here so direct
    /// callers and tests cannot bypass it.
    pub async fn handle(&self, request: BridgeRequest) -> Reply {
        let private = is_private_get(&request.path);
        if (request.method != Method::GET || private) && !request.authorized {
            return Reply::json(401, json!({ "error": "Unauthorized." }));
        }
        match request.path.as_str() {
            "/api/status" => self.status(&request).await,
            "/api/settings" => self.settings(&request).await,
            "/api/power" => self.power_route(&request).await,
            "/api/language" => self.language(&request),
            "/api/identity" => self.identity(&request).await,
            "/api/personality" => self.personality(&request).await,
            "/api/personality/revert" => self.personality_revert(&request).await,
            "/api/servers" => self.servers(),
            "/api/members" => self.members(&request),
            "/api/target-user" => self.target_user(&request).await,
            "/api/listen" => self.listen(&request),
            "/api/call/join" => self.call_join(&request).await,
            "/api/call/leave" => self.call_leave(&request).await,
            "/api/call/local" => not_ported_reply("local microphone calls"),
            "/api/call/local/end" => not_ported_reply("local microphone calls"),
            "/api/tts" => self.tts(&request).await,
            "/api/channel-debug" => self.channel_debug(&request),
            "/api/models" => self.models().await,
            "/api/models/activate" => self.models_activate(&request).await,
            "/api/models/remove" => self.models_remove(&request).await,
            "/api/models/jobs" => self.models_jobs(&request),
            "/api/models/resident" => not_ported_reply("resident model inventory"),
            "/api/models/resident/resume" => not_ported_reply("resident model inventory"),
            "/api/models/resident/unload" => not_ported_reply("resident model inventory"),
            "/api/models/unload" => self.models_unload(&request).await,
            "/api/models/unload/status" => Reply::ok(with_ok(self.unload_status())),
            "/api/models/recommend" => not_ported_reply("model recommendations"),
            "/api/brain/graph" => self.brain_graph(&request).await,
            "/api/brain/events/stream" => self.brain_stream(&request),
            "/api/waifu/drive" => self.waifu_drive(&request).await,
            "/api/test-studio" => not_ported_reply("test studio"),
            "/api/live-timing" => Reply::ok(json!({
                "ok": true,
                "timing": null,
                "playback": null
            })),
            _ => Reply::json(404, json!({ "error": "Not found." })),
        }
    }

    // -- status / settings --------------------------------------------------

    async fn status(&self, request: &BridgeRequest) -> Reply {
        let health = self.runtime.manager.health().await;
        let current = self.runtime.live.status().await;
        let preview = self.previewing().then(|| {
            json!({"guildId": Value::Null, "channelId": Value::Null, "aborted": false})
        });
        let mut call = studio::control_call_status(&current, preview.as_ref());
        if !request.authorized {
            if let Some(object) = call.as_object_mut() {
                object.remove("level");
            }
        }
        let power = self.power_value();
        let scope_id = if self.local_only {
            self.local_scope(&power)
        } else {
            self.default_scope()
        };
        let voice = {
            let store = self.runtime.store.lock().await;
            let selected = store
                .prefs(&scope_id)
                .ok()
                .and_then(|prefs| prefs.get("voice").and_then(Value::as_str).map(str::to_string))
                .filter(|id| !id.is_empty());
            match selected {
                None => json!({"configured": false}),
                Some(id) => match store.get(&scope_id, "voice", &id) {
                    Ok(row) => json!({
                        "configured": true,
                        "name": row.get("name").cloned().unwrap_or(Value::Null)
                    }),
                    Err(_) => json!({"configured": false}),
                },
            }
        };
        let active = health.get("active").cloned().unwrap_or_else(|| json!({}));
        let model = json!({
            "id": active.get("id").cloned().unwrap_or(Value::Null),
            "label": active.get("label").cloned().unwrap_or(Value::Null),
            "loaded": health.get("ready").cloned().unwrap_or(Value::Bool(false)),
            "switching": health.get("switching").cloned().unwrap_or(Value::Bool(false)),
            "autoDegrade": active.get("autoDegrade").cloned().unwrap_or(Value::Null),
            "preferred": active.get("preferredLabel").cloned().unwrap_or(Value::Null),
            "degraded": active.get("degraded").cloned().unwrap_or(Value::Null),
            "lastError": active.get("lastError").cloned().unwrap_or(Value::Null),
        });
        let gpu = health.get("gpu").cloned().unwrap_or(Value::Null);
        let manager_view = json!({
            "client": self.runtime.manager.has_client(),
            "switching": self.runtime.manager.switching(),
            "lastError": self.runtime.manager.last_error(),
            "gpu": gpu.clone(),
            "current": self.runtime.manager.current(),
        });
        let model_state = studio::model_state(&json!({
            "health": health,
            "manager": manager_view,
        }));
        Reply::ok(json!({
            "ok": true,
            "localOnly": self.local_only,
            "uptime": self.started.elapsed().as_secs(),
            "voice": voice,
            "model": model,
            "gpu": gpu,
            "gpuStats": studio::gpu_stats(Some(&gpu)),
            "modelState": model_state,
            "join": self.join_state(),
            "call": call,
        }))
    }

    async fn settings(&self, request: &BridgeRequest) -> Reply {
        let scope = self.default_scope();
        let (server, _owner) = scope
            .split_once(':')
            .map(|(server, owner)| (server.to_string(), owner.to_string()))
            .unwrap_or((scope.clone(), String::new()));
        let values = {
            let store = self.runtime.store.lock().await;
            store.globals(&server).unwrap_or_else(|_| json!({}))
        };
        let local_memory = if request.authorized {
            let power = self.power_value();
            Some(self.local_memory_status(&power).await)
        } else {
            None
        };
        let mut body = json!({
            "ok": true,
            "values": values,
            "settings": [],
        });
        if let Some(local_memory) = local_memory {
            body["localMemory"] = local_memory;
        }
        Reply::ok(body)
    }

    async fn power_route(&self, request: &BridgeRequest) -> Reply {
        if request.method == Method::POST {
            let current = self.power_value();
            let next = match settings::merge_power_settings(&current, &request.body) {
                Ok(next) => next,
                Err(error) => return Reply::error(error.message()),
            };
            let backend_changed = next.get("dialogBackend") != current.get("dialogBackend");
            let layers_changed = next.get("dialogGpuLayers") != current.get("dialogGpuLayers");
            if (backend_changed || layers_changed) && self.busy().await {
                return Reply::error(
                    "Unload the dialog and Brain models and wait for voice or model operations to finish.",
                );
            }
            if !write_power_file(&self.data_dir, &next) {
                return Reply::error("Could not save the power settings.");
            }
            self.set_power(next.clone());
            self.runtime
                .text_models
                .set_backend(next.get("dialogBackend").and_then(Value::as_str).unwrap_or("auto"))
                .await;
            self.runtime
                .text_models
                .set_gpu_layers(next.get("dialogGpuLayers").and_then(Value::as_i64).unwrap_or(99))
                .await;
            self.runtime.manager.apply_power_settings(&next);
            if let Some(on) = request.body.get("autoDowngrade").and_then(Value::as_bool) {
                let _ = self.runtime.manager.set_auto_degrade(on).await;
            }
        }
        let mut power = self.power_value();
        if request.body.get("autoDowngrade").is_none() {
            if let Some(object) = power.as_object_mut() {
                object.insert(
                    "autoDowngrade".to_string(),
                    Value::Bool(self.runtime.manager.auto_degrade()),
                );
            }
        }
        if self.local_only {
            if let Some(object) = power.as_object_mut() {
                object.insert("duplex".to_string(), Value::Bool(false));
                object.insert("cascadeEnabled".to_string(), Value::Bool(true));
            }
        }
        let mut body = power.as_object().cloned().unwrap_or_default();
        body.insert("ok".to_string(), Value::Bool(true));
        body.insert("callIdleMs".to_string(), Value::from(0));
        body.insert(
            "modelLoaded".to_string(),
            Value::Bool(self.runtime.manager.has_client()),
        );
        Reply::ok(Value::Object(body))
    }

    fn language(&self, request: &BridgeRequest) -> Reply {
        if request.method == Method::POST {
            let mut patch = Map::new();
            if let Some(mode) = request.body.get("mode") {
                patch.insert("languageMode".to_string(), mode.clone());
            }
            if let Some(per_model) = request.body.get("perModel") {
                patch.insert("modelLanguages".to_string(), per_model.clone());
            }
            match self.patch_power(&Value::Object(patch)) {
                Ok(power) => self.set_power(power),
                Err(error) => return Reply::error(error),
            }
        }
        let power = self.power_value();
        Reply::ok(json!({
            "ok": true,
            "mode": power.get("languageMode").cloned().unwrap_or_else(|| Value::from("auto")),
            "perModel": power.get("modelLanguages").cloned().unwrap_or_else(|| json!({})),
        }))
    }

    fn listen(&self, request: &BridgeRequest) -> Reply {
        if request.method == Method::POST {
            let mut patch = Map::new();
            if let Some(all) = request.body.get("all") {
                patch.insert("listenAll".to_string(), all.clone());
            }
            if let Some(ids) = request.body.get("ids") {
                patch.insert("listenUserIds".to_string(), ids.clone());
            }
            match self.patch_power(&Value::Object(patch)) {
                Ok(power) => self.set_power(power),
                Err(error) => return Reply::error(error),
            }
        }
        let power = self.power_value();
        Reply::ok(json!({
            "ok": true,
            "all": power.get("listenAll").cloned().unwrap_or(Value::Bool(true)),
            "ids": power.get("listenUserIds").cloned().unwrap_or_else(|| json!([])),
        }))
    }

    async fn target_user(&self, request: &BridgeRequest) -> Reply {
        if request.method == Method::POST {
            let patch = json!({
                "targetUserId": request.body.get("userId").cloned().unwrap_or(Value::Null)
            });
            match self.patch_power(&patch) {
                Ok(power) => self.set_power(power),
                Err(error) => return Reply::error(error),
            }
        }
        let power = self.power_value();
        let mut body = json!({
            "ok": true,
            "userId": power.get("targetUserId").cloned().unwrap_or_else(|| Value::from("")),
        });
        if request.authorized {
            body["localMemory"] = self.local_memory_status(&power).await;
        }
        Reply::ok(body)
    }

    fn patch_power(&self, patch: &Value) -> Result<Value, String> {
        let current = self.power_value();
        let next = settings::merge_power_settings(&current, patch)
            .map_err(|error| error.message().to_string())?;
        if !write_power_file(&self.data_dir, &next) {
            return Err("Could not save the power settings.".to_string());
        }
        Ok(next)
    }

    // -- identity / personality --------------------------------------------

    async fn identity(&self, request: &BridgeRequest) -> Reply {
        let mut store = self.runtime.store.lock().await;
        let result = if request.method == Method::POST {
            let name = request.body.get("name").and_then(Value::as_str).unwrap_or("");
            store.set_identity(name)
        } else {
            store.identity()
        };
        match result {
            Ok(identity) => Reply::ok(with_ok(identity)),
            Err(error) => Reply::error(error.message()),
        }
    }

    async fn personality(&self, request: &BridgeRequest) -> Reply {
        let scope = request
            .body
            .get("scope")
            .and_then(Value::as_str)
            .or_else(|| request.query.get("scope").map(String::as_str));
        let mut store = self.runtime.store.lock().await;
        let result = if request.method == Method::POST {
            studio::apply_personality(&mut store, &request.body, scope)
        } else {
            studio::personality_view(&store, scope)
        };
        match result {
            Ok(view) => Reply::ok(with_ok(view)),
            Err(error) => Reply::error(error.message()),
        }
    }

    async fn personality_revert(&self, request: &BridgeRequest) -> Reply {
        if request.method != Method::POST {
            return Reply::error("Use POST.");
        }
        let id = request.body.get("id").and_then(Value::as_str).unwrap_or("");
        let scope = request.body.get("scope").and_then(Value::as_str);
        let mut store = self.runtime.store.lock().await;
        match studio::revert_personality(&mut store, id, scope) {
            Ok(view) => Reply::ok(with_ok(view)),
            Err(error) => Reply::error(error.message()),
        }
    }

    // -- Discord ------------------------------------------------------------

    fn servers(&self) -> Reply {
        Reply::ok(json!({"ok": true, "servers": self.discord.servers()}))
    }

    fn members(&self, request: &BridgeRequest) -> Reply {
        let query = request.query.get("q").map(String::as_str).unwrap_or("");
        Reply::ok(json!({"ok": true, "members": self.discord.members(query)}))
    }

    async fn call_join(&self, request: &BridgeRequest) -> Reply {
        if request.method != Method::POST {
            return Reply::error("Use POST.");
        }
        let user_id = head(&request.body, "userId", 20);
        let guild_id = head(&request.body, "guildId", 20);
        let channel_id = head(&request.body, "channelId", 20);
        let servers = self.discord.servers();
        let (guild, channel, target) = if !user_id.is_empty() {
            let Some((guild, channel)) = find_voice_user(&servers, &user_id) else {
                return Reply::error(
                    "That user is not in a voice channel right now. Pick a server and channel instead.",
                );
            };
            (guild, channel, user_id)
        } else {
            let Some(guild) = find_server(&servers, &guild_id) else {
                return Reply::error("Unknown server.");
            };
            let Some(channel) = find_channel(&guild, &channel_id) else {
                return Reply::error("Unknown voice channel.");
            };
            let Some(target) = first_member(&channel) else {
                return Reply::error(
                    "Nobody is in that voice channel; the bot needs a member to join for.",
                );
            };
            (guild, channel, target)
        };
        if self.join_state().get("pending").and_then(Value::as_bool) == Some(true) {
            return Reply::error("A call is already starting.");
        }
        let guild = guild
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let channel = channel
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.set_join(json!({
            "pending": true,
            "error": "",
            "message": "Loading models and joining the call…"
        }));
        let source = self.discord.clone();
        let join = self.join.clone();
        let target_for_task = target.clone();
        tokio::spawn(async move {
            let result = source
                .join_call(&guild, &channel, &target_for_task)
                .await;
            let mut state = join.lock().unwrap_or_else(|error| error.into_inner());
            *state = match result {
                Ok(message) => json!({"pending": false, "error": "", "message": message}),
                Err(error) => json!({
                    "pending": false,
                    "error": error.chars().take(300).collect::<String>(),
                    "message": ""
                }),
            };
        });
        Reply::ok(json!({
            "ok": true,
            "pending": true,
            "notices": ["Loading models and joining the call…"],
            "call": self.call_status().await,
        }))
    }

    async fn call_leave(&self, request: &BridgeRequest) -> Reply {
        if request.method != Method::POST {
            return Reply::error("Use POST.");
        }
        let status = self.runtime.live.status().await;
        let in_call = status.get("inCall").and_then(Value::as_bool) == Some(true);
        if !in_call {
            if self.preview.swap(false, Ordering::SeqCst) {
                return Reply::ok(json!({
                    "ok": true,
                    "notices": ["Left voice preview."],
                    "call": self.call_status().await,
                }));
            }
            return Reply::ok(json!({
                "ok": true,
                "notices": ["Not in a call."],
                "call": status,
            }));
        }
        match self.runtime.live.leave().await {
            Ok(_) => Reply::ok(json!({
                "ok": true,
                "notices": ["Left the call."],
                "call": self.call_status().await,
            })),
            Err(error) => Reply::error(error.message()),
        }
    }

    async fn call_status(&self) -> Value {
        let current = self.runtime.live.status().await;
        let preview = self.previewing().then(|| {
            json!({"guildId": Value::Null, "channelId": Value::Null, "aborted": false})
        });
        studio::control_call_status(&current, preview.as_ref())
    }

    // -- TTS ----------------------------------------------------------------

    async fn tts(&self, request: &BridgeRequest) -> Reply {
        if !request.authorized {
            return Reply::json(401, json!({"error": "Unauthorized."}));
        }
        let action = request
            .body
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("");
        if request.method == Method::POST {
            let mut voices = self.runtime.tts.lock().await;
            if action == "voice-preview" {
                let id = request.body.get("id").and_then(Value::as_str).unwrap_or("");
                let voice = request
                    .body
                    .get("voice")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                return match voices.speech_preview(id, voice).await {
                    Ok(pcm) => Reply::ok(json!({"ok": true, "pcm": pcm})),
                    Err(error) => Reply::error(error.message()),
                };
            }
            if action == "catalog" {
                let id = request.body.get("id").and_then(Value::as_str).unwrap_or("");
                let force = request.body.get("force").and_then(Value::as_bool) == Some(true);
                return match voices.speech_catalog(id, force).await {
                    Ok(catalog) => Reply::ok(json!({"ok": true, "catalog": catalog})),
                    Err(error) => Reply::error(error.message()),
                };
            }
            if matches!(
                action,
                "reload-key"
                    | "lab"
                    | "fish-preference"
                    | "import"
                    | "default-design"
                    | "prompt-save"
                    | "prompt-select"
                    | "drama-storage"
            ) {
                return not_ported_reply(&format!("TTS action {action}"));
            }
            let result = match action {
                "model" => {
                    let id = request.body.get("id").and_then(Value::as_str).unwrap_or("");
                    voices.select_model(id)
                }
                "api" => {
                    let id = request.body.get("id").and_then(Value::as_str).unwrap_or("");
                    let model = request
                        .body
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let voice = request
                        .body
                        .get("voice")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match crate::tts::SpeechProvider::from_id(id) {
                        Some(provider) => voices.select_api(provider, model, voice),
                        None => return Reply::error("Unknown speech provider."),
                    }
                }
                "reference" => {
                    let id = request.body.get("id").and_then(Value::as_str).unwrap_or("");
                    let model = request
                        .body
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| voices.state.model.clone());
                    voices.select_reference(id, Some(&model))
                }
                "" => return Reply::error("Unknown TTS action."),
                other => return Reply::error(format!("Unknown TTS action: {other}.")),
            };
            if let Err(error) = result {
                return Reply::error(error.message());
            }
        }
        let voices = self.runtime.tts.lock().await;
        Reply::ok(with_ok(voices.view()))
    }

    fn channel_debug(&self, request: &BridgeRequest) -> Reply {
        match &self.channel_debug {
            Some(source) => source.handle(request),
            None => not_ported_reply("channel debug"),
        }
    }

    // -- models -------------------------------------------------------------

    async fn models(&self) -> Reply {
        let list = self.runtime.manager.list().await;
        let conversation = serde_json::to_value(ConversationApi::new(self.data_dir.clone()).view())
            .unwrap_or(Value::Null);
        let power = self.power_value();
        let mode = if power.get("duplex").and_then(Value::as_bool) == Some(true) {
            "semi-full-duplex"
        } else {
            "cascade"
        };
        Reply::ok(json!({
            "ok": true,
            "mode": mode,
            "conversation": conversation,
            "models": list,
        }))
    }

    async fn models_activate(&self, request: &BridgeRequest) -> Reply {
        let id: String = request
            .body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(80)
            .collect();
        if id.is_empty() {
            return Reply::error("Model id required.");
        }
        let pipeline = match request.body.get("pipeline") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(other) => Some(other.to_string()),
        };
        let Some(model) = self.runtime.manager.find_model(&id) else {
            return Reply::error("Unknown model.");
        };
        if !is_usable(&model) {
            let reason = model
                .pointer("/support/reason")
                .and_then(Value::as_str)
                .filter(|reason| !reason.is_empty())
                .unwrap_or("This model is not usable.");
            return Reply::error(reason);
        }
        if let Some(pipeline) = pipeline.as_deref() {
            if let Err(error) =
                model_catalog::ensure_pipeline(model_catalog::model_by_id(&id), pipeline)
            {
                return Reply::error(error.to_string());
            }
        }
        let power = self.power_value();
        let language = settings::effective_language(&power, &id);
        if language != "auto" {
            let supports = model
                .get("languages")
                .and_then(Value::as_array)
                .is_some_and(|languages| {
                    languages
                        .iter()
                        .any(|value| value.as_str() == Some(&language))
                });
            if !supports {
                let label = model.get("label").and_then(Value::as_str).unwrap_or(&id);
                return Reply::error(format!("{label} does not support {language}."));
            }
        }
        let manager: Arc<ModelManager> = self.runtime.manager.clone();
        let id_for_task = id.clone();
        let reason = pipeline.clone().unwrap_or_default();
        tokio::spawn(async move {
            let _ = manager
                .activate(&id_for_task, ActivateOptions {
                    reason,
                    ..ActivateOptions::default()
                })
                .await;
        });
        let mut body = json!({"ok": true, "started": id});
        if let Some(pipeline) = pipeline {
            body["pipeline"] = Value::from(pipeline);
        }
        Reply::ok(body)
    }

    async fn models_remove(&self, request: &BridgeRequest) -> Reply {
        if request.method != Method::POST {
            return Reply::error("Use POST.");
        }
        let id = request.body.get("id").and_then(Value::as_str).unwrap_or("");
        if id.is_empty() {
            return Reply::error("Model id required.");
        }
        if self.model_jobs.status().get("running").and_then(Value::as_bool) == Some(true) {
            return Reply::error("A model operation is running.");
        }
        match self.runtime.manager.remove(id).await {
            Ok(result) => Reply::ok(with_ok(result)),
            Err(error) => Reply::error(error.message()),
        }
    }

    fn models_jobs(&self, request: &BridgeRequest) -> Reply {
        if request.method == Method::POST {
            let action = request.body.get("action").and_then(Value::as_str).unwrap_or("");
            let id = request.body.get("id").and_then(Value::as_str).unwrap_or("");
            return match self.model_jobs.start(action, id) {
                Ok(job) => Reply::ok(with_ok(job)),
                Err(error) => Reply::error(error.message()),
            };
        }
        Reply::ok(with_ok(self.model_jobs.status()))
    }

    async fn models_unload(&self, request: &BridgeRequest) -> Reply {
        if request.method != Method::POST {
            return Reply::error("Use POST.");
        }
        if self.model_jobs.status().get("running").and_then(Value::as_bool) == Some(true) {
            return Reply::error("A model operation is running.");
        }
        {
            let mut state = self.unload.lock().unwrap_or_else(|error| error.into_inner());
            if state.get("running").and_then(Value::as_bool) == Some(true) {
                return Reply::error("Models are already unloading.");
            }
            *state = json!({
                "running": true,
                "done": false,
                "phase": "unloading",
                "started": crate::brain::now_ms(),
            });
        }
        let runtime = self.runtime.clone();
        let slot = self.unload.clone();
        tokio::spawn(async move {
            let had_model = runtime.manager.has_client();
            let mut unloaded: Vec<String> = Vec::new();
            let mut warnings: Vec<String> = Vec::new();
            match runtime.manager.unload().await {
                Ok(()) => {
                    if had_model {
                        unloaded.push("speech model".to_string());
                    }
                }
                Err(error) => warnings.push(error.message().to_string()),
            }
            let text = runtime.text_models.unload_all().await;
            if let Some(rows) = text.get("unloaded").and_then(Value::as_array) {
                for row in rows {
                    if let Some(role) = row.as_str() {
                        unloaded.push(format!("{role} model"));
                    }
                }
            }
            if let Some(rows) = text.get("warnings").and_then(Value::as_array) {
                for row in rows {
                    if let Some(warning) = row.as_str() {
                        warnings.push(warning.to_string());
                    }
                }
            }
            {
                let mut voices = runtime.tts.lock().await;
                voices.stop_worker();
            }
            let mut state = slot.lock().unwrap_or_else(|error| error.into_inner());
            *state = json!({
                "running": false,
                "done": true,
                "phase": "done",
                "unloaded": unloaded,
                "warnings": warnings,
                "finished": crate::brain::now_ms(),
            });
        });
        Reply::ok(with_ok(self.unload_status()))
    }

    async fn brain_graph(&self, request: &BridgeRequest) -> Reply {
        let scope = request
            .query
            .get("scope")
            .map(String::as_str)
            .filter(|scope| !scope.is_empty());
        let store = self.runtime.store.lock().await;
        match crate::brain_client::project_graph(&store, scope) {
            Ok(graph) => Reply::ok(with_ok(graph)),
            Err(error) => Reply::error(error.message()),
        }
    }

    fn brain_stream(&self, request: &BridgeRequest) -> Reply {
        let Some(source) = self.brain_events.clone() else {
            return not_ported_reply("brain event stream");
        };
        let raw = request
            .query
            .get("since")
            .cloned()
            .or_else(|| request.header("last-event-id").map(str::to_string))
            .unwrap_or_else(|| "0".to_string());
        let since = parse_since(&raw);
        Reply::response(brain_event_response(
            source,
            since,
            self.brain_shutdown.subscribe(),
        ))
    }

    async fn waifu_drive(&self, request: &BridgeRequest) -> Reply {
        if request.method != Method::POST {
            return Reply::error("Authenticated POST required.");
        }
        let status = self.runtime.live.status().await;
        let in_call = status.get("inCall").and_then(Value::as_bool) == Some(true)
            && status.get("ready").and_then(Value::as_bool) == Some(true);
        Reply::ok(json!({
            "inCall": in_call,
            "gesture": Value::Null,
            "mouth": 0.0,
            "elapsed": 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// Small route helpers
// ---------------------------------------------------------------------------

fn is_snowflake(value: &str) -> bool {
    (17..=20).contains(&value.chars().count())
        && value.chars().all(|character| character.is_ascii_digit())
}

fn is_private_get(path: &str) -> bool {
    path.starts_with("/api/brain/")
        || matches!(
            path,
            "/api/personality" | "/api/members" | "/api/servers" | "/api/live-timing"
        )
}

fn with_ok(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.insert("ok".to_string(), Value::Bool(true));
    }
    value
}

fn not_ported_reply(feature: &str) -> Reply {
    Reply::ok(json!({
        "ok": false,
        "error": format!("Not ported: {feature}"),
    }))
}

fn head(body: &Value, key: &str, max: usize) -> String {
    match body.get(key) {
        Some(Value::String(text)) => text.chars().take(max).collect(),
        Some(Value::Number(number)) => number.to_string().chars().take(max).collect(),
        _ => String::new(),
    }
}

fn find_server(servers: &[Value], guild_id: &str) -> Option<Value> {
    if guild_id.is_empty() {
        return None;
    }
    servers
        .iter()
        .find(|server| server.get("id").and_then(Value::as_str) == Some(guild_id))
        .cloned()
}

fn find_channel(server: &Value, channel_id: &str) -> Option<Value> {
    if channel_id.is_empty() {
        return None;
    }
    server
        .get("voiceChannels")
        .and_then(Value::as_array)
        .and_then(|channels| {
            channels
                .iter()
                .find(|channel| channel.get("id").and_then(Value::as_str) == Some(channel_id))
        })
        .cloned()
}

fn first_member(channel: &Value) -> Option<String> {
    channel
        .get("members")
        .and_then(Value::as_array)
        .and_then(|members| {
            members.iter().find_map(|member| {
                if member.get("bot").and_then(Value::as_bool) == Some(true) {
                    return None;
                }
                member
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
            })
        })
}

fn find_voice_user(servers: &[Value], user_id: &str) -> Option<(Value, Value)> {
    for server in servers {
        let Some(channels) = server.get("voiceChannels").and_then(Value::as_array) else {
            continue;
        };
        for channel in channels {
            let has_user = channel
                .get("members")
                .and_then(Value::as_array)
                .is_some_and(|members| {
                    members
                        .iter()
                        .any(|member| member.get("id").and_then(Value::as_str) == Some(user_id))
                });
            if has_user {
                return Some((server.clone(), channel.clone()));
            }
        }
    }
    None
}

fn read_power_file(data_dir: &Path) -> Value {
    std::fs::read_to_string(data_dir.join("control-settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_else(|| json!({}))
}

fn write_power_file(data_dir: &Path, power: &Value) -> bool {
    let file = data_dir.join("control-settings.json");
    let temp = data_dir.join("control-settings.json.tmp");
    let Ok(bytes) = serde_json::to_vec_pretty(power) else {
        return false;
    };
    if std::fs::create_dir_all(data_dir).is_err() {
        return false;
    }
    if std::fs::write(&temp, bytes).is_err() {
        return false;
    }
    if std::fs::rename(&temp, &file).is_ok() {
        return true;
    }
    // Windows does not always replace an existing destination atomically.
    let _ = std::fs::remove_file(&file);
    if std::fs::rename(&temp, &file).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(&temp);
    false
}

// ---------------------------------------------------------------------------
// Brain SSE (same frames and cursor rules as `crate::bridge`)
// ---------------------------------------------------------------------------

struct BrainSse {
    source: Arc<dyn EventSource>,
    cursor: i64,
    shutdown: watch::Receiver<bool>,
    interval: tokio::time::Interval,
    last_ping: Instant,
    started: bool,
}

fn brain_sse_stream(
    source: Arc<dyn EventSource>,
    since: i64,
    shutdown: watch::Receiver<bool>,
) -> impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
    let state = BrainSse {
        source,
        cursor: since,
        shutdown,
        interval: tokio::time::interval(Duration::from_millis(250)),
        last_ping: Instant::now(),
        started: false,
    };
    stream::unfold(state, |mut state| async move {
        if !state.started {
            state.started = true;
            return Some((Ok(Bytes::from_static(b": connected\n\n")), state));
        }
        loop {
            state.interval.tick().await;
            if *state.shutdown.borrow() {
                return None;
            }
            match state.source.events_since(state.cursor, SSE_REPLAY_BATCH) {
                Ok(events) => {
                    if !events.is_empty() {
                        let mut payload = String::new();
                        for event in events {
                            if let Some(seq) = event.get("seq").and_then(Value::as_i64) {
                                if seq > state.cursor {
                                    state.cursor = seq;
                                }
                            }
                            payload.push_str(&event_frame(&event));
                        }
                        if !payload.is_empty() {
                            return Some((Ok(Bytes::from(payload)), state));
                        }
                    }
                }
                Err(_) => return None,
            }
            if state.last_ping.elapsed() >= SSE_HEARTBEAT {
                state.last_ping = Instant::now();
                return Some((Ok(Bytes::from_static(b": ping\n\n")), state));
            }
        }
    })
}

fn brain_event_response(
    source: Arc<dyn EventSource>,
    since: i64,
    shutdown: watch::Receiver<bool>,
) -> Response<Body> {
    if *shutdown.borrow() {
        return json_response(503, json!({ "error": "Stream closed." }));
    }
    let head = source.event_head().unwrap_or(since).max(0);
    let cursor = since.clamp(0, head);
    let stream = brain_sse_stream(source, cursor, shutdown);
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(CACHE_CONTROL, "no-store")
        .header(CONNECTION, "keep-alive")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn json_response(status: u16, body: Value) -> Response<Body> {
    let payload = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = Response::new(Body::from(payload));
    *response.status_mut() = status;
    response.headers_mut().insert(
        CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    use async_trait::async_trait;
    use axum::http::{HeaderMap, Method};
    use serenity::all::{GuildId, UserId};
    use tempfile::TempDir;

    use crate::runtime::RuntimeOptions;

    const GUILD: &str = "100000000000000000";
    const BOT: &str = "100000000000000001";
    const USER: &str = "400000000000000000";
    const EMPTY_CHANNEL: &str = "300000000000000000";
    const LOBBY: &str = "300000000000000001";

    #[derive(Default, Clone)]
    struct FakeDiscord {
        servers: Vec<Value>,
        members: Vec<Value>,
    }

    #[async_trait]
    impl DiscordSource for FakeDiscord {
        fn servers(&self) -> Vec<Value> {
            self.servers.clone()
        }

        fn members(&self, query: &str) -> Vec<Value> {
            let needle = query.to_lowercase();
            self.members
                .iter()
                .filter(|row| {
                    row.get("displayName")
                        .and_then(Value::as_str)
                        .is_some_and(|name| name.to_lowercase().contains(&needle))
                })
                .cloned()
                .collect()
        }

        fn operator(&self) -> Option<String> {
            Some("200000000000000000".to_string())
        }

        async fn join_call(
            &self,
            guild_id: &str,
            channel_id: &str,
            user_id: &str,
        ) -> Result<String, String> {
            Ok(format!("Joined {guild_id}/{channel_id} as {user_id}"))
        }
    }

    fn fake_guild() -> Value {
        json!({
            "id": GUILD,
            "name": "Test Guild",
            "icon": null,
            "members": 2,
            "voiceChannels": [
                {"id": EMPTY_CHANNEL, "name": "Empty", "members": []},
                {"id": LOBBY, "name": "Lobby", "members": [{"id": USER, "name": "Alex"}]}
            ]
        })
    }

    async fn test_host(discord: FakeDiscord) -> (TempDir, Arc<Host>) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("root");
        let data = dir.path().join("data");
        let runtime = crate::runtime::build(RuntimeOptions {
            root,
            data_dir: data.clone(),
            guild_id: GuildId::new(GUILD.parse().unwrap()),
            bot_id: UserId::new(BOT.parse().unwrap()),
            speech_exe: None,
            operators: Default::default(),
            language: "auto".to_string(),
            asr_model: "parakeet-tdt-0.6b-v3:q8_0".to_string(),
            asr_device: "cpu".to_string(),
            listen_all: true,
            listen_user_ids: Vec::new(),
        })
        .await
        .expect("runtime");
        let host = Host::new(runtime, &data, GUILD, Arc::new(discord));
        (dir, Arc::new(host))
    }

    fn request(
        path: &str,
        method: Method,
        body: Value,
        authorized: bool,
    ) -> BridgeRequest {
        BridgeRequest {
            method,
            path: path.to_string(),
            query: HashMap::new(),
            body,
            authorized,
            headers: HeaderMap::new(),
        }
    }

    fn query_request(
        path: &str,
        method: Method,
        body: Value,
        authorized: bool,
        pairs: &[(&str, &str)],
    ) -> BridgeRequest {
        let mut request = request(path, method, body, authorized);
        for (key, value) in pairs {
            request.query.insert(key.to_string(), value.to_string());
        }
        request
    }

    async fn call(host: &Arc<Host>, request: BridgeRequest) -> (u16, Value) {
        let path = request.path.clone();
        let handler = host
            .routes()
            .route(&path)
            .unwrap_or_else(|| panic!("missing route {path}"));
        match handler(request).await {
            Reply::Body { status, body, .. } => (status, body),
            Reply::Response(_) => panic!("handler returned a raw response for {path}"),
        }
    }

    #[tokio::test]
    async fn routes_cover_the_expected_surface() {
        let (_dir, host) = test_host(FakeDiscord::default()).await;
        let routes = host.routes();
        assert_eq!(routes.len(), ROUTES.len());
        for path in ROUTES {
            assert!(routes.route(path).is_some(), "missing {path}");
        }
        assert!(routes.route("/api/nope").is_none());
        let reply = host
            .handle(request("/api/nope", Method::GET, Value::Null, false))
            .await;
        assert!(matches!(reply, Reply::Body { status: 404, .. }));
    }

    #[tokio::test]
    async fn status_settings_and_power_shapes() {
        let (_dir, host) = test_host(FakeDiscord::default()).await;

        let (status, body) = call(&host, request("/api/status", Method::GET, Value::Null, false)).await;
        assert_eq!(status, 200);
        assert_eq!(body["ok"], true);
        assert_eq!(body["localOnly"], false);
        assert!(body["voice"].is_object());
        assert!(body["model"].is_object());
        assert!(body["model"].get("loaded").is_some());
        assert!(body["modelState"].is_object());
        assert_eq!(body["join"]["pending"], false);
        assert_eq!(body["call"]["inCall"], false);
        assert!(body["uptime"].as_u64().is_some());

        let (_, settings) = call(&host, request("/api/settings", Method::GET, Value::Null, false)).await;
        assert_eq!(settings["ok"], true);
        assert!(settings["values"].is_object());
        assert_eq!(settings["settings"], json!([]));
        assert!(settings.get("localMemory").is_none());

        let (_, settings) = call(&host, request("/api/settings", Method::GET, Value::Null, true)).await;
        assert!(settings["localMemory"].is_object());

        let (status, power) = call(&host, request("/api/power", Method::GET, json!({}), false)).await;
        assert_eq!(status, 200);
        assert_eq!(power["idleUnloadMinutes"], 15);
        assert_eq!(power["callIdleMinutes"], 5);
        assert_eq!(power["callIdleMs"], 0);
        assert_eq!(power["modelLoaded"], false);
        assert!(power["autoDowngrade"].is_boolean());

        let (status, saved) = call(
            &host,
            request(
                "/api/power",
                Method::POST,
                json!({"idleUnloadMinutes": 30}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(saved["idleUnloadMinutes"], 30);
        let file: Value = serde_json::from_slice(
            &std::fs::read(host.data_dir.join("control-settings.json")).expect("settings file"),
        )
        .expect("settings json");
        assert_eq!(file["idleUnloadMinutes"], 30);

        let (status, invalid) = call(
            &host,
            request(
                "/api/power",
                Method::POST,
                json!({"pressureUtilPercent": 101}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 500);
        assert!(invalid["error"].as_str().unwrap().contains("between 0 and 100"));

        let (_, power) = call(&host, request("/api/power", Method::GET, json!({}), false)).await;
        assert_eq!(power["idleUnloadMinutes"], 30);
    }

    #[tokio::test]
    async fn identity_and_personality_round_trip() {
        let (_dir, host) = test_host(FakeDiscord::default()).await;

        let (status, identity) = call(&host, request("/api/identity", Method::GET, Value::Null, false)).await;
        assert_eq!(status, 200);
        assert_eq!(identity["name"], "Kiku");

        let (status, saved) = call(
            &host,
            request("/api/identity", Method::POST, json!({"name": "Aiko"}), true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(saved["name"], "Aiko");
        let (_, identity) = call(&host, request("/api/identity", Method::GET, Value::Null, false)).await;
        assert_eq!(identity["name"], "Aiko");

        let (status, _) = call(&host, request("/api/personality", Method::GET, Value::Null, false)).await;
        assert_eq!(status, 401);

        let (status, view) = call(&host, request("/api/personality", Method::GET, Value::Null, true)).await;
        assert_eq!(status, 200);
        assert_eq!(view["scope"], "@bot");
        assert_eq!(view["mode"], "manual");
        assert!(view["presets"].as_array().unwrap().iter().any(|p| p == "warm"));
        assert_eq!(view["history"], json!([]));

        let (status, view) = call(
            &host,
            request(
                "/api/personality",
                Method::POST,
                json!({"mode": "adaptive", "stable": {"humor": "dry"}}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(view["mode"], "adaptive");
        assert_eq!(view["stable"]["humor"], "dry");
        assert_eq!(view["history"].as_array().unwrap().len(), 1);

        let id = view["history"][0]["id"].as_str().unwrap().to_string();
        let (status, reverted) = call(
            &host,
            request(
                "/api/personality/revert",
                Method::POST,
                json!({"id": id}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(reverted["ok"], true);
    }

    #[tokio::test]
    async fn call_join_validates_and_leave_is_honest() {
        let (_dir, host) = test_host(FakeDiscord {
            servers: vec![fake_guild()],
            members: vec![json!({
                "id": USER,
                "username": "alex",
                "displayName": "Alex",
                "guildId": GUILD,
                "guildName": "Test Guild"
            })],
        })
        .await;

        let (status, error) = call(
            &host,
            request("/api/call/join", Method::POST, json!({}), true),
        )
        .await;
        assert_eq!(status, 500);
        assert_eq!(error["error"], "Unknown server.");

        let (status, error) = call(
            &host,
            request(
                "/api/call/join",
                Method::POST,
                json!({"guildId": GUILD, "channelId": "399999999999999999"}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 500);
        assert_eq!(error["error"], "Unknown voice channel.");

        let (status, error) = call(
            &host,
            request(
                "/api/call/join",
                Method::POST,
                json!({"guildId": GUILD, "channelId": EMPTY_CHANNEL}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 500);
        assert!(error["error"].as_str().unwrap().contains("Nobody is in that voice channel"));

        let (status, error) = call(
            &host,
            request(
                "/api/call/join",
                Method::POST,
                json!({"userId": "499999999999999999"}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 500);
        assert!(error["error"].as_str().unwrap().contains("not in a voice channel"));

        let (status, joined) = call(
            &host,
            request("/api/call/join", Method::POST, json!({"userId": USER}), true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(joined["pending"], true);
        assert_eq!(joined["notices"][0], "Loading models and joining the call…");
        assert_eq!(joined["call"]["inCall"], false);

        for _ in 0..100 {
            if host.join_state()["pending"].as_bool() != Some(true) {
                break;
            }
            tokio::task::yield_now().await;
        }
        let join = host.join_state();
        assert_eq!(join["pending"], false);
        assert!(join["message"].as_str().unwrap().contains("Joined"));

        let (status, left) = call(
            &host,
            request("/api/call/leave", Method::POST, json!({}), true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(left["notices"][0], "Not in a call.");
        assert_eq!(left["call"]["inCall"], false);

        let (status, _) = call(&host, request("/api/call/join", Method::POST, json!({}), false)).await;
        assert_eq!(status, 401);
    }

    #[tokio::test]
    async fn models_list_recommend_stub_and_unload_job() {
        let (_dir, host) = test_host(FakeDiscord::default()).await;

        let (status, models) = call(&host, request("/api/models", Method::GET, Value::Null, false)).await;
        assert_eq!(status, 200);
        assert_eq!(models["ok"], true);
        assert!(models["models"].is_array());
        assert!(models["conversation"].is_object());
        assert!(matches!(models["mode"].as_str(), Some("cascade" | "semi-full-duplex")));

        let (status, recommend) = call(
            &host,
            request("/api/models/recommend", Method::GET, Value::Null, false),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(recommend["ok"], false);
        assert_eq!(recommend["error"], "Not ported: model recommendations");

        let (status, error) = call(
            &host,
            request("/api/models/activate", Method::POST, json!({"id": "nope"}), true),
        )
        .await;
        assert_eq!(status, 500);
        assert_eq!(error["error"], "Unknown model.");

        let (status, error) = call(
            &host,
            request("/api/models/activate", Method::POST, json!({}), true),
        )
        .await;
        assert_eq!(status, 500);
        assert_eq!(error["error"], "Model id required.");

        let (status, jobs) = call(&host, request("/api/models/jobs", Method::GET, Value::Null, false)).await;
        assert_eq!(status, 200);
        assert_eq!(jobs["ok"], true);
        assert_eq!(jobs["running"], false);

        let (status, error) = call(
            &host,
            request(
                "/api/models/jobs",
                Method::POST,
                json!({"action": "nope", "id": "haru-q6"}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 500);
        assert_eq!(error["error"], "Unknown model action.");

        let (status, resident) = call(
            &host,
            request("/api/models/resident", Method::GET, Value::Null, true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(resident["ok"], false);
        assert_eq!(resident["error"], "Not ported: resident model inventory");

        let (status, started) = call(
            &host,
            request("/api/models/unload", Method::POST, json!({}), true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(started["ok"], true);

        let mut state = json!({});
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let (_, body) = call(
                &host,
                request("/api/models/unload/status", Method::GET, Value::Null, false),
            )
            .await;
            state = body;
            if state["done"].as_bool() == Some(true) {
                break;
            }
        }
        assert_eq!(state["done"], true);
        assert_eq!(state["running"], false);
    }

    #[tokio::test]
    async fn stubs_are_explicit_and_local_reads_are_private() {
        let (_dir, host) = test_host(FakeDiscord {
            servers: vec![fake_guild()],
            members: vec![json!({
                "id": USER,
                "username": "alex",
                "displayName": "Alex",
                "guildId": GUILD,
                "guildName": "Test Guild"
            })],
        })
        .await;

        let (status, local) = call(
            &host,
            request("/api/call/local", Method::POST, json!({}), true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(local["ok"], false);
        assert_eq!(local["error"], "Not ported: local microphone calls");

        let (status, test_studio) = call(
            &host,
            request("/api/test-studio", Method::GET, Value::Null, false),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(test_studio["error"], "Not ported: test studio");

        let (status, channel) = call(
            &host,
            request("/api/channel-debug", Method::GET, Value::Null, true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(channel["error"], "Not ported: channel debug");

        let (status, timing) = call(
            &host,
            request("/api/live-timing", Method::GET, Value::Null, true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(timing["timing"], Value::Null);
        assert_eq!(timing["playback"], Value::Null);

        let (status, drive) = call(
            &host,
            request("/api/waifu/drive", Method::POST, json!({}), true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(drive["inCall"], false);
        assert_eq!(drive["mouth"], 0.0);

        let (status, graph) = call(
            &host,
            request("/api/brain/graph", Method::GET, Value::Null, true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(graph["ok"], true);
        assert!(graph["nodes"].is_array());

        let (status, stream) = call(
            &host,
            request("/api/brain/events/stream", Method::GET, Value::Null, true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(stream["error"], "Not ported: brain event stream");

        let (status, _) = call(
            &host,
            request("/api/servers", Method::GET, Value::Null, false),
        )
        .await;
        assert_eq!(status, 401);

        let (status, servers) = call(
            &host,
            request("/api/servers", Method::GET, Value::Null, true),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(servers["servers"].as_array().unwrap().len(), 1);

        let (status, members) = call(
            &host,
            query_request(
                "/api/members",
                Method::GET,
                Value::Null,
                true,
                &[("q", "alex")],
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(members["members"].as_array().unwrap().len(), 1);

        let (status, _) = call(&host, request("/api/tts", Method::GET, Value::Null, false)).await;
        assert_eq!(status, 401);

        let (status, view) = call(&host, request("/api/tts", Method::GET, Value::Null, true)).await;
        assert_eq!(status, 200);
        assert_eq!(view["ok"], true);
        assert!(view["model"].is_string());

        let (status, error) = call(
            &host,
            request(
                "/api/tts",
                Method::POST,
                json!({"action": "nope"}),
                true,
            ),
        )
        .await;
        assert_eq!(status, 500);
        assert!(error["error"].as_str().unwrap().contains("Unknown TTS action"));
    }}