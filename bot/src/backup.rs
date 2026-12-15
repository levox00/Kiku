//! Full user-data backup and restore, ported from `src/backup.js`.
//!
//! Callers must stop Studio writes and audio uploads first. The manifest keeps
//! SHA-256 digests of the SQLite snapshot and every voice reference.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug)]
pub enum BackupError {
    Message(String),
    Io(std::io::Error),
    Json(serde_json::Error),
    Sqlite(rusqlite::Error),
}

impl BackupError {
    pub fn message(&self) -> String {
        match self {
            Self::Message(message) => message.clone(),
            Self::Io(error) => error.to_string(),
            Self::Json(error) => error.to_string(),
            Self::Sqlite(error) => error.to_string(),
        }
    }
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for BackupError {}

impl From<std::io::Error> for BackupError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for BackupError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<rusqlite::Error> for BackupError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

type Result<T> = std::result::Result<T, BackupError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(BackupError::Message(message.into()))
}

fn digest(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn inside(parent: &Path, child: &Path) -> bool {
    child.starts_with(parent)
}

fn reference_dir(root: &Path) -> PathBuf {
    root.join("voices").join("references")
}

fn references(root: &Path) -> Result<Vec<String>> {
    let dir = reference_dir(root);
    if !exists(&dir) {
        return Ok(Vec::new());
    }
    let metadata = std::fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return fail("Invalid reference directory.");
    }
    let uuid = regex::Regex::new("^[a-f0-9-]{36}\\.wav$").expect("reference regex");
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if !file_type.is_file() || file_type.is_symlink() || !uuid.is_match(&entry.file_name().to_string_lossy()) {
            return fail("Unexpected reference directory entry.");
        }
        names.push(format!("voices/references/{}", entry.file_name().to_string_lossy()));
    }
    names.sort();
    Ok(names)
}

fn join_relative(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        path.push(part);
    }
    path
}

fn temp_dir(parent: &Path, prefix: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(parent)?;
    let path = parent.join(format!("{prefix}{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

/// Copy a consistent SQLite snapshot and every voice reference into `destination`.
pub fn full_backup(data_dir: &Path, destination: &Path) -> Result<Value> {
    let root = data_dir;
    let dest = destination;
    if exists(dest) {
        return fail("Backup destination already exists.");
    }
    if inside(root, dest) {
        return fail("Backup destination must be outside the live data directory.");
    }
    if !root.join("studio.sqlite").exists() {
        return fail("Studio database missing.");
    }
    let parent = dest.parent().unwrap_or(Path::new("."));
    let temp = temp_dir(parent, ".haru-backup-")?;
    let result = (|| -> Result<Value> {
        let database = temp.join("studio.sqlite");
        let source = Connection::open_with_flags(
            root.join("studio.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut target = Connection::open(&database)?;
        {
            let backup = rusqlite::backup::Backup::new(&source, &mut target)?;
            backup.run_to_completion(5, Duration::from_millis(10), None)?;
        }
        drop(target);
        drop(source);

        std::fs::create_dir_all(reference_dir(&temp))?;
        let mut files = BTreeMap::new();
        files.insert("studio.sqlite".to_string(), digest(&database)?);
        for relative in references(root)? {
            let source_file = join_relative(root, &relative);
            let target_file = join_relative(&temp, &relative);
            if let Some(parent) = target_file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&source_file, &target_file)?;
            files.insert(relative, digest(&target_file)?);
        }
        let manifest = json!({"schema": 1, "files": files});
        std::fs::write(temp.join("manifest.json"), serde_json::to_string_pretty(&manifest)?)?;
        std::fs::rename(&temp, dest)?;
        Ok(manifest)
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&temp);
    }
    result
}

/// Verify and restore a backup into a new directory outside the backup.
pub fn full_restore(source: &Path, destination: &Path) -> Result<bool> {
    let root = source;
    let dest = destination;
    if exists(dest) {
        return fail("Restore destination already exists. Restore into a new directory.");
    }
    if inside(root, dest) {
        return fail("Restore destination must be outside the backup.");
    }
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(root.join("manifest.json"))?)?;
    if manifest.get("schema").and_then(Value::as_i64) != Some(1)
        || manifest.get("files").and_then(|files| files.get("studio.sqlite")).is_none()
    {
        return fail("Invalid backup manifest.");
    }
    let Some(files) = manifest.get("files").and_then(Value::as_object) else {
        return fail("Invalid backup manifest.");
    };
    if files.len() > 10_001 {
        return fail("Backup too large.");
    }
    let allowed: std::collections::HashSet<String> = std::iter::once("studio.sqlite".to_string())
        .chain(references(root)?)
        .collect();
    if files.len() != allowed.len() || !files.keys().all(|key| allowed.contains(key)) {
        return fail("Unexpected or missing backup paths.");
    }

    let parent = dest.parent().unwrap_or(Path::new("."));
    let temp = temp_dir(parent, ".haru-restore-")?;
    let result = (|| -> Result<bool> {
        std::fs::create_dir_all(reference_dir(&temp))?;
        for (relative, expected) in files {
            let Some(expected) = expected.as_str() else {
                return fail("Invalid backup manifest.");
            };
            let source_file = join_relative(root, relative);
            let metadata = std::fs::symlink_metadata(&source_file)?;
            if !metadata.is_file() || metadata.file_type().is_symlink() {
                return fail("Invalid backup file.");
            }
            if digest(&source_file)? != expected {
                return fail("Backup integrity check failed.");
            }
            let target = join_relative(&temp, relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&source_file, &target)?;
        }
        let database = Connection::open_with_flags(
            temp.join("studio.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let integrity: String = database.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if integrity != "ok" {
            return fail("SQLite integrity check failed.");
        }
        let mut statement = database.prepare("SELECT body FROM items WHERE kind='voice'")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            let body = row?;
            let profile: Value = serde_json::from_str(&body)?;
            let Some(reference) = profile.get("reference").and_then(Value::as_str) else {
                return fail("Backup is missing a voice reference.");
            };
            if !allowed.contains(&format!("voices/references/{reference}")) {
                return fail("Backup is missing a voice reference.");
            }
        }
        drop(statement);
        drop(database);
        std::fs::rename(&temp, dest)?;
        Ok(true)
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, crate::store::Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::new(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn backup_and_restore_round_trip() {
        let (root, mut store) = fixture();
        store
            .create(
                "123456789012345678:123456789012345679",
                "voice",
                &json!({"name": "Kiku", "description": "Warm."}),
                &json!({"reference": "11111111-1111-4111-8111-111111111111.wav", "consent": {"confirmed": true}}),
            )
            .unwrap();
        std::fs::create_dir_all(reference_dir(root.path())).unwrap();
        std::fs::write(
            reference_dir(root.path()).join("11111111-1111-4111-8111-111111111111.wav"),
            b"RIFFfake",
        )
        .unwrap();
        drop(store);

        let destination_parent = tempfile::tempdir().unwrap();
        let backup = destination_parent.path().join("backup");
        let manifest = full_backup(root.path(), &backup).unwrap();
        assert_eq!(manifest["schema"], 1);
        assert!(backup.join("studio.sqlite").exists());
        assert!(backup.join("manifest.json").exists());

        let restore_parent = tempfile::tempdir().unwrap();
        let restored = restore_parent.path().join("restored");
        assert!(full_restore(&backup, &restored).unwrap());
        assert!(restored.join("studio.sqlite").exists());
        assert!(restored.join("voices/references/11111111-1111-4111-8111-111111111111.wav").exists());
    }

    #[test]
    fn tampered_backup_is_rejected() {
        let (root, _store) = fixture();
        let parent = tempfile::tempdir().unwrap();
        let backup = parent.path().join("backup");
        full_backup(root.path(), &backup).unwrap();
        std::fs::write(backup.join("studio.sqlite"), b"not a database").unwrap();
        let restore_parent = tempfile::tempdir().unwrap();
        let error = full_restore(&backup, &restore_parent.path().join("restored")).unwrap_err();
        assert!(error.message().contains("integrity"));
    }

    #[test]
    fn refusing_a_destination_inside_the_data_directory() {
        let (root, _store) = fixture();
        let error = full_backup(root.path(), &root.path().join("backup")).unwrap_err();
        assert!(error.message().contains("outside"));
    }
}