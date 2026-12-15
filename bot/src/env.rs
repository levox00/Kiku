//! `.env` parsing and child-process environment filtering.
//!
//! This mirrors `setup/config.mjs`: values are read as data and are never
//! evaluated by a shell, and child processes receive only an allowlist of
//! runtime/system variables.

use std::collections::HashMap;
use std::path::Path;

/// Read and parse a `.env` file. A missing file is an I/O error.
pub fn read_env_file(path: &Path) -> std::io::Result<HashMap<String, String>> {
    let raw = std::fs::read_to_string(path)?;
    Ok(parse_env(&raw))
}

/// Parse dotenv text.
///
/// Supported: a leading UTF-8 BOM, blank lines, full-line comments, an optional
/// `export ` prefix, single/double/backtick quotes with backslash escapes in
/// double quotes, and duplicate keys (last one wins). Inline comments are not
/// stripped, matching Node's `util.parseEnv`.
pub fn parse_env(raw: &str) -> HashMap<String, String> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut out = HashMap::new();

    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        out.insert(key.to_string(), parse_value(value));
    }

    out
}

fn parse_value(value: &str) -> String {
    let value = value.trim_start();
    let mut chars = value.chars();
    match chars.next() {
        Some(quote @ ('"' | '\'' | '`')) => {
            let mut out = String::new();
            let mut escaped = false;
            for ch in chars {
                if escaped {
                    if quote == '"' {
                        out.push(match ch {
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            '0' => '\0',
                            other => other,
                        });
                    } else {
                        out.push('\\');
                        out.push(ch);
                    }
                    escaped = false;
                    continue;
                }
                if ch == '\\' && quote == '"' {
                    escaped = true;
                    continue;
                }
                if ch == quote {
                    return out;
                }
                out.push(ch);
            }
            // Unterminated quote: keep what was read instead of panicking.
            out
        }
        _ => value.trim_end().to_string(),
    }
}

/// Whether a child process may inherit this environment variable.
///
/// Deliberately excludes tokens, API keys, NODE_OPTIONS, PYTHONPATH and every
/// other unrelated secret.
pub fn is_safe_env_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    matches!(
        k.as_str(),
        "path"
            | "systemroot"
            | "windir"
            | "comspec"
            | "pathext"
            | "programfiles"
            | "programfiles(x86)"
            | "programdata"
            | "commonprogramfiles"
            | "commonprogramfiles(x86)"
            | "userprofile"
            | "home"
            | "homedrive"
            | "homepath"
            | "appdata"
            | "localappdata"
            | "temp"
            | "tmp"
            | "username"
            | "number_of_processors"
            | "processor_architecture"
            | "lang"
            | "cuda_visible_devices"
            | "cuda_path"
            | "ssl_cert_file"
            | "ssl_cert_dir"
            | "https_proxy"
            | "http_proxy"
            | "no_proxy"
            | "all_proxy"
    ) || k.starts_with("lc_")
}

/// The inherited environment filtered by [`is_safe_env_key`].
pub fn safe_env() -> HashMap<String, String> {
    std::env::vars()
        .filter(|(key, _)| is_safe_env_key(key))
        .collect()
}

/// The allowlisted portion of an arbitrary environment map.
pub fn safe_env_from<'a, I>(vars: I) -> HashMap<String, String>
where
    I: IntoIterator<Item = (&'a String, &'a String)>,
{
    vars.into_iter()
        .filter(|(key, _)| is_safe_env_key(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}


/// Credential-free environment for model and audio workers.
///
/// Unlike [`safe_env`], this keeps ordinary system variables and only strips
/// keys that look like secrets, mirroring `src/safe-child-env.js`.
pub fn is_secret_env_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace('-', "_");
    [
        "token",
        "secret",
        "password",
        "passwd",
        "passphrase",
        "api_key",
        "apikey",
        "access_key",
        "accesskey",
        "private_key",
        "privatekey",
        "credential",
        "authorization",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

pub fn safe_child_env() -> HashMap<String, String> {
    std::env::vars()
        .filter(|(key, _)| !is_secret_env_key(key))
        .collect()
}

pub fn safe_child_env_from<'a, I>(vars: I) -> HashMap<String, String>
where
    I: IntoIterator<Item = (&'a String, &'a String)>,
{
    vars.into_iter()
        .filter(|(key, _)| !is_secret_env_key(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bom_quotes_spaces_and_operators() {
        let raw = "\u{feff}DISCORD_TOKEN=fixture.not.a.real.token\nDISCORD_GUILD_ID=123456789012345678\nHF_TOKEN=\"fixture-hf\"\nBOT_ENTRY=\"my bot.mjs\"\n";
        let env = parse_env(raw);
        assert_eq!(env["DISCORD_TOKEN"], "fixture.not.a.real.token");
        assert_eq!(env["HF_TOKEN"], "fixture-hf");
        assert_eq!(env["BOT_ENTRY"], "my bot.mjs");
    }

    #[test]
    fn never_evaluates_shell_text() {
        let env = parse_env("HF_TOKEN=\"$(touch no-file)\"\n");
        assert_eq!(env["HF_TOKEN"], "$(touch no-file)");
    }

    #[test]
    fn duplicate_keys_take_the_last_value() {
        let env = parse_env("A=1\nA=2\n");
        assert_eq!(env["A"], "2");
    }

    #[test]
    fn child_env_strips_credentials_but_keeps_system_variables() {
        let source = HashMap::from([
            ("Path".to_string(), "path".to_string()),
            ("DISCORD_TOKEN".to_string(), "secret".to_string()),
            ("OPENAI_API_KEY".to_string(), "secret".to_string()),
            ("HF_TOKEN".to_string(), "secret".to_string()),
            ("MY_PASSWORD".to_string(), "secret".to_string()),
            ("PYTHONPATH".to_string(), "allowed".to_string()),
        ]);
        let child = safe_child_env_from(source.iter());
        assert_eq!(child["Path"], "path");
        assert_eq!(child["PYTHONPATH"], "allowed");
        assert!(!child.contains_key("DISCORD_TOKEN"));
        assert!(!child.contains_key("OPENAI_API_KEY"));
        assert!(!child.contains_key("HF_TOKEN"));
        assert!(!child.contains_key("MY_PASSWORD"));
    }

    #[test]
    fn filters_secrets_and_injection_variables() {
        let source = HashMap::from([
            ("Path".to_string(), "path".to_string()),
            ("SYSTEMROOT".to_string(), "root".to_string()),
            ("DISCORD_TOKEN".to_string(), "secret".to_string()),
            ("OPENAI_API_KEY".to_string(), "secret".to_string()),
            ("HF_TOKEN".to_string(), "secret".to_string()),
            ("NODE_OPTIONS".to_string(), "--require malicious".to_string()),
            ("PYTHONPATH".to_string(), "malicious".to_string()),
        ]);
        let safe = safe_env_from(source.iter());
        assert_eq!(safe.len(), 2);
        assert_eq!(safe["Path"], "path");
        assert_eq!(safe["SYSTEMROOT"], "root");
    }
}