//! Shared helpers for integration tests. `tests/common/mod.rs` is a module,
//! not a test binary, so cargo does not run it directly.
#![allow(dead_code)]

use brain_cascade::Utterance;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct TempDb {
    pub dir: PathBuf,
    pub path: PathBuf,
}

impl TempDb {
    pub fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "brain-cascade-{}-{}-{}",
            tag,
            std::process::id(),
            n
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("brain.sqlite");
        Self { dir, path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn wal(&self) -> PathBuf {
        PathBuf::from(format!("{}-wal", self.path.display()))
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        // Best effort: Windows refuses deletion while a SQLite handle is open.
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn utterance(
    scope: &str,
    session: &str,
    speaker: &str,
    external_id: &str,
    at_ms: i64,
    text: &str,
) -> Utterance {
    Utterance {
        scope: scope.into(),
        session: session.into(),
        speaker: speaker.into(),
        external_id: external_id.into(),
        at_ms,
        text: text.into(),
    }
}

pub fn file_contains(path: &Path, needle: &[u8]) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => bytes.windows(needle.len()).any(|w| w == needle),
        Err(_) => false,
    }
}
