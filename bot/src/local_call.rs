//! Local microphone calls (desktop).
//!
//! Ported from `src/local-call.js`. The JavaScript host spawned
//! `kiku-studio.exe --local-audio` and exchanged framed PCM over pipes; this
//! runtime captures and plays in-process through cpal behind the [`LocalAudio`]
//! seam. Tests and alternative hosts supply their own backend and never touch a
//! real device.
//!
//! Privacy is fixed here, not by the caller: the transport identity is always
//! [`LOCAL_SERVER`], only the saved desktop identity may select the Brain scope,
//! one microphone is captured, no audio is written to disk, and no Discord
//! session, gateway connection or voice channel is involved.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, mpsc};
use std::time::Duration;

use async_trait::async_trait;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, SizedSample};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::asr::{AsrHub, CaptureTimestamp, Preparation, now_epoch_ms, now_monotonic_ms};
use crate::cascade::{Cascade, SessionOptions};
use crate::store::Store;

/// Reserved local "server" identity. It can never be a real Discord snowflake.
pub const LOCAL_SERVER: &str = "00000000000000000";
/// Reserved local speaker identity.
pub const LOCAL_SPEAKER: &str = "00000000000000001";
/// The single rate used by ASR, Cascade output and the local jitter queue.
pub const LOCAL_RATE: u32 = 24_000;
/// Byte length of one 20 ms local PCM frame (24 kHz mono s16le).
pub const FRAME_BYTES: usize = 960;
/// Sample length of one local PCM frame.
pub const FRAME_SAMPLES: usize = FRAME_BYTES / 2;
/// Level below which a frame counts as silence, matching `live-audio.js`.
pub const AUDIBLE_RMS: f32 = 0.0015;
/// Maximum accepted device identifier length (`local-call.js`).
pub const DEVICE_ID_MAX_CHARS: usize = 512;
/// Output jitter buffer: 40 frames (800 ms), prebuffered with two frames.
pub const OUTPUT_MAX_FRAMES: usize = 40;
/// Frames to buffer before output starts, matching the local session.
pub const OUTPUT_PREBUFFER: usize = 2;
/// Captured blocks buffered between the audio callback and the mic worker.
pub const INPUT_QUEUE_BLOCKS: usize = 64;

/// Spoken by the desktop host when capture or playback dies.
pub const AUDIO_FAILED: &str =
    "Local audio stopped. Check microphone access, the selected input and Windows playback device.";
/// Reported when the ASR worker for the local speaker dies mid-call.
pub const ASR_FAILED: &str = "Speech recognition stopped. Check the selected model in Models.";
/// Studio process disappeared during a call.
pub const STUDIO_CLOSED: &str = "Studio closed.";
/// Setup was cancelled before or while the microphone opened.
pub const CANCELLED: &str = "Local call cancelled.";
/// Setup failed after the transport had started.
pub const ENDED_DURING_SETUP: &str = "Local call ended during setup.";

pub const SILENCE_FRAME: [u8; FRAME_BYTES] = [0u8; FRAME_BYTES];

/// Error carrying the exact user-facing message the desktop host reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCallError(String);

impl LocalCallError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for LocalCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LocalCallError {}

impl From<String> for LocalCallError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for LocalCallError {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

pub type LocalCallResult<T> = std::result::Result<T, LocalCallError>;

fn fail<T>(message: impl Into<String>) -> LocalCallResult<T> {
    Err(LocalCallError::new(message))
}

fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> i64 {
    crate::brain::now_ms()
}

// ------------------------------- identity ----------------------------------

/// Saved desktop identity input. Discord ids arrive as strings; a caller that
/// passes anything that is not a snowflake stays on the private local scope.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalIdentityInput {
    pub target_user_id: Option<String>,
    pub guild_id: Option<String>,
}

impl LocalIdentityInput {
    pub fn new(target_user_id: Option<impl Into<String>>, guild_id: Option<impl Into<String>>) -> Self {
        Self {
            target_user_id: target_user_id.map(Into::into),
            guild_id: guild_id.map(Into::into),
        }
    }
}

/// Owner and Brain scope selected for the call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalIdentity {
    pub owner: String,
    pub brain_guild_id: String,
}

/// `^[1-9]\d{16,19}$`, the only ids the desktop host accepts.
pub fn is_snowflake(value: &str) -> bool {
    let bytes = value.as_bytes();
    (17..=20).contains(&bytes.len())
        && matches!(bytes[0], b'1'..=b'9')
        && bytes[1..].iter().all(u8::is_ascii_digit)
}

/// Only the saved desktop identity may choose a Brain scope. Everything else,
/// including the reserved local ids and numeric-but-unsaved values, resolves to
/// the fully private [`LOCAL_SERVER`]/[`LOCAL_SPEAKER`] pair.
pub fn local_identity(input: &LocalIdentityInput) -> LocalIdentity {
    let owner = input
        .target_user_id
        .as_deref()
        .filter(|value| is_snowflake(value))
        .unwrap_or(LOCAL_SPEAKER)
        .to_string();
    let brain_guild_id = if owner != LOCAL_SPEAKER {
        input
            .guild_id
            .as_deref()
            .filter(|value| is_snowflake(value))
            .unwrap_or(LOCAL_SERVER)
            .to_string()
    } else {
        LOCAL_SERVER.to_string()
    };
    LocalIdentity { owner, brain_guild_id }
}

// ---------------------------- device selection -----------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Input,
    Output,
}

fn device_message(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Input => "Choose an available microphone.",
        DeviceKind::Output => "Choose an available playback device.",
    }
}

/// Device ids use the desktop host's WASAPI form: `default` or
/// `wasapi:<endpoint>`. Other cpal hosts use different prefixes; see the
/// module-level platform note.
pub fn is_valid_device(value: &str) -> bool {
    if value.is_empty() || value.chars().count() > DEVICE_ID_MAX_CHARS {
        return false;
    }
    if value == "default" {
        return true;
    }
    let Some((prefix, rest)) = value.split_at_checked(7) else {
        return false;
    };
    prefix.eq_ignore_ascii_case("wasapi:")
        && !rest.is_empty()
        && rest.chars().all(|ch| !ch.is_control())
}

pub fn validate_device(value: &str, kind: DeviceKind) -> LocalCallResult<()> {
    if is_valid_device(value) {
        Ok(())
    } else {
        fail(device_message(kind))
    }
}

/// Whether the given Studio process id is still alive. The desktop host used
/// `process.kill(pid, 0)`; the Rust runtime calls the platform liveness probe
/// directly so it does not depend on an external process or crate.
#[cfg(windows)]
pub fn process_exists(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut core::ffi::c_void;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    unsafe {
        CloseHandle(handle);
    }
    true
}

#[cfg(unix)]
pub fn process_exists(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    unsafe { kill(pid as i32, 0) == 0 }
}

#[cfg(not(any(windows, unix)))]
pub fn process_exists(pid: u32) -> bool {
    pid != 0
}

// ------------------------------ cancellation -------------------------------

/// Cooperative cancellation for model setup and the audio worker. It is a flag,
/// not a future: embedders that await model work poll [`Self::is_cancelled`].
#[derive(Clone, Default)]
pub struct CancelHandle {
    cancelled: Arc<AtomicBool>,
}

impl CancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

// ------------------------------- PCM math ----------------------------------

/// JS `downsample`: interleaved stereo i16 at 48 kHz -> mono i16 at 24 kHz.
/// Four input samples (two stereo frames) average into one output sample.
pub fn downsample(pcm: &[i16]) -> LocalCallResult<Vec<i16>> {
    if pcm.len() % 4 != 0 {
        return fail("Invalid stereo PCM.");
    }
    let mut out = Vec::with_capacity(pcm.len() / 4);
    for frame in pcm.chunks_exact(4) {
        let sum = frame.iter().map(|sample| i64::from(*sample)).sum::<i64>();
        // JavaScript rounds halves toward +infinity, so -0.5 becomes 0.
        let average = (sum as f64 / 4.0 + 0.5).floor();
        out.push(average.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16);
    }
    Ok(out)
}

/// Convert any interleaved i16 device capture to 24 kHz mono s16le.
///
/// Each output frame averages the source frames that fall into its 1/24000 s
/// window. The 48 kHz stereo case therefore matches [`downsample`] exactly;
/// other rates are box-filtered instead of point-sampled so aliasing stays low.
pub fn resample_to_asr(samples: &[i16], sample_rate: u32, channels: u16) -> Vec<u8> {
    let channels = usize::from(channels.max(1));
    let sample_rate = sample_rate.max(1);
    let frames = samples.len() / channels;
    if frames == 0 {
        return Vec::new();
    }
    let out_frames = ((frames as u64 * u64::from(LOCAL_RATE)) / u64::from(sample_rate)) as usize;
    let mut out = Vec::with_capacity(out_frames * 2);
    let ratio = f64::from(sample_rate) / f64::from(LOCAL_RATE);
    for index in 0..out_frames {
        let start = index as f64 * ratio;
        let end = (index + 1) as f64 * ratio;
        let first = start.floor() as usize;
        let last = ((end.ceil() as usize).max(first + 1)).min(frames);
        let mut sum = 0.0f64;
        let mut count = 0u32;
        for frame in first..last {
            let mut mono = 0.0f64;
            for channel in 0..channels {
                mono += f64::from(samples[frame * channels + channel]);
            }
            sum += mono / channels as f64;
            count += 1;
        }
        let value = if count == 0 { 0.0 } else { sum / f64::from(count) };
        let value = value.round().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// RMS of a 24 kHz mono s16le frame in 0..=1.
pub fn pcm_rms(pcm: &[u8]) -> f32 {
    let samples: Vec<f64> = pcm
        .chunks_exact(2)
        .map(|sample| f64::from(i16::from_le_bytes([sample[0], sample[1]])) / 32768.0)
        .collect();
    if samples.is_empty() {
        return 0.0;
    }
    let sum = samples.iter().map(|value| value * value).sum::<f64>();
    (sum / samples.len() as f64).sqrt() as f32
}

/// Peak absolute sample of a 24 kHz mono s16le frame in 0..=1.
pub fn pcm_peak(pcm: &[u8]) -> f32 {
    pcm.chunks_exact(2)
        .map(|sample| {
            let value = i16::from_le_bytes([sample[0], sample[1]]);
            f32::from(value.unsigned_abs()) / 32768.0
        })
        .fold(0.0, f32::max)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    /// Waiting for the prebuffer target.
    Prefill,
    /// The buffer could not supply a whole frame.
    Underrun,
    /// A real 20 ms frame, possibly silent.
    Audio,
}

/// One pull from the jitter queue. `pcm` is always [`FRAME_BYTES`] long.
#[derive(Clone, Debug)]
pub struct PlaybackFrame {
    pub pcm: Vec<u8>,
    pub kind: FrameKind,
    pub rms: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackStats {
    pub buffer_ms: u64,
    pub target_ms: u64,
    pub max_ms: u64,
    pub underruns: u64,
    pub dropped: u64,
    pub pulls: u64,
    pub played: u64,
    pub silent_frames: u64,
    pub loud_frames: u64,
    pub rms: f32,
}

/// Bounded jitter buffer for 24 kHz mono s16le playback. Adapted from
/// `PcmQueue` in `live-audio.js`; only the parts the local speaker uses are
/// ported (no marker callbacks, no listener pause, no adaptive sizing).
#[derive(Clone, Debug)]
pub struct PcmQueue {
    max: usize,
    base: usize,
    prebuffer: usize,
    buffer: Vec<u8>,
    started: bool,
    finished: bool,
    dropped: u64,
    underruns: u64,
    pulls: u64,
    played: u64,
    silent: u64,
    loud: u64,
    last_rms: f32,
}

impl PcmQueue {
    pub fn new(max_frames: usize, prebuffer: usize) -> LocalCallResult<Self> {
        if max_frames == 0 || prebuffer == 0 || max_frames < prebuffer {
            return fail("Invalid queue size.");
        }
        Ok(Self {
            max: max_frames * FRAME_BYTES,
            base: prebuffer * FRAME_BYTES,
            prebuffer: prebuffer * FRAME_BYTES,
            buffer: Vec::new(),
            started: false,
            finished: false,
            dropped: 0,
            underruns: 0,
            pulls: 0,
            played: 0,
            silent: 0,
            loud: 0,
            last_rms: 0.0,
        })
    }

    /// The local call output queue: 40 frames, two frames of prebuffer.
    pub fn local_output() -> Self {
        Self::new(OUTPUT_MAX_FRAMES, OUTPUT_PREBUFFER).expect("valid local jitter queue size")
    }

    /// Append PCM. Old whole frames beyond the bound are dropped and counted.
    /// Returns the number of frames dropped by this push.
    pub fn push(&mut self, bytes: &[u8]) -> u64 {
        if bytes.is_empty() {
            return 0;
        }
        self.finished = false;
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() <= self.max {
            return 0;
        }
        let over = self.buffer.len() - self.max;
        let drop = over.div_ceil(FRAME_BYTES) * FRAME_BYTES;
        let drop = drop.min(self.buffer.len());
        self.buffer.drain(..drop);
        let frames = (drop / FRAME_BYTES) as u64;
        self.dropped += frames;
        frames
    }

    /// Pad a partial tail to a whole frame so the last reply is playable.
    pub fn finish(&mut self) {
        if self.buffer.is_empty() {
            self.started = false;
            self.finished = false;
            return;
        }
        let tail = self.buffer.len() % FRAME_BYTES;
        if tail != 0 {
            self.buffer.resize(self.buffer.len() + (FRAME_BYTES - tail), 0);
        }
        self.finished = true;
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.started = false;
        self.finished = false;
        self.prebuffer = self.base;
    }

    pub fn available(&self) -> usize {
        self.max.saturating_sub(self.buffer.len())
    }

    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    pub fn buffered_ms(&self) -> u64 {
        (self.buffer.len() / (LOCAL_RATE as usize * 2 / 1000)) as u64
    }

    /// Pull exactly one frame. Never blocks and never returns a partial frame.
    pub fn take_frame(&mut self) -> PlaybackFrame {
        self.pulls += 1;
        if !self.started {
            let target = if self.finished { FRAME_BYTES } else { self.prebuffer };
            if self.buffer.len() < target {
                return PlaybackFrame {
                    pcm: SILENCE_FRAME.to_vec(),
                    kind: FrameKind::Prefill,
                    rms: 0.0,
                };
            }
            self.started = true;
        }
        if self.buffer.len() < FRAME_BYTES {
            self.underruns += 1;
            self.started = false;
            return PlaybackFrame {
                pcm: SILENCE_FRAME.to_vec(),
                kind: FrameKind::Underrun,
                rms: 0.0,
            };
        }
        let pcm: Vec<u8> = self.buffer.drain(..FRAME_BYTES).collect();
        let rms = pcm_rms(&pcm);
        self.played += 1;
        self.last_rms = rms;
        if rms < AUDIBLE_RMS {
            self.silent += 1;
        } else {
            self.loud += 1;
        }
        if self.finished && self.buffer.is_empty() {
            self.finished = false;
            self.started = false;
        }
        PlaybackFrame { pcm, kind: FrameKind::Audio, rms }
    }

    pub fn stats(&self) -> PlaybackStats {
        let bytes_per_ms = (LOCAL_RATE * 2 / 1000) as usize;
        PlaybackStats {
            buffer_ms: (self.buffer.len() / bytes_per_ms) as u64,
            target_ms: (self.prebuffer / bytes_per_ms) as u64,
            max_ms: (self.max / bytes_per_ms) as u64,
            underruns: self.underruns,
            dropped: self.dropped,
            pulls: self.pulls,
            played: self.played,
            silent_frames: self.silent,
            loud_frames: self.loud,
            rms: (self.last_rms * 10000.0).round() / 10000.0,
        }
    }
}

/// Conversation-time accounting per speaker, copied from `trackParticipation`.
/// Short pauses count, setup time and long absences do not. Only two numbers
/// are kept; no samples or transcript leave this struct.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Participation {
    pub active_ms: f64,
    pub last_voice_ms: Option<f64>,
}

impl Participation {
    /// Returns true when the frame was audible and counted.
    pub fn track(&mut self, pcm: &[u8], monotonic_ms: f64) -> bool {
        if pcm.is_empty() || pcm_rms(pcm) < AUDIBLE_RMS {
            return false;
        }
        let counted = match self.last_voice_ms {
            Some(last) => {
                let gap = monotonic_ms - last;
                if (0.0..=60_000.0).contains(&gap) {
                    gap
                } else {
                    pcm.len() as f64 / 48.0
                }
            }
            None => pcm.len() as f64 / 48.0,
        };
        self.active_ms += counted;
        self.last_voice_ms = Some(monotonic_ms);
        true
    }
}

// ------------------------------ audio seam ---------------------------------

/// One captured block, still in the device's own rate and channel layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedBlock {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
    pub channels: u16,
}

/// Receives device audio. Implementations must return immediately; the session
/// adapter only performs a bounded, non-blocking channel send.
pub trait AudioSink: Send + Sync {
    fn push(&self, block: CapturedBlock);
    fn failed(&self, _message: &str) {}
}

/// Supplies 24 kHz mono s16le frames to the playback device.
pub trait AudioSource: Send + Sync {
    /// Returns exactly [`FRAME_BYTES`] bytes. Must never block.
    fn pull(&self) -> Vec<u8>;
    fn failed(&self, _message: &str) {}
}

/// Live device streams. Dropping or closing stops capture and playback.
pub trait AudioStream: Send + Sync {
    fn close(&self);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioRequest {
    /// `default` or `wasapi:<endpoint>`.
    pub input: String,
    /// `default` or `wasapi:<endpoint>`.
    pub output: String,
}

/// Pure audio backend seam. `CpalAudio` is the production implementation; tests
/// provide a fake without opening a device.
pub trait LocalAudio: Send + Sync {
    fn open(
        &self,
        request: AudioRequest,
        sink: Arc<dyn AudioSink>,
        source: Arc<dyn AudioSource>,
    ) -> LocalCallResult<Box<dyn AudioStream>>;
}

// ---------------------------- recognition seams ----------------------------

/// The subset of `AsrHub` a local call needs. Implemented for the real hub and
/// easy to fake in tests.
pub trait LocalAsr: Send + Sync {
    fn resume(&self) -> bool;
    fn enabled(&self) -> bool;
    fn prewarm(&self, user_id: &str) -> Option<Preparation>;
    fn tap(&self, user_id: &str, pcm: &[u8], name: &str, capture: Option<CaptureTimestamp>);
    fn speaker_dead(&self, user_id: &str) -> bool;
    fn detach(&self, user_id: &str);
}

impl LocalAsr for AsrHub {
    fn resume(&self) -> bool {
        AsrHub::resume(self)
    }

    fn enabled(&self) -> bool {
        AsrHub::is_enabled(self)
    }

    fn prewarm(&self, user_id: &str) -> Option<Preparation> {
        self.prewarm_cohere(user_id)
    }

    fn tap(&self, user_id: &str, pcm: &[u8], name: &str, capture: Option<CaptureTimestamp>) {
        AsrHub::tap_with_capture(self, user_id, pcm, name, capture);
    }

    fn speaker_dead(&self, user_id: &str) -> bool {
        self.speaker_snapshot(user_id).is_some_and(|speaker| speaker.dead)
    }

    fn detach(&self, user_id: &str) {
        AsrHub::detach(self, user_id);
    }
}

/// Cascade session lifecycle used by a local call.
pub trait LocalCascade: Send + Sync {
    fn begin_session(&self, options: SessionOptions);
    fn end_session(&self);
}

impl LocalCascade for Cascade {
    fn begin_session(&self, options: SessionOptions) {
        Cascade::begin_session(self, options);
    }

    fn end_session(&self) {
        Cascade::end_session(self);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrainNotice {
    pub voice_busy: bool,
    pub call_ended: bool,
    pub remember_requested: bool,
}

/// Host hook that loads voice models before the microphone opens.
#[async_trait]
pub trait LocalModelGate: Send + Sync {
    async fn ensure_models(
        &self,
        caller_name: &str,
        cancel: &CancelHandle,
    ) -> LocalCallResult<()>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NoopModelGate;

#[async_trait]
impl LocalModelGate for NoopModelGate {
    async fn ensure_models(
        &self,
        _caller_name: &str,
        _cancel: &CancelHandle,
    ) -> LocalCallResult<()> {
        Ok(())
    }
}

// ------------------------------- status ------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalParticipant {
    pub id: String,
    pub name: String,
}

/// Local-call status in the same shape as the JavaScript local branch.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalStatus {
    pub in_call: bool,
    pub ready: bool,
    pub local: bool,
    pub level: f32,
    pub output_level: f32,
    pub mute: bool,
    pub audio_status: String,
    pub voice_channel: String,
    pub channel_id: Option<String>,
    pub guild_id: Option<String>,
    pub participants: Vec<LocalParticipant>,
    pub state: String,
    pub started_at: Option<i64>,
    pub conversation: String,
    pub can_join: bool,
    pub pipeline: String,
}

impl LocalStatus {
    pub fn idle() -> Self {
        Self {
            in_call: false,
            ready: false,
            local: true,
            level: 0.0,
            output_level: 0.0,
            mute: false,
            audio_status: "Ready for a local call".to_string(),
            voice_channel: "Not connected".to_string(),
            channel_id: None,
            guild_id: None,
            participants: Vec::new(),
            state: "idle".to_string(),
            started_at: None,
            conversation: "Ready for a local call".to_string(),
            can_join: true,
            pipeline: "cascade".to_string(),
        }
    }
}

// ------------------------------ start request ------------------------------

#[derive(Clone, Debug)]
pub struct StartRequest {
    /// `default` or `wasapi:<endpoint>`.
    pub device: String,
    /// `default` or `wasapi:<endpoint>`.
    pub output: String,
    /// Owner-supplied Studio process id; a local call stops when it disappears.
    pub studio_pid: u32,
    pub target_user_id: Option<String>,
    pub guild_id: Option<String>,
}

impl Default for StartRequest {
    fn default() -> Self {
        Self {
            device: "default".to_string(),
            output: "default".to_string(),
            studio_pid: 0,
            target_user_id: None,
            guild_id: None,
        }
    }
}

// ------------------------------ configuration ------------------------------

pub type LocalLogFn = Arc<dyn Fn(&str) + Send + Sync>;
pub type ProcessExistsFn = Arc<dyn Fn(u32) -> bool + Send + Sync>;

pub struct LocalCallConfig {
    pub asr: Arc<dyn LocalAsr>,
    pub cascade: Arc<dyn LocalCascade>,
    pub store: Arc<Mutex<Store>>,
    pub audio: Arc<dyn LocalAudio>,
    pub models: Arc<dyn LocalModelGate>,
    pub process_exists: ProcessExistsFn,
    pub report: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub notify_brain: Option<Arc<dyn Fn(BrainNotice) + Send + Sync>>,
    pub on_consent: Option<Arc<dyn Fn(&str, &str, &str) + Send + Sync>>,
    pub log: Option<LocalLogFn>,
}

impl LocalCallConfig {
    pub fn new(
        asr: Arc<dyn LocalAsr>,
        cascade: Arc<dyn LocalCascade>,
        store: Arc<Mutex<Store>>,
        audio: Arc<dyn LocalAudio>,
    ) -> Self {
        Self {
            asr,
            cascade,
            store,
            audio,
            models: Arc::new(NoopModelGate),
            process_exists: Arc::new(process_exists),
            report: None,
            notify_brain: None,
            on_consent: None,
            log: None,
        }
    }

    pub fn with_models(mut self, models: Arc<dyn LocalModelGate>) -> Self {
        self.models = models;
        self
    }

    pub fn with_process_exists(mut self, exists: ProcessExistsFn) -> Self {
        self.process_exists = exists;
        self
    }

    pub fn with_report(mut self, report: Arc<dyn Fn(&str) + Send + Sync>) -> Self {
        self.report = Some(report);
        self
    }

    pub fn with_notify_brain(mut self, notify: Arc<dyn Fn(BrainNotice) + Send + Sync>) -> Self {
        self.notify_brain = Some(notify);
        self
    }

    pub fn with_on_consent(mut self, consent: Arc<dyn Fn(&str, &str, &str) + Send + Sync>) -> Self {
        self.on_consent = Some(consent);
        self
    }

    pub fn with_log(mut self, log: LocalLogFn) -> Self {
        self.log = Some(log);
        self
    }
}

// ------------------------------- session -----------------------------------

struct SessionState {
    state: String,
    level: f32,
    output_level: f32,
    last_activity: i64,
    last_audible: i64,
    last_output: i64,
    last_transcript: i64,
    participation: Participation,
}

impl SessionState {
    fn new(started_at: i64) -> Self {
        Self {
            state: "Preparing voice models".to_string(),
            level: 0.0,
            output_level: 0.0,
            last_activity: started_at,
            last_audible: started_at,
            last_output: 0,
            last_transcript: 0,
            participation: Participation::default(),
        }
    }
}

/// One live local call. All audio-side state is behind short-lived std locks so
/// the device callbacks never wait on the async runtime.
pub struct LocalSession {
    owner: String,
    brain_guild_id: String,
    scope: String,
    studio_pid: u32,
    started_at: i64,
    name: StdMutex<String>,
    state: StdMutex<SessionState>,
    output: StdMutex<PcmQueue>,
    audio: StdMutex<Option<Box<dyn AudioStream>>>,
    preparation: StdMutex<Option<Preparation>>,
    failure: StdMutex<Option<String>>,
    closed: AtomicBool,
    setup_pending: AtomicBool,
    muted: AtomicBool,
    stop_started: AtomicBool,
    brain_voice_started: AtomicBool,
    input_drops: AtomicUsize,
    cancel: CancelHandle,
}

impl LocalSession {
    fn new(identity: &LocalIdentity, name: String, studio_pid: u32) -> Self {
        let started_at = now_ms();
        Self {
            owner: identity.owner.clone(),
            brain_guild_id: identity.brain_guild_id.clone(),
            scope: format!("{}:{}", identity.brain_guild_id, identity.owner),
            studio_pid,
            started_at,
            name: StdMutex::new(name),
            state: StdMutex::new(SessionState::new(started_at)),
            output: StdMutex::new(PcmQueue::local_output()),
            audio: StdMutex::new(None),
            preparation: StdMutex::new(None),
            failure: StdMutex::new(None),
            closed: AtomicBool::new(false),
            setup_pending: AtomicBool::new(true),
            muted: AtomicBool::new(false),
            stop_started: AtomicBool::new(false),
            brain_voice_started: AtomicBool::new(false),
            input_drops: AtomicUsize::new(0),
            cancel: CancelHandle::new(),
        }
    }

    pub fn owner(&self) -> String {
        self.owner.clone()
    }

    pub fn brain_guild_id(&self) -> &str {
        &self.brain_guild_id
    }

    /// The exact Brain scope used for this call: `<guild>:<owner>`.
    pub fn scope(&self) -> &str {
        &self.scope
    }

    pub fn studio_pid(&self) -> u32 {
        self.studio_pid
    }

    pub fn started_at(&self) -> i64 {
        self.started_at
    }

    pub fn name(&self) -> String {
        lock(&self.name).clone()
    }

    fn set_name(&self, name: impl Into<String>) {
        *lock(&self.name) = name.into();
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn is_setup_pending(&self) -> bool {
        self.setup_pending.load(Ordering::SeqCst)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn cancel_handle(&self) -> CancelHandle {
        self.cancel.clone()
    }

    /// Only the pinned owner may be captured. There is no group path here.
    pub fn allows(&self, user_id: &str) -> bool {
        user_id == self.owner
    }

    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }

    /// Muting drops microphone frames before ASR; the transport and queue stay
    /// open. It is intentionally local-only and not persisted.
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::SeqCst);
        if muted {
            lock(&self.state).level = 0.0;
        }
    }

    pub fn active_ms(&self) -> f64 {
        lock(&self.state).participation.active_ms
    }

    pub fn input_drops(&self) -> usize {
        self.input_drops.load(Ordering::SeqCst)
    }

    fn set_state(&self, state: impl Into<String>) {
        lock(&self.state).state = state.into();
    }

    fn finish_setup(&self) {
        self.setup_pending.store(false, Ordering::SeqCst);
        lock(&self.state).last_activity = now_ms();
    }

    fn begin_brain_voice(&self) {
        self.brain_voice_started.store(true, Ordering::SeqCst);
    }

    fn fail(&self, reason: &str) {
        let mut failure = lock(&self.failure);
        if failure.is_none() {
            *failure = Some(reason.to_string());
        }
    }

    fn take_failure(&self) -> Option<String> {
        lock(&self.failure).take()
    }

    fn record_input_drop(&self) {
        self.input_drops.fetch_add(1, Ordering::Relaxed);
    }

    /// Update level, participation and activity from one 24 kHz mono frame.
    fn note_capture(&self, pcm: &[u8], monotonic_ms: f64) {
        let peak = pcm_peak(pcm);
        let mut state = lock(&self.state);
        state.level = (state.level * 0.93).max(peak);
        if state.participation.track(pcm, monotonic_ms) {
            let at = now_ms();
            state.last_audible = at;
            state.last_activity = at;
        }
    }

    pub fn note_transcript(&self) {
        lock(&self.state).last_transcript = now_ms();
    }

    fn touch_output_activity(&self) {
        let at = now_ms();
        let mut state = lock(&self.state);
        state.last_audible = at;
        state.last_activity = at;
    }

    /// Pull one frame for the playback device clock and update output metrics.
    fn take_output_frame(&self) -> PlaybackFrame {
        let frame = lock(&self.output).take_frame();
        let mut state = lock(&self.state);
        state.output_level = (state.output_level * 0.95).max((frame.rms * 3.0).min(1.0));
        if frame.rms > 0.0 {
            state.last_output = now_ms();
        }
        frame
    }

    fn finish_output(&self) {
        lock(&self.output).finish();
    }

    fn clear_output(&self) {
        lock(&self.output).clear();
        lock(&self.state).output_level = 0.0;
    }

    pub fn output_stats(&self) -> PlaybackStats {
        lock(&self.output).stats()
    }

    /// Push 24 kHz mono s16le without waiting. Overflow drops old frames.
    pub fn push_output(&self, pcm: &[u8]) -> u64 {
        if pcm.is_empty() || self.closed() {
            return 0;
        }
        let dropped = lock(&self.output).push(pcm);
        self.touch_output_activity();
        dropped
    }

    /// Chunked push used by Cascade TTS: waits for queue space in 10 ms steps
    /// instead of discarding a whole sentence. Returns false when the call ends.
    pub async fn play_all(&self, pcm: &[u8]) -> bool {
        let mut offset = 0usize;
        while offset < pcm.len() {
            if self.closed() {
                return false;
            }
            let available = lock(&self.output).available();
            if available < FRAME_BYTES {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            let count = available.min(pcm.len() - offset);
            lock(&self.output).push(&pcm[offset..offset + count]);
            self.touch_output_activity();
            offset += count;
        }
        true
    }

    /// Status in the shape used by the local branch of `live.status()`.
    pub fn status(&self) -> LocalStatus {
        let state = lock(&self.state);
        let in_call = !self.closed();
        let ready = in_call && !self.is_setup_pending();
        let now = now_ms();
        let muted = self.muted();
        let audio_status = if muted {
            "Microphone muted".to_string()
        } else if !ready {
            state.state.clone()
        } else if now - state.last_output < 500 {
            "Sending audio to playback device".to_string()
        } else if state.last_transcript > state.last_output {
            "Speech recognized · No reply audio yet".to_string()
        } else if state.last_output > 0 {
            "Reply sent · Listening".to_string()
        } else {
            "Listening · Waiting for speech recognition".to_string()
        };
        LocalStatus {
            in_call,
            ready,
            local: true,
            level: state.level,
            output_level: state.output_level,
            mute: muted,
            audio_status,
            voice_channel: "Local microphone".to_string(),
            channel_id: None,
            guild_id: None,
            participants: if in_call {
                vec![LocalParticipant { id: self.owner.clone(), name: "You".to_string() }]
            } else {
                Vec::new()
            },
            state: state.state.clone(),
            started_at: Some(self.started_at),
            conversation: state.state.clone(),
            can_join: false,
            pipeline: "cascade".to_string(),
        }
    }
}

impl std::fmt::Debug for LocalSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalSession")
            .field("owner", &self.owner)
            .field("brain_guild_id", &self.brain_guild_id)
            .field("scope", &self.scope)
            .field("studio_pid", &self.studio_pid)
            .field("started_at", &self.started_at)
            .field("closed", &self.closed())
            .field("muted", &self.muted())
            .field("setup_pending", &self.is_setup_pending())
            .finish()
    }
}

struct SessionSink {
    sender: mpsc::SyncSender<CapturedBlock>,
    session: Arc<LocalSession>,
}

impl AudioSink for SessionSink {
    fn push(&self, block: CapturedBlock) {
        if self.session.closed() {
            return;
        }
        if self.sender.try_send(block).is_err() {
            self.session.record_input_drop();
        }
    }

    fn failed(&self, message: &str) {
        self.session.fail(message);
    }
}

struct SessionSource {
    session: Arc<LocalSession>,
}

impl AudioSource for SessionSource {
    fn pull(&self) -> Vec<u8> {
        self.session.take_output_frame().pcm
    }

    fn failed(&self, message: &str) {
        self.session.fail(message);
    }
}

/// Resample and tap captured blocks away from the device callback thread.
fn spawn_mic_worker(
    session: Arc<LocalSession>,
    asr: Arc<dyn LocalAsr>,
    receiver: mpsc::Receiver<CapturedBlock>,
) {
    let _ = std::thread::Builder::new()
        .name("kiku-local-mic".to_string())
        .spawn(move || {
            while !session.closed() {
                match receiver.recv_timeout(Duration::from_millis(100)) {
                    Ok(block) => {
                        if session.closed() || session.is_setup_pending() || session.muted() {
                            continue;
                        }
                        let pcm = resample_to_asr(&block.samples, block.sample_rate, block.channels);
                        if pcm.is_empty() {
                            continue;
                        }
                        let monotonic = now_monotonic_ms();
                        let capture = CaptureTimestamp {
                            monotonic_ms: Some(monotonic),
                            utc_ms: Some(now_epoch_ms() as f64),
                        };
                        session.note_capture(&pcm, monotonic);
                        asr.tap(&session.owner(), &pcm, &session.name(), Some(capture));
                        if asr.speaker_dead(&session.owner()) {
                            session.fail(ASR_FAILED);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
}

// -------------------------------- calls ------------------------------------

/// Owns the single local call slot. Starting while a call is live is rejected
/// with the same message as the JavaScript host; stopping an idle manager is a
/// no-op. There is no Discord lease and no second transport here.
pub struct LocalCalls {
    config: LocalCallConfig,
    session: Mutex<Option<Arc<LocalSession>>>,
}

impl LocalCalls {
    pub fn new(config: LocalCallConfig) -> Arc<Self> {
        Arc::new(Self { config, session: Mutex::new(None) })
    }

    pub async fn busy(&self) -> bool {
        self.session.lock().await.is_some()
    }

    pub async fn current(&self) -> Option<Arc<LocalSession>> {
        self.session.lock().await.clone()
    }

    pub async fn status(&self) -> LocalStatus {
        let session = self.session.lock().await.clone();
        match session {
            Some(session) if !session.closed() => session.status(),
            _ => LocalStatus::idle(),
        }
    }

    /// Toggle the live call's microphone. Returns false when no call is active.
    pub async fn set_muted(&self, muted: bool) -> bool {
        let session = self.session.lock().await.clone();
        match session {
            Some(session) if !session.closed() => {
                session.set_muted(muted);
                true
            }
            _ => false,
        }
    }

    pub async fn note_transcript(&self) -> bool {
        let session = self.session.lock().await.clone();
        match session {
            Some(session) if !session.closed() => {
                session.note_transcript();
                true
            }
            _ => false,
        }
    }

    pub async fn play_all(&self, pcm: &[u8]) -> bool {
        let session = self.session.lock().await.clone();
        match session {
            Some(session) if !session.closed() => session.play_all(pcm).await,
            _ => false,
        }
    }

    pub async fn finish_output(&self) -> bool {
        let session = self.session.lock().await.clone();
        match session {
            Some(session) if !session.closed() => {
                session.finish_output();
                true
            }
            _ => false,
        }
    }

    /// Start a local call. Validation order and messages match `startLocal`.
    pub async fn start(self: &Arc<Self>, request: StartRequest) -> LocalCallResult<Arc<LocalSession>> {
        validate_device(&request.output, DeviceKind::Output)?;
        validate_device(&request.device, DeviceKind::Input)?;
        if request.studio_pid == 0
            || request.studio_pid > i32::MAX as u32
            || !(self.config.process_exists)(request.studio_pid)
        {
            return fail("Open Studio to start the microphone.");
        }

        let identity = local_identity(&LocalIdentityInput {
            target_user_id: request.target_user_id.clone(),
            guild_id: request.guild_id.clone(),
        });
        let scope = format!("{}:{}", identity.brain_guild_id, identity.owner);
        let owner = identity.owner.clone();
        let session = Arc::new(LocalSession::new(&identity, "You".to_string(), request.studio_pid));

        {
            let mut slot = self.session.lock().await;
            if let Some(existing) = slot.as_ref() {
                if !existing.closed() {
                    return fail("Finish the current call or model operation first.");
                }
                *slot = None;
            }
            *slot = Some(session.clone());
        }
        self.spawn_monitor(session.clone());

        // Pin the profile and keep an existing display name across offline calls.
        let prepared: std::result::Result<String, String> = {
            let mut store = self.config.store.lock().await;
            match store.bootstrap(&scope) {
                Err(error) => Err(error.message()),
                Ok(_) if owner == LOCAL_SPEAKER => Ok("You".to_string()),
                Ok(_) => {
                    let name = store
                        .call_profiles(&scope)
                        .ok()
                        .and_then(|profiles| {
                            profiles.into_iter().find_map(|profile| {
                                if profile.get("userId").and_then(Value::as_str) == Some(owner.as_str())
                                {
                                    profile
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .filter(|name| !name.trim().is_empty())
                                        .map(str::to_string)
                                } else {
                                    None
                                }
                            })
                        })
                        .unwrap_or_else(|| "You".to_string());
                    Ok(name)
                }
            }
        };
        let name = match prepared {
            Ok(name) => name,
            Err(message) => {
                self.stop_session(&session, ENDED_DURING_SETUP).await;
                return fail(message);
            }
        };
        session.set_name(name.clone());
        if session.closed() || session.cancel.is_cancelled() {
            self.stop_session(&session, CANCELLED).await;
            return fail(CANCELLED);
        }

        // Recognition must already be usable; prewarm can still be unclaimed.
        if !self.config.asr.resume() || !self.config.asr.enabled() {
            self.stop_session(&session, ENDED_DURING_SETUP).await;
            return fail("Wait for speech recognition to finish unloading.");
        }
        if let Some(preparation) = self.config.asr.prewarm(&owner) {
            let mut slot = lock(&session.preparation);
            if session.closed() {
                preparation.cancel();
            } else {
                *slot = Some(preparation);
            }
        }
        if session.closed() {
            self.stop_session(&session, CANCELLED).await;
            return fail(CANCELLED);
        }

        if let Err(error) = self.config.models.ensure_models(&name, &session.cancel).await {
            let cancelled = session.closed() || session.cancel.is_cancelled();
            self.stop_session(&session, ENDED_DURING_SETUP).await;
            return Err(if cancelled { LocalCallError::new(CANCELLED) } else { error });
        }
        if session.closed()
            || session.cancel.is_cancelled()
            || !(self.config.process_exists)(request.studio_pid)
        {
            self.stop_session(&session, CANCELLED).await;
            return fail(CANCELLED);
        }

        session.set_state("Opening microphone");
        let (sender, receiver) = mpsc::sync_channel::<CapturedBlock>(INPUT_QUEUE_BLOCKS);
        let sink: Arc<dyn AudioSink> = Arc::new(SessionSink { sender, session: session.clone() });
        let source: Arc<dyn AudioSource> = Arc::new(SessionSource { session: session.clone() });
        spawn_mic_worker(session.clone(), self.config.asr.clone(), receiver);
        let opened = self.config.audio.open(
            AudioRequest { input: request.device.clone(), output: request.output.clone() },
            sink,
            source,
        );
        let stream = match opened {
            Ok(stream) => stream,
            Err(error) => {
                self.stop_session(&session, ENDED_DURING_SETUP).await;
                return Err(error);
            }
        };
        *lock(&session.audio) = Some(stream);
        if session.closed() {
            if let Some(stream) = lock(&session.audio).take() {
                stream.close();
            }
            return fail(CANCELLED);
        }

        self.config.cascade.begin_session(SessionOptions {
            session_id: format!("local:{}", session.started_at()),
            guild_id: LOCAL_SERVER.to_string(),
            owner_id: owner.clone(),
            group: false,
            participants: vec![json!({"id": owner, "name": name})],
        });

        // Record the one participant and offer consent. A revoked profile does
        // neither, and a failure here never tears down working audio.
        let revoked = {
            let store = self.config.store.lock().await;
            store.profile_revoked(&scope, &owner).unwrap_or(false)
        };
        if !revoked {
            let recorded = {
                let mut store = self.config.store.lock().await;
                store.note_person(&scope, &owner, &name, None).map(|_| ())
            };
            if let Err(error) = recorded {
                self.log(&format!("[Local] Could not record the participant: {}", error.message()));
            } else if let Some(consent) = &self.config.on_consent {
                consent(&scope, &owner, &name);
            }
        }
        if session.closed() {
            self.stop_session(&session, CANCELLED).await;
            return fail(CANCELLED);
        }

        session.set_state("Listening");
        session.finish_setup();
        session.begin_brain_voice();
        if let Some(notify) = &self.config.notify_brain {
            notify(BrainNotice { voice_busy: true, call_ended: false, remember_requested: false });
        }
        self.log("[Local] Microphone call connected.");
        Ok(session)
    }

    /// Stop the active call. Safe to call twice and while setup is running.
    pub async fn stop(&self) -> LocalCallResult<()> {
        let session = self.session.lock().await.clone();
        if let Some(session) = session {
            self.stop_session(&session, "Local call ended by request.").await;
        }
        Ok(())
    }

    pub async fn stop_session(&self, session: &Arc<LocalSession>, reason: &str) {
        if session.stop_started.swap(true, Ordering::SeqCst) {
            return;
        }
        session.closed.store(true, Ordering::SeqCst);
        session.cancel.cancel();
        session.set_state("Disconnecting");

        if let Some(stream) = lock(&session.audio).take() {
            stream.close();
        }
        if let Some(preparation) = lock(&session.preparation).take() {
            preparation.cancel();
        }

        self.config.cascade.end_session();
        self.config.asr.detach(&session.owner);

        let seconds = (session.active_ms() / 1000.0).floor() as i64;
        if seconds > 0 {
            let mut store = self.config.store.lock().await;
            if !store.profile_revoked(&session.scope, &session.owner).unwrap_or(false) {
                let _ = store.record_session(&session.scope, seconds);
            }
        }

        session.clear_output();
        if session.brain_voice_started.swap(false, Ordering::SeqCst)
            && let Some(notify) = &self.config.notify_brain
        {
            notify(BrainNotice { voice_busy: false, call_ended: true, remember_requested: false });
        }

        {
            let mut slot = self.session.lock().await;
            if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, session)) {
                *slot = None;
            }
        }
        self.log(&format!("[Local] {reason}"));
    }

    fn spawn_monitor(self: &Arc<Self>, session: Arc<LocalSession>) {
        let weak = Arc::downgrade(self);
        let exists = self.config.process_exists.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if session.closed() {
                    break;
                }
                let reason = session.take_failure().or_else(|| {
                    if exists(session.studio_pid()) {
                        None
                    } else {
                        Some(STUDIO_CLOSED.to_string())
                    }
                });
                let Some(reason) = reason else {
                    continue;
                };
                if let Some(this) = weak.upgrade() {
                    if let Some(report) = &this.config.report {
                        report(&reason);
                    }
                    this.stop_session(&session, &reason).await;
                }
                break;
            }
        });
    }

    fn log(&self, message: &str) {
        if let Some(log) = &self.config.log {
            log(message);
        }
    }
}
// --------------------------- cpal implementation ---------------------------

/// Production backend. Opens the default WASAPI host, captures the selected
/// input and plays 24 kHz mono frames through the selected output.
///
/// Platform note: device enumeration comes from cpal, so only Windows exposes
/// `wasapi:` ids. On other targets `default` works, while a saved `wasapi:` id
/// simply fails with the same message a missing device produces.
#[derive(Clone, Copy, Debug, Default)]
pub struct CpalAudio;

impl LocalAudio for CpalAudio {
    fn open(
        &self,
        request: AudioRequest,
        sink: Arc<dyn AudioSink>,
        source: Arc<dyn AudioSource>,
    ) -> LocalCallResult<Box<dyn AudioStream>> {
        let host = cpal::default_host();
        let input = select_device(&host, &request.input, DeviceKind::Input)?;
        let output = select_device(&host, &request.output, DeviceKind::Output)?;

        let input_support = input
            .default_input_config()
            .map_err(|_| LocalCallError::new(AUDIO_FAILED))?;
        let output_support = output
            .default_output_config()
            .map_err(|_| LocalCallError::new(AUDIO_FAILED))?;
        let input_format = input_support.sample_format();
        let output_format = output_support.sample_format();
        let input_config = input_support.config();
        let output_config = output_support.config();

        let input_stream = build_input_stream(
            &input,
            &input_config,
            input_format,
            input_config.sample_rate,
            input_config.channels,
            sink,
        )?;
        let output_stream = build_output_stream(&output, &output_config, output_format, source)?;
        input_stream
            .play()
            .map_err(|_| LocalCallError::new(AUDIO_FAILED))?;
        output_stream
            .play()
            .map_err(|_| LocalCallError::new(AUDIO_FAILED))?;
        Ok(Box::new(CpalStream {
            streams: StdMutex::new(vec![input_stream, output_stream]),
        }))
    }
}

fn select_device(host: &cpal::Host, id: &str, kind: DeviceKind) -> LocalCallResult<cpal::Device> {
    if id == "default" {
        let device = match kind {
            DeviceKind::Input => host.default_input_device(),
            DeviceKind::Output => host.default_output_device(),
        };
        return device.ok_or_else(|| LocalCallError::new(device_message(kind)));
    }
    let parsed: cpal::DeviceId = id
        .parse()
        .map_err(|_| LocalCallError::new(device_message(kind)))?;
    host.device_by_id(&parsed)
        .ok_or_else(|| LocalCallError::new(device_message(kind)))
}

struct CpalStream {
    streams: StdMutex<Vec<cpal::Stream>>,
}

impl AudioStream for CpalStream {
    fn close(&self) {
        lock(&self.streams).clear();
    }
}

fn build_input_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    format: SampleFormat,
    rate: u32,
    channels: u16,
    sink: Arc<dyn AudioSink>,
) -> LocalCallResult<cpal::Stream> {
    let failure = sink.clone();
    match format {
        SampleFormat::I8 => input_stream::<i8>(device, config, rate, channels, sink, failure),
        SampleFormat::I16 => input_stream::<i16>(device, config, rate, channels, sink, failure),
        SampleFormat::I32 => input_stream::<i32>(device, config, rate, channels, sink, failure),
        SampleFormat::I64 => input_stream::<i64>(device, config, rate, channels, sink, failure),
        SampleFormat::U8 => input_stream::<u8>(device, config, rate, channels, sink, failure),
        SampleFormat::U16 => input_stream::<u16>(device, config, rate, channels, sink, failure),
        SampleFormat::U32 => input_stream::<u32>(device, config, rate, channels, sink, failure),
        SampleFormat::U64 => input_stream::<u64>(device, config, rate, channels, sink, failure),
        SampleFormat::F32 => input_stream::<f32>(device, config, rate, channels, sink, failure),
        SampleFormat::F64 => input_stream::<f64>(device, config, rate, channels, sink, failure),
        _ => fail(AUDIO_FAILED),
    }
}

fn input_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    rate: u32,
    channels: u16,
    sink: Arc<dyn AudioSink>,
    failure: Arc<dyn AudioSink>,
) -> LocalCallResult<cpal::Stream>
where
    T: SizedSample,
    i16: cpal::FromSample<T>,
{
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                if data.is_empty() {
                    return;
                }
                let samples: Vec<i16> = data.iter().map(|sample| i16::from_sample(*sample)).collect();
                sink.push(CapturedBlock { samples, sample_rate: rate, channels });
            },
            move |_error| failure.failed(AUDIO_FAILED),
            None,
        )
        .map_err(|_| LocalCallError::new(AUDIO_FAILED))
}

fn build_output_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    format: SampleFormat,
    source: Arc<dyn AudioSource>,
) -> LocalCallResult<cpal::Stream> {
    match format {
        SampleFormat::I8 => output_stream::<i8>(device, config, source),
        SampleFormat::I16 => output_stream::<i16>(device, config, source),
        SampleFormat::I32 => output_stream::<i32>(device, config, source),
        SampleFormat::I64 => output_stream::<i64>(device, config, source),
        SampleFormat::U8 => output_stream::<u8>(device, config, source),
        SampleFormat::U16 => output_stream::<u16>(device, config, source),
        SampleFormat::U32 => output_stream::<u32>(device, config, source),
        SampleFormat::U64 => output_stream::<u64>(device, config, source),
        SampleFormat::F32 => output_stream::<f32>(device, config, source),
        SampleFormat::F64 => output_stream::<f64>(device, config, source),
        _ => fail(AUDIO_FAILED),
    }
}

fn output_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    source: Arc<dyn AudioSource>,
) -> LocalCallResult<cpal::Stream>
where
    T: SizedSample + cpal::FromSample<f32>,
{
    let failure = source.clone();
    let mut playout = Playout::new(source, config.sample_rate, config.channels);
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| playout.fill(data),
            move |_error| failure.failed(AUDIO_FAILED),
            None,
        )
        .map_err(|_| LocalCallError::new(AUDIO_FAILED))
}

/// Converts 24 kHz mono frames to the output device's own rate and channels.
/// Linear interpolation; a missing frame is played as silence.
struct Playout {
    source: Arc<dyn AudioSource>,
    rate: u32,
    channels: usize,
    frame: [i16; FRAME_SAMPLES],
    frame_start: f64,
    position: f64,
}

impl Playout {
    fn new(source: Arc<dyn AudioSource>, rate: u32, channels: u16) -> Self {
        Self {
            source,
            rate: rate.max(1),
            channels: usize::from(channels.max(1)),
            frame: [0; FRAME_SAMPLES],
            frame_start: 0.0,
            position: 0.0,
        }
    }

    fn fill<T>(&mut self, data: &mut [T])
    where
        T: SizedSample + cpal::FromSample<f32>,
    {
        if data.is_empty() {
            return;
        }
        let step = f64::from(LOCAL_RATE) / f64::from(self.rate);
        for output in data.chunks_mut(self.channels) {
            let position = self.position;
            while position >= self.frame_start + FRAME_SAMPLES as f64 {
                self.load_frame();
                self.frame_start += FRAME_SAMPLES as f64;
            }
            let offset = (position - self.frame_start).max(0.0);
            let index = (offset.floor() as usize).min(FRAME_SAMPLES - 1);
            let fraction = (offset - index as f64).clamp(0.0, 1.0);
            let first = f64::from(self.frame[index]);
            let second = if index + 1 < FRAME_SAMPLES {
                f64::from(self.frame[index + 1])
            } else {
                first
            };
            let sample = ((first + (second - first) * fraction) / 32768.0) as f32;
            let value = T::from_sample(sample);
            for slot in output.iter_mut() {
                *slot = value;
            }
            self.position += step;
        }
    }

    fn load_frame(&mut self) {
        let pcm = self.source.pull();
        let mut written = 0usize;
        for (index, sample) in pcm.chunks_exact(2).take(FRAME_SAMPLES).enumerate() {
            self.frame[index] = i16::from_le_bytes([sample[0], sample[1]]);
            written = index + 1;
        }
        for slot in self.frame.iter_mut().skip(written) {
            *slot = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "300000000000000001";
    const GUILD: &str = "300000000000000002";

    fn tone(pcm: &mut [u8], value: i16) {
        for sample in pcm.chunks_exact_mut(2) {
            sample.copy_from_slice(&value.to_le_bytes());
        }
    }

    struct FakeStream {
        state: Arc<StdMutex<FakeAudioState>>,
    }

    impl AudioStream for FakeStream {
        fn close(&self) {
            lock(&self.state).closed = true;
        }
    }

    #[derive(Default)]
    struct FakeAudioState {
        request: Option<AudioRequest>,
        sink: Option<Arc<dyn AudioSink>>,
        source: Option<Arc<dyn AudioSource>>,
        opens: usize,
        closed: bool,
    }

    #[derive(Clone, Default)]
    struct FakeAudio {
        state: Arc<StdMutex<FakeAudioState>>,
    }

    impl FakeAudio {
        fn open_count(&self) -> usize {
            lock(&self.state).opens
        }

        fn closed(&self) -> bool {
            lock(&self.state).closed
        }

        fn request(&self) -> Option<AudioRequest> {
            lock(&self.state).request.clone()
        }

        fn push_mic(&self, samples: Vec<i16>, rate: u32, channels: u16) -> bool {
            let sink = lock(&self.state).sink.clone();
            match sink {
                Some(sink) => {
                    sink.push(CapturedBlock { samples, sample_rate: rate, channels });
                    true
                }
                None => false,
            }
        }

        fn pull(&self) -> Vec<u8> {
            let source = lock(&self.state).source.clone();
            source
                .map(|source| source.pull())
                .unwrap_or_else(|| SILENCE_FRAME.to_vec())
        }
    }

    impl LocalAudio for FakeAudio {
        fn open(
            &self,
            request: AudioRequest,
            sink: Arc<dyn AudioSink>,
            source: Arc<dyn AudioSource>,
        ) -> LocalCallResult<Box<dyn AudioStream>> {
            let mut state = lock(&self.state);
            state.request = Some(request);
            state.sink = Some(sink);
            state.source = Some(source);
            state.opens += 1;
            state.closed = false;
            Ok(Box::new(FakeStream { state: self.state.clone() }))
        }
    }

    struct FakeAsr {
        enabled: AtomicBool,
        resumed: AtomicBool,
        dead: AtomicBool,
        taps: StdMutex<Vec<(String, usize, String)>>,
        detached: StdMutex<Vec<String>>,
    }

    impl Default for FakeAsr {
        fn default() -> Self {
            Self {
                enabled: AtomicBool::new(true),
                resumed: AtomicBool::new(true),
                dead: AtomicBool::new(false),
                taps: StdMutex::new(Vec::new()),
                detached: StdMutex::new(Vec::new()),
            }
        }
    }

    impl LocalAsr for FakeAsr {
        fn resume(&self) -> bool {
            self.resumed.load(Ordering::SeqCst)
        }

        fn enabled(&self) -> bool {
            self.enabled.load(Ordering::SeqCst)
        }

        fn prewarm(&self, _user_id: &str) -> Option<Preparation> {
            None
        }

        fn tap(&self, user_id: &str, pcm: &[u8], name: &str, _capture: Option<CaptureTimestamp>) {
            lock(&self.taps).push((user_id.to_string(), pcm.len(), name.to_string()));
        }

        fn speaker_dead(&self, _user_id: &str) -> bool {
            self.dead.load(Ordering::SeqCst)
        }

        fn detach(&self, user_id: &str) {
            lock(&self.detached).push(user_id.to_string());
        }
    }

    #[derive(Default)]
    struct FakeCascade {
        began: StdMutex<Vec<SessionOptions>>,
        ended: AtomicUsize,
    }

    impl LocalCascade for FakeCascade {
        fn begin_session(&self, options: SessionOptions) {
            lock(&self.began).push(options);
        }

        fn end_session(&self) {
            self.ended.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        calls: Arc<LocalCalls>,
        asr: Arc<FakeAsr>,
        cascade: Arc<FakeCascade>,
        store: Arc<Mutex<Store>>,
        consents: Arc<StdMutex<Vec<(String, String, String)>>>,
        notices: Arc<StdMutex<Vec<BrainNotice>>>,
    }

    fn fixture(audio: FakeAudio) -> Fixture {
        fixture_with(audio, Arc::new(|_| true))
    }

    fn fixture_with(audio: FakeAudio, exists: ProcessExistsFn) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store::new(dir.path()).unwrap()));
        let asr = Arc::new(FakeAsr::default());
        let cascade = Arc::new(FakeCascade::default());
        let consents = Arc::new(StdMutex::new(Vec::new()));
        let notices = Arc::new(StdMutex::new(Vec::new()));
        let consent_sink = consents.clone();
        let notice_sink = notices.clone();
        let config = LocalCallConfig::new(asr.clone(), cascade.clone(), store.clone(), Arc::new(audio))
            .with_process_exists(exists)
            .with_on_consent(Arc::new(move |scope, user, name| {
                lock(&consent_sink).push((scope.to_string(), user.to_string(), name.to_string()));
            }))
            .with_notify_brain(Arc::new(move |notice| lock(&notice_sink).push(notice)));
        Fixture {
            _dir: dir,
            calls: LocalCalls::new(config),
            asr,
            cascade,
            store,
            consents,
            notices,
        }
    }

    fn request(pid: u32) -> StartRequest {
        StartRequest {
            device: "default".to_string(),
            output: "default".to_string(),
            studio_pid: pid,
            target_user_id: Some(OWNER.to_string()),
            guild_id: Some(GUILD.to_string()),
        }
    }

    async fn wait_until(mut check: impl FnMut() -> bool) {
        for _ in 0..400 {
            if check() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("timed out waiting for condition");
    }

    #[test]
    fn constants_and_identity_match_the_desktop_host() {
        assert_eq!(LOCAL_SERVER, "00000000000000000");
        assert_eq!(LOCAL_SPEAKER, "00000000000000001");
        assert_eq!(LOCAL_SERVER.len(), 17);
        assert_eq!(LOCAL_SPEAKER.len(), 17);
        assert_eq!(FRAME_BYTES, 960);
        assert!(AUDIO_FAILED.contains("microphone"));
        assert!(AUDIO_FAILED.contains("playback device"));
        assert!(!is_snowflake(LOCAL_SERVER));
        assert!(!is_snowflake(LOCAL_SPEAKER));

        let identity = local_identity(&LocalIdentityInput {
            target_user_id: Some(OWNER.to_string()),
            guild_id: Some(GUILD.to_string()),
        });
        assert_eq!(
            identity,
            LocalIdentity { owner: OWNER.to_string(), brain_guild_id: GUILD.to_string() }
        );
        let identity = local_identity(&LocalIdentityInput {
            target_user_id: Some(OWNER.to_string()),
            guild_id: None,
        });
        assert_eq!(identity.brain_guild_id, LOCAL_SERVER);

        let targets: Vec<Option<String>> = vec![
            None,
            Some(String::new()),
            Some("123".to_string()),
            Some("not-an-id".to_string()),
            Some("01234567890123456".to_string()),
            Some(LOCAL_SERVER.to_string()),
            Some(LOCAL_SPEAKER.to_string()),
        ];
        for target in targets {
            let identity = local_identity(&LocalIdentityInput {
                target_user_id: target,
                guild_id: Some(GUILD.to_string()),
            });
            assert_eq!(identity.owner, LOCAL_SPEAKER);
            assert_eq!(identity.brain_guild_id, LOCAL_SERVER);
        }
    }

    #[test]
    fn device_ids_follow_the_wasapi_contract() {
        assert!(is_valid_device("default"));
        assert!(is_valid_device("wasapi:Speakers (Realtek)"));
        assert!(is_valid_device("WASAPI:Mic"));
        for bad in ["", "default ", "alsa:hw:0", "wasapi:", "wasapi:a\u{7}b"] {
            assert!(!is_valid_device(bad), "{bad:?} must be invalid");
        }
        let long = format!("wasapi:{}", "a".repeat(600));
        assert!(!is_valid_device(&long));
        assert_eq!(
            validate_device("", DeviceKind::Output).unwrap_err().message(),
            "Choose an available playback device."
        );
        assert_eq!(
            validate_device("", DeviceKind::Input).unwrap_err().message(),
            "Choose an available microphone."
        );
    }

    #[test]
    fn pcm_helpers_match_live_audio() {
        assert_eq!(downsample(&[100, 300, 100, 300]).unwrap(), vec![200]);
        assert!(downsample(&[1, 2]).is_err());

        let bytes = resample_to_asr(&[100, 300, 100, 300], 48_000, 2);
        assert_eq!(bytes, 200i16.to_le_bytes().to_vec());

        let mono = resample_to_asr(&vec![1_000i16; 44_100], 44_100, 1);
        assert_eq!(mono.len(), 48_000);
        assert_eq!(i16::from_le_bytes([mono[0], mono[1]]), 1_000);

        let mut frame = vec![0u8; FRAME_BYTES];
        tone(&mut frame, 2_000);
        assert!(pcm_rms(&frame) > 0.05);
        assert!((pcm_peak(&frame) - 2_000.0 / 32768.0).abs() < 1e-6);

        let mut participation = Participation::default();
        assert!(participation.track(&frame, 1_000.0));
        assert!((participation.active_ms - 20.0).abs() < 1e-9);
        assert!(participation.track(&frame, 1_020.0));
        assert!((participation.active_ms - 40.0).abs() < 1e-9);
        assert!(!participation.track(&SILENCE_FRAME, 1_040.0));
        assert_eq!(participation.last_voice_ms, Some(1_020.0));
    }

    #[test]
    fn pcm_queue_prefills_underruns_and_drops_old_frames() {
        let mut queue = PcmQueue::new(4, 2).unwrap();
        assert!(PcmQueue::new(2, 3).is_err());
        let mut frame = vec![0u8; FRAME_BYTES];
        tone(&mut frame, 1_000);

        queue.push(&frame);
        assert_eq!(queue.take_frame().kind, FrameKind::Prefill);
        queue.push(&frame);
        let first = queue.take_frame();
        assert_eq!(first.kind, FrameKind::Audio);
        assert!(first.rms > 0.03);
        assert_eq!(queue.take_frame().kind, FrameKind::Audio);
        assert_eq!(queue.take_frame().kind, FrameKind::Underrun);

        for _ in 0..10 {
            queue.push(&frame);
        }
        let stats = queue.stats();
        assert_eq!(stats.dropped, 6);
        assert_eq!(stats.buffer_ms, 80);
        assert_eq!(queue.available(), 0);

        queue.clear();
        assert!(queue.is_empty());
        queue.push(&frame[..100]);
        queue.finish();
        assert_eq!(queue.take_frame().kind, FrameKind::Audio);
        assert!(queue.stats().pulls >= 4);
    }

    impl FakeAudio {
        fn fail(&self, message: &str) {
            let sink = lock(&self.state).sink.clone();
            if let Some(sink) = sink {
                sink.failed(message);
            }
        }
    }

    #[tokio::test]
    async fn local_session_reports_status_and_stops_idempotently() {
        let audio = FakeAudio::default();
        let f = fixture(audio.clone());
        let scope = format!("{GUILD}:{OWNER}");
        {
            let mut store = f.store.lock().await;
            store.bootstrap(&scope).unwrap();
            store.note_person(&scope, OWNER, "Jules", None).unwrap();
        }

        let session = f.calls.start(request(42)).await.unwrap();
        assert_eq!(session.name(), "Jules");
        assert_eq!(session.scope(), scope);
        assert_eq!(
            audio.request(),
            Some(AudioRequest { input: "default".to_string(), output: "default".to_string() })
        );

        let status = f.calls.status().await;
        assert!(status.in_call && status.ready && status.local);
        assert_eq!(status.voice_channel, "Local microphone");
        assert_eq!(status.state, "Listening");
        assert_eq!(status.pipeline, "cascade");
        assert!(!status.can_join);
        assert_eq!(status.participants[0].id, OWNER);
        assert_eq!(status.participants[0].name, "You");
        assert_eq!(status.audio_status, "Listening · Waiting for speech recognition");

        {
            let began = lock(&f.cascade.began);
            assert_eq!(began.len(), 1);
            assert_eq!(began[0].guild_id, LOCAL_SERVER);
            assert_eq!(began[0].owner_id, OWNER);
            assert!(!began[0].group);
            assert!(began[0].session_id.starts_with("local:"));
            assert_eq!(
                began[0].participants[0].get("name").and_then(Value::as_str),
                Some("Jules")
            );
        }
        assert_eq!(
            lock(&f.consents).clone(),
            vec![(scope.clone(), OWNER.to_string(), "Jules".to_string())]
        );

        assert!(audio.push_mic(vec![5_000; 480], 24_000, 1));
        wait_until(|| lock(&f.asr.taps).len() == 1).await;
        assert_eq!(
            lock(&f.asr.taps)[0],
            (OWNER.to_string(), 960, "Jules".to_string())
        );
        wait_until(|| session.status().level > 0.1).await;
        assert!(session.active_ms() > 0.0);

        let mut pcm = vec![0u8; FRAME_BYTES * 3];
        tone(&mut pcm, 1_000);
        assert!(f.calls.play_all(&pcm).await);
        let frame = audio.pull();
        assert_eq!(frame.len(), FRAME_BYTES);
        assert_eq!(i16::from_le_bytes([frame[0], frame[1]]), 1_000);
        wait_until(|| session.status().output_level > 0.0).await;
        assert_eq!(f.calls.finish_output().await, true);

        assert!(f.calls.set_muted(true).await);
        let before = lock(&f.asr.taps).len();
        assert!(audio.push_mic(vec![5_000; 480], 24_000, 1));
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(lock(&f.asr.taps).len(), before);
        assert_eq!(f.calls.status().await.audio_status, "Microphone muted");
        assert!(f.calls.set_muted(false).await);

        assert!(f.calls.stop().await.is_ok());
        assert!(!f.calls.busy().await);
        assert!(audio.closed());
        assert_eq!(f.cascade.ended.load(Ordering::SeqCst), 1);
        assert_eq!(lock(&f.asr.detached).clone(), vec![OWNER.to_string()]);
        let idle = f.calls.status().await;
        assert!(!idle.in_call);
        assert_eq!(idle.state, "idle");
        assert!(idle.participants.is_empty());

        assert!(f.calls.stop().await.is_ok());
        assert_eq!(audio.open_count(), 1);
        assert_eq!(f.cascade.ended.load(Ordering::SeqCst), 1);
        let notices = lock(&f.notices).clone();
        assert_eq!(
            notices.first(),
            Some(&BrainNotice { voice_busy: true, call_ended: false, remember_requested: false })
        );
        assert_eq!(
            notices.last(),
            Some(&BrainNotice { voice_busy: false, call_ended: true, remember_requested: false })
        );
    }

    #[tokio::test]
    async fn start_validates_devices_pid_and_busy_state() {
        let audio = FakeAudio::default();
        let f = fixture(audio.clone());

        let mut invalid = request(42);
        invalid.output = "speakers".to_string();
        assert_eq!(
            f.calls.start(invalid).await.unwrap_err().message(),
            "Choose an available playback device."
        );

        let mut invalid = request(42);
        invalid.device = "alsa:mic".to_string();
        assert_eq!(
            f.calls.start(invalid).await.unwrap_err().message(),
            "Choose an available microphone."
        );

        assert_eq!(
            f.calls.start(request(0)).await.unwrap_err().message(),
            "Open Studio to start the microphone."
        );

        let limited = fixture_with(FakeAudio::default(), Arc::new(|pid| pid == 42));
        assert_eq!(
            limited.calls.start(request(7)).await.unwrap_err().message(),
            "Open Studio to start the microphone."
        );

        let disabled = fixture(FakeAudio::default());
        disabled.asr.enabled.store(false, Ordering::SeqCst);
        assert_eq!(
            disabled.calls.start(request(42)).await.unwrap_err().message(),
            "Wait for speech recognition to finish unloading."
        );
        assert!(!disabled.calls.busy().await);

        let _session = f.calls.start(request(42)).await.unwrap();
        assert_eq!(
            f.calls.start(request(42)).await.unwrap_err().message(),
            "Finish the current call or model operation first."
        );
        assert_eq!(audio.open_count(), 1);
        f.calls.stop().await.unwrap();
        assert_eq!(audio.open_count(), 1);
    }

    struct BlockingGate {
        entered: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl LocalModelGate for BlockingGate {
        async fn ensure_models(
            &self,
            _caller_name: &str,
            cancel: &CancelHandle,
        ) -> LocalCallResult<()> {
            self.entered.notify_one();
            while !cancel.is_cancelled() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(LocalCallError::new(CANCELLED))
        }
    }

    #[tokio::test]
    async fn cancelling_during_model_setup_never_opens_input() {
        let audio = FakeAudio::default();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store::new(dir.path()).unwrap()));
        let asr = Arc::new(FakeAsr::default());
        let cascade = Arc::new(FakeCascade::default());
        let entered = Arc::new(tokio::sync::Notify::new());
        let config = LocalCallConfig::new(asr, cascade, store, Arc::new(audio.clone()))
            .with_process_exists(Arc::new(|_| true))
            .with_models(Arc::new(BlockingGate { entered: entered.clone() }));
        let calls = LocalCalls::new(config);
        let task = {
            let calls = calls.clone();
            tokio::spawn(async move { calls.start(request(42)).await })
        };
        entered.notified().await;
        calls.stop().await.unwrap();
        let result = task.await.unwrap();
        assert_eq!(result.unwrap_err().message(), CANCELLED);
        assert_eq!(audio.open_count(), 0);
        assert!(!calls.busy().await);
    }

    #[tokio::test]
    async fn unsaved_identity_stays_entirely_local() {
        let f = fixture(FakeAudio::default());
        let mut req = request(42);
        req.target_user_id = Some("123".to_string());
        let session = f.calls.start(req).await.unwrap();
        assert_eq!(session.owner(), LOCAL_SPEAKER);
        assert_eq!(session.brain_guild_id(), LOCAL_SERVER);
        assert_eq!(session.scope(), format!("{LOCAL_SERVER}:{LOCAL_SPEAKER}"));
        assert!(!session.allows(OWNER));
        assert!(session.allows(LOCAL_SPEAKER));
        {
            let began = lock(&f.cascade.began);
            assert_eq!(began[0].guild_id, LOCAL_SERVER);
            assert_eq!(began[0].owner_id, LOCAL_SPEAKER);
            assert!(!began[0].group);
        }
        assert_eq!(
            lock(&f.consents)[0].0,
            format!("{LOCAL_SERVER}:{LOCAL_SPEAKER}")
        );
        f.calls.stop().await.unwrap();
    }

    #[tokio::test]
    async fn asr_and_audio_failures_report_and_stop() {
        let audio = FakeAudio::default();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store::new(dir.path()).unwrap()));
        let asr = Arc::new(FakeAsr::default());
        let cascade = Arc::new(FakeCascade::default());
        let report = Arc::new(StdMutex::new(Vec::<String>::new()));
        let report_sink = report.clone();
        let config = LocalCallConfig::new(asr.clone(), cascade, store, Arc::new(audio.clone()))
            .with_process_exists(Arc::new(|_| true))
            .with_report(Arc::new(move |message| lock(&report_sink).push(message.to_string())));
        let calls = LocalCalls::new(config);

        let session = calls.start(request(42)).await.unwrap();
        asr.dead.store(true, Ordering::SeqCst);
        assert!(audio.push_mic(vec![5_000; 480], 24_000, 1));
        wait_until(|| !lock(&report).is_empty()).await;
        assert_eq!(lock(&report)[0], ASR_FAILED);
        for _ in 0..400 {
            if !calls.busy().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(session.closed());
        assert!(!calls.busy().await);

        let _second = calls.start(request(42)).await.unwrap();
        audio.fail(AUDIO_FAILED);
        wait_until(|| lock(&report).len() >= 2).await;
        assert_eq!(lock(&report)[1], AUDIO_FAILED);
        for _ in 0..400 {
            if !calls.busy().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!calls.busy().await);
    }
}
