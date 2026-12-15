//! CPU semantic reranking worker, ported from `src/models/embedding.js`.
//!
//! One Python worker at a time, JSON lines in/out, bounded queue via a request
//! lock, 30 s inference timeout and cooperative cancellation.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex};
use tokio_util::sync::CancellationToken;

pub const E5_MODEL_ID: &str = "embedding-e5-small";
pub const E5_MODEL_LABEL: &str = "Multilingual E5 Small";
const INFERENCE_TIMEOUT: Duration = Duration::from_secs(30);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum EmbeddingError {
    Message(String),
    Cancelled,
    Io(std::io::Error),
    Json(serde_json::Error),
    Timeout,
}

impl EmbeddingError {
    pub fn message(&self) -> String {
        match self {
            Self::Message(message) => message.clone(),
            Self::Cancelled => "The embedding request was cancelled.".to_string(),
            Self::Io(error) => error.to_string(),
            Self::Json(error) => error.to_string(),
            Self::Timeout => "Embedding inference timed out.".to_string(),
        }
    }
}

impl std::fmt::Display for EmbeddingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for EmbeddingError {}

impl From<std::io::Error> for EmbeddingError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for EmbeddingError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

type Result<T> = std::result::Result<T, EmbeddingError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(EmbeddingError::Message(message.into()))
}

fn e5_model() -> Value {
    json!({
        "id": E5_MODEL_ID,
        "label": E5_MODEL_LABEL,
        "short": "E5 Small",
        "role": "embedding",
        "component": true,
        "backend": "CPU embeddings",
        "quantization": "fp32",
        "languages": ["en", "de"],
        "pipelines": ["cascade", "semi-full-duplex"],
        "vramEstimateMb": 0,
        "capabilities": {"embedding": true},
        "support": {
            "status": "experimental",
            "reason": "CPU semantic reranking of the first 50 authorized active memory nodes; falls back to keyword search."
        }
    })
}

struct Worker {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    sequence: AtomicU64,
    runtime: String,
}

pub struct EmbeddingSearch {
    root: PathBuf,
    python: PathBuf,
    data_dir: PathBuf,
    backend: String,
    model_dir: PathBuf,
    state_file: PathBuf,
    enabled: AtomicBool,
    worker: Mutex<Option<Arc<Worker>>>,
    spawn_lock: Mutex<()>,
    request_lock: Mutex<()>,
}

impl EmbeddingSearch {
    pub fn new(root: &Path, python: &Path, data_dir: &Path, backend: &str) -> Result<Self> {
        if !matches!(backend, "auto" | "onnx" | "torch") {
            return fail("Unsupported embedding backend.");
        }
        let model_dir = root.join("Brain_Cascade_Starter").join("models").join("embedding").join("e5-small");
        let state_file = data_dir.join("embedding-model.json");
        let enabled = std::fs::read_to_string(&state_file)
            .ok()
            .and_then(|body| serde_json::from_str::<Value>(&body).ok())
            .and_then(|value| value.get("enabled").and_then(Value::as_bool))
            .unwrap_or_else(|| Self::probe_available(root, python, &model_dir));
        Ok(Self {
            root: root.to_path_buf(),
            python: python.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
            backend: backend.to_string(),
            model_dir,
            state_file,
            enabled: AtomicBool::new(enabled),
            worker: Mutex::new(None),
            spawn_lock: Mutex::new(()),
            request_lock: Mutex::new(()),
        })
    }

    fn probe_available(root: &Path, python: &Path, model_dir: &Path) -> bool {
        python.exists()
            && root.join("setup").join("embedding_worker.py").exists()
            && ["config.json", "model.safetensors", "tokenizer.json"]
                .iter()
                .all(|name| model_dir.join(name).exists())
    }

    pub fn available(&self) -> bool {
        Self::probe_available(&self.root, &self.python, &self.model_dir)
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn runtime(&self) -> Option<String> {
        self.worker.try_lock().ok().and_then(|worker| worker.as_ref().map(|worker| worker.runtime.clone()))
    }

    pub fn list(&self, benchmarks: &Value) -> Vec<Value> {
        let mut model = e5_model();
        if let Some(object) = model.as_object_mut() {
            object.insert(
                "backend".to_string(),
                Value::from(match self.runtime().as_deref() {
                    Some("onnx") => "ONNX Runtime CPU",
                    Some("torch") => "Transformers CPU",
                    _ => "CPU embeddings",
                }),
            );
            object.insert("path".to_string(), Value::from(self.model_dir.to_string_lossy().to_string()));
            object.insert("installed".to_string(), Value::from(self.available()));
            object.insert("active".to_string(), Value::from(self.enabled()));
            object.insert(
                "loaded".to_string(),
                Value::from(self.worker.try_lock().ok().and_then(|worker| worker.as_ref().map(|_| true)).unwrap_or(false)),
            );
            object.insert(
                "benchmark".to_string(),
                benchmarks.get(E5_MODEL_ID).cloned().unwrap_or(Value::Null),
            );
        }
        vec![model]
    }

    pub async fn load(&self, id: &str) -> Result<Value> {
        if id != E5_MODEL_ID || !self.available() {
            return fail("The E5 model or its Python runtime is missing.");
        }
        self.warm().await?;
        self.enabled.store(true, Ordering::SeqCst);
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::write(&self.state_file, json!({"enabled": true}).to_string())?;
        Ok(json!({"selected": true, "id": id}))
    }

    pub async fn warm(&self) -> Result<String> {
        let _guard = self.spawn_lock.lock().await;
        if let Some(worker) = self.worker.lock().await.clone() {
            return Ok(worker.runtime.clone());
        }
        if !self.available() {
            return fail("Embedding model or runtime is missing.");
        }
        let script = self.root.join("setup").join("embedding_worker.py");
        let mut command = Command::new(&self.python);
        command
            .arg("-u")
            .arg(script)
            .arg(&self.model_dir)
            .arg(&self.backend)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command.env_clear();
        for (key, value) in crate::env::safe_env() {
            command.env(key, value);
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| EmbeddingError::Message("Embedding worker has no stdin.".to_string()))?;
        let stdout = child.stdout.take().ok_or_else(|| EmbeddingError::Message("Embedding worker has no stdout.".to_string()))?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(_)) = lines.next_line().await {}
            });
        }

        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> = Arc::new(Mutex::new(HashMap::new()));
        let (ready_tx, ready_rx) = oneshot::channel::<String>();
        let reader_pending = pending.clone();
        tokio::spawn(async move {
            let mut ready_tx = Some(ready_tx);
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if message.get("ready").and_then(Value::as_bool) == Some(true) {
                    if let Some(sender) = ready_tx.take() {
                        let _ = sender.send(
                            message
                                .get("backend")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        );
                    }
                    continue;
                }
                if let Some(id) = message.get("id").and_then(Value::as_u64) {
                    let sender = reader_pending.lock().await.remove(&id);
                    if let Some(sender) = sender {
                        let _ = sender.send(message);
                    }
                }
            }
        });

        let runtime = match tokio::time::timeout(STARTUP_TIMEOUT, ready_rx).await {
            Ok(Ok(runtime)) => runtime,
            Ok(Err(_)) => {
                let _ = child.kill().await;
                return fail("Embedding worker stopped during startup.");
            }
            Err(_) => {
                let _ = child.kill().await;
                return fail("Embedding model startup timed out.");
            }
        };

        let worker = Arc::new(Worker {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending,
            sequence: AtomicU64::new(0),
            runtime: runtime.clone(),
        });
        *self.worker.lock().await = Some(worker);
        Ok(runtime)
    }

    async fn request(&self, body: Value, result_field: &str, cancel: Option<&CancellationToken>) -> Result<Value> {
        if !self.enabled() {
            return fail("Embeddings are disabled.");
        }
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(EmbeddingError::Cancelled);
        }
        let _guard = self.request_lock.lock().await;
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(EmbeddingError::Cancelled);
        }
        self.warm().await?;
        let worker = self
            .worker
            .lock()
            .await
            .clone()
            .ok_or_else(|| EmbeddingError::Message("Embedding worker stopped.".to_string()))?;
        let id = worker.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let (sender, receiver) = oneshot::channel();
        worker.pending.lock().await.insert(id, sender);

        let mut message = match body {
            Value::Object(object) => object,
            _ => Map::new(),
        };
        message.insert("id".to_string(), Value::from(id));
        let line = format!("{}\n", Value::Object(message));
        {
            let mut stdin = worker.stdin.lock().await;
            if let Err(error) = stdin.write_all(line.as_bytes()).await {
                worker.pending.lock().await.remove(&id);
                return Err(EmbeddingError::Io(error));
            }
            if let Err(error) = stdin.flush().await {
                worker.pending.lock().await.remove(&id);
                return Err(EmbeddingError::Io(error));
            }
        }

        let response = if let Some(cancel) = cancel {
            tokio::select! {
                response = receiver => response.map_err(|_| EmbeddingError::Message("Embedding worker stopped.".to_string())),
                _ = cancel.cancelled() => {
                    worker.pending.lock().await.remove(&id);
                    Err(EmbeddingError::Cancelled)
                }
                _ = tokio::time::sleep(INFERENCE_TIMEOUT) => {
                    worker.pending.lock().await.remove(&id);
                    Err(EmbeddingError::Timeout)
                }
            }
        } else {
            match tokio::time::timeout(INFERENCE_TIMEOUT, receiver).await {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(_)) => Err(EmbeddingError::Message("Embedding worker stopped.".to_string())),
                Err(_) => {
                    worker.pending.lock().await.remove(&id);
                    Err(EmbeddingError::Timeout)
                }
            }
        }?;

        if let Some(error) = response.get("error").and_then(Value::as_str) {
            return fail(error);
        }
        Ok(response.get(result_field).cloned().unwrap_or(Value::Null))
    }

    pub async fn rank(&self, query: &str, passages: &[String], cancel: Option<&CancellationToken>) -> Result<Value> {
        self.request(json!({"query": query, "passages": passages}), "scores", cancel).await
    }

    pub async fn select(
        &self,
        query: &str,
        passages: &[String],
        limit: usize,
        cancel: Option<&CancellationToken>,
    ) -> Result<Value> {
        self.request(
            json!({"query": query, "passages": passages, "limit": limit}),
            "selection",
            cancel,
        )
        .await
    }

    pub async fn prime(
        &self,
        passages: &[String],
        cancel: Option<&CancellationToken>,
    ) -> Result<Value> {
        self.request(json!({"prime": true, "passages": passages}), "primed", cancel).await
    }

    pub async fn benchmark(&self) -> Result<Value> {
        let started = std::time::Instant::now();
        let scores = self
            .rank(
                "I like coffee",
                &[
                    "I enjoy drinking coffee.".to_string(),
                    "My bicycle is blue.".to_string(),
                ],
                None,
            )
            .await?;
        let Some(scores) = scores.as_array() else {
            return fail("Embedding benchmark returned invalid scores.");
        };
        if scores.len() != 2 {
            return fail("Embedding benchmark returned invalid scores.");
        }
        Ok(json!({
            "wallSec": started.elapsed().as_secs_f64(),
            "semanticScore": scores[0],
            "unrelatedScore": scores[1]
        }))
    }

    pub fn disable(&self) -> Result<Value> {
        self.enabled.store(false, Ordering::SeqCst);
        if let Ok(mut worker) = self.worker.try_lock() {
            if let Some(worker) = worker.take() {
                tokio::spawn(async move {
                    let _ = worker.child.lock().await.kill().await;
                });
            }
        }
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::write(&self.state_file, json!({"enabled": false}).to_string())?;
        Ok(json!({"enabled": false}))
    }

    pub async fn stop(&self) {
        if let Some(worker) = self.worker.lock().await.take() {
            let _ = worker.child.lock().await.kill().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(available: bool) -> (tempfile::TempDir, EmbeddingSearch) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("setup")).unwrap();
        std::fs::write(root.join("setup").join("embedding_worker.py"), "").unwrap();
        let model = root
            .join("Brain_Cascade_Starter")
            .join("models")
            .join("embedding")
            .join("e5-small");
        std::fs::create_dir_all(&model).unwrap();
        if available {
            for name in ["config.json", "model.safetensors", "tokenizer.json"] {
                std::fs::write(model.join(name), "").unwrap();
            }
        }
        let python = root.join("python.exe");
        if available {
            std::fs::write(&python, "").unwrap();
        }
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let search = EmbeddingSearch::new(root, &python, &data, "auto").unwrap();
        (dir, search)
    }

    #[test]
    fn availability_requires_the_worker_and_model_files() {
        let (_dir, search) = fixture(true);
        assert!(search.available());
        let (_dir, search) = fixture(false);
        assert!(!search.available());
    }

    #[test]
    fn disable_persists_and_blocks_requests() {
        let (_dir, search) = fixture(true);
        assert!(search.enabled());
        search.disable().unwrap();
        assert!(!search.enabled());
        let err = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(search.rank("coffee", &["coffee".to_string()], None))
            .unwrap_err();
        assert!(err.message().contains("disabled"));
        let state = std::fs::read_to_string(&search.state_file).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&state).unwrap()["enabled"], false);
    }

    #[test]
    fn missing_worker_files_report_a_clear_error() {
        let (_dir, search) = fixture(false);
        let err = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(search.warm())
            .unwrap_err();
        assert!(err.message().contains("missing"));
    }

    #[test]
    fn cancellation_before_start_is_honoured() {
        let (_dir, search) = fixture(true);
        let token = CancellationToken::new();
        token.cancel();
        let err = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(search.rank("coffee", &[], Some(&token)))
            .unwrap_err();
        assert!(matches!(err, EmbeddingError::Cancelled));
    }

    #[test]
    fn e5_model_metadata_is_complete() {
        let model = e5_model();
        assert_eq!(model["id"], E5_MODEL_ID);
        assert_eq!(model["support"]["status"], "experimental");
        assert_eq!(model["capabilities"]["embedding"], true);
    }
}