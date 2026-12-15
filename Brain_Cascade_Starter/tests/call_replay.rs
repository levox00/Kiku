//! Deterministic extractor proposals. This checks persistence and attribution,
//! independent of the language model and without opening the user's Brain.
mod common;

use brain_cascade::{Candidate, Proposal, Store};
use common::{utterance, TempDb};

#[test]
fn ten_calls_keep_namesakes_separate_and_revoke_shared_relationships() {
    let temp = TempDb::new("replay");
    let listeners = ["a".to_string(), "b".to_string()];
    let scope = "fixture";
    {
        let mut store = Store::open(temp.path()).unwrap();
        for user in &listeners {
            store.grant(scope, user, "Alex").unwrap();
        }
    }

    let mut revision = 0;
    for turn in 0..10 {
        let mut store = Store::open(temp.path()).unwrap();
        let session = format!("call-{turn}");
        let mut candidates = Vec::new();
        for (person, text, value, target) in [
            ("a", "I play the piano.", "piano", ""),
            ("b", "Ich spiele Geige.", "Geige", ""),
            ("a", "My friend Alex and I play chess.", "chess", "b"),
            (
                "b",
                "If I were a singer, I would learn the trumpet.",
                "trumpet",
                "",
            ),
        ] {
            let item = utterance(scope, &session, person, value, turn, text);
            let id = store.ingest(&item).unwrap();
            assert_eq!(store.ingest(&item).unwrap(), id);
            candidates.push(Candidate {
                transcript_id: id,
                subject: person.into(),
                predicate: if target.is_empty() {
                    "instrument"
                } else {
                    "friend"
                }
                .into(),
                value: value.into(),
                object_user: target.into(),
                kind: if target.is_empty() && turn % 2 == 1 {
                    "interest"
                } else if target.is_empty() {
                    "fact"
                } else {
                    "relationship"
                }
                .into(),
                quote: text.into(),
            });
        }
        let batch = store.batch(scope, &session, 24, 8000).unwrap().unwrap();
        assert_eq!(batch.new_transcripts.len(), 4);
        let receipt = store
            .commit(
                &batch,
                &Proposal {
                    candidates,
                    overflow: false,
                },
            )
            .unwrap();
        assert_eq!(receipt.filtered, 1);
        assert_eq!(receipt.created, if turn == 0 { 3 } else { 0 });
        assert_eq!(receipt.evidence_added, 3);
        assert!(store.batch(scope, &session, 24, 8000).unwrap().is_none());

        let view = store.snapshot(scope, &listeners).unwrap();
        assert!(view.revision > revision);
        revision = view.revision;
        assert_eq!(
            view.nodes.iter().filter(|n| n["kind"] == "memory").count(),
            3
        );
        assert!(view.edges.iter().any(|e| e["to"] == "person:b"));
        if turn == 0 {
            assert!(store
                .retrieve(scope, &listeners, "piano", 10)
                .unwrap()
                .is_empty());
            // Only approve the three known, synthetic fixtures in the private test DB.
            for node in view.nodes.iter().filter(|n| n["kind"] == "memory") {
                assert_eq!(node["status"], "review");
                store
                    .approve(scope, node["memory_id"].as_i64().unwrap())
                    .unwrap();
            }
        }
        for (term, subject) in [("piano", "a"), ("Geige", "b"), ("chess", "a")] {
            let rows = store.retrieve(scope, &listeners, term, 10).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].subject, subject);
        }
        assert!(store
            .retrieve(scope, &["a".into(), "guest".into()], "piano", 10)
            .is_err());
    }
    let mut store = Store::open(temp.path()).unwrap();
    store.revoke(scope, "b").unwrap();
    assert!(store.snapshot(scope, &listeners).is_err());
    let remaining = store.snapshot(scope, &listeners[..1]).unwrap();
    assert!(remaining.revision > revision);
    assert_eq!(remaining.nodes.len(), 2);
    assert!(store
        .retrieve(scope, &listeners[..1], "chess Geige", 10)
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .retrieve(scope, &listeners[..1], "piano", 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
#[ignore = "requires a local Brain model on port 8082"]
fn local_brain_keeps_same_name_sources_distinct() {
    use brain_cascade::{Extractor, LocalLlama};
    use std::time::Duration;
    let mut store = Store::open(":memory:").unwrap();
    let scope = "room-synthetic";
    for user in ["a", "b", "c"] {
        store.grant(scope, user, "Alex").unwrap();
    }
    let inputs = [
        ("a", "I play the piano and live in Bern."),
        ("b", "I play the violin."),
        ("c", "Ich wohne in Bonn und habe einen Hund namens Luna."),
        ("a", "Are you still there?"),
        ("b", "If I were a singer, I would learn the trumpet."),
    ];
    for (n, (who, text)) in inputs.iter().enumerate() {
        store
            .ingest(&utterance(
                scope,
                "call-0",
                who,
                &n.to_string(),
                n as i64,
                text,
            ))
            .unwrap();
    }
    let batch = store.batch(scope, "call-0", 24, 8000).unwrap().unwrap();
    let local = LocalLlama {
        port: 8082,
        timeout: Duration::from_secs(90),
    };
    let proposals = local.extract(&batch).unwrap();
    for row in &proposals.candidates {
        println!("{} {} {}", row.subject, row.transcript_id, row.predicate);
        assert!(row.object_user.is_empty());
        assert!(batch
            .new_transcripts
            .iter()
            .any(|t| t.id == row.transcript_id && t.speaker == row.subject && row.quote == t.text));
    }
    let receipt = store.commit(&batch, &proposals).unwrap();
    assert!(receipt.review > 0);
    assert_eq!(receipt.review, receipt.created);
    let snap = store.snapshot(scope, &["a".into()]).unwrap();
    for node in snap.nodes.iter().filter(|n| n["kind"] == "memory") {
        assert_eq!(node["status"], "review");
        let text = node["label"].as_str().unwrap().to_lowercase();
        assert!(!text.contains("trumpet"));
        for (fact, who) in [
            ("piano", "a"),
            ("bern", "a"),
            ("violin", "b"),
            ("bonn", "c"),
            ("luna", "c"),
        ] {
            if text.contains(fact) {
                assert_eq!(node["subject"], who);
            }
        }
    }
}

#[test]
fn classification_drift_only_reuses_the_same_speakers_full_statement() {
    let mut store = Store::open(":memory:").unwrap();
    let scope = "fixture";
    for user in ["a", "b"] {
        store.grant(scope, user, "Alex").unwrap();
    }
    for (n, (who, kind, text, count)) in [
        ("a", "interest", "I play the piano.", 1),
        ("a", "fact", "I play the piano.", 0),
        ("b", "fact", "I play the piano.", 1),
        ("a", "fact", "I own a piano.", 1),
        ("a", "goal", "I play the piano.", 1),
    ]
    .into_iter()
    .enumerate()
    {
        let session = format!("call-{n}");
        let id = store
            .ingest(&utterance(scope, &session, who, "1", n as i64, text))
            .unwrap();
        let batch = store.batch(scope, &session, 24, 8000).unwrap().unwrap();
        let proposal = Proposal {
            candidates: vec![Candidate {
                transcript_id: id,
                subject: who.into(),
                predicate: "instrument".into(),
                value: "piano".into(),
                object_user: String::new(),
                kind: kind.into(),
                quote: text.into(),
            }],
            overflow: false,
        };
        let result = store.commit(&batch, &proposal).unwrap();
        assert_eq!(result.created, count);
        assert_eq!(result.evidence_added, 1);
    }
}
