//! Automatic call memory, ported from \`src/call-memory.js\`.
//!
//! Grants belong to active microphone subscriptions only. A roster entry never
//! grants access, each server member can disable their own memory, and revoked
//! profiles stay revoked. Transcript text never appears in logs.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::{watch, Mutex};

use crate::brain_client::{BrainClient, BrainError, IngestRequest, IngestResult, RequestOptions};
use crate::store::{call_memory_on, Store};

const DEDUPE_LIMIT: usize = 1024;

#[derive(Clone, Debug)]
pub struct CallMic {
    pub user_id: String,
    pub name: String,
    pub token: u64,
}

impl CallMic {
    pub fn new(user_id: impl Into<String>, name: impl Into<String>) -> Self {
        static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
        Self {
            user_id: user_id.into(),
            name: name.into(),
            token: NEXT_TOKEN.fetch_add(1, Ordering::SeqCst),
        }
    }
}

/// The live-call fields automatic memory is allowed to inspect.
#[derive(Clone, Debug)]
pub struct CallSession {
    pub guild_id: String,
    pub brain_guild_id: Option<String>,
    pub owner_id: String,
    pub local: bool,
    pub closed: bool,
    pub pipeline: String,
    pub mics: Vec<CallMic>,
}

impl CallSession {
    pub fn new(guild_id: impl Into<String>, owner_id: impl Into<String>) -> Self {
        Self {
            guild_id: guild_id.into(),
            brain_guild_id: None,
            owner_id: owner_id.into(),
            local: false,
            closed: false,
            pipeline: "cascade".to_string(),
            mics: Vec::new(),
        }
    }

    pub fn mic(&self, user_id: &str) -> Option<&CallMic> {
        self.mics.iter().find(|mic| mic.user_id == user_id)
    }

    pub fn scope(&self, user_id: &str) -> String {
        format!(
            "{}:{}",
            self.brain_guild_id.as_deref().unwrap_or(&self.guild_id),
            user_id
        )
    }
}

/// Narrow view of the live call used by the memory runtime.
pub trait CallHost: Send + Sync {
    fn current(&self) -> Option<CallSession>;
    fn asr_enabled(&self) -> bool;
    fn can_listen(&self, user_id: &str) -> bool;
}

/// Narrow Brain surface so tests never need HTTP.
#[async_trait]
pub trait BrainSink: Send + Sync {
    async fn grant(&self, scope: &str, user_id: &str, name: &str) -> Result<Value, BrainError>;
    async fn status(&self) -> Result<Value, BrainError>;
    async fn process(&self, scope: &str, session: &str) -> Result<Value, BrainError>;
    async fn ingest_call_segment(
        &self,
        request: IngestRequest<'_>,
    ) -> Result<IngestResult, BrainError>;
}

#[async_trait]
impl BrainSink for BrainClient {
    async fn grant(&self, scope: &str, user_id: &str, name: &str) -> Result<Value, BrainError> {
        BrainClient::grant(self, scope, user_id, name, RequestOptions::default()).await
    }

    async fn status(&self) -> Result<Value, BrainError> {
        BrainClient::status(self, RequestOptions::default()).await
    }

    async fn process(&self, scope: &str, session: &str) -> Result<Value, BrainError> {
        BrainClient::process(self, scope, session, RequestOptions::default()).await
    }

    async fn ingest_call_segment(
        &self,
        request: IngestRequest<'_>,
    ) -> Result<IngestResult, BrainError> {
        BrainClient::ingest_call_segment(self, request).await
    }
}

#[derive(Clone, Debug)]
pub struct CallSegment {
    pub scope: String,
    pub session: String,
    pub speaker: String,
    pub text: String,
    pub at_ms: i64,
    pub external_id: String,
}

impl CallSegment {
    pub fn new(
        scope: impl Into<String>,
        session: impl Into<String>,
        speaker: impl Into<String>,
        text: impl Into<String>,
        at_ms: i64,
    ) -> Self {
        Self {
            scope: scope.into(),
            session: session.into(),
            speaker: speaker.into(),
            text: text.into(),
            at_ms,
            external_id: String::new(),
        }
    }

    pub fn with_external_id(mut self, external_id: impl Into<String>) -> Self {
        self.external_id = external_id.into();
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct ConsentInfo {
    pub guild_id: String,
    pub user_id: String,
    pub scope: Option<String>,
    pub resumed: bool,
}

impl ConsentInfo {
    pub fn new(guild_id: impl Into<String>, user_id: impl Into<String>) -> Self {
        let guild_id = guild_id.into();
        let user_id = user_id.into();
        Self {
            scope: Some(format!("{guild_id}:{user_id}")),
            guild_id,
            user_id,
            resumed: false,
        }
    }

    pub fn resumed(mut self) -> Self {
        self.resumed = true;
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChangeInfo {
    pub domain: String,
    pub guild_id: String,
    pub user_id: String,
    pub scope: Option<String>,
}

impl ChangeInfo {
    pub fn auto_memory(guild_id: impl Into<String>, user_id: impl Into<String>) -> Self {
        let guild_id = guild_id.into();
        let user_id = user_id.into();
        Self {
            domain: "autoMemory".to_string(),
            scope: Some(format!("{guild_id}:{user_id}")),
            guild_id,
            user_id,
        }
    }
}

#[derive(Clone)]
pub struct CallMemoryConfig {
    pub live_processing: bool,
    pub batch_ms: u64,
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
    pub ready: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Default for CallMemoryConfig {
    fn default() -> Self {
        Self {
            live_processing: false,
            batch_ms: 15_000,
            now: Arc::new(crate::brain::now_ms),
            ready: Arc::new(|| true),
        }
    }
}

#[derive(Clone)]
struct Grant {
    id: u64,
    since: i64,
    pending: Option<watch::Receiver<bool>>,
}

#[derive(Clone, Debug, Default)]
struct ScheduleState {
    timer: bool,
    running: bool,
    again: bool,
    retries: u32,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct SegmentKey {
    grant: u64,
    scope: String,
    session: String,
    speaker: String,
    at_ms: i64,
    text: String,
}

#[derive(Default)]
struct Dedupe {
    set: HashSet<SegmentKey>,
    order: VecDeque<SegmentKey>,
}

impl Dedupe {
    fn insert(&mut self, key: SegmentKey) -> bool {
        if self.set.contains(&key) {
            return false;
        }
        self.set.insert(key.clone());
        self.order.push_back(key);
        while self.order.len() > DEDUPE_LIMIT {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
        true
    }

    fn remove(&mut self, key: &SegmentKey) {
        if self.set.remove(key) {
            self.order.retain(|existing| existing != key);
        }
    }
}

pub struct CallMemory<S: BrainSink> {
    host: Arc<dyn CallHost>,
    store: Arc<Mutex<Store>>,
    sink: Arc<S>,
    config: CallMemoryConfig,
    grants: Mutex<HashMap<u64, Grant>>,
    schedule: StdMutex<HashMap<u64, ScheduleState>>,
    dedupe: Mutex<Dedupe>,
    next_grant: AtomicU64,
}

impl<S: BrainSink + 'static> CallMemory<S> {
    pub fn new(
        host: Arc<dyn CallHost>,
        store: Arc<Mutex<Store>>,
        sink: Arc<S>,
        config: CallMemoryConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            host,
            store,
            sink,
            config,
            grants: Mutex::new(HashMap::new()),
            schedule: StdMutex::new(HashMap::new()),
            dedupe: Mutex::new(Dedupe::default()),
            next_grant: AtomicU64::new(1),
        })
    }

    fn microphone(&self, scope: &str, user_id: &str) -> Option<CallMic> {
        let session = self.host.current()?;
        if session.closed {
            return None;
        }
        let guild = session
            .brain_guild_id
            .as_deref()
            .unwrap_or(&session.guild_id);
        if scope != format!("{guild}:{user_id}") {
            return None;
        }
        if session.local && user_id != session.owner_id {
            return None;
        }
        session.mic(user_id).cloned()
    }

    async fn allowed(&self, scope: &str, user_id: &str, mic: &CallMic) -> bool {
        if !self.host.asr_enabled() || !self.host.can_listen(user_id) {
            return false;
        }
        let current = match self.microphone(scope, user_id) {
            Some(current) => current,
            None => return false,
        };
        if current.token != mic.token {
            return false;
        }
        let store = self.store.lock().await;
        let prefs = match store.prefs(scope) {
            Ok(prefs) => prefs,
            Err(_) => return false,
        };
        if !call_memory_on(&prefs) {
            return false;
        }
        match store.profile_revoked(scope, user_id) {
            Ok(revoked) => !revoked,
            Err(_) => false,
        }
    }

    /// Recreate the microphone grant after a consent or privacy change.
    /// \`changed\` also moves the cutoff forward so speech that began before a
    /// mid-call opt-in is not ingested.
    pub async fn refresh(&self, info: &ConsentInfo, changed: bool) -> bool {
        let expected = format!("{}:{}", info.guild_id, info.user_id);
        let scope = info.scope.as_deref().unwrap_or(&expected);
        if scope != expected {
            return false;
        }
        let mic = match self.microphone(scope, &info.user_id) {
            Some(mic) => mic,
            None => return false,
        };
        self.grants.lock().await.remove(&mic.token);
        let prefs = {
            let store = self.store.lock().await;
            match store.prefs(scope) {
                Ok(prefs) => prefs,
                Err(_) => return false,
            }
        };
        if !call_memory_on(&prefs) {
            return true;
        }
        if !self.allowed(scope, &info.user_id, &mic).await {
            return false;
        }
        // Grant creates a people row. Preserve the resolved default before that
        // row would make a legacy guest look like a prior Brain user.
        let pin = prefs
            .get("callMemory")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && !prefs
                .get("autoMemory")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if pin {
            let mut store = self.store.lock().await;
            let _ = store.pin_call_default(scope);
        }
        let since = if changed { (self.config.now)() } else { 0 };
        let (sender, receiver) = watch::channel(false);
        let id = self.next_grant.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut grants = self.grants.lock().await;
            grants.insert(
                mic.token,
                Grant {
                    id,
                    since,
                    pending: Some(receiver),
                },
            );
        }
        let result = self
            .sink
            .grant(scope, &info.user_id, &mic.name)
            .await;
        let _ = sender.send(true);
        if result.is_err() {
            let mut grants = self.grants.lock().await;
            if grants.get(&mic.token).map(|grant| grant.id) == Some(id) {
                grants.remove(&mic.token);
            }
            return false;
        }
        let same = {
            let grants = self.grants.lock().await;
            grants.get(&mic.token).map(|grant| grant.id) == Some(id)
        };
        same && self.allowed(scope, &info.user_id, &mic).await
    }

    /// Non-blocking consent hook used by the live-call event wiring.
    pub fn on_consent(self: &Arc<Self>, info: ConsentInfo) {
        let this = self.clone();
        tokio::spawn(async move {
            let changed = info.resumed;
            let _ = this.refresh(&info, changed).await;
        });
    }

    pub async fn changed(&self, info: ChangeInfo) -> Value {
        if info.domain != "autoMemory" {
            return json!({"applied": false});
        }
        let consent = ConsentInfo {
            guild_id: info.guild_id,
            user_id: info.user_id,
            scope: info.scope,
            resumed: false,
        };
        let applied = self.refresh(&consent, true).await;
        json!({"applied": applied})
    }

    pub async fn ingest(self: &Arc<Self>, segment: CallSegment) -> Option<Value> {
        let CallSegment {
            scope,
            session,
            speaker,
            text,
            at_ms,
            external_id,
        } = segment;
        let mic = self.microphone(&scope, &speaker)?;
        let grant = {
            let grants = self.grants.lock().await;
            grants.get(&mic.token).cloned()?
        };
        if at_ms < grant.since || !self.allowed(&scope, &speaker, &mic).await {
            return None;
        }
        if let Some(mut pending) = grant.pending.clone() {
            while !*pending.borrow_and_update() {
                if pending.changed().await.is_err() {
                    break;
                }
            }
        }
        let same = {
            let grants = self.grants.lock().await;
            grants.get(&mic.token).map(|current| current.id) == Some(grant.id)
        };
        if !same || !self.allowed(&scope, &speaker, &mic).await {
            return None;
        }
        let key = SegmentKey {
            grant: grant.id,
            scope: scope.clone(),
            session: session.clone(),
            speaker: speaker.clone(),
            at_ms,
            text: text.clone(),
        };
        let inserted = {
            let mut dedupe = self.dedupe.lock().await;
            dedupe.insert(key.clone())
        };
        if !inserted {
            return None;
        }
        let request = IngestRequest {
            scope: &scope,
            session: &session,
            speaker: &speaker,
            external_id: &external_id,
            at_ms: Some(at_ms),
            text: &text,
            options: RequestOptions::default(),
        };
        match self.sink.ingest_call_segment(request).await {
            Ok(IngestResult::Ingested(value)) => {
                let valid = {
                    let grants = self.grants.lock().await;
                    grants.get(&mic.token).map(|current| current.id) == Some(grant.id)
                };
                if valid && self.allowed(&scope, &speaker, &mic).await {
                    self.schedule(grant, mic, scope, speaker, session);
                }
                Some(value)
            }
            Ok(IngestResult::Skipped) => None,
            Err(_) => {
                self.dedupe.lock().await.remove(&key);
                None
            }
        }
    }

    async fn valid(&self, grant: &Grant, mic: &CallMic, scope: &str, speaker: &str) -> bool {
        let same = {
            let grants = self.grants.lock().await;
            grants.get(&mic.token).map(|current| current.id) == Some(grant.id)
        };
        same && self.allowed(scope, speaker, mic).await
    }

    fn schedule(
        self: &Arc<Self>,
        grant: Grant,
        mic: CallMic,
        scope: String,
        speaker: String,
        session: String,
    ) {
        if !self.config.live_processing {
            return;
        }
        let local = self.host.current().map(|session| session.local).unwrap_or(false);
        let prefix = if local { "local:" } else { "discord:" };
        if !session.starts_with(prefix) {
            return;
        }
        {
            let mut states = self
                .schedule
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let state = states.entry(grant.id).or_default();
            if state.timer {
                return;
            }
            if state.running {
                state.again = true;
                return;
            }
            state.timer = true;
        }
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(this.config.batch_ms)).await;
            this.run_scheduled(grant, mic, scope, speaker, session).await;
        });
    }

    async fn run_scheduled(
        self: &Arc<Self>,
        grant: Grant,
        mic: CallMic,
        scope: String,
        speaker: String,
        session: String,
    ) {
        {
            let mut states = self
                .schedule
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(state) = states.get_mut(&grant.id) {
                state.timer = false;
                state.running = true;
            }
        }
        if self.valid(&grant, &mic, &scope, &speaker).await {
            if let Ok(status) = self.sink.status().await {
                if self.valid(&grant, &mic, &scope, &speaker).await {
                    let busy = status
                        .pointer("/scheduler/processing")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if busy || !(self.config.ready)() {
                        // Bounded retry during startup; the scheduler remains the fallback.
                        let mut states = self
                            .schedule
                            .lock()
                            .unwrap_or_else(|poison| poison.into_inner());
                        if let Some(state) = states.get_mut(&grant.id) {
                            if state.retries < 2 {
                                state.retries += 1;
                                state.again = true;
                            }
                        }
                    } else if self.valid(&grant, &mic, &scope, &speaker).await {
                        let _ = self.sink.process(&scope, &session).await;
                    }
                }
            }
        }
        let again = {
            let mut states = self
                .schedule
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            match states.get_mut(&grant.id) {
                Some(state) => {
                    state.running = false;
                    state.again
                }
                None => false,
            }
        };
        if again {
            {
                let mut states = self
                    .schedule
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                if let Some(state) = states.get_mut(&grant.id) {
                    state.again = false;
                }
            }
            if self.valid(&grant, &mic, &scope, &speaker).await {
                // Spawn the follow-up so the recursive future types stay finite.
                let this = self.clone();
                tokio::spawn(async move {
                    this.schedule(grant, mic, scope, speaker, session);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex as StdMutex;

    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::Semaphore;

    const GUILD: &str = "10";
    const OWNER: &str = "20";
    const GUEST: &str = "21";

    fn scope(user: &str) -> String {
        format!("{GUILD}:{user}")
    }

    fn segment(user: &str, text: &str, at_ms: i64) -> CallSegment {
        CallSegment::new(scope(user), "discord:10:100", user, text, at_ms)
    }

    struct FakeHost {
        session: StdMutex<Option<CallSession>>,
        asr: AtomicBool,
        listen: AtomicBool,
    }

    impl FakeHost {
        fn new() -> Arc<Self> {
            let mut session = CallSession::new(GUILD, OWNER);
            session.mics.push(CallMic::new(OWNER, "Caller"));
            session.mics.push(CallMic::new(GUEST, "Guest"));
            Arc::new(Self {
                session: StdMutex::new(Some(session)),
                asr: AtomicBool::new(true),
                listen: AtomicBool::new(true),
            })
        }

        fn replace_mic(&self, user: &str, mic: CallMic) {
            let mut session = self.session.lock().unwrap();
            let session = session.as_mut().unwrap();
            session.mics.retain(|current| current.user_id != user);
            session.mics.push(mic);
        }
    }

    impl CallHost for FakeHost {
        fn current(&self) -> Option<CallSession> {
            self.session.lock().unwrap().clone()
        }

        fn asr_enabled(&self) -> bool {
            self.asr.load(Ordering::SeqCst)
        }

        fn can_listen(&self, _user_id: &str) -> bool {
            self.listen.load(Ordering::SeqCst)
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Saved {
        scope: String,
        session: String,
        speaker: String,
        external_id: String,
        at_ms: i64,
        text: String,
    }

    struct FakeSink {
        granted: Mutex<Vec<(String, String, String)>>,
        saved: Mutex<Vec<Saved>>,
        runs: Mutex<Vec<(String, String)>>,
        status: Mutex<Value>,
        guest_gate: StdMutex<Option<Arc<Semaphore>>>,
    }

    impl Default for FakeSink {
        fn default() -> Self {
            Self {
                granted: Mutex::new(Vec::new()),
                saved: Mutex::new(Vec::new()),
                runs: Mutex::new(Vec::new()),
                status: Mutex::new(json!({"scheduler": {"processing": false}})),
                guest_gate: StdMutex::new(None),
            }
        }
    }

    impl FakeSink {
        fn gate_guest(&self, permits: usize) -> Arc<Semaphore> {
            let gate = Arc::new(Semaphore::new(permits));
            *self.guest_gate.lock().unwrap() = Some(gate.clone());
            gate
        }

        fn release_guest(&self) {
            if let Some(gate) = self.guest_gate.lock().unwrap().clone() {
                gate.add_permits(1);
            }
        }
    }

    #[async_trait]
    impl BrainSink for FakeSink {
        async fn grant(
            &self,
            scope: &str,
            user_id: &str,
            name: &str,
        ) -> Result<Value, BrainError> {
            self.granted.lock().await.push((
                scope.to_string(),
                user_id.to_string(),
                name.to_string(),
            ));
            let gate = self.guest_gate.lock().unwrap().clone();
            if user_id == GUEST {
                if let Some(gate) = gate {
                    let _ = gate.acquire().await;
                }
            }
            Ok(json!({"ok": true}))
        }

        async fn status(&self) -> Result<Value, BrainError> {
            Ok(self.status.lock().await.clone())
        }

        async fn process(&self, scope: &str, session: &str) -> Result<Value, BrainError> {
            self.runs
                .lock()
                .await
                .push((scope.to_string(), session.to_string()));
            Ok(json!({"ok": true}))
        }

        async fn ingest_call_segment(
            &self,
            request: IngestRequest<'_>,
        ) -> Result<IngestResult, BrainError> {
            self.saved.lock().await.push(Saved {
                scope: request.scope.to_string(),
                session: request.session.to_string(),
                speaker: request.speaker.to_string(),
                external_id: request.external_id.to_string(),
                at_ms: request.at_ms.unwrap_or(0),
                text: request.text.to_string(),
            });
            Ok(IngestResult::Ingested(json!({"ok": true})))
        }
    }

    struct Fixture {
        host: Arc<FakeHost>,
        store: Arc<Mutex<Store>>,
        sink: Arc<FakeSink>,
        memory: Arc<CallMemory<FakeSink>>,
        _directory: TempDir,
    }

    fn config() -> CallMemoryConfig {
        CallMemoryConfig {
            now: Arc::new(|| 100),
            ..CallMemoryConfig::default()
        }
    }

    fn fixture_with(settings: CallMemoryConfig) -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::new(directory.path()).unwrap();
        store
            .set_prefs(
                &scope(OWNER),
                &json!({"autoMemory": true, "callMemory": true}),
            )
            .unwrap();
        store
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": false, "callMemory": false}),
            )
            .unwrap();
        build_fixture(directory, store, FakeHost::new(), FakeSink::default(), settings)
    }

    fn build_fixture(
        directory: TempDir,
        store: Store,
        host: Arc<FakeHost>,
        sink: FakeSink,
        config: CallMemoryConfig,
    ) -> Fixture {
        let store = Arc::new(Mutex::new(store));
        let sink = Arc::new(sink);
        let memory = CallMemory::new(host.clone(), store.clone(), sink.clone(), config);
        Fixture {
            host,
            store,
            sink,
            memory,
            _directory: directory,
        }
    }

    async fn wait_for_grants(sink: &FakeSink, count: usize) {
        for _ in 0..200 {
            if sink.granted.lock().await.len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("grant did not start");
    }

    #[tokio::test]
    async fn discord_schedules_a_scoped_batch_coalesces_and_respects_withdrawal() {
        let config = CallMemoryConfig {
            live_processing: true,
            batch_ms: 15,
            now: Arc::new(|| 100),
            ready: Arc::new(|| true),
        };
        let f = fixture_with(config);
        f.store
            .lock()
            .await
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": true, "callMemory": true}),
            )
            .unwrap();
        assert_eq!(
            f.memory
                .changed(ChangeInfo::auto_memory(GUILD, GUEST))
                .await["applied"],
            true
        );
        let input = segment(GUEST, "My project is called Forest.", 101);
        assert!(f.memory.ingest(input.clone()).await.is_some());
        assert!(f.memory.ingest(input.clone()).await.is_none());
        assert_eq!(f.sink.saved.lock().await.len(), 1);
        assert!(f.sink.runs.lock().await.is_empty());
        tokio::time::sleep(Duration::from_millis(70)).await;
        assert_eq!(
            *f.sink.runs.lock().await,
            vec![(scope(GUEST), "discord:10:100".to_string())]
        );
        f.store
            .lock()
            .await
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": false, "callMemory": false}),
            )
            .unwrap();
        let _ = f
            .memory
            .changed(ChangeInfo::auto_memory(GUILD, GUEST))
            .await;
        assert!(f.memory.ingest(segment(GUEST, "late", 200)).await.is_none());
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(f.sink.runs.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn guest_consent_only_covers_future_transcripts() {
        let f = fixture_with(config());
        let consent = ConsentInfo::new(GUILD, GUEST);
        f.memory.on_consent(consent.clone());
        assert!(f
            .memory
            .ingest(segment(GUEST, "before", 99))
            .await
            .is_none());
        assert!(f.sink.granted.lock().await.is_empty());
        f.store
            .lock()
            .await
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": true, "callMemory": true}),
            )
            .unwrap();
        assert_eq!(
            f.memory
                .changed(ChangeInfo::auto_memory(GUILD, GUEST))
                .await["applied"],
            true
        );
        assert_eq!(
            *f.sink.granted.lock().await,
            vec![(
                scope(GUEST),
                GUEST.to_string(),
                "Guest".to_string()
            )]
        );
        assert!(f
            .memory
            .ingest(segment(GUEST, "before", 99))
            .await
            .is_none());
        let input = segment(GUEST, "My project is called Forest.", 101);
        assert!(f.memory.ingest(input.clone()).await.is_some());
        assert_eq!(*f.sink.saved.lock().await, vec![saved(&input)]);
        f.store
            .lock()
            .await
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": false, "callMemory": false}),
            )
            .unwrap();
        assert_eq!(
            f.memory
                .changed(ChangeInfo::auto_memory(GUILD, GUEST))
                .await["applied"],
            true
        );
        assert!(f.memory.ingest(input).await.is_none());
        assert_eq!(f.sink.saved.lock().await.len(), 1);
    }

    fn saved(segment: &CallSegment) -> Saved {
        Saved {
            scope: segment.scope.clone(),
            session: segment.session.clone(),
            speaker: segment.speaker.clone(),
            external_id: segment.external_id.clone(),
            at_ms: segment.at_ms,
            text: segment.text.clone(),
        }
    }

    #[tokio::test]
    async fn automatic_memory_is_on_by_default() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path()).unwrap();
        assert!(call_memory_on(&store.prefs(&scope(GUEST)).unwrap()));
        let host = FakeHost::new();
        let sink = FakeSink::default();
        let fixture = build_fixture(directory, store, host, sink, config());
        assert_eq!(
            fixture
                .memory
                .changed(ChangeInfo::auto_memory(GUILD, GUEST))
                .await["applied"],
            true
        );
        assert!(fixture
            .memory
            .ingest(segment(GUEST, "I speak French.", 101))
            .await
            .is_some());
        assert_eq!(fixture.sink.saved.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn revoked_profiles_never_receive_grants_or_ingest() {
        let directory = tempfile::tempdir().unwrap();
        {
            let connection =
                rusqlite::Connection::open(directory.path().join("studio.sqlite")).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE people(scope TEXT,user_id TEXT,allowed INTEGER,PRIMARY KEY(scope,user_id));
                     INSERT INTO people VALUES ('10:21','21',0);",
                )
                .unwrap();
        }
        let mut store = Store::new(directory.path()).unwrap();
        store
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": true, "callMemory": true}),
            )
            .unwrap();
        let fixture = build_fixture(
            directory,
            store,
            FakeHost::new(),
            FakeSink::default(),
            config(),
        );
        assert_eq!(
            fixture
                .memory
                .changed(ChangeInfo::auto_memory(GUILD, GUEST))
                .await["applied"],
            false
        );
        fixture
            .memory
            .on_consent(ConsentInfo::new(GUILD, GUEST));
        assert!(fixture
            .memory
            .ingest(segment(GUEST, "private", 101))
            .await
            .is_none());
        assert!(fixture.sink.granted.lock().await.is_empty());
        assert!(fixture.sink.saved.lock().await.is_empty());
    }

    #[tokio::test]
    async fn a_late_grant_is_unusable_after_opt_out_or_microphone_replacement() {
        for replace_mic in [false, true] {
            let f = fixture_with(config());
            f.sink.gate_guest(0);
            f.store
                .lock()
                .await
                .set_prefs(
                    &scope(GUEST),
                    &json!({"autoMemory": true, "callMemory": true}),
                )
                .unwrap();
            f.memory.on_consent(ConsentInfo::new(GUILD, GUEST));
            wait_for_grants(&f.sink, 1).await;
            let writing = tokio::spawn({
                let memory = f.memory.clone();
                let input = segment(GUEST, "My project is called Forest.", 101);
                async move { memory.ingest(input).await }
            });
            tokio::time::sleep(Duration::from_millis(10)).await;
            if replace_mic {
                f.host.replace_mic(GUEST, CallMic::new(GUEST, "Guest"));
            } else {
                f.store
                    .lock()
                    .await
                    .set_prefs(
                        &scope(GUEST),
                        &json!({"autoMemory": false, "callMemory": false}),
                    )
                    .unwrap();
            }
            f.sink.release_guest();
            assert!(writing.await.unwrap().is_none());
            assert!(f.sink.saved.lock().await.is_empty());
        }
    }

    #[tokio::test]
    async fn independent_microphones_wait_for_their_own_grants() {
        let f = fixture_with(config());
        let gate = f.sink.gate_guest(0);
        f.store
            .lock()
            .await
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": true, "callMemory": true}),
            )
            .unwrap();
        f.memory.on_consent(ConsentInfo::new(GUILD, GUEST));
        f.memory.on_consent(ConsentInfo::new(GUILD, OWNER));
        wait_for_grants(&f.sink, 2).await;
        let guest_write = tokio::spawn({
            let memory = f.memory.clone();
            let input = segment(GUEST, "My project is called Forest.", 101);
            async move { memory.ingest(input).await }
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        let owner = segment(OWNER, "My project is called Forest.", 101);
        assert!(f.memory.ingest(owner.clone()).await.is_some());
        assert_eq!(*f.sink.saved.lock().await, vec![saved(&owner)]);
        gate.add_permits(1);
        assert!(guest_write.await.unwrap().is_some());
        assert_eq!(f.sink.saved.lock().await.len(), 2);
        assert_eq!(
            f.memory
                .changed(ChangeInfo {
                    domain: "memory".to_string(),
                    ..ChangeInfo::auto_memory(GUILD, GUEST)
                })
                .await["applied"],
            false
        );
        assert_eq!(
            f.memory
                .changed(ChangeInfo {
                    scope: Some(scope(OWNER)),
                    ..ChangeInfo::auto_memory(GUILD, GUEST)
                })
                .await["applied"],
            false
        );
    }

    #[tokio::test]
    async fn a_resumed_microphone_drops_earlier_segments() {
        let f = fixture_with(config());
        f.store
            .lock()
            .await
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": true, "callMemory": true}),
            )
            .unwrap();
        assert!(
            f.memory
                .refresh(&ConsentInfo::new(GUILD, GUEST).resumed(), true)
                .await
        );
        assert!(f
            .memory
            .ingest(segment(GUEST, "early", 90))
            .await
            .is_none());
        assert!(f
            .memory
            .ingest(segment(GUEST, "later", 101))
            .await
            .is_some());
        assert_eq!(f.sink.saved.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn roster_filtered_inactive_or_other_server_microphones_get_no_grant() {
        for change in 0..5 {
            let f = fixture_with(config());
            f.store
                .lock()
                .await
                .set_prefs(
                    &scope(GUEST),
                    &json!({"autoMemory": true, "callMemory": true}),
                )
                .unwrap();
            match change {
                0 => {
                    f.host
                        .session
                        .lock()
                        .unwrap()
                        .as_mut()
                        .unwrap()
                        .mics
                        .retain(|mic| mic.user_id != GUEST);
                }
                1 => {
                    f.host.session.lock().unwrap().as_mut().unwrap().closed = true;
                }
                2 => {
                    f.host.listen.store(false, Ordering::SeqCst);
                }
                3 => {
                    f.host.asr.store(false, Ordering::SeqCst);
                }
                _ => {
                    f.host.session.lock().unwrap().as_mut().unwrap().guild_id =
                        "11".to_string();
                }
            }
            assert_eq!(
                f.memory
                    .changed(ChangeInfo::auto_memory(GUILD, GUEST))
                    .await["applied"],
                false
            );
            f.memory.on_consent(ConsentInfo::new(GUILD, GUEST));
            assert!(f
                .memory
                .ingest(segment(GUEST, "My project is called Forest.", 101))
                .await
                .is_none());
            assert!(f.sink.granted.lock().await.is_empty());
            assert!(f.sink.saved.lock().await.is_empty());
        }
    }

    #[tokio::test]
    async fn readiness_gate_blocks_batches_until_startup_finishes() {
        let ready = Arc::new(AtomicBool::new(false));
        let config = CallMemoryConfig {
            live_processing: true,
            batch_ms: 15,
            now: Arc::new(|| 100),
            ready: {
                let ready = ready.clone();
                Arc::new(move || ready.load(Ordering::SeqCst))
            },
        };
        let f = fixture_with(config);
        f.store
            .lock()
            .await
            .set_prefs(
                &scope(GUEST),
                &json!({"autoMemory": true, "callMemory": true}),
            )
            .unwrap();
        f.memory
            .changed(ChangeInfo::auto_memory(GUILD, GUEST))
            .await;
        assert!(f
            .memory
            .ingest(segment(GUEST, "first", 101))
            .await
            .is_some());
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(f.sink.runs.lock().await.is_empty());
        ready.store(true, Ordering::SeqCst);
        assert!(f
            .memory
            .ingest(segment(GUEST, "second", 200))
            .await
            .is_some());
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(f.sink.runs.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn ingest_payloads_carry_scope_session_speaker_time_and_text() {
        let f = fixture_with(config());
        f.memory
            .changed(ChangeInfo::auto_memory(GUILD, OWNER))
            .await;
        let input = CallSegment::new(
            scope(OWNER),
            "discord:10:100",
            OWNER,
            "My project is called Forest.",
            101,
        )
        .with_external_id("ext-1");
        assert!(f.memory.ingest(input.clone()).await.is_some());
        assert_eq!(*f.sink.saved.lock().await, vec![saved(&input)]);
    }

    #[tokio::test]
    async fn local_calls_only_grant_the_owner_and_keep_discord_batches_off() {
        let config = CallMemoryConfig {
            live_processing: true,
            batch_ms: 15,
            now: Arc::new(|| 100),
            ready: Arc::new(|| true),
        };
        let f = fixture_with(config);
        f.host.session.lock().unwrap().as_mut().unwrap().local = true;
        assert_eq!(
            f.memory
                .changed(ChangeInfo::auto_memory(GUILD, OWNER))
                .await["applied"],
            true
        );
        assert_eq!(
            f.memory
                .changed(ChangeInfo::auto_memory(GUILD, GUEST))
                .await["applied"],
            false
        );
        assert_eq!(
            *f.sink.granted.lock().await,
            vec![(scope(OWNER), OWNER.to_string(), "Caller".to_string())]
        );
        let mut input = CallSegment::new(
            scope(OWNER),
            "discord:10:100",
            OWNER,
            "My project is called Forest.",
            101,
        );
        assert!(f.memory.ingest(input.clone()).await.is_some());
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(f.sink.runs.lock().await.is_empty());
        input.session = "local:10:100".to_string();
        input.text = "A local note.".to_string();
        input.at_ms = 200;
        assert!(f.memory.ingest(input).await.is_some());
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(f.sink.runs.lock().await.len(), 1);
        assert!(f
            .memory
            .ingest(CallSegment::new(
                scope(GUEST),
                "local:10:100",
                GUEST,
                "Guest speech.",
                200,
            ))
            .await
            .is_none());
    }
}
