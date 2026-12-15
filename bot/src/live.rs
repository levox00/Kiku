//! Discord live-call lease, voice receive and Songbird playback.
//!
//! Ported from `src/live.js`. Songbird 0.6's `receive` feature supplies decoded
//! 20 ms voice ticks; this module downsamples them to the ASR rate and forwards
//! them to `AsrHub`. Cascade output is queued into the same voice call.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use serde_json::{json, Value};
use serenity::all::{ChannelId, CommandOptionType, Context, CreateCommand, CreateCommandOption, GuildId, UserId};
use songbird::events::{CoreEvent, Event, EventContext, EventHandler};
use songbird::tracks::Track;
use songbird::{Call, Songbird};
use tokio::sync::{mpsc, Mutex};

use crate::asr::{AsrHub, CandidateEvent, FinalSegment};

#[derive(Debug)]
pub struct LiveError(String);

impl LiveError {
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for LiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LiveError {}

type Result<T> = std::result::Result<T, LiveError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(LiveError(message.into()))
}

pub type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

/// One-mic/one-call lease. Only the owner or an operator may stop it.
pub struct LiveLease {
    current: Mutex<Option<Arc<SessionShared>>>,
}

impl Default for LiveLease {
    fn default() -> Self {
        Self { current: Mutex::new(None) }
    }
}

struct SessionShared {
    guild_id: GuildId,
    channel_id: ChannelId,
    owner: UserId,
    bot_id: UserId,
    group: AtomicBool,
    closed: AtomicBool,
    ssrc: Mutex<HashMap<u32, UserId>>,
    mics: Mutex<HashSet<UserId>>,
    asr: Arc<AsrHub>,
    can_listen: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    log: LogFn,
    started_ms: i64,
}

/// Shared playback handle so Cascade can enqueue audio without owning LiveCalls.
pub struct Playback {
    call: Mutex<Option<Arc<Mutex<Call>>>>,
}

impl Default for Playback {
    fn default() -> Self {
        Self { call: Mutex::new(None) }
    }
}

impl Playback {
    pub async fn set_call(&self, call: Option<Arc<Mutex<Call>>>) {
        *self.call.lock().await = call;
    }

    pub async fn play_pcm(&self, pcm: &[u8], rate: u32) -> Result<()> {
        let call = self.call.lock().await.clone();
        let Some(call) = call else {
            return fail("No active voice call.");
        };
        let input = raw_pcm_input(pcm, rate, 1);
        let track = Track::from(input);
        let mut guard = call.lock().await;
        guard.enqueue(track);
        Ok(())
    }

    pub async fn barge_in(&self) -> bool {
        let call = self.call.lock().await.clone();
        if let Some(call) = call {
            let mut guard = call.lock().await;
            guard.queue().stop();
            return true;
        }
        false
    }
}

fn raw_pcm_input(pcm: &[u8], rate: u32, channels: u16) -> songbird::input::Input {
    let mut bytes = Vec::with_capacity(16 + pcm.len() * 2);
    bytes.extend_from_slice(b"SbirdRaw");
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(channels as u32).to_le_bytes());
    for sample in pcm.chunks_exact(2) {
        let value = i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.0;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    songbird::input::Input::from(bytes)
}

fn now_ms() -> i64 {
    crate::brain::now_ms()
}

/// 48 kHz interleaved stereo (or mono) i16 -> 24 kHz mono i16 little-endian.
fn downsample_to_asr(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len());
    let mut index = 0;
    while index + 1 < samples.len() {
        let mono = ((samples[index] as i32 + samples[index + 1] as i32) / 2) as i16;
        out.extend_from_slice(&mono.to_le_bytes());
        index += 4; // skip the next stereo frame: 48 kHz -> 24 kHz
    }
    if samples.len() == 1 {
        out.extend_from_slice(&samples[0].to_le_bytes());
    }
    out
}

struct VoiceHandler {
    shared: Arc<SessionShared>,
}

#[async_trait]
impl EventHandler for VoiceHandler {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return None;
        }
        match ctx {
            EventContext::SpeakingStateUpdate(speaking) => {
                let Some(user) = speaking.user_id else {
                    return None;
                };
                let user = UserId::new(user.0);
                self.shared
                    .ssrc
                    .lock()
                    .await
                    .insert(speaking.ssrc, user);
            }
            EventContext::VoiceTick(tick) => {
                let allowed = self.shared.mics.lock().await.clone();
                let ssrc = self.shared.ssrc.lock().await.clone();
                for (source, data) in &tick.speaking {
                    let Some(user) = ssrc.get(source) else {
                        continue;
                    };
                    if *user != self.shared.owner && !allowed.contains(user) {
                        continue;
                    }
                    if *user != self.shared.owner && !(self.shared.can_listen)(&user.to_string()) {
                        continue;
                    }
                    let Some(samples) = &data.decoded_voice else {
                        continue;
                    };
                    let pcm = downsample_to_asr(samples);
                    if !pcm.is_empty() {
                        self.shared.asr.tap(&user.to_string(), &pcm, "");
                    }
                }
            }
            _ => {}
        }
        None
    }
}

pub struct LiveConfig {
    pub guild_id: GuildId,
    pub bot_id: UserId,
    pub asr: Arc<AsrHub>,
    pub playback: Arc<Playback>,
    pub can_listen: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    pub listen_all: Arc<dyn Fn() -> bool + Send + Sync>,
    pub operators: HashSet<String>,
    pub store: Arc<Mutex<crate::store::Store>>,
    pub audience: Arc<std::sync::Mutex<Vec<crate::cascade::AudienceMember>>>,
    pub log: LogFn,
}

pub struct LiveChannels {
    pub finals: mpsc::UnboundedReceiver<FinalSegment>,
    pub candidates: mpsc::UnboundedReceiver<CandidateEvent>,
    pub speech_starts: mpsc::UnboundedReceiver<String>,
}

pub struct LiveCalls {
    config: LiveConfig,
    lease: LiveLease,
    call: Mutex<Option<Arc<Mutex<Call>>>>,
    session: Mutex<Option<Arc<SessionShared>>>,
}

impl LiveCalls {
    pub fn new(config: LiveConfig, channels: LiveChannels, cascade: Arc<crate::cascade::Cascade>) -> Arc<Self> {
        let live = Arc::new(Self {
            config,
            lease: LiveLease::default(),
            call: Mutex::new(None),
            session: Mutex::new(None),
        });
        let mut finals = channels.finals;
        let mut candidates = channels.candidates;
        let mut speech_starts = channels.speech_starts;
        let worker = live.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    Some(segment) = finals.recv() => {
                        let mut mapped = crate::cascade::Segment::new(segment.user_id.clone(), segment.text.clone());
                        mapped.name = segment.name.clone();
                        mapped.stream_id = Some(segment.stream_id.clone());
                        mapped.seq = Some(segment.seq as i64);
                        mapped.external_id = Some(segment.external_id.clone());
                        mapped.at = Some(segment.at as f64);
                        mapped.at_ms = Some(segment.at as f64);
                        mapped.asr_item_id = segment.asr_item_id.clone();
                        mapped.asr_draft_key = segment.asr_draft_key.clone();
                        mapped.asr_audio_duration_ms = segment.asr_audio_duration_ms;
                        mapped.started_at = segment.started_at.map(|value| value as f64);
                        mapped.ended_at = segment.ended_at.map(|value| value as f64);
                        mapped.time_quality = Some(segment.time_quality.clone());
                        mapped.audio_end_to_transcript_ms = segment.audio_end_to_transcript_ms.map(|value| value as f64);
                        mapped.native_stream = segment.native_stream;
                        mapped.audio_pcm = segment.audio_pcm.clone();
                        if let Some(following) = segment.following_speech {
                            mapped.following_speech = Some(crate::cascade::FollowingSpeech { id: following.id, gap_ms: following.gap_ms as f64 });
                        }
                        cascade.on_transcript(mapped);
                    }
                    Some(candidate) = candidates.recv() => {
                        cascade.on_candidate(crate::cascade::Candidate { user_id: candidate.user_id, name: candidate.name, text: candidate.text, stream_id: candidate.stream_id, key: candidate.key.unwrap_or_default() });
                    }
                    Some(user) = speech_starts.recv() => {
                        cascade.on_speech_start(&user);
                    }
                    else => break,
                }
            }
            let _ = worker;
        });
        live
    }

    pub async fn busy(&self) -> bool {
        self.session.lock().await.is_some()
    }

    pub fn is_live_command(name: &str) -> bool {
        matches!(name, "join" | "leave" | "callstatus")
    }

    pub fn commands() -> Vec<CreateCommand> {
        vec![
            CreateCommand::new("join").description("Talk to Kiku in your voice channel"),
            CreateCommand::new("leave").description("Stop the live conversation"),
            CreateCommand::new("callstatus")
                .description("Show the live conversation status")
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::Boolean,
                        "memory",
                        "Save my future call transcripts for Brain on this server",
                    )
                    .required(false),
                ),
        ]
    }

    pub async fn join(&self, ctx: &Context, guild_id: GuildId, user_id: UserId, channel_id: ChannelId) -> Result<Value> {
        let songbird: Arc<Songbird> = songbird::get(ctx)
            .await
            .ok_or_else(|| LiveError("The voice manager is not ready.".to_string()))?;
        self.join_with_voice(&songbird, guild_id, user_id, channel_id).await
    }

    pub async fn join_with_voice(
        &self,
        songbird: &Arc<Songbird>,
        guild_id: GuildId,
        user_id: UserId,
        channel_id: ChannelId,
    ) -> Result<Value> {
        if self.busy().await {
            return fail("Kiku is already in a call.");
        }
        let call = songbird
            .join(guild_id, channel_id)
            .await
            .map_err(|error| LiveError(format!("Could not join voice: {error}")))?;
        let shared = Arc::new(SessionShared {
            guild_id,
            channel_id,
            owner: user_id,
            bot_id: self.config.bot_id,
            group: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            ssrc: Mutex::new(HashMap::new()),
            mics: Mutex::new(HashSet::from([user_id])),
            asr: self.config.asr.clone(),
            can_listen: self.config.can_listen.clone(),
            log: self.config.log.clone(),
            started_ms: now_ms(),
        });
        let speaking_handler = VoiceHandler { shared: shared.clone() };
        let tick_handler = VoiceHandler { shared: shared.clone() };
        {
            let mut guard = call.lock().await;
            let _ = guard.deafen(false).await;
            guard.add_global_event(Event::Core(CoreEvent::SpeakingStateUpdate), speaking_handler);
            guard.add_global_event(Event::Core(CoreEvent::VoiceTick), tick_handler);
        }
        self.config.playback.set_call(Some(call.clone())).await;
        *self.call.lock().await = Some(call);
        *self.session.lock().await = Some(shared.clone());
        if let Ok(mut audience) = self.config.audience.lock() {
            audience.push(crate::cascade::AudienceMember::new(user_id.to_string(), ""));
        }
        Ok(json!({"inCall": true, "channelId": channel_id.to_string(), "owner": user_id.to_string()}))
    }

    pub async fn leave(&self) -> Result<Value> {
        let Some(shared) = self.session.lock().await.take() else {
            return fail("Kiku is not in a call.");
        };
        shared.closed.store(true, Ordering::SeqCst);
        for user in shared.mics.lock().await.iter() {
            shared.asr.detach(&user.to_string());
        }
        if let Some(call) = self.call.lock().await.take() {
            let mut guard = call.lock().await;
            guard.queue().stop();
        }
        self.config.playback.set_call(None).await;
        if let Ok(mut audience) = self.config.audience.lock() {
            audience.clear();
        }
        Ok(json!({"inCall": false}))
    }

    /// Toggle automatic Brain memory for one caller on this server.
    pub async fn set_memory(&self, user: UserId, enabled: bool) -> Result<String> {
        let scope = format!("{}:{}", self.config.guild_id, user);
        let mut store = self.config.store.lock().await;
        if enabled && store.profile_revoked(&scope, &user.to_string()).unwrap_or(false) {
            return fail("Your Brain profile is revoked. Memory stays off.");
        }
        store
            .set_prefs(&scope, &json!({"autoMemory": enabled, "callMemory": enabled}))
            .map_err(|error| LiveError(error.message()))?;
        Ok(if enabled {
            "Memory is on for you on this server.".to_string()
        } else {
            "Memory is off for you on this server.".to_string()
        })
    }

    pub async fn memory_status(&self, user: UserId) -> String {
        let scope = format!("{}:{}", self.config.guild_id, user);
        let store = self.config.store.lock().await;
        match store.prefs(&scope) {
            Ok(prefs) => {
                if crate::store::call_memory_on(&prefs) {
                    "On for you on this server.".to_string()
                } else {
                    "Off for you on this server.".to_string()
                }
            }
            Err(_) => "Unknown.".to_string(),
        }
    }

    pub async fn status(&self) -> Value {
        let session = self.session.lock().await.clone();
        let Some(session) = session else {
            return json!({"inCall": false, "state": "idle", "participants": [], "pipeline": "cascade"});
        };
        let participants: Vec<Value> = session
            .mics
            .lock()
            .await
            .iter()
            .map(|user| json!({"id": user.to_string()}))
            .collect();
        json!({
            "inCall": !session.closed.load(Ordering::SeqCst),
            "ready": !session.closed.load(Ordering::SeqCst),
            "guildId": session.guild_id.to_string(),
            "channelId": session.channel_id.to_string(),
            "owner": session.owner.to_string(),
            "group": session.group.load(Ordering::SeqCst),
            "startedAt": session.started_ms,
            "participants": participants,
            "pipeline": "cascade",
            "state": "Listening"
        })
    }

    /// VoiceStateUpdate hook for the Serenity event handler.
    pub async fn on_voice_state(&self, guild_id: GuildId, user_id: UserId, old_channel: Option<ChannelId>, new_channel: Option<ChannelId>, server_mute: bool) {
        let Some(session) = self.session.lock().await.clone() else {
            return;
        };
        if session.guild_id != guild_id || session.closed.load(Ordering::SeqCst) {
            return;
        }
        if user_id == session.owner && (new_channel != Some(session.channel_id) || server_mute) {
            let _ = self.leave().await;
            (self.config.log)("[Live] Caller left or was server-muted.");
            return;
        }
        if user_id == session.bot_id {
            if old_channel == Some(session.channel_id) && new_channel.is_some() && new_channel != Some(session.channel_id) {
                let _ = self.leave().await;
                (self.config.log)("[Live] Bot was moved.");
            }
            return;
        }
        if old_channel != new_channel || server_mute {
            let mut mics = session.mics.lock().await;
            if new_channel == Some(session.channel_id)
                && !server_mute
                && (user_id == session.owner || (session.can_listen)(&user_id.to_string()))
            {
                mics.insert(user_id);
            } else {
                mics.remove(&user_id);
            }
        }
    }

    pub async fn playback(&self) -> Arc<Playback> {
        self.config.playback.clone()
    }

    pub async fn owner(&self) -> Option<UserId> {
        self.session.lock().await.as_ref().map(|session| session.owner)
    }

    pub fn listen_all(&self) -> bool {
        (self.config.listen_all)()
    }

    pub fn is_operator(&self, user: &UserId) -> bool {
        self.config.operators.contains(&user.to_string())
    }
}

// Keep the Weak import meaningful for future session-scoped handlers.
#[allow(dead_code)]
fn _weak_guard(live: &Arc<LiveCalls>) -> Weak<LiveCalls> {
    Arc::downgrade(live)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsampling_halves_the_rate_and_mixes_stereo() {
        let samples: Vec<i16> = vec![100, 300, 100, 300, 100, 300, 100, 300];
        let pcm = downsample_to_asr(&samples);
        assert_eq!(pcm.len(), 4);
        let mono = i16::from_le_bytes([pcm[0], pcm[1]]);
        assert_eq!(mono, 200);
    }

    #[test]
    fn raw_input_builds_a_track() {
        let pcm = vec![0u8, 0, 0, 0];
        let _track = Track::from(raw_pcm_input(&pcm, 24_000, 1));
    }
}