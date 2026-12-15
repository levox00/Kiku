//! Existing provider voice samples, ported from `src/models/voice-preview.js`.

use base64::Engine;
use serde_json::Value;
use url::Url;

const MAX_BYTES: usize = 6 * 1024 * 1024;

fn fish_host(host: &str) -> bool {
    matches!(host, "platform.r2.fish.audio" | "cdn.fish.audio" | "assets.fish.audio")
}

fn eleven_host(url: &Url) -> bool {
    if url.host_str() == Some("storage.googleapis.com")
        && url.path().starts_with("/eleven-public-prod/")
    {
        return true;
    }
    if matches!(
        url.host_str(),
        Some("api.us.elevenlabs.io" | "api.eu.elevenlabs.io" | "api.elevenlabs.io")
    ) && url.path().starts_with("/v1/voices/")
        && url.path().ends_with("/previews/audio")
    {
        return true;
    }
    matches!(
        url.host_str(),
        Some("cdn.elevenlabs.io" | "eleven-public-prod.storage.googleapis.com")
    )
}

/// Return a validated provider sample URL, or `None` for anything else.
pub fn sample_url(provider: &str, item: &Value) -> Option<String> {
    let fish = provider == "api-fish";
    if !fish && provider != "api-elevenlabs" {
        return None;
    }
    if fish {
        if item.get("dmca_taken_down").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        if let Some(state) = item.get("state").and_then(Value::as_str) {
            if !matches!(state, "trained" | "ready") {
                return None;
            }
        }
    }
    let candidates: Vec<&str> = if fish {
        item.get("samples")
            .and_then(Value::as_array)
            .map(|samples| {
                samples
                    .iter()
                    .filter_map(|sample| sample.get("audio").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        item.get("preview_url").and_then(Value::as_str).into_iter().collect()
    };
    for raw in candidates {
        if raw.len() > 4096 {
            continue;
        }
        let Ok(url) = Url::parse(raw) else {
            continue;
        };
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
            continue;
        }
        let host = url.host_str().unwrap_or("");
        if (fish && fish_host(host)) || (!fish && eleven_host(&url)) {
            return Some(url.to_string());
        }
    }
    None
}

fn detected_format(bytes: &[u8]) -> &'static str {
    match bytes.get(..4) {
        Some(b"RIFF") => "wav",
        Some(b"OggS") => "ogg",
        _ => "mp3",
    }
}

/// Download a sample and decode at most 8 s of 24 kHz mono s16le PCM.
pub async fn preview_pcm(
    http: &reqwest::Client,
    url: &str,
    ffmpeg: &str,
) -> std::result::Result<String, String> {
    let response = http.get(url).send().await.map_err(|_| "Sample unavailable.".to_string())?;
    if !response.status().is_success() {
        return Err("Sample unavailable.".to_string());
    }
    if response.content_length().is_some_and(|length| length as usize > MAX_BYTES) {
        return Err("Sample too large.".to_string());
    }
    let audio = response.bytes().await.map_err(|_| "Sample unavailable.".to_string())?;
    if audio.len() > MAX_BYTES {
        return Err("Sample too large.".to_string());
    }
    let format = detected_format(&audio);
    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args([
            "-hide_banner", "-loglevel", "error", "-nostdin", "-protocol_whitelist", "pipe", "-f", format,
            "-i", "pipe:0", "-vn", "-t", "8", "-ac", "1", "-ar", "24000", "-f", "s16le", "pipe:1",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|_| "Cannot decode preview.".to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        stdin.write_all(&audio).await.map_err(|_| "Cannot decode preview.".to_string())?;
        drop(stdin);
    }
    let output = tokio::time::timeout(std::time::Duration::from_secs(8), child.wait_with_output())
        .await
        .map_err(|_| "Cannot decode preview.".to_string())?
        .map_err(|_| "Cannot decode preview.".to_string())?;
    if !output.status.success() {
        return Err("Cannot decode preview.".to_string());
    }
    let pcm = output.stdout;
    if pcm.len() < 2 || pcm.len() > 384_000 || pcm.len() % 2 != 0 {
        return Err("Cannot decode preview.".to_string());
    }
    Ok(base64::engine::general_purpose::STANDARD.encode(pcm))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_only_known_sample_hosts() {
        let fish = json!({"samples": [{"audio": "https://cdn.fish.audio/v/abc.mp3"}]});
        assert!(sample_url("api-fish", &fish).is_some());
        let evil = json!({"samples": [{"audio": "https://evil.example/abc.mp3"}]});
        assert!(sample_url("api-fish", &evil).is_none());
        let eleven = json!({"preview_url": "https://cdn.elevenlabs.io/preview.mp3"});
        assert!(sample_url("api-elevenlabs", &eleven).is_some());
        assert!(sample_url("other", &eleven).is_none());
    }

    #[test]
    fn rejects_credentials_ports_http_and_taken_down_samples() {
        let bad = json!({"samples": [{"audio": "https://user:pass@cdn.fish.audio/x"}]});
        assert!(sample_url("api-fish", &bad).is_none());
        let bad = json!({"samples": [{"audio": "https://cdn.fish.audio:8443/x"}]});
        assert!(sample_url("api-fish", &bad).is_none());
        let bad = json!({"samples": [{"audio": "http://cdn.fish.audio/x"}]});
        assert!(sample_url("api-fish", &bad).is_none());
        let taken = json!({"dmca_taken_down": true, "samples": [{"audio": "https://cdn.fish.audio/x"}]});
        assert!(sample_url("api-fish", &taken).is_none());
    }
}