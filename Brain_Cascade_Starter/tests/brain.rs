use brain_cascade::scheduler::*;
use brain_cascade::*;
fn setup() -> (Store, Utterance) {
    let mut s = Store::open(":memory:").unwrap();
    s.grant("r", "a", "Same").unwrap();
    s.grant("r", "b", "Same").unwrap();
    let u = Utterance {
        scope: "r".into(),
        session: "call".into(),
        speaker: "a".into(),
        external_id: "1".into(),
        at_ms: 1,
        text: "Ich mag Rust.".into(),
    };
    (s, u)
}
fn candidate(id: i64) -> Candidate {
    Candidate {
        transcript_id: id,
        subject: "a".into(),
        kind: "preference".into(),
        predicate: "likes_language".into(),
        value: "Rust".into(),
        object_user: "".into(),
        quote: "Ich mag Rust.".into(),
    }
}
fn proposal(c: Candidate) -> Proposal {
    Proposal {
        candidates: vec![c],
        overflow: false,
    }
}
#[test]
fn full_batch_review_and_search() {
    let (mut s, u) = setup();
    let id = s.ingest(&u).unwrap();
    assert_eq!(s.ingest(&u).unwrap(), id);
    let b = s.batch("r", "call", 24, 8000).unwrap().unwrap();
    let p = proposal(candidate(id));
    let result = s.commit(&b, &p).unwrap();
    assert_eq!(result.created, 1);
    assert!(s.commit(&b, &p).is_err());
    assert!(s.batch("r", "call", 24, 8000).unwrap().is_none());
    let a = vec!["a".into()];
    assert!(s.retrieve("r", &a, "Rust", 10).unwrap().is_empty());
    let snap = s.snapshot("r", &a).unwrap();
    assert_eq!(snap.nodes.len(), 3);
    s.approve("r", 1).unwrap();
    assert_eq!(s.retrieve("r", &a, "Rust", 10).unwrap().len(), 1);
    assert!(s.retrieve("r", &["x".into()], "Rust", 10).is_err());
    s.revoke("r", "a").unwrap();
    assert!(s
        .retrieve("r", &["b".into()], "Rust", 10)
        .unwrap()
        .is_empty());
}
#[test]
fn bad_candidate_rolls_back() {
    let (mut s, u) = setup();
    let id = s.ingest(&u).unwrap();
    let b = s.batch("r", "call", 24, 8000).unwrap().unwrap();
    let mut wrong = candidate(id);
    wrong.subject = "b".into();
    let p = Proposal {
        candidates: vec![candidate(id), wrong],
        overflow: false,
    };
    assert!(s.commit(&b, &p).is_err());
    assert_eq!(s.batch("r", "call", 24, 8000).unwrap().unwrap().cursor, 0);
    assert_eq!(s.snapshot("r", &["a".into()]).unwrap().nodes.len(), 2);
}
#[test]
fn revocation_invalidates_inflight() {
    let (mut s, u) = setup();
    let id = s.ingest(&u).unwrap();
    let b = s.batch("r", "call", 24, 8000).unwrap().unwrap();
    s.revoke("r", "a").unwrap();
    assert!(s.commit(&b, &proposal(candidate(id))).is_err());
    assert!(s.ingest(&u).is_err());
}
#[test]
fn dedup_distinct_sources() {
    let (mut s, mut u) = setup();
    let id = s.ingest(&u).unwrap();
    let b = s.batch("r", "call", 24, 8000).unwrap().unwrap();
    s.commit(&b, &proposal(candidate(id))).unwrap();
    u.external_id = "2".into();
    let id = s.ingest(&u).unwrap();
    let b = s.batch("r", "call", 24, 8000).unwrap().unwrap();
    let c = s.commit(&b, &proposal(candidate(id))).unwrap();
    assert_eq!(c.created, 0);
    assert_eq!(c.evidence_added, 1);
}
#[test]
fn scheduler_reserves_audio() {
    let p = Policy {
        device: Device::Auto,
        ..Policy::default()
    };
    let mut s = State {
        pending_tokens: 2000,
        oldest_pending_s: 10,
        seconds_since_commit: 10,
        voice_busy: true,
        call_ended: false,
        remember_requested: false,
        worker_busy: false,
        free_vram_mib: Some(7000),
    };
    assert_eq!(p.decide(s), Decision::Defer);
    s.voice_busy = false;
    assert_eq!(p.decide(s), Decision::Gpu);
    s.free_vram_mib = Some(3000);
    assert_eq!(p.decide(s), Decision::Cpu);
    s.pending_tokens = 0;
    assert_eq!(p.decide(s), Decision::Idle);
}
