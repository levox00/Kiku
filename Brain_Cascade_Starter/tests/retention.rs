mod common;

use brain_cascade::{
    actor::DbActor,
    now_ms,
    retention::{prune_backups, run_retention, RetentionConfig},
    Store,
};
use std::{
    fs::{self, File, FileTimes},
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn set_mtime(path: &Path, at_ms: i64) {
    let file = File::options().write(true).open(path).unwrap();
    let time = UNIX_EPOCH + Duration::from_millis(at_ms.max(0) as u64);
    file.set_times(FileTimes::new().set_modified(time)).unwrap();
}

#[test]
fn secure_deletion_scrubs_main_db_and_wal() {
    let tmp = common::TempDb::new("secure");
    let marker = "SECRET-MARKER-7f3a9c";
    let old = now_ms() - 10 * DAY_MS;
    {
        let mut store = Store::open(tmp.path()).unwrap();
        store.grant("r", "a", "A").unwrap();
        store
            .ingest(&common::utterance(
                "r",
                "call",
                "a",
                "seg-1",
                old,
                &format!("{marker} rust"),
            ))
            .unwrap();
        assert!(store.secure_delete().unwrap(), "secure_delete is enabled");
        assert!(
            common::file_contains(&tmp.wal(), marker.as_bytes()),
            "marker should be in the WAL before pruning"
        );
        let report = store.prune(Some(now_ms()), None, true, false).unwrap();
        assert_eq!(report.transcripts_deleted, 1);
        assert!(report.wal_checkpoint.is_some());
    }
    assert!(
        !common::file_contains(tmp.path(), marker.as_bytes()),
        "deleted transcript survived in the main database file"
    );
    assert!(
        !common::file_contains(&tmp.wal(), marker.as_bytes()),
        "deleted transcript survived in the WAL"
    );
}

#[test]
fn backup_pruning_only_touches_old_backup_files() {
    let tmp = common::TempDb::new("backups");
    let dir = tmp.dir.join("backups");
    fs::create_dir_all(&dir).unwrap();
    let now = now_ms();
    let old = dir.join("studio-old.sqlite");
    let fresh = dir.join("studio-new.sqlite");
    let note = dir.join("notes.txt");
    fs::write(&old, b"old").unwrap();
    fs::write(&fresh, b"new").unwrap();
    fs::write(&note, b"keep").unwrap();
    set_mtime(&old, now - 10 * DAY_MS);
    set_mtime(&fresh, now);
    set_mtime(&note, now - 10 * DAY_MS);

    let removed = prune_backups(&dir, now - 7 * DAY_MS).unwrap();
    assert_eq!(removed, 1);
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(note.exists(), "non-backup files are never touched");
}

#[test]
fn retention_through_actor_prunes_transcripts_and_backups() {
    let tmp = common::TempDb::new("retention");
    let now = now_ms();
    {
        let mut store = Store::open(tmp.path()).unwrap();
        store.grant("r", "a", "A").unwrap();
        store
            .ingest(&common::utterance(
                "r",
                "call",
                "a",
                "old",
                now - 10 * DAY_MS,
                "old private words",
            ))
            .unwrap();
        store
            .ingest(&common::utterance(
                "r",
                "call",
                "a",
                "new",
                now,
                "recent words",
            ))
            .unwrap();
    }
    let dir = tmp.dir.join("backups");
    fs::create_dir_all(&dir).unwrap();
    let old_backup = dir.join("studio-old.sqlite");
    let fresh_backup = dir.join("studio-new.sqlite");
    fs::write(&old_backup, b"old").unwrap();
    fs::write(&fresh_backup, b"new").unwrap();
    set_mtime(&old_backup, now - 10 * DAY_MS);
    set_mtime(&fresh_backup, now);

    let actor = DbActor::start(tmp.path(), 1).unwrap();
    let db = actor.handle();
    let cfg = RetentionConfig {
        transcript_max_age: Some(Duration::from_millis(DAY_MS as u64)),
        event_max_age: None,
        backup_max_age: Some(Duration::from_millis(7 * DAY_MS as u64)),
        backup_dir: Some(dir.clone()),
        checkpoint: true,
        vacuum: false,
        interval: Duration::from_secs(3600),
    };
    let report = run_retention(&db, &cfg, now).unwrap();
    assert_eq!(report.transcripts_deleted, 1);
    assert_eq!(report.backups_deleted, 1);
    assert!(report.wal_checkpoint.is_some());
    assert!(!old_backup.exists());
    assert!(fresh_backup.exists());
    actor.shutdown();
}

#[test]
fn backup_is_an_openable_copy() {
    let tmp = common::TempDb::new("backup-copy");
    {
        let mut store = Store::open(tmp.path()).unwrap();
        store.grant("r", "a", "A").unwrap();
        store
            .ingest(&common::utterance(
                "r",
                "call",
                "a",
                "s1",
                1,
                "Ich mag Rust.",
            ))
            .unwrap();
        store.backup_to(tmp.dir.join("copy.sqlite")).unwrap();
    }
    let copy = Store::open(tmp.dir.join("copy.sqlite")).unwrap();
    let pending = copy.pending_sessions().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].rows, 1);
}
