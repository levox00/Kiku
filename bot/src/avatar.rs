//! VTuber avatar drive and gesture filter, ported from `src/avatar-drive.js`.
//!
//! The only data crossing into an avatar service is a normalized voice level
//! and one of the bounded gestures below. No text, audio samples, identity or
//! viewer commands leave Kiku. [`AvatarDrive`] implements the
//! [`AvatarControl`]/[`AvatarFilter`] seams that `cascade` consumes.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::cascade::{AvatarControl, AvatarFilter};

/// The complete gesture vocabulary; anything else is ignored.
pub const GESTURES: [&str; 6] = ["nod", "smile", "tilt", "surprise", "shake", "blink"];

const TAGS: [&str; 6] = [
    "[[nod]]",
    "[[smile]]",
    "[[tilt]]",
    "[[surprise]]",
    "[[shake]]",
    "[[blink]]",
];

const GESTURE_PROMPT: &str = "You control a VTuber avatar. Optionally begin your reply with ONE silent gesture [[nod]], [[smile]], [[tilt]], [[surprise]], [[shake]], [[blink]] followed by your spoken reply. Use only a listed gesture and never say or explain it.";

/// The system-prompt line that offers the bounded gesture vocabulary.
pub fn gesture_prompt() -> &'static str {
    GESTURE_PROMPT
}

/// True when `name` is one of the bounded gestures.
pub fn is_gesture(name: &str) -> bool {
    GESTURES.contains(&name)
}

/// Removes gesture tags from a streaming reply without leaking a partial tag
/// into speech, memory or history.
///
/// At most one incomplete tag is retained between delta pushes. The first
/// complete gesture wins; later tags are stripped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GestureFilter {
    pending: String,
    gesture: Option<String>,
}

impl GestureFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Push one streaming delta and return the safe plain-text part.
    pub fn push(&mut self, delta: &str) -> String {
        self.consume(delta, false)
    }

    /// Flush the stream. Only an incomplete, non-matching `[` is text.
    pub fn finish(&mut self) -> String {
        self.consume("", true)
    }

    /// The first gesture observed in this stream, if any.
    pub fn gesture(&self) -> Option<&str> {
        self.gesture.as_deref()
    }

    fn consume(&mut self, delta: &str, end: bool) -> String {
        let mut source = std::mem::take(&mut self.pending) + delta;
        let mut text = String::new();
        while !source.is_empty() {
            let Some(index) = source.find('[') else {
                return text + &source;
            };
            if index > 0 {
                text.push_str(&source[..index]);
                source.drain(..index);
            }
            let lower: String = source.chars().take(12).flat_map(char::to_lowercase).collect();
            if let Some(tag) = TAGS.iter().find(|tag| lower.starts_with(**tag)) {
                if self.gesture.is_none() {
                    self.gesture = Some(tag.trim_matches(&['[', ']'][..]).to_string());
                }
                source.drain(..tag.len());
            } else if TAGS.iter().any(|tag| tag.starts_with(&lower)) {
                if !end {
                    self.pending = source;
                } else if source == "[" {
                    text.push_str(&source);
                }
                break;
            } else {
                text.push('[');
                source.drain(..1);
            }
        }
        text
    }
}

/// A serializable avatar view for the control bridge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AvatarState {
    pub in_call: bool,
    pub mouth: f64,
    pub gesture: Option<String>,
    pub elapsed: f64,
}

impl AvatarState {
    pub fn to_value(&self) -> Value {
        json!({
            "inCall": self.in_call,
            "mouth": self.mouth,
            "gesture": self.gesture,
            "elapsed": self.elapsed,
        })
    }
}

/// Normalized mouth level and one-shot gesture lease for a live call.
///
/// The lease is refreshed by polling: an avatar service that disappears stops
/// changing the dialogue prompt after 1.5 s. Mouth and gesture values decay to
/// neutral independently so a stale value is never sent.
#[derive(Clone)]
pub struct AvatarDrive {
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    inner: Arc<Mutex<DriveState>>,
}

struct DriveState {
    until: f64,
    level: f64,
    last_audio: f64,
    gesture: Option<String>,
    started: f64,
}

impl Default for DriveState {
    fn default() -> Self {
        Self {
            until: 0.0,
            level: 0.0,
            last_audio: f64::NEG_INFINITY,
            gesture: None,
            started: f64::NEG_INFINITY,
        }
    }
}

impl AvatarDrive {
    /// A drive using wall-clock milliseconds.
    pub fn new() -> Self {
        Self::with_clock(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs_f64() * 1000.0)
                .unwrap_or(0.0)
        })
    }

    /// A drive with an injected monotonic millisecond clock.
    pub fn with_clock(now: impl Fn() -> f64 + Send + Sync + 'static) -> Self {
        Self {
            now: Arc::new(now),
            inner: Arc::new(Mutex::new(DriveState::default())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DriveState> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Whether the refreshed lease is still valid.
    pub fn active(&self) -> bool {
        let now = (self.now)();
        now < self.lock().until
    }

    /// Clear level, last-audio, gesture and gesture start.
    pub fn reset(&self) {
        let mut state = self.lock();
        state.level = 0.0;
        state.last_audio = f64::NEG_INFINITY;
        state.gesture = None;
        state.started = f64::NEG_INFINITY;
    }

    /// Feed the already-computed RMS of the 20 ms output frame. Rising audio
    /// is followed quickly; silence falls more gently so the mouth does not
    /// chatter between syllables.
    pub fn sample(&self, rms: f64) {
        let now = (self.now)();
        let mut state = self.lock();
        if now >= state.until {
            return;
        }
        let target = if rms.is_finite() {
            ((rms - 0.002) * 9.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let factor = if target > state.level { 0.85 } else { 0.48 };
        state.level += (target - state.level) * factor;
        state.last_audio = now;
    }

    /// Request one bounded gesture. Unknown names are ignored.
    pub fn perform(&self, name: &str) {
        let now = (self.now)();
        if !is_gesture(name) {
            return;
        }
        let mut state = self.lock();
        if now >= state.until {
            return;
        }
        state.gesture = Some(name.to_string());
        state.started = now;
    }

    /// Extend the lease by 1.5 s and return the current neutral-safe view.
    ///
    /// When there is no call, or the previous lease expired, the drive resets
    /// before the new lease is granted.
    pub fn poll(&self, in_call: bool) -> AvatarState {
        let now = (self.now)();
        let mut state = self.lock();
        let active = now < state.until;
        if !active || !in_call {
            state.level = 0.0;
            state.last_audio = f64::NEG_INFINITY;
            state.gesture = None;
            state.started = f64::NEG_INFINITY;
        }
        state.until = now + 1500.0;
        let age = (now - state.started).max(0.0);
        let fresh = age < 1250.0;
        AvatarState {
            in_call,
            mouth: if now - state.last_audio < 180.0 {
                (state.level * 100.0).round() / 100.0
            } else {
                0.0
            },
            gesture: if fresh { state.gesture.clone() } else { None },
            elapsed: if fresh { age } else { 0.0 },
        }
    }
}

impl Default for AvatarDrive {
    fn default() -> Self {
        Self::new()
    }
}

impl AvatarControl for AvatarDrive {
    fn active(&self) -> bool {
        AvatarDrive::active(self)
    }

    fn prompt(&self) -> String {
        gesture_prompt().to_string()
    }

    fn filter(&self) -> Option<Box<dyn AvatarFilter>> {
        Some(Box::new(GestureFilter::new()))
    }

    fn perform(&self, gesture: Option<&str>) {
        if let Some(gesture) = gesture {
            AvatarDrive::perform(self, gesture);
        }
    }
}

impl AvatarFilter for GestureFilter {
    fn push(&mut self, delta: &str) -> String {
        GestureFilter::push(self, delta)
    }

    fn flush(&mut self) -> String {
        GestureFilter::finish(self)
    }

    fn gesture(&self) -> Option<String> {
        self.gesture.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    #[test]
    fn gestures_are_bounded_and_streaming_splits_cannot_leak_tags_to_speech() {
        for tag in GESTURES {
            let mut filter = GestureFilter::new();
            let mut speech = String::new();
            for character in format!("[[{tag}]]Hello [[nod]]there!").chars() {
                speech.push_str(&filter.push(&character.to_string()));
            }
            speech.push_str(&filter.finish());
            assert_eq!(speech, "Hello there!");
            assert_eq!(filter.gesture(), Some(tag));
        }

        let mut filter = GestureFilter::new();
        assert_eq!(
            filter.push("A [list] and [[camera]]"),
            "A [list] and [[camera]]"
        );
        assert_eq!(filter.gesture(), None);
    }

    #[test]
    fn the_drive_lease_expires_and_stale_mouth_and_gesture_values_return_to_neutral() {
        let clock = Arc::new(AtomicI64::new(100));
        let tick = clock.clone();
        let drive = AvatarDrive::with_clock(move || tick.load(Ordering::SeqCst) as f64);

        drive.perform("tilt");
        assert_eq!(
            drive.poll(true),
            AvatarState { in_call: true, mouth: 0.0, gesture: None, elapsed: 0.0 }
        );
        drive.perform("window");
        assert_eq!(drive.poll(true).gesture, None);

        drive.perform("smile");
        drive.sample(0.3);
        assert!(drive.poll(true).mouth > 0.0);

        clock.fetch_add(200, Ordering::SeqCst);
        assert_eq!(
            drive.poll(true),
            AvatarState {
                in_call: true,
                mouth: 0.0,
                gesture: Some("smile".to_string()),
                elapsed: 200.0,
            }
        );

        clock.fetch_add(1300, Ordering::SeqCst);
        assert_eq!(drive.poll(true).gesture, None);

        drive.sample(1.0);
        drive.perform("tilt");
        clock.fetch_add(1800, Ordering::SeqCst);
        assert!(!drive.active());
        assert_eq!(drive.poll(true).mouth, 0.0);
        assert_eq!(drive.poll(true).gesture, None);

        drive.sample(0.7);
        assert_eq!(drive.poll(false).mouth, 0.0);
    }

    #[test]
    fn the_cascade_seam_returns_a_fresh_filter_and_performs_only_known_gestures() {
        let drive = AvatarDrive::with_clock(|| 0.0);
        let mut filter = AvatarControl::filter(&drive).expect("filter");
        assert_eq!(filter.push("[[nod]]Hi"), "Hi");
        assert_eq!(filter.gesture(), Some("nod".to_string()));

        // The lease starts expired, so a gesture from the filter is ignored
        // until polling grants a lease.
        AvatarControl::perform(&drive, Some("nod"));
        assert_eq!(drive.poll(true).gesture, None);
    }
}