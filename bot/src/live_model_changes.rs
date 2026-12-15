//! Live model swaps during a connected call, ported from
//! `src/live-model-changes.js`.
//!
//! A pause belongs to one call session. It is never carried into the next call
//! and a model is never resumed by re-creating a session. This module owns the
//! per-call model state (paused roles, swapping, model pause) and talks to the
//! cascade, recognizer, dialogue and voice stages through narrow traits so the
//! control bridge can map busy/status/error without starting a second job.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

/// Same identifier as `asr::NEMOTRON_BACKEND`; kept local so fakes do not have
/// to construct a full ASR hub.
pub const NEMOTRON_BACKEND: &str = "nemotron-stream";

/// A model change or selection failure with a user-facing message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChangeError(String);

impl ModelChangeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }

    /// Error payload for the control bridge.
    pub fn to_value(&self) -> Value {
        json!({ "error": self.0 })
    }
}

impl std::fmt::Display for ModelChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ModelChangeError {}

pub type Result<T> = std::result::Result<T, ModelChangeError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(ModelChangeError::new(message))
}

/// One stage that a call can pause independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModelRole {
    Asr,
    Dialog,
    Tts,
}

impl ModelRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asr => "asr",
            Self::Dialog => "dialog",
            Self::Tts => "tts",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "asr" => Some(Self::Asr),
            "dialog" => Some(Self::Dialog),
            "tts" => Some(Self::Tts),
            _ => None,
        }
    }
}

/// Speech pipeline of the call that owns the model state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pipeline {
    Cascade,
    SemiFullDuplex,
    Local,
}

impl Pipeline {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cascade => "cascade",
            Self::SemiFullDuplex => "semi-full-duplex",
            Self::Local => "local",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "cascade" => Self::Cascade,
            "semi-full-duplex" => Self::SemiFullDuplex,
            _ => Self::Local,
        }
    }
}

/// Immutable view of a call for inventory and unload planning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallSnapshot {
    pub id: String,
    pub pipeline: String,
    pub closed: bool,
    pub setup_pending: bool,
    pub paused_roles: Vec<String>,
    pub model_paused: bool,
}

/// A role a single unload request targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffloadRole {
    Asr,
    Dialog,
    Tts,
    SpeechToSpeech,
}

impl OffloadRole {
    pub fn parse(value: &str) -> Self {
        match value {
            "asr" => Self::Asr,
            "dialog" => Self::Dialog,
            "tts" => Self::Tts,
            _ => Self::SpeechToSpeech,
        }
    }

    fn model_role(self) -> Option<ModelRole> {
        match self {
            Self::Asr => Some(ModelRole::Asr),
            Self::Dialog => Some(ModelRole::Dialog),
            Self::Tts => Some(ModelRole::Tts),
            Self::SpeechToSpeech => None,
        }
    }
}

struct CallInner {
    id: String,
    closed: bool,
    setup_pending: bool,
    swapping: bool,
    pipeline: Pipeline,
    model_paused: bool,
    paused_roles: BTreeSet<ModelRole>,
    state: String,
    mics: usize,
}

/// Shared, mutable model state for one connected call.
pub struct CallModel {
    inner: Mutex<CallInner>,
}

impl CallModel {
    pub fn new(id: impl Into<String>, pipeline: Pipeline) -> Self {
        Self {
            inner: Mutex::new(CallInner {
                id: id.into(),
                closed: false,
                setup_pending: false,
                swapping: false,
                pipeline,
                model_paused: false,
                paused_roles: BTreeSet::new(),
                state: if pipeline == Pipeline::Cascade {
                    "Listening (cascade)".to_string()
                } else {
                    "Listening".to_string()
                },
                mics: 1,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CallInner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn id(&self) -> String {
        self.lock().id.clone()
    }

    pub fn pipeline(&self) -> Pipeline {
        self.lock().pipeline
    }

    pub fn set_pipeline(&self, pipeline: Pipeline) {
        self.lock().pipeline = pipeline;
    }

    pub fn closed(&self) -> bool {
        self.lock().closed
    }

    pub fn set_closed(&self, closed: bool) {
        self.lock().closed = closed;
    }

    pub fn setup_pending(&self) -> bool {
        self.lock().setup_pending
    }

    pub fn set_setup_pending(&self, pending: bool) {
        self.lock().setup_pending = pending;
    }

    pub fn swapping(&self) -> bool {
        self.lock().swapping
    }

    pub fn set_swapping(&self, swapping: bool) {
        self.lock().swapping = swapping;
    }

    pub fn model_paused(&self) -> bool {
        self.lock().model_paused
    }

    pub fn set_model_paused(&self, paused: bool) {
        self.lock().model_paused = paused;
    }

    pub fn state(&self) -> String {
        self.lock().state.clone()
    }

    pub fn set_state(&self, state: impl Into<String>) {
        self.lock().state = state.into();
    }

    pub fn mics(&self) -> usize {
        self.lock().mics
    }

    pub fn set_mics(&self, mics: usize) {
        self.lock().mics = mics;
    }

    pub fn add_mic(&self) {
        let mut inner = self.lock();
        inner.mics = inner.mics.saturating_add(1);
    }

    pub fn paused_roles(&self) -> Vec<ModelRole> {
        self.lock().paused_roles.iter().copied().collect()
    }

    pub fn paused_role_names(&self) -> Vec<String> {
        self.paused_roles().into_iter().map(|role| role.as_str().to_string()).collect()
    }

    pub fn has_paused(&self, role: ModelRole) -> bool {
        self.lock().paused_roles.contains(&role)
    }

    /// Add a pause. Returns true when the role was newly paused.
    pub fn add_paused(&self, role: ModelRole) -> bool {
        self.lock().paused_roles.insert(role)
    }

    /// Remove a pause. Returns true when the role was paused before.
    pub fn remove_paused(&self, role: ModelRole) -> bool {
        self.lock().paused_roles.remove(&role)
    }

    pub fn snapshot(&self) -> CallSnapshot {
        let inner = self.lock();
        CallSnapshot {
            id: inner.id.clone(),
            pipeline: inner.pipeline.as_str().to_string(),
            closed: inner.closed,
            setup_pending: inner.setup_pending,
            paused_roles: inner
                .paused_roles
                .iter()
                .map(|role| role.as_str().to_string())
                .collect(),
            model_paused: inner.model_paused,
        }
    }
}

pub type CallHandle = Arc<CallModel>;

/// The current call slot. Replacing the slot is how a new call starts; old
/// handles can finish their work but can no longer mutate the new call.
#[derive(Default)]
pub struct CallSessions {
    current: Mutex<Option<CallHandle>>,
}

impl CallSessions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Option<CallHandle> {
        match self.current.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub fn start(&self, call: CallHandle) -> CallHandle {
        let mut current = match self.current.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *current = Some(call.clone());
        call
    }

    pub fn finish(&self) -> Option<CallHandle> {
        match self.current.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        }
    }
}

/// The parts of Cascade a model change interrupts. Drain must complete before
/// a worker is shut down so no old sentence can re-open it.
#[async_trait]
pub trait CascadeControl: Send + Sync {
    fn cancel_all(&self);
    async fn drain(&self);
    fn reset_failure(&self, role: ModelRole);
    fn set_paused_by_models(&self, paused: bool);
    fn reset_avatar(&self);
}

/// The call's queued output. It is cleared together with the cascade.
pub trait OutputSink: Send + Sync {
    fn clear(&self);
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PauseReport {
    pub stopped: usize,
    pub unconfirmed: usize,
}

#[async_trait]
pub trait AsrControl: Send + Sync {
    fn paused(&self) -> bool;
    async fn pause(&self) -> Result<PauseReport>;
    fn resume(&self) -> bool;
}

#[async_trait]
pub trait AsrModels: Send + Sync {
    fn validate(&self, id: &str) -> Result<()>;
    async fn load(&self, id: &str) -> Result<Value>;
}

pub trait TtsControl: Send + Sync {
    /// Empty when the voice configuration is usable.
    fn configuration_issue(&self) -> String;
    fn stop_worker(&self);
}

#[async_trait]
pub trait DialogModels: Send + Sync {
    /// The dialogue model currently answering, if one is loaded.
    async fn running_dialog(&self) -> Option<String>;
    async fn load(&self, id: &str) -> Result<Value>;
    /// The configured dialogue selection, used to resume a paused role.
    async fn selected_dialog(&self) -> Option<String>;
    async fn healthy(&self, port: u16) -> bool;
}

#[async_trait]
pub trait LabBackbone: Send + Sync {
    /// Number of supported Lab voice models.
    fn supported(&self) -> usize;
    fn active(&self, role: ModelRole) -> bool;
    /// Re-sync the Lab route. `force` means settings changed during the call.
    async fn sync(&self, force: bool) -> Result<Value>;
}

pub type BoxRun = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'static>>;
pub type RunFn = Box<dyn FnOnce() -> BoxRun + Send + 'static>;

/// The two-model duplex bridge exposes pause/unload as one session operation.
#[async_trait]
pub trait DuplexPause: Send + Sync {
    async fn pause_model(&self, run: BoxRun) -> Result<Value>;
}

/// Static wiring for [`LiveModelChanges`].
pub struct LiveModelChangesConfig {
    pub sessions: Arc<CallSessions>,
    pub cascade: Arc<dyn CascadeControl>,
    pub asr: Arc<dyn AsrControl>,
    pub asr_models: Arc<dyn AsrModels>,
    pub tts: Arc<dyn TtsControl>,
    pub text_models: Arc<dyn DialogModels>,
    pub lab_backbone: Option<Arc<dyn LabBackbone>>,
    pub external_dialog: bool,
    pub sov_omni: bool,
    pub interrupt: Arc<dyn Fn() + Send + Sync>,
    pub output: Arc<dyn OutputSink>,
    pub duplex: Option<Arc<dyn DuplexPause>>,
}

/// State machine for ASR, dialogue and TTS changes during one call.
pub struct LiveModelChanges {
    sessions: Arc<CallSessions>,
    cascade: Arc<dyn CascadeControl>,
    asr: Arc<dyn AsrControl>,
    asr_models: Arc<dyn AsrModels>,
    tts: Arc<dyn TtsControl>,
    text_models: Arc<dyn DialogModels>,
    lab_backbone: Option<Arc<dyn LabBackbone>>,
    external_dialog: bool,
    sov_omni: bool,
    interrupt: Arc<dyn Fn() + Send + Sync>,
    output: Arc<dyn OutputSink>,
    duplex: Option<Arc<dyn DuplexPause>>,
}

impl LiveModelChanges {
    pub fn new(config: LiveModelChangesConfig) -> Self {
        Self {
            sessions: config.sessions,
            cascade: config.cascade,
            asr: config.asr,
            asr_models: config.asr_models,
            tts: config.tts,
            text_models: config.text_models,
            lab_backbone: config.lab_backbone,
            external_dialog: config.external_dialog,
            sov_omni: config.sov_omni,
            interrupt: config.interrupt,
            output: config.output,
            duplex: config.duplex,
        }
    }

    pub fn sessions(&self) -> &Arc<CallSessions> {
        &self.sessions
    }

    pub fn session(&self) -> Option<CallHandle> {
        self.sessions.current()
    }

    /// True when a call exists and any model operation (or call setup) is in
    /// flight, or the call already closed.
    pub fn busy(&self) -> bool {
        self.session()
            .is_some_and(|call| call.closed() || call.setup_pending() || call.swapping())
    }

    /// Reject a change that does not belong to the connected call.
    pub fn check(&self, call: &CallHandle) -> Result<()> {
        check_session(&self.sessions, call)
    }

    /// Control-bridge status payload.
    pub fn status(&self) -> Value {
        let call = self.session();
        let busy = self.busy();
        let Some(call) = call else {
            return json!({
                "busy": busy,
                "session": Value::Null,
                "pipeline": Value::Null,
                "state": "idle",
                "pausedRoles": [],
                "modelPaused": false,
            });
        };
        json!({
            "busy": busy,
            "session": call.id(),
            "pipeline": call.pipeline().as_str(),
            "state": call.state(),
            "closed": call.closed(),
            "setupPending": call.setup_pending(),
            "swapping": call.swapping(),
            "modelPaused": call.model_paused(),
            "pausedRoles": call.paused_role_names(),
        })
    }

    fn is_current(&self, call: &CallHandle) -> bool {
        self.session()
            .is_some_and(|current| Arc::ptr_eq(&current, call))
    }

    fn apply_pause(&self, call: &CallHandle, speech: bool) {
        if !speech {
            return;
        }
        let paused = call.swapping() || !call.paused_roles().is_empty();
        call.set_model_paused(paused);
        self.cascade.set_paused_by_models(paused);
    }

    fn finish(&self, call: &CallHandle, speech: bool, previous: String) {
        call.set_swapping(false);
        if call.closed() || !self.is_current(call) {
            return;
        }
        self.apply_pause(call, speech);
        if speech {
            call.set_state(if call.model_paused() {
                "AI paused · call connected"
            } else {
                "Listening (cascade)"
            });
        } else {
            call.set_state(previous);
        }
    }

    /// Run one exclusive model operation. The interruption path is identical
    /// for unload and switch: interrupt the listener, cancel and drain the
    /// cascade, clear queued output, then touch workers.
    pub async fn change(
        &self,
        call: &CallHandle,
        roles: &[ModelRole],
        unload: bool,
        run: RunFn,
    ) -> Result<Value> {
        self.check(call)?;
        {
            let mut inner = call.lock();
            if inner.swapping {
                return fail("Another model operation is running.");
            }
            inner.swapping = true;
        }
        let speech = call.pipeline() == Pipeline::Cascade;
        let previous = call.state();
        let outcome = self.change_inner(call, roles, unload, speech, run).await;
        self.finish(call, speech, previous);
        outcome
    }

    async fn change_inner(
        &self,
        call: &CallHandle,
        roles: &[ModelRole],
        unload: bool,
        speech: bool,
        run: RunFn,
    ) -> Result<Value> {
        call.set_state(if unload { "Unloading model" } else { "Switching model" });
        self.apply_pause(call, speech);
        if speech {
            (self.interrupt)();
            self.cascade.cancel_all();
            self.output.clear();
            self.cascade.reset_avatar();
            // No old sentence may re-open a worker after its shutdown.
            if tokio::time::timeout(Duration::from_secs(5), self.cascade.drain())
                .await
                .is_err()
            {
                return fail("The previous answer is still stopping. Please retry.");
            }
            self.check(call)?;
        }
        if unload {
            for role in roles {
                call.add_paused(*role);
            }
        }
        let result = run().await?;
        self.check(call)?;
        if !unload {
            for role in roles {
                call.remove_paused(*role);
                if speech {
                    self.cascade.reset_failure(*role);
                }
            }
        }
        Ok(result)
    }

    /// Unload one stage. ASR unloads through the ordinary change path; a
    /// cascade dialogue/voice worker too. A duplex speech worker is paused
    /// through its bridge; anything else runs without touching the call.
    pub async fn offload(
        &self,
        call: Option<&CallHandle>,
        role: OffloadRole,
        run: RunFn,
    ) -> Result<Value> {
        let Some(call) = call else {
            return run().await;
        };
        self.check(call)?;
        if role == OffloadRole::SpeechToSpeech
            && call.pipeline() == Pipeline::SemiFullDuplex
        {
            let Some(duplex) = &self.duplex else {
                return fail("The active call cannot safely pause its model.");
            };
            return duplex.pause_model(run()).await;
        }
        let eligible = role == OffloadRole::Asr
            || (call.pipeline() == Pipeline::Cascade
                && matches!(role, OffloadRole::Dialog | OffloadRole::Tts));
        let Some(model_role) = role.model_role() else {
            return run().await;
        };
        if !eligible {
            return run().await;
        }
        self.change(call, &[model_role], true, run).await
    }

    /// Select a recognizer after every speaker worker has retired and the
    /// previous pause state is restored. Validation never mutates the call.
    pub async fn select_asr(&self, call: &CallHandle, model: &AsrSelection) -> Result<Value> {
        if model.backend == NEMOTRON_BACKEND && call.mics() > 1 {
            return fail(
                "Native Nemotron supports one microphone. Choose a multi-speaker recognizer.",
            );
        }
        if self.sov_omni && model.backend != "speech.cpp" {
            return fail("SOV-Omni needs a speech.cpp recognizer.");
        }
        self.asr_models.validate(&model.id)?;

        let sessions = self.sessions.clone();
        let asr = self.asr.clone();
        let asr_models = self.asr_models.clone();
        let target = call.clone();
        let id = model.id.clone();
        let run: RunFn = Box::new(move || {
            Box::pin(async move {
                let was_paused = asr.paused();
                let mut selected = false;
                let outcome: Result<Value> = async {
                    let stopped = asr.pause().await?;
                    check_session(&sessions, &target)?;
                    if stopped.unconfirmed > 0 {
                        return fail("Some recognition workers are still stopping. Try again.");
                    }
                    let result = asr_models.load(&id).await?;
                    selected = true;
                    Ok(result)
                }
                .await;
                if (!was_paused || selected)
                    && sessions
                        .current()
                        .is_some_and(|current| Arc::ptr_eq(&current, &target))
                    && !target.closed()
                    && !asr.resume()
                {
                    target.add_paused(ModelRole::Asr);
                    return fail(
                        "Speech recognition is still stopping. Resume it in Loaded models.",
                    );
                }
                outcome
            })
        });
        self.change(call, &[ModelRole::Asr], false, run).await
    }

    /// Replace the local dialogue model, restoring the old one when the new
    /// model fails before a replacement is running.
    pub async fn select_dialog(&self, call: &CallHandle, id: &str) -> Result<Value> {
        if call.pipeline() != Pipeline::Cascade || self.external_dialog {
            return fail("This call does not use a local Cascade conversation model.");
        }
        let sessions = self.sessions.clone();
        let text_models = self.text_models.clone();
        let target = call.clone();
        let id = id.to_string();
        let run: RunFn = Box::new(move || {
            Box::pin(async move {
                let old = text_models.running_dialog().await;
                match text_models.load(&id).await {
                    Ok(result) => Ok(result),
                    Err(error) => {
                        let same = sessions
                            .current()
                            .is_some_and(|current| Arc::ptr_eq(&current, &target));
                        let Some(old) = old else {
                            return Err(error);
                        };
                        if !same
                            || target.closed()
                            || text_models.running_dialog().await.is_some()
                        {
                            return Err(error);
                        }
                        match text_models.load(&old).await {
                            Ok(_) => Err(error),
                            Err(_) => {
                                target.add_paused(ModelRole::Dialog);
                                fail(
                                    "Conversation switch and recovery failed. Load a conversation model to resume.",
                                )
                            }
                        }
                    }
                }
            })
        });
        self.change(call, &[ModelRole::Dialog], false, run).await
    }

    /// A voice selection runs the caller's swap inside the model pause so the
    /// cascade never speaks through a half-configured voice.
    pub async fn select_voice(&self, call: &CallHandle, run: RunFn) -> Result<Value> {
        if call.pipeline() != Pipeline::Cascade {
            return run().await;
        }
        let sessions = self.sessions.clone();
        let cascade = self.cascade.clone();
        let tts = self.tts.clone();
        let target = call.clone();
        let wrapped: RunFn = Box::new(move || {
            Box::pin(async move {
                let result = run().await?;
                check_session(&sessions, &target)?;
                if tts.configuration_issue().is_empty() {
                    target.remove_paused(ModelRole::Tts);
                    cascade.reset_failure(ModelRole::Tts);
                } else {
                    target.add_paused(ModelRole::Tts);
                }
                Ok(result)
            })
        });
        self.change(call, &[], false, wrapped).await
    }

    /// Resume every paused stage in one operation. Speech workers start on
    /// demand; no call session is re-created.
    pub async fn resume(&self, call: &CallHandle) -> Result<Value> {
        self.check(call)?;
        let roles = call.paused_roles();
        if roles.is_empty() {
            return fail("No call models are paused.");
        }
        let sessions = self.sessions.clone();
        let asr = self.asr.clone();
        let tts = self.tts.clone();
        let text_models = self.text_models.clone();
        let lab = self.lab_backbone.clone();
        let target = call.clone();
        let external_dialog = self.external_dialog;
        let run_roles = roles.clone();
        let run: RunFn = Box::new(move || {
            Box::pin(async move {
                if run_roles.contains(&ModelRole::Tts) {
                    let issue = tts.configuration_issue();
                    if !issue.is_empty() {
                        return fail(issue);
                    }
                }
                if (run_roles.contains(&ModelRole::Tts)
                    || run_roles.contains(&ModelRole::Dialog))
                    && lab.as_ref().is_some_and(|lab| lab.supported() > 0)
                {
                    if let Some(lab) = &lab {
                        lab.sync(true).await?;
                    }
                    check_session(&sessions, &target)?;
                }
                if run_roles.contains(&ModelRole::Dialog)
                    && !external_dialog
                    && !lab
                        .as_ref()
                        .is_some_and(|lab| lab.active(ModelRole::Dialog))
                {
                    match text_models.selected_dialog().await {
                        Some(id) => {
                            text_models.load(&id).await?;
                        }
                        None => {
                            if !text_models.healthy(8081).await {
                                return fail("Select a conversation model in Models.");
                            }
                        }
                    }
                }
                check_session(&sessions, &target)?;
                if run_roles.contains(&ModelRole::Asr) && !asr.resume() {
                    return fail("Speech recognition is still stopping. Please retry.");
                }
                Ok(json!({"message": "Models resumed. Speech workers start on demand."}))
            })
        });
        self.change(call, &roles, false, run).await
    }
}

/// One ASR catalog row, reduced to what the selection boundary checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrSelection {
    pub id: String,
    pub backend: String,
}

impl AsrSelection {
    pub fn new(id: impl Into<String>, backend: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            backend: backend.into(),
        }
    }
}

fn check_session(sessions: &CallSessions, call: &CallHandle) -> Result<()> {
    let Some(current) = sessions.current() else {
        return fail("Wait for a connected call before changing models.");
    };
    if !Arc::ptr_eq(&current, call) || call.closed() || call.setup_pending() {
        return fail("Wait for a connected call before changing models.");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use serde_json::json;

    use crate::model_lifecycle::{
        self as lifecycle, GpuProcesses, JobInfo, ManagedSpeech, ModelUnloader,
        ModelUnloaderConfig, PauseModel, ResidentModels, ResidentModelsConfig, Roster,
        TextModelWorkers, TextWorker, TtsWorker, TtsWorkers, UnloadAllReport, Worker,
    };

    struct FakeWorker {
        pid: u32,
        alive: AtomicBool,
        kills: AtomicUsize,
    }

    impl FakeWorker {
        fn new(pid: u32) -> Arc<Self> {
            Arc::new(Self {
                pid,
                alive: AtomicBool::new(true),
                kills: AtomicUsize::new(0),
            })
        }

        fn kill(&self) {
            self.kills.fetch_add(1, Ordering::SeqCst);
            self.alive.store(false, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl Worker for FakeWorker {
        fn pid(&self) -> Option<u32> {
            Some(self.pid)
        }

        fn alive(&self) -> bool {
            self.alive.load(Ordering::SeqCst)
        }

        async fn wait_exit(&self, _timeout: Duration) -> bool {
            !self.alive()
        }
    }

    struct FakeCascade {
        enabled: AtomicBool,
        paused: AtomicBool,
        aborted: AtomicBool,
        drain_gate: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    }

    impl FakeCascade {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                enabled: AtomicBool::new(true),
                paused: AtomicBool::new(false),
                aborted: AtomicBool::new(false),
                drain_gate: Mutex::new(None),
            })
        }

        fn enabled(&self) -> bool {
            self.enabled.load(Ordering::SeqCst) && !self.paused.load(Ordering::SeqCst)
        }

        fn begin_session(&self) {
            self.paused.store(false, Ordering::SeqCst);
            self.enabled.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl CascadeControl for FakeCascade {
        fn cancel_all(&self) {
            self.aborted.store(true, Ordering::SeqCst);
        }

        async fn drain(&self) {
            let gate = match self.drain_gate.lock() {
                Ok(mut guard) => guard.take(),
                Err(poisoned) => poisoned.into_inner().take(),
            };
            if let Some(gate) = gate {
                let _ = gate.await;
            }
        }

        fn reset_failure(&self, _role: ModelRole) {}

        fn set_paused_by_models(&self, paused: bool) {
            self.paused.store(paused, Ordering::SeqCst);
        }

        fn reset_avatar(&self) {}
    }

    impl lifecycle::CascadeState for FakeCascade {
        fn dead(&self) -> bool {
            false
        }
    }

    impl lifecycle::CascadeUnload for FakeCascade {
        fn cancel_all(&self) {
            CascadeControl::cancel_all(self);
        }

        fn mark_dead(&self) {}
    }

    struct FakeOutput {
        events: Arc<Mutex<Vec<String>>>,
    }

    impl OutputSink for FakeOutput {
        fn clear(&self) {
            self.events.lock().unwrap().push("clear".to_string());
        }
    }

    struct FakeAsr {
        events: Arc<Mutex<Vec<String>>>,
        paused: AtomicBool,
        resume_ok: AtomicBool,
        report: Mutex<Option<PauseReport>>,
        speakers: Mutex<Vec<Arc<dyn Worker>>>,
        device: String,
        backend: String,
        exe: Option<String>,
    }

    impl FakeAsr {
        fn new(events: Arc<Mutex<Vec<String>>>) -> Arc<Self> {
            Arc::new(Self {
                events,
                paused: AtomicBool::new(false),
                resume_ok: AtomicBool::new(true),
                report: Mutex::new(None),
                speakers: Mutex::new(Vec::new()),
                device: "cpu".to_string(),
                backend: "speech.cpp".to_string(),
                exe: None,
            })
        }
    }

    #[async_trait]
    impl AsrControl for FakeAsr {
        fn paused(&self) -> bool {
            self.paused.load(Ordering::SeqCst)
        }

        async fn pause(&self) -> Result<PauseReport> {
            self.events.lock().unwrap().push("pause ASR".to_string());
            if let Some(report) = self.report.lock().unwrap().take() {
                return Ok(report);
            }
            self.paused.store(true, Ordering::SeqCst);
            Ok(PauseReport { stopped: 1, unconfirmed: 0 })
        }

        fn resume(&self) -> bool {
            self.events.lock().unwrap().push("resume ASR".to_string());
            if self.resume_ok.load(Ordering::SeqCst) {
                self.paused.store(false, Ordering::SeqCst);
            }
            self.resume_ok.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl lifecycle::AsrWorkers for FakeAsr {
        fn workers(&self) -> Vec<Arc<dyn Worker>> {
            self.speakers.lock().unwrap().clone()
        }

        fn device(&self) -> String {
            self.device.clone()
        }

        fn backend(&self) -> String {
            self.backend.clone()
        }

        fn paused(&self) -> bool {
            self.paused.load(Ordering::SeqCst)
        }

        fn exe(&self) -> Option<String> {
            self.exe.clone()
        }

        async fn pause(&self) -> lifecycle::Result<lifecycle::PauseReport> {
            self.paused.store(true, Ordering::SeqCst);
            let stopped = self.speakers.lock().unwrap().len();
            Ok(lifecycle::PauseReport { stopped, unconfirmed: 0 })
        }
    }

    struct FakeAsrModels {
        events: Arc<Mutex<Vec<String>>>,
        model: Mutex<Option<String>>,
    }

    #[async_trait]
    impl AsrModels for FakeAsrModels {
        fn validate(&self, _id: &str) -> Result<()> {
            Ok(())
        }

        async fn load(&self, id: &str) -> Result<Value> {
            self.events.lock().unwrap().push(format!("select {id}"));
            *self.model.lock().unwrap() = Some(id.to_string());
            Ok(json!({"loaded": true}))
        }
    }

    struct FakeTts {
        events: Arc<Mutex<Vec<String>>>,
        model: Mutex<String>,
        worker: Mutex<Option<Arc<FakeWorker>>>,
        transient: Mutex<Option<(String, Arc<FakeWorker>)>>,
        device: String,
        issue: Mutex<String>,
    }

    impl FakeTts {
        fn new(events: Arc<Mutex<Vec<String>>>, model: &str, worker: Arc<FakeWorker>) -> Arc<Self> {
            Arc::new(Self {
                events,
                model: Mutex::new(model.to_string()),
                worker: Mutex::new(Some(worker)),
                transient: Mutex::new(None),
                device: "cuda".to_string(),
                issue: Mutex::new(String::new()),
            })
        }

        fn stop_persistent(&self) {
            self.events.lock().unwrap().push("stop voice".to_string());
            if let Some(worker) = self.worker.lock().unwrap().take() {
                worker.kill();
            }
        }
    }

    impl TtsControl for FakeTts {
        fn configuration_issue(&self) -> String {
            self.issue.lock().unwrap().clone()
        }

        fn stop_worker(&self) {
            self.stop_persistent();
        }
    }

    impl TtsWorkers for FakeTts {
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
            let (model, worker) = self.transient.lock().unwrap().clone()?;
            Some(TtsWorker {
                model,
                worker,
                device: "cpu".to_string(),
                transient: true,
            })
        }

        fn stop_worker(&self) {
            self.stop_persistent();
        }

        fn stop_transient(&self) {
            if let Some((_, worker)) = self.transient.lock().unwrap().take() {
                worker.kill();
            }
        }
    }

    struct FakeText {
        events: Arc<Mutex<Vec<String>>>,
        running: Mutex<HashMap<String, TextWorker>>,
        selected: Mutex<Option<String>>,
        fail_all: AtomicBool,
        healthy: AtomicBool,
    }

    impl FakeText {
        fn new(events: Arc<Mutex<Vec<String>>>, dialog: Arc<FakeWorker>) -> Arc<Self> {
            let mut running = HashMap::new();
            running.insert(
                "dialog".to_string(),
                TextWorker {
                    id: "dialog-old".to_string(),
                    role: "dialog".to_string(),
                    device: None,
                    worker: dialog,
                },
            );
            Arc::new(Self {
                events,
                running: Mutex::new(running),
                selected: Mutex::new(Some("dialog-old".to_string())),
                fail_all: AtomicBool::new(false),
                healthy: AtomicBool::new(true),
            })
        }
    }

    #[async_trait]
    impl DialogModels for FakeText {
        async fn running_dialog(&self) -> Option<String> {
            self.running
                .lock()
                .unwrap()
                .get("dialog")
                .map(|record| record.id.clone())
        }

        async fn load(&self, id: &str) -> Result<Value> {
            self.running.lock().unwrap().remove("dialog");
            self.events.lock().unwrap().push(format!("load {id}"));
            if id == "bad" || self.fail_all.load(Ordering::SeqCst) {
                return Err(ModelChangeError::new("Insufficient memory."));
            }
            let worker = FakeWorker::new(555);
            self.running.lock().unwrap().insert(
                "dialog".to_string(),
                TextWorker {
                    id: id.to_string(),
                    role: "dialog".to_string(),
                    device: None,
                    worker,
                },
            );
            *self.selected.lock().unwrap() = Some(id.to_string());
            Ok(json!({"loaded": true}))
        }

        async fn selected_dialog(&self) -> Option<String> {
            self.selected.lock().unwrap().clone()
        }

        async fn healthy(&self, _port: u16) -> bool {
            self.healthy.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl TextModelWorkers for FakeText {
        fn running(&self) -> Vec<TextWorker> {
            let mut records: Vec<TextWorker> = self.running.lock().unwrap().values().cloned().collect();
            records.sort_by_key(|record| match record.role.as_str() {
                "dialog" => 0,
                "brain" => 1,
                _ => 2,
            });
            records
        }

        async fn unload_role(&self, role: &str) -> lifecycle::Result<()> {
            self.running.lock().unwrap().remove(role);
            Ok(())
        }

        async fn unload_all(&self) -> UnloadAllReport {
            let mut roles = Vec::new();
            let mut running = self.running.lock().unwrap();
            for (role, _record) in running.drain() {
                roles.push(role);
            }
            UnloadAllReport { unloaded: roles, warnings: Vec::new() }
        }
    }

    struct FakeManager {
        client: Mutex<Option<Arc<FakeWorker>>>,
        active_id: Mutex<Option<String>>,
        switching: AtomicBool,
        released: Mutex<Option<bool>>,
    }

    impl FakeManager {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                client: Mutex::new(None),
                active_id: Mutex::new(None),
                switching: AtomicBool::new(false),
                released: Mutex::new(None),
            })
        }
    }

    #[async_trait]
    impl ManagedSpeech for FakeManager {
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
            Some("cuda".to_string())
        }

        fn switching(&self) -> bool {
            self.switching.load(Ordering::SeqCst)
        }

        async fn unload(&self) -> lifecycle::Result<()> {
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

    struct FakeRoster {
        models: Mutex<Vec<Value>>,
    }

    #[async_trait]
    impl Roster for FakeRoster {
        async fn roster(&self) -> Value {
            json!({"models": self.models.lock().unwrap().clone()})
        }
    }

    struct FakeGpu {
        usage: HashMap<u32, Option<f64>>,
    }

    #[async_trait]
    impl GpuProcesses for FakeGpu {
        async fn usage(&self) -> HashMap<u32, Option<f64>> {
            self.usage.clone()
        }
    }

    struct FakeDuplex {
        events: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl DuplexPause for FakeDuplex {
        async fn pause_model(&self, run: BoxRun) -> Result<Value> {
            self.events.lock().unwrap().push("bridge".to_string());
            run.await
        }
    }

    struct Fixture {
        call: CallHandle,
        sessions: Arc<CallSessions>,
        cascade: Arc<FakeCascade>,
        changes: Arc<LiveModelChanges>,
        events: Arc<Mutex<Vec<String>>>,
        asr: Arc<FakeAsr>,
        asr_models: Arc<FakeAsrModels>,
        tts: Arc<FakeTts>,
        text: Arc<FakeText>,
        manager: Arc<FakeManager>,
        resident: Arc<ResidentModels>,
    }

    fn fixture() -> Fixture {
        let events = Arc::new(Mutex::new(Vec::new()));
        let call = Arc::new(CallModel::new("same", Pipeline::Cascade));
        let sessions = Arc::new(CallSessions::new());
        sessions.start(call.clone());
        let cascade = FakeCascade::new();
        let asr = FakeAsr::new(events.clone());
        let asr_models = Arc::new(FakeAsrModels {
            events: events.clone(),
            model: Mutex::new(None),
        });
        let tts = FakeTts::new(events.clone(), "one", FakeWorker::new(199));
        let text = FakeText::new(events.clone(), FakeWorker::new(100));
        let changes = Arc::new(LiveModelChanges::new(LiveModelChangesConfig {
            sessions: sessions.clone(),
            cascade: cascade.clone(),
            asr: asr.clone(),
            asr_models: asr_models.clone(),
            tts: tts.clone(),
            text_models: text.clone(),
            lab_backbone: None,
            external_dialog: false,
            sov_omni: false,
            interrupt: Arc::new(|| {}),
            output: Arc::new(FakeOutput { events: events.clone() }),
            duplex: None,
        }));
        let roster = Arc::new(FakeRoster {
            models: Mutex::new(vec![
                json!({"id":"asr-one","label":"asr-one","component":true,"role":"asr","active":true,"installed":true}),
                json!({"id":"dialog-one","label":"dialog-one","component":true,"role":"dialog","active":true,"installed":true}),
                json!({"id":"tts-one","label":"tts-one","component":true,"role":"tts","active":true,"installed":true}),
            ]),
        });
        let manager = FakeManager::new();
        let busy = Arc::new(AtomicBool::new(false));
        let busy_read = busy.clone();
        let busy_reserve = busy.clone();
        let busy_release = busy.clone();
        let resident = ResidentModels::new(ResidentModelsConfig {
            roster: roster.clone(),
            live: Some(sessions.clone()),
            manager: Some(manager.clone()),
            text_models: Some(text.clone()),
            tts: Some(tts.clone()),
            asr: Some(asr.clone()),
            embedding: None,
            cascade: Some(cascade.clone()),
            changes: Some(changes.clone()),
            pipeline: Arc::new(|| "cascade".to_string()),
            busy: Arc::new(move || busy_read.load(Ordering::SeqCst)),
            reserve: Arc::new(move || busy_reserve.store(true, Ordering::SeqCst)),
            release: Arc::new(move || busy_release.store(false, Ordering::SeqCst)),
            gpu_processes: Arc::new(FakeGpu { usage: HashMap::new() }),
        });
        Fixture {
            call,
            sessions,
            cascade,
            changes,
            events,
            asr,
            asr_models,
            tts,
            text,
            manager,
            resident,
        }
    }

    async fn settled(models: &Arc<ResidentModels>) -> JobInfo {
        for _ in 0..200 {
            if !models.status().running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(!models.status().running);
        models.status()
    }

    async fn unload_settled(job: &Arc<ModelUnloader>) -> lifecycle::UnloadStatus {
        for _ in 0..200 {
            if !job.status().running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(!job.status().running);
        job.status()
    }

    #[tokio::test]
    async fn offload_and_resume_a_voice_without_losing_conversation_or_call_identity() {
        let f = fixture();
        let view = f.resident.snapshot().await;
        assert_eq!(view["models"][0]["unloadable"], true);

        let job = f.resident.start("tts-one").unwrap();
        assert!(job.running);
        assert_eq!(job.phase, "unloading");
        assert!(f.resident.start("tts-one").is_err());

        let done = settled(&f.resident).await;
        assert_eq!(done.phase, "done", "job error: {:?}", done.error);
        assert!(f.cascade.aborted.load(Ordering::SeqCst));
        assert!(!f.cascade.enabled());
        assert_eq!(f.sessions.current().unwrap().id(), "same");
        assert_eq!(
            *f.events.lock().unwrap(),
            vec!["clear".to_string(), "stop voice".to_string()]
        );

        let view = f.resident.snapshot().await;
        assert_eq!(view["pausedRoles"], json!(["tts"]));
        assert_eq!(view["canResume"], true);
        assert_eq!(view["requirements"][2]["state"], "paused");

        f.resident.resume().unwrap();
        let done = settled(&f.resident).await;
        assert_eq!(done.phase, "done");
        assert!(f.cascade.enabled());
        assert!(!f.call.model_paused());
        assert!(f.sessions.current().is_some());
    }

    #[tokio::test]
    async fn unload_all_supports_partial_replacement_and_one_click_resume() {
        let f = fixture();
        let job = ModelUnloader::new(ModelUnloaderConfig {
            live: Some(f.sessions.clone()),
            manager: Some(f.manager.clone()),
            cascade: Some(f.cascade.clone()),
            changes: Some(f.changes.clone()),
            tts: Some(f.tts.clone()),
            asr: Some(f.asr.clone()),
            text_models: Some(f.text.clone()),
            ..ModelUnloaderConfig::default()
        });
        job.start().unwrap();
        let status = unload_settled(&job).await;
        assert_eq!(
            status.warnings,
            vec!["Call connected. Resume models in Loaded models.".to_string()]
        );
        assert!(!f.cascade.enabled());
        assert_eq!(
            f.call.paused_role_names(),
            vec!["asr".to_string(), "dialog".to_string(), "tts".to_string()]
        );

        let tts = f.tts.clone();
        let run: RunFn = Box::new(move || {
            Box::pin(async move {
                *tts.model.lock().unwrap() = "two".to_string();
                Ok(json!({"selected": true}))
            })
        });
        f.changes.select_voice(&f.call, run).await.unwrap();
        assert_eq!(
            f.call.paused_role_names(),
            vec!["asr".to_string(), "dialog".to_string()]
        );
        assert!(!f.cascade.enabled());

        f.changes
            .select_dialog(&f.call, "dialog-replacement")
            .await
            .unwrap();
        assert_eq!(f.call.paused_role_names(), vec!["asr".to_string()]);
        assert!(!f.cascade.enabled());

        f.changes.resume(&f.call).await.unwrap();
        assert!(f.cascade.enabled());
        assert!(!f.asr.paused());
        assert_eq!(
            f.text.selected.lock().unwrap().as_deref(),
            Some("dialog-replacement")
        );
    }

    #[tokio::test]
    async fn dialog_load_failure_restores_the_old_model_or_leaves_a_resumable_pause() {
        let f = fixture();
        let error = f
            .changes
            .select_dialog(&f.call, "bad")
            .await
            .unwrap_err();
        assert!(error.message().contains("Insufficient"));
        assert_eq!(
            f.text.running.lock().unwrap()["dialog"].id.as_str(),
            "dialog-old"
        );
        assert!(f.cascade.enabled());

        f.text.fail_all.store(true, Ordering::SeqCst);
        let error = f
            .changes
            .select_dialog(&f.call, "bad")
            .await
            .unwrap_err();
        assert!(error.message().contains("recovery failed"));
        assert!(!f.cascade.enabled());
        assert!(!f.call.closed());
        assert_eq!(f.call.paused_role_names(), vec!["dialog".to_string()]);
    }

    #[tokio::test]
    async fn asr_retires_all_speakers_before_replacement_and_keeps_the_multi_speaker_boundary() {
        let f = fixture();
        f.call.add_mic();
        let error = f
            .changes
            .select_asr(&f.call, &AsrSelection::new("native", "nemotron-stream"))
            .await
            .unwrap_err();
        assert!(error.message().contains("one microphone"));
        assert!(f.events.lock().unwrap().is_empty());

        f.changes
            .select_asr(&f.call, &AsrSelection::new("parakeet", "speech.cpp"))
            .await
            .unwrap();
        assert_eq!(
            *f.events.lock().unwrap(),
            vec![
                "clear".to_string(),
                "pause ASR".to_string(),
                "select parakeet".to_string(),
                "resume ASR".to_string()
            ]
        );
        assert_eq!(f.call.mics(), 2);
        assert_eq!(f.asr_models.model.lock().unwrap().as_deref(), Some("parakeet"));

        *f.asr.report.lock().unwrap() = Some(PauseReport { stopped: 0, unconfirmed: 1 });
        f.asr.resume_ok.store(false, Ordering::SeqCst);
        let error = f
            .changes
            .select_asr(&f.call, &AsrSelection::new("other", "speech.cpp"))
            .await
            .unwrap_err();
        assert!(error.message().contains("still stopping"));
        assert_eq!(f.asr_models.model.lock().unwrap().as_deref(), Some("parakeet"));
        assert!(f.call.model_paused());
    }

    #[tokio::test]
    async fn a_late_selection_cannot_mutate_a_new_call_or_race_a_second_switch() {
        let f = fixture();
        let (release, gate) = tokio::sync::oneshot::channel();
        *f.cascade.drain_gate.lock().unwrap() = Some(gate);

        let changes = f.changes.clone();
        let call = f.call.clone();
        let update = tokio::spawn(async move {
            changes.select_dialog(&call, "new").await
        });
        for _ in 0..200 {
            if f.call.swapping() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(f.call.swapping());
        let error = f
            .changes
            .select_dialog(&f.call, "other")
            .await
            .unwrap_err();
        assert!(error.message().contains("operation"));

        f.call.set_closed(true);
        let replacement = Arc::new(CallModel::new("replacement", Pipeline::Cascade));
        f.sessions.start(replacement);
        f.cascade.begin_session();
        release.send(()).unwrap();
        let error = update.await.unwrap().unwrap_err();
        assert!(error.message().contains("connected call"));
        assert!(f.cascade.enabled());
        assert_eq!(
            *f.events.lock().unwrap(),
            vec!["clear".to_string()]
        );
        assert_eq!(f.sessions.current().unwrap().id(), "replacement");
    }

    #[tokio::test]
    async fn a_duplex_worker_is_stopped_through_its_bridge_not_through_the_cascade() {
        let f = fixture();
        let call = Arc::new(CallModel::new("duplex", Pipeline::SemiFullDuplex));
        f.sessions.start(call.clone());
        let duplex = Arc::new(FakeDuplex { events: f.events.clone() });
        let changes = LiveModelChanges::new(LiveModelChangesConfig {
            sessions: f.sessions.clone(),
            cascade: f.cascade.clone(),
            asr: f.asr.clone(),
            asr_models: f.asr_models.clone(),
            tts: f.tts.clone(),
            text_models: f.text.clone(),
            lab_backbone: None,
            external_dialog: false,
            sov_omni: false,
            interrupt: Arc::new(|| {}),
            output: Arc::new(FakeOutput { events: f.events.clone() }),
            duplex: Some(duplex),
        });
        let events = f.events.clone();
        let run: RunFn = Box::new(move || {
            Box::pin(async move {
                events.lock().unwrap().push("stop".to_string());
                Ok(Value::Null)
            })
        });
        changes
            .offload(Some(&call), OffloadRole::SpeechToSpeech, run)
            .await
            .unwrap();
        assert_eq!(
            *f.events.lock().unwrap(),
            vec!["bridge".to_string(), "stop".to_string()]
        );
        let error = changes.select_dialog(&call, "dialog-next").await.unwrap_err();
        assert!(error.message().contains("local Cascade"));
    }

    // Keep the trait import used even when a fixture branch is not exercised.
    #[allow(dead_code)]
    fn _pause_trait_is_a_seam(_: Arc<dyn PauseModel>) {}
}