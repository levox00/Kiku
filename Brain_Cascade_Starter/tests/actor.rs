mod common;

use brain_cascade::actor::DbActor;
use std::thread;

#[test]
fn writer_serializes_concurrent_ingest() {
    let tmp = common::TempDb::new("actor");
    let actor = DbActor::start(tmp.path(), 2).unwrap();
    let db = actor.handle();
    db.grant("room", "a", "A").unwrap();

    let mut threads = Vec::new();
    for t in 0..4 {
        let db = db.clone();
        threads.push(thread::spawn(move || {
            let mut ids = Vec::new();
            for i in 0..10 {
                let n = t * 100 + i;
                let u = common::utterance(
                    "room",
                    "call",
                    "a",
                    &format!("seg-{n}"),
                    1_000 + n as i64,
                    &format!("Rust statement {n}."),
                );
                ids.push(db.ingest(&u).unwrap());
            }
            ids
        }));
    }

    let mut ids: Vec<i64> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 40, "every ingest got a distinct id");

    let pending = db.pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].rows, 40);
    actor.shutdown();
}

#[test]
fn failed_command_does_not_kill_writer() {
    let tmp = common::TempDb::new("actor-err");
    let actor = DbActor::start(tmp.path(), 1).unwrap();
    let db = actor.handle();
    let u = common::utterance("room", "call", "a", "seg-1", 1, "Rust.");
    assert!(db.ingest(&u).is_err(), "consent is required");
    db.grant("room", "a", "A").unwrap();
    assert!(db.ingest(&u).unwrap() > 0);
    assert!(db.approve("room", 999).is_err());
    assert!(db.ping().is_ok(), "actor still serves after errors");
    actor.shutdown();
}

#[test]
fn reader_pool_sees_writer_commits() {
    let tmp = common::TempDb::new("actor-reader");
    let actor = DbActor::start(tmp.path(), 2).unwrap();
    let db = actor.handle();
    db.grant("room", "a", "A").unwrap();
    db.ingest(&common::utterance(
        "room",
        "call",
        "a",
        "s1",
        1,
        "Ich mag Rust.",
    ))
    .unwrap();
    let users = vec!["a".to_string()];
    let page = db.snapshot_page("room", &users, 10, None).unwrap();
    assert_eq!(page.nodes.len(), 1, "one person node, no memories yet");
    assert!(page.next_cursor.is_none());
    assert!(db.person("room", &users, "a").is_ok());
    assert!(db.person("room", &users, "unknown").is_err());
    actor.shutdown();
}
