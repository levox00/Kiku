//! Minimal HTTP client for the bot's local control bridge
//! (control/docs/BRIDGE.md). Plain HTTP on localhost only, no TLS.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::brain::BrainEvent;

fn endpoint() -> String {
    std::env::var("HARU_CONTROL_URL").unwrap_or_else(|_| "http://127.0.0.1:8765".into())
}

/// The bridge URL the app talks to (shown on the Settings page).
pub fn endpoint_url() -> String { endpoint() }

/// Where the bearer token is read from.
pub fn token_path() -> String {
    std::env::var("HARU_CONTROL_TOKEN_FILE").unwrap_or_else(|_| "data/companion-studio/control-token".into())
}

fn token() -> Result<String, String> {
    if let Ok(t) = std::env::var("HARU_CONTROL_TOKEN") {
        if !t.trim().is_empty() {
            return Ok(t.trim().to_string());
        }
    }
    std::fs::read_to_string(token_path())
        .map(|t| t.trim().to_string())
        .map_err(|e| format!("control token unavailable: {e}"))
}

fn request(method: &str, path: &str, body: Option<&str>, token: Option<&str>) -> Result<serde_json::Value, String> {
    request_at(&endpoint(), method, path, body, token, Duration::from_millis(2000))
}

/// Same request against an explicit base URL and timeout. The base is a
/// parameter so the close-time path can be exercised against a local listener.
fn request_at(base: &str, method: &str, path: &str, body: Option<&str>, token: Option<&str>, timeout: Duration) -> Result<serde_json::Value, String> {
    request_with_session(base, method, path, body, token, timeout, None)
}

fn request_with_session(base: &str, method: &str, path: &str, body: Option<&str>, token: Option<&str>, timeout: Duration, session: Option<&str>) -> Result<serde_json::Value, String> {
    let host = base.trim_start_matches("http://").trim_end_matches('/');
    // A dead localhost port can be dropped rather than refused; never let the
    // UI thread wait on the OS connect timeout.
    let addr = host.to_socket_addrs().ok().and_then(|mut it| it.next()).ok_or_else(|| format!("bad address: {host}"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).map_err(|e| format!("bridge offline: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\nConnection: close\r\n");
    if let Some(t) = token {
        head.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    if let Some(key) = session {
        head.push_str(&format!("X-Kiku-Session: {key}\r\n"));
    }
    if let Some(b) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
    }
    head.push_str("\r\n");
    let mut request_bytes = head.into_bytes();
    if let Some(b) = body {
        request_bytes.extend_from_slice(b.as_bytes());
    }
    stream.write_all(&request_bytes).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or("malformed response")?;
    let status = head.lines().next().unwrap_or("");
    if !status.contains(" 200") {
        let detail = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_string))
            .unwrap_or_else(|| status.to_string());
        return Err(detail);
    }
    serde_json::from_str(body).map_err(|e| format!("bad json: {e}"))
}

/// Send the local bearer token on reads too; private routes require it.
pub fn get(path: &str) -> Result<serde_json::Value, String> {
    let token = token().ok();
    request("GET", path, None, token.as_deref())
}

pub(super) fn discord_status(session: Option<&str>) -> Result<serde_json::Value, String> {
    request_with_session(&endpoint(), "GET", "/api/discord", None, Some(&token()?), Duration::from_millis(650), session)
}

pub(super) fn stop_discord(session: &str) -> Result<serde_json::Value, String> {
    let body = serde_json::json!({"session":session}).to_string();
    request_at(&endpoint(), "POST", "/api/discord/stop", Some(&body), Some(&token()?), Duration::from_millis(650))
}

/// Authenticated reads for private local data such as reference transcripts.
pub fn get_private(path: &str) -> Result<serde_json::Value, String> {
    let token = token()?;
    request("GET", path, None, Some(&token))
}

/// Keep transient avatar data local. Only a fixed gesture name, timing and
/// normalized volume are forwarded to the service, never arbitrary bridge JSON.
pub(super) fn avatar_drive() -> Option<serde_json::Value> {
    let token = token().ok()?;
    let data = request_at(&endpoint(), "POST", "/api/waifu/drive", Some("{}"), Some(&token), Duration::from_millis(100)).ok()?;
    let in_call = data["inCall"].as_bool()?;
    let gesture = data["gesture"].as_str().filter(|name| in_call && matches!(*name, "nod"|"tilt"|"smile"|"shake"|"blink"|"surprise"));
    let mouth = if in_call { data["mouth"].as_f64().unwrap_or(0.0).clamp(0.0,1.0) } else { 0.0 };
    Some(serde_json::json!({"inCall":in_call,"gesture":gesture,"mouth":mouth,"elapsed":data["elapsed"].as_u64().unwrap_or(0).min(1250)}))
}

/// Percent-encode one URL path/query component.
pub fn encode_component(raw: &str) -> String {
    let mut out = String::new();
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Brain data: the authenticated Node bridge proxies one scoped Brain service.
// ---------------------------------------------------------------------------

/// GET from the Node bridge with the short timeout live reads use.
fn get_quick(path: &str) -> Result<serde_json::Value, String> {
    let token = token().ok();
    request_at(&endpoint(), "GET", path, None, token.as_deref(), Duration::from_millis(700))
}

fn append_brain_context(query: &mut String, scope: &str, users: &str) {
    if !scope.trim().is_empty() { query.push_str(&format!("&scope={}", encode_component(scope))); }
    if !users.trim().is_empty() { query.push_str(&format!("&users={}", encode_component(users))); }
}

fn configured_brain_context(query: &mut String) {
    let scope=std::env::var("HARU_BRAIN_SCOPE").unwrap_or_default();
    let users=std::env::var("HARU_BRAIN_USERS").unwrap_or_default();
    append_brain_context(query,&scope,&users);
}

/// A scoped snapshot and its event cursor come from the same Brain service.
pub fn brain_snapshot(scope: &str, users: &str, limit: usize) -> Result<serde_json::Value, String> {
    let mut query = format!("limit={}", limit.max(1));
    append_brain_context(&mut query,scope,users);
    get_quick(&format!("/api/brain/snapshot?{query}"))
}

pub fn brain_captions() -> Option<serde_json::Value> {
    let mut context = String::new();
    configured_brain_context(&mut context);
    if !context.is_empty() { return None; }
    get_quick("/api/brain/live").ok().filter(|v| v["ok"] == true)
}

pub fn brain_queue() -> Option<String> {
    let mut context = String::new();
    configured_brain_context(&mut context);
    if !context.is_empty() { return None; }
    let value = get_quick("/api/brain/queue").ok()?;
    let count = value["waiting"].as_u64()?;
    if count == 0 { return None; }
    let state = if value["blocked"] == true { "stalled" } else { "pending" };
    Some(format!("{count} {state}"))
}

/// Called only on the portrait worker, never on the render thread.
pub fn brain_avatars(ids: &[&str]) -> Result<serde_json::Value, String> {
    let mut query = format!("ids={}", ids.join(","));
    configured_brain_context(&mut query);
    request_at(&endpoint(), "GET", &format!("/api/brain/avatars?{query}"), None,
        Some(&token()?), Duration::from_secs(8))
}

/// Event rows after `after` from the same service as the snapshot.
pub fn brain_events(after: u64, limit: usize) -> Result<serde_json::Value, String> {
    let mut query=format!("since={after}&limit={}",limit.max(1));
    configured_brain_context(&mut query);
    get_quick(&format!("/api/brain/events?{query}"))
}

/// Full details for one graph node, scoped to the same audience as the graph.
pub fn brain_node(id: &str) -> Result<serde_json::Value, String> {
    let encoded = encode_component(id);
    let mut query=String::from("detail=1");
    configured_brain_context(&mut query);
    get_quick(&format!("/api/brain/node/{encoded}?{query}"))
}

/// POST a JSON body to a control route; the bearer token is read from the
/// bot's token file (or `HARU_CONTROL_TOKEN`).
pub fn post(path: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
    let token = token()?;
    request("POST", path, Some(&body.to_string()), Some(&token))
}

/// Cold model startup can take a while. Called only on the persona worker.
pub(super) fn conversation(body:&serde_json::Value)->Result<serde_json::Value,String>{
    request_at(&endpoint(),"POST","/api/conversation",Some(&body.to_string()),Some(&token()?),Duration::from_secs(22))
}

pub(super) fn improve_persona(text: &str, model_key: &str) -> Result<serde_json::Value, String> {
    let base = endpoint();
    let host = base.trim_start_matches("http://").trim_end_matches('/');
    let local = host.parse::<std::net::SocketAddr>().is_ok_and(|a| a.ip().is_loopback())
        || host.strip_prefix("localhost:").is_some_and(|port| port.parse::<u16>().is_ok());
    if !local { return Err("Connect Studio to a local bridge to improve this prompt.".into()); }
    let body = serde_json::json!({"text": text, "modelKey": model_key}).to_string();
    request_at(&base, "POST", "/api/personality/improve", Some(&body), Some(&token()?), Duration::from_secs(225))
}

/// Local import may need two 15 s probes and a 30 s conversion. Run on a worker.
pub(super) fn save_voice(body: &serde_json::Value) -> Result<serde_json::Value, String> {
    let seconds = if body["action"] == "catalog" { 100 } else if body["action"] == "voice-preview" { 18 } else if body["action"] == "import" { 70 } else if matches!(body["action"].as_str(),Some("lab" | "model" | "api")) { 320 } else { 12 };
    request_at(&endpoint(), "POST", "/api/tts", Some(&body.to_string()), Some(&token()?), Duration::from_secs(seconds))
}

/// Runs off the UI thread. Discord may need longer than local preference writes.
pub(super) fn save_server_profile(body: &serde_json::Value) -> Result<serde_json::Value, String> {
    request_at(&endpoint(), "POST", "/api/integrations", Some(&body.to_string()), Some(&token()?), Duration::from_secs(20))
}

/// Best-effort model unload when the control app closes. A short timeout
/// keeps the exit snappy, and a refusal (the bot is in a call) is ignored:
/// the bot reloads the model on the next call anyway.
pub fn unload_on_close() {
    let token = token().ok();
    let _ = unload_at(&endpoint(), token.as_deref(), Duration::from_millis(400));
}

fn unload_at(base: &str, token: Option<&str>, timeout: Duration) -> Result<serde_json::Value, String> {
    request_at(base, "POST", "/api/models/unload", Some("{}"), token, timeout)
}

// ---------------------------------------------------------------------------
// Live Brain event stream (SSE)
// ---------------------------------------------------------------------------

/// Messages from the background SSE reader to the UI thread.
#[derive(Debug)]
pub enum BrainMsg {
    /// The stream is connected (200 OK); polling can pause.
    Connected,
    /// The stream dropped; the UI falls back to polling while it reconnects.
    Disconnected,
    /// One parsed brain event.
    Event(BrainEvent),
}

const MIN_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// Socket read timeout: bounds how long a stop request waits for the reader.
const READ_TIMEOUT: Duration = Duration::from_millis(500);

/// Live brain event stream. The socket is read on a background thread; the UI
/// thread only drains [`BrainStream::drain`], so Rune's main thread never blocks.
pub struct BrainStream {
    rx: Receiver<BrainMsg>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl BrainStream {
    /// Start the reader. It reconnects on its own (capped backoff), resuming at
    /// the last sequence it has already handed to the UI.
    pub fn start(since: u64) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("brain-sse".into())
            .spawn(move || stream_loop(since, flag, tx))
            .ok();
        Self { rx, stop, thread }
    }

    /// Non-blocking: everything the reader has produced since the last drain.
    pub fn drain(&self) -> Vec<BrainMsg> {
        self.rx.try_iter().collect()
    }
}

impl Drop for BrainStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The reader checks the flag between 500 ms reads and short backoff
        // sleeps, so this join is bounded; it only runs at shutdown.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn stream_loop(start_since: u64, stop: Arc<AtomicBool>, tx: Sender<BrainMsg>) {
    let mut since = start_since;
    let mut backoff = MIN_BACKOFF;
    while !stop.load(Ordering::Relaxed) {
        let (connected, result) = read_stream(&mut since, &stop, &tx);
        if result.is_ok() {
            break; // stop requested
        }
        let _ = tx.send(BrainMsg::Disconnected);
        if connected {
            backoff = MIN_BACKOFF;
        }
        sleep_while(&stop, backoff);
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

fn sleep_while(stop: &AtomicBool, total: Duration) {
    let until = Instant::now() + total;
    while !stop.load(Ordering::Relaxed) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        thread::sleep(left.min(Duration::from_millis(25)));
    }
}

/// Open the SSE endpoint and pump events until the socket ends or `stop` is
/// set. Returns whether the connection reached 200 OK, plus `Ok(())` only when
/// the loop was stopped on purpose.
fn read_stream(since: &mut u64, stop: &AtomicBool, tx: &Sender<BrainMsg>) -> (bool, Result<(), String>) {
    let mut query=format!("since={since}");
    configured_brain_context(&mut query);
    let path = format!("/api/brain/events/stream?{query}");
    let (mut stream, leftover) = match open_stream(&path, stop) {
        Ok(opened) => opened,
        Err(e) => return (false, Err(e)),
    };
    let _ = tx.send(BrainMsg::Connected);
    let mut parser = SseParser::new();
    for sse in parser.feed(&leftover) {
        dispatch(sse, since, tx);
    }
    let mut buf = [0u8; 8192];
    loop {
        if stop.load(Ordering::Relaxed) {
            return (true, Ok(()));
        }
        match stream.read(&mut buf) {
            Ok(0) => return (true, Err("stream ended".into())),
            Ok(n) => {
                for sse in parser.feed(&buf[..n]) {
                    dispatch(sse, since, tx);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => continue,
            Err(e) => return (true, Err(e.to_string())),
        }
    }
}

/// Connect, send the SSE request and read through the response head.
/// Returns the socket plus any body bytes that arrived with the head.
fn stream_request_head(host: &str, path: &str, token: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\nAuthorization: Bearer {token}\r\n\r\n")
}

fn open_stream(path: &str, stop: &AtomicBool) -> Result<(TcpStream, Vec<u8>), String> {
    let url = endpoint();
    let host = url.trim_start_matches("http://").trim_end_matches('/');
    let addr = host.to_socket_addrs().ok().and_then(|mut it| it.next()).ok_or_else(|| format!("bad address: {host}"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).map_err(|e| format!("bridge offline: {e}"))?;
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(2000)));
    let token = token()?;
    let head = stream_request_head(host, path, &token);
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        match stream.read(&mut buf) {
            Ok(0) => return Err("bridge closed the stream".into()),
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..pos]);
                    let status = head.lines().next().unwrap_or("");
                    if !status.contains(" 200") {
                        return Err(format!("stream unavailable: {status}"));
                    }
                    return Ok((stream, raw[pos + 4..].to_vec()));
                }
                if raw.len() > 64 * 1024 {
                    return Err("stream head too large".into());
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn dispatch(sse: SseEvent, since: &mut u64, tx: &Sender<BrainMsg>) {
    if sse.event.as_deref() == Some("heartbeat") {
        return;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&sse.data) else { return };
    let Some(mut event) = BrainEvent::from_json(&value) else { return };
    if event.seq == 0 {
        // The SSE `id:` field is the event sequence when the payload lacks one.
        if let Some(seq) = sse.id.as_deref().and_then(|id| id.trim().parse::<u64>().ok()) {
            event.seq = seq;
        }
    }
    if event.seq == 0 {
        return;
    }
    *since = (*since).max(event.seq);
    let _ = tx.send(BrainMsg::Event(event));
}

/// One dispatched server-sent event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SseEvent {
    /// Last `id:` field (persists across events, per the SSE spec).
    pub id: Option<String>,
    /// `event:` field of this event.
    pub event: Option<String>,
    /// Joined `data:` lines, without the trailing newline.
    pub data: String,
}

/// Incremental SSE line parser: feed raw bytes, get complete events back.
#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    data: String,
    event: Option<String>,
    id: Option<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
            line.pop(); // the \n
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line).into_owned();
            self.line(&line, &mut out);
        }
        out
    }

    fn line(&mut self, line: &str, out: &mut Vec<SseEvent>) {
        if line.is_empty() {
            // Blank line: dispatch the event accumulated so far.
            if !self.data.is_empty() {
                let mut data = std::mem::take(&mut self.data);
                if data.ends_with('\n') {
                    data.pop();
                }
                out.push(SseEvent { id: self.id.clone(), event: self.event.take(), data });
            } else {
                self.event = None;
            }
            return;
        }
        if line.starts_with(':') {
            return; // comment / heartbeat
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "data" => {
                self.data.push_str(value);
                self.data.push('\n');
            }
            "event" => self.event = Some(value.to_string()),
            "id" => {
                if !value.contains('\u{0}') {
                    self.id = Some(value.to_string());
                }
            }
            _ => {} // retry and unknown fields are ignored
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(parser: &mut SseParser, raw: &str) -> Vec<SseEvent> {
        parser.feed(raw.as_bytes())
    }

    #[test]
    fn encodes_url_components() {
        assert_eq!(encode_component("person:12 3"), "person%3A12%203");
        assert_eq!(encode_component("guild:1"), "guild%3A1");
        assert_eq!(encode_component("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn parses_a_full_event() {
        let mut parser = SseParser::new();
        let out = feed(&mut parser, "id: 42\nevent: brain\ndata: {\"seq\":42}\n\n");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id.as_deref(), Some("42"));
        assert_eq!(out[0].event.as_deref(), Some("brain"));
        assert_eq!(out[0].data, "{\"seq\":42}");
    }

    #[test]
    fn ignores_comments_and_heartbeats() {
        let mut parser = SseParser::new();
        assert!(feed(&mut parser, ": ping\n\n: keep-alive\n\n").is_empty());
    }

    #[test]
    fn joins_multiline_data() {
        let mut parser = SseParser::new();
        let out = feed(&mut parser, "data: line one\ndata: line two\n\n");
        assert_eq!(out[0].data, "line one\nline two");
    }

    #[test]
    fn handles_crlf_and_split_chunks() {
        let mut parser = SseParser::new();
        assert!(feed(&mut parser, "data: {\"seq\":1}\r\n\r").is_empty());
        let out = feed(&mut parser, "\ndata: {\"seq\":2}\r\n\r\n");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].data, "{\"seq\":1}");
        assert_eq!(out[1].data, "{\"seq\":2}");
    }

    #[test]
    fn id_persists_across_events() {
        let mut parser = SseParser::new();
        let out = feed(&mut parser, "id: 7\ndata: a\n\ndata: b\n\n");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id.as_deref(), Some("7"));
        assert_eq!(out[1].id.as_deref(), Some("7"));
    }

    #[test]
    fn event_without_data_is_not_dispatched() {
        let mut parser = SseParser::new();
        assert!(feed(&mut parser, "event: brain\nid: 9\n\n").is_empty());
    }

    #[test]
    fn field_without_space_or_colon_follows_the_spec() {
        let mut parser = SseParser::new();
        let out = feed(&mut parser, "data:no-space-ok\ndata\n\n");
        assert_eq!(out[0].data, "no-space-ok\n");
    }

    #[test]
    fn dispatch_fills_seq_from_sse_id() {
        let (tx, rx) = mpsc::channel();
        let mut since = 0;
        dispatch(
            SseEvent { id: Some("12".into()), event: Some("brain".into()), data: "{\"type\":\"MemoryCreated\"}".into() },
            &mut since,
            &tx,
        );
        assert_eq!(since, 12);
        match rx.try_recv().expect("event") {
            BrainMsg::Event(ev) => {
                assert_eq!(ev.seq, 12);
                assert_eq!(ev.kind, "MemoryCreated");
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn brain_stream_request_authenticates_the_read() {
        let head = stream_request_head("127.0.0.1:8765", "/api/brain/events/stream?since=5", "test-token");
        assert!(head.starts_with("GET /api/brain/events/stream?since=5 HTTP/1.1\r\n"));
        assert!(head.contains("Authorization: Bearer test-token\r\n"));
    }

    #[test]
    fn close_unload_posts_to_the_unload_endpoint() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("accept");
            let mut raw = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = socket.read(&mut buf).expect("read");
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw);
                if let Some((_, body)) = text.split_once("\r\n\r\n") {
                    if body.len() >= 2 {
                        break;
                    }
                }
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}").expect("write");
            String::from_utf8_lossy(&raw).into_owned()
        });
        let response = unload_at(&addr, Some("test-token"), Duration::from_millis(500));
        let request = server.join().expect("server");
        assert_eq!(response.expect("ok")["ok"], true);
        assert!(request.starts_with("POST /api/models/unload HTTP/1.1\r\n"), "request line: {request}");
        assert!(request.contains("Authorization: Bearer test-token\r\n"), "auth header: {request}");
        assert!(request.ends_with("\r\n\r\n{}"), "body: {request}");
    }
}
