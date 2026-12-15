//! Resident model inventory, unload orchestration and background model jobs,
//! ported from `src/model-resident.js`, `src/model-unload.js` and
//! `src/model-jobs.js`.
//!
//! Only worker handles owned by this host are managed. External ports and
//! other programs are never stopped or assigned to a model by inference or
//! filename. There is no PowerShell unload helper here: the unload plan and
//! the registered-process report are ordinary data that the control bridge can
//! display and the caller can execute with its own platform adapter.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::live_model_changes::{
    CallSnapshot, LiveModelChanges, ModelChangeError, ModelRole, OffloadRole, RunFn,
};

/// A lifecycle or unload failure with a user-facing message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleError(String);

impl LifecycleError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }

    pub fn to_value(&self) -> Value {
        json!({ "error": self.0 })
    }
}

impl std::fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LifecycleError {}

pub type Result<T> = std::result::Result<T, LifecycleError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(LifecycleError::new(message))
}

impl From<ModelChangeError> for LifecycleError {
    fn from(error: ModelChangeError) -> Self {
        Self(error.message().to_string())
    }
}

impl From<LifecycleError> for ModelChangeError {
    fn from(error: LifecycleError) -> Self {
        Self::new(error.message())
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

fn truncate(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

/// One child process owned by this host.
#[async_trait]
pub trait Worker: Send + Sync {
    fn pid(&self) -> Option<u32>;
    fn alive(&self) -> bool;
    /// Wait until the process exits or the timeout elapses. True is the only
    /// confirmation that its memory can be accounted for.
    async fn wait_exit(&self, timeout: Duration) -> bool;
}

/// GPU process memory by PID. A missing PID is unknown, never zero usage.
#[async_trait]
pub trait GpuProcesses: Send + Sync {
    async fn usage(&self) -> HashMap<u32, Option<f64>>;
}

pub struct NoGpuProcesses;

#[async_trait]
impl GpuProcesses for NoGpuProcesses {
    async fn usage(&self) -> HashMap<u32, Option<f64>> {
        HashMap::new()
    }
}

/// The model roster (`catalog.models` plus `apiVoices`).
#[async_trait]
pub trait Roster: Send + Sync {
    async fn roster(&self) -> Value;
}

/// The connected call, reduced to the fields inventory and unload need.
pub trait LiveLease: Send + Sync {
    fn current(&self) -> Option<CallSnapshot>;
}

pub struct NoLiveLease;

impl LiveLease for NoLiveLease {
    fn current(&self) -> Option<CallSnapshot> {
        None
    }
}

impl LiveLease for crate::live_model_changes::CallSessions {
    fn current(&self) -> Option<CallSnapshot> {
        crate::live_model_changes::CallSessions::current(self).map(|call| call.snapshot())
    }
}

/// The active speech-to-speech model manager.
#[async_trait]
pub trait ManagedSpeech: Send + Sync {
    fn active_id(&self) -> Option<String>;
    fn client(&self) -> Option<Arc<dyn Worker>>;
    fn info_device(&self) -> Option<String>;
    fn switching(&self) -> bool;
    async fn unload(&self) -> Result<()>;
    fn last_unload_released(&self) -> Option<bool>;
}

/// One local text worker (`dialog` or `brain`).
#[derive(Clone)]
pub struct TextWorker {
    pub id: String,
    pub role: String,
    pub device: Option<String>,
    pub worker: Arc<dyn Worker>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnloadAllReport {
    pub unloaded: Vec<String>,
    pub warnings: Vec<String>,
}

#[async_trait]
pub trait TextModelWorkers: Send + Sync {
    fn running(&self) -> Vec<TextWorker>;
    async fn unload_role(&self, role: &str) -> Result<()>;
    async fn unload_all(&self) -> UnloadAllReport;
}

/// One voice worker. A transient worker is always a CPU fallback.
#[derive(Clone)]
pub struct TtsWorker {
    pub model: String,
    pub worker: Arc<dyn Worker>,
    pub device: String,
    pub transient: bool,
}

pub trait TtsWorkers: Send + Sync {
    fn persistent(&self) -> Option<TtsWorker>;
    fn transient(&self) -> Option<TtsWorker>;
    fn stop_worker(&self);
    fn stop_transient(&self);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PauseReport {
    pub stopped: usize,
    pub unconfirmed: usize,
}

#[async_trait]
pub trait AsrWorkers: Send + Sync {
    fn workers(&self) -> Vec<Arc<dyn Worker>>;
    fn device(&self) -> String;
    fn backend(&self) -> String;
    fn paused(&self) -> bool;
    /// The configured speech.cpp executable, when the runtime exposes one.
    fn exe(&self) -> Option<String>;
    async fn pause(&self) -> Result<PauseReport>;
}

pub trait EmbeddingWorker: Send + Sync {
    fn worker(&self) -> Option<Arc<dyn Worker>>;
    fn stop(&self);
}

pub trait CascadeState: Send + Sync {
    fn dead(&self) -> bool;
}

pub trait CascadeUnload: Send + Sync {
    fn cancel_all(&self);
    fn mark_dead(&self);
}

pub type StopFuture = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'static>>;
pub type StopRun = Box<dyn FnOnce() -> StopFuture + Send + 'static>;

/// Narrow seam between lifecycle orchestration and [`LiveModelChanges`].
#[async_trait]
pub trait ModelChanges: Send + Sync {
    fn busy(&self) -> bool;
    async fn offload(&self, session: &CallSnapshot, role: &str, run: StopRun) -> Result<Value>;
    async fn resume(&self, session: &CallSnapshot) -> Result<Value>;
    async fn change(
        &self,
        session: &CallSnapshot,
        roles: &[String],
        run: StopRun,
        unload: bool,
    ) -> Result<Value>;
}

fn handle_for_changes(
    changes: &LiveModelChanges,
    session: &CallSnapshot,
) -> Result<crate::live_model_changes::CallHandle> {
    let current = changes
        .session()
        .ok_or_else(|| LifecycleError::new("Call changed. Refresh Loaded models."))?;
    if current.id() != session.id {
        return fail("Call changed. Refresh Loaded models.");
    }
    Ok(current)
}

#[async_trait]
impl ModelChanges for LiveModelChanges {
    fn busy(&self) -> bool {
        LiveModelChanges::busy(self)
    }

    async fn offload(&self, session: &CallSnapshot, role: &str, run: StopRun) -> Result<Value> {
        let handle = handle_for_changes(self, session)?;
        let inner: RunFn = Box::new(move || {
            Box::pin(async move { run().await.map_err(ModelChangeError::from) })
        });
        LiveModelChanges::offload(self, Some(&handle), OffloadRole::parse(role), inner)
            .await
            .map_err(LifecycleError::from)
    }

    async fn resume(&self, session: &CallSnapshot) -> Result<Value> {
        let handle = handle_for_changes(self, session)?;
        LiveModelChanges::resume(self, &handle)
            .await
            .map_err(LifecycleError::from)
    }

    async fn change(
        &self,
        session: &CallSnapshot,
        roles: &[String],
        run: StopRun,
        unload: bool,
    ) -> Result<Value> {
        let handle = handle_for_changes(self, session)?;
        let roles: Vec<ModelRole> = roles.iter().filter_map(|role| ModelRole::parse(role)).collect();
        let inner: RunFn = Box::new(move || {
            Box::pin(async move { run().await.map_err(ModelChangeError::from) })
        });
        LiveModelChanges::change(self, &handle, &roles, unload, inner)
            .await
            .map_err(LifecycleError::from)
    }
}

pub type PauseFuture = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'static>>;
pub type PauseRun = Box<dyn FnOnce() -> PauseFuture + Send + 'static>;

#[async_trait]
pub trait PauseModel: Send + Sync {
    async fn pause_model(&self, run: PauseRun) -> Result<Value>;
}

/// Registered-process report. This is data, not a platform helper.
#[async_trait]
pub trait ServerUnloader: Send + Sync {
    async fn unload(&self) -> UnloadAllReport;
}

pub struct NoServerUnloader;

#[async_trait]
impl ServerUnloader for NoServerUnloader {
    async fn unload(&self) -> UnloadAllReport {
        UnloadAllReport::default()
    }
}

#[async_trait]
pub trait PortProbe: Send + Sync {
    async fn open(&self, port: u16) -> bool;
}

pub struct NoPortProbe;

#[async_trait]
impl PortProbe for NoPortProbe {
    async fn open(&self, _port: u16) -> bool {
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CascadePort {
    pub port: u16,
    pub label: String,
}

fn configured_port(value: Option<&Value>, fallback: u16) -> u16 {
    let Some(value) = value else {
        return fallback;
    };
    let parsed = value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse::<u64>().ok()));
    match parsed {
        Some(port) if (1..65_535).contains(&port) => port as u16,
        _ => fallback,
    }
}

/// Resolve the dialog/brain ports from an already parsed `default.json`.
pub fn cascade_server_ports(config: Option<&Value>) -> Vec<CascadePort> {
    let dialog = configured_port(
        config.and_then(|config| config.get("dialog")).and_then(|dialog| dialog.get("port")),
        8081,
    );
    let brain = configured_port(
        config.and_then(|config| config.get("brain")).and_then(|brain| brain.get("port")),
        8082,
    );
    vec![
        CascadePort { port: dialog, label: "Dialog".to_string() },
        CascadePort { port: brain, label: "Brain".to_string() },
    ]
}

/// Read the configured cascade ports from `Brain_Cascade_Starter/config/default.json`.
pub fn read_cascade_ports(root: &Path) -> Vec<CascadePort> {
    let path = root
        .join("Brain_Cascade_Starter")
        .join("config")
        .join("default.json");
    let config = std::fs::read_to_string(path)
        .ok()
        .and_then(|body| serde_json::from_str::<Value>(&body).ok());
    cascade_server_ports(config.as_ref())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct JobInfo {
    pub running: bool,
    pub phase: String,
    pub action: Option<String>,
    pub id: Option<String>,
    pub label: Option<String>,
    pub started: Option<i64>,
    pub finished: Option<i64>,
    pub result: Option<Value>,
    pub error: Option<String>,
}

impl JobInfo {
    pub fn to_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        value.insert("running".to_string(), Value::Bool(self.running));
        if !self.phase.is_empty() {
            value.insert("phase".to_string(), Value::String(self.phase.clone()));
        }
        if let Some(action) = &self.action {
            value.insert("action".to_string(), Value::String(action.clone()));
        }
        if let Some(id) = &self.id {
            value.insert("id".to_string(), Value::String(id.clone()));
        }
        if let Some(label) = &self.label {
            value.insert("label".to_string(), Value::String(label.clone()));
        }
        if let Some(started) = self.started {
            value.insert("started".to_string(), Value::from(started));
        }
        if let Some(finished) = self.finished {
            value.insert("finished".to_string(), Value::from(finished));
        }
        if let Some(result) = &self.result {
            value.insert("result".to_string(), result.clone());
        }
        if let Some(error) = &self.error {
            value.insert("error".to_string(), Value::String(error.clone()));
        }
        Value::Object(value)
    }
}

#[derive(Clone)]
struct Retiring {
    worker: Arc<dyn Worker>,
    device: String,
}

#[derive(Clone)]
struct Resident {
    id: String,
    label: String,
    role: String,
    device: String,
    estimate_mb: Option<f64>,
    children: Vec<Arc<dyn Worker>>,
    reason: String,
}

/// Static wiring for [`ResidentModels`].
pub struct ResidentModelsConfig {
    pub roster: Arc<dyn Roster>,
    pub live: Option<Arc<dyn LiveLease>>,
    pub manager: Option<Arc<dyn ManagedSpeech>>,
    pub text_models: Option<Arc<dyn TextModelWorkers>>,
    pub tts: Option<Arc<dyn TtsWorkers>>,
    pub asr: Option<Arc<dyn AsrWorkers>>,
    pub embedding: Option<Arc<dyn EmbeddingWorker>>,
    pub cascade: Option<Arc<dyn CascadeState>>,
    pub changes: Option<Arc<dyn ModelChanges>>,
    pub pipeline: Arc<dyn Fn() -> String + Send + Sync>,
    pub busy: Arc<dyn Fn() -> bool + Send + Sync>,
    pub reserve: Arc<dyn Fn() + Send + Sync>,
    pub release: Arc<dyn Fn() + Send + Sync>,
    pub gpu_processes: Arc<dyn GpuProcesses>,
}

impl ResidentModelsConfig {
    pub fn new(roster: Arc<dyn Roster>) -> Self {
        Self {
            roster,
            live: None,
            manager: None,
            text_models: None,
            tts: None,
            asr: None,
            embedding: None,
            cascade: None,
            changes: None,
            pipeline: Arc::new(|| "cascade".to_string()),
            busy: Arc::new(|| false),
            reserve: Arc::new(|| {}),
            release: Arc::new(|| {}),
            gpu_processes: Arc::new(NoGpuProcesses),
        }
    }
}

/// Inventory and single-model unload for workers owned by this host.
pub struct ResidentModels {
    roster: Arc<dyn Roster>,
    live: Option<Arc<dyn LiveLease>>,
    manager: Option<Arc<dyn ManagedSpeech>>,
    text_models: Option<Arc<dyn TextModelWorkers>>,
    tts: Option<Arc<dyn TtsWorkers>>,
    asr: Option<Arc<dyn AsrWorkers>>,
    embedding: Option<Arc<dyn EmbeddingWorker>>,
    cascade: Option<Arc<dyn CascadeState>>,
    changes: Option<Arc<dyn ModelChanges>>,
    pipeline: Arc<dyn Fn() -> String + Send + Sync>,
    busy: Arc<dyn Fn() -> bool + Send + Sync>,
    reserve: Arc<dyn Fn() + Send + Sync>,
    release: Arc<dyn Fn() + Send + Sync>,
    gpu_processes: Arc<dyn GpuProcesses>,
    job: Arc<Mutex<JobInfo>>,
    retiring: Mutex<HashMap<String, Retiring>>,
}

impl ResidentModels {
    pub fn new(config: ResidentModelsConfig) -> Arc<Self> {
        Arc::new(Self {
            roster: config.roster,
            live: config.live,
            manager: config.manager,
            text_models: config.text_models,
            tts: config.tts,
            asr: config.asr,
            embedding: config.embedding,
            cascade: config.cascade,
            changes: config.changes,
            pipeline: config.pipeline,
            busy: config.busy,
            reserve: config.reserve,
            release: config.release,
            gpu_processes: config.gpu_processes,
            job: Arc::new(Mutex::new(JobInfo::default())),
            retiring: Mutex::new(HashMap::new()),
        })
    }

    fn job_lock(&self) -> std::sync::MutexGuard<'_, JobInfo> {
        match self.job.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn status(&self) -> JobInfo {
        self.job_lock().clone()
    }

    fn handles(&self, models: &[Value]) -> Vec<Resident> {
        let mut entries: Vec<Resident> = Vec::new();
        let row_for = |id: &str| {
            models
                .iter()
                .find(|model| string_at(model, "id").as_deref() == Some(id))
        };

        if let Some(manager) = &self.manager {
            if let Some(client) = manager.client() {
                if client.alive() {
                    if let Some(active) = manager.active_id() {
                        if !active.is_empty() {
                            let row = row_for(&active);
                            entries.push(Resident {
                                label: row
                                    .and_then(|row| string_at(row, "label"))
                                    .unwrap_or_else(|| active.clone()),
                                role: role_of(row, &active),
                                device: manager.info_device().unwrap_or_else(|| "unknown".to_string()),
                                estimate_mb: row.and_then(|row| number_at(row, "vramEstimateMb")),
                                id: active,
                                children: vec![client],
                                reason: String::new(),
                            });
                        }
                    }
                }
            }
        }

        if let Some(text) = &self.text_models {
            for record in text.running() {
                if !record.worker.alive() {
                    continue;
                }
                let device = if record.role == "brain" {
                    "cpu".to_string()
                } else {
                    record.device.clone().unwrap_or_else(|| "unknown".to_string())
                };
                let row = row_for(&record.id);
                entries.push(Resident {
                    label: row
                        .and_then(|row| string_at(row, "label"))
                        .unwrap_or_else(|| record.id.clone()),
                    role: role_of(row, &record.id),
                    device,
                    estimate_mb: row.and_then(|row| number_at(row, "vramEstimateMb")),
                    id: record.id,
                    children: vec![record.worker],
                    reason: String::new(),
                });
            }
        }

        if let Some(tts) = &self.tts {
            if let Some(worker) = tts.persistent() {
                if worker.worker.alive() {
                    let id = format!("tts-{}", worker.model);
                    let row = row_for(&id);
                    entries.push(Resident {
                        label: row
                            .and_then(|row| string_at(row, "label"))
                            .unwrap_or_else(|| id.clone()),
                        role: role_of(row, &id),
                        device: worker.device,
                        estimate_mb: row.and_then(|row| number_at(row, "vramEstimateMb")),
                        id,
                        children: vec![worker.worker],
                        reason: String::new(),
                    });
                }
            }
            if let Some(worker) = tts.transient() {
                if worker.worker.alive() {
                    let id = format!("tts-{}", worker.model);
                    let row = row_for(&id);
                    entries.push(Resident {
                        label: row
                            .and_then(|row| string_at(row, "label"))
                            .unwrap_or_else(|| id.clone()),
                        role: role_of(row, &id),
                        device: "cpu".to_string(),
                        estimate_mb: row.and_then(|row| number_at(row, "vramEstimateMb")),
                        id,
                        children: vec![worker.worker],
                        reason: String::new(),
                    });
                }
            }
        }

        if let Some(asr) = &self.asr {
            let children = unique_alive(asr.workers());
            if !children.is_empty() {
                let selected = models.iter().find(|model| {
                    truthy_at(model, "component")
                        && string_at(model, "role").as_deref() == Some("asr")
                        && truthy_at(model, "active")
                });
                let id = selected
                    .and_then(|model| string_at(model, "id"))
                    .unwrap_or_else(|| "asr-worker".to_string());
                let row = row_for(&id);
                entries.push(Resident {
                    label: row
                        .and_then(|row| string_at(row, "label"))
                        .unwrap_or_else(|| "Speech recognition worker (model unknown)".to_string()),
                    role: role_of(row, &id),
                    device: if asr.backend() == "transcribe.cpp" {
                        "cpu".to_string()
                    } else {
                        asr.device()
                    },
                    estimate_mb: row.and_then(|row| number_at(row, "vramEstimateMb")),
                    id,
                    children,
                    reason: String::new(),
                });
            }
        }

        if let Some(embedding) = &self.embedding {
            if let Some(worker) = embedding.worker() {
                if worker.alive() {
                    let id = "embedding-e5-small";
                    let row = row_for(id);
                    entries.push(Resident {
                        id: id.to_string(),
                        label: row
                            .and_then(|row| string_at(row, "label"))
                            .unwrap_or_else(|| id.to_string()),
                        role: "embedding".to_string(),
                        device: "cpu".to_string(),
                        estimate_mb: None,
                        children: vec![worker],
                        reason: String::new(),
                    });
                }
            }
        }

        let retiring = match self.retiring.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        for (id, record) in retiring {
            if !record.worker.alive() {
                continue;
            }
            if let Some(existing) = entries.iter_mut().find(|entry| entry.id == id) {
                if !existing
                    .children
                    .iter()
                    .any(|child| Arc::ptr_eq(child, &record.worker))
                {
                    existing.children.push(record.worker);
                }
                existing.reason = "Stopping; termination not yet confirmed.".to_string();
            } else {
                let row = row_for(&id);
                entries.push(Resident {
                    label: row
                        .and_then(|row| string_at(row, "label"))
                        .unwrap_or_else(|| {
                            if id == "asr-worker" {
                                "Speech recognition worker (model unknown)".to_string()
                            } else {
                                id.clone()
                            }
                        }),
                    role: role_of(row, &id),
                    device: record.device,
                    estimate_mb: row.and_then(|row| number_at(row, "vramEstimateMb")),
                    id,
                    children: vec![record.worker],
                    reason: "Stopping; termination not yet confirmed.".to_string(),
                });
            }
        }

        entries
    }

    /// One inventory snapshot with measured memory, requirements and pause
    /// state. Concurrent jobs are reflected as a busy reason, not a second job.
    pub async fn snapshot(&self) -> Value {
        let catalog = self.roster.roster().await;
        let mut models = array_at(&catalog, "models");
        models.extend(array_at(&catalog, "apiVoices"));
        let entries = self.handles(&models);
        let usage = self.gpu_processes.usage().await;

        let mut owners: HashMap<u32, usize> = HashMap::new();
        for entry in &entries {
            for child in &entry.children {
                if let Some(pid) = child.pid() {
                    *owners.entry(pid).or_insert(0) += 1;
                }
            }
        }

        let busy = (self.busy)()
            || self.status().running
            || self.changes.as_ref().is_some_and(|changes| changes.busy());

        let residents: Vec<Value> = entries
            .iter()
            .map(|entry| {
                let pids: Vec<Option<u32>> = entry
                    .children
                    .iter()
                    .map(|child| child.pid())
                    .collect();
                let measured = !pids.is_empty()
                    && pids.iter().all(|pid| {
                        pid.is_some_and(|pid| {
                            owners.get(&pid) == Some(&1)
                                && usage.get(&pid).is_some_and(|value| value.is_some())
                        })
                    });
                let is_cpu = entry.device.to_lowercase().contains("cpu");
                let memory_source = if is_cpu {
                    "cpu"
                } else if measured {
                    "measured"
                } else {
                    "unknown"
                };
                let memory_mb = if is_cpu {
                    Some(0.0)
                } else if measured {
                    Some(
                        pids.iter()
                            .filter_map(|pid| pid.and_then(|pid| usage.get(&pid).and_then(|value| *value)))
                            .sum::<f64>(),
                    )
                } else {
                    None
                };
                let shared = pids
                    .iter()
                    .any(|pid| pid.is_some_and(|pid| owners.get(&pid).is_some_and(|count| *count > 1)));
                let reason = if !entry.reason.is_empty() {
                    entry.reason.clone()
                } else if shared {
                    "This worker is shared by multiple models.".to_string()
                } else if busy {
                    "Wait for the current operation to finish.".to_string()
                } else {
                    String::new()
                };
                json!({
                    "id": entry.id,
                    "label": entry.label,
                    "role": entry.role,
                    "device": entry.device,
                    "memoryMb": memory_mb,
                    "memorySource": memory_source,
                    "estimateMb": entry.estimate_mb,
                    "unloadable": !busy && entry.reason.is_empty() && !shared,
                    "reason": reason,
                })
            })
            .collect();

        let current = self.live.as_ref().and_then(|live| live.current());
        let call_active = current.as_ref().is_some_and(|call| !call.closed);
        let pipeline = current
            .as_ref()
            .map(|call| call.pipeline.clone())
            .unwrap_or_else(|| (self.pipeline)());
        let roles: Vec<&str> = if pipeline == "cascade" {
            vec!["asr", "dialog", "tts"]
        } else {
            vec!["speech-to-speech"]
        };

        let voice_shared = models.iter().any(|model| {
            string_at(model, "id").as_deref() == Some("tts-kiku-lab")
                && truthy_at(model, "active")
                && truthy_at(model, "loaded")
                && model
                    .get("resources")
                    .and_then(|resources| resources.get("labRouting"))
                    .and_then(|routing| routing.get("dialog"))
                    .and_then(Value::as_str)
                    == Some("shared")
        });
        let dialog_shared = models.iter().any(|model| {
            string_at(model, "id").as_deref() == Some("lab-shared-dialog")
                && truthy_at(model, "active")
                && truthy_at(model, "loaded")
        });
        let shared_lab = voice_shared && dialog_shared;

        let mut requirements = Vec::new();
        let mut blocked_requirement = false;
        let mut paused_requirement = false;
        let mut unloaded_requirement = false;

        for role in roles {
            if role == "dialog" && shared_lab {
                continue;
            }
            let selected: Vec<&Value> = models
                .iter()
                .filter(|model| {
                    role_of(Some(model), &string_at(model, "id").unwrap_or_default()) == role
                        && truthy_at(model, "active")
                })
                .collect();
            if selected.len() != 1 {
                blocked_requirement = true;
                requirements.push(json!({
                    "role": role,
                    "id": Value::Null,
                    "label": Value::Null,
                    "state": "missing_selection",
                }));
                continue;
            }
            let model = selected[0];
            let id = string_at(model, "id");
            let label = string_at(model, "label");
            let backend = string_at(model, "backend").unwrap_or_default();
            let configuration_issue = string_at(model, "configurationIssue").unwrap_or_default();
            let runtime_ready = model.get("runtimeReady").and_then(Value::as_bool);
            let support_status = model
                .get("support")
                .and_then(|support| support.get("status"))
                .and_then(Value::as_str);
            let state = if backend == "API" && !configuration_issue.is_empty() {
                "needs_voice"
            } else if !truthy_at(model, "installed") {
                "missing_files"
            } else if runtime_ready == Some(false)
                || (role == "asr"
                    && runtime_ready != Some(true)
                    && self.asr.as_ref().and_then(|asr| asr.exe()).as_deref() == Some(""))
            {
                "missing_runtime"
            } else if support_status.is_some_and(|status| {
                !matches!(status, "supported" | "experimental")
            }) {
                "unsupported"
            } else if !configuration_issue.is_empty() {
                "needs_voice"
            } else if call_active
                && (current
                    .as_ref()
                    .is_some_and(|call| call.paused_roles.iter().any(|paused| paused == role))
                    || (role == "asr" && self.asr.as_ref().is_some_and(|asr| asr.paused()))
                    || (pipeline == "cascade"
                        && self.cascade.as_ref().is_some_and(|cascade| cascade.dead()))
                    || (role == "speech-to-speech"
                        && current.as_ref().is_some_and(|call| call.model_paused)))
            {
                "paused"
            } else if id.as_ref().is_some_and(|id| {
                entries.iter().any(|entry| &entry.id == id)
            }) {
                "loaded"
            } else if role == "asr" || role == "tts" || backend == "API" {
                "on_demand"
            } else {
                "not_loaded"
            };
            match state {
                "missing_selection" | "missing_files" | "missing_runtime" | "unsupported"
                | "needs_voice" => blocked_requirement = true,
                "paused" => paused_requirement = true,
                "not_loaded" => unloaded_requirement = true,
                _ => {}
            }
            requirements.push(json!({
                "role": role,
                "id": id,
                "label": label,
                "state": state,
            }));
        }

        let state = if blocked_requirement {
            "blocked"
        } else if paused_requirement {
            "paused"
        } else if current.as_ref().is_some_and(|call| call.setup_pending) {
            "warming"
        } else if unloaded_requirement {
            if call_active { "blocked" } else { "standby" }
        } else {
            "configured"
        };

        let paused_roles = if call_active {
            current
                .as_ref()
                .map(|call| call.paused_roles.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let can_resume = self.changes.is_some() && !paused_roles.is_empty() && !busy;

        json!({
            "pipeline": pipeline,
            "callActive": call_active,
            "state": state,
            "requirements": requirements,
            "models": residents,
            "unloadJob": self.status().to_value(),
            "pausedRoles": paused_roles,
            "canResume": can_resume,
        })
    }

    pub fn start(self: &Arc<Self>, id: &str) -> Result<JobInfo> {
        if id.is_empty() || id.len() > 120 {
            return fail("Choose a loaded model.");
        }
        self.begin(Some(id.to_string()), false)
    }

    pub fn resume(self: &Arc<Self>) -> Result<JobInfo> {
        self.begin(None, true)
    }

    fn begin(self: &Arc<Self>, id: Option<String>, resuming: bool) -> Result<JobInfo> {
        if self.status().running || (self.busy)() || self.changes.as_ref().is_some_and(|changes| changes.busy()) {
            return fail("Wait for the current operation to finish.");
        }
        let session = self.live.as_ref().and_then(|live| live.current());
        if resuming
            && (self.changes.is_none()
                || session.as_ref().is_none_or(|session| session.paused_roles.is_empty()))
        {
            return fail("No call models are paused.");
        }
        (self.reserve)();
        {
            let mut job = self.job_lock();
            *job = JobInfo {
                running: true,
                phase: if resuming { "resuming".to_string() } else { "unloading".to_string() },
                id: id.clone(),
                started: Some(now_ms()),
                ..JobInfo::default()
            };
        }
        let snapshot = self.status();

        let me = self.clone();
        let job = self.job.clone();
        let changes = self.changes.clone();
        tokio::spawn(async move {
            let outcome = if resuming {
                match (changes, session) {
                    (Some(changes), Some(session)) => changes.resume(&session).await,
                    _ => fail("No call models are paused."),
                }
            } else {
                me.unload(id.as_deref().unwrap_or_default(), session).await
            };
            {
                let mut job = match job.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                job.running = false;
                job.finished = Some(now_ms());
                match outcome {
                    Ok(result) => {
                        job.phase = "done".to_string();
                        job.result = Some(result);
                    }
                    Err(error) => {
                        job.phase = "error".to_string();
                        job.error = Some(truncate(error.message(), 300));
                    }
                }
            }
            (me.release)();
        });
        Ok(snapshot)
    }

    /// Unload one owned model after validating that the identifier still
    /// belongs to this host and to the same call.
    pub async fn unload(self: &Arc<Self>, id: &str, session: Option<CallSnapshot>) -> Result<Value> {
        let models = array_at(&self.roster.roster().await, "models");
        let entries = self.handles(&models);
        let Some(target) = entries.iter().find(|entry| entry.id == id).cloned() else {
            return fail("This model is no longer loaded by Kiku. Refresh the list.");
        };
        if !target.reason.is_empty() {
            return fail(target.reason.clone());
        }
        let pids: Vec<u32> = target.children.iter().filter_map(|child| child.pid()).collect();
        let shared = entries.iter().any(|entry| {
            entry.id != target.id
                && entry.children.iter().any(|child| {
                    target
                        .children
                        .iter()
                        .any(|owned| Arc::ptr_eq(child, owned))
                        || child.pid().is_some_and(|pid| pids.contains(&pid))
                })
        });
        if shared {
            return fail("This worker is shared by multiple models and cannot be unloaded separately.");
        }
        let current = self.live.as_ref().and_then(|live| live.current());
        if !same_call(session.as_ref(), current.as_ref())
            || session.as_ref().is_some_and(|session| session.closed)
        {
            return fail("Call changed. Refresh Loaded models.");
        }

        let me = self.clone();
        let id = id.to_string();
        let target_for_run = target.clone();
        let run: StopRun = Box::new(move || {
            Box::pin(async move {
                me.stop_target(&id, &models, &target_for_run).await
            })
        });
        match (session, &self.changes) {
            (Some(session), Some(changes)) => changes.offload(&session, &target.role, run).await,
            _ => run().await,
        }
    }

    async fn stop_target(&self, id: &str, models: &[Value], target: &Resident) -> Result<Value> {
        if let Some(manager) = &self.manager {
            if manager.client().is_some() && manager.active_id().as_deref() == Some(id) {
                let child = manager.client().expect("client checked");
                if child.alive() {
                    self.retiring.lock().map(|mut map| {
                        map.insert(
                            id.to_string(),
                            Retiring { worker: child.clone(), device: "unknown".to_string() },
                        );
                    }).ok();
                }
                manager.unload().await?;
                if child.alive() && !child.wait_exit(Duration::from_secs(3)).await {
                    return fail("Speech worker shutdown could not be confirmed; VRAM release is unknown.");
                }
                self.retiring.lock().map(|mut map| { map.remove(id); }).ok();
                return Ok(json!({"message": "Speech model unloaded; selection is preserved."}));
            }
        }

        if let Some(text) = &self.text_models {
            for record in text.running() {
                if record.id == id {
                    text.unload_role(&record.role).await?;
                    return Ok(json!({"message": "Text model unloaded; selection is preserved."}));
                }
            }
        }

        if let Some(tts) = &self.tts {
            if let Some(worker) = tts.persistent() {
                if id == format!("tts-{}", worker.model) {
                    let handle = tts.clone();
                    self.stop_and_confirm(id, worker.worker, &worker.device, move || handle.stop_worker())
                        .await?;
                    return Ok(json!({"message": "Voice worker unloaded."}));
                }
            }
            if let Some(worker) = tts.transient() {
                if id == format!("tts-{}", worker.model) {
                    let handle = tts.clone();
                    self.stop_and_confirm(id, worker.worker, "cpu", move || handle.stop_transient())
                        .await?;
                    return Ok(json!({"message": "Voice worker unloaded."}));
                }
            }
        }

        if let Some(embedding) = &self.embedding {
            if id == "embedding-e5-small" {
                if let Some(worker) = embedding.worker() {
                    let handle = embedding.clone();
                    self.stop_and_confirm(id, worker, "cpu", move || handle.stop())
                        .await?;
                    return Ok(json!({"message": "Embedding worker unloaded; it starts again when needed."}));
                }
            }
        }

        if id == "asr-worker"
            || models.iter().any(|model| {
                string_at(model, "id").as_deref() == Some(id)
                    && string_at(model, "role").as_deref() == Some("asr")
                    && truthy_at(model, "active")
            })
        {
            if let Some(asr) = &self.asr {
                if !asr.workers().is_empty() {
                    let result = asr.pause().await?;
                    if result.unconfirmed > 0 {
                        return fail("Some ASR workers did not confirm shutdown; memory release is unknown.");
                    }
                    return Ok(json!({"message": "Speech recognition workers unloaded."}));
                }
            }
        }

        // Aborting a speaking turn may already have stopped its worker.
        if target.role == "tts" {
            for child in &target.children {
                self.stop_and_confirm(id, child.clone(), &target.device, || {}).await?;
            }
            return Ok(json!({"message": "Voice worker unloaded."}));
        }

        fail("This model is no longer loaded by Kiku. Refresh the list.")
    }

    async fn stop_and_confirm(
        &self,
        id: &str,
        worker: Arc<dyn Worker>,
        device: &str,
        stop: impl FnOnce(),
    ) -> Result<()> {
        self.retiring.lock().map(|mut map| {
            map.insert(
                id.to_string(),
                Retiring { worker: worker.clone(), device: device.to_string() },
            );
        }).ok();
        stop();
        if !worker.wait_exit(Duration::from_secs(3)).await {
            return fail("Worker shutdown could not be confirmed; VRAM release is unknown.");
        }
        self.retiring.lock().map(|mut map| { map.remove(id); }).ok();
        Ok(())
    }
}

/// What a full unload would stop, exposed without a platform helper.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnloadPlan {
    pub asr: bool,
    pub speech: bool,
    pub tts: bool,
    pub embedding: bool,
    pub text_roles: Vec<String>,
    pub cascade_ports: Vec<CascadePort>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnloadStatus {
    pub running: bool,
    pub done: bool,
    pub message: String,
    pub warnings: Vec<String>,
    pub unloaded: Vec<String>,
}

impl UnloadStatus {
    pub fn to_value(&self) -> Value {
        json!({
            "running": self.running,
            "done": self.done,
            "message": self.message,
            "warnings": self.warnings,
            "unloaded": self.unloaded,
        })
    }
}

/// Static wiring for [`ModelUnloader`].
pub struct ModelUnloaderConfig {
    pub live: Option<Arc<dyn LiveLease>>,
    pub manager: Option<Arc<dyn ManagedSpeech>>,
    pub cascade: Option<Arc<dyn CascadeUnload>>,
    pub changes: Option<Arc<dyn ModelChanges>>,
    pub tts: Option<Arc<dyn TtsWorkers>>,
    pub asr: Option<Arc<dyn AsrWorkers>>,
    pub text_models: Option<Arc<dyn TextModelWorkers>>,
    pub embedding: Option<Arc<dyn EmbeddingWorker>>,
    pub pause_model: Option<Arc<dyn PauseModel>>,
    pub preview_active: Arc<dyn Fn() -> bool + Send + Sync>,
    pub blocked: Arc<dyn Fn() -> bool + Send + Sync>,
    pub unload_servers: Option<Arc<dyn ServerUnloader>>,
    pub probe_port: Option<Arc<dyn PortProbe>>,
    pub cascade_ports: Vec<CascadePort>,
}

impl Default for ModelUnloaderConfig {
    fn default() -> Self {
        Self {
            live: None,
            manager: None,
            cascade: None,
            changes: None,
            tts: None,
            asr: None,
            text_models: None,
            embedding: None,
            pause_model: None,
            preview_active: Arc::new(|| false),
            blocked: Arc::new(|| false),
            unload_servers: None,
            probe_port: None,
            cascade_ports: Vec::new(),
        }
    }
}

/// One-shot background unload with an inspectable plan and status.
pub struct ModelUnloader {
    config: ModelUnloaderConfig,
    state: Arc<Mutex<UnloadStatus>>,
}

impl ModelUnloader {
    pub fn new(config: ModelUnloaderConfig) -> Arc<Self> {
        Arc::new(Self {
            config,
            state: Arc::new(Mutex::new(UnloadStatus::default())),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, UnloadStatus> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn status(&self) -> UnloadStatus {
        self.lock().clone()
    }

    /// The plan is computed from the configured seams, never from filenames.
    pub fn plan(&self) -> UnloadPlan {
        let mut warnings = Vec::new();
        if (self.config.preview_active)() {
            warnings.push("A model is in use by a voice preview. End the preview and retry.".to_string());
        }
        UnloadPlan {
            asr: self.config.asr.is_some(),
            speech: self
                .config
                .manager
                .as_ref()
                .and_then(|manager| manager.client())
                .is_some_and(|worker| worker.alive()),
            tts: self
                .config
                .tts
                .as_ref()
                .is_some_and(|tts| tts.persistent().is_some() || tts.transient().is_some()),
            embedding: self
                .config
                .embedding
                .as_ref()
                .and_then(|embedding| embedding.worker())
                .is_some(),
            text_roles: self
                .config
                .text_models
                .as_ref()
                .map(|text| text.running().into_iter().map(|record| record.role).collect())
                .unwrap_or_default(),
            cascade_ports: self.config.cascade_ports.clone(),
            warnings,
        }
    }

    pub fn start(self: &Arc<Self>) -> Result<Value> {
        if (self.config.blocked)() {
            return fail("Wait until the voice test finishes.");
        }
        {
            let mut state = self.lock();
            if state.running {
                return fail("Model unload is already in progress.");
            }
            *state = UnloadStatus {
                running: true,
                done: false,
                message: "Unloading models…".to_string(),
                ..UnloadStatus::default()
            };
        }

        let session = self.config.live.as_ref().and_then(|live| live.current());
        let me = self.clone();
        if let (Some(changes), Some(session)) = (self.config.changes.clone(), session.clone()) {
            if session.pipeline == "cascade" {
                let runner = me.clone();
                let run_session = session.clone();
                let run: StopRun = Box::new(move || {
                    Box::pin(async move {
                        runner
                            .run_unload(Some(run_session))
                            .await
                            .map(|_| Value::Null)
                    })
                });
                tokio::spawn(async move {
                    if let Err(error) = changes
                        .change(
                            &session,
                            &["asr".to_string(), "dialog".to_string(), "tts".to_string()],
                            run,
                            true,
                        )
                        .await
                    {
                        let mut state = me.lock();
                        *state = UnloadStatus {
                            running: false,
                            done: true,
                            message: "Call model operation stopped.".to_string(),
                            warnings: vec![error.message().to_string()],
                            unloaded: Vec::new(),
                        };
                    }
                });
                return Ok(json!({"ok": true, "started": true}));
            }
        }

        tokio::spawn(async move {
            let _ = me.run_unload(session).await;
        });
        Ok(json!({"ok": true, "started": true}))
    }

    async fn run_unload(self: &Arc<Self>, session: Option<CallSnapshot>) -> Result<()> {
        let mut warnings = Vec::new();
        let mut unloaded = Vec::new();

        if session.as_ref().is_some_and(|session| session.setup_pending) {
            return self.finish_error(warnings, "Call is still connecting. Try again when it has finished.");
        }
        if self
            .config
            .manager
            .as_ref()
            .is_some_and(|manager| manager.switching())
        {
            return self.finish_error(warnings, "A model switch is in progress. Try again when it finishes.");
        }

        if session.as_ref().is_some_and(|session| session.pipeline == "cascade") {
            if let Some(cascade) = &self.config.cascade {
                cascade.cancel_all();
                if self.config.changes.is_none() {
                    cascade.mark_dead();
                }
            }
            warnings.push(if self.config.changes.is_some() {
                "Call connected. Resume models in Loaded models.".to_string()
            } else {
                "The call stays connected; the cascade is paused until a new call.".to_string()
            });
        }

        if let Some(asr) = &self.config.asr {
            match asr.pause().await {
                Ok(result) => {
                    if result.stopped > 0 {
                        unloaded.push("ASR workers".to_string());
                    }
                    if result.unconfirmed > 0 {
                        warnings.push("Some ASR workers did not confirm termination.".to_string());
                    }
                }
                Err(error) => warnings.push(format!("ASR workers: {}", error.message())),
            }
        }

        if let Some(manager) = &self.config.manager {
            if let Some(worker) = manager.client() {
                if (self.config.preview_active)() {
                    warnings.push("A model is in use by a voice preview. End the preview and retry.".to_string());
                } else {
                    let duplex = session
                        .as_ref()
                        .is_some_and(|session| !session.closed && session.pipeline != "cascade");
                    let result = if duplex {
                        match &self.config.pause_model {
                            Some(pause) => {
                                let manager = manager.clone();
                                pause
                                    .pause_model(Box::new(move || {
                                        Box::pin(async move {
                                            manager.unload().await.map(|_| Value::Null)
                                        })
                                    }))
                                    .await
                            }
                            None => fail("The active call cannot safely pause its model."),
                        }
                    } else {
                        manager.unload().await.map(|_| Value::Null)
                    };
                    match result {
                        Ok(_) => {
                            if duplex {
                                warnings.push("The call stays connected; its speech model is paused until a model is loaded again.".to_string());
                            }
                            if worker.alive() {
                                warnings.push("Speech worker termination could not be confirmed.".to_string());
                            } else {
                                unloaded.push("speech model".to_string());
                            }
                            if manager.last_unload_released() == Some(false) {
                                warnings.push("VRAM release could not be confirmed; other GPU applications may still be using memory.".to_string());
                            }
                        }
                        Err(error) => warnings.push(format!("Speech model: {}", error.message())),
                    }
                }
            }
        }

        if let Some(tts) = &self.config.tts {
            if tts.persistent().is_some() {
                tts.stop_worker();
                unloaded.push("TTS worker".to_string());
            }
        }

        if let Some(embedding) = &self.config.embedding {
            if embedding.worker().is_some() {
                embedding.stop();
                unloaded.push("Embedding worker".to_string());
            }
        }

        if let Some(text) = &self.config.text_models {
            let report = text.unload_all().await;
            unloaded.extend(report.unloaded);
            warnings.extend(report.warnings);
        }

        if let Some(servers) = &self.config.unload_servers {
            let report = servers.unload().await;
            unloaded.extend(report.unloaded);
            warnings.extend(report.warnings);
        }

        if let Some(probe) = &self.config.probe_port {
            for port in &self.config.cascade_ports {
                if probe.open(port.port).await {
                    warnings.push(format!(
                        "{} server is still running and could not be verified as app-managed; it was not stopped.",
                        port.label
                    ));
                }
            }
        }

        let message = if !warnings.is_empty() {
            "Unload finished with notices."
        } else if !unloaded.is_empty() {
            "App-managed models unloaded."
        } else {
            "No app-managed models were loaded."
        };
        let mut state = self.lock();
        *state = UnloadStatus {
            running: false,
            done: true,
            message: message.to_string(),
            warnings,
            unloaded,
        };
        Ok(())
    }

    fn finish_error(&self, mut warnings: Vec<String>, message: &str) -> Result<()> {
        warnings.push(message.to_string());
        let mut state = self.lock();
        *state = UnloadStatus {
            running: false,
            done: true,
            message: "Could not unload models.".to_string(),
            warnings,
            unloaded: Vec::new(),
        };
        Ok(())
    }
}

fn same_call(left: Option<&CallSnapshot>, right: Option<&CallSnapshot>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.id == right.id,
        _ => false,
    }
}

fn unique_alive(workers: Vec<Arc<dyn Worker>>) -> Vec<Arc<dyn Worker>> {
    let mut unique: Vec<Arc<dyn Worker>> = Vec::new();
    for worker in workers {
        if worker.alive() && !unique.iter().any(|existing| Arc::ptr_eq(existing, &worker)) {
            unique.push(worker);
        }
    }
    unique
}

fn array_at(value: &Value, key: &str) -> Vec<Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn truthy_at(value: &Value, key: &str) -> bool {
    match value.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        _ => false,
    }
}

fn string_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn number_at(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(|value| {
        value
            .as_f64()
            .or_else(|| value.as_str().and_then(|text| text.parse::<f64>().ok()))
    })
}

fn role_of(row: Option<&Value>, id: &str) -> String {
    match row {
        Some(model) if truthy_at(model, "component") => {
            string_at(model, "role").unwrap_or_default()
        }
        Some(_) => "speech-to-speech".to_string(),
        None if id.starts_with("asr-") => "asr".to_string(),
        None if id.starts_with("tts-") => "tts".to_string(),
        None if id.starts_with("embedding-") => "embedding".to_string(),
        None => "speech-to-speech".to_string(),
    }
}

/// Parse nvidia-smi compute-app output. A missing or N/A value is unknown,
/// never zero.
pub fn parse_gpu_processes(stdout: &str) -> HashMap<u32, Option<f64>> {
    let mut values: HashMap<u32, Option<f64>> = HashMap::new();
    for line in stdout.lines() {
        let mut parts = line.split(',').map(str::trim);
        let Some(pid_text) = parts.next() else { continue };
        let Some(mb_text) = parts.next() else { continue };
        let Ok(pid) = pid_text.parse::<u32>() else {
            continue;
        };
        let mb = mb_text.parse::<f64>().ok().filter(|value| value.is_finite());
        match values.get_mut(&pid) {
            Some(previous) => {
                *previous = match (*previous, mb) {
                    (Some(previous), Some(mb)) => Some(previous + mb),
                    _ => None,
                };
            }
            None => {
                values.insert(pid, mb);
            }
        }
    }
    values
}

/// One background job for downloads, benchmarks and extra-model adapters.
pub struct ModelJobs {
    backend: Arc<dyn JobBackend>,
    job: Arc<Mutex<JobInfo>>,
}

#[async_trait]
pub trait JobBackend: Send + Sync {
    fn catalog(&self) -> Vec<Value> {
        Vec::new()
    }

    fn extra_models(&self) -> Vec<Value> {
        Vec::new()
    }

    fn switching(&self) -> bool {
        false
    }

    fn block_all(&self) -> bool {
        false
    }

    fn is_busy(&self, _action: &str, _model: &Value) -> bool {
        false
    }

    fn loaded_id(&self) -> Option<String> {
        None
    }

    fn can_load_extra(&self) -> bool {
        false
    }

    fn can_disable_extra(&self) -> bool {
        false
    }

    fn can_install_extra(&self) -> bool {
        false
    }

    async fn install(&self, _id: &str) -> Result<Value> {
        fail("This model has no install adapter.")
    }

    async fn install_extra(&self, _model: &Value) -> Result<Value> {
        fail("This model has no install adapter.")
    }

    async fn load_extra(&self, _model: &Value) -> Result<Value> {
        fail("This model has no load adapter.")
    }

    async fn disable_extra(&self, _model: &Value) -> Result<Value> {
        fail("This model has no disable adapter.")
    }

    async fn benchmark(&self, _id: &str) -> Result<Value> {
        fail("Load this model before benchmarking.")
    }
}

fn usable(model: &Value) -> bool {
    model
        .get("support")
        .and_then(|support| support.get("status"))
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "supported" | "experimental"))
}

fn downloadable(model: &Value) -> bool {
    usable(model)
        || model
            .get("support")
            .and_then(|support| support.get("status"))
            .and_then(Value::as_str)
            == Some("download-only")
}

impl ModelJobs {
    pub fn new(backend: Arc<dyn JobBackend>) -> Arc<Self> {
        Arc::new(Self {
            backend,
            job: Arc::new(Mutex::new(JobInfo::default())),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, JobInfo> {
        match self.job.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn status(&self) -> JobInfo {
        self.lock().clone()
    }

    pub fn start(self: &Arc<Self>, action: &str, id: &str) -> Result<JobInfo> {
        if self.backend.block_all() {
            return fail("Wait until the voice test finishes.");
        }
        if !matches!(action, "download" | "benchmark" | "load" | "disable") {
            return fail("Unknown model action.");
        }
        let extras = self.backend.extra_models();
        let model = self
            .backend
            .catalog()
            .into_iter()
            .chain(extras.iter().cloned())
            .find(|model| string_at(model, "id").as_deref() == Some(id))
            .ok_or_else(|| LifecycleError::new("Unknown model."))?;
        if !(if action == "download" { downloadable(&model) } else { usable(&model) }) {
            return fail(
                model
                    .get("support")
                    .and_then(|support| support.get("reason"))
                    .and_then(Value::as_str)
                    .unwrap_or("This runtime is not supported."),
            );
        }
        if self.status().running || self.backend.switching() {
            return fail("Another model operation is running.");
        }
        let is_extra = extras
            .iter()
            .any(|extra| string_at(extra, "id").as_deref() == Some(id));
        if action == "load" && (!is_extra || !self.backend.can_load_extra()) {
            return fail("This model has no load adapter.");
        }
        if action == "disable" && (!is_extra || !self.backend.can_disable_extra()) {
            return fail("This model has no disable adapter.");
        }
        if action != "download" && self.backend.is_busy(action, &model) {
            return fail(if action == "benchmark" {
                "End the call or preview before benchmarking."
            } else {
                "Wait for the current model operation or preview to finish."
            });
        }
        if action == "benchmark"
            && !is_extra
            && self.backend.loaded_id().as_deref() != Some(id)
        {
            return fail("Load this model before benchmarking.");
        }

        let action_owned = action.to_string();
        let id_owned = id.to_string();
        let label = string_at(&model, "label");
        {
            let mut job = self.lock();
            *job = JobInfo {
                running: true,
                phase: action.to_string(),
                action: Some(action.to_string()),
                id: Some(id.to_string()),
                label,
                started: Some(now_ms()),
                ..JobInfo::default()
            };
        }
        let snapshot = self.status();

        let backend = self.backend.clone();
        let job = self.job.clone();
        let model_for_task = model.clone();
        let install_extra = is_extra && self.backend.can_install_extra();
        tokio::spawn(async move {
            let result = match action_owned.as_str() {
                "download" if install_extra => backend.install_extra(&model_for_task).await,
                "download" => backend.install(&id_owned).await,
                "load" => backend.load_extra(&model_for_task).await,
                "disable" => backend.disable_extra(&model_for_task).await,
                _ => backend.benchmark(&id_owned).await,
            };
            let mut job = match job.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            job.running = false;
            job.finished = Some(now_ms());
            match result {
                Ok(value) => {
                    job.phase = "done".to_string();
                    if action_owned == "benchmark" {
                        job.result = Some(value);
                    }
                }
                Err(error) => {
                    job.phase = "error".to_string();
                    job.error = Some(truncate(error.message(), 300));
                }
            }
        });
        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use serde_json::json;

    struct TestWorker {
        pid: AtomicUsize,
        alive: AtomicBool,
        kills: AtomicUsize,
    }

    impl TestWorker {
        fn new(pid: usize) -> Arc<Self> {
            Arc::new(Self {
                pid: AtomicUsize::new(pid),
                alive: AtomicBool::new(true),
                kills: AtomicUsize::new(0),
            })
        }

        fn kill(&self) {
            self.kills.fetch_add(1, Ordering::SeqCst);
            self.alive.store(false, Ordering::SeqCst);
        }

        fn set_pid(&self, pid: usize) {
            self.pid.store(pid, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl Worker for TestWorker {
        fn pid(&self) -> Option<u32> {
            Some(self.pid.load(Ordering::SeqCst) as u32)
        }

        fn alive(&self) -> bool {
            self.alive.load(Ordering::SeqCst)
        }

        async fn wait_exit(&self, _timeout: Duration) -> bool {
            !self.alive()
        }
    }

    struct TestGpu {
        usage: HashMap<u32, Option<f64>>,
    }

    #[async_trait]
    impl GpuProcesses for TestGpu {
        async fn usage(&self) -> HashMap<u32, Option<f64>> {
            self.usage.clone()
        }
    }

    struct TestRoster {
        models: Arc<Mutex<Vec<Value>>>,
    }

    #[async_trait]
    impl Roster for TestRoster {
        async fn roster(&self) -> Value {
            json!({"models": self.models.lock().unwrap().clone()})
        }
    }

    struct TestLive {
        current: Mutex<Option<CallSnapshot>>,
    }

    impl TestLive {
        fn set(&self, call: Option<CallSnapshot>) {
            *self.current.lock().unwrap() = call;
        }
    }

    impl LiveLease for TestLive {
        fn current(&self) -> Option<CallSnapshot> {
            self.current.lock().unwrap().clone()
        }
    }

    struct TestManager {
        active_id: Mutex<Option<String>>,
        client: Mutex<Option<Arc<TestWorker>>>,
        switching: AtomicBool,
        released: Mutex<Option<bool>>,
        calls: AtomicUsize,
    }

    impl TestManager {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                active_id: Mutex::new(None),
                client: Mutex::new(None),
                switching: AtomicBool::new(false),
                released: Mutex::new(None),
                calls: AtomicUsize::new(0),
            })
        }
    }

    #[async_trait]
    impl ManagedSpeech for TestManager {
        fn active_id(&self) -> Option<String> {
            self.active_id.lock().unwrap().clone()
        }

        fn client(&self) -> Option<Arc<dyn Worker>> {
            self.client
                .lock()
                .unwrap()
                .clone()
                .map(|worker| worker as Arc<dyn Worker>)
        }

        fn info_device(&self) -> Option<String> {
            None
        }

        fn switching(&self) -> bool {
            self.switching.load(Ordering::SeqCst)
        }

        async fn unload(&self) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(worker) = self.client.lock().unwrap().take() {
                worker.kill();
            }
            *self.released.lock().unwrap() = Some(true);
            Ok(())
        }

        fn last_unload_released(&self) -> Option<bool> {
            *self.released.lock().unwrap()
        }
    }

    #[derive(Clone)]
    struct TextRecord {
        id: String,
        role: String,
        device: Option<String>,
        worker: Arc<TestWorker>,
    }

    struct TestText {
        running: Mutex<HashMap<String, TextRecord>>,
    }

    impl TestText {
        fn new(dialog: Arc<TestWorker>, brain: Arc<TestWorker>) -> Arc<Self> {
            let mut running = HashMap::new();
            running.insert(
                "dialog".to_string(),
                TextRecord { id: "dialog-test".to_string(), role: "dialog".to_string(), device: None, worker: dialog },
            );
            running.insert(
                "brain".to_string(),
                TextRecord { id: "brain-test".to_string(), role: "brain".to_string(), device: None, worker: brain },
            );
            Arc::new(Self { running: Mutex::new(running) })
        }
    }

    #[async_trait]
    impl TextModelWorkers for TestText {
        fn running(&self) -> Vec<TextWorker> {
            let mut records: Vec<TextRecord> = self.running.lock().unwrap().values().cloned().collect();
            records.sort_by_key(|record| match record.role.as_str() {
                "dialog" => 0,
                "brain" => 1,
                _ => 2,
            });
            records
                .into_iter()
                .map(|record| TextWorker {
                    id: record.id,
                    role: record.role,
                    device: record.device,
                    worker: record.worker,
                })
                .collect()
        }

        async fn unload_role(&self, role: &str) -> Result<()> {
            if let Some(record) = self.running.lock().unwrap().remove(role) {
                record.worker.kill();
            }
            Ok(())
        }

        async fn unload_all(&self) -> UnloadAllReport {
            let mut roles = Vec::new();
            let mut running = self.running.lock().unwrap();
            for (role, record) in running.drain() {
                record.worker.kill();
                roles.push(role);
            }
            UnloadAllReport { unloaded: roles, warnings: Vec::new() }
        }
    }

    struct TestTts {
        model: Mutex<String>,
        worker: Mutex<Option<Arc<TestWorker>>>,
        device: String,
        stops: AtomicUsize,
    }

    impl TestTts {
        fn new(model: &str, worker: Arc<TestWorker>) -> Arc<Self> {
            Arc::new(Self {
                model: Mutex::new(model.to_string()),
                worker: Mutex::new(Some(worker)),
                device: "cuda".to_string(),
                stops: AtomicUsize::new(0),
            })
        }

        fn stop(&self) {
            self.stops.fetch_add(1, Ordering::SeqCst);
            if let Some(worker) = self.worker.lock().unwrap().take() {
                worker.kill();
            }
        }
    }

    impl TtsWorkers for TestTts {
        fn persistent(&self) -> Option<TtsWorker> {
            let worker = self.worker.lock().unwrap().clone()?;
            Some(TtsWorker {
                model: self.model.lock().unwrap().clone(),
                worker,
                device: self.device.clone(),
                transient: false,
            })
        }

        fn transient(&self) -> Option<TtsWorker> {
            None
        }

        fn stop_worker(&self) {
            self.stop();
        }

        fn stop_transient(&self) {}
    }

    struct TestAsr {
        paused: AtomicBool,
        speakers: Mutex<Vec<Arc<TestWorker>>>,
        device: Mutex<String>,
        backend: Mutex<String>,
        exe: Mutex<Option<String>>,
    }

    impl TestAsr {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                paused: AtomicBool::new(false),
                speakers: Mutex::new(Vec::new()),
                device: Mutex::new("cpu".to_string()),
                backend: Mutex::new("speech.cpp".to_string()),
                exe: Mutex::new(None),
            })
        }
    }

    #[async_trait]
    impl AsrWorkers for TestAsr {
        fn workers(&self) -> Vec<Arc<dyn Worker>> {
            self.speakers
                .lock()
                .unwrap()
                .iter()
                .cloned()
                .map(|worker| worker as Arc<dyn Worker>)
                .collect()
        }

        fn device(&self) -> String {
            self.device.lock().unwrap().clone()
        }

        fn backend(&self) -> String {
            self.backend.lock().unwrap().clone()
        }

        fn paused(&self) -> bool {
            self.paused.load(Ordering::SeqCst)
        }

        fn exe(&self) -> Option<String> {
            self.exe.lock().unwrap().clone()
        }

        async fn pause(&self) -> Result<PauseReport> {
            self.paused.store(true, Ordering::SeqCst);
            let stopped = self.speakers.lock().unwrap().len();
            Ok(PauseReport { stopped, unconfirmed: 0 })
        }
    }

    #[allow(dead_code)]
    struct TestEmbedding {
        worker: Mutex<Option<Arc<TestWorker>>>,
    }

    impl EmbeddingWorker for TestEmbedding {
        fn worker(&self) -> Option<Arc<dyn Worker>> {
            self.worker
                .lock()
                .unwrap()
                .clone()
                .map(|worker| worker as Arc<dyn Worker>)
        }

        fn stop(&self) {
            if let Some(worker) = self.worker.lock().unwrap().take() {
                worker.kill();
            }
        }
    }

    struct TestCascade {
        dead: AtomicBool,
    }

    impl CascadeState for TestCascade {
        fn dead(&self) -> bool {
            self.dead.load(Ordering::SeqCst)
        }
    }

    struct Fixture {
        instance: Arc<ResidentModels>,
        models: Arc<Mutex<Vec<Value>>>,
        manager: Arc<TestManager>,
        text: Arc<TestText>,
        tts: Arc<TestTts>,
        asr: Arc<TestAsr>,
        live: Arc<TestLive>,
        pipeline: Arc<Mutex<String>>,
        other_busy: Arc<AtomicBool>,
        reserved: Arc<AtomicBool>,
        dialog: Arc<TestWorker>,
        brain: Arc<TestWorker>,
        tts_worker: Arc<TestWorker>,
    }

    fn row(id: &str, role: &str, extra: Value) -> Value {
        let mut value = json!({
            "id": id,
            "label": id,
            "component": true,
            "role": role,
            "active": true,
            "installed": true,
            "vramEstimateMb": 0,
        });
        if let (Value::Object(base), Value::Object(extra)) = (&mut value, extra) {
            base.extend(extra);
        }
        value
    }

    fn fixture() -> Fixture {
        let models = Arc::new(Mutex::new(vec![
            row("asr-test", "asr", json!({})),
            row("dialog-test", "dialog", json!({"vramEstimateMb": 4096})),
            row("tts-test", "tts", json!({"vramEstimateMb": 2048})),
            row("brain-test", "brain", json!({})),
        ]));
        let dialog = TestWorker::new(100);
        let brain = TestWorker::new(101);
        let tts_worker = TestWorker::new(102);
        let manager = TestManager::new();
        *manager.active_id.lock().unwrap() = Some("speech".to_string());
        let text = TestText::new(dialog.clone(), brain.clone());
        let tts = TestTts::new("test", tts_worker.clone());
        let asr = TestAsr::new();
        let live = Arc::new(TestLive { current: Mutex::new(None) });
        let pipeline = Arc::new(Mutex::new("cascade".to_string()));
        let other_busy = Arc::new(AtomicBool::new(false));
        let reserved = Arc::new(AtomicBool::new(false));

        let pipeline_read = pipeline.clone();
        let busy_live = live.clone();
        let busy_other = other_busy.clone();
        let busy_reserved = reserved.clone();
        let reserve_flag = reserved.clone();
        let release_flag = reserved.clone();

        let instance = ResidentModels::new(ResidentModelsConfig {
            roster: Arc::new(TestRoster { models: models.clone() }),
            live: Some(live.clone()),
            manager: Some(manager.clone()),
            text_models: Some(text.clone()),
            tts: Some(tts.clone()),
            asr: Some(asr.clone()),
            embedding: None,
            cascade: Some(Arc::new(TestCascade { dead: AtomicBool::new(false) })),
            changes: None,
            pipeline: Arc::new(move || pipeline_read.lock().unwrap().clone()),
            busy: Arc::new(move || {
                busy_reserved.load(Ordering::SeqCst)
                    || busy_other.load(Ordering::SeqCst)
                    || busy_live.current().is_some()
            }),
            reserve: Arc::new(move || reserve_flag.store(true, Ordering::SeqCst)),
            release: Arc::new(move || release_flag.store(false, Ordering::SeqCst)),
            gpu_processes: Arc::new(TestGpu {
                usage: HashMap::from([(100, Some(3500.0)), (102, Some(800.0))]),
            }),
        });

        Fixture {
            instance,
            models,
            manager,
            text,
            tts,
            asr,
            live,
            pipeline,
            other_busy,
            reserved,
            dialog,
            brain,
            tts_worker,
        }
    }

    async fn settle(models: &Arc<ResidentModels>) -> JobInfo {
        for _ in 0..200 {
            if !models.status().running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        models.status()
    }

    fn requirement_states(view: &Value) -> Vec<String> {
        view["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["state"].as_str().unwrap_or("").to_string())
            .collect()
    }

    #[tokio::test]
    async fn a_verified_lab_dialogue_route_needs_one_voice_worker_and_no_extra_dialogue_process() {
        let f = fixture();
        {
            let mut models = f.models.lock().unwrap();
            models[2]["id"] = json!("tts-kiku-lab");
            models[2]["loaded"] = json!(true);
            models[2]["resources"] = json!({"labRouting": {"dialog": "shared"}});
        }
        *f.tts.model.lock().unwrap() = "kiku-lab".to_string();
        f.text.unload_role("dialog").await.unwrap();
        {
            let mut models = f.models.lock().unwrap();
            models[1]["id"] = json!("lab-shared-dialog");
            models[1]["loaded"] = json!(true);
            models[1]["vramEstimateMb"] = json!(0);
        }

        let view = f.instance.snapshot().await;
        let roles: Vec<&str> = view["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, vec!["asr", "tts"]);
        let residents = view["models"].as_array().unwrap();
        assert_eq!(
            residents.iter().filter(|item| item["role"] == "tts").count(),
            1
        );
        assert!(!residents.iter().any(|item| item["role"] == "dialog"));

        f.models.lock().unwrap()[2]["resources"]["labRouting"]["dialog"] = json!("fallback");
        let view = f.instance.snapshot().await;
        let roles: Vec<&str> = view["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, vec!["asr", "dialog", "tts"]);
    }

    #[test]
    fn gpu_process_parser_preserves_unknown_values_and_sums_only_real_per_pid_values() {
        let values = parse_gpu_processes("100, 2048\n101, [N/A]\n100, 128\n200, N/A\n200, 300\n");
        assert_eq!(values.get(&100), Some(&Some(2176.0)));
        assert_eq!(values.get(&101), Some(&None));
        assert_eq!(values.get(&200), Some(&None));
        assert!(!values.contains_key(&999));
    }

    #[tokio::test]
    async fn inventory_distinguishes_measured_gpu_memory_known_cpu_on_demand_and_paused_state() {
        let f = fixture();
        let view = f.instance.snapshot().await;
        assert_eq!(view["state"], "configured");
        assert_eq!(view["callActive"], false);
        assert_eq!(requirement_states(&view), vec!["on_demand", "loaded", "loaded"]);

        let residents = view["models"].as_array().unwrap();
        assert_eq!(residents.len(), 3);
        assert_eq!(residents[0]["id"], "dialog-test");
        assert_eq!(residents[0]["memoryMb"].as_f64(), Some(3500.0));
        assert_eq!(residents[0]["memorySource"], "measured");
        assert_eq!(residents[1]["id"], "brain-test");
        assert_eq!(residents[1]["memoryMb"].as_f64(), Some(0.0));
        assert_eq!(residents[1]["memorySource"], "cpu");
        assert_eq!(residents[2]["id"], "tts-test");
        assert_eq!(residents[2]["memoryMb"].as_f64(), Some(800.0));
        assert_eq!(residents[2]["memorySource"], "measured");

        f.asr.paused.store(true, Ordering::SeqCst);
        f.live.set(Some(CallSnapshot {
            id: "call".to_string(),
            pipeline: "cascade".to_string(),
            closed: false,
            ..CallSnapshot::default()
        }));
        let paused = f.instance.snapshot().await;
        assert_eq!(paused["state"], "paused");
        assert_eq!(paused["requirements"][0]["state"], "paused");
        assert!(paused["models"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["unloadable"] == false));
    }

    #[tokio::test]
    async fn shared_pids_unknown_devices_and_missing_readings_never_invent_measurements() {
        let f = fixture();
        f.tts_worker.set_pid(100);
        let view = f.instance.snapshot().await;
        let dialog = view["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "dialog-test")
            .unwrap();
        assert_eq!(dialog["memorySource"], "unknown");
        let tts = view["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "tts-test")
            .unwrap();
        assert!(tts["memoryMb"].is_null());

        f.tts_worker.set_pid(500);
        let view = f.instance.snapshot().await;
        let tts = view["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "tts-test")
            .unwrap();
        assert!(tts["memoryMb"].is_null());
    }

    #[tokio::test]
    async fn selected_but_not_loaded_models_report_standby_without_claiming_on_demand_workers_missing() {
        let f = fixture();
        f.dialog.kill();
        f.text.running.lock().unwrap().remove("dialog");
        f.tts_worker.kill();
        f.tts.worker.lock().unwrap().take();

        let view = f.instance.snapshot().await;
        assert_eq!(view["state"], "standby");
        assert_eq!(requirement_states(&view), vec!["on_demand", "not_loaded", "on_demand"]);

        f.models.lock().unwrap()[2]["configurationIssue"] = json!("Add a reference");
        let view = f.instance.snapshot().await;
        assert_eq!(view["state"], "blocked");
        assert_eq!(view["requirements"][2]["state"], "needs_voice");
    }

    #[tokio::test]
    async fn single_unload_is_exclusive_and_affects_only_the_selected_owned_model() {
        let f = fixture();
        let job = f.instance.start("dialog-test").unwrap();
        assert!(job.running);
        assert!(f.reserved.load(Ordering::SeqCst));
        assert!(f.instance.start("tts-test").is_err());

        let done = settle(&f.instance).await;
        assert_eq!(done.phase, "done", "job error: {:?}", done.error);
        assert!(!f.reserved.load(Ordering::SeqCst));
        assert_eq!(f.dialog.kills.load(Ordering::SeqCst), 1);
        assert_eq!(f.brain.kills.load(Ordering::SeqCst), 0);
        assert_eq!(f.tts_worker.kills.load(Ordering::SeqCst), 0);

        let view = f.instance.snapshot().await;
        assert_eq!(view["requirements"][1]["state"], "not_loaded");
        assert_eq!(view["state"], "standby");
    }

    #[tokio::test]
    async fn a_busy_host_or_competing_job_blocks_unload_without_touching_workers() {
        let f = fixture();
        f.live.set(Some(CallSnapshot {
            id: "call".to_string(),
            pipeline: "cascade".to_string(),
            ..CallSnapshot::default()
        }));
        assert!(f.instance.start("dialog-test").is_err());
        assert_eq!(f.dialog.kills.load(Ordering::SeqCst), 0);

        f.live.set(None);
        f.other_busy.store(true, Ordering::SeqCst);
        assert!(f.instance.start("tts-test").is_err());
        assert_eq!(f.tts_worker.kills.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn stale_identifiers_cannot_kill_a_different_or_external_process() {
        let f = fixture();
        f.instance.start("dialog-not-owned").unwrap();
        let done = settle(&f.instance).await;
        assert_eq!(done.phase, "error");
        assert!(done.error.as_deref().unwrap_or("").contains("no longer loaded"));
        assert_eq!(f.dialog.kills.load(Ordering::SeqCst), 0);
        assert_eq!(f.tts_worker.kills.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn speech_to_speech_inventory_reflects_process_model_pause_and_unloaded_selection() {
        let f = fixture();
        let child = TestWorker::new(900);
        f.models.lock().unwrap().push(json!({
            "id": "s2s",
            "label": "S2S",
            "component": false,
            "active": true,
            "installed": true,
            "vramEstimateMb": 5000,
        }));
        *f.manager.active_id.lock().unwrap() = Some("s2s".to_string());
        *f.manager.client.lock().unwrap() = Some(child);
        *f.pipeline.lock().unwrap() = "semi-full-duplex".to_string();

        let view = f.instance.snapshot().await;
        assert_eq!(view["state"], "configured");
        assert_eq!(view["requirements"][0]["state"], "loaded");
        let s2s = view["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "s2s")
            .unwrap();
        assert_eq!(s2s["memorySource"], "unknown");

        f.live.set(Some(CallSnapshot {
            id: "call".to_string(),
            pipeline: "semi-full-duplex".to_string(),
            model_paused: true,
            ..CallSnapshot::default()
        }));
        let view = f.instance.snapshot().await;
        assert_eq!(view["state"], "paused");

        f.live.set(None);
        f.manager.client.lock().unwrap().take();
        let view = f.instance.snapshot().await;
        assert_eq!(view["state"], "standby");
        assert_eq!(view["requirements"][0]["state"], "not_loaded");
    }

    #[tokio::test]
    async fn a_shared_worker_cannot_be_individually_unloaded_even_if_a_stale_client_asks() {
        let f = fixture();
        f.tts_worker.set_pid(100);
        let view = f.instance.snapshot().await;
        let dialog = view["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "dialog-test")
            .unwrap();
        assert_eq!(dialog["unloadable"], false);

        f.instance.start("dialog-test").unwrap();
        let done = settle(&f.instance).await;
        assert_eq!(done.phase, "error");
        assert!(done.error.as_deref().unwrap_or("").contains("shared"));
        assert_eq!(f.dialog.kills.load(Ordering::SeqCst), 0);
        assert_eq!(f.tts_worker.kills.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn unidentified_asr_workers_remain_visible_instead_of_disappearing() {
        let f = fixture();
        f.models.lock().unwrap()[0]["active"] = json!(false);
        f.asr.speakers.lock().unwrap().push(TestWorker::new(123));

        let view = f.instance.snapshot().await;
        let entry = view["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "asr-worker")
            .expect("asr worker");
        assert_eq!(entry["role"], "asr");
        assert_eq!(entry["memorySource"], "cpu");
    }

    #[tokio::test]
    async fn dialog_workers_report_the_launch_device_including_cpu_and_unknown_backends() {
        let f = fixture();
        for device in [None, Some("cpu"), Some("cuda"), Some("vulkan"), Some("auto")] {
            if let Some(record) = f.text.running.lock().unwrap().get_mut("dialog") {
                record.device = device.map(str::to_string);
            }
            let view = f.instance.snapshot().await;
            let row = view["models"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == "dialog-test")
                .unwrap();
            assert_eq!(row["device"], device.unwrap_or("unknown"));
            if device == Some("cpu") {
                assert_eq!(row["memorySource"], "cpu");
                assert_eq!(row["memoryMb"].as_f64(), Some(0.0));
            }
        }
    }

    #[tokio::test]
    async fn redux_asr_is_cpu_even_when_the_ordinary_asr_device_is_gpu() {
        let f = fixture();
        f.asr.speakers.lock().unwrap().push(TestWorker::new(220));
        *f.asr.backend.lock().unwrap() = "transcribe.cpp".to_string();
        *f.asr.device.lock().unwrap() = "vulkan".to_string();

        let view = f.instance.snapshot().await;
        let entry = view["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "asr-test")
            .expect("asr");
        assert_eq!(entry["device"], "cpu");
        assert_eq!(entry["memorySource"], "cpu");
        assert_eq!(entry["memoryMb"].as_f64(), Some(0.0));
    }

    #[tokio::test]
    async fn explicit_redux_runtime_readiness_does_not_depend_on_the_speech_cpp_executable() {
        let f = fixture();
        *f.asr.exe.lock().unwrap() = Some(String::new());
        f.models.lock().unwrap()[0]["runtimeReady"] = json!(true);
        let view = f.instance.snapshot().await;
        assert_eq!(view["requirements"][0]["state"], "on_demand");

        f.models.lock().unwrap()[0]["runtimeReady"] = json!(false);
        let view = f.instance.snapshot().await;
        assert_eq!(view["requirements"][0]["state"], "missing_runtime");
        assert_eq!(view["state"], "blocked");
    }

    struct TestPauseModel {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl PauseModel for TestPauseModel {
        async fn pause_model(&self, run: PauseRun) -> Result<Value> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            run().await
        }
    }

    struct TestServers {
        report: UnloadAllReport,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ServerUnloader for TestServers {
        async fn unload(&self) -> UnloadAllReport {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.report.clone()
        }
    }

    struct TestProbe {
        open: HashSet<u16>,
        seen: Mutex<Vec<u16>>,
    }

    #[async_trait]
    impl PortProbe for TestProbe {
        async fn open(&self, port: u16) -> bool {
            self.seen.lock().unwrap().push(port);
            self.open.contains(&port)
        }
    }

    async fn unload_settled(job: &Arc<ModelUnloader>) -> UnloadStatus {
        for _ in 0..200 {
            if !job.status().running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        job.status()
    }

    #[tokio::test]
    async fn model_unload_cannot_stop_the_models_during_a_voice_test() {
        let f = fixture();
        let job = ModelUnloader::new(ModelUnloaderConfig {
            tts: Some(f.tts.clone()),
            blocked: Arc::new(|| true),
            ..ModelUnloaderConfig::default()
        });
        let error = job.start().unwrap_err();
        assert!(error.message().contains("voice test finishes"));
        assert_eq!(f.tts.stops.load(Ordering::SeqCst), 0);
        assert!(!job.status().running);
    }

    #[tokio::test]
    async fn unload_pauses_a_live_speech_model_without_ending_the_discord_call() {
        let f = fixture();
        let session = CallSnapshot {
            id: "call".to_string(),
            pipeline: "semi-full-duplex".to_string(),
            closed: false,
            ..CallSnapshot::default()
        };
        f.live.set(Some(session.clone()));
        *f.manager.client.lock().unwrap() = Some(TestWorker::new(700));
        let pause = Arc::new(TestPauseModel { calls: AtomicUsize::new(0) });
        let servers = Arc::new(TestServers {
            report: UnloadAllReport { unloaded: vec!["dialog".to_string()], warnings: Vec::new() },
            calls: AtomicUsize::new(0),
        });
        let job = ModelUnloader::new(ModelUnloaderConfig {
            live: Some(f.live.clone()),
            manager: Some(f.manager.clone()),
            tts: Some(f.tts.clone()),
            pause_model: Some(pause.clone()),
            unload_servers: Some(servers.clone()),
            ..ModelUnloaderConfig::default()
        });

        assert_eq!(job.start().unwrap(), json!({"ok": true, "started": true}));
        assert!(job.start().is_err());

        let status = unload_settled(&job).await;
        assert_eq!(pause.calls.load(Ordering::SeqCst), 1);
        assert_eq!(f.tts.stops.load(Ordering::SeqCst), 1);
        assert!(!f.live.current().unwrap().closed);
        assert_eq!(
            status.unloaded,
            vec!["speech model", "TTS worker", "dialog"]
        );
        assert!(status.warnings.join(" ").contains("call stays connected"));
    }

    #[tokio::test]
    async fn a_connecting_call_or_model_switch_is_never_interrupted_by_unload() {
        let f = fixture();
        *f.manager.client.lock().unwrap() = Some(TestWorker::new(700));
        f.live.set(Some(CallSnapshot {
            id: "call".to_string(),
            pipeline: "cascade".to_string(),
            setup_pending: true,
            ..CallSnapshot::default()
        }));
        let servers = Arc::new(TestServers {
            report: UnloadAllReport::default(),
            calls: AtomicUsize::new(0),
        });
        let job = ModelUnloader::new(ModelUnloaderConfig {
            live: Some(f.live.clone()),
            manager: Some(f.manager.clone()),
            unload_servers: Some(servers.clone()),
            ..ModelUnloaderConfig::default()
        });
        job.start().unwrap();
        let status = unload_settled(&job).await;
        assert_eq!(f.manager.calls.load(Ordering::SeqCst), 0);
        assert_eq!(servers.calls.load(Ordering::SeqCst), 0);
        assert!(status.warnings.join(" ").contains("connecting"));
    }

    #[tokio::test]
    async fn unregistered_listening_servers_remain_untouched_and_are_reported() {
        let f = fixture();
        let probe = Arc::new(TestProbe {
            open: HashSet::from([8081]),
            seen: Mutex::new(Vec::new()),
        });
        let job = ModelUnloader::new(ModelUnloaderConfig {
            live: Some(f.live.clone()),
            manager: Some(f.manager.clone()),
            probe_port: Some(probe.clone()),
            cascade_ports: cascade_server_ports(None),
            ..ModelUnloaderConfig::default()
        });
        job.start().unwrap();
        let status = unload_settled(&job).await;
        assert!(status.unloaded.is_empty());
        assert!(status
            .warnings
            .join(" ")
            .contains("Dialog server is still running"));
    }

    #[tokio::test]
    async fn unload_checks_configured_cascade_ports_for_unregistered_servers() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Brain_Cascade_Starter").join("config");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("default.json"),
            json!({"dialog": {"port": 18081}, "brain": {"port": 18082}}).to_string(),
        )
        .unwrap();

        let ports = read_cascade_ports(root.path());
        assert_eq!(
            ports,
            vec![
                CascadePort { port: 18_081, label: "Dialog".to_string() },
                CascadePort { port: 18_082, label: "Brain".to_string() }
            ]
        );

        let f = fixture();
        let probe = Arc::new(TestProbe {
            open: HashSet::from([18_081]),
            seen: Mutex::new(Vec::new()),
        });
        let job = ModelUnloader::new(ModelUnloaderConfig {
            live: Some(f.live.clone()),
            manager: Some(f.manager.clone()),
            probe_port: Some(probe.clone()),
            cascade_ports: ports,
            ..ModelUnloaderConfig::default()
        });
        job.start().unwrap();
        let status = unload_settled(&job).await;
        assert_eq!(*probe.seen.lock().unwrap(), vec![18_081, 18_082]);
        assert!(status
            .warnings
            .join(" ")
            .contains("Dialog server is still running"));
    }

    #[tokio::test]
    async fn the_unload_plan_exposes_targets_and_ports_without_platform_helpers() {
        let f = fixture();
        *f.manager.client.lock().unwrap() = Some(TestWorker::new(700));
        let preview = Arc::new(AtomicBool::new(false));
        let preview_read = preview.clone();
        let job = ModelUnloader::new(ModelUnloaderConfig {
            manager: Some(f.manager.clone()),
            tts: Some(f.tts.clone()),
            asr: Some(f.asr.clone()),
            text_models: Some(f.text.clone()),
            preview_active: Arc::new(move || preview_read.load(Ordering::SeqCst)),
            cascade_ports: vec![CascadePort { port: 8081, label: "Dialog".to_string() }],
            ..ModelUnloaderConfig::default()
        });

        let plan = job.plan();
        assert!(plan.asr);
        assert!(plan.speech);
        assert!(plan.tts);
        assert!(!plan.embedding);
        assert_eq!(
            plan.text_roles,
            vec!["dialog".to_string(), "brain".to_string()]
        );
        assert_eq!(plan.cascade_ports.len(), 1);
        assert!(plan.warnings.is_empty());

        preview.store(true, Ordering::SeqCst);
        assert!(!job.plan().warnings.is_empty());
    }

    struct TestJobs {
        extra: Value,
        busy: AtomicBool,
        loaded: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl JobBackend for TestJobs {
        fn extra_models(&self) -> Vec<Value> {
            vec![self.extra.clone()]
        }

        fn can_load_extra(&self) -> bool {
            true
        }

        fn is_busy(&self, action: &str, _model: &Value) -> bool {
            action != "load" && self.busy.load(Ordering::SeqCst)
        }

        async fn load_extra(&self, model: &Value) -> Result<Value> {
            self.loaded
                .lock()
                .unwrap()
                .push(string_at(model, "id").unwrap_or_default());
            Ok(json!({"loaded": true}))
        }
    }

    async fn job_settled(jobs: &Arc<ModelJobs>) -> JobInfo {
        for _ in 0..200 {
            if !jobs.status().running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(!jobs.status().running);
        jobs.status()
    }

    #[tokio::test]
    async fn live_loading_remains_separate_from_benchmarks_and_guarded_tests() {
        let backend = Arc::new(TestJobs {
            extra: json!({
                "id": "dialog-two",
                "role": "dialog",
                "support": {"status": "supported"},
            }),
            busy: AtomicBool::new(true),
            loaded: Mutex::new(Vec::new()),
        });
        let jobs = ModelJobs::new(backend.clone());
        jobs.start("load", "dialog-two").unwrap();
        let done = job_settled(&jobs).await;
        assert_eq!(done.phase, "done");
        assert_eq!(
            backend.loaded.lock().unwrap().as_slice(),
            ["dialog-two".to_string()]
        );

        let error = jobs.start("benchmark", "dialog-two").unwrap_err();
        assert!(error.message().contains("End the call"));
    }
}