//! Local llama.cpp dialogue/brain servers, ported from
//! `src/models/text-manager.js`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::model_catalog::{ModelEntry, DEFAULT_DIALOG_ID, TEXT_MODELS};

const MTP_VRAM_ALLOWANCE_MIB: i64 = 256;
const MTP_ARGS: [&str; 4] = ["--spec-type", "draft-mtp", "--spec-draft-n-max", "2"];

#[derive(Debug)]
pub enum TextModelError {
    Message(String),
    Io(std::io::Error),
    Json(serde_json::Error),
    Http(reqwest::Error),
}

impl TextModelError {
    pub fn message(&self) -> String {
        match self {
            Self::Message(message) => message.clone(),
            Self::Io(error) => error.to_string(),
            Self::Json(error) => error.to_string(),
            Self::Http(error) => error.to_string(),
        }
    }
}

impl std::fmt::Display for TextModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for TextModelError {}

impl From<std::io::Error> for TextModelError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for TextModelError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

type Result<T> = std::result::Result<T, TextModelError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(TextModelError::Message(message.into()))
}

#[derive(Debug, Clone)]
pub struct TextOptions {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub backend: String,
    pub dialog_gpu_layers: i64,
    pub multi_token_prediction: bool,
    pub vram_reserve_mb: i64,
    pub gpu_free_mb: Option<i64>,
}

impl TextOptions {
    pub fn new(root: &Path, data_dir: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
            backend: "auto".to_string(),
            dialog_gpu_layers: 99,
            multi_token_prediction: false,
            vram_reserve_mb: 512,
            gpu_free_mb: None,
        }
    }
}

#[derive(Debug, Clone)]
struct Running {
    id: String,
    device: String,
    child: Arc<Mutex<Child>>,
}

pub struct TextModels {
    options: Mutex<TextOptions>,
    selection: Mutex<Map<String, Value>>,
    running: Mutex<HashMap<String, Running>>,
    state_path: PathBuf,
    http: reqwest::Client,
}

impl TextModels {
    pub fn new(options: TextOptions) -> Result<Self> {
        let state_path = options.data_dir.join("cascade-text-models.json");
        let selection = std::fs::read_to_string(&state_path)
            .ok()
            .and_then(|body| serde_json::from_str::<Value>(&body).ok())
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        let mut selection = selection;
        if !selection.contains_key("brain") {
            if let Some(brain) = Self::spec_static("brain-qwen35-2b-q6") {
                if Self::installed_static(&options.root, brain) {
                    selection.insert("brain".to_string(), Value::from(brain.id.clone()));
                }
            }
        }
        Ok(Self {
            options: Mutex::new(options),
            selection: Mutex::new(selection),
            running: Mutex::new(HashMap::new()),
            state_path,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(2))
                .build()
                .map_err(TextModelError::Http)?,
        })
    }

    fn spec_static(id: &str) -> Option<&'static ModelEntry> {
        TEXT_MODELS.iter().find(|model| model.id == id)
    }

    pub fn spec(&self, id: &str) -> Option<&'static ModelEntry> {
        Self::spec_static(id)
    }

    pub fn path_static(root: &Path, model: &ModelEntry) -> PathBuf {
        let dir = model.dir.clone().unwrap_or_else(|| format!("text/{}", model.id));
        let file = model.files.first().map(|file| file.name.clone()).unwrap_or_default();
        let current = root.join("models").join(&dir).join(&file);
        if current.exists() {
            return current;
        }
        if model.id == "brain-qwen35-2b-q8-unsloth" {
            let existing = root.join("Brain_Cascade_Starter").join("models").join("brain").join(&file);
            if existing.exists() {
                return existing;
            }
        }
        if model.id == "dialog-qwen35-heretic" {
            let existing = root.join("Brain_Cascade_Starter").join("models").join("dialog").join(&file);
            if existing.exists() {
                return existing;
            }
        }
        current
    }

    pub fn path(&self, model: &ModelEntry) -> PathBuf {
        // Paths are read-only; the lock is not needed for the root.
        let root = self.options.try_lock().map(|options| options.root.clone()).unwrap_or_default();
        Self::path_static(&root, model)
    }

    fn installed_static(root: &Path, model: &ModelEntry) -> bool {
        let Some(file) = model.files.first() else {
            return false;
        };
        std::fs::metadata(Self::path_static(root, model))
            .map(|metadata| metadata.len() == file.size)
            .unwrap_or(false)
    }

    pub fn installed(&self, model: &ModelEntry) -> bool {
        let root = self.options.try_lock().map(|options| options.root.clone()).unwrap_or_default();
        Self::installed_static(&root, model)
    }

    fn cpu_only_runtime(root: &Path) -> bool {
        let dir = root.join("vendor").join("llama.cpp");
        dir.join("kiku-cpu-runtime").exists() && !dir.join("ggml-cuda.dll").exists()
    }

    pub fn default_backend(&self) -> String {
        let backend = self.options.try_lock().map(|options| options.backend.clone()).unwrap_or_else(|_| "auto".to_string());
        let root = self.options.try_lock().map(|options| options.root.clone()).unwrap_or_default();
        if backend == "auto" && Self::cpu_only_runtime(&root) {
            "cpu".to_string()
        } else {
            backend
        }
    }

    pub fn backend_for(&self, model: &ModelEntry) -> String {
        let base = self.default_backend();
        if base == "auto" {
            if let Some(preferred) = &model.preferred_backend {
                return preferred.clone();
            }
        }
        base
    }

    pub fn runtime_path(&self, backend: &str) -> PathBuf {
        let root = self.options.try_lock().map(|options| options.root.clone()).unwrap_or_default();
        root.join("vendor")
            .join(if backend == "vulkan" { "llama.cpp-vulkan-b13075" } else { "llama.cpp" })
            .join("llama-server.exe")
    }

    pub async fn inspect_backend(&self, backend: &str) -> Result<(PathBuf, Option<String>, Option<i64>)> {
        if !matches!(backend, "auto" | "cpu" | "cuda" | "vulkan") {
            return fail("Choose Auto, CPU, CUDA or Vulkan.");
        }
        let exe = self.runtime_path(backend);
        if !exe.exists() {
            return fail(match backend {
                "vulkan" => "Vulkan dialog runtime is not installed. Run setup/install-llama-vulkan.ps1.",
                "cuda" => "CUDA dialog runtime is not installed. Install the CUDA llama.cpp build in vendor/llama.cpp.",
                _ => "The local dialog runtime is not installed. Run setup/install-nerve-dialog.ps1.",
            });
        }
        if backend != "cuda" && backend != "vulkan" {
            return Ok((exe, None, None));
        }
        let device = if backend == "cuda" { "CUDA0" } else { "Vulkan0" };
        let mut command = Command::new(&exe);
        command.arg("--list-devices").kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(10), command.output())
            .await
            .map_err(|_| TextModelError::Message(format!("Could not check the {backend} dialog runtime.")))?
            .map_err(|_| TextModelError::Message(format!("Could not check the {backend} dialog runtime.")))?;
        let devices = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let pattern = regex::Regex::new(&format!(r"\b{}\b", regex::escape(device))).expect("device regex");
        if !pattern.is_match(&devices) {
            return fail(format!("No {backend} device is available in this runtime."));
        }
        let free = devices
            .lines()
            .find(|line| line.trim_start().starts_with(&format!("{device}:")))
            .and_then(|line| {
                let regex = regex::Regex::new(r"(\d+) MiB free\)\s*$").expect("memory regex");
                regex.captures(line).and_then(|captures| captures[1].parse::<i64>().ok())
            });
        Ok((exe, Some(device.to_string()), free))
    }

    pub async fn supports_cpu_mtp(&self, exe: &Path) -> bool {
        let mut command = Command::new(exe);
        command.arg("--help").kill_on_drop(true);
        match tokio::time::timeout(Duration::from_secs(10), command.output()).await {
            Ok(Ok(output)) => {
                let help = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
                ["draft-mtp", "--spec-draft-n-max", "--spec-draft-ngl", "--poll-draft"]
                    .iter()
                    .all(|flag| help.contains(flag))
            }
            _ => false,
        }
    }

    fn dialog_fits(&self, model: &ModelEntry, runtime_free: Option<i64>, gpu_free: Option<i64>, extra_mib: i64) -> bool {
        let options = self
            .options
            .try_lock()
            .ok()
            .map(|guard| guard.clone())
            .unwrap_or_else(|| TextOptions::new(Path::new("."), Path::new(".")));
        let free = runtime_free.or(gpu_free).or(options.gpu_free_mb);
        let Some(free) = free else {
            return false;
        };
        free >= model.vram_estimate_mb.unwrap_or(0) as i64 + options.vram_reserve_mb + extra_mib
    }

    pub fn port(role: &str) -> u16 {
        if role == "brain" { 8082 } else { 8081 }
    }

    pub async fn selected(&self) -> Map<String, Value> {
        let mut selection = self.selection.lock().await;
        if !selection.contains_key("dialog") {
            for id in [DEFAULT_DIALOG_ID, "dialog-qwen35-4b-q6"] {
                if let Some(model) = Self::spec_static(id) {
                    let root = self.options.lock().await.root.clone();
                    if Self::installed_static(&root, model) {
                        selection.insert("dialog".to_string(), Value::from(id));
                        break;
                    }
                }
            }
        }
        selection.clone()
    }

    pub async fn list(&self, benchmarks: &Value) -> Result<Vec<Value>> {
        let selected = self.selected().await;
        let base = self.default_backend();
        let options = self.options.lock().await.clone();
        let runtime_ready = self.runtime_path(&base).exists()
            && !(base == "cuda" && Self::cpu_only_runtime(&options.root));
        let running = self.running.lock().await;
        Ok(TEXT_MODELS
            .iter()
            .map(|model| {
                let backend = if base == "auto" && model.preferred_backend.is_some() {
                    model.preferred_backend.clone().unwrap_or(base.clone())
                } else {
                    base.clone()
                };
                let role = model.role.clone().unwrap_or_default();
                json!({
                    "id": model.id,
                    "label": model.label,
                    "short": model.short,
                    "role": model.role,
                    "backend": model.backend,
                    "repo": model.repo,
                    "revision": model.revision,
                    "dir": model.dir,
                    "files": [] ,
                    "path": Self::path_static(&options.root, model).to_string_lossy(),
                    "installed": Self::installed_static(&options.root, model),
                    "runtimeReady": runtime_ready,
                    "vramEstimateMb": if backend == "cpu" { 0 } else { model.vram_estimate_mb.unwrap_or(0) },
                    "active": selected.get(&role).and_then(Value::as_str) == Some(model.id.as_str()),
                    "loaded": running.get(&role).map(|record| record.id == model.id).unwrap_or(false),
                    "benchmark": benchmarks.get(&model.id).cloned().unwrap_or(Value::Null)
                })
            })
            .collect())
    }

    pub async fn healthy(&self, port: u16) -> bool {
        let url = format!("http://127.0.0.1:{port}/health");
        matches!(
            tokio::time::timeout(Duration::from_millis(600), self.http.get(&url).send()).await,
            Ok(Ok(response)) if response.status().is_success()
        )
    }

    pub async fn load(&self, id: &str) -> Result<Value> {
        let Some(model) = Self::spec_static(id) else {
            return fail("Unknown text model.");
        };
        let options = self.options.lock().await.clone();
        if !Self::installed_static(&options.root, model) {
            return fail("Download this model first.");
        }
        let role = model.role.clone().unwrap_or_default();
        let port = Self::port(&role);
        let backend = self.backend_for(model);
        let mut runtime = self.inspect_backend(&backend).await?;
        {
            let running = self.running.lock().await;
            if let Some(old) = running.get(&role) {
                if old.id == id && self.healthy(port).await {
                    return Ok(json!({"loaded": true}));
                }
            }
        }
        {
            let running = self.running.lock().await;
            if running.contains_key(&role) {
                drop(running);
                self.unload(&role).await?;
                if role == "dialog" && runtime.1.is_some() {
                    runtime = self.inspect_backend(&backend).await?;
                }
            }
        }
        if self.healthy(port).await {
            return fail(format!("Port {port} is already used by an external server; stop it yourself before switching."));
        }
        let is_dialog = role == "dialog";
        let cpu_dialog = is_dialog && backend == "cpu";
        let mut args = vec![
            "-m".to_string(),
            Self::path_static(&options.root, model).to_string_lossy().to_string(),
            "-c".to_string(),
            "8192".to_string(),
            "-np".to_string(),
            "1".to_string(),
            "-ngl".to_string(),
            if is_dialog && !cpu_dialog { options.dialog_gpu_layers.to_string() } else { "0".to_string() },
            "-t".to_string(),
            if is_dialog { if cpu_dialog { "2".to_string() } else { "6".to_string() } } else { "4".to_string() },
        ];
        if cpu_dialog {
            args.extend(["--device", "none", "-tb", "4", "--poll", "0"].iter().map(|value| value.to_string()));
        }
        if is_dialog {
            if let Some(device) = &runtime.1 {
                args.push("--device".to_string());
                args.push(device.clone());
            }
        }
        let qwen_mtp = options.multi_token_prediction && id == "dialog-qwen35-4b-q6";
        if cpu_dialog && qwen_mtp {
            if self.supports_cpu_mtp(&runtime.0).await {
                args.extend(MTP_ARGS.iter().map(|value| value.to_string()));
                args.extend(["--spec-draft-ngl", "0", "--poll-draft", "0"].iter().map(|value| value.to_string()));
            }
        } else if is_dialog && !cpu_dialog {
            let wants_mtp = qwen_mtp && runtime.1.as_deref() == Some("CUDA0") && options.dialog_gpu_layers == 26;
            if wants_mtp && self.dialog_fits(model, runtime.2, options.gpu_free_mb, MTP_VRAM_ALLOWANCE_MIB) {
                args.extend(MTP_ARGS.iter().map(|value| value.to_string()));
            } else if !self.dialog_fits(model, runtime.2, options.gpu_free_mb, 0) {
                return fail("Not enough confirmed free VRAM for this dialog model and reserve.");
            }
        }
        args.extend([
            "--host".to_string(),
            "127.0.0.1".to_string(),
            "--port".to_string(),
            port.to_string(),
            "--sleep-idle-seconds".to_string(),
            "300".to_string(),
        ]);

        let mut command = Command::new(&runtime.0);
        command
            .args(&args)
            .current_dir(&options.root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let child = command.spawn()?;
        let device = if !is_dialog || cpu_dialog || options.dialog_gpu_layers == 0 {
            "cpu".to_string()
        } else {
            backend.clone()
        };
        let record = Running {
            id: id.to_string(),
            device,
            child: Arc::new(Mutex::new(child)),
        };
        self.running.lock().await.insert(role.clone(), record);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            if self.healthy(port).await {
                let mut selected = self.selection.lock().await;
                selected.insert(role.clone(), Value::from(id));
                std::fs::create_dir_all(&options.data_dir)?;
                std::fs::write(&self.state_path, serde_json::to_string_pretty(&Value::Object(selected.clone()))?)?;
                return Ok(json!({"loaded": true, "id": id, "role": role}));
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = self.unload(&role).await;
                return fail("llama.cpp did not become ready in time.");
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }

    pub async fn unload(&self, role: &str) -> Result<bool> {
        let Some(record) = self.running.lock().await.remove(role) else {
            return Ok(false);
        };
        let mut child = record.child.lock().await;
        let _ = child.kill().await;
        Ok(true)
    }

    pub async fn unload_all(&self) -> Value {
        let mut unloaded = Vec::new();
        let mut warnings = Vec::new();
        for role in ["dialog", "brain"] {
            match self.unload(role).await {
                Ok(true) => unloaded.push(role),
                Ok(false) => {}
                Err(error) => warnings.push(error.message()),
            }
        }
        json!({"unloaded": unloaded, "warnings": warnings})
    }

    pub async fn benchmark(&self, id: &str) -> Result<Value> {
        let Some(model) = Self::spec_static(id) else {
            return fail("Load this text model before benchmarking.");
        };
        let role = model.role.clone().unwrap_or_default();
        {
            let running = self.running.lock().await;
            if running.get(&role).map(|record| record.id.as_str()) != Some(id) {
                return fail("Load this text model before benchmarking.");
            }
        }
        let started = std::time::Instant::now();
        let response = self
            .http
            .post(format!("http://127.0.0.1:{}/v1/chat/completions", Self::port(&role)))
            .json(&json!({
                "model": "local",
                "messages": [{"role": "user", "content": "Reply with one short sentence about the weather."}],
                "max_tokens": 64,
                "temperature": 0,
                "stream": false,
                "chat_template_kwargs": {"enable_thinking": false}
            }))
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(TextModelError::Http)?;
        if !response.status().is_success() {
            return fail(format!("Text benchmark returned HTTP {}.", response.status()));
        }
        let data: Value = response.json().await.map_err(TextModelError::Http)?;
        let seconds = started.elapsed().as_secs_f64();
        let tokens = data.get("usage").and_then(|usage| usage.get("completion_tokens")).and_then(Value::as_f64).unwrap_or(0.0);
        let content = data
            .get("choices")
            .and_then(|choices| choices.get(0))
            .and_then(|choice| choice.get("message"))
            .and_then(|message| message.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if content.trim().is_empty() {
            return fail("Text benchmark returned no answer.");
        }
        let tokens_per_second = if tokens > 0.0 && seconds > 0.0 {
            Value::from(tokens / seconds)
        } else {
            Value::Null
        };
        Ok(json!({
            "wallSec": seconds,
            "completionTokens": tokens,
            "tokensPerSecond": tokens_per_second,
        }))
    }

    pub async fn set_backend(&self, backend: &str) {
        self.options.lock().await.backend = backend.to_string();
    }

    pub async fn set_gpu_free(&self, free: Option<i64>) {
        self.options.lock().await.gpu_free_mb = free;
    }

    pub async fn set_gpu_layers(&self, layers: i64) {
        self.options.lock().await.dialog_gpu_layers = layers;
    }

    pub async fn set_multi_token_prediction(&self, enabled: bool) {
        self.options.lock().await.multi_token_prediction = enabled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, TextModels) {
        let dir = tempfile::tempdir().unwrap();
        let options = TextOptions {
            root: dir.path().to_path_buf(),
            data_dir: dir.path().to_path_buf(),
            backend: "auto".to_string(),
            dialog_gpu_layers: 99,
            multi_token_prediction: false,
            vram_reserve_mb: 512,
            gpu_free_mb: Some(12_000),
        };
        let models = TextModels::new(options).unwrap();
        (dir, models)
    }

    #[test]
    fn runtime_ports_are_fixed_per_role() {
        assert_eq!(TextModels::port("brain"), 8082);
        assert_eq!(TextModels::port("dialog"), 8081);
    }

    #[test]
    fn selection_starts_empty_without_installed_models() {
        let (_dir, models) = fixture();
        let selected = tokio::runtime::Runtime::new().unwrap().block_on(models.selected());
        assert!(selected.is_empty());
    }

    #[test]
    fn unknown_backend_is_rejected() {
        let (_dir, models) = fixture();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let error = runtime.block_on(models.inspect_backend("turbo")).unwrap_err();
        assert!(error.message().contains("Choose Auto, CPU, CUDA or Vulkan"));
    }

    #[test]
    fn list_marks_runtime_missing_without_a_runtime_install() {
        let (_dir, models) = fixture();
        let rows = tokio::runtime::Runtime::new().unwrap().block_on(models.list(&json!({}))).unwrap();
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|row| row["runtimeReady"] == false));
    }
}