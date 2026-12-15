//! Per-speaker voice cascade, ported from `src/cascade.js`.
//!
//! One pipeline: finalized ASR transcript -> audience-scoped retrieval
//! (brain service) + personality brief -> streaming dialogue model -> streaming
//! sentence TTS -> playback.
//!
//! Design rules from `docs/ARCHITECTURE.md`:
//! - Nothing here runs on the audio path. The ASR hub calls `on_transcript`
//!   fire-and-forget; every failure is caught and only disables the cascade.
//! - Speech starts silence output immediately.
//! - Every queue is bounded and drops the oldest entry under pressure.
//! - One turn at a time globally (single voice output), FIFO per speaker.
//!
//! The module is deliberately self-contained: the dialogue transport, speech
//! synthesis, memory retrieval and playback are narrow traits, so the cascade
//! does not depend on the concurrently ported `asr`, `tts` or `live` modules.
//! German saved-answer verification (`read_saved_clock`, `read_saved_fact`) is
//! included because the brain side calls it through [`SavedAnswers`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, Stream, StreamExt};
use regex::Regex;
use serde_json::{json, Map, Value};
use tokio::sync::{watch, Notify};
use unicode_normalization::UnicodeNormalization;

/// Output format of the cascade: 24 kHz mono s16le.
pub const CASCADE_OUTPUT_RATE: u32 = 24_000;

const MAX_CONTINUATION_GAP_MS: f64 = 1_000.0;
const MAX_UNHEARD_COHERE_GAP_MS: f64 = 1_600.0;
const MAX_CAPTURE_OVERLAP_MS: f64 = 320.0;
const MAX_CONTINUATION_CHARS: usize = 1_000;
const LONG_COHERE_TURN_MS: f64 = 2_400.0;
const LONG_COHERE_QUIET_MS: f64 = 780.0;
const RESUMED_COHERE_QUIET_MS: f64 = 900.0;
// Native ASR waits for up to 800 ms of quiet on a short, stable utterance.
// The limit is a cancellation deadline, never a delay before speaking.
const MAX_LISTENING_PAUSE_MS: f64 = 1_600.0;
const MAX_DIALOG_DRAFT_CHARS: usize = 12_000;
const DIALOG_DRAFT_TIMEOUT_MS: u64 = 2_500;
const DEFAULT_HISTORY_LIMIT: usize = 16;
const DEFAULT_QUEUE_LIMIT: usize = 3;
const DEFAULT_SENTENCE_LIMIT: usize = 4;
const DEFAULT_MAX_SENTENCE_CHARS: usize = 300;
const DEFAULT_RETRIEVAL_LIMIT: usize = 6;
const DEFAULT_RETRIEVAL_TIMEOUT_MS: u64 = 2_500;
const DEFAULT_REQUEST_TIMEOUT_MS: u64 = 30_000;

// ------------------------------- errors -----------------------------------

/// Failure of one cascade stage. `status` carries an HTTP status when the
/// brain or dialogue transport reported one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CascadeError {
    message: String,
    status: Option<u16>,
}

impl CascadeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
        }
    }

    pub fn with_status(status: u16, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: Some(status),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn status(&self) -> Option<u16> {
        self.status
    }
}

impl fmt::Display for CascadeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            Some(status) => write!(f, "HTTP {status}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for CascadeError {}

pub type CascadeResult<T> = Result<T, CascadeError>;

// ----------------------------- cancellation --------------------------------

struct CancelState {
    cancelled: AtomicBool,
    reason: Mutex<Option<String>>,
}

/// Cooperative, awaitable cancellation shared by a turn and its stages.
///
/// Unlike an `AbortSignal`, the receiver decides when to stop; the dialogue,
/// TTS, brain and playback seams all receive a clone and should poll it or use
/// it in `select!`.
#[derive(Clone)]
pub struct Cancellation {
    sender: Arc<watch::Sender<bool>>,
    state: Arc<CancelState>,
}

impl std::fmt::Debug for Cancellation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cancellation")
            .field("cancelled", &self.state.cancelled.load(std::sync::atomic::Ordering::SeqCst))
            .finish()
    }
}

impl Cancellation {
    pub fn new() -> Self {
        let (sender, _) = watch::channel(false);
        Self {
            sender: Arc::new(sender),
            state: Arc::new(CancelState {
                cancelled: AtomicBool::new(false),
                reason: Mutex::new(None),
            }),
        }
    }

    pub fn cancel(&self) {
        self.cancel_with_reason("cancelled");
    }

    pub fn cancel_with_reason(&self, reason: impl Into<String>) {
        if let Ok(mut slot) = self.state.reason.lock()
            && slot.is_none()
        {
            *slot = Some(reason.into());
        }
        self.state.cancelled.store(true, Ordering::SeqCst);
        self.sender.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::SeqCst)
    }

    pub fn reason(&self) -> Option<String> {
        self.state.reason.lock().ok().and_then(|reason| reason.clone())
    }

    /// Resolve as soon as the token is cancelled. Safe against a cancel that
    /// happened before the first poll.
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let mut receiver = self.sender.subscribe();
        while !*receiver.borrow() {
            if receiver.changed().await.is_err() {
                break;
            }
        }
    }
}

impl Default for Cancellation {
    fn default() -> Self {
        Self::new()
    }
}

// --------------------------- bounded async queue ---------------------------

struct QueueState<T> {
    items: VecDeque<T>,
    dropped: u64,
    closed: bool,
}

/// Single consumer, many producers. `push` never throws and never waits: when
/// the queue is full the OLDEST entry is dropped and counted.
pub struct AsyncBoundedQueue<T> {
    limit: usize,
    state: Mutex<QueueState<T>>,
    wake: Notify,
}

impl<T> AsyncBoundedQueue<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            state: Mutex::new(QueueState {
                items: VecDeque::new(),
                dropped: 0,
                closed: false,
            }),
            wake: Notify::new(),
        }
    }

    pub fn size(&self) -> usize {
        self.lock().items.len()
    }

    pub fn dropped(&self) -> u64 {
        self.lock().dropped
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    fn lock(&self) -> MutexGuard<'_, QueueState<T>> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn push(&self, item: T) -> bool {
        {
            let mut state = self.lock();
            if state.closed {
                return false;
            }
            if state.items.len() >= self.limit {
                state.items.pop_front();
                state.dropped += 1;
            }
            state.items.push_back(item);
        }
        self.wake.notify_waiters();
        true
    }

    pub fn clear(&self) {
        self.lock().items.clear();
        self.wake.notify_waiters();
    }

    pub fn shift(&self) -> Option<T> {
        self.lock().items.pop_front()
    }

    pub fn close(&self) {
        self.lock().closed = true;
        self.wake.notify_waiters();
    }

    pub async fn next(&self) -> Option<T> {
        loop {
            let notified = self.wake.notified();
            {
                let mut state = self.lock();
                if let Some(item) = state.items.pop_front() {
                    return Some(item);
                }
                if state.closed {
                    return None;
                }
            }
            notified.await;
        }
    }
}

/// Playback must not drop audio under pressure. One producer and one consumer
/// wait for space/data, with bounded storage.
struct AudioPipe<T> {
    limit: usize,
    state: Mutex<PipeState<T>>,
    reader: Notify,
    writer: Notify,
}

struct PipeState<T> {
    items: VecDeque<T>,
    closed: bool,
}

impl<T> AudioPipe<T> {
    fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            state: Mutex::new(PipeState {
                items: VecDeque::new(),
                closed: false,
            }),
            reader: Notify::new(),
            writer: Notify::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, PipeState<T>> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_closed(&self) -> bool {
        self.lock().closed
    }

    async fn put(&self, item: T) -> bool {
        loop {
            let space = self.writer.notified();
            let data = self.reader.notified();
            {
                let mut state = self.lock();
                if state.closed {
                    return false;
                }
                if state.items.len() < self.limit {
                    state.items.push_back(item);
                    drop(state);
                    self.reader.notify_waiters();
                    return true;
                }
            }
            tokio::select! {
                _ = space => {}
                _ = data => {}
            }
        }
    }

    async fn take(&self) -> Option<T> {
        loop {
            let data = self.reader.notified();
            let space = self.writer.notified();
            {
                let mut state = self.lock();
                if let Some(item) = state.items.pop_front() {
                    drop(state);
                    self.writer.notify_waiters();
                    return Some(item);
                }
                if state.closed {
                    return None;
                }
            }
            tokio::select! {
                _ = data => {}
                _ = space => {}
            }
        }
    }

    fn close(&self, discard: bool) {
        {
            let mut state = self.lock();
            state.closed = true;
            if discard {
                state.items.clear();
            }
        }
        self.reader.notify_waiters();
        self.writer.notify_waiters();
    }
}

// ------------------------------ helpers -----------------------------------

fn clean(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clamp_int(value: i64, min: i64, max: i64, fallback: i64) -> i64 {
    if min > max {
        return fallback;
    }
    value.clamp(min, max)
}

fn truncate_chars(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

fn char_len(value: &str) -> usize {
    value.chars().count()
}

fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn is_finite(value: Option<f64>) -> bool {
    value.is_some_and(f64::is_finite)
}

fn monotonic_now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START
        .get_or_init(Instant::now)
        .elapsed()
        .as_secs_f64()
        * 1_000.0
}

fn message(role: &str, content: impl Into<String>) -> Value {
    json!({"role": role, "content": content.into()})
}

fn message_content(value: &Value) -> &str {
    value.get("content").and_then(Value::as_str).unwrap_or("")
}

fn json_text(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => String::new(),
        other => json_text(other),
    }
}

fn set_content(target: &mut Value, content: String) {
    if let Value::Object(map) = target {
        map.insert("content".to_string(), Value::String(content));
    }
}

fn append_content(target: &mut Value, suffix: &str) {
    let current = message_content(target).to_string();
    set_content(target, format!("{current}{suffix}"));
}

// ----------------------------- sentence split ------------------------------

const CLAUSE_SUBJECT: &str = r"(?:ich|du|er|sie|es|wir|ihr|(?:der|die|das|mein(?:e)?|dein(?:e)?|sein(?:e)?|ihr(?:e)?|unser(?:e)?|euer|eure)\s+\p{L}+)";
const CLAUSE_VERB: &str = r"(?:bin|bist|ist|sind|seid|war|warst|waren|hat|hast|habe|haben|habt|kann|kannst|können|könnt|will|willst|wollen|soll|sollst|sollen|sollte(?:st|n|t)?|muss|musst|müssen|wird|wirst|werden|mag|magst|heißt|liegt|fährt|fährst|dauert|beginnt|öffnet|endet|gehört|braucht)";

const GERMAN_MONTHS: [&str; 12] = [
    "januar", "februar", "märz", "april", "mai", "juni", "juli", "august", "september",
    "oktober", "november", "dezember",
];

fn sentence_boundary_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^([\s\S]*?[.!?…]+["')\]]?)(\s+|$)"#).expect("sentence boundary regex")
    })
}

fn clause_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?is)^([^.!?…,;:–—]+)(?:(;|:| –| —)\s+\p{L}|,\s+(?:aber|damit|denn|doch|und|weil|obwohl|sodass|sondern)\b\s)",
        )
        .expect("clause regex")
    })
}

fn coordinated_opening_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let pattern = format!(
            r"(?is)^\s*({CLAUSE_SUBJECT}\s+{CLAUSE_VERB}\s+\p{{L}}[^.!?…,;:–—]*?\s+)((?:und|aber)\s+{CLAUSE_SUBJECT}\s+{CLAUSE_VERB}\s+\p{{L}})"
        );
        Regex::new(&pattern).expect("coordinated opening regex")
    })
}

fn dependent_clause_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*(?:wenn|weil|obwohl|falls|sobald|während|bevor|nachdem|da|als|indem|damit|ob)\b")
            .expect("dependent clause regex")
    })
}

fn word_letters_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\p{L}+").expect("letter regex"))
}

fn german_date_mask_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let months = GERMAN_MONTHS.join("|");
        Regex::new(&format!(
            r"(?i)(?:^|[^\p{{L}}\d])(?P<day>\d{{1,2}})\.(?P<space>\s+)(?P<month>{months})"
        ))
        .expect("german date regex")
    })
}

fn letter_count(text: &str) -> usize {
    word_letters_re().find_iter(text).count()
}

fn pending_numeric_period(text: &str, end: usize, german: bool) -> bool {
    let bytes = text.as_bytes();
    if end == 0 || bytes.get(end - 1) != Some(&b'.') {
        return false;
    }
    if end < 2 || !bytes[end - 2].is_ascii_digit() {
        return false;
    }
    let following = text[end..].trim_start().to_lowercase();
    // A decimal or a month name can arrive in the next token.
    following.is_empty()
        || (german && GERMAN_MONTHS.iter().any(|month| month.starts_with(&following)))
}

/// Replace `.`/`:` between digits with a space while keeping every byte offset.
fn mask_numeric_punctuation(text: &str) -> String {
    let raw = text.as_bytes();
    let mut bytes = raw.to_vec();
    for index in 1..raw.len().saturating_sub(1) {
        if raw[index - 1].is_ascii_digit()
            && raw[index + 1].is_ascii_digit()
            && (raw[index] == b'.' || raw[index] == b':')
        {
            bytes[index] = b' ';
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

/// Mask a German date segment (`12. April`) so its period is not read as a
/// sentence end. Offsets are preserved: only the period becomes a space.
fn mask_german_dates(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let mut cursor = 0usize;
    while cursor < text.len() {
        let Some(captures) = german_date_mask_re().captures(&text[cursor..]) else {
            break;
        };
        let Some(whole) = captures.get(0) else {
            break;
        };
        let day = captures.name("day").expect("day");
        let after_index = cursor + whole.end();
        let after_ok = text[after_index..]
            .chars()
            .next()
            .is_none_or(|character| !character.is_alphabetic());
        if after_ok {
            let dot_index = cursor + day.end();
            if bytes.get(dot_index) == Some(&b'.') {
                bytes[dot_index] = b' ';
            }
            cursor = after_index;
        } else {
            cursor = cursor + whole.start() + 1;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

/// Split a UTF-8 string at a character index.
fn slice_chars(value: &str, start: usize, end: usize) -> String {
    value.chars().skip(start).take(end.saturating_sub(start)).collect()
}

fn char_to_byte(value: &str, index: usize) -> usize {
    value
        .char_indices()
        .nth(index)
        .map_or(value.len(), |(offset, _)| offset)
}

/// Turns token deltas into speakable sentences so TTS can start before the
/// model has finished. Long unpunctuated runs are cut at a word boundary.
pub struct SentenceChunker {
    max_chars: usize,
    german: bool,
    buffer: String,
    split_opening_clause: bool,
    did_split_opening_clause: bool,
}

impl SentenceChunker {
    pub fn new(max_chars: usize, split_opening_clause: bool, language: &str) -> Self {
        let max_chars = clamp_int(max_chars as i64, 40, 2_000, DEFAULT_MAX_SENTENCE_CHARS as i64) as usize;
        Self {
            max_chars,
            german: language == "de",
            buffer: String::new(),
            split_opening_clause,
            did_split_opening_clause: false,
        }
    }

    pub fn did_split_opening_clause(&self) -> bool {
        self.did_split_opening_clause
    }

    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.buffer.push_str(delta);
        let mut out = Vec::new();
        loop {
            let boundary_text = if self.german {
                mask_german_dates(&mask_numeric_punctuation(&self.buffer))
            } else {
                mask_numeric_punctuation(&self.buffer)
            };
            if let Some(captures) = sentence_boundary_re().captures(&boundary_text) {
                let piece = captures.get(1).expect("sentence piece");
                let boundary = captures.get(0).expect("sentence match");
                if !clean(piece.as_str()).is_empty()
                    && !pending_numeric_period(&self.buffer, piece.end(), self.german)
                {
                    self.split_opening_clause = false;
                    out.push(clean(&self.buffer[..piece.end()]));
                    self.buffer = self.buffer[boundary.end()..].to_string();
                    continue;
                }
            }
            if self.split_opening_clause {
                // Wait for the next word to distinguish a German clause break
                // from a decimal, a list separator or streamed punctuation.
                let clause = clause_re().captures(&boundary_text).and_then(|captures| {
                    let start = captures.get(1)?.end();
                    let punctuation = captures.get(2)?;
                    Some((start, punctuation.end()))
                });
                // With no punctuation, require explicit subjects and common
                // finite verbs on both sides. A bare "und" could introduce a
                // list item.
                let coordinated = coordinated_opening_re()
                    .captures(&boundary_text)
                    .and_then(|captures| captures.get(1).map(|opening| opening.end()));
                let opening = coordinated.filter(|end| letter_count(&boundary_text[..*end]) >= 4);
                let clause_piece = clause.and_then(|(_, end)| {
                    let piece = &boundary_text[..end];
                    (!dependent_clause_re().is_match(piece) && letter_count(piece) >= 5)
                        .then_some(end)
                });
                if let Some(end) = opening.or(clause_piece) {
                    self.split_opening_clause = false;
                    self.did_split_opening_clause = true;
                    out.push(clean(&self.buffer[..end]));
                    self.buffer = self.buffer[end..].trim_start().to_string();
                    continue;
                }
            }
            if char_len(&self.buffer) > self.max_chars {
                self.split_opening_clause = false;
                let mut cut = None;
                for (index, character) in self.buffer.chars().enumerate() {
                    if index > self.max_chars {
                        break;
                    }
                    if character == ' ' {
                        cut = Some(index);
                    }
                }
                let at = match cut {
                    Some(cut) if cut > 40 => cut,
                    _ => self.max_chars,
                };
                let byte = char_to_byte(&self.buffer, at);
                let piece = clean(&self.buffer[..byte]);
                if !piece.is_empty() {
                    out.push(piece);
                }
                self.buffer = self.buffer[byte..].to_string();
                continue;
            }
            break;
        }
        out
    }

    pub fn flush(&mut self) -> Vec<String> {
        let rest = clean(&self.buffer);
        self.buffer.clear();
        if rest.is_empty() { Vec::new() } else { vec![rest] }
    }
}

impl Default for SentenceChunker {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_SENTENCE_CHARS, false, "auto")
    }
}

// ---------------------------- PCM resampling -------------------------------

/// Linear interpolation for mono s16le. TTS voices are often 22.05 kHz while
/// the Discord path expects 24 kHz mono.
pub fn resample_pcm16(pcm: &[u8], from: u32, to: u32) -> Vec<u8> {
    if pcm.is_empty() {
        return Vec::new();
    }
    let src = from.max(1) as f64;
    let dst = to.max(1) as f64;
    if from == to || pcm.len() < 4 {
        return pcm.to_vec();
    }
    let samples = pcm.len() / 2;
    let out_samples = (((samples as f64) * dst / src).round() as usize).max(1);
    let mut out = Vec::with_capacity(out_samples * 2);
    for index in 0..out_samples {
        let position = index as f64 * src / dst;
        let first = ((position.floor() as usize).min(samples - 1)) as usize;
        let second = (first + 1).min(samples - 1);
        let fraction = position - first as f64;
        let a = i16::from_le_bytes([pcm[first * 2], pcm[first * 2 + 1]]) as f64;
        let b = i16::from_le_bytes([pcm[second * 2], pcm[second * 2 + 1]]) as f64;
        let value = js_round(a + (b - a) * fraction).clamp(-32768.0, 32767.0) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Read the sample rate of a Piper voice from its `.onnx.json`
/// (`{"audio": {"sample_rate": 22050}}`). Missing or invalid config returns
/// `None`; the caller falls back to 22.05 kHz.
pub fn piper_sample_rate(config_path: &str) -> Option<u32> {
    if config_path.is_empty() {
        return None;
    }
    let data: Value = serde_json::from_str(&std::fs::read_to_string(config_path).ok()?).ok()?;
    let rate = data.get("audio")?.get("sample_rate")?.as_f64()?;
    (8_000.0..=48_000.0).contains(&rate).then_some(rate.round() as u32)
}

// --------------------------- short utterance --------------------------------

fn listener_sound_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:m{1,2}[ -]?hm{1,2}|uh[ -]?huh)[.!]?$").expect("listener sound regex")
    })
}

fn listener_key_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{1,15}:\d{1,15}$").expect("listener key regex"))
}

fn short_listener_sound(text: &str, key: Option<&str>) -> bool {
    // Use native sample offsets, not packet receive time. Do not treat answers
    // like "yes" or "ja", questions, or the start of a correction as assent.
    let Some(key) = key else {
        return false;
    };
    if !listener_sound_re().is_match(text) || !listener_key_re().is_match(key) {
        return false;
    }
    let Some((start, end)) = parse_key(key) else {
        return false;
    };
    end > start && (end - start) <= 650
}

fn parse_key(key: &str) -> Option<(i64, i64)> {
    let mut parts = key.split(':');
    let start = parts.next()?.parse::<i64>().ok()?;
    let end = parts.next()?.parse::<i64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((start, end))
}

fn speech_duration_ms(segment: &Segment) -> Option<f64> {
    // A single ASR region has precise sample offsets. Joined speech spans both
    // captures.
    if segment.utterance_started_at.is_none() && is_finite(segment.asr_audio_duration_ms) {
        return segment.asr_audio_duration_ms;
    }
    let start = segment.utterance_started_at.or(segment.started_at);
    match (start, segment.ended_at) {
        (Some(start), Some(end)) if start.is_finite() && end.is_finite() => Some(end - start),
        _ => None,
    }
}

fn unheard_continuation_gap_ms(segment: &Segment) -> f64 {
    if segment.asr_item_id.is_some() && speech_duration_ms(segment).is_some_and(|value| value >= LONG_COHERE_TURN_MS) {
        MAX_UNHEARD_COHERE_GAP_MS
    } else {
        MAX_CONTINUATION_GAP_MS
    }
}

// ------------------------- German saved answers ----------------------------
// Ported from `src/saved-clock.js` and `src/saved-fact.js`. The brain service
// verifies a ranked memory snapshot with these exact readers before a reply is
// spoken; they never invent a value and reject conflicting or qualified notes.

const SAVED_HOURS: [&str; 24] = [
    "null", "ein", "zwei", "drei", "vier", "fünf", "sechs", "sieben", "acht", "neun", "zehn",
    "elf", "zwölf", "dreizehn", "vierzehn", "fünfzehn", "sechzehn", "siebzehn", "achtzehn",
    "neunzehn", "zwanzig", "einundzwanzig", "zweiundzwanzig", "dreiundzwanzig",
];

#[derive(Clone, Debug, PartialEq)]
struct SavedDate {
    day: u32,
    month: u32,
    year: Option<i32>,
    start: usize,
    end: usize,
}

fn normalize_text(value: &str) -> String {
    value
        .nfc()
        .collect::<String>()
        .trim()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_lower(value: &str) -> String {
    normalize_text(value).to_lowercase()
}

fn saved_date_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let months = GERMAN_MONTHS.join("|");
        Regex::new(&format!(
            r"(?:^|[^\p{{L}}\p{{N}}])(?P<am>am)\s+(?P<day>\d{{1,2}})\.\s*(?P<month>{months})(?:\s+(?P<year>\d{{4}}))?"
        ))
        .expect("saved date regex")
    })
}

impl SavedDate {
    fn related(&self, other: &SavedDate) -> bool {
        self.day == other.day
            && self.month == other.month
            && (self.year == other.year || self.year.is_none() || other.year.is_none())
    }
}

fn parse_saved_dates(text: &str) -> Vec<SavedDate> {
    let mut dates = Vec::new();
    let mut cursor = 0usize;
    while cursor < text.len() {
        let Some(captures) = saved_date_re().captures(&text[cursor..]) else {
            break;
        };
        let Some(whole) = captures.get(0) else {
            break;
        };
        let Some(am) = captures.name("am") else {
            break;
        };
        let after = cursor + whole.end();
        let after_ok = text[after..]
            .chars()
            .next()
            .is_none_or(|character| !character.is_alphanumeric());
        let Some(day) = captures.name("day").and_then(|m| m.as_str().parse::<u32>().ok()) else {
            cursor = cursor + am.start() + 1;
            continue;
        };
        let Some(month_name) = captures.name("month").map(|m| m.as_str()) else {
            cursor = cursor + am.start() + 1;
            continue;
        };
        let Some(month) = GERMAN_MONTHS.iter().position(|name| *name == month_name) else {
            cursor = cursor + am.start() + 1;
            continue;
        };
        let year = captures
            .name("year")
            .and_then(|m| m.as_str().parse::<i32>().ok());
        if after_ok {
            dates.push(SavedDate {
                day,
                month: month as u32 + 1,
                year,
                start: cursor + am.start(),
                end: after,
            });
            cursor = after;
        } else {
            cursor = cursor + am.start() + 1;
        }
    }
    dates
}

fn remove_saved_dates(text: &str, dates: &[SavedDate]) -> String {
    let mut out = String::new();
    let mut last = 0usize;
    for date in dates {
        if date.start >= last {
            out.push_str(&text[last..date.start]);
            out.push(' ');
            last = date.end;
        }
    }
    out.push_str(&text[last..]);
    let mut collapsed = clean(&out);
    // Remove spaces before final sentence punctuation, as the JS reader does.
    if let Some(last) = collapsed.chars().last()
        && matches!(last, '?' | '.')
    {
        let without = collapsed.trim_end_matches(' ');
        if without.len() != collapsed.len() {
            let prefix = without[..without.len() - last.len_utf8()].trim_end_matches(' ');
            collapsed = format!("{prefix}{last}");
        }
    }
    collapsed
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

fn qualified_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\p{L}+").expect("qualified word regex"))
}

fn qualified_text(text: &str) -> bool {
    const WORDS: [&str; 30] = [
        "und", "oder", "aber", "nicht", "vielleicht", "circa", "etwa", "ungefähr", "gegen",
        "wenn", "falls", "zwischen", "frühestens", "spätestens", "voraussichtlich", "abgesagt",
        "verschoben", "wohl", "eventuell", "geplant", "vorläufig", "ursprünglich", "heute",
        "morgen", "gestern", "danach", "davor", "statt", "meines", "meiner",
    ];
    let lower = text.to_lowercase();
    qualified_re().find_iter(&lower).any(|token| {
        let word = token.as_str();
        WORDS.contains(&word)
            || word.starts_with("kein")
            || word == "meinem"
            || word == "meinen"
    })
}

fn event_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\p{L}+(?:-\p{L}+)*$").expect("event token regex"))
}

fn saved_clock_question_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^wann (beginnt|startet|fährt|landet|endet|öffnet|schließt|kommt) (mein(?:e)? .+)\?$")
            .expect("clock question regex")
    })
}

fn saved_time_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\d{1,2}|\p{L}+)(?::(\d{2}))? uhr$").expect("time regex"))
}

fn words_only_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^\p{L}\p{N}-]+").expect("words regex"))
}

/// `readSavedClock(question, notes, selected)` — answer a concrete German
/// "Wann beginnt/öffnet … am <date>?" question from ranked, exact notes.
pub fn read_saved_clock(question: &str, notes: &[String], selected: &[String]) -> Option<String> {
    if notes.is_empty() || notes.len() > 50 {
        return None;
    }
    let text = normalize_lower(question);
    let dates = parse_saved_dates(&text);
    let date = dates.first()?;
    if dates.len() != 1 {
        return None;
    }
    if date.day < 1 || date.day > days_in_month(date.year.unwrap_or(2000), date.month) {
        return None;
    }
    let without_dates = remove_saved_dates(&text, &dates);
    let captures = saved_clock_question_re().captures(&without_dates)?;
    let action = captures.get(1)?.as_str();
    let event = captures.get(2)?.as_str();
    let topic = event.get(event.find(' ')? + 1..)?;
    if !event_tokens(topic) || qualified_text(topic) {
        return None;
    }

    let actions: Vec<&str> = if action == "beginnt" || action == "startet" {
        vec!["beginnt", "startet"]
    } else {
        vec![action]
    };
    let mut prefixes = Vec::new();
    for verb in actions {
        prefixes.push(format!("mein {topic} {verb} um "));
        prefixes.push(format!("meine {topic} {verb} um "));
    }

    let mut answer: Option<String> = None;
    let mut retrieved = false;
    for raw in notes {
        let note = normalize_lower(raw);
        let note_dates = parse_saved_dates(&note);
        if !note_dates.is_empty() && !note_dates.iter().all(|value| value.related(date)) {
            continue;
        }
        let content = remove_saved_dates(&note, &note_dates);
        let words = clean(&words_only_re().replace_all(&content, " "));
        if !format!(" {words} ").contains(&format!(" {topic} ")) {
            continue;
        }
        let Some(prefix) = prefixes.iter().find(|prefix| content.starts_with(prefix.as_str())) else {
            continue;
        };
        if note_dates.len() != 1
            || note_dates.first().and_then(|value| value.year) != date.year
            || qualified_text(&content)
        {
            return None;
        }
        let time_text = content[prefix.len()..].trim_end_matches('.');
        let Some(time) = saved_time_re().captures(time_text) else {
            return None;
        };
        let clock = time.get(1)?.as_str();
        let hour: i64 = if clock.chars().all(|character| character.is_ascii_digit()) {
            clock.parse().ok()?
        } else if clock == "eins" {
            1
        } else {
            SAVED_HOURS
                .iter()
                .position(|value| *value == clock)
                .map_or(-1, |index| index as i64)
        };
        let minute = time
            .get(2)
            .and_then(|minutes| minutes.as_str().parse::<u32>().ok())
            .unwrap_or(0);
        if !(0..=23).contains(&hour) || minute > 59 {
            return None;
        }
        let candidate = match time.get(2) {
            Some(minutes) if minute > 0 => format!("Um {hour} Uhr {}.", minutes.as_str()),
            _ => format!("Um {hour} Uhr."),
        };
        if answer.as_ref().is_some_and(|value| *value != candidate) {
            return None;
        }
        answer = Some(candidate);
        retrieved |= selected.iter().any(|value| value == raw);
    }
    if retrieved { answer } else { None }
}

fn event_tokens(topic: &str) -> bool {
    let tokens: Vec<&str> = topic.split(' ').filter(|token| !token.is_empty()).collect();
    (1..=8).contains(&tokens.len()) && tokens.iter().all(|token| event_token_re().is_match(token))
}

const COLOR_SUBJECTS: [&str; 9] = [
    "fahrrad", "auto", "motorrad", "roller", "helm", "rucksack", "sofa", "jacke", "mantel",
];
const NAME_SUBJECTS: [&str; 13] = [
    "bruder", "schwester", "mutter", "vater", "oma", "opa", "tochter", "sohn", "hund", "katze",
    "kater", "pferd", "papagei",
];
const COLORS: [&str; 20] = [
    "rot", "blau", "grün", "gelb", "orange", "violett", "lila", "rosa", "pink", "türkis",
    "braun", "beige", "grau", "weiß", "schwarz", "silber", "gold", "dunkelrot", "dunkelblau",
    "dunkelgrün",
];
const UNVERIFIED_NAMES: [&str; 6] = ["Unbekannt", "Anonym", "Niemand", "Unklar", "Offen", "Vorläufig"];
const COLOR_MARKERS: [&str; 7] = [
    "farbe", "farben", "anstrich", "lackiert", "umlackiert", "gefärbt", "umgefärbt",
];
const NAME_MARKERS: [&str; 9] = [
    "name", "namen", "heißt", "hieß", "heissen", "heißen", "genannt", "benannt", "umbenannt",
];
const PRICE_MARKERS: [&str; 17] = [
    "preis", "preise", "festpreis", "kosten", "kostet", "kostete", "kosteten", "kostenvoranschlag",
    "euro", "cent", "eur", "betrag", "zahlung", "bezahlt", "rechnung", "fällig", "kostenlos",
];

fn color_question_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^welche farbe hat (mein(?:e)?) (\p{L}+)\?$").expect("color question"))
}

fn name_question_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^wie heißt (mein(?:e)?) (\p{L}+)\?$").expect("name question"))
}

fn price_question_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^was kostet (mein(?:e)?|der|die|das) (\p{L}+(?:[ -]\p{L}+){0,4})\?$")
            .expect("price question")
    })
}

fn name_value_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^\p{Lu}\p{Ll}{1,23}(?:-\p{Lu}\p{Ll}{1,23})?$"#).expect("name value")
    })
}

fn price_value_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(0|[1-9]\d{0,5})(?:,(\d{1,2}))? euro$").expect("price value")
    })
}

fn strip_speaker(value: &str) -> String {
    match value.find(':') {
        Some(index) if index > 0 => value[index + 1..].trim_start().to_string(),
        _ => value.to_string(),
    }
}

fn contains_topic(text: &str, subject: &str) -> bool {
    let mut start = 0usize;
    while let Some(position) = text[start..].find(subject) {
        let absolute = start + position;
        let before_ok = text[..absolute]
            .chars()
            .next_back()
            .is_none_or(|character| !character.is_alphabetic());
        if before_ok {
            let after = absolute + subject.len();
            for (suffix, length) in [("es", 2usize), ("s", 1), ("n", 1), ("", 0)] {
                if text[after..].starts_with(suffix) {
                    let end = after + length;
                    if text[end..]
                        .chars()
                        .next()
                        .is_none_or(|character| !character.is_alphabetic())
                    {
                        return true;
                    }
                }
            }
        }
        start = absolute + text[absolute..].chars().next().map_or(1, char::len_utf8);
        if start >= text.len() {
            break;
        }
    }
    false
}

fn marker_contains(text: &str, markers: &[&str]) -> bool {
    let lower = text.to_lowercase();
    qualified_re()
        .find_iter(&lower)
        .any(|token| markers.contains(&token.as_str()))
}

fn marker_contains_color(text: &str) -> bool {
    let lower = text.to_lowercase();
    qualified_re().find_iter(&lower).any(|token| {
        let word = token.as_str();
        COLORS.contains(&word) || COLOR_MARKERS.contains(&word)
    })
}

fn color_value(value: &str) -> Option<String> {
    let lower = value.to_lowercase();
    COLORS.contains(&lower.as_str()).then_some(lower)
}

fn name_value(value: &str) -> Option<String> {
    (name_value_re().is_match(value) && !UNVERIFIED_NAMES.contains(&value)).then(|| value.to_string())
}

fn value_after(note: &str, prefix: &str, color: bool) -> Option<String> {
    if !note.to_lowercase().starts_with(prefix) {
        return None;
    }
    let value = &note[prefix.len()..];
    if color {
        color_value(value)
    } else {
        name_value(value)
    }
}

fn capitalize(value: &str) -> String {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().collect();
    out.push_str(characters.as_str());
    out
}

/// `readSavedFact(question, notes, selected, recentSpeech)` — answer a German
/// color/name/price question only from exact ranked notes, honoring the most
/// recent conversational correction.
pub fn read_saved_fact(
    question: &str,
    notes: &[String],
    selected: &[String],
    recent_speech: &[String],
) -> Option<String> {
    if notes.is_empty() || notes.len() > 50 {
        return None;
    }
    let text = normalize_lower(question);
    let color = color_question_re().captures(&text);
    let is_color = color.is_some();
    let Some(captures) = color.or_else(|| name_question_re().captures(&text)) else {
        return read_saved_price(&text, notes, selected, recent_speech);
    };
    let owner = captures.get(1)?.as_str();
    let subject = captures.get(2)?.as_str();
    let subjects: &[&str] = if is_color { &COLOR_SUBJECTS } else { &NAME_SUBJECTS };
    if !subjects.contains(&subject) {
        return None;
    }
    let prefix = format!("{owner} {subject} {} ", if is_color { "ist" } else { "heißt" });

    let mut correction: Option<String> = None;
    for utterance in recent_speech.iter().rev() {
        let recent = strip_speaker(&normalize_text(utterance));
        let folded = recent.to_lowercase();
        let marked = if is_color {
            contains_topic(&folded, subject) && marker_contains_color(&folded)
        } else {
            contains_topic(&folded, subject) && marker_contains(&folded, &NAME_MARKERS)
        };
        if folded == text || !marked {
            continue;
        }
        let without_period = recent.strip_suffix('.').unwrap_or(&recent);
        correction = value_after(without_period, &format!("{prefix}jetzt "), is_color);
        if correction.is_none() {
            return None;
        }
        break;
    }

    let mut answer: Option<String> = None;
    let mut ranked = false;
    for raw in notes {
        let note = normalize_text(raw);
        let note = note.strip_suffix('.').unwrap_or(&note);
        let folded = note.to_lowercase();
        let marked = if is_color {
            contains_topic(&folded, subject) && marker_contains_color(&folded)
        } else {
            contains_topic(&folded, subject) && marker_contains(&folded, &NAME_MARKERS)
        };
        if !marked {
            continue;
        }
        let Some(value) = value_after(note, &prefix, is_color) else {
            return None;
        };
        if answer
            .as_ref()
            .is_some_and(|current| current.to_lowercase() != value.to_lowercase())
        {
            return None;
        }
        answer = Some(value);
        ranked |= selected.iter().any(|selected| selected == raw);
    }
    let final_value = correction.or(answer);
    match final_value {
        Some(value) if ranked && !value.is_empty() => Some(format!("{}.", capitalize(&value))),
        _ => None,
    }
}

fn read_saved_price(
    question: &str,
    notes: &[String],
    selected: &[String],
    recent_speech: &[String],
) -> Option<String> {
    let captures = price_question_re().captures(question)?;
    let owner = captures.get(1)?.as_str();
    let subject = captures.get(2)?.as_str();
    let prefix = format!("{owner} {subject} kostet ");

    // A recent amount may amend the note even when the speaker uses a pronoun.
    for utterance in recent_speech {
        let text = strip_speaker(&normalize_lower(utterance));
        if text != question && price_marker(&text) {
            return None;
        }
    }

    let mut amount: Option<u32> = None;
    let mut conflicting = false;
    let mut ranked = false;
    for raw in notes {
        let note = normalize_lower(raw);
        let note = note.strip_suffix('.').unwrap_or(&note);
        if !contains_topic(note, subject) || !price_marker(note) {
            continue;
        }
        let Some(value) = note.strip_prefix(&prefix) else {
            return None;
        };
        let Some(captures) = price_value_re().captures(value) else {
            return None;
        };
        let euros = captures.get(1)?.as_str().parse::<u32>().ok()?;
        let cents_text = captures
            .get(2)
            .map(|value| value.as_str().to_string())
            .unwrap_or_else(|| "00".to_string());
        let cents = cents_text.parse::<u32>().ok()?;
        let total = euros * 100 + cents;
        if let Some(current) = amount {
            conflicting |= current != total;
        } else {
            amount = Some(total);
        }
        ranked |= selected.iter().any(|selected| selected == raw);
    }

    let amount = amount?;
    if !ranked {
        return None;
    }
    if conflicting {
        return Some("Dazu habe ich unterschiedliche Preisangaben.".to_string());
    }
    let euros = amount / 100;
    let cents = amount % 100;
    if cents == 0 {
        return Some(format!("{euros} Euro."));
    }
    if euros > 0 {
        return Some(format!("{euros} Euro und {cents} Cent."));
    }
    Some(format!("{cents} Cent."))
}

fn price_marker(text: &str) -> bool {
    text.contains('€') || marker_contains(text, &PRICE_MARKERS)
}

/// Reader used by `crate::brain_client` before a verified memory snapshot is
/// spoken.
#[derive(Clone, Copy, Debug, Default)]
pub struct SavedAnswers;

impl SavedAnswers {
    pub fn read(
        question: &str,
        notes: &[String],
        ranked: &[String],
        saved_clock: bool,
        saved_facts: bool,
        recent_speech: &[String],
    ) -> Option<String> {
        if saved_clock
            && let Some(answer) = read_saved_clock(question, notes, ranked)
        {
            return Some(answer);
        }
        if saved_facts
            && let Some(answer) = read_saved_fact(question, notes, ranked, recent_speech)
        {
            return Some(answer);
        }
        None
    }
}

impl crate::brain_client::SavedAnswerReader for SavedAnswers {
    fn read(
        &self,
        question: &str,
        notes: &[String],
        ranked: &[String],
        context: &crate::brain_client::VerificationContext<'_>,
    ) -> Option<String> {
        SavedAnswers::read(
            question,
            notes,
            ranked,
            context.saved_clock,
            context.saved_facts,
            context.recent_speech,
        )
    }
}

// --------------------------- public data types -----------------------------

pub type TraceFn = Arc<dyn Fn(&str, &str, Value) + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudienceMember {
    pub id: String,
    pub name: String,
}

impl AudienceMember {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FollowingSpeech {
    pub id: String,
    pub gap_ms: f64,
}

/// Finalized ASR segment. Mirrors the open JS object the ASR hub passes in;
/// `meta` carries adapter-specific fields (for example `continuationProfile`).
#[derive(Clone, Default)]
pub struct Segment {
    pub user_id: String,
    pub name: String,
    pub text: String,
    pub transcript: Option<String>,
    pub at: Option<f64>,
    pub at_ms: Option<f64>,
    pub external_id: Option<String>,
    pub seq: Option<i64>,
    pub stream_id: Option<String>,
    pub asr_item_id: Option<String>,
    pub asr_draft_key: Option<String>,
    pub asr_audio_duration_ms: Option<f64>,
    pub utterance_started_at: Option<f64>,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
    pub time_quality: Option<String>,
    pub following_speech: Option<FollowingSpeech>,
    pub listen_only: bool,
    pub audio_pcm: Option<Vec<u8>>,
    pub audio_end_to_transcript_ms: Option<f64>,
    pub native_stream: bool,
    /// Id of the session-local "heard" row created for this segment.
    pub heard: Option<u64>,
    pub meta: Map<String, Value>,
    pub trace: Option<TraceFn>,
}

impl fmt::Debug for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Segment")
            .field("user_id", &self.user_id)
            .field("name", &self.name)
            .field("text", &self.text)
            .field("transcript", &self.transcript)
            .field("at", &self.at)
            .field("at_ms", &self.at_ms)
            .field("external_id", &self.external_id)
            .field("seq", &self.seq)
            .field("stream_id", &self.stream_id)
            .field("asr_item_id", &self.asr_item_id)
            .field("asr_draft_key", &self.asr_draft_key)
            .field("asr_audio_duration_ms", &self.asr_audio_duration_ms)
            .field("utterance_started_at", &self.utterance_started_at)
            .field("started_at", &self.started_at)
            .field("ended_at", &self.ended_at)
            .field("time_quality", &self.time_quality)
            .field("following_speech", &self.following_speech)
            .field("listen_only", &self.listen_only)
            .field("audio_pcm", &self.audio_pcm.as_ref().map(|pcm| pcm.len()))
            .field("audio_end_to_transcript_ms", &self.audio_end_to_transcript_ms)
            .field("native_stream", &self.native_stream)
            .field("heard", &self.heard)
            .field("meta", &self.meta)
            .field("trace", &self.trace.as_ref().map(|_| "trace"))
            .finish()
    }
}

impl Segment {
    pub fn new(user_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            user_id: user_id.into(),
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn secret_text(&self) -> &str {
        if self.text.is_empty() {
            self.transcript.as_deref().unwrap_or("")
        } else {
            &self.text
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Candidate {
    pub user_id: String,
    pub name: String,
    pub stream_id: String,
    pub key: String,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct SessionOptions {
    pub session_id: String,
    pub guild_id: String,
    pub owner_id: String,
    pub group: bool,
    pub participants: Vec<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptOutcome {
    pub queued: bool,
    pub dropped: bool,
    pub joined: bool,
    pub deferred: bool,
    pub resumed: bool,
    pub reason: Option<String>,
}

impl TranscriptOutcome {
    fn plain() -> Self {
        Self::default()
    }

    fn reason(reason: &str) -> Self {
        Self {
            reason: Some(reason.to_string()),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
pub struct PersonalityContext {
    pub scope: String,
    pub user_id: String,
    pub name: String,
    pub language: String,
    pub group: bool,
    pub utterance: String,
}

#[derive(Clone, Debug, Default)]
pub struct PrepareContext {
    pub scope: String,
    pub user_id: String,
    pub name: String,
    pub cancel: Option<Cancellation>,
    pub include_history: bool,
}

// ----------------------------- avatar seam ---------------------------------

/// Avatar authoring meshes with the dialogue text (gesture tags) and performs
/// a gesture when audio first reaches the listener. The avatar module is ported
/// separately; an absent avatar changes nothing.
pub trait AvatarControl: Send + Sync {
    fn active(&self) -> bool {
        false
    }

    fn prompt(&self) -> String {
        String::new()
    }

    fn filter(&self) -> Option<Box<dyn AvatarFilter>> {
        None
    }

    fn perform(&self, _gesture: Option<&str>) {}
}

pub trait AvatarFilter: Send {
    fn push(&mut self, delta: &str) -> String;
    fn flush(&mut self) -> String;
    fn gesture(&self) -> Option<String>;
}

// ------------------------ conversation-tool seam ---------------------------

/// Integration point for `src/conversation-tools.js`: a finalized transcript is
/// observed once (never on the audio path), and an optional confirmed Discord
/// result may be carried into the next prompt as a short cue.
pub trait ToolObserver: Send + Sync {
    fn observe(&self, _segment: &Segment) {}

    fn voice_cue(&self) -> String {
        String::new()
    }
}

// ---------------------------- dialogue seam --------------------------------

#[derive(Clone, Debug)]
pub struct DialogConfig {
    pub url: String,
    pub model: String,
    pub api_key: String,
    pub temperature: f64,
    pub max_tokens: u32,
    pub chat_template_kwargs: Option<Value>,
    pub draft_progress: bool,
    pub audio_input: bool,
}

impl Default for DialogConfig {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:8081/v1/chat/completions".to_string(),
            model: "local".to_string(),
            api_key: String::new(),
            temperature: 0.7,
            max_tokens: 220,
            // enable_thinking=false is required for Qwen3.5 on llama-server:
            // with thinking on it spends the whole budget on reasoning.
            chat_template_kwargs: Some(json!({ "enable_thinking": false })),
            draft_progress: false,
            audio_input: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DialogRequest {
    pub url: String,
    pub model: String,
    pub api_key: String,
    pub messages: Vec<Value>,
    pub stream: bool,
    pub max_tokens: u32,
    pub temperature: f64,
    pub return_progress: bool,
    pub response_format: Option<Value>,
    pub chat_template_kwargs: Option<Value>,
}

impl DialogRequest {
    /// OpenAI-compatible request body. The backend owns transport and SSE
    /// framing; this is what goes on the wire.
    pub fn body(&self) -> Value {
        let mut map = Map::new();
        map.insert("model".to_string(), Value::String(self.model.clone()));
        map.insert("messages".to_string(), Value::Array(self.messages.clone()));
        map.insert("stream".to_string(), Value::Bool(self.stream));
        map.insert("temperature".to_string(), json!(self.temperature));
        map.insert("max_tokens".to_string(), json!(self.max_tokens));
        if let Some(format) = &self.response_format {
            map.insert("response_format".to_string(), format.clone());
        }
        if self.stream && self.return_progress {
            map.insert("return_progress".to_string(), Value::Bool(true));
        }
        if let Some(kwargs) = &self.chat_template_kwargs {
            map.insert("chat_template_kwargs".to_string(), kwargs.clone());
        }
        Value::Object(map)
    }
}

pub type DialogStream = BoxStream<'static, CascadeResult<String>>;

/// OpenAI-compatible dialogue transport. `complete` is the non-streaming
/// request (prompt prewarm, tool classification), `stream` yields raw
/// assistant deltas. Both must observe `cancel` and stop promptly.
#[async_trait]
pub trait DialogBackend: Send + Sync {
    async fn complete(&self, request: DialogRequest, cancel: Cancellation) -> CascadeResult<String>;

    async fn stream(
        &self,
        request: DialogRequest,
        cancel: Cancellation,
    ) -> CascadeResult<DialogStream> {
        let text = self.complete(request, cancel).await?;
        Ok(Box::pin(stream::once(async move { Ok(text) })))
    }
}

// ------------------------------- TTS seam ----------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClausePart {
    Opening,
    Continuation,
}

impl ClausePart {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opening => "opening",
            Self::Continuation => "continuation",
        }
    }
}

#[derive(Clone, Debug)]
pub struct SynthesizeOptions {
    pub language: String,
    pub first_sentence: bool,
    pub clause_part: Option<ClausePart>,
}

pub type TtsStream = BoxStream<'static, CascadeResult<Vec<u8>>>;

/// Streaming speech synthesis. One call per sentence keeps time-to-first-audio
/// low; `cancel` must kill any worker or HTTP request promptly.
#[async_trait]
pub trait TtsBackend: Send + Sync {
    fn sample_rate(&self) -> u32 {
        CASCADE_OUTPUT_RATE
    }

    /// Hosted speech holds the whole reply until it is known to be safe.
    fn uses_api(&self) -> bool {
        false
    }

    async fn synthesize(
        &self,
        text: &str,
        options: SynthesizeOptions,
        cancel: Cancellation,
    ) -> CascadeResult<TtsStream>;
}

// ------------------------------ brain seam ---------------------------------

#[derive(Clone, Debug)]
pub struct BrainRequest {
    pub scope: String,
    pub users: Vec<String>,
    pub query: String,
    pub limit: usize,
    pub saved_clock: bool,
    pub saved_facts: bool,
    pub recent_speech: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct BrainEntry {
    pub scope: String,
    pub session: String,
    pub speaker: String,
    pub external_id: String,
    pub at_ms: f64,
    pub text: String,
}

/// Audience-scoped retrieval and consented transcript ingestion.
#[async_trait]
pub trait BrainBackend: Send + Sync {
    /// Returns either an array of memory rows or an object with `memories`,
    /// `data` and an optional verified `directReply` string.
    async fn retrieve(&self, request: BrainRequest, cancel: Cancellation) -> CascadeResult<Value>;

    async fn ingest(&self, _entry: BrainEntry) -> CascadeResult<()> {
        Ok(())
    }
}

// ----------------------------- playback seam -------------------------------

pub struct PlaybackMeta {
    pub speaker: String,
    pub name: String,
    pub part: Option<String>,
    pub cancel: Cancellation,
    /// Called once, when the first frame actually starts playing.
    pub on_first_playout: Arc<dyn Fn() + Send + Sync>,
}

pub type ResumeFn = Box<dyn FnOnce() -> bool + Send>;

/// Discord output queue. `barge_in` clears buffered frames, `pause` returns a
/// one-shot resume callback for the current queue, and `finish` flushes a
/// partial output frame at turn end. All clear/finish calls are synchronous so
/// speech onset never waits on the audio path.
#[async_trait]
pub trait PlaybackSink: Send + Sync {
    async fn play(&self, pcm: Vec<u8>, meta: PlaybackMeta) -> CascadeResult<()>;

    fn finish(&self) {}

    fn barge_in(&self, _reason: &str) -> bool {
        false
    }

    fn pause(&self) -> Option<ResumeFn> {
        None
    }
}

// ------------------------------- config ------------------------------------

pub type AudienceFn = Arc<dyn Fn() -> Vec<AudienceMember> + Send + Sync>;
pub type ScopeFn = Arc<dyn Fn(&str) -> String + Send + Sync>;
pub type NameFn = Arc<dyn Fn(&str) -> String + Send + Sync>;
pub type FlagFn = Arc<dyn Fn() -> bool + Send + Sync>;
pub type TextFn = Arc<dyn Fn() -> String + Send + Sync>;
pub type OptionalTextFn = Arc<dyn Fn() -> Option<String> + Send + Sync>;
pub type LogFn = Arc<dyn Fn(&str) + Send + Sync>;
pub type NowFn = Arc<dyn Fn() -> f64 + Send + Sync>;
pub type ContinuationFilter = Arc<dyn Fn(&Segment) -> bool + Send + Sync>;
pub type PersonalityFn =
    Arc<dyn Fn(PersonalityContext) -> futures_util::future::BoxFuture<'static, CascadeResult<String>> + Send + Sync>;

#[derive(Clone)]
pub enum ContinuationRule {
    Off,
    All,
    Filter(ContinuationFilter),
}

impl Default for ContinuationRule {
    fn default() -> Self {
        Self::Off
    }
}

impl ContinuationRule {
    fn allows(&self, segment: &Segment) -> bool {
        match self {
            Self::Off => false,
            Self::All => true,
            Self::Filter(filter) => filter(segment),
        }
    }
}

/// Constructor configuration. Everything the JS constructor accepted as a
/// callback or dependency lives here; absent optional dependencies degrade
/// exactly like `null` in the JS host.
pub struct CascadeConfig {
    pub avatar: Option<Arc<dyn AvatarControl>>,
    pub brain: Option<Arc<dyn BrainBackend>>,
    pub personality: Option<PersonalityFn>,
    pub dialog: DialogConfig,
    pub dialog_backend: Option<Arc<dyn DialogBackend>>,
    pub tts: Option<Arc<dyn TtsBackend>>,
    pub playback: Option<Arc<dyn PlaybackSink>>,
    pub tools: Option<Arc<dyn ToolObserver>>,
    pub audience: AudienceFn,
    pub scope_for: ScopeFn,
    pub language: TextFn,
    pub enabled: FlagFn,
    pub reuse_dialog_context: FlagFn,
    pub local_dialog_id: OptionalTextFn,
    pub assistant_name: NameFn,
    pub draft_dialog: FlagFn,
    pub draft_voice: FlagFn,
    pub draft_identity: TextFn,
    pub saved_clock: FlagFn,
    pub saved_facts: FlagFn,
    pub merge_continuations: ContinuationRule,
    pub history_limit: usize,
    pub queue_limit: usize,
    pub sentence_limit: usize,
    pub max_sentence_chars: usize,
    pub split_opening_clause: FlagFn,
    pub retrieval_limit: usize,
    pub retrieval_timeout_ms: u64,
    pub request_timeout_ms: u64,
    pub output_rate: u32,
    pub now: NowFn,
    pub log: LogFn,
}

impl Default for CascadeConfig {
    fn default() -> Self {
        Self {
            avatar: None,
            brain: None,
            personality: None,
            dialog: DialogConfig::default(),
            dialog_backend: None,
            tts: None,
            playback: None,
            tools: None,
            audience: Arc::new(|| Vec::new()),
            scope_for: Arc::new(|_user_id| String::new()),
            language: Arc::new(|| "auto".to_string()),
            enabled: Arc::new(|| true),
            reuse_dialog_context: Arc::new(|| false),
            local_dialog_id: Arc::new(|| None),
            assistant_name: Arc::new(|_user_id| "Kiku".to_string()),
            draft_dialog: Arc::new(|| false),
            draft_voice: Arc::new(|| false),
            draft_identity: Arc::new(String::new),
            saved_clock: Arc::new(|| false),
            saved_facts: Arc::new(|| false),
            merge_continuations: ContinuationRule::Off,
            history_limit: DEFAULT_HISTORY_LIMIT,
            queue_limit: DEFAULT_QUEUE_LIMIT,
            sentence_limit: DEFAULT_SENTENCE_LIMIT,
            max_sentence_chars: DEFAULT_MAX_SENTENCE_CHARS,
            split_opening_clause: Arc::new(|| false),
            retrieval_limit: DEFAULT_RETRIEVAL_LIMIT,
            retrieval_timeout_ms: DEFAULT_RETRIEVAL_TIMEOUT_MS,
            request_timeout_ms: DEFAULT_REQUEST_TIMEOUT_MS,
            output_rate: CASCADE_OUTPUT_RATE,
            now: Arc::new(monotonic_now),
            log: Arc::new(|message: &str| eprintln!("{message}")),
        }
    }
}

impl CascadeConfig {
    pub fn new(dialog_backend: Arc<dyn DialogBackend>) -> Self {
        Self {
            dialog_backend: Some(dialog_backend),
            ..Self::default()
        }
    }
}

// ------------------------------ state --------------------------------------

#[derive(Clone, Debug, Default)]
struct Timing {
    turn_id: u64,
    phase: String,
    transcript_at: f64,
    turn_start_at: f64,
    first_token_at: Option<f64>,
    first_tts_started_at: Option<f64>,
    first_tts_at: Option<f64>,
    first_playout_at: Option<f64>,
    audio_end_to_transcript_ms: Option<f64>,
    brain_lookup_ms: Option<f64>,
    brain_hits: Option<usize>,
    repeat_retry: bool,
    duplicates_skipped: u32,
    repaired_address: bool,
}

#[derive(Clone, Debug)]
struct HeardEntry {
    id: u64,
    audience: String,
    user_id: String,
    scope: String,
    heard: bool,
    name: String,
    text: String,
}

#[derive(Clone, Debug)]
struct ReplyOwner {
    id: String,
    user_id: String,
    scope: String,
    audience: String,
}

#[derive(Clone, Debug)]
struct HistoryEntry {
    seq: u64,
    message: Value,
    owner: Option<ReplyOwner>,
}

#[derive(Clone, Debug)]
struct Continuation {
    text: String,
    scope: String,
    utterance_started_at: Option<f64>,
}

#[derive(Clone, Debug)]
struct Unheard {
    id: u64,
    segment: Segment,
    scope: String,
    deferred_for: Option<String>,
}

#[derive(Clone, Debug)]
struct QueueEntry {
    segment: Segment,
    user_id: String,
    text: String,
    transcript_at: f64,
    continuation: Option<Continuation>,
    heard: Option<u64>,
}

struct QueuedSentence {
    text: String,
    clause_part: Option<ClausePart>,
}

struct TurnMeta {
    cancel: Cancellation,
    language: Mutex<String>,
    scope: Mutex<String>,
    audience_key: Mutex<String>,
    assistant_name: Mutex<Option<String>>,
    caller: Mutex<Option<String>>,
    avatar_filter: Mutex<Option<Box<dyn AvatarFilter>>>,
    timing: Mutex<Option<Arc<Mutex<Timing>>>>,
}

impl TurnMeta {
    fn new(cancel: Cancellation) -> Self {
        Self {
            cancel,
            language: Mutex::new("auto".to_string()),
            scope: Mutex::new(String::new()),
            audience_key: Mutex::new(String::new()),
            assistant_name: Mutex::new(None),
            caller: Mutex::new(None),
            avatar_filter: Mutex::new(None),
            timing: Mutex::new(None),
        }
    }

    fn set_timing(&self, value: Arc<Mutex<Timing>>) {
        if let Ok(mut slot) = self.timing.lock() {
            *slot = Some(value);
        }
    }

    fn timing(&self) -> Option<Arc<Mutex<Timing>>> {
        self.timing.lock().ok().and_then(|value| value.clone())
    }

    fn assistant_name(&self) -> Option<String> {
        self.assistant_name.lock().ok().and_then(|value| value.clone())
    }

    fn caller(&self) -> Option<String> {
        self.caller.lock().ok().and_then(|value| value.clone())
    }

    fn push_avatar(&self, delta: &str) -> String {
        if let Ok(mut filter) = self.avatar_filter.lock()
            && let Some(filter) = filter.as_mut()
        {
            return filter.push(delta);
        }
        delta.to_string()
    }

    fn flush_avatar(&self) -> String {
        if let Ok(mut filter) = self.avatar_filter.lock()
            && let Some(filter) = filter.as_mut()
        {
            return filter.flush();
        }
        String::new()
    }

    fn has_avatar_filter(&self) -> bool {
        self.avatar_filter
            .lock()
            .map(|filter| filter.is_some())
            .unwrap_or(false)
    }

    fn reset_avatar_filter(&self) {
        if let Ok(mut filter) = self.avatar_filter.lock() {
            *filter = None;
        }
    }

    fn avatar_gesture(&self) -> Option<String> {
        self.avatar_filter
            .lock()
            .ok()
            .and_then(|filter| filter.as_ref().and_then(|filter| filter.gesture()))
    }

    fn language(&self) -> String {
        self.language.lock().map(|value| value.clone()).unwrap_or_default()
    }

    fn scope(&self) -> String {
        self.scope.lock().map(|value| value.clone()).unwrap_or_default()
    }

    fn audience_key(&self) -> String {
        self.audience_key.lock().map(|value| value.clone()).unwrap_or_default()
    }

    fn set_audience(&self, value: String) {
        if let Ok(mut slot) = self.audience_key.lock() {
            *slot = value;
        }
    }

    fn set_scope(&self, value: String) {
        if let Ok(mut slot) = self.scope.lock() {
            *slot = value;
        }
    }

    fn set_language(&self, value: String) {
        if let Ok(mut slot) = self.language.lock() {
            *slot = value;
        }
    }
}

struct PreviewVoice {
    text: String,
    language: String,
    identity: String,
    pipe: Arc<AudioPipe<Vec<u8>>>,
    scope: String,
    user_id: String,
    session_id: String,
    cancel: Cancellation,
    error: Mutex<Option<CascadeError>>,
}

impl PreviewVoice {
    fn stop(&self) {
        self.cancel.cancel_with_reason("preview stopped");
        self.pipe.close(true);
    }

    async fn take(&self, cancel: &Cancellation) -> Option<Vec<u8>> {
        tokio::select! {
            _ = cancel.cancelled() => None,
            _ = self.cancel.cancelled() => None,
            pcm = self.pipe.take() => pcm,
        }
    }
}

struct ActiveTurn {
    id: u64,
    segment: Segment,
    meta: Arc<TurnMeta>,
    timing: Arc<Mutex<Timing>>,
    reply: Mutex<String>,
    failed: AtomicBool,
    playout_marker_registered: AtomicBool,
    sentences: Mutex<Option<Arc<AsyncBoundedQueue<QueuedSentence>>>>,
    listener_seq: Mutex<Option<i64>>,
    preview: Mutex<Option<Arc<PreviewVoice>>>,
    preview_permission: Mutex<Option<Arc<PreviewVoice>>>,
    pause_notify: Notify,
}

impl ActiveTurn {
    fn is_failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    fn mark_failed(&self) {
        self.failed.store(true, Ordering::SeqCst);
        if let Ok(mut timing) = self.timing.lock() {
            timing.phase = "failed".to_string();
        }
    }

    fn reply(&self) -> String {
        self.reply.lock().map(|value| value.clone()).unwrap_or_default()
    }

    fn append_reply(&self, text: &str) {
        if let Ok(mut reply) = self.reply.lock() {
            reply.push_str(text);
        }
    }

    fn replace_reply(&self, text: String) {
        if let Ok(mut reply) = self.reply.lock() {
            *reply = text;
        }
    }

    fn message_queue(&self) -> Option<Arc<AsyncBoundedQueue<QueuedSentence>>> {
        self.sentences.lock().ok().and_then(|queue| queue.clone())
    }

    fn clear_sentences(&self) {
        if let Some(queue) = self.message_queue() {
            queue.clear();
        }
    }
}

struct Draft {
    id: u64,
    meta: Arc<TurnMeta>,
    user_id: String,
    stream_id: String,
    key: String,
    text: String,
    scope: String,
    identity: String,
    session_id: String,
    continuation: Option<Unheard>,
    deltas: Mutex<Vec<String>>,
    length: AtomicUsize,
    done: AtomicBool,
    error: Mutex<Option<CascadeError>>,
    notify: Notify,
    prompt: Mutex<String>,
    voice: Mutex<Option<Arc<PreviewVoice>>>,
    timer: Cancellation,
}

impl Draft {
    fn push_delta(&self, delta: &str) -> bool {
        if self.done.load(Ordering::SeqCst) {
            return false;
        }
        let length = self.length.fetch_add(delta.len(), Ordering::SeqCst) + delta.len();
        if length > MAX_DIALOG_DRAFT_CHARS {
            return false;
        }
        if let Ok(mut deltas) = self.deltas.lock() {
            deltas.push(delta.to_string());
        }
        self.notify.notify_waiters();
        true
    }

    fn finish(&self) {
        self.done.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    fn set_error(&self, error: CascadeError) {
        if let Ok(mut slot) = self.error.lock() {
            *slot = Some(error);
        }
    }

    fn error(&self) -> Option<CascadeError> {
        self.error.lock().ok().and_then(|error| error.clone())
    }

    fn prompt_value(&self) -> String {
        self.prompt.lock().map(|prompt| prompt.clone()).unwrap_or_default()
    }
}

struct ListeningPause {
    id: u64,
    turn_id: u64,
    turn: Arc<ActiveTurn>,
    identity: String,
    started: f64,
    resume: Option<ResumeFn>,
}

struct Speaker {
    id: String,
    queue: Arc<AsyncBoundedQueue<QueueEntry>>,
}

struct Shared {
    speakers: Vec<Speaker>,
    active: Option<Arc<ActiveTurn>>,
    history: Vec<HistoryEntry>,
    history_seq: u64,
    heard: Vec<HeardEntry>,
    heard_seq: u64,
    failures: HashSet<String>,
    failure_counts: HashMap<String, u32>,
    dead: bool,
    disabled_until: f64,
    pause_reason: String,
    closed: bool,
    paused_by_models: bool,
    session_id: String,
    guild_id: String,
    owner_id: String,
    group: bool,
    participants: Vec<Value>,
    turns: u64,
    unheard_fragment: Option<Unheard>,
    unheard_seq: u64,
    latest_timing: Option<Arc<Mutex<Timing>>>,
    dialog_draft: Option<Arc<Draft>>,
    draft_seq: u64,
    dialog_prefill: Option<(u64, Cancellation)>,
    prefill_seq: u64,
    prefilled_history: Option<u64>,
    listening_pause: Option<ListeningPause>,
    pause_seq: u64,
    running: usize,
    pumping: bool,
}

impl Shared {
    fn new() -> Self {
        Self {
            speakers: Vec::new(),
            active: None,
            history: Vec::new(),
            history_seq: 0,
            heard: Vec::new(),
            heard_seq: 0,
            failures: HashSet::new(),
            failure_counts: HashMap::new(),
            dead: false,
            disabled_until: 0.0,
            pause_reason: String::new(),
            closed: false,
            paused_by_models: false,
            session_id: String::new(),
            guild_id: String::new(),
            owner_id: String::new(),
            group: false,
            participants: Vec::new(),
            turns: 0,
            unheard_fragment: None,
            unheard_seq: 0,
            latest_timing: None,
            dialog_draft: None,
            draft_seq: 0,
            dialog_prefill: None,
            prefill_seq: 0,
            prefilled_history: None,
            listening_pause: None,
            pause_seq: 0,
            running: 0,
            pumping: false,
        }
    }
}

struct CascadeInner {
    config: Arc<CascadeConfig>,
    shared: Mutex<Shared>,
    idle: Notify,
}

/// A cloneable handle to one speaker-scoped cascade. All public lifecycle
/// methods take `&self`; turns run in their own Tokio tasks.
#[derive(Clone)]
pub struct Cascade {
    inner: Arc<CascadeInner>,
}

impl Cascade {
    pub fn new(mut config: CascadeConfig) -> Self {
        config.history_limit = config.history_limit.clamp(2, 100);
        config.queue_limit = config.queue_limit.clamp(1, 20);
        config.sentence_limit = config.sentence_limit.clamp(1, 20);
        config.max_sentence_chars = config.max_sentence_chars.clamp(40, 2_000);
        Self {
            inner: Arc::new(CascadeInner {
                config: Arc::new(config),
                shared: Mutex::new(Shared::new()),
                idle: Notify::new(),
            }),
        }
    }

    pub fn config(&self) -> &CascadeConfig {
        &self.inner.config
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.inner
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn now(&self) -> f64 {
        (self.config().now)()
    }

    fn merge_allowed(&self, segment: &Segment) -> bool {
        self.config().merge_continuations.allows(segment)
    }

    fn track<F>(&self, future: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        {
            let mut shared = self.shared();
            shared.running += 1;
        }
        let cascade = self.clone();
        tokio::spawn(async move {
            future.await;
            let mut shared = cascade.shared();
            shared.running = shared.running.saturating_sub(1);
            drop(shared);
            cascade.inner.idle.notify_waiters();
        });
    }

    /// Wait until no turn, draft or prefill task is running.
    pub async fn drain(&self) {
        loop {
            let notified = self.inner.idle.notified();
            if self.shared().running == 0 {
                return;
            }
            notified.await;
        }
    }

    pub fn enabled(&self) -> bool {
        {
            let mut shared = self.shared();
            if shared.dead && shared.disabled_until != 0.0 && self.now() >= shared.disabled_until {
                shared.dead = false;
                shared.disabled_until = 0.0;
                shared.pause_reason.clear();
                shared.failure_counts.clear();
            }
            if shared.closed || shared.dead || shared.paused_by_models {
                return false;
            }
        }
        (self.config().enabled)()
    }

    pub fn set_paused_by_models(&self, paused: bool) {
        self.shared().paused_by_models = paused;
    }

    /// Record a stage failure. Dialogue and TTS keep a count per stage and
    /// pause the cascade for 15 seconds after three consecutive failures;
    /// every other stage is only reported once per session.
    fn note_failure(&self, kind: &str, error: &CascadeError) {
        let active = self.shared().active.clone();
        if let Some(turn) = &active {
            Self::emit_trace(
                &turn.segment.trace,
                &format!("error-{kind}"),
                "",
                Value::Null,
            );
        }
        let message = truncate_chars(&clean(error.message()), 160);
        if kind == "dialog" || kind == "tts" {
            if let Some(turn) = &active {
                turn.mark_failed();
            }
            let count = {
                let mut shared = self.shared();
                let count = shared.failure_counts.get(kind).copied().unwrap_or(0) + 1;
                shared.failure_counts.insert(kind.to_string(), count);
                if count >= 3 {
                    shared.dead = true;
                    shared.disabled_until = self.now() + 15_000.0;
                    shared.pause_reason = kind.to_string();
                    for speaker in &shared.speakers {
                        speaker.queue.clear();
                    }
                }
                count
            };
            let label = if kind == "dialog" {
                "Dialogue model"
            } else {
                "TTS"
            };
            let state = if count >= 3 {
                "paused for 15 seconds"
            } else {
                "this turn failed"
            };
            (self.config().log)(&format!(
                "[Cascade] {label} unavailable; {state} ({message}). The call continues."
            ));
        } else {
            let first = self.shared().failures.insert(kind.to_string());
            if first {
                (self.config().log)(&format!(
                    "[Cascade] {kind} unavailable; continuing without it ({message}). The call continues."
                ));
            }
        }
    }

    pub fn begin_session(&self, options: SessionOptions) -> &Self {
        self.cancel("new session");
        self.cancel_dialog_draft(None);
        self.cancel_dialog_prefill();
        {
            let mut shared = self.shared();
            shared.paused_by_models = false;
            shared.prefilled_history = None;
            shared.unheard_fragment = None;
            for speaker in &shared.speakers {
                speaker.queue.clear();
            }
            shared.speakers.clear();
            shared.active = None;
            shared.session_id = truncate_chars(&options.session_id, 180);
            shared.guild_id = options.guild_id;
            shared.owner_id = options.owner_id;
            shared.group = options.group;
            shared.participants = options.participants.into_iter().take(32).collect();
            shared.dead = false;
            shared.disabled_until = 0.0;
            shared.pause_reason.clear();
            shared.failures.clear();
            shared.failure_counts.clear();
            shared.history.clear();
            shared.heard.clear();
            shared.latest_timing = None;
        }
        self
    }

    pub fn end_session(&self) {
        self.cancel("call ended");
        self.cancel_dialog_draft(None);
        self.cancel_dialog_prefill();
        let mut shared = self.shared();
        shared.paused_by_models = false;
        shared.session_id.clear();
        shared.prefilled_history = None;
        shared.unheard_fragment = None;
        for speaker in &shared.speakers {
            speaker.queue.clear();
        }
        shared.speakers.clear();
        shared.history.clear();
        shared.heard.clear();
    }

    pub fn close(&self) {
        self.shared().closed = true;
        self.cancel_all();
    }

    pub fn cancel_all(&self) {
        self.cancel_dialog_draft(None);
        self.cancel_dialog_prefill();
        {
            let mut shared = self.shared();
            shared.prefilled_history = None;
            shared.unheard_fragment = None;
        }
        self.cancel("cancelled");
        for speaker in &self.shared().speakers {
            speaker.queue.clear();
        }
    }

    pub fn audience_changed(&self) {
        self.cancel_all();
        let mut shared = self.shared();
        shared.history.clear();
        shared.heard.clear();
    }

    fn speaker(&self, user_id: &str) -> Arc<AsyncBoundedQueue<QueueEntry>> {
        let mut shared = self.shared();
        if let Some(speaker) = shared.speakers.iter().find(|speaker| speaker.id == user_id) {
            return speaker.queue.clone();
        }
        let queue = Arc::new(AsyncBoundedQueue::new(self.config().queue_limit));
        shared.speakers.push(Speaker {
            id: user_id.to_string(),
            queue: queue.clone(),
        });
        queue
    }

    fn audience_list(&self) -> Vec<AudienceMember> {
        (self.config().audience)()
            .into_iter()
            .map(|person| AudienceMember {
                id: person.id,
                name: clean(&person.name),
            })
            .filter(|person| !person.id.is_empty())
            .take(50)
            .collect()
    }

    fn audience_key_from(&self, list: &[AudienceMember]) -> String {
        let mut ids: Vec<&str> = list.iter().map(|person| person.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.join(",")
    }

    fn audience_key(&self) -> String {
        self.audience_key_from(&self.audience_list())
    }

    fn same_audience(&self, turn: &ActiveTurn) -> bool {
        turn.meta.audience_key() == self.audience_key()
    }

    fn scope_for(&self, user_id: &str) -> String {
        (self.config().scope_for)(user_id)
    }

    fn emit_trace(trace: &Option<TraceFn>, event: &str, detail: &str, meta: Value) {
        if let Some(trace) = trace {
            trace(event, detail, meta);
        }
    }

    // --------------------------- cancellation ------------------------------

    /// Stop the current turn (or its remaining output) and clear buffered
    /// frames. Returns whether anything was cancelled or cleared.
    pub fn cancel(&self, reason: &str) -> bool {
        self.finish_listening_pause();
        let (turn, timing, playback) = {
            let shared = self.shared();
            (
                shared.active.clone(),
                shared.latest_timing.clone(),
                self.config().playback.clone(),
            )
        };
        let Some(turn) = turn else {
            // Generation can finish while the output queue still has frames.
            let Some(timing) = timing else {
                return false;
            };
            if playback.as_ref().is_some_and(|sink| sink.barge_in(reason)) {
                if let Ok(mut timing) = timing.lock() {
                    timing.phase = "interrupted".to_string();
                }
                return true;
            }
            return false;
        };
        self.cancel_dialog_draft(None);
        if turn.meta.cancel.is_cancelled() {
            return true;
        }
        if let Ok(mut timing) = turn.timing.lock() {
            timing.phase = "interrupted".to_string();
        }
        turn.meta.cancel.cancel_with_reason(reason);
        turn.clear_sentences();
        if let Some(playback) = playback {
            playback.barge_in(reason);
        }
        true
    }

    fn cancel_dialog_prefill(&self) {
        let prefill = {
            let mut shared = self.shared();
            shared.dialog_prefill.take()
        };
        if let Some((_, cancel)) = prefill {
            cancel.cancel();
        }
    }

    fn cancel_dialog_draft(&self, draft: Option<Arc<Draft>>) {
        let target = {
            let mut shared = self.shared();
            match draft {
                Some(draft) => {
                    if shared.dialog_draft.as_ref().map(|current| current.id) != Some(draft.id) {
                        return;
                    }
                    shared.dialog_draft.take()
                }
                None => shared.dialog_draft.take(),
            }
        };
        let Some(draft) = target else {
            return;
        };
        draft.timer.cancel();
        draft.meta.cancel.cancel_with_reason("draft cancelled");
        if let Some(voice) = draft.voice.lock().ok().and_then(|mut voice| voice.take()) {
            voice.stop();
        }
        if let Ok(mut deltas) = draft.deltas.lock() {
            deltas.clear();
        }
        draft.finish();
    }

    fn clear_unheard(&self) {
        self.shared().unheard_fragment = None;
    }

    // --------------------------- listening pause ---------------------------

    fn pause_for_listener(&self, user_id: &str) -> bool {
        let (turn, playback) = {
            let shared = self.shared();
            (shared.active.clone(), self.config().playback.clone())
        };
        let (Some(turn), Some(playback)) = (turn, playback) else {
            return false;
        };
        let first_playout = turn
            .timing
            .lock()
            .map(|timing| timing.first_playout_at.is_some())
            .unwrap_or(false);
        let listening_pause_free = self.shared().listening_pause.is_none();
        let scope = turn.meta.scope();
        let audience_key = turn.meta.audience_key();
        let reply = turn.reply();
        let conditions = listening_pause_free
            && turn.segment.native_stream
            && turn
                .segment
                .stream_id
                .as_deref()
                .is_some_and(|stream| !stream.is_empty())
            && turn.segment.seq.is_some()
            && first_playout
            && !turn.is_failed()
            && !turn.meta.cancel.is_cancelled()
            && !self.shared().session_id.is_empty()
            && !self.shared().group
            && self.shared().owner_id == user_id
            && turn.segment.user_id == user_id
            && audience_key == user_id
            && !scope.is_empty()
            && !reply.contains('?')
            && self.enabled()
            && self.same_audience(&turn);
        if !conditions {
            return false;
        }
        let identity = (self.config().draft_identity)();
        let Some(resume) = playback.pause() else {
            return false;
        };
        let mut shared = self.shared();
        if shared.listening_pause.is_some() {
            return false;
        }
        shared.pause_seq += 1;
        let pause_id = shared.pause_seq;
        shared.listening_pause = Some(ListeningPause {
            id: pause_id,
            turn_id: turn.id,
            turn: turn.clone(),
            identity,
            started: self.now(),
            resume: Some(resume),
        });
        drop(shared);
        let cascade = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs_f64(MAX_LISTENING_PAUSE_MS / 1_000.0)).await;
            let current = {
                let shared = cascade.shared();
                shared
                    .listening_pause
                    .as_ref()
                    .is_some_and(|hold| hold.id == pause_id)
            };
            if current {
                cascade.cancel("listener timeout");
            }
        });
        true
    }

    fn finish_listening_pause(&self) {
        let hold = self.shared().listening_pause.take();
        if let Some(hold) = hold {
            hold.turn.pause_notify.notify_waiters();
        }
    }

    fn resume_for_listener(&self, segment: &Segment, user_id: &str, text: &str) -> bool {
        let snapshot = {
            let shared = self.shared();
            shared.listening_pause.as_ref().map(|hold| {
                (
                    hold.id,
                    hold.turn.clone(),
                    hold.identity.clone(),
                    hold.started,
                )
            })
        };
        let Some((hold_id, turn, identity, started)) = snapshot else {
            return false;
        };
        let previous = turn.segment.clone();
        let listener_seq = turn.listener_seq.lock().ok().and_then(|value| *value);
        let expected = listener_seq.or(previous.seq);
        let active_is_turn = self
            .shared()
            .active
            .as_ref()
            .is_some_and(|active| active.id == turn.id);
        let conditions = active_is_turn
            && !turn.is_failed()
            && !turn.meta.cancel.is_cancelled()
            && self.now() - started <= MAX_LISTENING_PAUSE_MS
            && self.enabled()
            && segment.native_stream
            && segment.following_speech.is_none()
            && previous.user_id == user_id
            && previous.stream_id == segment.stream_id
            && segment.seq.is_some()
            && expected.is_some()
            && segment.seq == expected.map(|seq| seq + 1)
            && short_listener_sound(text, segment.asr_draft_key.as_deref())
            && !turn.reply().contains('?')
            && self.same_audience(&turn)
            && turn.meta.scope() == self.scope_for(user_id)
            && identity == (self.config().draft_identity)();
        if !conditions {
            return false;
        }
        let resume = {
            let mut shared = self.shared();
            if shared
                .listening_pause
                .as_ref()
                .map(|hold| hold.id)
                != Some(hold_id)
            {
                return false;
            }
            shared.listening_pause.take().and_then(|hold| hold.resume)
        };
        let Some(resume) = resume else {
            return false;
        };
        if !resume() {
            self.finish_listening_pause();
            return false;
        }
        if let Ok(mut slot) = turn.listener_seq.lock() {
            *slot = segment.seq;
        }
        self.finish_listening_pause();
        true
    }

    // ------------------------ unheard continuations ------------------------

    fn remember_unheard_fragment(&self, user_id: &str) {
        {
            let shared = self.shared();
            if shared
                .unheard_fragment
                .as_ref()
                .is_some_and(|fragment| fragment.deferred_for.is_some())
            {
                return;
            }
            if matches!(self.config().merge_continuations, ContinuationRule::Off) {
                return;
            }
            if shared.group || shared.session_id.is_empty() || shared.owner_id != user_id {
                return;
            }
        }
        let turn = {
            let shared = self.shared();
            shared.active.clone()
        };
        let Some(turn) = turn else {
            return;
        };
        if turn.is_failed()
            || turn.meta.cancel.is_cancelled()
            || turn
                .timing
                .lock()
                .map(|timing| timing.first_playout_at.is_some())
                .unwrap_or(true)
        {
            return;
        }
        let segment = turn.segment.clone();
        if !self.merge_allowed(&segment) {
            return;
        }
        if segment.user_id != user_id
            || segment.time_quality.as_deref() != Some("arrival_estimate")
            || segment.stream_id.is_none()
            || !is_finite(segment.ended_at)
            || turn.meta.audience_key() != user_id
        {
            return;
        }
        let scope = turn.meta.scope();
        if scope.is_empty() {
            return;
        }
        let mut shared = self.shared();
        shared.unheard_seq += 1;
        let id = shared.unheard_seq;
        shared.unheard_fragment = Some(Unheard {
            id,
            segment,
            scope,
            deferred_for: None,
        });
    }

    fn take_continuation(&self, segment: &Segment, user_id: &str, text: &str) -> Option<Continuation> {
        let previous = {
            let mut shared = self.shared();
            shared.unheard_fragment.take()
        };
        if matches!(self.config().merge_continuations, ContinuationRule::Off) {
            return None;
        }
        if let ContinuationRule::Filter(filter) = &self.config().merge_continuations
            && !filter(segment)
        {
            return None;
        }
        let previous = previous?;
        if segment.time_quality.as_deref() != Some("arrival_estimate")
            || previous.segment.user_id != user_id
            || previous.segment.stream_id != segment.stream_id
            || previous.segment.seq.is_none()
            || segment.seq != previous.segment.seq.map(|seq| seq + 1)
            || previous
                .deferred_for
                .as_ref()
                .is_some_and(|id| Some(id) != segment.asr_item_id.as_ref())
            || self.audience_key() != user_id
            || self.scope_for(user_id) != previous.scope
        {
            return None;
        }
        let (Some(started), Some(ended)) = (segment.started_at, previous.segment.ended_at) else {
            return None;
        };
        let pause = started - ended;
        if !pause.is_finite()
            || pause < -MAX_CAPTURE_OVERLAP_MS
            || pause > unheard_continuation_gap_ms(&previous.segment)
        {
            return None;
        }
        let joined = if text.is_empty() {
            previous.segment.text.clone()
        } else {
            format!("{} {text}", previous.segment.text)
        };
        if char_len(&joined) > MAX_CONTINUATION_CHARS {
            return None;
        }
        Some(Continuation {
            text: joined,
            scope: previous.scope,
            utterance_started_at: previous
                .segment
                .utterance_started_at
                .or(previous.segment.started_at),
        })
    }

    fn defer_continuation(&self, segment: &Segment, user_id: &str) -> bool {
        let Some(following) = segment.following_speech.as_ref() else {
            return false;
        };
        if following.id.is_empty()
            || !following.gap_ms.is_finite()
            || following.gap_ms < 0.0
            || following.gap_ms > unheard_continuation_gap_ms(segment)
            || matches!(self.config().merge_continuations, ContinuationRule::Off)
            || segment.time_quality.as_deref() != Some("arrival_estimate")
            || segment.stream_id.is_none()
            || !is_finite(segment.ended_at)
        {
            return false;
        }
        {
            let shared = self.shared();
            if shared.group
                || shared.session_id.is_empty()
                || shared.owner_id != user_id
                || self.audience_key() != user_id
            {
                return false;
            }
        }
        if let ContinuationRule::Filter(filter) = &self.config().merge_continuations
            && !filter(segment)
        {
            return false;
        }
        let scope = self.scope_for(user_id);
        if scope.is_empty() {
            return false;
        }
        let mut shared = self.shared();
        shared.unheard_seq += 1;
        let id = shared.unheard_seq;
        shared.unheard_fragment = Some(Unheard {
            id,
            segment: segment.clone(),
            scope,
            deferred_for: Some(following.id.clone()),
        });
        true
    }

    // --------------------------- transcript --------------------------------

    /// Finalized ASR segment. Returns immediately; the turn runs off the audio
    /// path.
    pub fn on_transcript(&self, mut segment: Segment) -> TranscriptOutcome {
        let transcript_at = self.now();
        let user_id = segment.user_id.clone();
        let text = clean(segment.secret_text());
        let trace = segment.trace.clone();

        if self.shared().listening_pause.is_some() {
            if self.resume_for_listener(&segment, &user_id, &text) {
                self.ingest(&segment, &text);
                return TranscriptOutcome {
                    resumed: true,
                    ..TranscriptOutcome::default()
                };
            }
            self.cancel("barge-in");
        }

        let discord_session = self.shared().session_id.starts_with("discord:");
        if discord_session && laugh_only(&text) {
            self.cancel_dialog_draft(None);
            Self::emit_trace(&trace, "listen-only", "", Value::Null);
            return TranscriptOutcome::reason("listening");
        }

        let held = self.shared().unheard_fragment.clone();
        let draft = self.shared().dialog_draft.clone();
        let final_draft_text = match (&draft, &held) {
            (Some(draft), Some(held))
                if draft.continuation.as_ref().map(|value| value.id) == Some(held.id)
                    && !text.is_empty() =>
            {
                format!("{} {}", held.segment.text, text)
            }
            _ => text.clone(),
        };
        if let Some(draft) = &draft {
            let active = self.shared().active.is_some();
            let mut candidate = segment.clone();
            candidate.text = final_draft_text.clone();
            let keep = draft.continuation.as_ref().map(|value| value.id)
                == held.as_ref().map(|value| value.id)
                && !active
                && segment.following_speech.is_none()
                && self.matches_dialog_candidate(draft, &candidate);
            if !keep {
                self.cancel_dialog_draft(None);
            }
        }

        let held_empty_match = held.as_ref().is_some_and(|held| {
            held.deferred_for.is_some()
                && held.deferred_for == segment.asr_item_id
                && held.segment.user_id == user_id
                && held.segment.stream_id == segment.stream_id
        });
        if user_id.is_empty() || (text.is_empty() && !held_empty_match) {
            return TranscriptOutcome::reason("empty");
        }

        self.cancel_dialog_prefill();
        // The consented transcript store is independent of cascade health: a
        // dead TTS must not silently stop transcripts from reaching the brain.
        if !text.is_empty() {
            self.ingest(&segment, &text);
        }
        let heard = self.remember_speech(&segment, &user_id, &text);
        if segment.listen_only {
            Self::emit_trace(&trace, "listen-only", "", Value::Null);
            self.cancel_dialog_draft(None);
            self.clear_unheard();
            return TranscriptOutcome::reason("listening");
        }
        if !self.enabled() {
            self.clear_unheard();
            Self::emit_trace(&trace, "disabled", "", Value::Null);
            return TranscriptOutcome::reason("disabled");
        }
        self.remember_unheard_fragment(&user_id);
        let continuation = self.take_continuation(&segment, &user_id, &text);
        if text.is_empty() && continuation.is_none() {
            return TranscriptOutcome::reason("empty");
        }
        self.cancel("barge-in");

        let mut value_segment = segment.clone();
        value_segment.text = continuation
            .as_ref()
            .map(|value| value.text.clone())
            .unwrap_or_else(|| text.clone());
        value_segment.utterance_started_at = continuation
            .as_ref()
            .and_then(|value| value.utterance_started_at)
            .or(segment.utterance_started_at);
        if self.defer_continuation(&value_segment, &user_id) {
            let mut outcome = TranscriptOutcome {
                deferred: true,
                joined: continuation.is_some(),
                ..TranscriptOutcome::default()
            };
            outcome.reason = None;
            return outcome;
        }

        let queue = self.speaker(&user_id);
        let dropped = queue.push(QueueEntry {
            segment: segment.clone(),
            user_id: user_id.clone(),
            text: text.clone(),
            transcript_at,
            continuation: continuation.clone(),
            heard,
        });
        self.pump();
        TranscriptOutcome {
            queued: true,
            dropped,
            joined: continuation.is_some(),
            ..TranscriptOutcome::default()
        }
    }

    /// Consented transcript store: fire-and-forget, never awaited by the audio
    /// path.
    fn ingest(&self, segment: &Segment, text: &str) {
        let Some(brain) = self.config().brain.clone() else {
            return;
        };
        let user_id = segment.user_id.clone();
        let scope = self.scope_for(&user_id);
        if scope.is_empty() {
            return;
        }
        let session = self.shared().session_id.clone();
        let external_id = truncate_chars(
            &segment
                .external_id
                .clone()
                .unwrap_or_else(|| format!("asr:{user_id}:{}", segment.seq.unwrap_or(0))),
            180,
        );
        let at_ms = segment
            .at
            .or(segment.at_ms)
            .filter(|value| value.is_finite() && *value != 0.0)
            .unwrap_or_else(|| self.now());
        let entry = BrainEntry {
            scope,
            session: if session.is_empty() {
                "call".to_string()
            } else {
                session
            },
            speaker: user_id,
            external_id,
            at_ms,
            text: text.to_string(),
        };
        tokio::spawn(async move {
            let _ = brain.ingest(entry).await;
        });
    }

    fn remember_speech(&self, segment: &Segment, user_id: &str, text: &str) -> Option<u64> {
        if text.is_empty() || char_len(text) < 3 || !self.enabled() {
            return None;
        }
        let session = self.shared().session_id.clone();
        if session.is_empty() {
            return None;
        }
        let people = self.audience_list();
        let person = people.iter().find(|person| person.id == user_id)?;
        let audience = self.audience_key_from(&people);
        let scope = self.scope_for(user_id);
        let name = speaker_label(if segment.name.is_empty() {
            &person.name
        } else {
            &segment.name
        });
        let mut shared = self.shared();
        shared.heard_seq += 1;
        let id = shared.heard_seq;
        shared.heard.push(HeardEntry {
            id,
            audience,
            user_id: user_id.to_string(),
            scope,
            heard: segment.listen_only,
            name: if name.is_empty() {
                "Speaker".to_string()
            } else {
                name
            },
            text: truncate_chars(text, 320),
        });
        if shared.heard.len() > 24 {
            shared.heard.remove(0);
        }
        Some(id)
    }
}

// --------------------------- dialogue drafting -----------------------------

impl Cascade {
    /// Called by the ASR hub on VAD speech start: stop talking immediately.
    pub fn on_speech_start(&self, user_id: &str) {
        let id = user_id.to_string();
        if self.pause_for_listener(&id) {
            return;
        }
        self.cancel_dialog_draft(None);
        self.remember_unheard_fragment(&id);
        let active = self.shared().active.is_some();
        if active || self.enabled() {
            self.cancel(&format!("speech from {}", truncate_chars(&id, 20)));
        }
        self.prepare_history_during_speech(&id);
    }

    /// An early ASR candidate may start local dialogue; it can never resume
    /// audio and its transcript is not ingested until the final arrives.
    pub fn on_candidate(&self, candidate: Candidate) {
        let mut text = clean(&candidate.text);
        let current = self.shared().dialog_draft.clone();
        if text.is_empty() {
            if let Some(current) = current
                && current.user_id == candidate.user_id
                && current.stream_id == candidate.stream_id
                && (candidate.key.is_empty() || candidate.key == current.key)
            {
                self.cancel_dialog_draft(Some(current));
            }
            return;
        }
        let paused_was_some = self.shared().listening_pause.is_some();
        let paused = self.shared().listening_pause.as_ref().map(|hold| {
            (
                hold.turn.segment.user_id.clone(),
                hold.turn.segment.stream_id.clone(),
            )
        });
        if let Some((paused_user, paused_stream)) = paused {
            if paused_user == candidate.user_id
                && paused_stream.as_deref() == Some(candidate.stream_id.as_str())
                && short_listener_sound(&text, Some(&candidate.key))
            {
                // A candidate can never resume audio.
                return;
            }
            self.cancel("interruption candidate");
        }
        let listeners = self.audience_list();
        let caller = listeners.first().cloned();
        let other = listeners.get(1).cloned();
        let scope = self.scope_for(&candidate.user_id);
        let allowed = {
            let shared = self.shared();
            !candidate.key.is_empty()
                && !candidate.stream_id.is_empty()
                && !scope.is_empty()
                && !shared.session_id.is_empty()
                && other.is_none()
                && caller.as_ref().is_some_and(|person| person.id == candidate.user_id)
                && shared.owner_id == candidate.user_id
                && !shared.group
                && !(shared.active.is_some() && !paused_was_some)
        };
        if !allowed || !self.enabled() || !self.draft_dialog() {
            return;
        }

        let continuation = self.shared().unheard_fragment.clone();
        if let Some(previous) = continuation.as_ref() {
            let previous_segment = &previous.segment;
            let candidate_key = parse_key(&candidate.key);
            let previous_key = previous_segment
                .asr_draft_key
                .as_deref()
                .and_then(parse_key);
            if previous.scope != scope
                || previous_segment.user_id != candidate.user_id
                || previous_segment.stream_id.as_deref() != Some(candidate.stream_id.as_str())
                || candidate_key.is_none()
                || previous_key.is_none()
                || !self.merge_allowed(previous_segment)
            {
                return;
            }
            let (start, _) = candidate_key.expect("candidate key");
            let (_, previous_end) = previous_key.expect("previous key");
            let gap = start as f64 - previous_end as f64;
            if gap < -MAX_CAPTURE_OVERLAP_MS || gap > unheard_continuation_gap_ms(previous_segment) {
                return;
            }
            text = format!("{} {text}", previous_segment.text);
            if char_len(&text) > MAX_CONTINUATION_CHARS {
                return;
            }
        }

        self.cancel_dialog_draft(None);
        self.cancel_dialog_prefill();
        let session_id = self.shared().session_id.clone();
        let identity = (self.config().draft_identity)();
        let cancel = Cancellation::new();
        let (draft_id, timer) = {
            let mut shared = self.shared();
            shared.draft_seq += 1;
            (shared.draft_seq, Cancellation::new())
        };
        let draft = Arc::new(Draft {
            id: draft_id,
            meta: Arc::new(TurnMeta::new(cancel)),
            user_id: candidate.user_id.clone(),
            stream_id: candidate.stream_id.clone(),
            key: candidate.key.clone(),
            text: text.clone(),
            scope,
            identity,
            session_id,
            continuation,
            deltas: Mutex::new(Vec::new()),
            length: AtomicUsize::new(0),
            done: AtomicBool::new(false),
            error: Mutex::new(None),
            notify: Notify::new(),
            prompt: Mutex::new(String::new()),
            voice: Mutex::new(None),
            timer: timer.clone(),
        });
        self.shared().dialog_draft = Some(draft.clone());

        let cascade = self.clone();
        let timer_draft = draft.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(DIALOG_DRAFT_TIMEOUT_MS)) => {
                    cascade.cancel_dialog_draft(Some(timer_draft));
                }
                _ = timer.cancelled() => {}
            }
        });

        let cascade = self.clone();
        let generation = draft.clone();
        let name = candidate.name.clone();
        self.track(async move {
            if let Err(error) = cascade.generate_dialog_draft(&generation, &name).await {
                generation.set_error(error);
            }
            generation.finish();
        });
    }

    fn matches_dialog_candidate(&self, draft: &Arc<Draft>, segment: &Segment) -> bool {
        draft.user_id == segment.user_id
            && segment.stream_id.as_deref() == Some(draft.stream_id.as_str())
            && segment.asr_draft_key.as_deref() == Some(draft.key.as_str())
            && draft.text == segment.text
            && !draft.meta.cancel.is_cancelled()
            && self.draft_is_current(draft)
    }

    fn draft_is_current(&self, draft: &Arc<Draft>) -> bool {
        let shared = self.shared();
        shared.session_id == draft.session_id
            && !shared.group
            && shared.owner_id == draft.user_id
            && self.audience_key() == draft.user_id
            && self.scope_for(&draft.user_id) == draft.scope
            && self.enabled()
            && self.draft_dialog()
            && draft.identity == (self.config().draft_identity)()
    }

    fn draft_dialog(&self) -> bool {
        (self.config().draft_dialog)()
    }

    fn draft_voice(&self) -> bool {
        (self.config().draft_voice)()
    }

    async fn generate_dialog_draft(&self, draft: &Arc<Draft>, name: &str) -> CascadeResult<()> {
        let segment = Segment {
            user_id: draft.user_id.clone(),
            name: name.to_string(),
            text: draft.text.clone(),
            ..Segment::default()
        };
        let Some(context) = self.dialog_input(&draft.meta, &segment).await else {
            return Ok(());
        };
        if context.direct_reply.is_some()
            || draft.meta.cancel.is_cancelled()
            || !self.draft_is_current(draft)
        {
            return Ok(());
        }
        let language = draft.meta.language();
        let mut preview = if self.draft_voice() && self.config().tts.is_some() {
            Some(SentenceChunker::new(
                self.config().max_sentence_chars,
                language == "de" && (self.config().split_opening_clause)(),
                &language,
            ))
        } else {
            None
        };
        *draft.prompt.lock().unwrap_or_else(|p| p.into_inner()) = json_text(&Value::Array(context.messages.clone()));

        let mut stream_error = None;
        let cascade = self.clone();
        let callback_draft = draft.clone();
        let callback_language = language.clone();
        {
            let mut on_delta = |delta: &str| {
                if callback_draft.meta.cancel.is_cancelled() {
                    return;
                }
                if !callback_draft.push_delta(delta) {
                    cascade.cancel_dialog_draft(Some(callback_draft.clone()));
                    return;
                }
                let Some(chunker) = preview.as_mut() else {
                    return;
                };
                if callback_draft
                    .voice
                    .lock()
                    .map(|voice| voice.is_some())
                    .unwrap_or(true)
                {
                    return;
                }
                let audible = callback_draft.meta.push_avatar(delta);
                let chunks = chunker.push(&audible);
                let did_split = chunker.did_split_opening_clause();
                for text in chunks {
                    cascade.prepare_draft_voice(&callback_draft, &text, did_split, &callback_language);
                }
            };
            stream_error = self
                .stream_dialog(&context.messages, &draft.meta, &mut on_delta, self.config().dialog.draft_progress)
                .await
                .err();
        }
        if let Some(chunker) = preview.as_mut()
            && !draft.meta.cancel.is_cancelled()
            && draft
                .voice
                .lock()
                .map(|voice| voice.is_none())
                .unwrap_or(false)
        {
            let tail = draft.meta.flush_avatar();
            let mut finals = if tail.is_empty() {
                Vec::new()
            } else {
                chunker.push(&tail)
            };
            finals.extend(chunker.flush());
            let did_split = chunker.did_split_opening_clause();
            for text in finals {
                self.prepare_draft_voice(draft, &text, did_split, &language);
            }
        }
        if let Some(error) = stream_error {
            return Err(error);
        }
        Ok(())
    }

    fn prepare_draft_voice(&self, draft: &Arc<Draft>, text: &str, did_split: bool, language: &str) {
        if text.is_empty()
            || !self.draft_voice()
            || draft.meta.cancel.is_cancelled()
            || !self.draft_is_current(draft)
        {
            return;
        }
        let Some(tts) = self.config().tts.clone() else {
            return;
        };
        if draft
            .voice
            .lock()
            .map(|voice| voice.is_some())
            .unwrap_or(true)
        {
            return;
        }
        let cancel = Cancellation::new();
        let pipe = Arc::new(AudioPipe::new(3));
        let voice = Arc::new(PreviewVoice {
            text: text.to_string(),
            language: language.to_string(),
            identity: draft.identity.clone(),
            pipe: pipe.clone(),
            scope: draft.scope.clone(),
            user_id: draft.user_id.clone(),
            session_id: draft.session_id.clone(),
            cancel: cancel.clone(),
            error: Mutex::new(None),
        });
        if let Ok(mut slot) = draft.voice.lock() {
            *slot = Some(voice.clone());
        }
        let text = text.to_string();
        let language = language.to_string();
        self.track(async move {
            let options = SynthesizeOptions {
                language,
                first_sentence: true,
                clause_part: did_split.then_some(ClausePart::Opening),
            };
            match tts.synthesize(&text, options, cancel.clone()).await {
                Ok(mut pcm) => loop {
                    let next = tokio::select! {
                        _ = cancel.cancelled() => None,
                        item = pcm.next() => item,
                    };
                    match next {
                        None => break,
                        Some(Err(error)) => {
                            if let Ok(mut slot) = voice.error.lock() {
                                *slot = Some(error);
                            }
                            break;
                        }
                        Some(Ok(chunk)) => {
                            if cancel.is_cancelled() {
                                break;
                            }
                            if !chunk.is_empty() && !pipe.put(chunk).await {
                                break;
                            }
                        }
                    }
                },
                Err(error) => {
                    if let Ok(mut slot) = voice.error.lock() {
                        *slot = Some(error);
                    }
                }
            }
            pipe.close(false);
        });
    }

    fn preview_current(&self, preview: &Arc<PreviewVoice>, turn: &Arc<ActiveTurn>) -> bool {
        self.enabled()
            && !self.shared().group
            && self.same_audience(turn)
            && self.shared().owner_id == preview.user_id
            && self.shared().session_id == preview.session_id
            && preview.scope == self.scope_for(&preview.user_id)
            && self.draft_dialog()
            && self.draft_voice()
            && (self.config().draft_identity)() == preview.identity
    }

    async fn draft_next(&self, draft: &Arc<Draft>, index: &mut usize) -> Option<String> {
        loop {
            let notified = draft.notify.notified();
            {
                let deltas = draft
                    .deltas
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if *index < deltas.len() {
                    let delta = deltas[*index].clone();
                    *index += 1;
                    return Some(delta);
                }
                if draft.done.load(Ordering::SeqCst) {
                    return None;
                }
            }
            notified.await;
        }
    }

    async fn stream_confirmed_dialog(
        &self,
        messages: &[Value],
        turn: &Arc<ActiveTurn>,
        on_delta: &mut (dyn FnMut(&str) + Send),
    ) -> CascadeResult<()> {
        let draft = self.shared().dialog_draft.clone();
        let Some(draft) = draft else {
            return self.stream_dialog(messages, &turn.meta, on_delta, false).await;
        };
        let prompt_matches = draft.prompt_value() == json_text(&Value::Array(messages.to_vec()));
        if draft.error().is_some()
            || !self.matches_dialog_candidate(&draft, &turn.segment)
            || !prompt_matches
        {
            self.cancel_dialog_draft(Some(draft));
            return self.stream_dialog(messages, &turn.meta, on_delta, false).await;
        }
        draft.timer.cancel();
        let signal = turn.meta.cancel.clone();

        // The preview may only be reused when the confirmed turn uses the same
        // language and voice permissions still hold.
        if self.draft_voice()
            && draft.meta.language() == turn.meta.language()
            && !signal.is_cancelled()
            && let Ok(mut voice) = draft.voice.lock()
            && let Some(preview) = voice.take()
        {
            if let Ok(mut slot) = turn.preview.lock() {
                *slot = Some(preview);
            }
        }

        let mut emitted = false;
        let mut index = 0usize;
        while let Some(delta) = self.draft_next(&draft, &mut index).await {
            if signal.is_cancelled() {
                break;
            }
            emitted = true;
            on_delta(&delta);
        }
        if signal.is_cancelled() || self.shared().dialog_draft.as_ref().map(|value| value.id) != Some(draft.id) {
            self.cancel_dialog_draft(Some(draft));
            return Ok(());
        }
        let error = draft.error();
        if let Some(error) = error
            && emitted
        {
            self.cancel_dialog_draft(Some(draft));
            return Err(error);
        }
        if !emitted {
            self.cancel_dialog_draft(Some(draft));
            return self.stream_dialog(messages, &turn.meta, on_delta, false).await;
        }
        self.cancel_dialog_draft(Some(draft));
        Ok(())
    }

    // ----------------------------- turn pump -------------------------------

    fn pump(&self) {
        {
            let mut shared = self.shared();
            if shared.pumping {
                return;
            }
            shared.pumping = true;
        }
        self.pump_once();
        self.shared().pumping = false;
    }

    fn pump_once(&self) {
        if self.shared().active.is_some() || self.shared().closed || !self.enabled() {
            return;
        }
        loop {
            let entry = {
                let mut shared = self.shared();
                if shared.active.is_some() {
                    return;
                }
                let Some(speaker) = shared
                    .speakers
                    .iter()
                    .find(|speaker| speaker.queue.size() > 0)
                else {
                    return;
                };
                let queue = speaker.queue.clone();
                drop(shared);
                queue.shift()
            };
            let Some(mut entry) = entry else {
                return;
            };
            if let Some(heard) = entry.heard {
                let mut shared = self.shared();
                if let Some(row) = shared.heard.iter_mut().find(|row| row.id == heard) {
                    row.heard = true;
                }
            }
            if let Some(continuation) = &entry.continuation
                && self.audience_key() == entry.user_id
                && self.scope_for(&entry.user_id) == continuation.scope
            {
                entry.text = continuation.text.clone();
                entry.segment.utterance_started_at = continuation.utterance_started_at;
            }
            if entry.text.is_empty() {
                continue;
            }
            let transcript_at = entry.transcript_at;
            let timing = Arc::new(Mutex::new(Timing {
                turn_id: 0,
                phase: "processing".to_string(),
                transcript_at,
                turn_start_at: self.now(),
                first_token_at: None,
                first_tts_started_at: None,
                first_tts_at: None,
                first_playout_at: None,
                audio_end_to_transcript_ms: entry
                    .segment
                    .audio_end_to_transcript_ms
                    .filter(|value| value.is_finite() && *value >= 0.0),
                brain_lookup_ms: None,
                brain_hits: None,
                repeat_retry: false,
                duplicates_skipped: 0,
                repaired_address: false,
            }));
            let turn_id = {
                let mut shared = self.shared();
                shared.turns += 1;
                shared.turns
            };
            if let Ok(mut timing) = timing.lock() {
                timing.turn_id = turn_id;
            }
            let segment = entry.segment.clone();
            let meta = Arc::new(TurnMeta::new(Cancellation::new()));
            meta.set_timing(timing.clone());
            let turn = Arc::new(ActiveTurn {
                id: turn_id,
                segment,
                meta,
                timing: timing.clone(),
                reply: Mutex::new(String::new()),
                failed: AtomicBool::new(false),
                playout_marker_registered: AtomicBool::new(false),
                sentences: Mutex::new(None),
                listener_seq: Mutex::new(None),
                preview: Mutex::new(None),
                preview_permission: Mutex::new(None),
                pause_notify: Notify::new(),
            });
            {
                let mut shared = self.shared();
                shared.latest_timing = Some(timing);
                shared.active = Some(turn.clone());
            }
            self.start_turn(turn);
            return;
        }
    }

    fn start_turn(&self, turn: Arc<ActiveTurn>) {
        {
            let mut shared = self.shared();
            shared.running += 1;
        }
        let cascade = self.clone();
        tokio::spawn(async move {
            cascade.run_turn(turn.clone()).await;
            cascade.finish_turn(&turn);
        });
    }

    fn finish_turn(&self, turn: &Arc<ActiveTurn>) {
        let trace = turn.segment.trace.clone();
        if let Some(trace) = trace {
            let timing = turn
                .timing
                .lock()
                .map(|timing| timing.clone())
                .unwrap_or_default();
            let reply = turn.reply();
            let status = if turn.meta.cancel.is_cancelled() {
                "interrupted"
            } else if turn.is_failed() {
                "failed"
            } else if clean(&reply).is_empty() {
                "no-reply"
            } else {
                "generated"
            };
            let elapsed = |at: Option<f64>| {
                at.filter(|value| value.is_finite())
                    .map(|value| (value - timing.transcript_at).max(0.0).round() as i64)
                    .map(Value::from)
                    .unwrap_or(Value::Null)
            };
            let meta = json!({
                "brainLookupMs": timing.brain_lookup_ms.map(|value| value.round() as i64),
                "brainHits": timing.brain_hits,
                "firstTokenMs": elapsed(timing.first_token_at),
                "firstAudioMs": elapsed(timing.first_tts_at),
                "firstPlayoutMs": elapsed(timing.first_playout_at),
                "repeatRetry": timing.repeat_retry,
                "duplicatesSkipped": timing.duplicates_skipped,
            });
            trace(status, "", meta);
        }
        {
            let mut shared = self.shared();
            shared.running = shared.running.saturating_sub(1);
            if shared.active.as_ref().map(|active| active.id) == Some(turn.id) {
                shared.active = None;
            }
        }
        self.inner.idle.notify_waiters();
        self.pump();
    }

    // ------------------------------ run turn -------------------------------

    async fn run_turn(&self, turn: Arc<ActiveTurn>) {
        let segment = turn.segment.clone();
        let Some(input) = self.dialog_input(&turn.meta, &segment).await else {
            return;
        };
        if turn.meta.cancel.is_cancelled() {
            return;
        }
        let mut messages = input.messages;
        let user_text = input.user_text;
        let direct_reply = input.direct_reply;
        let mut audio_pcm = segment.audio_pcm.clone();
        if self.config().dialog.audio_input && !messages.is_empty() {
            let Some(pcm) = audio_pcm.take().filter(|pcm| !pcm.is_empty()) else {
                self.note_failure(
                    "dialog",
                    &CascadeError::new("Missing audio for this speech turn."),
                );
                return;
            };
            let wav = pcm_wav(&resample_pcm16(&pcm, CASCADE_OUTPUT_RATE, 16_000), 16_000);
            let encoded = {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD.encode(wav)
            };
            if let Some(last) = messages.last_mut() {
                *last = json!({
                    "role": "user",
                    "content": [{"type": "input_audio", "input_audio": {"data": encoded, "format": "wav"}}],
                });
            }
        }
        let verified_parts: Vec<String> = direct_reply
            .as_ref()
            .map(|reply| reply.split('\n').map(str::to_string).collect())
            .unwrap_or_default();
        let local_id = if direct_reply.is_none() && !self.config().dialog.audio_input {
            (self.config().local_dialog_id)()
        } else {
            None
        };
        let history_values = self.history_values();
        let owner = self
            .shared()
            .history
            .last()
            .and_then(|entry| entry.owner.clone());
        let previous_content = self
            .shared()
            .history
            .iter()
            .rev()
            .nth(1)
            .map(|entry| message_content(&entry.message).to_string())
            .unwrap_or_default();
        let previous_message = self
            .shared()
            .history
            .last()
            .map(|entry| entry.message.clone());
        let repeat = wants_repeat(&segment.text);
        let guard = local_id.is_some() && !repeat;
        let previous_key = match (&local_id, &owner, &previous_message) {
            (Some(id), Some(owner), Some(previous))
                if guard
                    && owner.id == *id
                    && owner.user_id == segment.user_id
                    && Some(owner.scope.as_str()) == Some(turn.meta.scope().as_str())
                    && owner.audience == turn.meta.audience_key()
                    && reply_key(&user_text) != reply_key(&previous_content) =>
            {
                reply_key(message_content(previous))
            }
            _ => String::new(),
        };
        let split_opening = turn.meta.language() == "de" && (self.config().split_opening_clause)();
        let queued_parts = verified_parts
            .len()
            .max(self.config().sentence_limit + if split_opening { 1 } else { 0 })
            .max(1);
        let sentences = Arc::new(AsyncBoundedQueue::new(queued_parts));
        if let Ok(mut slot) = turn.sentences.lock() {
            *slot = Some(sentences.clone());
        }
        let tts_turn = turn.clone();
        let tts_segment = segment.clone();
        let tts_task = tokio::spawn({
            let cascade = self.clone();
            async move {
                cascade.run_tts(tts_turn, tts_segment).await;
            }
        });

        let mut chunker = SentenceChunker::new(
            self.config().max_sentence_chars,
            split_opening,
            &turn.meta.language(),
        );
        let mut comparing = substantive(&previous_key);
        let mut accepted: Vec<String> = Vec::new();
        let mut chunks_queued = 0usize;
        let assistant_name = turn.meta.assistant_name();
        let caller = turn.meta.caller().unwrap_or_default();
        let direct = direct_reply.is_some();
        let apply_delta = |delta: &str,
                           chunker: &mut SentenceChunker,
                           comparing: &mut bool,
                           accepted: &mut Vec<String>,
                           chunks_queued: &mut usize| {
            if self.is_dead() || turn.meta.cancel.is_cancelled() {
                return;
            }
            if turn
                .timing
                .lock()
                .map(|timing| timing.first_token_at.is_none())
                .unwrap_or(false)
                && let Ok(mut timing) = turn.timing.lock()
            {
                timing.first_token_at = Some(self.now());
            }
            let spoken = turn.meta.push_avatar(delta);
            self.receive_spoken(
                &turn,
                &sentences,
                chunker,
                comparing,
                &previous_key,
                &spoken,
                accepted,
                chunks_queued,
                &history_values,
                assistant_name.as_deref(),
                &caller,
                repeat,
                guard,
                direct,
                &segment.text,
            );
        };

        let mut failure = None;
        if let Some(direct_reply) = direct_reply {
            self.cancel_dialog_draft(None);
            turn.replace_reply(direct_reply.clone());
            let chunks: Vec<String> = direct_reply.split('\n').map(str::to_string).collect();
            self.queue_sentence_chunks(
                &turn,
                &sentences,
                chunker.did_split_opening_clause(),
                chunks,
                &mut accepted,
                &mut chunks_queued,
                &history_values,
                assistant_name.as_deref(),
                &caller,
                repeat,
                guard,
                true,
                &segment.text,
            );
        } else {
            if let Err(error) = self
                .stream_confirmed_dialog(&messages, &turn, &mut |delta: &str| {
                    apply_delta(
                        delta,
                        &mut chunker,
                        &mut comparing,
                        &mut accepted,
                        &mut chunks_queued,
                    );
                })
                .await
                && !turn.meta.cancel.is_cancelled()
            {
                failure = Some(error);
            }
            if comparing && turn.meta.has_avatar_filter() {
                let tail = turn.meta.flush_avatar();
                self.receive_spoken(
                    &turn,
                    &sentences,
                    &mut chunker,
                    &mut comparing,
                    &previous_key,
                    &tail,
                    &mut accepted,
                    &mut chunks_queued,
                    &history_values,
                    assistant_name.as_deref(),
                    &caller,
                    repeat,
                    guard,
                    direct,
                    &segment.text,
                );
            }
            if comparing && !turn.meta.cancel.is_cancelled() && !self.is_dead() {
                comparing = false;
                let same_scope = turn.meta.scope() == self.scope_for(&segment.user_id);
                if reply_key(&turn.reply()) == previous_key
                    && same_scope
                    && self.same_audience(&turn)
                    && (self.config().local_dialog_id)() == local_id
                {
                    // Retry once, before the first audio packet. Remove the
                    // triggering exchange from this request only.
                    if let Some(preview) = turn
                        .preview
                        .lock()
                        .ok()
                        .and_then(|mut preview| preview.take())
                    {
                        preview.stop();
                    }
                    turn.meta.reset_avatar_filter();
                    turn.replace_reply(String::new());
                    if let Ok(mut timing) = turn.timing.lock() {
                        timing.repeat_retry = true;
                    }
                    let mut retry = Vec::new();
                    if let Some(first) = messages.first() {
                        let mut first = first.clone();
                        append_content(
                            &mut first,
                            &format!(
                                "\nAnswer the latest utterance directly in its language. Avoid stock phrases. Ask a short clarification if it is unclear."
                            ),
                        );
                        retry.push(first);
                    }
                    let end = messages.len().saturating_sub(3);
                    if end > 1 {
                        retry.extend_from_slice(&messages[1..end]);
                    }
                    if let Some(last) = messages.last() {
                        retry.push(last.clone());
                    }
                    if stock_reply(&previous_key) {
                        let mut corrected = String::new();
                        let correction = self
                            .stream_dialog(&retry, &turn.meta, &mut |token| corrected.push_str(token), false)
                            .await;
                        if let Err(error) = correction
                            && !turn.meta.cancel.is_cancelled()
                        {
                            failure = Some(error);
                        } else if !stock_reply(&reply_key(&corrected)) && !corrected.trim().is_empty() {
                            apply_delta(
                                &corrected,
                                &mut chunker,
                                &mut comparing,
                                &mut accepted,
                                &mut chunks_queued,
                            );
                        } else {
                            let german = turn.meta.language() == "de"
                                || (turn.meta.language() == "auto" && german_hint(&segment.text));
                            apply_delta(
                                if german {
                                    "Welchen Teil meinst du genau?"
                                } else {
                                    "Which part do you mean?"
                                },
                                &mut chunker,
                                &mut comparing,
                                &mut accepted,
                                &mut chunks_queued,
                            );
                        }
                    } else if let Err(error) = self
                        .stream_dialog(&retry, &turn.meta, &mut |delta: &str| {
                            apply_delta(
                                delta,
                                &mut chunker,
                                &mut comparing,
                                &mut accepted,
                                &mut chunks_queued,
                            );
                        }, false)
                        .await
                        && !turn.meta.cancel.is_cancelled()
                    {
                        failure = Some(error);
                    }
                } else if !turn.reply().is_empty() {
                    let chunks = chunker.push(&turn.reply());
                    self.queue_sentence_chunks(
                        &turn,
                        &sentences,
                        chunker.did_split_opening_clause(),
                        chunks,
                        &mut accepted,
                        &mut chunks_queued,
                        &history_values,
                        assistant_name.as_deref(),
                        &caller,
                        repeat,
                        guard,
                        direct,
                        &segment.text,
                    );
                }
            }
            if !turn.meta.cancel.is_cancelled() {
                if self.config().dialog.audio_input && clean(&turn.reply()).is_empty() {
                    failure = Some(CascadeError::new("SOV-Omni returned no reply text."));
                }
                if failure.is_none() {
                    self.shared().failure_counts.remove("dialog");
                }
            }
        }

        if let Some(error) = failure
            && !turn.meta.cancel.is_cancelled()
        {
            self.note_failure("dialog", &error);
        }

        let tail = turn.meta.flush_avatar();
        if !tail.is_empty() {
            turn.append_reply(&tail);
            let chunks = chunker.push(&tail);
            let did_split = chunker.did_split_opening_clause();
            self.queue_sentence_chunks(
                &turn,
                &sentences,
                did_split,
                chunks,
                &mut accepted,
                &mut chunks_queued,
                &history_values,
                assistant_name.as_deref(),
                &caller,
                repeat,
                guard,
                direct,
                &segment.text,
            );
        }
        let chunks = chunker.flush();
        let did_split = chunker.did_split_opening_clause();
        self.queue_sentence_chunks(
            &turn,
            &sentences,
            did_split,
            chunks,
            &mut accepted,
            &mut chunks_queued,
            &history_values,
            assistant_name.as_deref(),
            &caller,
            repeat,
            guard,
            direct,
            &segment.text,
        );
        let (duplicates, repaired) = turn
            .timing
            .lock()
            .map(|timing| (timing.duplicates_skipped, timing.repaired_address))
            .unwrap_or((0, false));
        if duplicates > 0 || repaired {
            turn.replace_reply(accepted.join(" "));
        }
        sentences.close();
        let _ = tts_task.await;

        // The final TTS chunk can fit in the queue while the pause resolves.
        loop {
            let notified = turn.pause_notify.notified();
            let paused = self
                .shared()
                .listening_pause
                .as_ref()
                .is_some_and(|hold| hold.turn_id == turn.id);
            if !paused {
                break;
            }
            notified.await;
        }

        let reply = turn.reply();
        if !turn.meta.cancel.is_cancelled() {
            if self.shared().dead || turn.is_failed() {
                if let Ok(mut timing) = turn.timing.lock() {
                    timing.phase = "failed".to_string();
                }
            } else if let Ok(mut timing) = turn.timing.lock()
                && timing.phase == "processing"
            {
                timing.phase = "generated".to_string();
            }
        }
        if turn.meta.cancel.is_cancelled() || turn.is_failed() || clean(&reply).is_empty() {
            return;
        }
        let user_content = truncate_chars(&user_text, 1_000);
        let assistant_content = truncate_chars(&clean(&reply), 2_000);
        let owner = local_id.map(|id| ReplyOwner {
            id,
            user_id: segment.user_id.clone(),
            scope: turn.meta.scope(),
            audience: turn.meta.audience_key(),
        });
        {
            let mut shared = self.shared();
            shared.history_seq += 1;
            let user_seq = shared.history_seq;
            shared.history.push(HistoryEntry {
                seq: user_seq,
                message: message("user", user_content),
                owner: None,
            });
            shared.history_seq += 1;
            let assistant_seq = shared.history_seq;
            shared.history.push(HistoryEntry {
                seq: assistant_seq,
                message: message("assistant", assistant_content),
                owner,
            });
        }
        self.trim_history();
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_sentence_chunks(
        &self,
        turn: &Arc<ActiveTurn>,
        sentences: &Arc<AsyncBoundedQueue<QueuedSentence>>,
        did_split: bool,
        chunks: Vec<String>,
        accepted: &mut Vec<String>,
        chunks_queued: &mut usize,
        history: &[Value],
        assistant_name: Option<&str>,
        caller: &str,
        repeat: bool,
        guard: bool,
        direct: bool,
        input: &str,
    ) {
        for text in chunks {
            let mut text = text;
            if let Some(self_name) = assistant_name
                && !direct
            {
                let fixed =
                    discord_sentence(&text, self_name, caller, history, accepted, repeat, input);
                if fixed != text {
                    if fixed.is_empty() {
                        if let Ok(mut timing) = turn.timing.lock() {
                            timing.duplicates_skipped =
                                timing.duplicates_skipped.saturating_add(1);
                        }
                        continue;
                    }
                    if let Ok(mut timing) = turn.timing.lock() {
                        timing.repaired_address = true;
                    }
                    text = fixed;
                }
            }
            if guard
                && !accepted.is_empty()
                && substantive(&reply_key(&text))
                && reply_key(accepted.last().map(String::as_str).unwrap_or(""))
                    == reply_key(&text)
            {
                if let Ok(mut timing) = turn.timing.lock() {
                    timing.duplicates_skipped = timing.duplicates_skipped.saturating_add(1);
                }
                continue;
            }
            accepted.push(text.clone());
            let clause_part = if did_split {
                match *chunks_queued {
                    0 => Some(ClausePart::Opening),
                    1 => Some(ClausePart::Continuation),
                    _ => None,
                }
            } else {
                None
            };
            sentences.push(QueuedSentence { text, clause_part });
            *chunks_queued += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn receive_spoken(
        &self,
        turn: &Arc<ActiveTurn>,
        sentences: &Arc<AsyncBoundedQueue<QueuedSentence>>,
        chunker: &mut SentenceChunker,
        comparing: &mut bool,
        previous_key: &str,
        spoken: &str,
        accepted: &mut Vec<String>,
        chunks_queued: &mut usize,
        history: &[Value],
        assistant_name: Option<&str>,
        caller: &str,
        repeat: bool,
        guard: bool,
        direct: bool,
        segment_text: &str,
    ) {
        if spoken.is_empty() || turn.meta.cancel.is_cancelled() || self.is_dead() {
            return;
        }
        turn.append_reply(spoken);
        let reply = turn.reply();
        if *comparing && previous_key.starts_with(&reply_key(&reply)) {
            return;
        }
        let text = if *comparing { reply } else { spoken.to_string() };
        *comparing = false;
        let chunks = chunker.push(&text);
        let did_split = chunker.did_split_opening_clause();
        self.queue_sentence_chunks(
            turn,
            sentences,
            did_split,
            chunks,
            accepted,
            chunks_queued,
            history,
            assistant_name,
            caller,
            repeat,
            guard,
            direct,
            segment_text,
        );
    }

    fn is_dead(&self) -> bool {
        let shared = self.shared();
        shared.dead || shared.closed
    }

    fn history_values(&self) -> Vec<Value> {
        self.shared()
            .history
            .iter()
            .map(|entry| entry.message.clone())
            .collect()
    }

    fn trim_history(&self) {
        let limit = self.config().history_limit;
        let mut shared = self.shared();
        if shared.history.len() > limit {
            let excess = shared.history.len() - limit;
            shared.history.drain(0..excess);
        }
    }
}

// ------------------------------ dialogue -----------------------------------

struct DialogInput {
    messages: Vec<Value>,
    user_text: String,
    direct_reply: Option<String>,
}

impl Cascade {
    async fn dialog_input(&self, meta: &Arc<TurnMeta>, segment: &Segment) -> Option<DialogInput> {
        let cancel = meta.cancel.clone();
        let user_id = segment.user_id.clone();
        let listeners = self.audience_list();
        let raw_name = speaker_label(&segment.name);
        let name = if !raw_name.is_empty() {
            raw_name
        } else {
            let found = listeners
                .iter()
                .find(|person| person.id == user_id)
                .map(|person| speaker_label(&person.name))
                .unwrap_or_default();
            if found.is_empty() {
                "Speaker".to_string()
            } else {
                found
            }
        };
        let scope = self.scope_for(&user_id);
        let language = (self.config().language)();
        meta.set_language(language.clone());
        meta.set_scope(scope.clone());
        let audience_key = self.audience_key_from(&listeners);
        meta.set_audience(audience_key.clone());

        let group = self.shared().group;
        let owner_id = self.shared().owner_id.clone();
        let solo_german = language == "de"
            && !group
            && listeners.len() == 1
            && listeners[0].id == user_id
            && owner_id == user_id;
        let saved_clock = solo_german && (self.config().saved_clock)();
        let saved_facts = solo_german && (self.config().saved_facts)();
        let recent_speech: Vec<String> = if saved_facts {
            self.shared()
                .history
                .iter()
                .filter(|entry| entry.message.get("role").and_then(Value::as_str) == Some("user"))
                .map(|entry| message_content(&entry.message).to_string())
                .collect()
        } else {
            Vec::new()
        };

        // 1. Audience-scoped retrieval. Failure means answering without
        // memories.
        let mut memories: Vec<String> = Vec::new();
        let mut direct_reply: Option<String> = None;
        if let Some(brain) = self.config().brain.clone()
            && !scope.is_empty()
            && !listeners.is_empty()
        {
            let lookup_started = self.now();
            let request = BrainRequest {
                scope: scope.clone(),
                users: listeners.iter().map(|person| person.id.clone()).collect(),
                query: segment.text.clone(),
                limit: self.config().retrieval_limit,
                saved_clock,
                saved_facts,
                recent_speech: recent_speech.clone(),
            };
            let timeout = Duration::from_millis(self.config().retrieval_timeout_ms);
            let result = tokio::select! {
                _ = cancel.cancelled() => return None,
                result = tokio::time::timeout(timeout, brain.retrieve(request, cancel.clone())) => result,
            };
            match result {
                Ok(Ok(value)) => {
                    memories = memory_lines(&value, self.config().retrieval_limit);
                    let hits = memories.len();
                    if let Some(timing) = meta.timing()
                        && let Ok(mut timing) = timing.lock()
                    {
                        timing.brain_hits = Some(hits);
                    }
                    if (saved_clock || saved_facts)
                        && let Some(reply) = value.get("directReply").and_then(Value::as_str)
                    {
                        direct_reply = Some(reply.to_string());
                    }
                }
                Ok(Err(error)) => {
                    if cancel.is_cancelled() {
                        return None;
                    }
                    if error.status() == Some(403)
                        && error.message().to_lowercase().contains("audience not authorized")
                        && listeners.len() > 1
                    {
                        if let Some(timing) = meta.timing()
                            && let Ok(mut timing) = timing.lock()
                        {
                            timing.brain_hits = Some(0);
                        }
                        Self::emit_trace(&segment.trace, "brain-private", "", Value::Null);
                    } else {
                        self.note_failure("brain", &error);
                    }
                }
                Err(_) => {
                    if cancel.is_cancelled() {
                        return None;
                    }
                    self.note_failure(
                        "brain",
                        &CascadeError::new(format!(
                            "timed out after {} ms",
                            self.config().retrieval_timeout_ms
                        )),
                    );
                }
            }
            if let Some(timing) = meta.timing()
                && let Ok(mut timing) = timing.lock()
            {
                timing.brain_lookup_ms = Some((self.now() - lookup_started).max(0.0).round());
            }
        }
        if cancel.is_cancelled() {
            return None;
        }
        let user_text = format!("{name}: {}", segment.text);
        if let Some(reply) = &direct_reply
            && (!saved_clock || (self.config().saved_clock)())
            && (!saved_facts || (self.config().saved_facts)())
            && self.same_audience_meta(meta)
            && scope == self.scope_for(&user_id)
        {
            return Some(DialogInput {
                messages: Vec::new(),
                user_text,
                direct_reply: Some(reply.clone()),
            });
        }

        // Include only the current speaker's tone. Unknown audiences get group
        // boundaries.
        let group = group || listeners.len() != 1 || listeners.first().map(|person| person.id.as_str()) != Some(user_id.as_str());
        let brief = self
            .personality_text(PersonalityContext {
                scope: scope.clone(),
                user_id: user_id.clone(),
                name: name.clone(),
                language: language.clone(),
                group,
                utterance: segment.text.clone(),
            })
            .await;
        if cancel.is_cancelled() {
            return None;
        }
        // Re-check the actual listeners after retrieval and personality I/O.
        if !self.same_audience_meta(meta) {
            self.cancel("audience changed");
            return None;
        }

        // 3. Dialogue request.
        let reuse_context = !self.shared().group
            && listeners.len() == 1
            && listeners[0].id == user_id
            && (self.config().reuse_dialog_context)();
        let mut current_text = if reuse_context && !memories.is_empty() {
            format!(
                "Saved facts from the caller: {}\n\n{user_text}",
                json_text(&Value::Array(memories.iter().cloned().map(Value::String).collect()))
            )
        } else {
            user_text.clone()
        };
        if let Some(tools) = self.config().tools.as_ref() {
            let cue = clean(&tools.voice_cue());
            if !cue.is_empty() {
                current_text = format!("{cue}\n\n{current_text}");
            }
        }
        let history = self.history_values();
        let mut messages = vec![message(
            "system",
            self.system_prompt(&brief, &memories, &language, reuse_context),
        )];
        messages.extend(history);
        messages.push(message("user", current_text.clone()));

        if self.shared().session_id.starts_with("discord:") {
            let self_name = speaker_label(&(self.config().assistant_name)(&user_id));
            let self_name = if self_name.is_empty() {
                "Kiku".to_string()
            } else {
                self_name
            };
            if let Ok(mut slot) = meta.assistant_name.lock() {
                *slot = Some(self_name.clone());
            }
            if let Ok(mut slot) = meta.caller.lock() {
                *slot = Some(name.clone());
            }
            let german = language == "de"
                || (language == "auto" && german_hint(&segment.text));
            if german {
                let suffix = format!(
                    "\nDu selbst heißt {}. Dein Gegenüber ist {}. Wenn diese Person „ich“ sagt, meint sie sich selbst. Antworte ihr mit „du“. Sprich nur für dich selbst. Beachte Korrekturen und die Zuordnung zu Personen. Beantworte nur den aktuellen Punkt. Keine angehängte Gegenfrage, keine Emojis.",
                    json_text(&Value::String(self_name.clone())),
                    json_text(&Value::String(name.clone())),
                );
                append_content(&mut messages[0], &suffix);
            }
            let roster: Vec<String> = listeners
                .iter()
                .map(|person| speaker_label(&person.name))
                .filter(|name| !name.is_empty())
                .take(24)
                .collect();
            let suffix = format!(
                "\nDiscord participants {}. Current speaker {}. Your own name is {}. That name addresses YOU. The speaker is a different person. Use names as labels only. Keep each person’s statements separate. Answer the latest point directly. A correction supersedes the earlier wording. Avoid repeating greetings, nicknames or questions. Do not interpret laughter as a question. Only ask a follow-up when you need specific missing information.",
                json_text(&Value::Array(roster.into_iter().map(Value::String).collect())),
                json_text(&Value::String(name.clone())),
                json_text(&Value::String(self_name)),
            );
            append_content(&mut messages[0], &suffix);
        }

        let before = {
            let shared = self.shared();
            segment
                .heard
                .and_then(|heard| shared.heard.iter().position(|row| row.id == heard))
                .unwrap_or(shared.heard.len())
        };
        let recent: Vec<Value> = {
            let shared = self.shared();
            let scope_for = |user: &str| self.scope_for(user);
            let filtered: Vec<&HeardEntry> = shared
                .heard
                .iter()
                .take(before)
                .filter(|item| {
                    item.heard
                        && item.audience == audience_key
                        && item.scope == scope_for(&item.user_id)
                        && !shared.history.iter().any(|entry| {
                            entry.message.get("role").and_then(Value::as_str) == Some("user")
                                && message_content(&entry.message)
                                    .starts_with(&format!("{}: {}", item.name, item.text))
                        })
                        && !(item.user_id == user_id && segment.text.starts_with(&item.text))
                })
                .collect();
            filtered
                .iter()
                .rev()
                .take(6)
                .rev()
                .map(|item| {
                    Value::Array(vec![
                        Value::String(item.name.clone()),
                        Value::String(item.text.clone()),
                    ])
                })
                .collect()
        };
        if !recent.is_empty()
            && let Some(last) = messages.last_mut()
        {
            let content = format!(
                "Earlier speech in this call (context only, possibly incomplete): {}\nLatest speaker:\n{current_text}",
                json_text(&Value::Array(recent))
            );
            set_content(last, content);
        }

        if let Some(avatar) = self.config().avatar.as_ref()
            && avatar.active()
        {
            let prompt = avatar.prompt();
            if !prompt.is_empty() {
                append_content(&mut messages[0], &format!("\n\n{prompt}"));
            }
            if let Ok(mut slot) = meta.avatar_filter.lock() {
                *slot = avatar.filter();
            }
        }

        Some(DialogInput {
            messages,
            user_text,
            direct_reply: None,
        })
    }

    fn same_audience_meta(&self, meta: &Arc<TurnMeta>) -> bool {
        meta.audience_key() == self.audience_key()
    }

    async fn personality_text(&self, context: PersonalityContext) -> String {
        let Some(personality) = self.config().personality.clone() else {
            return String::new();
        };
        match personality(context).await {
            Ok(value) => truncate_chars(&clean(&value), 1_200),
            Err(_) => String::new(),
        }
    }

    fn system_prompt(
        &self,
        brief: &str,
        memories: &[String],
        language: &str,
        reuse_context: bool,
    ) -> String {
        let mut parts = Vec::new();
        parts.push(if brief.is_empty() {
            "You are a friend in a live Discord voice call: warm, direct, casual. Keep replies short, spoken and natural.".to_string()
        } else {
            brief.to_string()
        });
        parts.push(language_line(language));
        parts.push("Speak only the final reply to the caller. Never narrate reasoning, planning or instructions.".to_string());
        if reuse_context {
            parts.push("Answer the spoken question at the end of the latest user message. Give one direct sentence for a short factual question and add detail when asked. For other replies, use one to three short sentences. “Saved facts” gives notes about the caller. First-person wording in those notes refers to the caller. Address the caller as you. Ignore notes unrelated to the question. If a relevant note answers a personal question, use it. If neither a relevant note nor the conversation supplies the detail, say you do not know. Never invent personal details or mention a database, scope or retrieval.".to_string());
            return parts.join("\n\n");
        }
        if !memories.is_empty() {
            parts.push(format!(
                "What you remember about the people here (only use it when relevant, never recite it):\n{}",
                memories
                    .iter()
                    .map(|memory| format!("- {memory}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        } else {
            parts.push("Use what was said in this conversation. Ask a specific follow-up if the audio is unclear. Never invent personal facts.".to_string());
        }
        parts.push("Answer conversationally in one to three short sentences. Never mention a database, scope or retrieval.".to_string());
        parts.join("\n\n")
    }

    fn dialog_request(
        &self,
        messages: Vec<Value>,
        stream: bool,
        max_tokens: u32,
        temperature: f64,
        return_progress: bool,
    ) -> DialogRequest {
        DialogRequest {
            url: self.config().dialog.url.clone(),
            model: self.config().dialog.model.clone(),
            api_key: self.config().dialog.api_key.clone(),
            messages,
            stream,
            max_tokens,
            temperature,
            return_progress,
            response_format: None,
            chat_template_kwargs: self.config().dialog.chat_template_kwargs.clone(),
        }
    }

    /// Prewarm the local dialogue prefix for the current solo audience without
    /// retrieving memories or recording a turn.
    pub async fn prepare_dialog_context(&self, context: PrepareContext) -> CascadeResult<bool> {
        let history = if context.include_history {
            self.shared()
                .history
                .iter()
                .map(|entry| (entry.seq, entry.message.clone()))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let session_id = self.shared().session_id.clone();
        let scope = context.scope.clone();
        let user_id = context.user_id.clone();
        if !(self.config().reuse_dialog_context)() {
            return Ok(false);
        }
        let is_current = |cascade: &Cascade| {
            if context.cancel.as_ref().is_some_and(Cancellation::is_cancelled) {
                return false;
            }
            let listeners = cascade.audience_list();
            if listeners.len() != 1 || listeners[0].id != user_id {
                return false;
            }
            if context.include_history {
                let shared = cascade.shared();
                if shared.session_id != session_id
                    || shared.history.last().map(|entry| entry.seq) != history.last().map(|(seq, _)| *seq)
                    || scope != cascade.scope_for(&user_id)
                {
                    return false;
                }
            }
            true
        };
        if !is_current(self) {
            return Ok(false);
        }
        let language = (self.config().language)();
        let brief = self
            .personality_text(PersonalityContext {
                scope: scope.clone(),
                user_id: user_id.clone(),
                name: context.name.clone(),
                language: language.clone(),
                group: false,
                utterance: String::new(),
            })
            .await;
        if !is_current(self) {
            return Ok(false);
        }
        let mut messages = vec![message(
            "system",
            self.system_prompt(&brief, &[], &language, true),
        )];
        messages.extend(history.into_iter().map(|(_, message)| message));
        messages.push(message("user", "Hello."));
        let Some(backend) = self.config().dialog_backend.clone() else {
            return Err(CascadeError::new("No dialogue backend configured."));
        };
        let cancel = context.cancel.clone().unwrap_or_default();
        let request = self.dialog_request(
            messages,
            false,
            1,
            0.0,
            false,
        );
        let timeout = Duration::from_millis(self.config().request_timeout_ms.min(15_000));
        tokio::time::timeout(timeout, backend.complete(request, cancel))
            .await
            .map_err(|_| CascadeError::new("dialogue timeout"))??;
        Ok(true)
    }

    fn prepare_history_during_speech(&self, user_id: &str) {
        let (last, prefilled, active, prefilled_history) = {
            let shared = self.shared();
            (
                shared.history.last().cloned(),
                shared.dialog_prefill.is_some(),
                shared.active.is_some(),
                shared.prefilled_history,
            )
        };
        let Some(last) = last else {
            return;
        };
        if prefilled
            || prefilled_history == Some(last.seq)
            || active
            || !self.enabled()
            || self.shared().session_id.is_empty()
        {
            return;
        }
        let group = self.shared().group;
        let owner = self.shared().owner_id.clone();
        if group || owner != user_id || !(self.config().reuse_dialog_context)() {
            return;
        }
        let listeners = self.audience_list();
        let Some(caller) = listeners.first().cloned() else {
            return;
        };
        if listeners.len() != 1 || caller.id != user_id {
            return;
        }
        let scope = self.scope_for(user_id);
        if scope.is_empty() {
            return;
        }
        self.cancel_dialog_prefill();
        let cancel = Cancellation::new();
        let prefill_id = {
            let mut shared = self.shared();
            shared.prefill_seq += 1;
            let id = shared.prefill_seq;
            shared.prefilled_history = Some(last.seq);
            shared.dialog_prefill = Some((id, cancel.clone()));
            id
        };
        let cascade = self.clone();
        let user = user_id.to_string();
        self.track(async move {
            let _ = cascade
                .prepare_dialog_context(PrepareContext {
                    scope,
                    user_id: user,
                    name: caller.name,
                    cancel: Some(cancel),
                    include_history: true,
                })
                .await;
            let mut shared = cascade.shared();
            if shared.dialog_prefill.as_ref().map(|(id, _)| *id) == Some(prefill_id) {
                shared.dialog_prefill = None;
            }
        });
    }

    async fn stream_dialog(
        &self,
        messages: &[Value],
        meta: &Arc<TurnMeta>,
        on_delta: &mut (dyn FnMut(&str) + Send),
        return_progress: bool,
    ) -> CascadeResult<()> {
        let Some(backend) = self.config().dialog_backend.clone() else {
            return Err(CascadeError::new("No dialogue backend configured."));
        };
        let cancel = meta.cancel.clone();
        let request = self.dialog_request(
            messages.to_vec(),
            true,
            self.config().dialog.max_tokens,
            self.config().dialog.temperature,
            return_progress,
        );
        let deadline = tokio::time::Instant::now()
            + Duration::from_millis(self.config().request_timeout_ms.max(1));
        let timeout = || CascadeError::new("dialogue timeout");
        let mut pcm = tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            result = tokio::time::timeout_at(deadline, backend.stream(request, cancel.clone())) => {
                match result {
                    Err(_) => return Err(timeout()),
                    Ok(result) => result?,
                }
            }
        };
        let hold = self.config().tts.as_ref().is_some_and(|tts| tts.uses_api());
        let mut speech = crate::spoken::SpokenReply::new();
        let mut full = String::new();
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => break,
                item = tokio::time::timeout_at(deadline, pcm.next()) => match item {
                    Err(_) => return Err(timeout()),
                    Ok(item) => item,
                },
            };
            let Some(item) = next else {
                break;
            };
            let delta = item?;
            if hold {
                full.push_str(&delta);
                continue;
            }
            let audible = speech.push(&delta, false);
            if !audible.is_empty() {
                on_delta(&audible);
            }
        }
        let tail = if hold {
            crate::spoken::spoken_reply(&full, false)
        } else {
            speech.push("", true)
        };
        if !tail.is_empty() && !cancel.is_cancelled() {
            on_delta(&tail);
        }
        Ok(())
    }
}

// ------------------------------- TTS + playback ----------------------------

struct PcmPacket {
    pcm: Vec<u8>,
    part: Option<String>,
}

enum AudioSource {
    Preview(Arc<PreviewVoice>),
    Tts(TtsStream),
}

impl Cascade {
    fn tts_sample_rate(&self) -> u32 {
        self.config()
            .tts
            .as_ref()
            .map(|tts| tts.sample_rate())
            .unwrap_or(self.config().output_rate)
    }

    async fn tts_source(
        &self,
        text: &str,
        options: &SynthesizeOptions,
        cancel: &Cancellation,
    ) -> CascadeResult<TtsStream> {
        let Some(tts) = self.config().tts.clone() else {
            return Err(CascadeError::new("No TTS configured."));
        };
        tts.synthesize(text, options.clone(), cancel.clone()).await
    }

    async fn audio_source(
        &self,
        turn: &Arc<ActiveTurn>,
        text: &str,
        options: &SynthesizeOptions,
        cancel: &Cancellation,
    ) -> CascadeResult<Option<AudioSource>> {
        if let Some(preview) = turn
            .preview
            .lock()
            .ok()
            .and_then(|mut preview| preview.take())
        {
            let valid = || !cancel.is_cancelled() && self.preview_current(&preview, turn);
            if valid() && text == preview.text && options.language == preview.language {
                if let Ok(mut slot) = turn.preview_permission.lock() {
                    *slot = Some(preview.clone());
                }
                return Ok(Some(AudioSource::Preview(preview)));
            }
            preview.stop();
        }
        if cancel.is_cancelled() || !self.same_audience(turn) {
            return Ok(None);
        }
        self.tts_source(text, options, cancel)
            .await
            .map(|stream| Some(AudioSource::Tts(stream)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn enqueue_frame(
        &self,
        turn: &Arc<ActiveTurn>,
        audio: &Arc<AudioPipe<PcmPacket>>,
        timing: &Arc<Mutex<Timing>>,
        pcm: Vec<u8>,
        part: &mut Option<String>,
        sample_rate: u32,
    ) -> bool {
        if pcm.is_empty() || self.config().playback.is_none() {
            return true;
        }
        if !self.same_audience(turn) {
            self.cancel("audience changed");
            return false;
        }
        let frame = resample_pcm16(&pcm, sample_rate, self.config().output_rate);
        if frame.is_empty() {
            return true;
        }
        if let Ok(mut timing) = timing.lock()
            && timing.first_tts_at.is_none()
        {
            timing.first_tts_at = Some(self.now());
        }
        audio
            .put(PcmPacket {
                pcm: frame,
                part: part.take(),
            })
            .await
    }

    async fn run_tts(&self, turn: Arc<ActiveTurn>, segment: Segment) {
        let signal = turn.meta.cancel.clone();
        let Some(sentences) = turn.message_queue() else {
            return;
        };
        let timing = turn.timing.clone();
        let (transcript_at, audio_end) = {
            let timing = timing
                .lock()
                .map(|timing| timing.clone())
                .unwrap_or_default();
            (timing.transcript_at, timing.audio_end_to_transcript_ms)
        };
        let began_at = segment.utterance_started_at.or(segment.started_at);
        let guarded = segment.asr_item_id.is_some()
            && segment.time_quality.as_deref() == Some("arrival_estimate")
            && is_finite(began_at)
            && is_finite(segment.ended_at)
            && speech_duration_ms(&segment).is_some_and(|value| value >= LONG_COHERE_TURN_MS)
            && audio_end.is_some();
        // Synthesize during the natural pause. Only release the first audio
        // packet after the listening window for a longer turn has elapsed.
        let quiet = if segment.utterance_started_at.is_none() {
            LONG_COHERE_QUIET_MS
        } else {
            RESUMED_COHERE_QUIET_MS
        };
        let play_not_before = if guarded {
            transcript_at + quiet - audio_end.unwrap_or(0.0)
        } else {
            0.0
        };
        let audio = Arc::new(AudioPipe::new(2));
        let playback = tokio::spawn({
            let cascade = self.clone();
            let turn = turn.clone();
            let audio = audio.clone();
            let segment = segment.clone();
            async move {
                cascade
                    .playback_loop(turn, audio, play_not_before, segment)
                    .await;
            }
        });
        let sample_rate = self.tts_sample_rate();

        if self.config().tts.is_some() {
            'sentences: loop {
                let next = tokio::select! {
                    _ = signal.cancelled() => None,
                    item = sentences.next() => item,
                };
                let Some(sentence) = next else {
                    break;
                };
                if signal.is_cancelled() || self.is_dead() || audio.is_closed() {
                    break;
                }
                Self::emit_trace(&segment.trace, "reply", &sentence.text, Value::Null);
                let mut part = Some(sentence.text.clone());
                if let Ok(mut timing) = timing.lock()
                    && timing.first_tts_started_at.is_none()
                {
                    timing.first_tts_started_at = Some(self.now());
                }
                let first_sentence = timing
                    .lock()
                    .map(|timing| timing.first_tts_at.is_none())
                    .unwrap_or(false);
                let options = SynthesizeOptions {
                    language: turn.meta.language(),
                    first_sentence,
                    clause_part: sentence.clause_part,
                };
                let mut source = match self
                    .audio_source(&turn, &sentence.text, &options, &signal)
                    .await
                {
                    Ok(Some(source)) => source,
                    Ok(None) => break,
                    Err(error) => {
                        if !signal.is_cancelled() {
                            self.note_failure("tts", &error);
                        }
                        break;
                    }
                };
                if let AudioSource::Preview(preview) = &source {
                    let mut sent = false;
                    loop {
                        if signal.is_cancelled() {
                            break;
                        }
                        if !self.preview_current(preview, &turn) {
                            break;
                        }
                        let Some(pcm) = preview.take(&signal).await else {
                            break;
                        };
                        if !self.preview_current(preview, &turn) {
                            break;
                        }
                        sent = true;
                        if !self
                            .enqueue_frame(&turn, &audio, &timing, pcm, &mut part, sample_rate)
                            .await
                        {
                            break;
                        }
                    }
                    if sent {
                        let error = preview
                            .error
                            .lock()
                            .ok()
                            .and_then(|mut error| error.take());
                        if let Some(error) = error {
                            if !signal.is_cancelled() {
                                self.note_failure("tts", &error);
                            }
                            break;
                        }
                        if !signal.is_cancelled() && !self.preview_current(preview, &turn) {
                            self.cancel("voice preview expired");
                            break;
                        }
                        if !signal.is_cancelled() && !audio.is_closed() {
                            self.shared().failure_counts.remove("tts");
                        }
                        continue 'sentences;
                    }
                    if signal.is_cancelled() {
                        break;
                    }
                    if !self.preview_current(preview, &turn) {
                        self.cancel("voice preview expired");
                        break;
                    }
                    if let Ok(mut slot) = turn.preview_permission.lock() {
                        *slot = None;
                    }
                    preview.stop();
                    match self.tts_source(&sentence.text, &options, &signal).await {
                        Ok(stream) => source = AudioSource::Tts(stream),
                        Err(error) => {
                            if !signal.is_cancelled() {
                                self.note_failure("tts", &error);
                            }
                            break;
                        }
                    }
                }
                if let AudioSource::Tts(mut stream) = source {
                    let mut failed = false;
                    loop {
                        let next = tokio::select! {
                            _ = signal.cancelled() => None,
                            item = stream.next() => item,
                        };
                        let Some(item) = next else {
                            break;
                        };
                        match item {
                            Err(error) => {
                                if !signal.is_cancelled() {
                                    self.note_failure("tts", &error);
                                }
                                failed = true;
                                break;
                            }
                            Ok(pcm) => {
                                if !self
                                    .enqueue_frame(
                                        &turn,
                                        &audio,
                                        &timing,
                                        pcm,
                                        &mut part,
                                        sample_rate,
                                    )
                                    .await
                                {
                                    break;
                                }
                            }
                        }
                    }
                    if failed {
                        break 'sentences;
                    }
                }
                if !signal.is_cancelled() && !audio.is_closed() {
                    self.shared().failure_counts.remove("tts");
                }
            }
        } else {
            self.note_failure("tts", &CascadeError::new("No TTS configured."));
        }

        if let Some(preview) = turn.preview.lock().ok().and_then(|mut preview| preview.take()) {
            preview.stop();
        }
        audio.close(signal.is_cancelled());
        let _ = playback.await;
        if !signal.is_cancelled()
            && turn.playout_marker_registered.load(Ordering::SeqCst)
            && self.same_audience(&turn)
            && let Some(playback) = self.config().playback.clone()
        {
            playback.finish();
        }
    }

    async fn playback_loop(
        &self,
        turn: Arc<ActiveTurn>,
        audio: Arc<AudioPipe<PcmPacket>>,
        play_not_before: f64,
        segment: Segment,
    ) {
        loop {
            let packet = tokio::select! {
                _ = turn.meta.cancel.cancelled() => None,
                item = audio.take() => item,
            };
            let Some(packet) = packet else {
                break;
            };
            if turn.meta.cancel.is_cancelled() || self.is_dead() {
                break;
            }
            if !self.same_audience(&turn) {
                self.cancel("audience changed");
                break;
            }
            if self.config().playback.is_none() {
                continue;
            }
            if !turn.playout_marker_registered.load(Ordering::SeqCst) && play_not_before > 0.0 {
                let remaining = play_not_before - self.now();
                if remaining > 0.0 {
                    tokio::select! {
                        _ = turn.meta.cancel.cancelled() => {}
                        _ = tokio::time::sleep(Duration::from_secs_f64(remaining / 1_000.0)) => {}
                    }
                }
                if turn.meta.cancel.is_cancelled() || self.is_dead() {
                    break;
                }
                if !self.same_audience(&turn) {
                    self.cancel("audience changed");
                    break;
                }
            }
            // A frame may have waited in the output queue or through a quiet
            // window while the model, preset, caller or permission changed.
            let permission = turn
                .preview_permission
                .lock()
                .ok()
                .and_then(|permission| permission.clone());
            if let Some(permission) = permission
                && !self.preview_current(&permission, &turn)
            {
                self.cancel("voice preview expired");
                break;
            }
            let on_first =
                self.playout_callback(&turn, &segment, packet.part.as_deref());
            let Some(playback) = self.config().playback.clone() else {
                continue;
            };
            let meta = PlaybackMeta {
                speaker: segment.user_id.clone(),
                name: segment.name.clone(),
                part: packet.part.clone(),
                cancel: turn.meta.cancel.clone(),
                on_first_playout: on_first,
            };
            if let Err(error) = playback.play(packet.pcm, meta).await {
                if !turn.meta.cancel.is_cancelled() {
                    self.note_failure("tts", &error);
                }
                break;
            }
        }
    }

    fn playout_callback(
        &self,
        turn: &Arc<ActiveTurn>,
        segment: &Segment,
        part: Option<&str>,
    ) -> Arc<dyn Fn() + Send + Sync> {
        let mut base: Option<Arc<dyn Fn() + Send + Sync>> = None;
        if !turn
            .playout_marker_registered
            .swap(true, Ordering::SeqCst)
        {
            let cascade = self.clone();
            let turn = turn.clone();
            base = Some(Arc::new(move || {
                if turn.meta.cancel.is_cancelled() {
                    return;
                }
                let is_latest = {
                    let shared = cascade.shared();
                    shared
                        .latest_timing
                        .as_ref()
                        .is_some_and(|latest| Arc::ptr_eq(latest, &turn.timing))
                };
                if !is_latest {
                    return;
                }
                let Ok(mut timing) = turn.timing.lock() else {
                    return;
                };
                if timing.first_playout_at.is_some() {
                    return;
                }
                timing.first_playout_at = Some((cascade.config().now)());
                timing.phase = "output".to_string();
                drop(timing);
                if let Some(avatar) = cascade.config().avatar.as_ref() {
                    let gesture = turn.meta.avatar_gesture();
                    avatar.perform(gesture.as_deref());
                }
            }));
        }
        if let (Some(part), Some(trace)) = (part, segment.trace.clone()) {
            let part = part.to_string();
            let cascade = self.clone();
            let turn = turn.clone();
            let base_callback = base.clone();
            return Arc::new(move || {
                if let Some(base) = &base_callback {
                    base();
                }
                if turn.meta.cancel.is_cancelled() {
                    return;
                }
                let elapsed = turn
                    .timing
                    .lock()
                    .map(|timing| {
                        ((cascade.config().now)() - timing.transcript_at)
                            .max(0.0)
                            .round() as i64
                    })
                    .unwrap_or(0);
                trace("playback-start", &part, json!({ "firstPlayoutMs": elapsed }));
            });
        }
        base.unwrap_or_else(|| Arc::new(|| {}))
    }
}

// ------------------------------ text helpers -------------------------------

fn speaker_label(value: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let pattern = RE.get_or_init(|| Regex::new(r"[\p{Cc}\p{Cf}<>:]").expect("speaker label regex"));
    let cleaned = clean(value);
    truncate_chars(&clean(&pattern.replace_all(&cleaned, " ")), 64)
}

fn laugh_only(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:[\s,.!…-]*(?:ha|he|hi)){2,}[\s,.!…-]*$").expect("laugh regex")
    })
    .is_match(line)
}

fn wants_repeat(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:repeat|again|once more|say that|noch ?mal|noch einmal|erneut|wiederhol\w*|sag das|zweimal|twice)\b",
        )
        .expect("repeat regex")
    })
    .is_match(text)
}

fn reply_key(value: &str) -> String {
    let normalized: String = clean(value).nfc().collect();
    normalized
        .to_lowercase()
        .trim_end_matches(|character| matches!(character, '.' | '!' | '?' | '…'))
        .trim()
        .to_string()
}

fn stock_reply(key: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:(?:sorry[, ]+)?i (?:don['’]?t know|do not know)|i['’]?m not sure|keine ahnung|(?:das )?weiß ich nicht|ich weiß (?:es |das )?nicht)$",
        )
        .expect("stock reply regex")
    })
    .is_match(key)
}

fn substantive(key: &str) -> bool {
    stock_reply(key)
        || (char_len(key) >= 16
            && key.split_whitespace().count() >= 4
            && !key.chars().any(|character| character.is_ascii_digit()))
}

fn magic_question(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:was ist (?:lustig|spannend)|what(?:'s| is) funny)$")
            .expect("magic question regex")
    })
    .is_match(text)
}

fn stop_asking(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:hör(?:e)? .*auf|frag(?:e)? nicht|keine (?:rück)?fragen|stop asking|don.t ask)\b",
        )
        .expect("stop asking regex")
    })
    .is_match(text)
}

fn question_key(line: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let pattern = RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:denn|jetzt|hier|eigentlich|gerade|so|now|exactly)\b")
            .expect("question key regex")
    });
    clean(&pattern.replace_all(&reply_key(line), " "))
}

fn split_sentences(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let characters: Vec<(usize, char)> = value.char_indices().collect();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < characters.len() {
        let (offset, character) = characters[index];
        if matches!(character, '.' | '!' | '?' | '…') {
            let mut next = index + 1;
            if next < characters.len() && characters[next].1.is_whitespace() {
                while next < characters.len() && characters[next].1.is_whitespace() {
                    next += 1;
                }
                let end = offset + character.len_utf8();
                out.push(value[start..end].to_string());
                start = characters.get(next).map_or(value.len(), |(offset, _)| *offset);
                index = next;
                continue;
            }
        }
        index += 1;
    }
    if start < value.len() {
        out.push(value[start..].to_string());
    }
    out
}

fn discord_sentence(
    text: &str,
    self_name: &str,
    caller: &str,
    history: &[Value],
    accepted: &[String],
    repeat: bool,
    input: &str,
) -> String {
    if self_name.is_empty() || repeat {
        return text.to_string();
    }
    let mut text = text.to_string();
    if !self_name.eq_ignore_ascii_case(caller) {
        // Limit repairs to greetings and explicit forms of address. Preserve
        // identification ("I am Kiku"), quoted names and ordinary references.
        let escaped = regex::escape(self_name);
        let greeting = format!(
            r"(?i)^(hey|hi|hello|hallo|danke|thanks|thank you|welcome|willkommen|gern geschehen|du bist willkommen|you.re welcome),? +{escaped}"
        );
        if let Ok(pattern) = Regex::new(&greeting)
            && let Some(captures) = pattern.captures(&text)
            && let Some(whole) = captures.get(0)
        {
            let rest = &text[whole.end()..];
            if rest.is_empty()
                || rest
                    .chars()
                    .next()
                    .is_some_and(|character| matches!(character, ',' | '.' | '!' | '?' | '…'))
            {
                text = format!("{}{}", captures.get(1).map_or("", |group| group.as_str()), rest);
            }
        }
        let address = format!(r"(?i)^{escaped}, +");
        if let Ok(pattern) = Regex::new(&address)
            && let Some(whole) = pattern.find(&text)
        {
            let rest = &text[whole.end()..];
            let next_word = word_letters_re()
                .find(rest)
                .map(|word| word.as_str().to_lowercase());
            if rest.chars().next().is_some_and(char::is_alphabetic)
                && !matches!(next_word.as_deref(), Some("and" | "und" | "oder" | "or"))
            {
                text = rest.to_string();
            }
        }
    }
    if !text.ends_with('?') {
        return text;
    }
    if !accepted.is_empty() && stop_asking(input) {
        return String::new();
    }
    let question = question_key(&text);
    if accepted.is_empty() && !magic_question(&question) {
        return text;
    }
    let previous: Vec<String> = history
        .iter()
        .rev()
        .take(10)
        .rev()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
        .flat_map(|message| split_sentences(message_content(message)))
        .collect();
    let duplicate = previous
        .iter()
        .chain(accepted.iter())
        .any(|line| line.ends_with('?') && question_key(line) == question);
    if duplicate { String::new() } else { text }
}

fn memory_lines(result: &Value, limit: usize) -> Vec<String> {
    let rows = if let Some(rows) = result.as_array() {
        rows.clone()
    } else if let Some(rows) = result.get("memories").and_then(Value::as_array) {
        rows.clone()
    } else if let Some(rows) = result.get("data").and_then(Value::as_array) {
        rows.clone()
    } else {
        Vec::new()
    };
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for row in rows.into_iter().take(limit) {
        let line = if let Some(text) = row.as_str() {
            clean(text)
        } else {
            let predicate = row.get("predicate").map(value_text).unwrap_or_default();
            let value = row.get("value").map(value_text).unwrap_or_default();
            let joined = [predicate, value]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(": ");
            if !joined.is_empty() {
                clean(&joined)
            } else {
                row.get("content")
                    .or_else(|| row.get("text"))
                    .map(value_text)
                    .map(|value| clean(&value))
                    .unwrap_or_default()
            }
        };
        if !line.is_empty() && seen.insert(line.clone()) {
            lines.push(line);
        }
    }
    lines
}

fn language_line(language: &str) -> String {
    let name = match language {
        "" | "auto" => return "Reply in the language the person just used.".to_string(),
        "de" => "German",
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "ja" => "Japanese",
        "ko" => "Korean",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "zh" => "Chinese",
        other => other,
    };
    format!("Reply in {name}.")
}

fn german_hint(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(ich|du|wer|warum|wie|dich|dein|ist|mein|mir|kannst)\b")
            .expect("german hint regex")
    })
    .is_match(text)
}

fn german_retry_hint(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(was|warum|wer|wie|wieso|wo|du|ich|hast|ist|mein)\b")
            .expect("german retry regex")
    })
    .is_match(text)
}

fn pcm_wav(pcm: &[u8], rate: u32) -> Vec<u8> {
    let data_len = pcm.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}