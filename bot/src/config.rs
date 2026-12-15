//! Configuration loading, ported from `setup/config.mjs`.
//!
//! Precedence: process environment, then `.env`, then defaults. Values are
//! validated before the runtime touches Discord or model processes.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use url::Url;

use crate::env::read_env_file;
use crate::error::{fail, ConfigError, Result};
use crate::sov_omni::{sov_omni_dialog, SovOmniDialog};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceEndpoint {
    Standard,
    Continuation,
    Cohere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceSentence {
    Sentence,
    Clause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NemotronDevice {
    Auto,
    Cpu,
    Cuda,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub token: Option<String>,
    pub guild: Option<String>,
    pub operators: Vec<String>,
    pub hf_token: String,
    pub entry: Option<PathBuf>,
    pub voice_endpoint: VoiceEndpoint,
    pub voice_sentence: VoiceSentence,
    pub nerve_draft: bool,
    pub nemotron_device: NemotronDevice,
    pub voice_dialog_draft: bool,
    pub voice_saved_clock: bool,
    pub voice_direct_memory: bool,
    pub dialog_mtp: bool,
    pub sov_omni_url: String,
    pub sov_omni_key: String,
    pub sov_omni: Option<SovOmniDialog>,
    pub discord_options: BTreeMap<String, String>,
    pub cascade_overrides: BTreeMap<String, String>,
}

struct Source {
    env: HashMap<String, String>,
    config: HashMap<String, String>,
}

impl Source {
    fn new(config: HashMap<String, String>) -> Self {
        Self {
            env: std::env::vars().collect(),
            config,
        }
    }

    /// Environment value if present (even empty), otherwise `.env`, trimmed.
    fn read(&self, key: &str) -> String {
        self.env
            .get(key)
            .or_else(|| self.config.get(key))
            .map(|value| value.trim().to_string())
            .unwrap_or_default()
    }

    fn env_has(&self, key: &str) -> bool {
        self.env.contains_key(key)
    }

    fn config_or_env(&self, key: &str) -> String {
        self.read(key)
    }
}

fn is_digits(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn read_flag(source: &Source, key: &str, default: &str, message: &str) -> Result<bool> {
    let value = source.read(key);
    let value = if value.is_empty() { default } else { value.as_str() };
    match value {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => fail(message),
    }
}

fn validate_dialog_url(value: &str) -> Result<()> {
    let Some(url) = Url::parse(value).ok() else {
        return fail("Use HTTPS or local HTTP for HARU_DIALOG_URL.");
    };
    if !url.username().is_empty() || url.password().is_some() {
        return fail("Use HTTPS or local HTTP for HARU_DIALOG_URL.");
    }
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]"));
    if url.scheme() == "https" || (url.scheme() == "http" && loopback) {
        Ok(())
    } else {
        fail("Use HTTPS or local HTTP for HARU_DIALOG_URL.")
    }
}

/// Load `.env`, apply validation, and return the resolved configuration.
///
/// `local` runs microphone-only mode: Discord credentials and operator lists
/// are ignored, but the entry path and all voice/runtime settings still load.
pub fn load_config(root: &Path, local: bool) -> Result<Config> {
    let env_path = root.join(".env");
    if !local && !env_path.exists() {
        return fail("Missing .env. Run INSTALL.cmd first.");
    }
    let config = if env_path.exists() {
        read_env_file(&env_path)
            .map_err(|error| ConfigError::new(format!("Could not read .env: {error}")))?
    } else {
        HashMap::new()
    };
    let source = Source::new(config);

    let mut token = None;
    let mut guild = None;
    let mut operators = Vec::new();

    if !local {
        let value = source.read("DISCORD_TOKEN");
        if value.is_empty() || value.chars().any(char::is_whitespace) || value.contains("YOUR_") {
            return fail("Fill DISCORD_TOKEN in .env with your bot token.");
        }
        token = Some(value);

        let value = source.read("DISCORD_GUILD_ID");
        if !is_digits(&value, 17, 20) {
            return fail("Fill DISCORD_GUILD_ID in .env with the numeric server ID.");
        }
        guild = Some(value);

        let ids: Vec<String> = source
            .read("DISCORD_OPERATOR_IDS")
            .split(',')
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();
        if ids.iter().any(|id| !is_digits(id, 17, 20)) {
            return fail("Invalid DISCORD_OPERATOR_IDS (comma-separated numeric user IDs).");
        }
        operators = ids;
    }

    // The Rust runtime has no JavaScript entry point. Keep the field for
    // source compatibility with callers that still print it.
    let entry: Option<PathBuf> = None;

    let voice_endpoint = match {
        let value = source.read("KIKU_VOICE_ENDPOINT").to_ascii_lowercase();
        if value.is_empty() { "standard".to_string() } else { value }
    }
    .as_str()
    {
        "standard" => VoiceEndpoint::Standard,
        "continuation" => VoiceEndpoint::Continuation,
        "cohere" => VoiceEndpoint::Cohere,
        _ => return fail("KIKU_VOICE_ENDPOINT must be standard, continuation or cohere."),
    };

    let voice_sentence = match {
        let value = source.read("KIKU_VOICE_SENTENCE").to_ascii_lowercase();
        if value.is_empty() { "sentence".to_string() } else { value }
    }
    .as_str()
    {
        "sentence" => VoiceSentence::Sentence,
        "clause" => VoiceSentence::Clause,
        _ => return fail("KIKU_VOICE_SENTENCE must be sentence or clause."),
    };

    let nerve_draft = read_flag(&source, "KIKU_NERVE_DRAFT", "1", "KIKU_NERVE_DRAFT must be 0 or 1.")?;
    let voice_dialog_draft = read_flag(
        &source,
        "KIKU_VOICE_DIALOG_DRAFT",
        "0",
        "KIKU_VOICE_DIALOG_DRAFT must be 0 or 1.",
    )?;
    let voice_saved_clock = read_flag(
        &source,
        "KIKU_VOICE_SAVED_CLOCK",
        "0",
        "KIKU_VOICE_SAVED_CLOCK must be 0 or 1.",
    )?;
    let voice_direct_memory = read_flag(
        &source,
        "KIKU_VOICE_DIRECT_MEMORY",
        "0",
        "KIKU_VOICE_DIRECT_MEMORY must be 0 or 1.",
    )?;
    let dialog_mtp = read_flag(&source, "KIKU_DIALOG_MTP", "0", "KIKU_DIALOG_MTP must be 0 or 1.")?;

    let nemotron_device = match {
        let value = source.read("KIKU_NEMOTRON_DEVICE").to_ascii_lowercase();
        if value.is_empty() { "auto".to_string() } else { value }
    }
    .as_str()
    {
        "auto" => NemotronDevice::Auto,
        "cpu" => NemotronDevice::Cpu,
        "cuda" => NemotronDevice::Cuda,
        _ => return fail("KIKU_NEMOTRON_DEVICE must be auto, cpu or cuda."),
    };

    let sov_omni_url = source.config_or_env("KIKU_SOV_OMNI_URL");
    let sov_omni_key = source.config_or_env("KIKU_SOV_OMNI_KEY");
    let sov_omni = sov_omni_dialog(&sov_omni_url, &sov_omni_key)?;

    let mut discord_options = BTreeMap::new();
    for key in [
        "KIKU_DISCORD_PRESENCES",
        "KIKU_DISCORD_CONTENT",
        "KIKU_VISION_URL",
        "KIKU_VISION_MODEL",
    ] {
        let value = source.config_or_env(key);
        if key.starts_with("KIKU_DISCORD_") && !value.is_empty() && !matches!(value.as_str(), "0" | "1") {
            return fail(format!("{key} must be 0 or 1."));
        }
        discord_options.insert(key.to_string(), value);
    }

    let mut cascade_overrides = BTreeMap::new();
    let dialog_url = source.read("HARU_DIALOG_URL");
    if !dialog_url.is_empty() {
        validate_dialog_url(&dialog_url)?;
        cascade_overrides.insert("HARU_DIALOG_URL".to_string(), dialog_url);
        cascade_overrides.insert("HARU_DIALOG_MODEL".to_string(), source.read("HARU_DIALOG_MODEL"));
        // Never mix an endpoint from one configuration with a key from the other.
        let key = if source.env_has("HARU_DIALOG_URL") {
            source.env.get("HARU_DIALOG_KEY")
        } else {
            source.config.get("HARU_DIALOG_KEY")
        };
        cascade_overrides.insert(
            "HARU_DIALOG_KEY".to_string(),
            key.map(|value| value.trim().to_string()).unwrap_or_default(),
        );
    }
    for key in ["HARU_ASR_MODEL", "HARU_ASR_DEVICE"] {
        let value = source.read(key);
        if !value.is_empty() {
            cascade_overrides.insert(key.to_string(), value);
        }
    }

    Ok(Config {
        token,
        guild,
        operators,
        hf_token: source.read("HF_TOKEN"),
        entry,
        voice_endpoint,
        voice_sentence,
        nerve_draft,
        nemotron_device,
        voice_dialog_draft,
        voice_saved_clock,
        voice_direct_memory,
        dialog_mtp,
        sov_omni_url,
        sov_omni_key,
        sov_omni,
        discord_options,
        cascade_overrides,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "DISCORD_TOKEN=fixture.not.a.real.token\nDISCORD_GUILD_ID=123456789012345678\nDISCORD_OPERATOR_IDS=123456789012345679, 123456789012345680\n";

    fn fixture(content: Option<&str>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("setup")).unwrap();
        std::fs::write(dir.path().join("setup").join("studio-host.mjs"), "").unwrap();
        if let Some(content) = content {
            std::fs::write(dir.path().join(".env"), content).unwrap();
        }
        dir
    }

    #[test]
    fn loads_quoted_tokens_and_operators() {
        let dir = fixture(Some(&format!("{CONFIG}HF_TOKEN=\"fixture-hf\"\nBOT_ENTRY=\"my bot.mjs\"\n")));
        std::fs::write(dir.path().join("my bot.mjs"), "").unwrap();
        let config = load_config(dir.path(), false).unwrap();
        assert_eq!(config.token.as_deref(), Some("fixture.not.a.real.token"));
        assert_eq!(config.hf_token, "fixture-hf");
        assert_eq!(config.operators.len(), 2);
        assert!(config.entry.is_none());
    }

    #[test]
    fn defaults_to_the_bundled_host() {
        let dir = fixture(Some(CONFIG));
        let config = load_config(dir.path(), false).unwrap();
        assert!(config.entry.is_none());
    }

    #[test]
    fn rejects_missing_or_invalid_credentials() {
        let dir = fixture(Some(&CONFIG.replace("fixture.not.a.real.token", "")));
        assert!(load_config(dir.path(), false).unwrap_err().message().contains("DISCORD_TOKEN"));

        let dir = fixture(Some(&CONFIG.replace("123456789012345678", "invalid")));
        assert!(load_config(dir.path(), false).unwrap_err().message().contains("DISCORD_GUILD_ID"));

        let dir = fixture(Some(&CONFIG.replace("123456789012345679", "invalid")));
        assert!(load_config(dir.path(), false).unwrap_err().message().contains("DISCORD_OPERATOR_IDS"));
    }

    #[test]
    fn missing_env_and_entry_fail_early() {
        let dir = fixture(None);
        assert!(load_config(dir.path(), false).unwrap_err().message().contains("Missing .env"));

        let dir = fixture(Some(&format!("{CONFIG}BOT_ENTRY=nope.mjs\n")));
        assert!(load_config(dir.path(), false).is_ok());
    }

    #[test]
    fn validates_voice_profiles_and_flags() {
        let dir = fixture(Some(CONFIG));
        let config = load_config(dir.path(), false).unwrap();
        assert_eq!(config.voice_endpoint, VoiceEndpoint::Standard);
        assert_eq!(config.voice_sentence, VoiceSentence::Sentence);
        assert!(!config.voice_dialog_draft);
        assert!(!config.dialog_mtp);
        assert!(config.nerve_draft);

        for (line, message) in [
            ("KIKU_VOICE_ENDPOINT=unknown", "KIKU_VOICE_ENDPOINT"),
            ("KIKU_VOICE_SENTENCE=unknown", "KIKU_VOICE_SENTENCE"),
            ("KIKU_VOICE_DIALOG_DRAFT=unknown", "KIKU_VOICE_DIALOG_DRAFT"),
            ("KIKU_VOICE_SAVED_CLOCK=unknown", "KIKU_VOICE_SAVED_CLOCK"),
            ("KIKU_VOICE_DIRECT_MEMORY=unknown", "KIKU_VOICE_DIRECT_MEMORY"),
            ("KIKU_DIALOG_MTP=unknown", "KIKU_DIALOG_MTP"),
            ("KIKU_NERVE_DRAFT=unknown", "KIKU_NERVE_DRAFT"),
            ("KIKU_NEMOTRON_DEVICE=unknown", "KIKU_NEMOTRON_DEVICE"),
        ] {
            let dir = fixture(Some(&format!("{CONFIG}{line}\n")));
            assert!(
                load_config(dir.path(), false).unwrap_err().message().contains(message),
                "{line}"
            );
        }
    }

    #[test]
    fn local_mode_ignores_discord_credentials() {
        let dir = fixture(Some("KIKU_VOICE_ENDPOINT=continuation\n"));
        let config = load_config(dir.path(), true).unwrap();
        assert!(config.token.is_none());
        assert!(config.guild.is_none());
        assert!(config.operators.is_empty());
        assert_eq!(config.voice_endpoint, VoiceEndpoint::Continuation);
    }

    #[test]
    fn dialogue_url_requires_https_or_loopback_http() {
        let dir = fixture(Some(&format!("{CONFIG}HARU_DIALOG_URL=http://10.0.0.2:8080\n")));
        assert!(load_config(dir.path(), false).unwrap_err().message().contains("HARU_DIALOG_URL"));

        let dir = fixture(Some(&format!("{CONFIG}HARU_DIALOG_URL=http://127.0.0.1:8080\nHARU_DIALOG_KEY=k\n")));
        let config = load_config(dir.path(), false).unwrap();
        assert_eq!(config.cascade_overrides["HARU_DIALOG_URL"], "http://127.0.0.1:8080");
        assert_eq!(config.cascade_overrides["HARU_DIALOG_KEY"], "k");
    }

    #[test]
    fn sov_omni_url_is_validated() {
        let dir = fixture(Some(&format!("{CONFIG}KIKU_SOV_OMNI_URL=http://10.0.0.2:8000\n")));
        assert!(load_config(dir.path(), false).is_err());

        let dir = fixture(Some(&format!("{CONFIG}KIKU_SOV_OMNI_URL=http://127.0.0.1:8000\n")));
        let config = load_config(dir.path(), false).unwrap();
        assert!(config.sov_omni.is_some());
    }
}