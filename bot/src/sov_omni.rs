//! Validation for the optional external SOV-Omni vLLM endpoint.
//!
//! Mirrors `src/models/sov-omni.js`: only a bare loopback origin is accepted,
//! and the chat/models paths are derived from it.

use url::Url;

use crate::error::{ConfigError, Result};

/// Published Hugging Face snapshot used as the served model name.
pub const SOV_OMNI_REPO: &str = "salesforce-sovereign-intelligence/SOV-Omni-1-Mini";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SovOmniDialog {
    pub chat_url: String,
    pub models_url: String,
    pub model: String,
    pub api_key: String,
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

/// Validate a configured SOV-Omni origin.
///
/// Returns `Ok(None)` when no URL is configured.
pub fn sov_omni_dialog(value: &str, api_key: &str) -> Result<Option<SovOmniDialog>> {
    if value.is_empty() {
        return Ok(None);
    }

    let url = Url::parse(value).map_err(|_| {
        ConfigError::new(
            "KIKU_SOV_OMNI_URL must be a loopback vLLM origin, for example http://127.0.0.1:8000.",
        )
    })?;

    let valid = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(is_loopback)
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none();

    if !valid {
        return Err(ConfigError::new(
            "KIKU_SOV_OMNI_URL must be a loopback vLLM origin, for example http://127.0.0.1:8000.",
        ));
    }

    Ok(Some(SovOmniDialog {
        chat_url: url
            .join("/v1/chat/completions")
            .map_err(|_| ConfigError::new("KIKU_SOV_OMNI_URL is not usable."))?
            .to_string(),
        models_url: url
            .join("/v1/models")
            .map_err(|_| ConfigError::new("KIKU_SOV_OMNI_URL is not usable."))?
            .to_string(),
        model: SOV_OMNI_REPO.to_string(),
        api_key: api_key.to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_loopback_origin() {
        let dialog = sov_omni_dialog("http://127.0.0.1:8000", "key").unwrap().unwrap();
        assert_eq!(dialog.chat_url, "http://127.0.0.1:8000/v1/chat/completions");
        assert_eq!(dialog.models_url, "http://127.0.0.1:8000/v1/models");
        assert_eq!(dialog.model, SOV_OMNI_REPO);
        assert_eq!(dialog.api_key, "key");
    }

    #[test]
    fn accepts_localhost_https_and_no_url() {
        assert!(sov_omni_dialog("https://localhost:8000", "").unwrap().is_some());
        assert!(sov_omni_dialog("", "").unwrap().is_none());
    }

    #[test]
    fn rejects_remote_credentials_paths_and_queries() {
        for value in [
            "http://10.0.0.2:8000",
            "http://user:pass@127.0.0.1:8000",
            "http://127.0.0.1:8000/chat",
            "http://127.0.0.1:8000?x=1",
            "ftp://127.0.0.1:8000",
            "not a url",
        ] {
            assert!(sov_omni_dialog(value, "").is_err(), "{value}");
        }
    }
}