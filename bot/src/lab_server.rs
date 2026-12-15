//! Lab backbone HTTP route server, ported from `src/models/lab-backbone.js`.
//!
//! Binds loopback only. The voice worker decides which roles can be shared; this
//! server validates the OpenAI-compatible request and forwards it through the
//! [`LabChat`] seam.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::sync::oneshot;

#[async_trait]
pub trait LabChat: Send + Sync + 'static {
    async fn chat(&self, role: &str, body: &Value) -> Result<String, String>;
    fn available(&self) -> bool {
        true
    }
}

#[derive(Clone)]
struct ServerState {
    role: String,
    port: u16,
    backend: Arc<dyn LabChat>,
}

fn fail(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({"error": message.into()}))).into_response()
}

async fn health() -> impl IntoResponse {
    Json(json!({"status": "ok"}))
}

async fn chat(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let host = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if headers.get("origin").is_some() || host != format!("127.0.0.1:{}", state.port) {
        return fail(StatusCode::FORBIDDEN, "Forbidden.");
    }
    let Some(messages) = body.get("messages").and_then(Value::as_array) else {
        return fail(StatusCode::BAD_REQUEST, "Invalid messages.");
    };
    if messages.is_empty() || messages.len() > 128 {
        return fail(StatusCode::BAD_REQUEST, "Invalid messages.");
    }
    if !messages.iter().all(|message| {
        matches!(
            message.get("role").and_then(Value::as_str),
            Some("system" | "assistant" | "user" | "tool")
        ) && message.get("content").and_then(Value::as_str).is_some()
    }) {
        return fail(StatusCode::BAD_REQUEST, "Invalid messages.");
    }
    if !state.backend.available() {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "Shared voice worker unavailable.");
    }
    let content = match state.backend.chat(&state.role, &body).await {
        Ok(content) => content,
        Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, "Shared voice worker unavailable."),
    };
    if (state.role == "brain"
        || body.get("response_format").and_then(|format| format.get("type")).and_then(Value::as_str) == Some("json_object"))
        && serde_json::from_str::<Value>(&content).is_err()
    {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "Shared voice worker returned invalid JSON.");
    }
    Json(json!({
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": {"role": "assistant", "content": content}
        }]
    }))
    .into_response()
}

/// Build the router for tests and for [`LabRouteServer`].
pub fn router(role: &str, port: u16, backend: Arc<dyn LabChat>) -> Router {
    let state = ServerState {
        role: role.to_string(),
        port,
        backend,
    };
    Router::new()
        .route("/health", get(health))
        .route("/v1/chat/completions", post(chat))
        .layer(DefaultBodyLimit::max(262_144))
        .with_state(state)
}

pub struct LabRouteServer {
    port: u16,
    shutdown: Option<oneshot::Sender<()>>,
    handle: tokio::task::JoinHandle<()>,
}

impl LabRouteServer {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn close(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.handle).await;
    }
}

/// Bind the Lab route on loopback. `port` must match the listener's local port.
pub async fn start(role: &str, port: u16, backend: Arc<dyn LabChat>) -> std::io::Result<LabRouteServer> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let port = listener.local_addr()?.port();
    let (shutdown, stop) = oneshot::channel();
    let app = router(role, port, backend);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stop.await;
            })
            .await;
    });
    Ok(LabRouteServer {
        port,
        shutdown: Some(shutdown),
        handle,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    struct Fake {
        content: String,
        available: bool,
    }

    #[async_trait]
    impl LabChat for Fake {
        async fn chat(&self, _role: &str, _body: &Value) -> Result<String, String> {
            Ok(self.content.clone())
        }
        fn available(&self) -> bool {
            self.available
        }
    }

    async fn request(app: Router, host: &str, body: Value) -> (StatusCode, Value) {
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/chat/completions")
                    .header("host", host)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn serves_health_and_chat_on_loopback() {
        let backend = Arc::new(Fake {
            content: "{\"ok\":true}".to_string(),
            available: true,
        });
        let app = router("brain", 8082, backend);
        let health = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/health")
                    .header("host", "127.0.0.1:8082")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(health.status(), StatusCode::OK);
        let (status, body) = request(
            app,
            "127.0.0.1:8082",
            json!({"messages": [{"role": "user", "content": "hi"}], "response_format": {"type": "json_object"}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["choices"][0]["message"]["content"], "{\"ok\":true}");
    }

    #[tokio::test]
    async fn rejects_foreign_hosts_and_invalid_messages() {
        let backend = Arc::new(Fake { content: "ok".to_string(), available: true });
        let app = router("dialog", 8081, backend);
        let (status, _) = request(
            app.clone(),
            "evil.example",
            json!({"messages": [{"role": "user", "content": "hi"}]}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = request(app, "127.0.0.1:8081", json!({"messages": []})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn reports_an_unavailable_worker() {
        let backend = Arc::new(Fake { content: "ok".to_string(), available: false });
        let (status, _) = request(
            router("dialog", 8081, backend),
            "127.0.0.1:8081",
            json!({"messages": [{"role": "user", "content": "hi"}]}),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }
}