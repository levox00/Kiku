//! Age-based retention and secure deletion.
//!
//! Destructive deletion only ever runs through the DB actor's writer thread,
//! after which the WAL is checkpointed and truncated and (optionally) the
//! database vacuumed. `PRAGMA secure_delete=ON` is set by `Store::open`, so
//! deleted page content is zeroed before it is freed.

use crate::actor::DbHandle;
use anyhow::Result;
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

#[derive(Debug, Clone)]
pub struct RetentionConfig {
    /// Transcript (and cascaded evidence) max age. Default 7 days, matching
    /// the app's declared retention target.
    pub transcript_max_age: Option<Duration>,
    /// Event log max age. Off by default: events are the UI replay contract.
    pub event_max_age: Option<Duration>,
    /// Backup file max age (pruned from `backup_dir`).
    pub backup_max_age: Option<Duration>,
    /// Where backup copies live; the service defaults it to `<db dir>/backups`.
    pub backup_dir: Option<PathBuf>,
    /// `PRAGMA wal_checkpoint(TRUNCATE)` after pruning.
    pub checkpoint: bool,
    /// `VACUUM` after pruning (rewrites the DB; needs free disk space).
    pub vacuum: bool,
    /// How often the service runs retention.
    pub interval: Duration,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            transcript_max_age: Some(Duration::from_secs(7 * 24 * 60 * 60)),
            event_max_age: None,
            backup_max_age: Some(Duration::from_secs(7 * 24 * 60 * 60)),
            backup_dir: None,
            checkpoint: true,
            vacuum: false,
            interval: Duration::from_secs(60 * 60),
        }
    }
}

impl RetentionConfig {
    pub fn enabled(&self) -> bool {
        self.transcript_max_age.is_some()
            || self.event_max_age.is_some()
            || self.backup_max_age.is_some()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RetentionReport {
    pub at_ms: i64,
    pub transcripts_deleted: usize,
    pub events_deleted: usize,
    pub backups_deleted: usize,
    pub wal_checkpoint: Option<(i64, i64, i64)>,
    pub vacuumed: bool,
}

fn cutoff(now_ms: i64, age: Option<Duration>) -> Option<i64> {
    age.map(|d| now_ms.saturating_sub(d.as_millis().min(i64::MAX as u128) as i64))
}

/// Run one retention pass. `now_ms` is passed in so tests are deterministic.
pub fn run_retention(db: &DbHandle, cfg: &RetentionConfig, now_ms: i64) -> Result<RetentionReport> {
    let pruned = db.prune(
        cutoff(now_ms, cfg.transcript_max_age),
        cutoff(now_ms, cfg.event_max_age),
        cfg.checkpoint,
        cfg.vacuum,
    )?;
    let backups_deleted = match (&cfg.backup_dir, cutoff(now_ms, cfg.backup_max_age)) {
        (Some(dir), Some(before)) => prune_backups(dir, before)?,
        _ => 0,
    };
    Ok(RetentionReport {
        at_ms: now_ms,
        transcripts_deleted: pruned.transcripts_deleted,
        events_deleted: pruned.events_deleted,
        backups_deleted,
        wal_checkpoint: pruned.wal_checkpoint,
        vacuumed: pruned.vacuumed,
    })
}

/// Remove regular backup files older than `before_ms`. Only known backup
/// suffixes are touched so unrelated files in the directory survive.
pub fn prune_backups(dir: &Path, before_ms: i64) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut removed = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_backup = name.ends_with(".sqlite")
            || name.ends_with(".sqlite-wal")
            || name.ends_with(".sqlite-shm")
            || name.ends_with(".db")
            || name.ends_with(".bak");
        if !is_backup {
            continue;
        }
        let modified_ms = entry
            .metadata()?
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        if modified_ms < before_ms {
            fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}
