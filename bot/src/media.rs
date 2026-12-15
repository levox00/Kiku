//! Audio inspection, conversion and recording helpers, ported from
//! `src/audio.js`, `src/asr-timeline.js` and `src/opus.js`.
//!
//! The JavaScript runtime used FFprobe/FFmpeg through `execFile` and a
//! WASM Opus encoder. The Rust live runtime lets Songbird encode Opus, so
//! this module keeps the media pipeline (probe, normalize, reference import,
//! PCM quality) plus the frame/rate and timeline helpers callers need.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use url::Url;

/// Human-readable list shown when a media file cannot be decoded.
pub const REFERENCE_FORMATS: &str = "WAV, MP3, FLAC, M4A, Ogg, WMA, WebM and more";

/// Attachment and reference recordings are limited to 20 MB.
pub const MAX_ATTACHMENT_BYTES: u64 = 20 * 1024 * 1024;

/// ASR PCM is 24 kHz mono signed 16-bit little-endian.
pub const ASR_SAMPLE_RATE: u32 = 24_000;
pub const ASR_CHANNELS: u32 = 1;
pub const ASR_BYTES_PER_MS: f64 = ASR_SAMPLE_RATE as f64 * 2.0 / 1000.0;

/// Discord voice is 48 kHz stereo; 960 samples are 20 ms.
pub const OPUS_SAMPLE_RATE: u32 = 48_000;
pub const OPUS_CHANNELS: u32 = 2;
pub const OPUS_FRAME_SAMPLES: usize = 960;
pub const OPUS_FRAME_MS: f64 = 20.0;
/// `OpusScript.MAX_PACKET_SIZE` in the JavaScript runtime.
pub const OPUS_MAX_PACKET_SIZE: usize = 1275 * 3 + 7;

const MAX_PROBE_BUFFER: usize = 1024 * 1024;
const MAX_PCM_BUFFER: usize = 10 * 1024 * 1024;
const MAX_PREPARE_BUFFER: usize = 64 * 1024;

const PROBE_ENTRIES: &str = "format=format_name,duration:stream=codec_type,codec_name,duration,channels,sample_rate:stream_disposition=attached_pic";

// Standalone media demuxers only: never a playlist, concat script, network
// protocol or raw PCM guess.
const CONTAINERS: &str = "wav,w64,aiff,au,caf,iff,voc,flac,ogg,mp3,aac,loas,amr,mov,matroska,asf,avi,mpeg,mpegts,flv,rm,oma,xwma,dsf,dss,ape,wv,tta,shn,tak,mpc,mpc8,vqf,ac3,eac3,ac4,dts,dtshd,mlp,truehd,sbc,adx,aax,ast,rka,wavarc,wve,avr,epaf,sox,nistsphere,ircam,pvf,qcp,qoa,hcom,ilbc,lc3,codec2,mmf,nut,bfstm,brstm,binka,fsb,hca,mca,msf,mtaf,vag,xvag,xmd,wsaud,aea,acm,act,alp,apm,argo_asf,argo_cvg,sdx,sol,rso,sds,wsd";

const FFPROBE_MISSING: &str = "FFprobe is unavailable. Check your FFprobe installation.";
const FFMPEG_MISSING: &str = "FFmpeg is unavailable. Check your FFmpeg installation.";
const UNREADABLE_AUDIO: &str = "Unreadable audio. Try one of these supported formats — WAV, MP3, FLAC, M4A, Ogg, WMA, WebM and more.";
const CONVERSION_FAILED: &str = "Audio conversion failed. Try a standard WAV recording.";
const DOWNLOAD_FAILED: &str = "Download failed. Upload the attachment again.";
const PREPARE_FAILED: &str =
    "Haru reference preprocessing unavailable or failed. Check the installed Haru Python environment.";

static PLAYLIST_SIGNATURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:#EXTM3U|ffconcat\b|file\s|https?://|\[playlist\])").unwrap()
});
static DISCORD_ATTACHMENT_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^/(?:attachments|ephemeral-attachments)/\d+/\d+/[^/]+$").unwrap()
});
static AUDIO_REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-f0-9-]{36}\.wav$").unwrap());
static SECRET_ENV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:token|secret|password|passwd|passphrase|api[_-]?key|access[_-]?key|private[_-]?key|credential|authorization)").unwrap()
});

/// Error returned by every fallible helper in this module. Messages are the
/// user-facing strings from the JavaScript implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaError(String);

impl MediaError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MediaError {}

impl From<std::io::Error> for MediaError {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<serde_json::Error> for MediaError {
    fn from(error: serde_json::Error) -> Self {
        Self(error.to_string())
    }
}

pub type MediaResult<T> = Result<T, MediaError>;

fn fail<T>(message: impl Into<String>) -> MediaResult<T> {
    Err(MediaError::new(message))
}

fn ensure(condition: bool, message: impl Into<String>) -> MediaResult<()> {
    if condition {
        Ok(())
    } else {
        Err(MediaError::new(message))
    }
}

/// `Math.round` semantics: halves round toward positive infinity.
fn js_round(value: f64) -> f64 {
    if value.is_finite() {
        (value + 0.5).floor()
    } else {
        value
    }
}

fn js_round_i64(value: f64) -> i64 {
    js_round(value) as i64
}

/// JavaScript `Number(value)` for the dynamic FFprobe JSON shapes.
fn js_number(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(flag)) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => text.trim().parse::<f64>().unwrap_or(f64::NAN),
        Some(_) => f64::NAN,
    }
}

/// JavaScript `String(number)` for durations used in messages and args.
fn js_number_text(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e21 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolve a path the way `path.resolve` does, without requiring existence.
fn absolute(path: &Path) -> MediaResult<PathBuf> {
    std::path::absolute(path).map_err(MediaError::from)
}

/// Spawn a child process without a console window on Windows.
fn command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// Match `safeChildEnv()`: model and audio workers must not see credentials.
fn apply_safe_env(cmd: &mut Command) {
    cmd.env_clear();
    for (key, value) in std::env::vars() {
        if !SECRET_ENV.is_match(&key) {
            cmd.env(key, value);
        }
    }
}

async fn run_output(
    cmd: &mut Command,
    timeout: Duration,
) -> std::io::Result<std::process::Output> {
    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(result) => result,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "media tool timed out",
        )),
    }
}

/// `checkLocalAudioPath`: only absolute local files, never UNC shares.
pub fn check_local_audio_path(source: &str) -> MediaResult<()> {
    let bytes = source.as_bytes();
    let unc = bytes.len() >= 2
        && matches!(bytes[0], b'/' | b'\\')
        && matches!(bytes[1], b'/' | b'\\');
    let absolute_path = if cfg!(windows) {
        Path::new(source).is_absolute()
            || bytes
                .first()
                .is_some_and(|byte| matches!(byte, b'/' | b'\\'))
    } else {
        Path::new(source).is_absolute()
    };
    let extra_colon = cfg!(windows) && source.chars().skip(2).any(|character| character == ':');
    ensure(
        !source.is_empty()
            && !source.contains('\0')
            && !unc
            && absolute_path
            && !extra_colon,
        "Choose a local audio file.",
    )
}

/// `downloadAttachment` attachment shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    #[serde(default)]
    pub name: String,
    pub size: u64,
    pub url: String,
}

impl Attachment {
    pub fn new(url: impl Into<String>, size: u64) -> Self {
        Self {
            name: String::new(),
            size,
            url: url.into(),
        }
    }
}

/// Pluggable HTTP body fetcher, so reference import can be tested without a
/// network and without changing the attachment validation rules.
#[async_trait::async_trait]
pub trait AttachmentFetcher: Send + Sync {
    async fn fetch(&self, url: &Url, max: u64) -> MediaResult<Vec<u8>>;
}

/// Default fetcher: reqwest, redirects disabled, 30 second timeout.
#[derive(Debug, Default, Clone, Copy)]
pub struct HttpFetcher;

#[async_trait::async_trait]
impl AttachmentFetcher for HttpFetcher {
    async fn fetch(&self, url: &Url, max: u64) -> MediaResult<Vec<u8>> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| MediaError::new(DOWNLOAD_FAILED))?;
        let mut response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|_| MediaError::new(DOWNLOAD_FAILED))?;
        if !response.status().is_success() {
            return fail(DOWNLOAD_FAILED);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| MediaError::new(DOWNLOAD_FAILED))?
        {
            if body.len() as u64 + chunk.len() as u64 > max {
                return fail("Attachment limit exceeded.");
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

/// Validate the Discord CDN allowlist before any fetch.
fn attachment_url(raw: &str) -> MediaResult<Url> {
    let url = Url::parse(raw).map_err(|_| MediaError::new("Invalid attachment URL."))?;
    let host = url.host_str();
    ensure(
        url.scheme() == "https"
            && matches!(
                host,
                Some("cdn.discordapp.com") | Some("media.discordapp.net")
            )
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && DISCORD_ATTACHMENT_PATH.is_match(url.path()),
        "Only Discord attachment URLs are allowed.",
    )?;
    Ok(url)
}

/// Download one Discord attachment with the default HTTP fetcher.
pub async fn download_attachment(attachment: &Attachment, dest: &Path) -> MediaResult<PathBuf> {
    download_attachment_with(attachment, dest, MAX_ATTACHMENT_BYTES, &HttpFetcher).await
}

/// Download one Discord attachment, injecting a fetcher for tests.
pub async fn download_attachment_with(
    attachment: &Attachment,
    dest: &Path,
    max: u64,
    fetcher: &dyn AttachmentFetcher,
) -> MediaResult<PathBuf> {
    ensure(
        attachment.size > 0 && attachment.size <= max,
        "Attachment too large or empty.",
    )?;
    let url = attachment_url(&attachment.url)?;
    let body = fetcher.fetch(&url, max).await?;
    ensure(
        body.len() as u64 == attachment.size,
        "Attachment size mismatch.",
    )?;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(dest).await?;
    file.write_all(&body).await?;
    file.flush().await?;
    Ok(dest.to_path_buf())
}

/// Options for `inspectAudio`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InspectOptions {
    /// Inclusive duration window in seconds; `None` skips the check.
    pub duration_range: Option<(f64, f64)>,
}

impl Default for InspectOptions {
    fn default() -> Self {
        Self {
            duration_range: Some((3.0, 180.0)),
        }
    }
}

impl InspectOptions {
    pub const ANY_DURATION: Self = Self {
        duration_range: None,
    };
}

/// Decoded media description returned by probing and conversion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioInfo {
    pub format: String,
    pub duration: f64,
    pub codec: String,
    pub channels: u32,
    pub sample_rate: u32,
}

async fn probe_audio(path: &Path, ffprobe: &str) -> MediaResult<Value> {
    let resolved = absolute(path)?;
    check_local_audio_path(&resolved.to_string_lossy())?;

    let mut file = tokio::fs::File::open(path).await?;
    let mut signature = [0u8; 64];
    let read = file.read(&mut signature).await?;
    ensure(read >= 12, "Audio file is too small.")?;
    let head = String::from_utf8_lossy(&signature[..read]);
    ensure(
        !PLAYLIST_SIGNATURE.is_match(&head),
        "Unsupported audio file signature. Select a recording instead of a playlist.",
    )?;
    drop(file);

    let mut cmd = command(ffprobe);
    apply_safe_env(&mut cmd);
    cmd.arg("-v")
        .arg("error")
        .arg("-protocol_whitelist")
        .arg("file")
        .arg("-format_whitelist")
        .arg(CONTAINERS)
        .arg("-show_entries")
        .arg(PROBE_ENTRIES)
        .arg("-of")
        .arg("json")
        .arg(&resolved);

    let output = match run_output(&mut cmd, Duration::from_secs(15)).await {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return fail(FFPROBE_MISSING);
        }
        Err(_) => return fail(UNREADABLE_AUDIO),
    };
    if !output.status.success() {
        return fail(UNREADABLE_AUDIO);
    }
    if output.stdout.len() > MAX_PROBE_BUFFER {
        return fail(UNREADABLE_AUDIO);
    }
    let data: Value =
        serde_json::from_slice(&output.stdout).map_err(|_| MediaError::new(UNREADABLE_AUDIO))?;
    let format_name = data
        .get("format")
        .and_then(|format| format.get("format_name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if format_name.is_empty() {
        return fail(UNREADABLE_AUDIO);
    }
    Ok(data)
}

/// Probe a file and return its first container name, ignoring duration limits.
pub async fn identify_container(path: &Path, ffprobe: &str) -> MediaResult<String> {
    Ok(inspect_audio_with(path, ffprobe, InspectOptions::ANY_DURATION)
        .await?
        .format)
}

/// Probe with the default `ffprobe` binary on PATH.
pub async fn identify_container_default(path: &Path) -> MediaResult<String> {
    identify_container(path, "ffprobe").await
}

/// Probe and validate a recording with the default duration window.
pub async fn inspect_audio(path: &Path) -> MediaResult<AudioInfo> {
    inspect_audio_with(path, "ffprobe", InspectOptions::default()).await
}

/// Probe and validate a recording. Same checks as `inspectAudio`.
pub async fn inspect_audio_with(
    path: &Path,
    ffprobe: &str,
    options: InspectOptions,
) -> MediaResult<AudioInfo> {
    let data = probe_audio(path, ffprobe).await?;
    let format_name = data
        .get("format")
        .and_then(|format| format.get("format_name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let format = format_name.split(',').next().unwrap_or("").to_string();

    let empty = Vec::new();
    let streams = data
        .get("streams")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let audio: Vec<&Value> = streams
        .iter()
        .filter(|stream| stream.get("codec_type").and_then(Value::as_str) == Some("audio"))
        .collect();
    ensure(
        audio.len() == 1
            && streams.iter().all(|stream| {
                stream.get("codec_type").and_then(Value::as_str) == Some("audio")
                    || stream
                        .get("disposition")
                        .and_then(|disposition| disposition.get("attached_pic"))
                        .and_then(Value::as_f64)
                        == Some(1.0)
            }),
        "Use a single audio track, without video.",
    )?;
    let stream = audio[0];

    let duration = match data
        .get("format")
        .and_then(|format| format.get("duration"))
    {
        Some(Value::Null) | None => js_number(stream.get("duration")),
        value => js_number(value),
    };
    if let Some((min, max)) = options.duration_range {
        ensure(
            duration.is_finite() && duration >= min && duration <= max,
            format!(
                "Use a recording between {} and {} seconds.",
                js_number_text(min),
                js_number_text(max)
            ),
        )?;
    }

    let channels = js_number(stream.get("channels"));
    let sample_rate = js_number(stream.get("sample_rate"));
    ensure(
        (1.0..=32.0).contains(&channels)
            && sample_rate > 0.0
            && sample_rate <= 768_000.0
            && channels.is_finite()
            && sample_rate.is_finite(),
        "Unsupported channel count or sample rate.",
    )?;

    Ok(AudioInfo {
        format,
        duration,
        codec: stream
            .get("codec_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        channels: channels as u32,
        sample_rate: sample_rate as u32,
    })
}

/// Options for `normalizeAudio`.
#[derive(Debug, Clone, PartialEq)]
pub struct NormalizeOptions {
    pub max_seconds: f64,
    pub sample_rate: u32,
    pub format: Option<String>,
    pub clip_start: Option<f64>,
}

impl Default for NormalizeOptions {
    fn default() -> Self {
        Self {
            max_seconds: 180.0,
            sample_rate: 24_000,
            format: None,
            clip_start: None,
        }
    }
}

/// Normalize with the default `ffmpeg` binary and 24 kHz mono output.
pub async fn normalize_audio(input: &Path, output: &Path) -> MediaResult<()> {
    normalize_audio_with(input, output, "ffmpeg", &NormalizeOptions::default()).await
}

/// Normalize one local recording to 24 kHz mono signed 16-bit WAV.
pub async fn normalize_audio_with(
    input: &Path,
    output: &Path,
    ffmpeg: &str,
    options: &NormalizeOptions,
) -> MediaResult<()> {
    if let Some(clip_start) = options.clip_start {
        ensure(
            clip_start.is_finite() && (0.0..=86_400.0).contains(&clip_start),
            "Invalid clip start.",
        )?;
    }
    let format = match &options.format {
        Some(format) => format.clone(),
        None => identify_container_default(input).await?,
    };
    let input = absolute(input)?;
    let output = absolute(output)?;
    let capture_seconds = if options.clip_start.is_some() {
        10.0
    } else {
        options.max_seconds + 1.0
    };

    let mut cmd = command(ffmpeg);
    apply_safe_env(&mut cmd);
    cmd.arg("-nostdin")
        .arg("-v")
        .arg("error")
        .arg("-xerror")
        .arg("-protocol_whitelist")
        .arg("file")
        .arg("-format_whitelist")
        .arg(CONTAINERS)
        .arg("-f")
        .arg(&format);
    if let Some(clip_start) = options.clip_start {
        cmd.arg("-ss").arg(js_number_text(clip_start));
    }
    cmd.arg("-threads")
        .arg("1")
        .arg("-i")
        .arg(&input)
        .arg("-map")
        .arg("0:a:0")
        .arg("-vn")
        .arg("-sn")
        .arg("-dn")
        .arg("-map_metadata")
        .arg("-1")
        .arg("-map_chapters")
        .arg("-1")
        .arg("-t")
        .arg(js_number_text(capture_seconds))
        .arg("-ac")
        .arg("1")
        .arg("-ar")
        .arg(options.sample_rate.to_string())
        .arg("-c:a")
        .arg("pcm_s16le")
        .arg("-threads")
        .arg("1")
        .arg("-n")
        .arg(&output);

    let output = match run_output(&mut cmd, Duration::from_secs(30)).await {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return fail(FFMPEG_MISSING);
        }
        Err(_) => return fail(CONVERSION_FAILED),
    };
    if !output.status.success() {
        return fail(CONVERSION_FAILED);
    }
    Ok(())
}

/// Options for `prepareLocalReference`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceOptions {
    pub clip_start: Option<f64>,
    pub sample_rate: u32,
}

impl Default for ReferenceOptions {
    fn default() -> Self {
        Self {
            clip_start: None,
            sample_rate: 24_000,
        }
    }
}

/// Prepare a local recording as a Haru reference with the default tools.
pub async fn prepare_local_reference(source: &Path, output: &Path) -> MediaResult<AudioInfo> {
    prepare_local_reference_with(
        source,
        output,
        "ffmpeg",
        "ffprobe",
        &ReferenceOptions::default(),
    )
    .await
}

/// Prepare a local recording as a Haru reference: inspect, trim/normalize and
/// verify the converted mono PCM WAV.
pub async fn prepare_local_reference_with(
    source: &Path,
    output: &Path,
    ffmpeg: &str,
    ffprobe: &str,
    options: &ReferenceOptions,
) -> MediaResult<AudioInfo> {
    check_local_audio_path(&source.to_string_lossy())?;
    let metadata = tokio::fs::metadata(source).await.ok();
    ensure(
        metadata
            .as_ref()
            .is_some_and(|info| info.is_file() && info.len() > 0 && info.len() <= MAX_ATTACHMENT_BYTES),
        "Choose a non-empty local recording up to 20 MB.",
    )?;

    let input = inspect_audio_with(source, ffprobe, InspectOptions::ANY_DURATION).await?;
    normalize_audio_with(
        source,
        output,
        ffmpeg,
        &NormalizeOptions {
            max_seconds: 30.0,
            sample_rate: options.sample_rate,
            format: Some(input.format.clone()),
            clip_start: options.clip_start,
        },
    )
    .await?;
    let result = inspect_audio_with(
        output,
        ffprobe,
        InspectOptions {
            duration_range: Some((1.0, 30.0)),
        },
    )
    .await?;
    ensure(
        result.channels == 1
            && result.codec == "pcm_s16le"
            && result.sample_rate == options.sample_rate,
        "Unexpected converted audio format.",
    )?;
    Ok(result)
}

/// PCM quality estimate. Requires quiet windows; it is not speaker diarization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcmQuality {
    pub rms_db: i64,
    pub peak: f64,
    pub clipped_fraction: f64,
    pub quiet_window_db: i64,
    pub contrast_db: i64,
    pub warnings: Vec<String>,
    pub speaker_check: String,
}

/// Check decoded signed 16-bit little-endian mono PCM for silence, clipping
/// and continuous noise. Port of `pcmQuality`.
pub fn pcm_quality(pcm: &[u8]) -> MediaResult<PcmQuality> {
    ensure(
        pcm.len() % 2 == 0 && pcm.len() >= ASR_SAMPLE_RATE as usize * 2 * 3,
        "Recording too short.",
    )?;
    let samples = pcm.len() / 2;
    let mut peak = 0.0f64;
    let mut clipped = 0usize;
    let mut sum_sq = 0.0f64;
    let mut window_sq = 0.0f64;
    let mut windows: Vec<f64> = Vec::with_capacity(samples / 480);

    for index in 0..samples {
        let value = i16::from_le_bytes([pcm[index * 2], pcm[index * 2 + 1]]) as f64 / 32768.0;
        let magnitude = value.abs();
        peak = peak.max(magnitude);
        if magnitude >= 0.995 {
            clipped += 1;
        }
        sum_sq += value * value;
        window_sq += value * value;
        if (index + 1) % 480 == 0 {
            windows.push(10.0 * (window_sq / 480.0 + 1e-12).log10());
            window_sq = 0.0;
        }
    }
    windows.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    let quantile = |fraction: f64| {
        let last = windows.len() - 1;
        let index = (fraction * last as f64).floor().max(0.0) as usize;
        windows[index.min(last)]
    };
    let rms = 10.0 * (sum_sq / samples as f64 + 1e-12).log10();
    let quiet = quantile(0.1);
    let loud = quantile(0.9);
    let contrast = loud - quiet;

    ensure(
        rms > -43.0 && peak > 0.01,
        "Recording is too quiet or silent. Speak closer to the microphone.",
    )?;
    ensure(
        clipped as f64 / (samples as f64) < 0.01,
        "Recording clips excessively. Lower microphone gain.",
    )?;
    ensure(
        quiet < -30.0 || contrast >= 10.0,
        "Excessive continuous sound or noise suspected. Record in a quiet room.",
    )?;

    let mut warnings = Vec::new();
    if quiet > -40.0 && contrast < 18.0 {
        warnings.push(
            "Possible background noise; repeat in a quiet room if the preview sounds wrong."
                .to_string(),
        );
    }
    Ok(PcmQuality {
        rms_db: js_round_i64(rms),
        peak,
        clipped_fraction: clipped as f64 / (samples as f64),
        quiet_window_db: js_round_i64(quiet),
        contrast_db: js_round_i64(contrast),
        warnings,
        speaker_check: "not measured".to_string(),
    })
}

/// Bytes per millisecond for signed 16-bit PCM.
pub fn pcm_bytes_per_ms(sample_rate: u32, channels: u32) -> f64 {
    sample_rate as f64 * channels as f64 * 2.0 / 1000.0
}

/// Byte count for a duration in milliseconds, rounded to whole bytes.
pub fn pcm_bytes_for_ms(ms: f64, sample_rate: u32, channels: u32) -> usize {
    (ms * pcm_bytes_per_ms(sample_rate, channels)).round() as usize
}

/// Duration in milliseconds for a PCM byte count.
pub fn pcm_duration_ms(bytes: usize, sample_rate: u32, channels: u32) -> f64 {
    let per_ms = pcm_bytes_per_ms(sample_rate, channels);
    if per_ms > 0.0 {
        bytes as f64 / per_ms
    } else {
        0.0
    }
}

/// Songbird owns Opus encoding in the Rust runtime.
pub fn opus_backend() -> &'static str {
    "songbird"
}

/// The live runtime only supports Discord's 48 kHz stereo stream.
pub fn opus_validate_format(rate: u32, channels: u32) -> MediaResult<()> {
    ensure(
        rate == OPUS_SAMPLE_RATE && channels == OPUS_CHANNELS,
        "Expected Discord stereo at 48 kHz.",
    )
}

/// PCM byte length of a 48 kHz stereo frame.
pub fn opus_frame_bytes(frame_samples: usize) -> usize {
    frame_samples * OPUS_CHANNELS as usize * 2
}

/// Check that a PCM buffer holds exactly one 20 ms stereo frame.
pub fn opus_validate_pcm(pcm_len: usize, frame_size: usize) -> MediaResult<()> {
    ensure(
        frame_size == OPUS_FRAME_SAMPLES && pcm_len == opus_frame_bytes(frame_size),
        "Expected 20 ms of PCM.",
    )
}

/// Frame duration in milliseconds at 48 kHz.
pub fn opus_frame_duration_ms(frame_samples: usize) -> f64 {
    frame_samples as f64 * 1000.0 / OPUS_SAMPLE_RATE as f64
}

/// One bounded PCM span fed to an ASR process.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptureSpan {
    pub start: f64,
    pub end: f64,
    pub capture_start: Option<f64>,
    pub uncertain: bool,
    pub elapsed_gap: bool,
}

/// Locally observed arrival window for one ASR result range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureInterval {
    pub started_at: i64,
    pub ended_at: i64,
    pub quality: String,
}

/// Bounded mapping from PCM bytes sent to one ASR process back to locally
/// observed microphone arrival times. Padding has no capture timestamp.
/// Port of `CaptureTimeline`.
#[derive(Debug, Clone)]
pub struct CaptureTimeline {
    pub bytes_per_ms: f64,
    pub limit: usize,
    spans: Vec<CaptureSpan>,
}

impl Default for CaptureTimeline {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl CaptureTimeline {
    pub fn new(bytes_per_ms: f64, limit: usize) -> Self {
        Self {
            bytes_per_ms,
            limit,
            spans: Vec::new(),
        }
    }

    /// 48 bytes per millisecond (24 kHz mono s16) and 12,000 spans.
    pub fn with_defaults() -> Self {
        Self::new(ASR_BYTES_PER_MS, 12_000)
    }

    pub fn spans(&self) -> &[CaptureSpan] {
        &self.spans
    }

    pub fn add(
        &mut self,
        start_byte: f64,
        length: f64,
        capture_start: Option<f64>,
        uncertain: bool,
        elapsed_gap: bool,
    ) {
        if !(length > 0.0) {
            return;
        }
        self.spans.push(CaptureSpan {
            start: start_byte,
            end: start_byte + length,
            capture_start,
            uncertain,
            elapsed_gap,
        });
        if self.spans.len() > self.limit {
            let excess = self.spans.len() - self.limit;
            self.spans.drain(..excess);
        }
    }

    /// Map an ASR byte range back to arrival times. `None` mirrors the
    /// JavaScript `null`/non-finite inputs.
    pub fn interval(&self, start_ms: f64, end_ms: f64) -> Option<CaptureInterval> {
        if !start_ms.is_finite()
            || !end_ms.is_finite()
            || start_ms < 0.0
            || end_ms < start_ms
        {
            return None;
        }
        let start = start_ms * self.bytes_per_ms;
        let end = end_ms * self.bytes_per_ms;
        if self.spans.is_empty() || start < self.spans[0].start || end > self.spans.last()?.end {
            return None;
        }
        let spans: Vec<&CaptureSpan> = self
            .spans
            .iter()
            .filter(|span| span.end > start && span.start < end)
            .collect();
        let actual: Vec<&&CaptureSpan> = spans
            .iter()
            .filter(|span| span.capture_start.is_some_and(f64::is_finite))
            .collect();
        if actual.is_empty() {
            return None;
        }
        let first = actual[0];
        let last = actual[actual.len() - 1];
        let at = |span: &CaptureSpan, position: f64| {
            span.capture_start.unwrap_or(f64::NAN)
                + (position.max(span.start).min(span.end) - span.start) / self.bytes_per_ms
        };
        let started_at = at(first, start.max(first.start));
        let ended_at = at(last, end.min(last.end));
        let interior_gap = spans.iter().any(|span| {
            span.capture_start.is_none()
                && (!span.elapsed_gap || span.uncertain)
                && span.start > first.start
                && span.end < last.end
        });
        let quality = if interior_gap || actual.iter().any(|span| span.uncertain) {
            "arrival_estimate_uncertain"
        } else {
            "arrival_estimate"
        };
        Some(CaptureInterval {
            started_at: js_round_i64(started_at),
            ended_at: js_round_i64(started_at.max(ended_at)),
            quality: quality.to_string(),
        })
    }

    /// Convenience wrapper where a missing bound maps to `None`.
    pub fn interval_nullable(
        &self,
        start_ms: Option<f64>,
        end_ms: Option<f64>,
    ) -> Option<CaptureInterval> {
        self.interval(start_ms?, end_ms?)
    }
}

/// Locate `bridge/prepare.py` mirroring the JS module-relative URL.
/// Create directories that hold recordings with owner-only access on Unix.
fn media_dir_builder() -> tokio::fs::DirBuilder {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = tokio::fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    }
    #[cfg(not(unix))]
    {
        tokio::fs::DirBuilder::new()
    }
}

fn prepare_script() -> PathBuf {
    if let Some(root) = std::env::var_os("KIKU_ROOT") {
        return PathBuf::from(root).join("bridge").join("prepare.py");
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("bridge")
        .join("prepare.py")
}

/// Result of an optional speaker-count estimate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SpeakerCheckReport {
    #[serde(default)]
    pub multiple: Option<bool>,
}

/// Seconds reported by Haru reference preprocessing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreparedReference {
    pub seconds: f64,
}

/// Explicit permission recorded with an imported reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consent {
    pub confirmed: bool,
    pub at: i64,
}

/// Quality block stored with a voice reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceQuality {
    #[serde(flatten)]
    pub pcm: PcmQuality,
    pub original: AudioInfo,
    pub seconds: f64,
}

/// Stored voice reference returned by import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedReference {
    pub reference: String,
    pub quality: ReferenceQuality,
    pub consent: Consent,
}

/// Async speaker check hook: receives the normalized WAV path.
pub type SpeakerCheckFn = dyn Fn(PathBuf) -> BoxFuture<'static, MediaResult<SpeakerCheckReport>>
    + Send
    + Sync;

/// Async Haru preprocessing hook: receives input and output paths.
pub type PrepareReferenceFn =
    dyn Fn(PathBuf, PathBuf) -> BoxFuture<'static, MediaResult<PreparedReference>> + Send + Sync;

/// Voice reference storage, port of `AudioFiles`. Recordings live in
/// `<root>/references/<uuid>.wav`; temporary upload directories are removed
/// even when validation fails.
#[derive(Clone)]
pub struct AudioFiles {
    pub root: PathBuf,
    pub python: String,
    pub ffmpeg: String,
    pub ffprobe: String,
    pub speaker_check: Option<Arc<SpeakerCheckFn>>,
    pub fetcher: Arc<dyn AttachmentFetcher>,
    pub prepare_reference: Option<Arc<PrepareReferenceFn>>,
}

impl AudioFiles {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let root = std::path::absolute(&root).unwrap_or(root);
        Self {
            root,
            python: "python3".to_string(),
            ffmpeg: "ffmpeg".to_string(),
            ffprobe: "ffprobe".to_string(),
            speaker_check: None,
            fetcher: Arc::new(HttpFetcher),
            prepare_reference: None,
        }
    }

    pub fn with_tools(
        mut self,
        python: impl Into<String>,
        ffmpeg: impl Into<String>,
        ffprobe: impl Into<String>,
    ) -> Self {
        self.python = python.into();
        self.ffmpeg = ffmpeg.into();
        self.ffprobe = ffprobe.into();
        self
    }

    pub fn with_fetcher(mut self, fetcher: Arc<dyn AttachmentFetcher>) -> Self {
        self.fetcher = fetcher;
        self
    }

    pub fn with_speaker_check(mut self, check: Arc<SpeakerCheckFn>) -> Self {
        self.speaker_check = Some(check);
        self
    }

    pub fn with_prepare_reference(mut self, prepare: Arc<PrepareReferenceFn>) -> Self {
        self.prepare_reference = Some(prepare);
        self
    }

    /// Path for a stored reference ID; rejects traversal and foreign names.
    pub fn path(&self, id: &str) -> MediaResult<PathBuf> {
        ensure(
            AUDIO_REFERENCE.is_match(id)
                && Path::new(id)
                    .file_name()
                    .is_some_and(|name| name == std::ffi::OsStr::new(id)),
            "Invalid audio reference.",
        )?;
        Ok(self.root.join("references").join(id))
    }

    /// Import one Discord recording as a mono 24 kHz Haru reference.
    pub async fn import(
        &self,
        attachment: &Attachment,
        consent: bool,
    ) -> MediaResult<ImportedReference> {
        ensure(
            consent,
            "Confirm permission from the voice owner and that only one speaker is recorded.",
        )?;
        let references = self.root.join("references");
        let mut builder = media_dir_builder();
        builder.recursive(true);
        builder.create(&references).await?;

        let tmp = self.root.join(format!("upload-{}", uuid::Uuid::new_v4()));
        media_dir_builder().create(&tmp).await?;
        let result = self.import_inner(attachment, &tmp).await;
        let _ = tokio::fs::remove_dir_all(&tmp).await;
        result
    }

    async fn import_inner(
        &self,
        attachment: &Attachment,
        tmp: &Path,
    ) -> MediaResult<ImportedReference> {
        let source = tmp.join("input");
        let normalized = tmp.join("normalized.wav");
        let prepared = tmp.join("prepared.wav");
        download_attachment_with(attachment, &source, MAX_ATTACHMENT_BYTES, &*self.fetcher)
            .await?;
        let mut original =
            inspect_audio_with(&source, &self.ffprobe, InspectOptions::ANY_DURATION).await?;
        normalize_audio_with(
            &source,
            &normalized,
            &self.ffmpeg,
            &NormalizeOptions {
                format: Some(original.format.clone()),
                ..NormalizeOptions::default()
            },
        )
        .await?;

        let pcm = self.decode_pcm(&normalized).await?;
        original.duration = pcm.len() as f64 / (ASR_SAMPLE_RATE as f64 * 2.0);
        ensure(
            (3.0..=180.0).contains(&original.duration),
            "Use a recording between 3 and 180 seconds.",
        )?;

        let mut quality = pcm_quality(&pcm)?;
        if let Some(check) = &self.speaker_check {
            let report = check(normalized.clone()).await?;
            ensure(
                report.multiple != Some(true),
                "Multiple speakers detected. Upload a recording with only one speaker.",
            )?;
            quality.speaker_check = if report.multiple == Some(false) {
                "no multiple speakers detected (estimate)".to_string()
            } else {
                "inconclusive".to_string()
            };
        } else {
            quality.warnings.push(
                "Automatic speaker count unavailable; single-speaker permission was self-confirmed."
                    .to_string(),
            );
        }

        let prepared_info = match &self.prepare_reference {
            Some(prepare) => prepare(normalized.clone(), prepared.clone()).await?,
            None => self.python_prepare(&normalized, &prepared).await?,
        };
        ensure(
            prepared_info.seconds.is_finite()
                && (3.0..=180.0).contains(&prepared_info.seconds),
            "After removing silence, less than 3 seconds remain. Record a longer clip.",
        )?;
        let info = inspect_audio_with(&prepared, &self.ffprobe, InspectOptions::default()).await?;
        ensure(
            info.sample_rate == 24_000
                && info.channels == 1
                && (info.duration - prepared_info.seconds).abs() < 0.1,
            "Unexpected Haru audio format.",
        )?;

        let id = format!("{}.wav", uuid::Uuid::new_v4());
        let destination = self.path(&id)?;
        tokio::fs::rename(&prepared, &destination).await?;
        Ok(ImportedReference {
            reference: id,
            quality: ReferenceQuality {
                pcm: quality,
                original,
                seconds: prepared_info.seconds,
            },
            consent: Consent {
                confirmed: true,
                at: now_ms(),
            },
        })
    }

    async fn decode_pcm(&self, input: &Path) -> MediaResult<Vec<u8>> {
        let mut cmd = command(&self.ffmpeg);
        apply_safe_env(&mut cmd);
        cmd.arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-protocol_whitelist")
            .arg("file,pipe")
            .arg("-i")
            .arg(absolute(input)?)
            .arg("-f")
            .arg("s16le")
            .arg("-acodec")
            .arg("pcm_s16le")
            .arg("pipe:1");
        let output = match run_output(&mut cmd, Duration::from_secs(30)).await {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return fail(FFMPEG_MISSING);
            }
            Err(_) => return fail(CONVERSION_FAILED),
        };
        if !output.status.success() || output.stdout.len() > MAX_PCM_BUFFER {
            return fail(CONVERSION_FAILED);
        }
        Ok(output.stdout)
    }

    async fn python_prepare(
        &self,
        input: &Path,
        output: &Path,
    ) -> MediaResult<PreparedReference> {
        let script = prepare_script();
        let mut cmd = command(&self.python);
        apply_safe_env(&mut cmd);
        cmd.arg(&script)
            .arg(absolute(input)?)
            .arg(absolute(output)?);
        let result = match run_output(&mut cmd, Duration::from_secs(60)).await {
            Ok(result) => result,
            Err(_) => return fail(PREPARE_FAILED),
        };
        if !result.status.success() || result.stdout.len() > MAX_PREPARE_BUFFER {
            return fail(PREPARE_FAILED);
        }
        let text = String::from_utf8_lossy(&result.stdout);
        let value: Value =
            serde_json::from_str(text.trim()).map_err(|_| MediaError::new(PREPARE_FAILED))?;
        let seconds = value
            .get("seconds")
            .and_then(Value::as_f64)
            .ok_or_else(|| MediaError::new(PREPARE_FAILED))?;
        Ok(PreparedReference { seconds })
    }

    pub async fn delete(&self, id: &str) -> MediaResult<()> {
        let path = self.path(id)?;
        match tokio::fs::remove_file(path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn bytes(&self, id: &str) -> MediaResult<Vec<u8>> {
        let path = self.path(id)?;
        let metadata = tokio::fs::metadata(&path).await?;
        ensure(
            metadata.len() <= MAX_ATTACHMENT_BYTES,
            "Reference too large.",
        )?;
        Ok(tokio::fs::read(path).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StaticFetcher(Vec<u8>);

    #[async_trait::async_trait]
    impl AttachmentFetcher for StaticFetcher {
        async fn fetch(&self, _url: &Url, _max: u64) -> MediaResult<Vec<u8>> {
            Ok(self.0.clone())
        }
    }

    struct NeverFetcher;

    #[async_trait::async_trait]
    impl AttachmentFetcher for NeverFetcher {
        async fn fetch(&self, _url: &Url, _max: u64) -> MediaResult<Vec<u8>> {
            panic!("fetch must not run for rejected attachments")
        }
    }

    fn reference_id() -> &'static str {
        "00000000-0000-0000-0000-000000000001.wav"
    }

    #[test]
    fn capture_timeline_marks_interior_gaps_and_dropped_input_as_uncertain() {
        let mut timeline = CaptureTimeline::new(2.0, 12_000);
        timeline.add(0.0, 200.0, Some(1000.0), false, false);
        timeline.add(200.0, 40.0, None, false, false);
        timeline.add(240.0, 200.0, Some(1200.0), true, false);
        timeline.add(440.0, 160.0, None, false, false);
        assert_eq!(
            timeline.interval(0.0, 300.0),
            Some(CaptureInterval {
                started_at: 1000,
                ended_at: 1300,
                quality: "arrival_estimate_uncertain".to_string(),
            })
        );
    }

    #[test]
    fn capture_timeline_expired_or_missing_offset_ranges_never_produce_invented_times() {
        let mut timeline = CaptureTimeline::new(2.0, 2);
        timeline.add(0.0, 20.0, Some(1000.0), false, false);
        timeline.add(20.0, 20.0, None, false, false);
        timeline.add(40.0, 20.0, Some(1020.0), false, false);
        assert_eq!(timeline.interval(0.0, 30.0), None);
        assert_eq!(timeline.interval(10.0, 20.0), None);
        assert_eq!(timeline.interval_nullable(None, Some(30.0)), None);
        assert_eq!(timeline.interval(25.0, 20.0), None);
        assert_eq!(timeline.interval(f64::NAN, 20.0), None);
    }

    #[test]
    fn capture_timeline_elapsed_gaps_stay_certain_but_uncertain_spans_do_not() {
        let mut timeline = CaptureTimeline::new(2.0, 12_000);
        timeline.add(0.0, 100.0, Some(500.0), false, false);
        timeline.add(100.0, 100.0, None, false, true);
        timeline.add(200.0, 100.0, Some(650.0), false, false);
        let interval = timeline.interval(0.0, 150.0).unwrap();
        assert_eq!(interval.started_at, 500);
        assert_eq!(interval.ended_at, 700);
        assert_eq!(interval.quality, "arrival_estimate");

        let mut uncertain = CaptureTimeline::new(2.0, 12_000);
        uncertain.add(0.0, 100.0, Some(500.0), true, false);
        assert_eq!(
            uncertain.interval(0.0, 50.0).unwrap().quality,
            "arrival_estimate_uncertain"
        );
    }

    #[test]
    fn pcm_quality_rejects_silence_and_severe_clipping_and_estimates_varying_signal() {
        let silence = vec![0u8; 24_000 * 4 * 2];
        assert!(
            pcm_quality(&silence)
                .unwrap_err()
                .message()
                .contains("quiet")
        );

        let mut clipped = vec![0u8; 24_000 * 4 * 2];
        for index in 0..clipped.len() / 2 {
            clipped[index * 2..index * 2 + 2].copy_from_slice(&32767i16.to_le_bytes());
        }
        assert!(
            pcm_quality(&clipped)
                .unwrap_err()
                .message()
                .contains("clips")
        );

        let mut varying = vec![0u8; 24_000 * 4 * 2];
        for index in 0..varying.len() / 2 {
            let value = if index % 24_000 < 12_000 {
                0
            } else {
                (6000.0 * (index as f64 / 15.0).sin()).round() as i16
            };
            varying[index * 2..index * 2 + 2].copy_from_slice(&value.to_le_bytes());
        }
        let quality = pcm_quality(&varying).unwrap();
        assert_eq!(quality.speaker_check, "not measured");
        assert!(quality.contrast_db >= 10);
    }

    #[test]
    fn pcm_quality_requires_three_seconds_of_aligned_samples() {
        assert!(
            pcm_quality(&[0u8; 4])
                .unwrap_err()
                .message()
                .contains("too short")
        );
        assert!(
            pcm_quality(&vec![0u8; 24_000 * 3 * 2 - 1])
                .unwrap_err()
                .message()
                .contains("too short")
        );
    }

    #[test]
    fn pcm_byte_helpers_match_the_asr_and_discord_rates() {
        assert_eq!(pcm_bytes_per_ms(24_000, 1), 48.0);
        assert_eq!(pcm_bytes_for_ms(1_000.0, 24_000, 1), 48_000);
        assert_eq!(pcm_duration_ms(48_000, 24_000, 1), 1_000.0);
        assert_eq!(pcm_bytes_for_ms(20.0, 48_000, 2), 3_840);
    }

    #[test]
    fn opus_helpers_validate_discord_frames() {
        assert_eq!(opus_backend(), "songbird");
        assert_eq!(opus_frame_bytes(OPUS_FRAME_SAMPLES), 3_840);
        assert_eq!(opus_frame_duration_ms(OPUS_FRAME_SAMPLES), 20.0);
        assert!(opus_validate_format(48_000, 2).is_ok());
        assert!(
            opus_validate_format(24_000, 1)
                .unwrap_err()
                .message()
                .contains("48 kHz")
        );
        assert!(opus_validate_pcm(3_840, 960).is_ok());
        assert!(
            opus_validate_pcm(1_920, 960)
                .unwrap_err()
                .message()
                .contains("20 ms")
        );
        assert!(OPUS_MAX_PACKET_SIZE > 1_000);
    }

    #[test]
    fn local_audio_paths_must_be_absolute_and_not_network_shares() {
        assert!(
            check_local_audio_path("relative.wav")
                .unwrap_err()
                .message()
                .contains("local audio")
        );
        assert!(check_local_audio_path("//server/share/voice.wav").is_err());
        assert!(check_local_audio_path(r"\\server\share\voice.wav").is_err());
        assert!(check_local_audio_path("/voice\0.wav").is_err());
        assert!(check_local_audio_path("").is_err());
        #[cfg(windows)]
        {
            assert!(check_local_audio_path(r"C:\voices\sample.wav").is_ok());
            assert!(check_local_audio_path(r"C:\voices\sam:ple.wav").is_err());
            assert!(check_local_audio_path(r"\voices\sample.wav").is_ok());
        }
        #[cfg(not(windows))]
        {
            assert!(check_local_audio_path("/voices/sample.wav").is_ok());
        }
    }

    #[test]
    fn discord_attachment_urls_are_allowlisted() {
        for accepted in [
            "https://cdn.discordapp.com/attachments/10/20/reference.webm",
            "https://media.discordapp.net/ephemeral-attachments/1/2/voice.wav",
            "https://cdn.discordapp.com/attachments/10/20/recording?ex=1",
        ] {
            assert!(attachment_url(accepted).is_ok(), "{accepted}");
        }
        for rejected in [
            "http://127.0.0.1/attachments/1",
            "https://cdn.discordapp.com.evil.example/attachments/1",
            "https://user:pass@cdn.discordapp.com/attachments/1/2/x.wav",
            "https://cdn.discordapp.com:8443/attachments/1/2/x.wav",
            "https://cdn.discordapp.com/attachments/1",
            "https://cdn.discordapp.com/channels/1/2/x.wav",
            "ftp://cdn.discordapp.com/attachments/1/2/x.wav",
        ] {
            assert!(attachment_url(rejected).is_err(), "{rejected}");
        }
        assert_eq!(REFERENCE_FORMATS.matches("WAV").count(), 1);
    }

    #[tokio::test]
    async fn download_checks_size_before_url_and_never_fetches_rejected_requests() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("never");
        let too_large = Attachment::new("https://cdn.discordapp.com/attachments/1", 999_999_999);
        let error = download_attachment_with(
            &too_large,
            &dest,
            MAX_ATTACHMENT_BYTES,
            &NeverFetcher,
        )
        .await
        .unwrap_err();
        assert!(error.message().contains("too large"));

        let empty = Attachment::new("https://cdn.discordapp.com/attachments/1", 0);
        assert!(
            download_attachment_with(&empty, &dest, MAX_ATTACHMENT_BYTES, &NeverFetcher)
                .await
                .unwrap_err()
                .message()
                .contains("too large or empty")
        );

        let ssrf = Attachment::new("http://127.0.0.1/attachments/1", 10);
        assert!(
            download_attachment_with(&ssrf, &dest, MAX_ATTACHMENT_BYTES, &NeverFetcher)
                .await
                .unwrap_err()
                .message()
                .contains("Discord attachment")
        );
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn download_writes_new_file_only_after_the_size_matches() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("input");
        let attachment = Attachment::new(
            "https://cdn.discordapp.com/attachments/10/20/a.wav",
            3,
        );
        let written = download_attachment_with(
            &attachment,
            &dest,
            MAX_ATTACHMENT_BYTES,
            &StaticFetcher(b"abc".to_vec()),
        )
        .await
        .unwrap();
        assert_eq!(written, dest);
        assert_eq!(tokio::fs::read(&dest).await.unwrap(), b"abc");

        let mismatch = Attachment::new(
            "https://cdn.discordapp.com/attachments/10/20/a.wav",
            4,
        );
        let other = dir.path().join("mismatch");
        assert!(
            download_attachment_with(
                &mismatch,
                &other,
                MAX_ATTACHMENT_BYTES,
                &StaticFetcher(b"abc".to_vec()),
            )
            .await
            .unwrap_err()
            .message()
            .contains("size mismatch")
        );
        assert!(!other.exists());
    }

    #[test]
    fn audio_files_rejects_traversal_and_foreign_reference_names() {
        let files = AudioFiles::new(std::env::temp_dir());
        assert!(files.path(reference_id()).unwrap().ends_with(reference_id()));
        for rejected in [
            "../x.wav",
            "x.wav",
            "00000000-0000-0000-0000-00000000000Z.wav",
            "00000000-0000-0000-0000-000000000001.wav/..",
        ] {
            assert!(files.path(rejected).is_err(), "{rejected}");
        }
    }

    #[tokio::test]
    async fn audio_import_requires_consent_before_any_download() {
        let dir = tempfile::tempdir().unwrap();
        let files = AudioFiles::new(dir.path()).with_fetcher(Arc::new(NeverFetcher));
        let attachment = Attachment::new(
            "https://cdn.discordapp.com/attachments/10/20/a.wav",
            10,
        );
        let error = files.import(&attachment, false).await.unwrap_err();
        assert!(error.message().contains("permission"));
        assert!(!dir.path().join("references").exists());
    }

    #[tokio::test]
    async fn normalize_rejects_clip_starts_before_spawning_ffmpeg() {
        let dir = tempfile::tempdir().unwrap();
        let options = NormalizeOptions {
            clip_start: Some(-1.0),
            ..NormalizeOptions::default()
        };
        let error = normalize_audio_with(
            &dir.path().join("in.wav"),
            &dir.path().join("out.wav"),
            "definitely-missing-ffmpeg",
            &options,
        )
        .await
        .unwrap_err();
        assert!(error.message().contains("Invalid clip"));

        let past = NormalizeOptions {
            clip_start: Some(86_401.0),
            ..NormalizeOptions::default()
        };
        assert!(
            normalize_audio_with(
                &dir.path().join("in.wav"),
                &dir.path().join("out.wav"),
                "definitely-missing-ffmpeg",
                &past,
            )
            .await
            .unwrap_err()
            .message()
            .contains("Invalid clip")
        );
    }

    #[tokio::test]
    async fn prepare_rejects_missing_local_recordings_before_probing() {
        let dir = tempfile::tempdir().unwrap();
        let error = prepare_local_reference_with(
            &dir.path().join("missing.wav"),
            &dir.path().join("out.wav"),
            "definitely-missing-ffmpeg",
            "definitely-missing-ffprobe",
            &ReferenceOptions::default(),
        )
        .await
        .unwrap_err();
        assert!(error.message().contains("non-empty"));
    }

    #[tokio::test]
    async fn malformed_files_and_playlists_are_rejected_before_ffprobe() {
        let dir = tempfile::tempdir().unwrap();
        for payload in [
            "file /etc/passwd\nfile /etc/shadow",
            "ffconcat version 1.0\nfile test.wav\n",
            "[playlist]\nFile1=secret.wav\n",
            "#EXTM3U\n#EXTINF:4,\ntest.wav\n",
            "   https://example.invalid/list\n",
        ] {
            let path = dir.path().join("fake.wav");
            tokio::fs::write(&path, payload).await.unwrap();
            let error = identify_container(&path, "definitely-missing-ffprobe")
                .await
                .unwrap_err();
            assert!(
                error.message().contains("Unsupported"),
                "{}: {}",
                payload,
                error.message()
            );
        }
        let tiny = dir.path().join("tiny.wav");
        tokio::fs::write(&tiny, b"abc").await.unwrap();
        let error = identify_container(&tiny, "definitely-missing-ffprobe")
            .await
            .unwrap_err();
        assert!(error.message().contains("too small"));
    }

    #[test]
    fn audio_info_serializes_with_javascript_keys() {
        let info = AudioInfo {
            format: "wav".to_string(),
            duration: 4.0,
            codec: "pcm_s16le".to_string(),
            channels: 1,
            sample_rate: 24_000,
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["sampleRate"], 24_000);
        assert!(json.get("sample_rate").is_none());
    }

    #[test]
    fn js_number_and_round_match_javascript_edge_cases() {
        assert_eq!(js_round_i64(1300.0), 1300);
        assert_eq!(js_round_i64(-1.5), -1);
        assert_eq!(js_round_i64(-0.5), 0);
        assert_eq!(js_number(None).is_nan(), true);
        assert_eq!(js_number(Some(&Value::Null)), 0.0);
        assert_eq!(js_number(Some(&serde_json::json!("2.5"))), 2.5);
        assert_eq!(js_number_text(181.0), "181");
        assert_eq!(js_number_text(1.5), "1.5");
    }
}
