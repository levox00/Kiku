//! Kiku Lab worker bridge for the Lab HTTP route server.
//!
//! Spawns the user-installed `call.py` worker, performs the readiness request,
//! records the roles the worker reports as shared, and serializes chat requests
//! over its JSON-lines protocol.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use crate::lab::{lab_command, lab_env, LabInfo};
use crate::lab_server::LabChat;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);
const WARM_TIMEOUT: Duration = Duration::from_secs(300);

struct Worker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

pub struct LabWorker {
    info: LabInfo,
    worker: Mutex<Option<Worker>>,
    verified: Mutex<HashSet<String>>,
}

impl LabWorker {
    pub fn new(info: LabInfo) -> Self {
        Self {
            info,
            worker: Mutex::new(None),
            verified: Mutex::new(HashSet::new()),
        }
    }

    pub fn info(&self) -> &LabInfo {
        &self.info
    }

    pub async fn verified_roles(&self) -> HashSet<String> {
        self.verified.lock().await.clone()
    }

    async fn ensure_worker(&self) -> Result<(), String> {
        let mut guard = self.worker.lock().await;
        if let Some(worker) = guard.as_mut() {
            if worker.child.try_wait().ok().flatten().is_none() {
                return Ok(());
            }
            *guard = None;
        }
        let command = lab_command(&self.info);
        let mut process = tokio::process::Command::new(&command.program);
        process
            .args(&command.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        process.env_clear();
        for (key, value) in &command.env {
            process.env(key, value);
        }
        let mut child = process
            .spawn()
            .map_err(|error| format!("Could not start Kiku Lab: {error}"))?;
        let stdin = child.stdin.take().ok_or_else(|| "Kiku Lab has no stdin.".to_string())?;
        let stdout = child.stdout.take().ok_or_else(|| "Kiku Lab has no stdout.".to_string())?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(_)) = lines.next_line().await {}
            });
        }
        *guard = Some(Worker {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 0,
        });
        Ok(())
    }

    async fn send(&self, worker: &mut Worker, mut request: Value) -> Result<Value, String> {
        worker.next_id += 1;
        let id = worker.next_id;
        if let Some(object) = request.as_object_mut() {
            object.insert("id".to_string(), Value::from(id));
        }
        worker
            .stdin
            .write_all(format!("{}\n", request).as_bytes())
            .await
            .map_err(|error| format!("Kiku Lab request failed: {error}"))?;
        worker.stdin.flush().await.map_err(|error| error.to_string())?;
        loop {
            let mut line = String::new();
            let read = worker
                .stdout
                .read_line(&mut line)
                .await
                .map_err(|error| format!("Kiku Lab stopped: {error}"))?;
            if read == 0 {
                return Err("Kiku Lab stopped. Check CUDA and available memory.".to_string());
            }
            let Ok(response) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if response.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = response.get("error").and_then(Value::as_str) {
                return Err(error.to_string());
            }
            return Ok(response);
        }
    }

    /// Start the worker and ask it which roles it can serve.
    pub async fn warm(&self) -> Result<HashSet<String>, String> {
        self.ensure_worker().await?;
        let mut guard = self.worker.lock().await;
        let worker = guard.as_mut().ok_or_else(|| "Kiku Lab is not running.".to_string())?;
        let response = timeout(
            WARM_TIMEOUT,
            self.send(worker, json!({"text": "Ready."})),
        )
        .await
        .map_err(|_| "Kiku Lab startup timed out.".to_string())??;
        let shared: Vec<String> = response
            .get("sharedRoles")
            .and_then(Value::as_array)
            .map(|roles| roles.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let verified: HashSet<String> = self
            .info
            .roles
            .iter()
            .filter(|role| shared.contains(role))
            .cloned()
            .collect();
        *self.verified.lock().await = verified.clone();
        Ok(verified)
    }

    pub async fn chat(
        &self,
        role: &str,
        body: &Value,
        cancel: Option<&CancellationToken>,
    ) -> Result<String, String> {
        if !self.verified.lock().await.contains(role) {
            return Err("Shared role unavailable.".to_string());
        }
        self.ensure_worker().await?;
        let mut guard = self.worker.lock().await;
        let worker = guard.as_mut().ok_or_else(|| "Kiku Lab is not running.".to_string())?;
        let max_tokens = body
            .get("max_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(220)
            .clamp(1, 2048);
        let request = json!({
            "op": "chat",
            "role": role,
            "messages": body.get("messages").cloned().unwrap_or(Value::Array(Vec::new())),
            "temperature": body.get("temperature").cloned().unwrap_or(Value::Null),
            "max_tokens": max_tokens,
            "response_format": body.get("response_format").cloned().unwrap_or(Value::Null),
        });
        let response = if let Some(cancel) = cancel {
            tokio::select! {
                response = timeout(REQUEST_TIMEOUT, self.send(worker, request)) => response,
                _ = cancel.cancelled() => return Err("Shared request cancelled.".to_string()),
            }
        } else {
            timeout(REQUEST_TIMEOUT, self.send(worker, request)).await
        }
        .map_err(|_| "Kiku Lab request timed out.".to_string())??;
        if response.get("role").and_then(Value::as_str) != Some(role)
            || response.get("finish").and_then(Value::as_str) != Some("stop")
        {
            return Err("Invalid shared response.".to_string());
        }
        let content = response
            .get("content")
            .and_then(Value::as_str)
            .filter(|content| !content.trim().is_empty() && content.len() <= 65535)
            .ok_or_else(|| "Invalid shared response.".to_string())?;
        Ok(content.to_string())
    }

    pub async fn close(&self) {
        if let Some(mut worker) = self.worker.lock().await.take() {
            let _ = worker.child.kill().await;
        }
    }
}

/// Adapter implementing the HTTP server seam.
pub struct LabChatAdapter {
    pub worker: Arc<LabWorker>,
    pub role: String,
}

#[async_trait]
impl LabChat for LabChatAdapter {
    async fn chat(&self, role: &str, body: &Value) -> Result<String, String> {
        self.worker.chat(role, body, None).await
    }

    fn available(&self) -> bool {
        true
    }
}

/// Build the worker and adapter for one verified role.
pub async fn open(info: LabInfo, role: &str) -> Result<Arc<LabWorker>, String> {
    let worker = Arc::new(LabWorker::new(info));
    let verified = worker.warm().await?;
    if !verified.contains(role) {
        worker.close().await;
        return Err(format!("Kiku Lab did not verify the shared {role} role."));
    }
    Ok(worker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::LabInfo;
    use std::path::PathBuf;

    fn fake_info() -> LabInfo {
        LabInfo {
            name: "Kiku Lab".to_string(),
            vram_estimate_mb: Some(6656),
            revision: "test".to_string(),
            roles: vec!["dialog".to_string(), "brain".to_string()],
            python: PathBuf::from("python.exe"),
            args: vec!["missing-call.py".to_string()],
            label: "Kiku Lab".to_string(),
            selection: crate::lab::LabSelection {
                model: "qwen-0.6b".to_string(),
                voice: "default".to_string(),
                budget: "4".to_string(),
            },
            script: PathBuf::from("missing-call.py"),
        }
    }

    #[tokio::test]
    async fn unverified_roles_are_rejected_without_spawning() {
        let worker = LabWorker::new(fake_info());
        let error = worker.chat("brain", &json!({"messages": []}), None).await.unwrap_err();
        assert!(error.contains("Shared role unavailable"));
    }
}