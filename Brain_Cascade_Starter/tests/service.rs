mod common;

use brain_cascade::scheduler::BackoffPolicy;
use brain_cascade::service::{RunningService, Service, ServiceConfig, SharedExtractor};
use brain_cascade::{Batch, Candidate, Extractor, Proposal};
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

fn proposal_from(batch: &Batch) -> Proposal {
    Proposal {
        candidates: batch
            .new_transcripts
            .iter()
            .map(|t| Candidate {
                transcript_id: t.id,
                subject: t.speaker.clone(),
                kind: "preference".into(),
                predicate: "likes".into(),
                value: format!("Rust fact {}", t.id),
                object_user: "".into(),
                quote: t.text.clone(),
            })
            .collect(),
        overflow: false,
    }
}

struct FakeExtractor;

impl Extractor for FakeExtractor {
    fn extract(&self, batch: &Batch) -> anyhow::Result<Proposal> {
        Ok(proposal_from(batch))
    }
}

#[derive(Default)]
struct CountingExtractor {
    calls: AtomicUsize,
}

impl Extractor for CountingExtractor {
    fn extract(&self, _batch: &Batch) -> anyhow::Result<Proposal> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Proposal {
            candidates: Vec::new(),
            overflow: false,
        })
    }
}

struct FlakyExtractor {
    calls: AtomicUsize,
    fail_until: usize,
}

impl Extractor for FlakyExtractor {
    fn extract(&self, batch: &Batch) -> anyhow::Result<Proposal> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n < self.fail_until {
            anyhow::bail!("invalid model JSON");
        }
        Ok(proposal_from(batch))
    }
}

fn start_service(
    tmp: &common::TempDb,
    extractor: Option<SharedExtractor>,
    token: Option<&str>,
    scheduler: bool,
) -> RunningService {
    let mut cfg = ServiceConfig::new(tmp.path());
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    cfg.scheduler_enabled = scheduler;
    cfg.tick = Duration::from_millis(20);
    cfg.api_token = token.map(str::to_string);
    cfg.retention.transcript_max_age = None;
    cfg.retention.event_max_age = None;
    cfg.retention.backup_max_age = None;
    Service::start_with(cfg, extractor).unwrap()
}

fn request(
    addr: SocketAddr,
    method: &str,
    target: &str,
    body: Option<&str>,
    token: Option<&str>,
) -> (u16, Value) {
    let body = body.unwrap_or("");
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut raw = format!(
        "{method} {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(token) = token {
        raw.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    raw.push_str("\r\n");
    raw.push_str(body);
    stream.write_all(raw.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").expect("complete response");
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn get(addr: SocketAddr, target: &str) -> (u16, Value) {
    request(addr, "GET", target, None, None)
}

fn post(addr: SocketAddr, target: &str, body: &str) -> (u16, Value) {
    request(addr, "POST", target, Some(body), None)
}

#[test]
fn http_api_roundtrip() {
    let tmp = common::TempDb::new("api");
    let svc = start_service(&tmp, Some(Arc::new(FakeExtractor)), None, false);
    let addr = svc.addr();
    let db = svc.handle();
    db.grant("room", "a", "A").unwrap();
    db.ingest(&common::utterance(
        "room",
        "call",
        "a",
        "seg-1",
        1,
        "Ich mag Rust.",
    ))
    .unwrap();

    let (status, health) = get(addr, "/health");
    assert_eq!(status, 200);
    assert_eq!(health["ok"], true);

    let (_, pending) = get(addr, "/pending");
    assert_eq!(pending["pending"].as_array().unwrap().len(), 1);

    let (status, processed) = post(addr, "/process", "{}");
    assert_eq!(status, 200);
    assert!(processed["results"][0]["commit"].is_object(), "{processed}");
    assert_eq!(processed["results"][0]["commit"]["created"], 1);

    let (_, snap) = get(addr, "/snapshot?scope=room&users=a&limit=10");
    let memory = snap["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "memory")
        .expect("memory node")
        .clone();
    let memory_id = memory["memory_id"].as_i64().unwrap();
    assert_eq!(memory["id"], format!("memory:{memory_id}"));

    let (_, events) = get(addr, "/events?scope=room&users=a&after=0");
    assert!(!events["events"].as_array().unwrap().is_empty());
    let last_seq = events["events"][0]["seq"].as_i64().unwrap();
    let (_, replay) = get(
        addr,
        &format!("/events?scope=room&users=a&after={last_seq}"),
    );
    assert!(!replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["seq"].as_i64().unwrap() <= last_seq));

    let (_, before) = get(addr, "/search?scope=room&users=a&q=Rust");
    assert_eq!(before["memories"].as_array().unwrap().len(), 0);

    let (status, approved) = post(
        addr,
        "/approve",
        &format!("{{\"scope\":\"room\",\"id\":{memory_id}}}"),
    );
    assert_eq!(status, 200);
    assert_eq!(approved["ok"], true);
    let (_, after) = get(addr, "/search?scope=room&users=a&q=Rust");
    assert_eq!(after["memories"].as_array().unwrap().len(), 1);

    let (_, person) = get(addr, "/person/a?scope=room&users=a");
    assert_eq!(person["person"]["id"], "a");
    let (_, memory_detail) = get(addr, &format!("/memory/{memory_id}?scope=room&users=a"));
    assert_eq!(memory_detail["memory"]["id"], memory_id);
    assert_eq!(memory_detail["evidence"].as_array().unwrap().len(), 1);

    let (_, voice) = post(
        addr,
        "/voice",
        "{\"voice_busy\":true,\"free_vram_mib\":6000}",
    );
    assert_eq!(voice["voice"]["voice_busy"], true);
    let (_, status_body) = get(addr, "/status");
    assert_eq!(status_body["voice"]["free_vram_mib"], 6000);

    let (status, revoked) = post(addr, "/revoke", "{\"scope\":\"room\",\"user\":\"a\"}");
    assert_eq!(status, 200);
    assert_eq!(revoked["ok"], true);
    let (status, denied) = get(addr, "/search?scope=room&users=a&q=Rust");
    assert_eq!(status, 403);
    assert_eq!(denied["error"]["code"], "forbidden");
}

#[test]
fn snapshot_paginates_with_stable_ids() {
    let tmp = common::TempDb::new("paging");
    let svc = start_service(&tmp, Some(Arc::new(FakeExtractor)), None, false);
    let addr = svc.addr();
    let db = svc.handle();
    db.grant("room", "a", "A").unwrap();
    for i in 0..5 {
        db.ingest(&common::utterance(
            "room",
            "call",
            "a",
            &format!("seg-{i}"),
            i as i64 + 1,
            &format!("Rust fact {i}"),
        ))
        .unwrap();
    }
    let (_, processed) = post(addr, "/process", "{}");
    assert_eq!(processed["results"][0]["commit"]["created"], 5);

    let mut cursor: Option<i64> = None;
    let mut seen = Vec::new();
    let mut pages = 0;
    loop {
        let target = match cursor {
            Some(c) => format!("/snapshot?scope=room&users=a&limit=2&cursor={c}"),
            None => "/snapshot?scope=room&users=a&limit=2".to_string(),
        };
        let (_, page) = get(addr, &target);
        pages += 1;
        for node in page["nodes"].as_array().unwrap() {
            if node["kind"] == "memory" {
                seen.push(node["memory_id"].as_i64().unwrap());
            }
        }
        if !page["has_more"].as_bool().unwrap() {
            assert!(page["next_cursor"].is_null());
            break;
        }
        cursor = page["next_cursor"].as_i64();
    }
    assert_eq!(pages, 3, "5 memories at 2 per page");
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), 5);
}

#[test]
fn mutations_require_token_when_configured() {
    let tmp = common::TempDb::new("auth");
    let svc = start_service(&tmp, Some(Arc::new(FakeExtractor)), Some("secret"), false);
    let addr = svc.addr();
    let (status, denied) = request(addr, "POST", "/process", Some("{}"), None);
    assert_eq!(status, 401);
    assert_eq!(denied["error"]["code"], "unauthorized");
    let (status, ok) = request(addr, "POST", "/process", Some("{}"), Some("secret"));
    assert_eq!(status, 200);
    assert_eq!(ok["ok"], true);
    let (status, _) = get(addr, "/health");
    assert_eq!(status, 200);
}

#[test]
fn wrong_method_and_unknown_path() {
    let tmp = common::TempDb::new("methods");
    let svc = start_service(&tmp, Some(Arc::new(FakeExtractor)), None, false);
    let addr = svc.addr();
    let (status, _) = get(addr, "/approve");
    assert_eq!(status, 405);
    let (status, _) = post(addr, "/health", "{}");
    assert_eq!(status, 405);
    let (status, _) = get(addr, "/nope");
    assert_eq!(status, 404);
    let (status, _) = get(addr, "/snapshot?users=a");
    assert_eq!(status, 400);
}

#[test]
fn scheduler_does_not_call_model_without_backlog() {
    let tmp = common::TempDb::new("idle");
    let counter = Arc::new(CountingExtractor::default());
    let mut cfg = ServiceConfig::new(tmp.path());
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    cfg.scheduler_enabled = true;
    cfg.tick = Duration::from_millis(10);
    cfg.policy.interval_s = 0;
    cfg.retention.transcript_max_age = None;
    cfg.retention.backup_max_age = None;
    let shared: SharedExtractor = counter.clone();
    let svc = Service::start_with(cfg, Some(shared)).unwrap();
    thread::sleep(Duration::from_millis(120));
    assert_eq!(
        counter.calls.load(Ordering::SeqCst),
        0,
        "no inference on empty batches"
    );
    drop(svc);
}

#[test]
fn scheduler_backs_off_quarantines_and_manual_reset_recovers() {
    let tmp = common::TempDb::new("quarantine");
    let flaky = Arc::new(FlakyExtractor {
        calls: AtomicUsize::new(0),
        fail_until: 3,
    });
    let mut cfg = ServiceConfig::new(tmp.path());
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    cfg.scheduler_enabled = true;
    cfg.tick = Duration::from_millis(20);
    cfg.policy.token_threshold = 1;
    cfg.policy.interval_s = 0;
    cfg.backoff = BackoffPolicy {
        base: Duration::from_millis(5),
        max: Duration::from_millis(10),
        quarantine_after: 3,
    };
    cfg.retention.transcript_max_age = None;
    cfg.retention.backup_max_age = None;
    let svc = Service::start_with(cfg, Some(flaky)).unwrap();
    let addr = svc.addr();
    let runtime = svc.runtime();
    let db = svc.handle();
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

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if runtime
            .session_statuses()
            .iter()
            .any(|s| s.health.quarantined)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "not quarantined: {:?}",
            runtime.session_statuses()
        );
        thread::sleep(Duration::from_millis(10));
    }

    let (status, reset) = post(
        addr,
        "/process",
        "{\"scope\":\"room\",\"session\":\"call\",\"reset\":true}",
    );
    assert_eq!(status, 200);
    assert!(reset["results"][0]["commit"].is_object(), "{reset}");
}
#[test]
fn ingest_and_grant_routes() {
    let tmp = common::TempDb::new("ingest-grant");
    let svc = start_service(&tmp, Some(Arc::new(FakeExtractor)), Some("secret"), false);
    let addr = svc.addr();

    // Same bearer-token gate as every other mutation.
    let grant_body = "{\"scope\":\"room\",\"user\":\"a\",\"name\":\"A\"}";
    let (status, denied) = request(addr, "POST", "/grant", Some(grant_body), None);
    assert_eq!(status, 401);
    assert_eq!(denied["error"]["code"], "unauthorized");
    let ingest_body = "{\"scope\":\"room\",\"session\":\"call\",\"speaker\":\"a\",\"external_id\":\"seg-1\",\"at_ms\":1,\"text\":\"Ich mag Rust.\"}";
    let (status, _) = request(addr, "POST", "/ingest", Some(ingest_body), None);
    assert_eq!(status, 401);

    // Grant is the trusted consent flow; the Node grant({scope,userId,name})
    // sends {scope,user,name}.
    let (status, granted) = request(addr, "POST", "/grant", Some(grant_body), Some("secret"));
    assert_eq!(status, 200);
    assert_eq!(granted["ok"], true);

    // Valid ingest returns {ok:true,id}; the same external id is idempotent.
    let (status, ingested) = request(addr, "POST", "/ingest", Some(ingest_body), Some("secret"));
    assert_eq!(status, 200);
    assert_eq!(ingested["ok"], true);
    let id = ingested["id"].as_i64().unwrap();
    assert!(id > 0);
    let (_, again) = request(addr, "POST", "/ingest", Some(ingest_body), Some("secret"));
    assert_eq!(again["id"].as_i64().unwrap(), id);

    // Validation errors keep the standard envelope.
    let (status, bad_ingest) = request(
        addr,
        "POST",
        "/ingest",
        Some("{\"scope\":\"room\"}"),
        Some("secret"),
    );
    assert_eq!(status, 400);
    assert_eq!(bad_ingest["error"]["code"], "bad_request");
    let (status, _) = request(addr, "POST", "/ingest", None, Some("secret"));
    assert_eq!(status, 400);
    let (status, bad_grant) = request(
        addr,
        "POST",
        "/grant",
        Some("{\"scope\":\"room\",\"user\":\"not a valid id!\"}"),
        Some("secret"),
    );
    assert_eq!(status, 400);
    assert_eq!(bad_grant["error"]["code"], "bad_request");
    let (status, _) = request(
        addr,
        "POST",
        "/grant",
        Some("{\"user\":\"a\"}"),
        Some("secret"),
    );
    assert_eq!(status, 400);

    // Consent is still enforced on the new ingest route.
    let unconsented = "{\"scope\":\"room\",\"session\":\"call\",\"speaker\":\"b\",\"external_id\":\"seg-2\",\"at_ms\":2,\"text\":\"Hallo.\"}";
    let (status, forbidden) = request(addr, "POST", "/ingest", Some(unconsented), Some("secret"));
    assert_eq!(status, 403);
    assert_eq!(forbidden["error"]["code"], "forbidden");

    let (status, _) = get(addr, "/ingest");
    assert_eq!(status, 405);
}
