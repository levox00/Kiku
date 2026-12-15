//! Tool-path validation for `setup/tools.json`.

use std::path::Path;

use serde::Deserialize;

use crate::error::{ConfigError, Result};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Tools {
    /// Retained for older tools.json files. The Rust runtime does not use Node.
    #[serde(default)]
    pub node: String,
    pub ffmpeg: String,
    pub ffprobe: String,
    #[serde(default)]
    pub python: String,
}

fn exists(path: &str) -> bool {
    !path.is_empty() && Path::new(path).exists()
}

/// Load and validate the tool paths written by `INSTALL.cmd`.
///
/// `python` is optional and is blanked when its path is missing.
pub fn load_tools(root: &Path) -> Result<Tools> {
    let path = root.join("setup").join("tools.json");
    let raw = std::fs::read_to_string(&path)
        .map_err(|_| ConfigError::new("Run INSTALL.cmd first."))?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut tools: Tools = serde_json::from_str(raw)
        .map_err(|_| ConfigError::new("setup/tools.json is not valid JSON."))?;

    for (key, value) in [("ffmpeg", &tools.ffmpeg), ("ffprobe", &tools.ffprobe)] {
        if !exists(value) {
            return Err(ConfigError::new(format!(
                "Missing {key}. Rerun INSTALL.cmd."
            )));
        }
    }
    if !exists(&tools.node) {
        tools.node.clear();
    }
    if !exists(&tools.python) {
        tools.python.clear();
    }
    Ok(tools)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_tools(dir.path()).unwrap_err().message().contains("INSTALL"));
    }

    #[test]
    fn validates_paths_and_optional_python() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("setup")).unwrap();
        let exe = dir.path().join("setup").join("studio-host.mjs");
        std::fs::write(&exe, "").unwrap();
        let json = serde_json::json!({
            "node": exe,
            "ffmpeg": exe,
            "ffprobe": exe,
        });
        std::fs::write(dir.path().join("setup").join("tools.json"), json.to_string()).unwrap();
        let tools = load_tools(dir.path()).unwrap();
        assert_eq!(tools.python, "");
        assert_eq!(tools.node, exe.to_string_lossy());
    }
}