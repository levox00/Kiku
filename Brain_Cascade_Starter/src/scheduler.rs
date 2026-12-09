//! Scheduling policy and per-session retry state.
//!
//! The host (brain service worker) calls this on its timer/turn events; it is
//! never called from an audio thread and it never performs I/O itself.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Idle,
    Defer,
    Cpu,
    Gpu,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Idle => "idle",
            Decision::Defer => "defer",
            Decision::Cpu => "cpu",
            Decision::Gpu => "gpu",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Cpu,
    Gpu,
    Auto,
}

#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub interval_s: u64,
    pub token_threshold: usize,
    pub max_defer_s: u64,
    pub gpu_reserve_mib: u64,
    pub gpu_brain_peak_mib: u64,
    pub device: Device,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            interval_s: 300,
            token_threshold: 2000,
            max_defer_s: 600,
            gpu_reserve_mib: 2048,
            gpu_brain_peak_mib: 3072,
            device: Device::Cpu,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct State {
    pub pending_tokens: usize,
    pub oldest_pending_s: u64,
    pub seconds_since_commit: u64,
    pub voice_busy: bool,
    pub call_ended: bool,
    pub remember_requested: bool,
    pub worker_busy: bool,
    pub free_vram_mib: Option<u64>,
}

impl Policy {
    pub fn decide(&self, s: State) -> Decision {
        use Decision::*;
        if s.pending_tokens == 0 || s.worker_busy {
            return Idle;
        }
        let due = s.call_ended
            || s.remember_requested
            || s.pending_tokens >= self.token_threshold
            || s.seconds_since_commit >= self.interval_s
            || s.oldest_pending_s >= self.max_defer_s;
        if !due {
            return Idle;
        }
        if s.voice_busy
            && s.oldest_pending_s < self.max_defer_s
            && !s.call_ended
            && !s.remember_requested
        {
            return Defer;
        }
        let gpu_ok = !s.voice_busy
            && s.free_vram_mib
                .map(|n| n >= self.gpu_reserve_mib.saturating_add(self.gpu_brain_peak_mib))
                .unwrap_or(false);
        match self.device {
            Device::Cpu => Cpu,
            Device::Auto => {
                if gpu_ok {
                    Gpu
                } else {
                    Cpu
                }
            }
            Device::Gpu => {
                if gpu_ok {
                    Gpu
                } else {
                    Defer
                }
            }
        }
    }
}

/// Retry policy for one (scope, session) brain worker.
#[derive(Debug, Clone, Copy)]
pub struct BackoffPolicy {
    pub base: Duration,
    pub max: Duration,
    pub quarantine_after: u32,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self {
            base: Duration::from_secs(5),
            max: Duration::from_secs(15 * 60),
            quarantine_after: 5,
        }
    }
}

/// Durable-in-status retry state. Not persisted on purpose: a restart is a
/// manual retry, while quarantine protects the running process from a
/// permanently broken batch.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct SessionHealth {
    pub failures: u32,
    pub quarantined: bool,
    pub next_attempt_ms: i64,
    pub last_error: Option<String>,
    pub last_success_ms: Option<i64>,
}

impl SessionHealth {
    pub fn ready(&self, now_ms: i64) -> bool {
        !self.quarantined && now_ms >= self.next_attempt_ms
    }

    pub fn record_success(&mut self, now_ms: i64) {
        self.failures = 0;
        self.quarantined = false;
        self.next_attempt_ms = 0;
        self.last_error = None;
        self.last_success_ms = Some(now_ms);
    }

    pub fn record_failure(&mut self, now_ms: i64, policy: BackoffPolicy, error: &str) {
        self.failures = self.failures.saturating_add(1);
        self.last_error = Some(error.chars().take(500).collect());
        if self.failures >= policy.quarantine_after.max(1) {
            self.quarantined = true;
            self.next_attempt_ms = i64::MAX;
            return;
        }
        let shift = (self.failures - 1).min(20);
        let base = policy.base.as_millis().min(i64::MAX as u128) as i64;
        let cap = policy.max.as_millis().min(i64::MAX as u128) as i64;
        let delay = base.saturating_mul(1i64 << shift).min(cap);
        self.next_attempt_ms = now_ms.saturating_add(delay);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn backoff_remaining_ms(&self, now_ms: i64) -> i64 {
        (self.next_attempt_ms - now_ms).max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            pending_tokens: 2000,
            oldest_pending_s: 10,
            seconds_since_commit: 10,
            voice_busy: false,
            call_ended: false,
            remember_requested: false,
            worker_busy: false,
            free_vram_mib: Some(7000),
        }
    }

    #[test]
    fn policy_waits_for_due_work() {
        let p = Policy::default();
        let mut s = state();
        s.pending_tokens = 10;
        s.seconds_since_commit = 1;
        s.oldest_pending_s = 1;
        assert_eq!(p.decide(s), Decision::Idle);
        s.call_ended = true;
        assert_eq!(p.decide(s), Decision::Cpu);
    }

    #[test]
    fn policy_defers_voice_until_limit() {
        let p = Policy::default();
        let mut s = state();
        s.voice_busy = true;
        assert_eq!(p.decide(s), Decision::Defer);
        s.oldest_pending_s = p.max_defer_s;
        assert_eq!(p.decide(s), Decision::Cpu);
        s.oldest_pending_s = 10;
        s.remember_requested = true;
        assert_eq!(p.decide(s), Decision::Cpu);
    }

    #[test]
    fn policy_never_uses_busy_worker_or_gpu_without_reserve() {
        let p = Policy {
            device: Device::Auto,
            ..Policy::default()
        };
        let mut s = state();
        s.worker_busy = true;
        assert_eq!(p.decide(s), Decision::Idle);
        s.worker_busy = false;
        s.free_vram_mib = Some(p.gpu_reserve_mib + p.gpu_brain_peak_mib - 1);
        assert_eq!(p.decide(s), Decision::Cpu);
        s.voice_busy = true;
        s.free_vram_mib = Some(60_000);
        assert_eq!(p.decide(s), Decision::Defer);
    }

    #[test]
    fn backoff_grows_caps_and_quarantines() {
        let policy = BackoffPolicy {
            base: Duration::from_secs(5),
            max: Duration::from_secs(40),
            quarantine_after: 4,
        };
        let mut h = SessionHealth::default();
        assert!(h.ready(0));
        h.record_failure(1000, policy, "bad json");
        assert_eq!(h.next_attempt_ms, 6000);
        assert!(!h.ready(5999));
        assert!(h.ready(6000));
        h.record_failure(6000, policy, "bad json");
        assert_eq!(h.next_attempt_ms, 16_000);
        h.record_failure(16_000, policy, "bad json");
        assert_eq!(h.next_attempt_ms, 36_000); // 20s capped at 40s? 5*4=20
        h.record_failure(36_000, policy, "bad json");
        assert!(h.quarantined);
        assert!(!h.ready(i64::MAX - 1));
        h.record_success(40_000);
        assert!(!h.quarantined);
        assert_eq!(h.failures, 0);
    }
}
