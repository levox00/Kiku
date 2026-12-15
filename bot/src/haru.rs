//! Haru client, character card rendering, preview planning and the sequential
//! Test Studio, ported from `src/haru.js`, `src/preview.js` and
//! `src/test-studio.js`.
//!
//! The HTTP transport is injectable. Every session descriptor only exists
//! after Haru returned a session ID, and a preview plan never reports a
//! connection until a live transport has actually accepted one.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{BoxStream, StreamExt};
use regex::Regex;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::brain::{personality_brief, Bond, PersonalityOptions};
use crate::settings::LANGUAGES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HaruError(String);

impl HaruError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HaruError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HaruError {}

type Result<T> = std::result::Result<T, HaruError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(HaruError::new(message))
}

fn ensure(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        fail(message)
    }
}

fn object(value: &Value) -> &Map<String, Value> {
    static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
    value.as_object().unwrap_or(&EMPTY)
}

fn reserved_tokens(text: &str) -> bool {
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"<\|(?:im_start|im_end|endoftext)\|>").expect("reserved token regex")
    });
    TOKENS.is_match(text)
}

fn loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]" | "::1"))
}

/// JSON transport used by [`HaruClient`]. Tests inject a recording fake; the
/// default implementation is a loopback-only `reqwest` client.
#[async_trait]
pub trait HaruTransport: Send + Sync {
    async fn get_json(&self, url: &str) -> std::result::Result<Value, String>;
    async fn post_json(&self, url: &str, body: &Value) -> std::result::Result<Value, String>;
    async fn post_bytes(&self, url: &str, body: &[u8]) -> std::result::Result<Value, String>;
}

pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
        }
    }
}

impl Default for ReqwestTransport {
    fn default() -> Self {
        Self::new()
    }
}

async fn decode_response(response: reqwest::Response) -> std::result::Result<Value, String> {
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "Haru rejected the request (HTTP {}). Check the model and reference.",
            status.as_u16()
        ));
    }
    response
        .json::<Value>()
        .await
        .map_err(|_| "Haru returned an invalid response.".to_string())
}

#[async_trait]
impl HaruTransport for ReqwestTransport {
    async fn get_json(&self, url: &str) -> std::result::Result<Value, String> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|_| "Cannot reach Haru.".to_string())?;
        decode_response(response).await
    }

    async fn post_json(&self, url: &str, body: &Value) -> std::result::Result<Value, String> {
        let response = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send()
            .await
            .map_err(|_| "Cannot reach Haru.".to_string())?;
        decode_response(response).await
    }

    async fn post_bytes(&self, url: &str, body: &[u8]) -> std::result::Result<Value, String> {
        let response = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(body.to_vec())
            .send()
            .await
            .map_err(|_| "Cannot reach Haru.".to_string())?;
        decode_response(response).await
    }
}

/// A Haru session only after the service confirmed the ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDescriptor {
    pub id: String,
    pub web_socket: String,
}

pub struct HaruClient {
    base: String,
    transport: Arc<dyn HaruTransport>,
}

impl HaruClient {
    pub fn new(base_url: &str) -> Result<Self> {
        Self::with_transport(base_url, Arc::new(ReqwestTransport::new()))
    }

    pub fn with_transport(base_url: &str, transport: Arc<dyn HaruTransport>) -> Result<Self> {
        let url = Url::parse(base_url).map_err(|_| HaruError::new("Haru must be a loopback service."))?;
        ensure(
            loopback(&url)
                && matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/",
            "Haru must be a loopback service.",
        )?;
        Ok(Self {
            base: url.origin().ascii_serialization(),
            transport,
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub async fn ready(&self) -> Result<Value> {
        self.transport
            .get_json(&format!("{}/api/ready", self.base))
            .await
            .map_err(HaruError::new)
    }

    pub async fn config(&self) -> Result<Value> {
        self.transport
            .get_json(&format!("{}/api/config", self.base))
            .await
            .map_err(HaruError::new)
    }

    pub async fn reference(&self, bytes: &[u8]) -> Result<Value> {
        let value = self
            .transport
            .post_bytes(&format!("{}/api/reference_audio", self.base), bytes)
            .await
            .map_err(HaruError::new)?;
        ensure(
            value.get("id").and_then(Value::as_str).is_some()
                && value.get("seconds").and_then(Value::as_f64).unwrap_or(0.0) >= 3.0,
            "Haru did not accept the reference.",
        )?;
        Ok(value)
    }

    /// Render the upstream template, create a reference and then a session.
    /// The returned transport path is a descriptor, not a connected socket.
    pub async fn session(
        &self,
        character: &Value,
        voice: &Value,
        reference: &[u8],
        personality: &Value,
        preview: bool,
        bot_name: &str,
    ) -> Result<SessionDescriptor> {
        let config = self.config().await?;
        let language = character
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or("en");
        let system_prompt = render_card(&config, character, language, personality, preview, bot_name)?;
        let ref_audio = self.reference(reference).await?;
        let ref_id = ref_audio
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| HaruError::new("Haru did not accept the reference."))?;
        let guidance = voice
            .get("native")
            .and_then(|native| native.get("guidanceScale"))
            .and_then(Value::as_f64)
            .unwrap_or(1.5);
        ensure(
            guidance.is_finite() && (1.0..=2.0).contains(&guidance),
            "Guidance scale must be 1–2.",
        )?;
        let body = json!({
            "system_prompt": system_prompt,
            "reference_audio_id": ref_id,
            "guidance_scale": guidance,
        });
        let result = self
            .transport
            .post_json(&format!("{}/api/session", self.base), &body)
            .await
            .map_err(HaruError::new)?;
        let id = result
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| HaruError::new("Haru did not create a session."))?;
        let web_socket = format!(
            "{}/api/chat?session_id={}",
            self.base.replacen("http", "ws", 1),
            urlencoding(id)
        );
        Ok(SessionDescriptor {
            id: id.to_string(),
            web_socket,
        })
    }
}

fn urlencoding(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect::<Vec<_>>()
        .join("")
}

fn card_language(language: &str) -> Result<()> {
    ensure(
        LANGUAGES.contains(&language),
        "Unsupported language.",
    )
}

fn card_key(key: &str) -> &str {
    match key {
        "habits" => "behavior",
        "vocabulary" => "speakingStyle",
        "initiative" => "behavior",
        "spontaneity" => "behavior",
        other => other,
    }
}

/// Build the normalized character object sent to Haru. Stable fields win over
/// learned fields, humor is omitted on serious or opted-out turns, and the
/// speaker's boundaries stay near the front of the prompt.
pub fn character_options(
    character: &Value,
    language: &str,
    personality: &Value,
    preview: bool,
    bot_name: &str,
) -> Result<Value> {
    card_language(language)?;
    let name: String = {
        let raw = character
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(bot_name);
        raw.chars().take(80).collect()
    };
    let serious = personality.get("serious").and_then(Value::as_bool) == Some(true);
    let banter_false = personality.get("banter").and_then(Value::as_bool) == Some(false);
    let omit_humor = serious || banter_false;
    let group = personality.get("group").and_then(Value::as_bool) == Some(true);
    let manual = personality.get("mode").and_then(Value::as_str) == Some("manual");
    let stable = object(personality.get("stable").unwrap_or(&Value::Null)).to_owned();
    let adaptive = if manual || group {
        Map::new()
    } else {
        object(personality.get("adaptive").unwrap_or(&Value::Null)).to_owned()
    };
    let mut stable = stable;
    let mut adaptive = adaptive;
    if omit_humor {
        stable.remove("humor");
        adaptive.remove("humor");
    }
    let description = character
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut base_parts = Vec::new();
    if !description.is_empty() {
        base_parts.push(description.to_string());
    }
    for key in [
        "traits",
        "speakingStyle",
        "humor",
        "expression",
        "behavior",
        "interests",
        "dislikes",
    ] {
        if key == "humor" && omit_humor {
            continue;
        }
        if let Some(value) = character.get(key).and_then(Value::as_str) {
            if !value.is_empty() {
                base_parts.push(format!("{key}: {value}"));
            }
        }
    }
    let prompt = stable
        .get("traits")
        .and_then(Value::as_str)
        .filter(|traits| !traits.is_empty())
        .map(|traits| format!("traits: {traits}"))
        .unwrap_or_default();
    let mut layer_parts = Vec::new();
    for (key, value) in &stable {
        if key != "traits" {
            if let Some(text) = value.as_str().filter(|text| !text.is_empty()) {
                layer_parts.push(format!("{key}: {text}"));
            }
        }
    }
    for (key, value) in &adaptive {
        let mapped = card_key(key);
        let occupied = stable.contains_key(key)
            || character
                .get(mapped)
                .and_then(Value::as_str)
                .is_some_and(|text| !text.is_empty());
        if let Some(text) = value.as_str().filter(|text| !text.is_empty()) {
            if !occupied {
                layer_parts.push(format!("Learned {key}: {text}"));
            }
        }
    }
    let bond = personality
        .get("bond")
        .cloned()
        .and_then(|bond| serde_json::from_value::<Bond>(bond).ok());
    let memory_brief = personality
        .get("memoryBrief")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let brief = personality_brief(&PersonalityOptions {
        language,
        stable: &stable,
        adaptive: &adaptive,
        mood: if group {
            None
        } else {
            personality.get("mood")
        },
        bond,
        banter: personality.get("banter").and_then(Value::as_bool).unwrap_or(false),
        serious,
        group,
        name: &name,
        language_mode: personality
            .get("languageMode")
            .and_then(Value::as_str)
            .unwrap_or("auto"),
        include_language: personality
            .get("includeLanguageDirective")
            .and_then(Value::as_bool)
            != Some(false),
    });
    let base = base_parts.join("\n");
    let layers = layer_parts.join("\n");
    let persona = [brief, prompt, base, layers, memory_brief.to_string()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let situation = if preview {
        if language == "de" {
            "Ein kurzes Gespräch zur Stimmprobe. Haru begrüßt die andere Person zuerst."
        } else {
            "A short voice preview. The character greets the other person first."
        }
    } else {
        character
            .get("situation")
            .and_then(Value::as_str)
            .filter(|situation| !situation.is_empty())
            .unwrap_or(if language == "de" {
                "Ein lockeres Gespräch."
            } else {
                "A conversation."
            })
    };
    let card = json!({
        "name": name,
        "persona": persona,
        "gender": character.get("gender").cloned().unwrap_or(Value::Null),
        "backchannel": character.get("backchannel").cloned().unwrap_or(Value::Null),
        "other_name": character.get("otherName").cloned().unwrap_or(Value::Null),
        "relationship": character.get("relationship").cloned().unwrap_or(Value::Null),
        "situation": situation,
    });
    let joined = card
        .as_object()
        .map(|object| {
            object
                .values()
                .map(|value| match value {
                    Value::String(text) => text.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                })
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    ensure(
        !reserved_tokens(&joined),
        "Reserved model tokens are not allowed.",
    )?;
    ensure(
        joined.chars().count() <= 4000,
        "Character and personality are too long for Haru. Shorten descriptions.",
    )?;
    Ok(card)
}

/// Render the upstream `/api/config` template with localized labels.
pub fn render_card(
    config: &Value,
    character: &Value,
    language: &str,
    personality: &Value,
    preview: bool,
    bot_name: &str,
) -> Result<String> {
    let template = config
        .get("card_templates")
        .and_then(|templates| templates.get(language))
        .ok_or_else(|| HaruError::new("Haru does not provide a template for this language."))?;
    let lead = template
        .get("lead")
        .and_then(Value::as_str)
        .filter(|lead| !lead.is_empty())
        .ok_or_else(|| HaruError::new("Haru does not provide a template for this language."))?;
    let headers = template
        .get("headers")
        .and_then(Value::as_object)
        .ok_or_else(|| HaruError::new("Haru does not provide a template for this language."))?;
    let card = character_options(character, language, personality, preview, bot_name)?;
    let mut lines = vec![lead.to_string()];
    for key in [
        "persona",
        "name",
        "gender",
        "backchannel",
        "other_name",
        "relationship",
        "situation",
    ] {
        let mut value = card.get(key).cloned().unwrap_or(Value::Null);
        if key == "gender" || key == "backchannel" {
            if let Some(mapped) = value
                .as_str()
                .and_then(|value| template.get(key).and_then(|map| map.get(value)))
                .and_then(Value::as_str)
            {
                value = Value::from(mapped);
            }
        }
        let shown = match &value {
            Value::String(text) if !text.is_empty() => text.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        if !shown.is_empty() {
            if let Some(header) = headers.get(key).and_then(Value::as_str) {
                if !header.is_empty() {
                    lines.push(header.to_string());
                    lines.push(shown);
                }
            }
        }
    }
    let result = lines.join("\n");
    let limit = config
        .get("system_prompt_max_chars")
        .and_then(Value::as_u64)
        .unwrap_or(4000)
        .min(4000) as usize;
    ensure(
        result.chars().count() <= limit,
        "Character and personality are too long for Haru. Shorten descriptions.",
    )?;
    ensure(
        !reserved_tokens(&result),
        "Reserved model tokens are not allowed.",
    )?;
    Ok(result)
}

/// One validated Ogg page, with its 48 kHz Opus granule position.
#[derive(Debug, Clone)]
pub struct OggPage {
    pub bytes: Vec<u8>,
    pub granule: i64,
}

/// Parse Ogg pages without decoding audio. Every page must be complete.
pub fn ogg_pages(bytes: &[u8]) -> Result<Vec<OggPage>> {
    let mut out = Vec::new();
    let mut at = 0_usize;
    while at < bytes.len() {
        ensure(
            at + 27 <= bytes.len()
                && &bytes[at..at + 4] == b"OggS"
                && bytes[at + 4] == 0,
            "Invalid Ogg stream.",
        )?;
        let segments = bytes[at + 26] as usize;
        ensure(at + 27 + segments <= bytes.len(), "Incomplete Ogg lacing table.")?;
        let mut size = 27 + segments;
        for index in 0..segments {
            size += bytes[at + 27 + index] as usize;
        }
        ensure(at + size <= bytes.len(), "Incomplete Ogg page.")?;
        let granule = i64::from_le_bytes(
            bytes[at + 6..at + 14]
                .try_into()
                .map_err(|_| HaruError::new("Invalid Ogg stream."))?,
        );
        out.push(OggPage {
            bytes: bytes[at..at + size].to_vec(),
            granule,
        });
        at += size;
    }
    Ok(out)
}

/// A preview command plan. `connected` stays false: only a live capture may
/// flip it, and this module never fakes that success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewPlan {
    pub seconds: u32,
    pub websocket: String,
    pub pages: usize,
    pub max_bytes: usize,
    pub steps: Vec<String>,
    pub connected: bool,
}

impl PreviewPlan {
    pub fn value(&self) -> Value {
        json!({
            "seconds": self.seconds,
            "webSocket": self.websocket,
            "pages": self.pages,
            "maxBytes": self.max_bytes,
            "steps": self.steps,
            "connected": self.connected,
        })
    }
}

/// Validate a loopback Haru preview transport and the silence input. The plan
/// is executable by a host with a WebSocket library; this module deliberately
/// carries no gateway and returns `connected: false`.
pub fn preview_plan(
    session: &SessionDescriptor,
    silence_ogg: &[u8],
    seconds: u32,
) -> Result<PreviewPlan> {
    ensure(
        (4..=20).contains(&seconds),
        "Preview duration must be 4–20 seconds.",
    )?;
    let pages = ogg_pages(silence_ogg)?;
    ensure(pages.len() > 2, "Preview input lacks Opus pages.")?;
    let url = Url::parse(&session.web_socket)
        .map_err(|_| HaruError::new("Invalid Haru transport."))?;
    ensure(
        loopback(&url)
            && matches!(url.scheme(), "ws" | "wss")
            && url.path() == "/api/chat",
        "Invalid Haru transport.",
    )?;
    Ok(PreviewPlan {
        seconds,
        websocket: session.web_socket.clone(),
        pages: pages.len(),
        max_bytes: 4 * 1024 * 1024,
        steps: vec![
            "Wait for Haru to become ready.".to_string(),
            "Create the preview session with a superscript-free character card.".to_string(),
            "Send one Opus packet at a time, paced by its Ogg granule.".to_string(),
            format!("Collect audio for up to {seconds} seconds and 4 MiB."),
            "Decode to 24 kHz mono PCM and reject silence.".to_string(),
        ],
        connected: false,
    })
}


/// Capture a real Haru preview over the loopback WebSocket transport.
///
/// Returns the Ogg/Opus bytes produced by Haru. The caller still decodes them
/// to 24 kHz mono PCM and checks audibility; this function never claims that a
/// connection happened unless the WebSocket handshake succeeded.
pub async fn capture_ogg(
    session: &SessionDescriptor,
    silence_ogg: &[u8],
    seconds: u32,
    timeout_ms: u64,
) -> Result<Vec<u8>> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let plan = preview_plan(session, silence_ogg, seconds)?;
    let pages = ogg_pages(silence_ogg)?;
    let target_granule = ((seconds.saturating_sub(1)) as f64 * 0.7 * 48_000.0) as i64;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(5_000));
    let (socket, _) = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio_tungstenite::connect_async(plan.websocket.clone()),
    )
    .await
    .map_err(|_| HaruError::new("Cannot connect to Haru preview transport."))?
    .map_err(|_| HaruError::new("Cannot connect to Haru preview transport."))?;
    let (mut sink, mut stream) = socket.split();

    let mut started = false;
    let mut sent = 0_usize;
    let mut next_send = tokio::time::Instant::now();
    let mut chunks: Vec<u8> = Vec::new();
    let mut settle = tokio::time::Instant::now() + std::time::Duration::from_secs(90);

    loop {
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::select! {
            message = stream.next() => {
                let Some(message) = message else {
                    break;
                };
                let Ok(message) = message else {
                    break;
                };
                match message {
                    Message::Binary(bytes) => {
                        if bytes.is_empty() {
                            continue;
                        }
                        match bytes[0] {
                            0 => {
                                if !started {
                                    started = true;
                                    next_send = tokio::time::Instant::now();
                                }
                            }
                            1 => {
                                if bytes.len() <= 1 { continue; }
                                chunks.extend_from_slice(&bytes[1..]);
                                if chunks.len() > plan.max_bytes {
                                    return Err(HaruError::new("Haru preview exceeded the audio limit."));
                                }
                                let granule = ogg_pages(&chunks).ok().and_then(|pages| pages.last().map(|page| page.granule)).unwrap_or(0);
                                if sent >= pages.len().saturating_sub(1) && granule >= target_granule {
                                    settle = tokio::time::Instant::now();
                                }
                            }
                            2 => {
                                if bytes[1..].starts_with(b"[error]") {
                                    return Err(HaruError::new("Haru reported a session error."));
                                }
                            }
                            _ => {}
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(settle) => {
                if !chunks.is_empty() && sent >= pages.len().saturating_sub(1) {
                    break;
                }
                if chunks.is_empty() {
                    return Err(HaruError::new("Haru generated no audio."));
                }
            }
            _ = tokio::time::sleep_until(next_send), if started && sent < pages.len() => {
                let page = &pages[sent];
                let mut message = Vec::with_capacity(page.bytes.len() + 1);
                message.push(1);
                message.extend_from_slice(&page.bytes);
                sink.send(Message::Binary(message)).await
                    .map_err(|_| HaruError::new("Haru preview transport closed."))?;
                let previous = if sent > 0 { pages[sent - 1].granule } else { 0 };
                let delta = if page.granule > previous { (page.granule - previous) as f64 / 48.0 } else { 0.0 };
                sent += 1;
                next_send = tokio::time::Instant::now()
                    + std::time::Duration::from_millis(delta.clamp(0.0, 200.0) as u64);
            }
        }
    }

    if chunks.is_empty() {
        return Err(HaruError::new("Haru generated no audio."));
    }
    let _ = sink.close().await;
    Ok(chunks)
}
/// Alias for preview_plan used by the control layer.
pub fn plan_preview(
    session: &SessionDescriptor,
    silence_ogg: &[u8],
    seconds: u32,
) -> Result<PreviewPlan> {
    preview_plan(session, silence_ogg, seconds)
}

/// Check readiness and create a session, then validate the preview plan.
/// A missing readiness flag is an error, never an optimistic success.
pub async fn prepare_preview(
    haru: &HaruClient,
    character: &Value,
    personality: &Value,
    voice: &Value,
    reference: &[u8],
    silence_ogg: &[u8],
    seconds: u32,
) -> Result<(SessionDescriptor, PreviewPlan)> {
    let ready = haru.ready().await?;
    ensure(
        ready.get("ready").and_then(Value::as_bool) == Some(true),
        "Haru is not ready.",
    )?;
    let session = haru
        .session(character, voice, reference, personality, true, "")
        .await?;
    let plan = preview_plan(&session, silence_ogg, seconds)?;
    Ok((session, plan))
}

/// Test Studio state machine, ported from `src/test-studio.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestModels {
    pub asr_id: String,
    pub dialog_id: String,
    pub tts_id: String,
    pub wav_path: Option<String>,
}

impl TestModels {
    pub fn from_value(value: &Value) -> std::result::Result<Self, TestStudioError> {
        let read = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let wav = value.get("wavPath").cloned().unwrap_or(Value::Null);
        let wav_path = match wav {
            Value::Null => None,
            Value::String(path) if path.chars().count() <= 2048 && !path.contains('\0') => {
                Some(path)
            }
            _ => return Err(TestStudioError::new("Invalid audio path.")),
        };
        Ok(Self {
            asr_id: read("asrId"),
            dialog_id: read("dialogId"),
            tts_id: read("ttsId"),
            wav_path,
        })
    }

    pub fn value(&self) -> Value {
        json!({
            "asrId": self.asr_id,
            "dialogId": self.dialog_id,
            "ttsId": self.tts_id,
            "wavPath": self.wav_path,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestStudioError(String);

impl TestStudioError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TestStudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TestStudioError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestPhase {
    Idle,
    Preparing,
    Listening,
    Thinking,
    Speaking,
    Done,
    Error,
}

impl TestPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Preparing => "preparing",
            Self::Listening => "listening",
            Self::Thinking => "thinking",
            Self::Speaking => "speaking",
            Self::Done => "done",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub transcript: String,
    pub audio_sec: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TestResult {
    pub input_audio_sec: f64,
    pub asr_sec: f64,
    pub dialog_sec: f64,
    pub tts_first_sec: f64,
    pub tts_complete_sec: f64,
    pub first_audio_sec: f64,
    pub total_sec: f64,
    pub output_audio_sec: f64,
    pub mode: &'static str,
}

impl TestResult {
    pub fn value(&self) -> Value {
        json!({
            "inputAudioSec": self.input_audio_sec,
            "asrSec": self.asr_sec,
            "dialogSec": self.dialog_sec,
            "ttsFirstSec": self.tts_first_sec,
            "ttsCompleteSec": self.tts_complete_sec,
            "firstAudioSec": self.first_audio_sec,
            "totalSec": self.total_sec,
            "outputAudioSec": self.output_audio_sec,
            "mode": self.mode,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TestStudioStatus {
    pub running: bool,
    pub phase: TestPhase,
    pub models: Option<TestModels>,
    pub started: Option<i64>,
    pub result: Option<TestResult>,
    pub error: Option<String>,
    pub finished: Option<i64>,
}

impl TestStudioStatus {
    pub fn idle() -> Self {
        Self {
            running: false,
            phase: TestPhase::Idle,
            models: None,
            started: None,
            result: None,
            error: None,
            finished: None,
        }
    }

    pub fn value(&self) -> Value {
        let mut out = Map::new();
        out.insert("running".to_string(), Value::Bool(self.running));
        out.insert("phase".to_string(), Value::from(self.phase.as_str()));
        if let Some(models) = &self.models {
            out.insert("models".to_string(), models.value());
        }
        if let Some(started) = self.started {
            out.insert("started".to_string(), Value::from(started));
        }
        if let Some(result) = &self.result {
            out.insert("result".to_string(), result.value());
        }
        if let Some(error) = &self.error {
            out.insert("error".to_string(), Value::from(error.clone()));
        }
        if let Some(finished) = self.finished {
            out.insert("finished".to_string(), Value::from(finished));
        }
        Value::Object(out)
    }
}

/// Host callbacks for one sequential measurement. No Discord or gateway is
/// involved; the production implementation wires the real model managers.
#[async_trait]
pub trait TestStudioBackend: Send + Sync {
    fn is_busy(&self) -> bool;
    fn now(&self) -> f64;
    fn sample_rate(&self) -> u32 {
        24_000
    }
    fn tts_timeout_ms(&self) -> u64 {
        180_000
    }
    fn reserve(&self) {}
    fn release(&self) {}
    async fn prepare(&self, _models: &TestModels) -> std::result::Result<(), String> {
        Ok(())
    }
    async fn transcribe(
        &self,
        _asr_id: &str,
        _wav_path: Option<&str>,
    ) -> std::result::Result<Transcript, String>;
    async fn reply(&self, _transcript: &str) -> std::result::Result<String, String>;
    fn synthesize<'a>(
        &'a self,
        _text: &'a str,
    ) -> BoxStream<'a, std::result::Result<Vec<u8>, String>>;
}

pub struct TestStudio {
    backend: Arc<dyn TestStudioBackend>,
    status: Mutex<TestStudioStatus>,
    notify: tokio::sync::Notify,
    cancel: Mutex<CancellationToken>,
    reserved: AtomicBool,
}

impl TestStudio {
    pub fn new(backend: Arc<dyn TestStudioBackend>) -> Self {
        Self {
            backend,
            status: Mutex::new(TestStudioStatus::idle()),
            notify: tokio::sync::Notify::new(),
            cancel: Mutex::new(CancellationToken::new()),
            reserved: AtomicBool::new(false),
        }
    }

    fn release_once(&self) {
        if self.reserved.swap(false, Ordering::SeqCst) {
            self.backend.release();
        }
    }

    pub fn status(&self) -> TestStudioStatus {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_else(|_| TestStudioStatus::idle())
    }

    pub fn status_value(&self) -> Value {
        self.status().value()
    }

    fn update<F: FnOnce(&mut TestStudioStatus)>(&self, update: F) {
        if let Ok(mut status) = self.status.lock() {
            update(&mut status);
        }
    }

    fn finish_error(&self, message: impl Into<String>) {
        let message = message.into();
        self.update(|status| {
            status.running = false;
            status.phase = TestPhase::Error;
            status.error = Some(message.chars().take(300).collect());
            status.finished = Some((self.backend.now()) as i64);
        });
        self.release_once();
        self.notify.notify_one();
    }

    /// Start one measurement. Validation is synchronous; the measurement runs
    /// in the background and releases its reservation in every outcome.
    pub fn start(
        self: &Arc<Self>,
        models: &Value,
    ) -> std::result::Result<TestStudioStatus, TestStudioError> {
        let current = self.status();
        if current.running || self.backend.is_busy() {
            return Err(TestStudioError::new(
                "End the call, preview or model operation before the test.",
            ));
        }
        let models = TestModels::from_value(models)?;
        if models.asr_id.is_empty() || models.dialog_id.is_empty() || models.tts_id.is_empty()
            || models.asr_id.chars().count() > 100
            || models.dialog_id.chars().count() > 100
            || models.tts_id.chars().count() > 100
        {
            return Err(TestStudioError::new(
                "Choose an ASR, conversation and TTS model.",
            ));
        }
        self.backend.reserve();
        self.reserved.store(true, Ordering::SeqCst);
        let token = CancellationToken::new();
        if let Ok(mut cancel) = self.cancel.lock() {
            *cancel = token.clone();
        }
        let started = self.backend.now() as i64;
        self.update(|status| {
            status.running = true;
            status.phase = TestPhase::Preparing;
            status.models = Some(models.clone());
            status.started = Some(started);
            status.result = None;
            status.error = None;
            status.finished = None;
        });
        let studio = self.clone();
        let task_models = models.clone();
        tokio::spawn(async move {
            studio.run(task_models, token).await;
        });
        Ok(self.status())
    }

    /// Stop a running measurement. The background task observes the
    /// cancellation token and never overwrites this result afterwards.
    pub fn stop(&self) -> TestStudioStatus {
        let running = self.status().running;
        if running {
            if let Ok(cancel) = self.cancel.lock() {
                cancel.cancel();
            }
            self.update(|status| {
                status.running = false;
                status.phase = TestPhase::Idle;
                status.result = None;
                status.error = None;
                status.finished = Some(self.backend.now() as i64);
            });
            self.release_once();
            self.notify.notify_one();
        }
        self.status()
    }

    async fn run(self: Arc<Self>, models: TestModels, token: CancellationToken) {
        let backend = self.backend.clone();
        let outcome: std::result::Result<TestResult, String> = async {
            let prepared = tokio::select! {
                _ = token.cancelled() => return Err("The voice test was stopped.".to_string()),
                result = backend.prepare(&models) => result,
            };
            prepared?;
            self.update(|status| status.phase = TestPhase::Listening);
            let asr_start = backend.now();
            let input = tokio::select! {
                _ = token.cancelled() => return Err("The voice test was stopped.".to_string()),
                result = backend.transcribe(&models.asr_id, models.wav_path.as_deref()) => result,
            }?;
            if input.transcript.trim().is_empty() {
                return Err("Speech recognition returned no text.".to_string());
            }
            let after_asr = backend.now();
            self.update(|status| status.phase = TestPhase::Thinking);
            let answer = tokio::select! {
                _ = token.cancelled() => return Err("The voice test was stopped.".to_string()),
                result = backend.reply(input.transcript.trim()) => result,
            }?;
            if answer.trim().is_empty() {
                return Err("The conversation model returned no answer.".to_string());
            }
            let after_dialog = backend.now();
            self.update(|status| status.phase = TestPhase::Speaking);
            let mut stream = backend.synthesize(&answer);
            let mut first_audio: Option<f64> = None;
            let mut bytes = 0_usize;
            let timeout = Duration::from_millis(backend.tts_timeout_ms().max(1));
            loop {
                let next = tokio::select! {
                    _ = token.cancelled() => return Err("The voice test was stopped.".to_string()),
                    result = tokio::time::timeout(timeout, stream.next()) => result,
                };
                match next {
                    Err(_) => return Err("The voice model timed out.".to_string()),
                    Ok(None) => break,
                    Ok(Some(Err(_))) => return Err("The voice model failed.".to_string()),
                    Ok(Some(Ok(chunk))) => {
                        if !chunk.is_empty() {
                            if first_audio.is_none() {
                                first_audio = Some(backend.now());
                            }
                            bytes += chunk.len();
                        }
                    }
                }
            }
            let end = backend.now();
            let Some(first_audio) = first_audio else {
                return Err("The voice model produced no audio.".to_string());
            };
            if bytes == 0 {
                return Err("The voice model produced no audio.".to_string());
            }
            let sec = |milliseconds: f64| {
                ((milliseconds / 1000.0) * 1000.0).round() / 1000.0
            };
            Ok(TestResult {
                input_audio_sec: input.audio_sec,
                asr_sec: sec(after_asr - asr_start),
                dialog_sec: sec(after_dialog - after_asr),
                tts_first_sec: sec(first_audio - after_dialog),
                tts_complete_sec: sec(end - after_dialog),
                first_audio_sec: sec(first_audio - asr_start),
                total_sec: sec(end - asr_start),
                output_audio_sec: ((bytes as f64 / (2.0 * backend.sample_rate() as f64)) * 1000.0)
                    .round()
                    / 1000.0,
                mode: if models.tts_id.starts_with("tts-api-") {
                    "api-sequential"
                } else {
                    "offline-sequential"
                },
            })
        }
        .await;
        if token.is_cancelled() {
            return;
        }
        match outcome {
            Ok(result) => {
                self.update(|status| {
                    status.result = Some(result);
                    status.running = false;
                    status.phase = TestPhase::Done;
                    status.finished = Some(backend.now() as i64);
                });
                self.release_once();
                self.notify.notify_one();
            }
            Err(message) => self.finish_error(message),
        }
    }

    /// Wait until no measurement is running. Safe against a missed notify.
    pub async fn wait(&self) -> TestStudioStatus {
        loop {
            let notified = self.notify.notified();
            let status = self.status();
            if !status.running {
                return status;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    fn template() -> Value {
        json!({
            "lead":"Lead",
            "headers":{
                "persona":"Persona","name":"Name","gender":"Gender",
                "backchannel":"Backchannels","other_name":"Other",
                "relationship":"Relationship","situation":"Situation"
            },
            "gender":{"female":"female","male":"male"},
            "backchannel":{"mid":"moderate"}
        })
    }

    fn config() -> Value {
        json!({
            "card_templates":{"en":template(),"de":template()},
            "system_prompt_max_chars":4000
        })
    }

    #[test]
    fn stable_character_fields_win_over_learned_ones() {
        let card = character_options(
            &json!({"name":"Haru","humor":"Dry","language":"de","backchannel":"mid"}),
            "de",
            &json!({
                "mode":"hybrid",
                "stable":{"traits":"kind"},
                "adaptive":{"humor":"wild","traits":"cold","vocabulary":"casual"}
            }),
            false,
            "",
        )
        .unwrap();
        let persona = card["persona"].as_str().unwrap();
        assert!(persona.contains("Dry"));
        assert!(persona.contains("kind"));
        assert!(persona.contains("casual"));
        assert!(!persona.contains("wild"));
        assert!(!persona.contains("cold"));
        let rendered = render_card(
            &config(),
            &json!({"name":"Haru","humor":"Dry","language":"de","backchannel":"mid"}),
            "de",
            &json!({
                "mode":"hybrid",
                "stable":{"traits":"kind"},
                "adaptive":{"humor":"wild","traits":"cold","vocabulary":"casual"}
            }),
            false,
            "",
        )
        .unwrap();
        assert!(rendered.contains("Dry"));
        assert!(rendered.contains("moderate"));
        assert!(!rendered.contains("wild"));
    }

    #[test]
    fn german_cards_have_a_german_default_situation() {
        assert_eq!(
            character_options(&json!({"name":"Haru","language":"de"}), "de", &json!({}), false, "")
                .unwrap()["situation"],
            "Ein lockeres Gespräch."
        );
        assert_eq!(
            character_options(&json!({"name":"Haru","language":"en"}), "en", &json!({}), false, "")
                .unwrap()["situation"],
            "A conversation."
        );
        assert_eq!(
            character_options(&json!({"name":"Haru"}), "en", &json!({}), true, "")
                .unwrap()["situation"],
            "A short voice preview. The character greets the other person first."
        );
    }

    #[test]
    fn unsupported_templates_languages_and_reserved_tokens_are_refused() {
        assert!(render_card(&config(), &json!({"name":"Haru"}), "ja", &json!({}), false, "").is_err());
        assert!(render_card(&config(), &json!({"name":"<|im_start|>"}), "en", &json!({}), false, "").is_err());
        assert!(character_options(&json!({"name":"Haru"}), "xx", &json!({}), false, "").is_err());
        assert!(character_options(
            &json!({"name":"Haru","description":"x".repeat(4100)}),
            "en",
            &json!({}),
            false,
            ""
        )
        .is_err());
    }

    #[test]
    fn group_and_opted_out_cards_hide_private_humor_and_bond_details() {
        let close = json!({"familiarity":72,"sessions":43,"seconds":5400});
        let card = character_options(
            &json!({"humor":"Tease them"}),
            "en",
            &json!({
                "group":true,"banter":false,"bond":close,
                "stable":{"humor":"Always roast them"},
                "adaptive":{"traits":"private traits"}
            }),
            false,
            "",
        )
        .unwrap();
        let persona = card["persona"].as_str().unwrap();
        assert!(!persona.contains("Always roast"));
        assert!(!persona.contains("Tease them"));
        assert!(!persona.contains("private traits"));
        assert!(!persona.contains("43 sessions"));
        assert!(persona.contains("No private details"));
    }

    #[test]
    fn loopback_transport_accepts_only_credentials_free_localhost() {
        assert!(HaruClient::new("http://127.0.0.1:8998").is_ok());
        assert!(HaruClient::new("http://localhost:8998/").is_ok());
        assert!(HaruClient::new("http://[::1]:8998").is_ok());
        assert!(HaruClient::new("https://public.example.com").is_err());
        assert!(HaruClient::new("http://user:pass@127.0.0.1:8998").is_err());
        assert!(HaruClient::new("http://127.0.0.1:8998/path").is_err());
        assert!(HaruClient::new("http://127.0.0.1:8998/?q=1").is_err());
    }

    struct FakeTransport {
        requests: StdMutex<Vec<(String, String, Value)>>,
        config: Value,
    }

    #[async_trait]
    impl HaruTransport for FakeTransport {
        async fn get_json(&self, url: &str) -> std::result::Result<Value, String> {
            self.requests
                .lock()
                .unwrap()
                .push(("GET".to_string(), url.to_string(), Value::Null));
            Ok(self.config.clone())
        }
        async fn post_json(&self, url: &str, body: &Value) -> std::result::Result<Value, String> {
            self.requests.lock().unwrap().push((
                "POST".to_string(),
                url.to_string(),
                body.clone(),
            ));
            Ok(json!({"id":"session1"}))
        }
        async fn post_bytes(&self, url: &str, body: &[u8]) -> std::result::Result<Value, String> {
            self.requests.lock().unwrap().push((
                "BYTES".to_string(),
                url.to_string(),
                Value::from(body.len()),
            ));
            Ok(json!({"id":"ref1","seconds":4}))
        }
    }

    #[tokio::test]
    async fn session_uses_the_documented_endpoints_reference_and_guidance() {
        let transport = Arc::new(FakeTransport {
            requests: StdMutex::new(Vec::new()),
            config: config(),
        });
        let haru = HaruClient::with_transport("http://127.0.0.1:8998", transport.clone()).unwrap();
        let descriptor = haru
            .session(
                &json!({"name":"Haru","language":"de"}),
                &json!({"language":"en","native":{"guidanceScale":1.7}}),
                b"test",
                &json!({}),
                false,
                "",
            )
            .await
            .unwrap();
        assert_eq!(descriptor.id, "session1");
        assert!(descriptor.web_socket.starts_with("ws://127.0.0.1:8998/api/chat?session_id="));
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[0].1.ends_with("/api/config"));
        assert!(requests[1].1.ends_with("/api/reference_audio"));
        assert_eq!(requests[1].2, json!(4));
        assert_eq!(requests[2].2["reference_audio_id"], "ref1");
        assert_eq!(requests[2].2["guidance_scale"], 1.7);
    }

    fn ogg_page(granule: i64, payload: usize) -> Vec<u8> {
        let segments = (payload / 255 + 1).min(255);
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS");
        page.push(0); // version
        page.push(0); // header type
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&[0; 12]); // serial, sequence, checksum
        page.push(segments as u8);
        let mut left = payload;
        for _ in 0..segments {
            let size = left.min(255);
            page.push(size as u8);
            left -= size;
        }
        page.extend(std::iter::repeat_n(0_u8, payload));
        page
    }

    fn silence() -> Vec<u8> {
        let mut bytes = Vec::new();
        for index in 0..12 {
            bytes.extend(ogg_page(index as i64 * 960, 20));
        }
        bytes
    }

    #[test]
    fn ogg_parser_rejects_truncation_and_keeps_granules() {
        let bytes = silence();
        let pages = ogg_pages(&bytes).unwrap();
        assert_eq!(pages.len(), 12);
        assert_eq!(pages[3].granule, 2880);
        assert!(ogg_pages(&bytes[..bytes.len() - 3]).is_err());
    }

    #[test]
    fn preview_plan_never_claims_a_connection() {
        let session = SessionDescriptor {
            id: "session1".to_string(),
            web_socket: "ws://127.0.0.1:8998/api/chat?session_id=session1".to_string(),
        };
        let plan = preview_plan(&session, &silence(), 12).unwrap();
        assert!(!plan.connected);
        assert_eq!(plan.pages, 12);
        assert_eq!(plan.max_bytes, 4 * 1024 * 1024);
        assert!(preview_plan(&session, &silence(), 3).is_err());
        let public = SessionDescriptor {
            web_socket: "ws://example.com/api/chat?session_id=x".to_string(),
            ..session
        };
        assert!(preview_plan(&public, &silence(), 12).is_err());
        assert!(preview_plan(
            &SessionDescriptor {
                web_socket: "ws://127.0.0.1:8998/other".to_string(),
                ..public
            },
            &silence(),
            12
        )
        .is_err());
    }

    #[derive(Default)]
    struct StudioState {
        time: StdMutex<f64>,
        reserved: StdMutex<i32>,
        received: StdMutex<String>,
        calls: StdMutex<Vec<&'static str>>,
        prepare_fails: StdMutex<bool>,
        timeout: StdMutex<bool>,
        busy: StdMutex<bool>,
    }

    struct StudioFake {
        state: Arc<StudioState>,
    }

    #[async_trait]
    impl TestStudioBackend for StudioFake {
        fn is_busy(&self) -> bool {
            *self.state.busy.lock().unwrap()
        }
        fn now(&self) -> f64 {
            *self.state.time.lock().unwrap()
        }
        fn tts_timeout_ms(&self) -> u64 {
            if *self.state.timeout.lock().unwrap() {
                5
            } else {
                180_000
            }
        }
        fn reserve(&self) {
            *self.state.reserved.lock().unwrap() += 1;
        }
        fn release(&self) {
            *self.state.reserved.lock().unwrap() -= 1;
        }
        async fn prepare(&self, _models: &TestModels) -> std::result::Result<(), String> {
            if *self.state.prepare_fails.lock().unwrap() {
                return Err("Missing reference".to_string());
            }
            *self.state.time.lock().unwrap() = 10_000.0;
            Ok(())
        }
        async fn transcribe(
            &self,
            _asr_id: &str,
            _wav_path: Option<&str>,
        ) -> std::result::Result<Transcript, String> {
            self.state.calls.lock().unwrap().push("asr");
            *self.state.time.lock().unwrap() += 500.0;
            Ok(Transcript {
                audio_sec: 3.0,
                transcript: "How are you?".to_string(),
            })
        }
        async fn reply(&self, text: &str) -> std::result::Result<String, String> {
            self.state.calls.lock().unwrap().push("dialog");
            assert_eq!(text, "How are you?");
            *self.state.time.lock().unwrap() += 1000.0;
            Ok("Fine, thanks.".to_string())
        }
        fn synthesize<'a>(
            &'a self,
            text: &'a str,
        ) -> BoxStream<'a, std::result::Result<Vec<u8>, String>> {
            self.state.calls.lock().unwrap().push("tts");
            *self.state.received.lock().unwrap() = text.to_string();
            if *self.state.timeout.lock().unwrap() {
                return Box::pin(futures_util::stream::pending());
            }
            let chunks = vec![Ok(vec![0_u8; 24_000]), Ok(vec![0_u8; 24_000])];
            Box::pin(futures_util::stream::iter(chunks))
        }
    }

    fn studio() -> (Arc<TestStudio>, Arc<StudioState>) {
        let state = Arc::new(StudioState::default());
        let backend = Arc::new(StudioFake {
            state: state.clone(),
        });
        (Arc::new(TestStudio::new(backend)), state)
    }

    fn models() -> Value {
        json!({"asrId":"asr-a","dialogId":"dialog-b","ttsId":"tts-c"})
    }

    #[tokio::test]
    async fn studio_connects_transcript_dialog_and_voice_and_measures_stages() {
        let (studio, state) = studio();
        let started = studio.start(&models()).unwrap();
        assert_eq!(started.phase, TestPhase::Preparing);
        assert_eq!(*state.reserved.lock().unwrap(), 1);
        let status = studio.wait().await;
        assert_eq!(status.phase, TestPhase::Done);
        assert_eq!(*state.calls.lock().unwrap(), vec!["asr", "dialog", "tts"]);
        assert_eq!(*state.received.lock().unwrap(), "Fine, thanks.");
        assert_eq!(*state.reserved.lock().unwrap(), 0);
        let result = status.result.unwrap();
        assert_eq!(result.input_audio_sec, 3.0);
        assert_eq!(result.asr_sec, 0.5);
        assert_eq!(result.dialog_sec, 1.0);
        assert_eq!(result.tts_first_sec, 0.0);
        assert_eq!(result.tts_complete_sec, 0.0);
        assert_eq!(result.first_audio_sec, 1.5);
        assert_eq!(result.total_sec, 1.5);
        assert_eq!(result.output_audio_sec, 1.0);
        assert_eq!(result.mode, "offline-sequential");
    }

    #[tokio::test]
    async fn studio_reports_failure_and_releases_the_reservation() {
        let (studio, state) = studio();
        *state.prepare_fails.lock().unwrap() = true;
        studio.start(&models()).unwrap();
        let status = studio.wait().await;
        assert_eq!(status.phase, TestPhase::Error);
        assert!(status.error.unwrap().contains("Missing reference"));
        assert_eq!(*state.reserved.lock().unwrap(), 0);
        *state.prepare_fails.lock().unwrap() = false;
        studio.start(&models()).unwrap();
        assert_eq!(studio.wait().await.phase, TestPhase::Done);
    }

    #[tokio::test]
    async fn studio_rejects_incomplete_models_and_busy_calls() {
        let (studio, state) = studio();
        assert!(studio.start(&json!({"asrId":"x"})).is_err());
        *state.busy.lock().unwrap() = true;
        assert!(studio.start(&models()).is_err());
        *state.busy.lock().unwrap() = false;
        assert!(studio.start(&json!({"asrId":"a","dialogId":"b","ttsId":"c","wavPath":"bad\0"})).is_err());
    }

    #[tokio::test]
    async fn studio_voice_timeout_cancels_and_releases() {
        let (studio, state) = studio();
        *state.timeout.lock().unwrap() = true;
        studio.start(&models()).unwrap();
        let status = studio.wait().await;
        assert_eq!(status.phase, TestPhase::Error);
        assert!(status.error.unwrap().contains("timed out"));
        assert_eq!(*state.reserved.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn studio_stop_cancels_the_run_and_releases_once() {
        let (studio, state) = studio();
        *state.timeout.lock().unwrap() = true;
        studio.start(&models()).unwrap();
        let stopped = studio.stop();
        assert!(!stopped.running);
        assert_eq!(stopped.phase, TestPhase::Idle);
        assert_eq!(*state.reserved.lock().unwrap(), 0);
        assert!(!studio.wait().await.running);
        assert_eq!(*state.reserved.lock().unwrap(), 0);
    }
}