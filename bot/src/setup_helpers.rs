//! Setup helpers ported from the JavaScript installer and bridge modules.
//!
//! Sources:
//! - setup/brain-bridge.mjs and setup/brain-service-stream.mjs: scoped brain
//!   request validation, snapshot paging, folder projection and event shaping.
//! - setup/brain-runtime.mjs: the read-only schema gate and the local service
//!   launch plan.
//! - setup/nerve-models.mjs: the pinned Nerve model list, fresh-install check,
//!   argument parsing and the disk plan.
//! - setup/migrate-brain.mjs: row mapping, schema checks, backup/verify and the
//!   repeatable import into the Brain Cascade tables.
//! - setup/drama3-storage.mjs: SSD candidate selection, cache directory
//!   validation and the 20 GiB split-read layout.
//!
//! Nothing in this module talks to a live service or downloads a file. The
//! async handlers run against brain_bridge::BrainApi; tests use fakes.

// ---------------------------------------------------------------------------
// Brain bridge (setup/brain-bridge.mjs, setup/brain-service-stream.mjs)
// ---------------------------------------------------------------------------

pub mod brain_bridge {
    use std::collections::HashMap;

    use async_trait::async_trait;
    use axum::http::Method;
    use serde_json::{json, Map, Value};
    use sha2::{Digest, Sha256};

    use crate::brain_client::{
        BrainClient, BrainError, EventsRequest, LookupRequest, RequestOptions, SearchRequest,
        SnapshotRequest,
    };
    use crate::bridge::BridgeRequest;
    use crate::store::Store;

    /// Upper bound for one audience filter.
    pub const MAX_AUDIENCE: usize = 50;
    /// Number.isSafeInteger ceiling.
    const MAX_SAFE: i64 = 9_007_199_254_740_991;

    // -- validation ---------------------------------------------------------

    /// Trim a host-side scope and require <guildId>:<userId>.
    pub fn brain_scope(value: &str) -> Result<String, String> {
        let scope = value.trim();
        let valid = match scope.split_once(':') {
            Some((guild, user)) => {
                !user.contains(':') && digit_count(guild, 1, 20) && digit_count(user, 1, 20)
            }
            None => false,
        };
        if valid {
            Ok(scope.to_string())
        } else {
            Err("Scope must look like <guildId>:<userId> (Discord snowflakes).".to_string())
        }
    }

    fn digit_count(value: &str, min: usize, max: usize) -> bool {
        (min..=max).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
    }

    fn snowflake(value: &str) -> bool {
        digit_count(value, 17, 20)
    }

    /// Normalize an audience list. Empty input falls back to the scope owner,
    /// duplicates are removed in first-seen order and every id must be a
    /// 17-20 digit Discord id.
    pub fn brain_audience(values: &[String], scope: &str) -> Result<Vec<String>, String> {
        let mut ids: Vec<String> = Vec::new();
        for value in values {
            let value = value.trim();
            if !value.is_empty() && !ids.iter().any(|id| id == value) {
                ids.push(value.to_string());
            }
        }
        if ids.is_empty() {
            if let Some((_, owner)) = scope.split_once(':') {
                if !owner.is_empty() {
                    ids.push(owner.to_string());
                }
            }
        }
        if ids.len() > MAX_AUDIENCE {
            return Err(format!(
                "At most {MAX_AUDIENCE} audience ids are allowed."
            ));
        }
        if ids.iter().any(|id| !snowflake(id)) {
            return Err("Every audience id must be a 17-20 digit Discord id.".to_string());
        }
        Ok(ids)
    }

    /// Audience from an already parsed query string. The bridge keeps only the
    /// first value per key, so users is preferred and user is the fallback.
    pub fn audience_from_query(
        query: &HashMap<String, String>,
        scope: &str,
    ) -> Result<Vec<String>, String> {
        let raw = query
            .get("user")
            .or_else(|| query.get("users"))
            .cloned()
            .unwrap_or_default();
        let values: Vec<String> = raw
            .split(',')
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect();
        brain_audience(&values, scope)
    }

    /// scopeOf: body first, then query, then the configured default.
    pub fn scope_of(
        query: &HashMap<String, String>,
        body: &Value,
        fallback: &str,
    ) -> Result<String, String> {
        let from_body = body
            .get("scope")
            .filter(|value| !value.is_null())
            .map(value_text);
        let raw = from_body
            .or_else(|| query.get("scope").map(|value| value.trim().to_string()))
            .unwrap_or_else(|| fallback.trim().to_string());
        brain_scope(&raw)
    }

    fn value_text(value: &Value) -> String {
        match value {
            Value::String(text) => text.trim().to_string(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }

    /// The desktop overview has no scope or audience parameters. Scoped
    /// requests never include the local profile roster.
    pub fn is_desktop_overview(query: &HashMap<String, String>) -> bool {
        ["scope", "users", "user"]
            .iter()
            .all(|key| !query.contains_key(*key))
    }

    /// SSE cursor: max(0, floor(Number(since ?? lastEventId ?? 0) || 0)).
    pub fn stream_cursor(since: Option<&str>, last_event_id: Option<&str>) -> i64 {
        let raw = since.or(last_event_id).unwrap_or("0");
        match raw.trim().parse::<f64>() {
            Ok(value) if value.is_finite() => value.floor().max(0.0) as i64,
            _ => 0,
        }
    }

    // -- response shaping ---------------------------------------------------

    /// {ok:true, ...result} for objects, {ok:true, data:result} otherwise.
    pub fn wrap(value: Value) -> Value {
        match value {
            Value::Object(object) => {
                let mut out = Map::new();
                out.insert("ok".to_string(), Value::Bool(true));
                for (key, value) in object {
                    out.insert(key, value);
                }
                Value::Object(out)
            }
            other => json!({"ok": true, "data": other}),
        }
    }

    /// JSON body for a failed request. Messages stay short and never contain
    /// transcript text or tokens.
    pub fn failure(message: &str) -> Value {
        json!({"ok": false, "error": truncate(message, 300)})
    }

    /// A brain event decorated for the desktop graph.
    pub fn service_event(event: Value, scope: &str) -> Value {
        let mut object = match event {
            Value::Object(object) => object,
            _ => Map::new(),
        };
        object.insert("scope".to_string(), Value::from(scope));
        object.insert("source".to_string(), Value::from("brain-service"));
        Value::Object(object)
    }

    fn truncate(value: &str, max: usize) -> String {
        value.chars().take(max).collect()
    }

    fn safe_int(value: &Value) -> Option<i64> {
        let value = value.as_i64()?;
        (value.abs() <= MAX_SAFE).then_some(value)
    }

    fn id_text(value: &Value) -> Option<String> {
        match value {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            other => Some(other.to_string()),
        }
    }

    // -- ordered node/edge maps --------------------------------------------

    /// Insertion-ordered map matching Map semantics: a later value replaces
    /// an earlier one but keeps the original position.
    struct OrderedValues {
        keys: Vec<String>,
        values: HashMap<String, Value>,
    }

    impl OrderedValues {
        fn new() -> Self {
            Self {
                keys: Vec::new(),
                values: HashMap::new(),
            }
        }

        fn insert(&mut self, key: String, value: Value) {
            if !self.values.contains_key(&key) {
                self.keys.push(key.clone());
            }
            self.values.insert(key, value);
        }

        fn get(&self, key: &str) -> Option<&Value> {
            self.values.get(key)
        }

        fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
            self.values.get_mut(key)
        }

        fn contains(&self, key: &str) -> bool {
            self.values.contains_key(key)
        }

        fn into_values(self) -> Vec<Value> {
            self.keys
                .into_iter()
                .filter_map(|key| self.values.get(&key).cloned())
                .collect()
        }
    }

    fn edge_key(edge: &Value) -> String {
        if let Some(id) = edge.get("id") {
            if !id.is_null() {
                return value_text(id);
            }
        }
        let from = edge.get("from").map(value_text).unwrap_or_default();
        let to = edge.get("to").map(value_text).unwrap_or_default();
        let kind = edge.get("kind").map(value_text).unwrap_or_default();
        format!("{from}:{to}:{kind}")
    }

    // -- folder projection --------------------------------------------------

    /// Turn up to two authorized folder segments of a person's memory into
    /// navigation nodes. A folder is never a fact and never retrievable.
    pub fn project_brain_folders(
        scope: &str,
        revision: i64,
        nodes: Vec<Value>,
        edges: Vec<Value>,
    ) -> Value {
        let mut graph_nodes = OrderedValues::new();
        for node in nodes {
            if let Some(id) = node.get("id").and_then(id_text) {
                graph_nodes.insert(id, node);
            }
        }
        let mut graph_edges: Vec<Value> = Vec::new();
        for edge in edges {
            let Some(to) = edge.get("to").and_then(id_text) else {
                graph_edges.push(edge);
                continue;
            };
            let memory = graph_nodes.get(&to).cloned();
            let from = edge.get("from").map(value_text).unwrap_or_default();
            let usable = edge.get("kind").and_then(Value::as_str) == Some("has_memory")
                && memory
                    .as_ref()
                    .and_then(|memory| memory.get("kind"))
                    .and_then(Value::as_str)
                    == Some("memory")
                && memory
                    .as_ref()
                    .and_then(|memory| memory.get("folder_path"))
                    .is_some_and(Value::is_array)
                && graph_nodes
                    .get(&from)
                    .and_then(|node| node.get("kind"))
                    .and_then(Value::as_str)
                    == Some("person")
                && memory
                    .as_ref()
                    .and_then(|memory| memory.get("subject"))
                    .map(value_text)
                    == Some(from.strip_prefix("person:").unwrap_or("").to_string());
            if !usable {
                graph_edges.push(edge);
                continue;
            }
            let memory = memory.expect("checked");
            let mut parent = from.clone();
            let parts: Vec<Value> = memory
                .get("folder_path")
                .and_then(Value::as_array)
                .map(|parts| parts.iter().take(2).cloned().collect())
                .unwrap_or_default();
            for part in parts {
                let Some(part) = part.as_str() else {
                    break;
                };
                let label = folder_label(part);
                if label.is_empty() {
                    break;
                }
                let key = serde_json::to_string(&json!([
                    scope,
                    parent.clone(),
                    label.to_lowercase()
                ]))
                .unwrap_or_default();
                let digest = Sha256::digest(key.as_bytes());
                let hex = digest
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                let id = format!("folder:{}", &hex[..32]);
                if !graph_nodes.contains(&id) {
                    graph_nodes.insert(
                        id.clone(),
                        json!({
                            "id": id,
                            "kind": "topic",
                            "label": label,
                            "subtype": if parent == from { "folder" } else { "subfolder" },
                            "weight": 0
                        }),
                    );
                    graph_edges.push(json!({
                        "id": format!("branch:{id}"),
                        "from": parent,
                        "to": id,
                        "kind": "has_folder"
                    }));
                }
                if let Some(node) = graph_nodes.get_mut(&id) {
                    let weight = node.get("weight").and_then(Value::as_i64).unwrap_or(0) + 1;
                    if let Some(object) = node.as_object_mut() {
                        object.insert("weight".to_string(), Value::from(weight));
                    }
                }
                parent = id;
            }
            if parent == from {
                graph_edges.push(edge);
            } else {
                let mut moved = edge;
                if let Some(object) = moved.as_object_mut() {
                    object.insert("from".to_string(), Value::from(parent));
                    object.insert("kind".to_string(), Value::from("folder_memory"));
                }
                graph_edges.push(moved);
            }
        }
        json!({
            "revision": revision,
            "nodes": graph_nodes.into_values(),
            "edges": graph_edges
        })
    }

    fn folder_label(raw: &str) -> String {
        use unicode_normalization::UnicodeNormalization;
        let normalized: String = raw.nfkc().collect();
        let label = normalized
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if label.is_empty()
            || label.encode_utf16().count() > 64
            || label.chars().any(forbidden_folder_char)
        {
            return String::new();
        }
        label
    }

    fn forbidden_folder_char(ch: char) -> bool {
        matches!(ch as u32, 0x00..=0x1f | 0x7f | 0x202a..=0x202e | 0x2066..=0x2069)
    }

    // -- local profile roster ----------------------------------------------

    /// Person rows from the shared store, filtered like profilesFor.
    fn local_profiles(store: &Store, scope: &str) -> Vec<(String, String)> {
        store
            .list(scope, "person", 0, 1000, "", "")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|row| {
                let user_id = row.get("userId").and_then(Value::as_str)?.trim();
                if !snowflake(user_id) {
                    return None;
                }
                let name = row.get("name").and_then(Value::as_str).unwrap_or("");
                Some((user_id.to_string(), name.to_string()))
            })
            .collect()
    }

    fn inject_profiles(
        store: &Store,
        scope: &str,
        authorized: bool,
        overview: bool,
        nodes: &mut OrderedValues,
    ) {
        if !authorized || !overview {
            return;
        }
        for (user_id, name) in local_profiles(store, scope) {
            let person_id = format!("person:{user_id}");
            if nodes.contains(&person_id) {
                continue;
            }
            nodes.insert(
                format!("profile:{user_id}"),
                json!({
                    "id": format!("profile:{user_id}"),
                    "kind": "person",
                    "label": name,
                    "subtype": "profile"
                }),
            );
        }
    }

    // -- client seam --------------------------------------------------------

    /// The subset of brain-client.js the bridge uses. Implemented for
    /// crate::brain_client::BrainClient and by test fakes.
    #[async_trait]
    pub trait BrainApi: Send + Sync {
        async fn health(&self) -> Result<Value, BrainError>;
        async fn status(&self) -> Result<Value, BrainError>;
        async fn scopes(&self) -> Result<Value, BrainError>;
        async fn pending(&self, scope: Option<&str>) -> Result<Value, BrainError>;
        async fn snapshot(
            &self,
            scope: &str,
            users: &[String],
            limit: usize,
            cursor: Option<i64>,
        ) -> Result<Value, BrainError>;
        async fn events(
            &self,
            scope: &str,
            users: &[String],
            after: i64,
            limit: usize,
        ) -> Result<Value, BrainError>;
        async fn person(
            &self,
            id: &str,
            scope: &str,
            users: &[String],
        ) -> Result<Value, BrainError>;
        async fn memory(
            &self,
            id: &str,
            scope: &str,
            users: &[String],
        ) -> Result<Value, BrainError>;
        async fn search(
            &self,
            scope: &str,
            users: &[String],
            query: &str,
            limit: usize,
        ) -> Result<Value, BrainError>;
        async fn process(&self, scope: &str, session: &str) -> Result<Value, BrainError>;
        async fn approve(&self, scope: &str, id: i64) -> Result<Value, BrainError>;
        async fn revoke(&self, scope: &str, user_id: &str) -> Result<Value, BrainError>;
        async fn grant(
            &self,
            scope: &str,
            user_id: &str,
            name: &str,
        ) -> Result<Value, BrainError>;
    }

    #[async_trait]
    impl BrainApi for BrainClient {
        async fn health(&self) -> Result<Value, BrainError> {
            BrainClient::health(self, RequestOptions::default()).await
        }

        async fn status(&self) -> Result<Value, BrainError> {
            BrainClient::status(self, RequestOptions::default()).await
        }

        async fn scopes(&self) -> Result<Value, BrainError> {
            BrainClient::scopes(self, RequestOptions::default()).await
        }

        async fn pending(&self, scope: Option<&str>) -> Result<Value, BrainError> {
            BrainClient::pending(self, scope, RequestOptions::default()).await
        }

        async fn snapshot(
            &self,
            scope: &str,
            users: &[String],
            limit: usize,
            cursor: Option<i64>,
        ) -> Result<Value, BrainError> {
            let cursor_text = cursor.map(|cursor| cursor.to_string());
            BrainClient::snapshot(
                self,
                SnapshotRequest {
                    scope: Some(scope),
                    users,
                    limit,
                    cursor: cursor_text.as_deref(),
                    options: RequestOptions::default(),
                },
            )
            .await
        }

        async fn events(
            &self,
            scope: &str,
            users: &[String],
            after: i64,
            limit: usize,
        ) -> Result<Value, BrainError> {
            BrainClient::events(
                self,
                EventsRequest {
                    after,
                    scope: Some(scope),
                    users,
                    limit,
                    options: RequestOptions::default(),
                },
            )
            .await
        }

        async fn person(
            &self,
            id: &str,
            scope: &str,
            users: &[String],
        ) -> Result<Value, BrainError> {
            BrainClient::person(
                self,
                id,
                LookupRequest {
                    scope: Some(scope),
                    users,
                    options: RequestOptions::default(),
                },
            )
            .await
        }

        async fn memory(
            &self,
            id: &str,
            scope: &str,
            users: &[String],
        ) -> Result<Value, BrainError> {
            BrainClient::memory(
                self,
                id,
                LookupRequest {
                    scope: Some(scope),
                    users,
                    options: RequestOptions::default(),
                },
            )
            .await
        }

        async fn search(
            &self,
            scope: &str,
            users: &[String],
            query: &str,
            limit: usize,
        ) -> Result<Value, BrainError> {
            BrainClient::search(
                self,
                SearchRequest {
                    scope: Some(scope),
                    users,
                    query,
                    limit,
                    options: RequestOptions::default(),
                },
            )
            .await
        }

        async fn process(&self, scope: &str, session: &str) -> Result<Value, BrainError> {
            BrainClient::process(self, scope, session, RequestOptions::default()).await
        }

        async fn approve(&self, scope: &str, id: i64) -> Result<Value, BrainError> {
            BrainClient::approve(self, scope, id, RequestOptions::default()).await
        }

        async fn revoke(&self, scope: &str, user_id: &str) -> Result<Value, BrainError> {
            BrainClient::revoke(self, scope, user_id, RequestOptions::default()).await
        }

        async fn grant(
            &self,
            scope: &str,
            user_id: &str,
            name: &str,
        ) -> Result<Value, BrainError> {
            BrainClient::grant(self, scope, user_id, name, RequestOptions::default()).await
        }
    }

    // -- graph paging -------------------------------------------------------

    fn snapshot_page_error() -> String {
        "Brain returned an invalid snapshot.".to_string()
    }

    /// Merge up to ten service pages and project authorized folders. A commit
    /// between pages changes the revision; the whole read is retried (max 3).
    pub async fn snapshot(
        api: &dyn BrainApi,
        store: &Store,
        scope: &str,
        users: &[String],
        authorized: bool,
        overview: bool,
    ) -> Value {
        match graph_snapshot(api, store, scope, users, authorized, overview).await {
            Ok(value) => wrap(value),
            Err(message) => failure(&message),
        }
    }

    async fn graph_snapshot(
        api: &dyn BrainApi,
        store: &Store,
        scope: &str,
        users: &[String],
        authorized: bool,
        overview: bool,
    ) -> Result<Value, String> {
        for _attempt in 0..3 {
            let mut nodes = OrderedValues::new();
            let mut edges = OrderedValues::new();
            let mut cursor: Option<i64> = None;
            let mut revision: Option<i64> = None;
            let mut changed = false;
            for _page in 0..10 {
                let result = api
                    .snapshot(scope, users, 2000, cursor)
                    .await
                    .map_err(|error| error.message().to_string())?;
                let current = result
                    .get("revision")
                    .and_then(safe_int)
                    .ok_or_else(snapshot_page_error)?;
                let page_nodes = result
                    .get("nodes")
                    .and_then(Value::as_array)
                    .ok_or_else(snapshot_page_error)?;
                let page_edges = result
                    .get("edges")
                    .and_then(Value::as_array)
                    .ok_or_else(snapshot_page_error)?;
                if let Some(previous) = revision {
                    if previous != current {
                        changed = true;
                        break;
                    }
                }
                revision = Some(current);
                for node in page_nodes {
                    if let Some(id) = node.get("id").and_then(id_text) {
                        nodes.insert(id, node.clone());
                    }
                }
                for edge in page_edges {
                    edges.insert(edge_key(edge), edge.clone());
                }
                if !result
                    .get("has_more")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    inject_profiles(store, scope, authorized, overview, &mut nodes);
                    return Ok(project_brain_folders(
                        scope,
                        current,
                        nodes.into_values(),
                        edges.into_values(),
                    ));
                }
                let next = result
                    .get("next_cursor")
                    .and_then(safe_int)
                    .ok_or_else(snapshot_page_error)?;
                if next <= cursor.unwrap_or(0) {
                    return Err("Brain snapshot cursor did not advance.".to_string());
                }
                cursor = Some(next);
            }
            if !changed {
                return Err("Brain graph exceeds the supported snapshot size.".to_string());
            }
        }
        Err("Brain changed while loading its graph. Try again.".to_string())
    }

    /// GET /api/brain/events
    pub async fn events(
        api: &dyn BrainApi,
        scope: &str,
        users: &[String],
        after: i64,
        limit: usize,
    ) -> Value {
        match api.events(scope, users, after.max(0), limit.max(1)).await {
            Ok(result) => {
                let Some(rows) = result.get("events").and_then(Value::as_array) else {
                    return failure("Brain returned invalid events.");
                };
                let events: Vec<Value> = rows
                    .iter()
                    .cloned()
                    .map(|event| service_event(event, scope))
                    .collect();
                let mut object = match result {
                    Value::Object(object) => object,
                    _ => Map::new(),
                };
                object.insert("events".to_string(), Value::Array(events));
                wrap(Value::Object(object))
            }
            Err(error) => failure(error.message()),
        }
    }

    // -- node lookups -------------------------------------------------------

    /// GET /api/brain/node/*
    pub async fn node(
        api: &dyn BrainApi,
        store: &Store,
        scope: &str,
        users: &[String],
        authorized: bool,
        overview: bool,
        id: &str,
    ) -> Value {
        if let Some(user_id) = id.strip_prefix("profile:") {
            let snapshot = match api.snapshot(scope, users, 1, None).await {
                Ok(value) => value,
                Err(error) => return failure(error.message()),
            };
            let rows = snapshot
                .get("nodes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let present = rows.iter().any(|node| {
                node.get("id").and_then(Value::as_str) == Some(&format!("person:{user_id}"))
            });
            let profile = if authorized && overview {
                local_profiles(store, scope)
                    .into_iter()
                    .find(|(candidate, _)| candidate == user_id)
            } else {
                None
            };
            return match profile {
                Some((_, name)) if !present => wrap(json!({
                    "person": {"display_name": name},
                    "memories": []
                })),
                _ => failure("Profile unavailable."),
            };
        }
        if let Some(person_id) = id.strip_prefix("person:") {
            return result_value(api.person(person_id, scope, users).await);
        }
        if let Some(memory_id) = id.strip_prefix("memory:") {
            return result_value(api.memory(memory_id, scope, users).await);
        }
        failure("Unsupported brain node.")
    }

    fn result_value(result: Result<Value, BrainError>) -> Value {
        match result {
            Ok(value) => wrap(value),
            Err(error) => failure(error.message()),
        }
    }

    // -- individual service calls ------------------------------------------

    pub async fn health(api: &dyn BrainApi) -> Value {
        result_value(api.health().await)
    }

    pub async fn status(api: &dyn BrainApi) -> Value {
        result_value(api.status().await)
    }

    pub async fn scopes(api: &dyn BrainApi) -> Value {
        result_value(api.scopes().await)
    }

    pub async fn pending(api: &dyn BrainApi, scope: Option<&str>) -> Value {
        result_value(api.pending(scope).await)
    }

    pub async fn person(
        api: &dyn BrainApi,
        scope: &str,
        users: &[String],
        id: &str,
    ) -> Value {
        result_value(api.person(id, scope, users).await)
    }

    /// Alias used by the request table (/api/brain/service/person/*).
    pub use person as people;

    pub async fn memory(
        api: &dyn BrainApi,
        scope: &str,
        users: &[String],
        id: &str,
    ) -> Value {
        result_value(api.memory(id, scope, users).await)
    }

    pub async fn search(
        api: &dyn BrainApi,
        scope: &str,
        users: &[String],
        query: &str,
        limit: usize,
    ) -> Value {
        result_value(api.search(scope, users, query, limit).await)
    }

    pub async fn process(api: &dyn BrainApi, scope: &str, session: &str) -> Value {
        if !valid_session(session) {
            return failure("A valid session id is required.");
        }
        result_value(api.process(scope, session).await)
    }

    fn valid_session(value: &str) -> bool {
        let value = value.trim();
        (1..=180).contains(&value.chars().count())
            && value
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | ':' | '.' | '-'))
    }

    pub async fn approve(api: &dyn BrainApi, scope: &str, id: i64) -> Value {
        if id <= 0 {
            return failure("A positive memory id is required.");
        }
        result_value(api.approve(scope, id).await)
    }

    pub async fn revoke(api: &dyn BrainApi, scope: &str, user_id: &str) -> Value {
        let user_id = user_id.trim();
        if !snowflake(user_id) {
            return failure("A 17-20 digit Discord user id is required.");
        }
        result_value(api.revoke(scope, user_id).await)
    }

    pub async fn grant(
        api: &dyn BrainApi,
        scope: &str,
        user_id: &str,
        name: &str,
    ) -> Value {
        let user_id = user_id.trim();
        if !snowflake(user_id) {
            return failure("A 17-20 digit Discord user id is required.");
        }
        let name = name.trim();
        if name.is_empty() {
            return failure("A display name is required.");
        }
        result_value(api.grant(scope, user_id, &truncate(name, 100)).await)
    }

    /// waiting queue rows and the quarantined-session flag for one scope.
    pub async fn queue(api: &dyn BrainApi, scope: &str) -> Value {
        let pending = match api.pending(Some(scope)).await {
            Ok(value) => value,
            Err(error) => return failure(error.message()),
        };
        let status = match api.status().await {
            Ok(value) => value,
            Err(error) => return failure(error.message()),
        };
        let rows: Vec<&Value> = pending
            .get("pending")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter(|row| row.get("scope").and_then(Value::as_str) == Some(scope))
                    .filter(|row| {
                        row.get("rows")
                            .and_then(safe_int)
                            .is_some_and(|rows| rows > 0)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let waiting: i64 = rows
            .iter()
            .filter_map(|row| row.get("rows").and_then(safe_int))
            .sum();
        let blocked = status
            .get("sessions")
            .and_then(Value::as_array)
            .is_some_and(|sessions| {
                sessions.iter().any(|session| {
                    session.get("scope").and_then(Value::as_str) == Some(scope)
                        && session
                            .get("quarantined")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                        && rows.iter().any(|row| {
                            row.get("session").and_then(Value::as_str)
                                == session.get("session").and_then(Value::as_str)
                        })
                })
            });
        wrap(json!({"waiting": waiting, "blocked": blocked}))
    }

    // -- request dispatcher -------------------------------------------------

    /// Serve one bridge request. None means the path is not a brain route.
    /// The caller keeps the bearer-token check; mutations also require POST.
    pub async fn handle(
        api: &dyn BrainApi,
        store: &Store,
        default_scope: &str,
        request: &BridgeRequest,
    ) -> Option<Value> {
        if !is_brain_path(&request.path) {
            return None;
        }
        Some(match dispatch(api, store, default_scope, request).await {
            Ok(value) => value,
            Err(message) => failure(&message),
        })
    }

    /// Whether this module serves the path.
    pub fn is_brain_path(path: &str) -> bool {
        path == "/api/brain/queue"
            || path == "/api/brain/snapshot"
            || path == "/api/brain/events"
            || path.starts_with("/api/brain/node/")
            || path == "/api/brain/service/health"
            || path == "/api/brain/service/status"
            || path == "/api/brain/service/scopes"
            || path == "/api/brain/service/snapshot"
            || path == "/api/brain/service/events"
            || path == "/api/brain/service/pending"
            || path.starts_with("/api/brain/service/person/")
            || path.starts_with("/api/brain/service/memory/")
            || path == "/api/brain/service/search"
            || path == "/api/brain/service/process"
            || path == "/api/brain/service/approve"
            || path == "/api/brain/service/revoke"
            || path == "/api/brain/service/grant"
    }

    async fn dispatch(
        api: &dyn BrainApi,
        store: &Store,
        default_scope: &str,
        request: &BridgeRequest,
    ) -> Result<Value, String> {
        let path = request.path.as_str();
        if path == "/api/brain/queue" {
            if !request.authorized || !is_desktop_overview(&request.query) {
                Err("Desktop overview required.".to_string())
            } else {
                let scope = brain_scope(default_scope)?;
                unwrap_raw(queue(api, &scope).await)
            }
        } else if path == "/api/brain/snapshot" {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let users = audience_from_query(&request.query, &scope)?;
            let value = snapshot(
                api,
                store,
                &scope,
                &users,
                request.authorized,
                is_desktop_overview(&request.query),
            )
            .await;
            unwrap_raw(value)
        } else if path == "/api/brain/events" {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let users = audience_from_query(&request.query, &scope)?;
            let after = js_number(request.query.get("since")).unwrap_or(0.0);
            let limit = js_number(request.query.get("limit")).unwrap_or(200.0);
            unwrap_raw(events(api, &scope, &users, after as i64, limit as usize).await)
        } else if let Some(tail) = path.strip_prefix("/api/brain/node/") {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let users = audience_from_query(&request.query, &scope)?;
            let id = percent_decode(tail);
            unwrap_raw(
                node(
                    api,
                    store,
                    &scope,
                    &users,
                    request.authorized,
                    is_desktop_overview(&request.query),
                    &id,
                )
                .await,
            )
        } else if path == "/api/brain/service/health" {
            unwrap_raw(health(api).await)
        } else if path == "/api/brain/service/status" {
            unwrap_raw(status(api).await)
        } else if path == "/api/brain/service/scopes" {
            unwrap_raw(scopes(api).await)
        } else if path == "/api/brain/service/snapshot" {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let users = audience_from_query(&request.query, &scope)?;
            unwrap_raw(result_value(api.snapshot(&scope, &users, 0, None).await))
        } else if path == "/api/brain/service/events" {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let users = audience_from_query(&request.query, &scope)?;
            let after = js_number(request.query.get("after")).unwrap_or(0.0);
            let limit = js_number(request.query.get("limit")).unwrap_or(200.0);
            unwrap_raw(events(api, &scope, &users, after as i64, limit as usize).await)
        } else if path == "/api/brain/service/pending" {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            unwrap_raw(pending(api, Some(&scope)).await)
        } else if let Some(tail) = path.strip_prefix("/api/brain/service/person/") {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let users = audience_from_query(&request.query, &scope)?;
            let id = percent_decode(tail);
            if id.is_empty() {
                Err("Person id required.".to_string())
            } else {
                unwrap_raw(person(api, &scope, &users, &id).await)
            }
        } else if let Some(tail) = path.strip_prefix("/api/brain/service/memory/") {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let users = audience_from_query(&request.query, &scope)?;
            let id = percent_decode(tail);
            if id.is_empty() {
                Err("Memory id required.".to_string())
            } else {
                unwrap_raw(memory(api, &scope, &users, &id).await)
            }
        } else if path == "/api/brain/service/search" {
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let users = audience_from_query(&request.query, &scope)?;
            let query = truncate(
                request.query.get("q").map(String::as_str).unwrap_or(""),
                200,
            );
            let limit = js_number(request.query.get("limit"))
                .unwrap_or(10.0)
                .max(1.0) as usize;
            unwrap_raw(search(api, &scope, &users, &query, limit).await)
        } else if path == "/api/brain/service/process" {
            require_post(request)?;
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let session = value_text(request.body.get("session").unwrap_or(&Value::Null));
            unwrap_raw(process(api, &scope, &session).await)
        } else if path == "/api/brain/service/approve" {
            require_post(request)?;
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let id = request
                .body
                .get("id")
                .and_then(positive_integer)
                .ok_or_else(|| "A positive memory id is required.".to_string())?;
            unwrap_raw(approve(api, &scope, id).await)
        } else if path == "/api/brain/service/revoke" {
            require_post(request)?;
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let user_id = request
                .body
                .get("userId")
                .or_else(|| request.body.get("user_id"))
                .map(value_text)
                .unwrap_or_default();
            unwrap_raw(revoke(api, &scope, &user_id).await)
        } else if path == "/api/brain/service/grant" {
            require_post(request)?;
            let scope = scope_of(&request.query, &request.body, default_scope)?;
            let user_id = request
                .body
                .get("userId")
                .or_else(|| request.body.get("user_id"))
                .or_else(|| request.body.get("user"))
                .map(value_text)
                .unwrap_or_default();
            let name = request
                .body
                .get("name")
                .map(value_text)
                .unwrap_or_default();
            unwrap_raw(grant(api, &scope, &user_id, &name).await)
        } else {
            Err("Not found.".to_string())
        }
    }

    fn require_post(request: &BridgeRequest) -> Result<(), String> {
        if request.method == Method::POST {
            Ok(())
        } else {
            Err("Use POST.".to_string())
        }
    }

    fn unwrap_raw(value: Value) -> Result<Value, String> {
        if value.get("ok").and_then(Value::as_bool) == Some(false) {
            Err(value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Brain request failed.")
                .to_string())
        } else {
            Ok(value)
        }
    }

    fn positive_integer(value: &Value) -> Option<i64> {
        let number = value.as_f64()?;
        if number.is_finite()
            && number.fract() == 0.0
            && number > 0.0
            && number <= MAX_SAFE as f64
        {
            Some(number as i64)
        } else {
            None
        }
    }

    fn js_number(value: Option<&String>) -> Option<f64> {
        let raw = value?.trim();
        if raw.is_empty() {
            return None;
        }
        raw.parse::<f64>().ok().filter(|value| value.is_finite())
    }

    fn percent_decode(raw: &str) -> String {
        let bytes = raw.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' && index + 2 < bytes.len() {
                if let (Some(high), Some(low)) =
                    (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
                {
                    out.push(high * 16 + low);
                    index += 3;
                    continue;
                }
            }
            out.push(bytes[index]);
            index += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn hex_digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
}
// ---------------------------------------------------------------------------
// Brain runtime (setup/brain-runtime.mjs)
// ---------------------------------------------------------------------------

pub mod brain_runtime {
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use rusqlite::{Connection, OpenFlags};

    /// Tables brainSchemaReady requires before the bundled service may start.
    pub const REQUIRED_TABLES: [&str; 7] = [
        "brain_import",
        "scopes",
        "people",
        "transcripts",
        "checkpoints",
        "memories",
        "events",
    ];

    /// Read-only schema gate. It never creates, migrates or writes the file.
    pub fn brain_schema_ready(database: &Path) -> bool {
        let Ok(connection) = Connection::open_with_flags(
            database,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        ) else {
            return false;
        };
        let Ok(mut statement) =
            connection.prepare("SELECT name FROM sqlite_master WHERE type='table'")
        else {
            return false;
        };
        let Ok(rows) = statement.query_map([], |row| row.get::<_, String>(0)) else {
            return false;
        };
        let found: Vec<String> = rows.filter_map(Result::ok).collect();
        REQUIRED_TABLES
            .iter()
            .all(|table| found.iter().any(|name| name == table))
    }

    /// How the launcher should start the bundled service.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct BrainServiceLaunch {
        pub exe: PathBuf,
        pub database: PathBuf,
        pub port: u16,
    }

    impl BrainServiceLaunch {
        /// <database> serve --port <port>, exactly like the launcher.
        pub fn args(&self) -> Vec<String> {
            vec![
                self.database.to_string_lossy().into_owned(),
                "serve".to_string(),
                "--port".to_string(),
                self.port.to_string(),
            ]
        }

        /// Command with a cleared environment and only the safe system
        /// allowlist, mirroring crate::launcher's brain command.
        pub fn command(&self, root: &Path, env: &HashMap<String, String>) -> Command {
            let safe: BTreeMap<String, String> =
                crate::env::safe_env_from(env.iter()).into_iter().collect();
            let mut command = Command::new(&self.exe);
            command.current_dir(root).env_clear();
            for (key, value) in safe {
                command.env(key, value);
            }
            command
                .arg(&self.database)
                .arg("serve")
                .arg("--port")
                .arg(self.port.to_string())
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            command
        }
    }

    /// Start decision for the local brain service.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum BrainLaunchPlan {
        Disabled(String),
        Start(BrainServiceLaunch),
    }

    /// Resolved endpoint and start decision.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct BrainServicePlan {
        pub url: String,
        pub launch: BrainLaunchPlan,
    }

    impl BrainServicePlan {
        /// The same decision in the launcher's own types, so the two plans
        /// cannot disagree about paths or the port.
        pub fn as_launcher_plan(&self) -> crate::launcher::BrainPlan {
            crate::launcher::BrainPlan {
                url: self.url.clone(),
                launch: match &self.launch {
                    BrainLaunchPlan::Disabled(reason) => {
                        crate::launcher::BrainLaunch::Disabled(reason.clone())
                    }
                    BrainLaunchPlan::Start(launch) => crate::launcher::BrainLaunch::Start {
                        exe: launch.exe.clone(),
                        database: launch.database.clone(),
                        port: launch.port,
                    },
                },
            }
        }

        pub fn command(
            &self,
            root: &Path,
            env: &HashMap<String, String>,
        ) -> Option<Command> {
            match &self.launch {
                BrainLaunchPlan::Start(launch) => Some(launch.command(root, env)),
                BrainLaunchPlan::Disabled(_) => None,
            }
        }
    }

    /// Decide whether the bundled service may start.
    ///
    /// A configured non-default endpoint and a token-protected service are
    /// never started locally. The schema probe is read-only.
    pub fn brain_launch_plan(
        root: &Path,
        data_dir: &Path,
        host: &HashMap<String, String>,
    ) -> BrainServicePlan {
        let configured = host
            .get("HARU_BRAIN_URL")
            .map(|value| value.trim().trim_end_matches('/'))
            .filter(|value| !value.is_empty());
        let url = configured
            .unwrap_or(crate::launcher::BRAIN_URL)
            .to_string();
        if url != crate::launcher::BRAIN_URL {
            return BrainServicePlan {
                url,
                launch: BrainLaunchPlan::Disabled(
                    "The configured service is external.".to_string(),
                ),
            };
        }
        let exe = root.join(crate::launcher::BRAIN_EXE);
        let database = data_dir.join("studio.sqlite");
        if !exe.is_file() || !database.is_file() {
            return BrainServicePlan {
                url,
                launch: BrainLaunchPlan::Disabled(
                    "Service or migrated database missing; start the Brain service after setup."
                        .to_string(),
                ),
            };
        }
        if host
            .get("HARU_BRAIN_TOKEN")
            .is_some_and(|value| !value.trim().is_empty())
        {
            return BrainServicePlan {
                url,
                launch: BrainLaunchPlan::Disabled(
                    "Token-protected service must already be running.".to_string(),
                ),
            };
        }
        if !brain_schema_ready(&database) {
            return BrainServicePlan {
                url,
                launch: BrainLaunchPlan::Disabled(
                    "Database migration is incomplete or unreadable; the service was not started."
                        .to_string(),
                ),
            };
        }
        BrainServicePlan {
            url,
            launch: BrainLaunchPlan::Start(BrainServiceLaunch {
                exe,
                database,
                port: crate::launcher::BRAIN_PORT,
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// Nerve models (setup/nerve-models.mjs)
// ---------------------------------------------------------------------------

pub mod nerve {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    use serde_json::Value;

    use crate::model_catalog::{ASR_MODELS, ModelEntry, TEXT_MODELS};

    /// Extra free space the installer keeps after the model files.
    pub const DISK_HEADROOM: u64 = 512 * 1024 * 1024;
    /// Environment keys that mean an external provider owns the cascade.
    pub const EXTERNAL_KEYS: [&str; 3] =
        ["HARU_DIALOG_URL", "HARU_ASR_MODEL", "KIKU_SOV_OMNI_URL"];

    /// One pinned file of a Nerve model.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct NerveFile {
        pub name: String,
        pub size: u64,
        pub sha256: String,
    }

    /// The descriptor the installer validates and logs.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct NerveModel {
        pub id: String,
        pub label: String,
        pub role: String,
        pub repo: String,
        pub revision: String,
        pub license: String,
        pub dir: String,
        pub files: Vec<NerveFile>,
    }

    impl NerveModel {
        fn from_entry(entry: &ModelEntry) -> Self {
            Self {
                id: entry.id.clone(),
                label: entry.label.clone(),
                role: entry.role.clone().unwrap_or_default(),
                repo: entry.repo.clone().unwrap_or_default(),
                revision: entry.revision.clone().unwrap_or_default(),
                license: entry.license.clone().unwrap_or_default(),
                dir: entry.dir.clone().unwrap_or_default(),
                files: entry
                    .files
                    .iter()
                    .map(|file| NerveFile {
                        name: file.name.clone(),
                        size: file.size,
                        sha256: file.sha256.clone(),
                    })
                    .collect(),
            }
        }
    }

    /// Pinned VoxCPM2 checkpoint, identical to src/models/voxcpm2-tts.js.
    fn voxcpm2() -> NerveModel {
        NerveModel {
            id: "tts-voxcpm2".to_string(),
            label: "VoxCPM2".to_string(),
            role: "tts".to_string(),
            repo: "openbmb/VoxCPM2".to_string(),
            revision: "7936080b41163874f38610f46f438e2c0757f9fd".to_string(),
            license: "Apache-2.0".to_string(),
            dir: "tts/VoxCPM2".to_string(),
            files: vec![
                nerve_file(
                    "config.json",
                    4336,
                    "405f0dcd92f7feba6011ed4eac5c8d4f74cba9712f07fd5cfa3063bbdd95402c",
                ),
                nerve_file(
                    "special_tokens_map.json",
                    1632,
                    "068594063e37662c02b21acf42ebb334ef6a74fb810e68a2368f88f08351de76",
                ),
                nerve_file(
                    "tokenizer.json",
                    3676772,
                    "f8984687e4a92a3503d521396d454b7d68e9fdaab2a0288eb3536c7c1aa4bc20",
                ),
                nerve_file(
                    "tokenizer_config.json",
                    5059,
                    "e78a3ebb48a0b9437efd1823b6b726c823da89e49dd8bcc90c02419d9baa772b",
                ),
                nerve_file(
                    "audiovae.pth",
                    376951122,
                    "94b5d51e107e0507d4acc976cfdadb64edd6fd06d1f751dadbf2fd1594274bf1",
                ),
                nerve_file(
                    "model.safetensors",
                    4580080592,
                    "f7f964cfa9da23653baec6e6f7750719977ad944ed9f95fe52fe3a620506891d",
                ),
            ],
        }
    }

    fn nerve_file(name: &str, size: u64, sha256: &str) -> NerveFile {
        NerveFile {
            name: name.to_string(),
            size,
            sha256: sha256.to_string(),
        }
    }

    fn missing_model(id: &str) -> NerveModel {
        NerveModel {
            id: id.to_string(),
            label: id.to_string(),
            role: String::new(),
            repo: String::new(),
            revision: String::new(),
            license: String::new(),
            dir: String::new(),
            files: Vec::new(),
        }
    }

    /// ASR, default dialogue and VoxCPM2 in install order. A catalog entry
    /// that disappeared becomes an invalid placeholder so validate_models
    /// refuses the install instead of silently skipping a layer.
    pub fn nerve_models() -> Vec<NerveModel> {
        let asr = ASR_MODELS
            .iter()
            .find(|model| model.id == crate::asr::NEMOTRON_ID)
            .map(NerveModel::from_entry)
            .unwrap_or_else(|| missing_model(crate::asr::NEMOTRON_ID));
        let dialog = TEXT_MODELS
            .iter()
            .find(|model| model.id == crate::model_catalog::DEFAULT_DIALOG_ID)
            .map(NerveModel::from_entry)
            .unwrap_or_else(|| missing_model(crate::model_catalog::DEFAULT_DIALOG_ID));
        vec![asr, dialog, voxcpm2()]
    }

    fn hex40(value: &str) -> bool {
        value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    fn hex64(value: &str) -> bool {
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    /// Every model needs a 40-hex revision and positive, digested files.
    pub fn validate_models(models: &[NerveModel]) -> Result<(), String> {
        for model in models {
            if !hex40(&model.revision) || model.files.is_empty() {
                return Err("Missing pinned Nerve model manifest.".to_string());
            }
            for file in &model.files {
                if file.size == 0 || !hex64(&file.sha256) {
                    return Err(
                        "Missing Nerve model file size or SHA-256 digest.".to_string()
                    );
                }
            }
        }
        Ok(())
    }

    /// freshCascade: no external endpoint, no earlier install and no
    /// setup/tools.json. Selection files are only read, never written.
    pub fn fresh_cascade(root: &Path, env: &HashMap<String, String>) -> bool {
        let path = root.join(".env");
        let config = std::fs::read_to_string(path)
            .map(|raw| crate::env::parse_env(&raw))
            .unwrap_or_default();
        let external = EXTERNAL_KEYS.iter().any(|key| {
            env.get(*key)
                .is_some_and(|value| !value.trim().is_empty())
                || config
                    .get(*key)
                    .is_some_and(|value| !value.trim().is_empty())
        });
        if external {
            return false;
        }
        let dir = root.join("data").join("companion-studio");
        let markers = [
            "tts-voices.json",
            "asr-model.json",
            "cascade-text-models.json",
            "model-state.json",
            "control-settings.json",
            "studio.sqlite",
        ];
        !markers.iter().any(|file| dir.join(file).exists())
            && !root.join("setup").join("tools.json").exists()
    }

    /// Commander arguments of the installer entry point.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NerveInvocation {
        Fresh,
        Install,
    }

    pub fn parse_nerve_args(args: &[String]) -> Result<NerveInvocation, String> {
        match args.first().map(String::as_str) {
            Some("--fresh") if args.len() == 1 => Ok(NerveInvocation::Fresh),
            Some("--install") if args.len() == 1 => Ok(NerveInvocation::Install),
            _ => Err(
                "Use --fresh to check setup or --install to download the three model filesets."
                    .to_string(),
            ),
        }
    }

    /// statfs budget reduced to the bytes a user can actually use.
    pub fn available_bytes(bavail: u64, bsize: u64) -> u64 {
        bavail.saturating_mul(bsize)
    }

    /// Planned download and the 512 MiB reserve.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct NerveInstallPlan {
        pub needed_bytes: u64,
        pub required_bytes: u64,
        pub available_bytes: u64,
        pub enough_space: bool,
    }

    /// Count missing bytes, respecting an existing .part file.
    pub fn install_plan(
        root: &Path,
        models: &[NerveModel],
        available_bytes: u64,
    ) -> Result<NerveInstallPlan, String> {
        validate_models(models)?;
        let mut needed = 0u64;
        for model in models {
            for file in &model.files {
                let path = root.join("models").join(&model.dir).join(&file.name);
                if path.exists() {
                    continue;
                }
                let partial_path = PathBuf::from(format!("{}.part", path.to_string_lossy()));
                let partial = std::fs::metadata(partial_path)
                    .map(|metadata| metadata.len())
                    .unwrap_or(0)
                    .min(file.size);
                needed = needed.saturating_add(file.size - partial);
            }
        }
        let required = needed.saturating_add(DISK_HEADROOM);
        Ok(NerveInstallPlan {
            needed_bytes: needed,
            required_bytes: required,
            available_bytes,
            enough_space: available_bytes >= required,
        })
    }

    /// File path the manager uses for one pinned model file.
    pub fn model_file_path(root: &Path, model: &NerveModel, file: &NerveFile) -> PathBuf {
        root.join("models").join(&model.dir).join(&file.name)
    }

    /// Total declared size, useful for logs and tests.
    pub fn declared_bytes(model: &NerveModel) -> u64 {
        model.files.iter().map(|file| file.size).sum()
    }

    /// The installer log line for one model.
    pub fn prepare_line(model: &NerveModel) -> String {
        format!(
            "Preparing {} from {} ({})",
            model.label, model.repo, model.license
        )
    }

    /// Progress line helper: floor(100 * percent), omitted when unchanged.
    pub fn progress_line(label: &str, percent: f64, last: &mut i64) -> Option<String> {
        let percent = (100.0 * percent).floor() as i64;
        if percent > *last {
            *last = percent;
            Some(format!("{label} {percent}%"))
        } else {
            None
        }
    }

    /// A JSON row for callers that want the descriptor as data.
    pub fn model_to_value(model: &NerveModel) -> Value {
        serde_json::json!({
            "id": model.id,
            "label": model.label,
            "role": model.role,
            "repo": model.repo,
            "revision": model.revision,
            "license": model.license,
            "dir": model.dir,
            "files": model.files.iter().map(|file| serde_json::json!({
                "name": file.name,
                "size": file.size,
                "sha256": file.sha256
            })).collect::<Vec<_>>()
        })
    }
}
// ---------------------------------------------------------------------------
// Brain migration (setup/migrate-brain.mjs)
// ---------------------------------------------------------------------------

pub mod migrate_brain {
    use std::fmt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
    use serde_json::{json, Value};

    /// Old row kind recorded in the mapping table.
    pub const IMPORT_KIND: &str = "memory";

    const BRAIN_KINDS: [&str; 8] = [
        "preference",
        "interest",
        "project",
        "goal",
        "experience",
        "fact",
        "relationship",
        "communication",
    ];

    /// Stable provenance key: every app memory imports at most once.
    pub fn import_key(id: &str) -> String {
        format!("import:item:{id}")
    }

    fn clean(value: &str) -> String {
        value.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn value_clean(value: Option<&Value>) -> String {
        match value {
            Some(Value::String(text)) => clean(text),
            Some(Value::Null) | None => String::new(),
            Some(other) => clean(&other.to_string()),
        }
    }

    fn field_text(body: &Value, key: &str) -> String {
        value_clean(body.get(key))
    }

    fn truthy(value: Option<&Value>) -> bool {
        match value {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
            Some(Value::String(text)) => !text.is_empty(),
            Some(_) => true,
        }
    }

    fn js_number(value: Option<&Value>) -> f64 {
        match value {
            None | Some(Value::Null) => 0.0,
            Some(Value::Bool(flag)) => {
                if *flag {
                    1.0
                } else {
                    0.0
                }
            }
            Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
            Some(Value::String(text)) => {
                let text = text.trim();
                if text.is_empty() {
                    0.0
                } else {
                    text.parse::<f64>().unwrap_or(f64::NAN)
                }
            }
            Some(_) => f64::NAN,
        }
    }

    /// Map an app memory kind or category onto the Brain Cascade kinds.
    pub fn brain_kind_for(body: &Value) -> &'static str {
        let mapped = match field_text(body, "kind").as_str() {
            "fact" => Some("fact"),
            "preference" => Some("preference"),
            "event" => Some("experience"),
            "relationship" => Some("relationship"),
            "boundary" => Some("communication"),
            "goal" => Some("goal"),
            "routine" => Some("experience"),
            "insight" => Some("fact"),
            _ => None,
        };
        if let Some(kind) = mapped {
            return kind;
        }
        let category = field_text(body, "category").to_lowercase();
        let category = category.as_str();
        if ["pref", "like", "favorite", "favourite"]
            .iter()
            .any(|needle| category.contains(needle))
        {
            return "preference";
        }
        if ["work", "job", "project", "code", "study", "school"]
            .iter()
            .any(|needle| category.contains(needle))
        {
            return "project";
        }
        if ["goal", "plan", "wish", "want"]
            .iter()
            .any(|needle| category.contains(needle))
        {
            return "goal";
        }
        if ["family", "friend", "partner", "relation", "people", "person"]
            .iter()
            .any(|needle| category.contains(needle))
        {
            return "relationship";
        }
        if ["hobb", "interest", "game", "music", "sport"]
            .iter()
            .any(|needle| category.contains(needle))
        {
            return "interest";
        }
        if ["boundary", "limit", "privacy", "rule"]
            .iter()
            .any(|needle| category.contains(needle))
        {
            return "communication";
        }
        if ["event", "happened", "history", "place", "trip"]
            .iter()
            .any(|needle| category.contains(needle))
        {
            return "experience";
        }
        BRAIN_KINDS
            .iter()
            .copied()
            .find(|kind| *kind == category)
            .unwrap_or("fact")
    }

    /// Lowercase ASCII predicate, at most 64 characters.
    pub fn predicate_for(body: &Value) -> String {
        use unicode_normalization::UnicodeNormalization;
        let mut raw = field_text(body, "category");
        if raw.is_empty() {
            raw = field_text(body, "kind");
        }
        if raw.is_empty() {
            raw = "imported".to_string();
        }
        let normalized: String = raw
            .to_lowercase()
            .nfkd()
            .filter(|ch| !matches!(*ch as u32, 0x0300..=0x036f))
            .collect();
        let predicate: String = normalized
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch
                } else {
                    '_'
                }
            })
            .collect::<String>()
            .trim_matches('_')
            .chars()
            .take(64)
            .collect();
        if predicate.is_empty() {
            "imported".to_string()
        } else {
            predicate
        }
    }

    /// Scope subject: bot, the snowflake after the colon, or a safe fallback.
    pub fn subject_for(scope: &str) -> String {
        if scope == "@bot" {
            return "bot".to_string();
        }
        let last = scope.rsplit(':').next().unwrap_or("");
        if (1..=20).contains(&last.len()) && last.bytes().all(|byte| byte.is_ascii_digit()) {
            return last.to_string();
        }
        let safe: String = last
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
            .take(180)
            .collect();
        if safe.is_empty() {
            "owner".to_string()
        } else {
            safe
        }
    }

    /// App row as read from the items table.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MemoryRow {
        pub id: String,
        pub scope: String,
        pub body: String,
        pub updated: i64,
    }

    /// One row ready for the memories and brain_import tables.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MappedMemory {
        pub import_key: String,
        pub old_kind: String,
        pub old_id: String,
        pub scope: String,
        pub subject: String,
        pub kind: &'static str,
        pub predicate: String,
        pub value: String,
        pub status: &'static str,
        pub created_ms: i64,
    }

    fn scope_of(raw: &str) -> String {
        let scope: String = raw.chars().take(180).collect();
        if scope.is_empty() {
            "@unknown".to_string()
        } else {
            scope
        }
    }

    /// Pure row mapping. Invalid JSON or an empty content field is an error.
    pub fn map_memory_row(
        row: &MemoryRow,
        now: i64,
    ) -> std::result::Result<MappedMemory, String> {
        let body: Value = serde_json::from_str(&row.body)
            .map_err(|_| "Invalid memory body.".to_string())?;
        let body = if body.is_object() {
            body
        } else {
            json!({})
        };
        let scope = scope_of(&row.scope);
        let subject = subject_for(&scope);
        let value: String = clean(&field_text(&body, "content")).chars().take(512).collect();
        if value.is_empty() {
            return Err("Memory content is empty.".to_string());
        }
        let kind = brain_kind_for(&body);
        let predicate = predicate_for(&body);
        let historical = truthy(body.get("supersededBy"))
            || js_number(body.get("validTo")) > 0.0
            || (js_number(body.get("expiresAt")) > 0.0 && js_number(body.get("expiresAt")) <= now as f64);
        Ok(MappedMemory {
            import_key: import_key(&row.id),
            old_kind: IMPORT_KIND.to_string(),
            old_id: row.id.clone(),
            scope,
            subject,
            kind,
            predicate,
            value,
            status: if historical { "historical" } else { "active" },
            created_ms: if row.updated == 0 { now } else { row.updated },
        })
    }

    // -- errors and reports -------------------------------------------------

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MigrateError {
        code: Option<&'static str>,
        message: String,
    }

    impl MigrateError {
        pub fn new(message: impl Into<String>) -> Self {
            Self {
                code: None,
                message: message.into(),
            }
        }

        pub fn busy(message: impl Into<String>) -> Self {
            Self {
                code: Some("db_busy"),
                message: message.into(),
            }
        }

        pub fn message(&self) -> &str {
            &self.message
        }

        pub fn code(&self) -> Option<&str> {
            self.code
        }
    }

    impl fmt::Display for MigrateError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(&self.message)
        }
    }

    impl std::error::Error for MigrateError {}

    impl From<rusqlite::Error> for MigrateError {
        fn from(error: rusqlite::Error) -> Self {
            Self::new(error.to_string())
        }
    }

    impl From<std::io::Error> for MigrateError {
        fn from(error: std::io::Error) -> Self {
            Self::new(error.to_string())
        }
    }

    /// Result type of the migration helpers.
    pub type MigrateResult<T> = std::result::Result<T, MigrateError>;

    /// Row counts before or after the migration.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct Counts {
        pub items_memories: i64,
        pub brain_memories: i64,
        pub mappings: i64,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Checkpoint {
        pub log: i64,
        pub checkpointed: i64,
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct ImportStats {
        pub scanned: i64,
        pub imported: i64,
        pub skipped: i64,
        pub duplicates: i64,
        pub blocked: i64,
        pub invalid: i64,
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct AfterCounts {
        pub brain_memories: i64,
        pub mappings: i64,
        pub active: i64,
        pub historical: i64,
        pub review: i64,
        pub scopes: i64,
        pub people: i64,
    }

    /// Inputs for the one-time migration.
    #[derive(Debug, Clone)]
    pub struct MigrationOptions {
        pub data_dir: PathBuf,
        pub db_path: Option<PathBuf>,
        pub backup_dir: Option<PathBuf>,
        pub schema_path: Option<PathBuf>,
        pub dry_run: bool,
        pub now: i64,
    }

    impl MigrationOptions {
        pub fn new(data_dir: impl Into<PathBuf>) -> Self {
            Self {
                data_dir: data_dir.into(),
                db_path: None,
                backup_dir: None,
                schema_path: None,
                dry_run: false,
                now: crate::brain::now_ms(),
            }
        }
    }

    /// Validated paths plus the pre-migration counts.
    #[derive(Debug, Clone)]
    pub struct MigrationPlan {
        pub db: PathBuf,
        pub backup_dir: PathBuf,
        pub schema: PathBuf,
        pub backup: PathBuf,
        pub dry_run: bool,
        pub now: i64,
        pub checkpoint: Option<Checkpoint>,
        pub before: Counts,
    }

    /// The JSON-able migration result.
    #[derive(Debug, Clone)]
    pub struct MigrationReport {
        pub ok: bool,
        pub dry_run: bool,
        pub db: PathBuf,
        pub backup: PathBuf,
        pub verified: bool,
        pub checkpoint: Checkpoint,
        pub before: Counts,
        pub stats: ImportStats,
        pub after: AfterCounts,
        pub rollback: String,
    }

    impl MigrationReport {
        /// Report in the shape of the `--json` output.
        pub fn to_value(&self) -> Value {
            json!({
                "ok": self.ok,
                "dryRun": self.dry_run,
                "db": self.db.to_string_lossy(),
                "backup": self.backup.to_string_lossy(),
                "verified": self.verified,
                "checkpoint": {"log": self.checkpoint.log, "checkpointed": self.checkpoint.checkpointed},
                "before": {
                    "itemsMemories": self.before.items_memories,
                    "brainMemories": self.before.brain_memories,
                    "mappings": self.before.mappings
                },
                "scanned": self.stats.scanned,
                "imported": self.stats.imported,
                "skipped": self.stats.skipped,
                "duplicates": self.stats.duplicates,
                "blocked": self.stats.blocked,
                "invalid": self.stats.invalid,
                "after": {
                    "brainMemories": self.after.brain_memories,
                    "mappings": self.after.mappings,
                    "active": self.after.active,
                    "historical": self.after.historical,
                    "review": self.after.review,
                    "scopes": self.after.scopes,
                    "people": self.after.people
                },
                "rollback": self.rollback
            })
        }
    }

    // -- path and schema helpers -------------------------------------------

    fn default_schema(data_dir: &Path) -> PathBuf {
        data_dir
            .parent()
            .and_then(Path::parent)
            .map(|root| root.join("Brain_Cascade_Starter").join("sql").join("schema.sql"))
            .unwrap_or_else(|| PathBuf::from("Brain_Cascade_Starter/sql/schema.sql"))
    }

    /// Required CREATE statements for the Brain Cascade schema. `brain_import`
    /// is added by the migration and is not part of schema.sql.
    pub const SCHEMA_TABLES: [&str; 6] = [
        "scopes",
        "people",
        "transcripts",
        "checkpoints",
        "memories",
        "events",
    ];

    pub fn validate_schema(schema: &str) -> MigrateResult<()> {
        let lower = schema.to_lowercase();
        let missing: Vec<&str> = SCHEMA_TABLES
            .iter()
            .copied()
            .filter(|table| {
                !lower.contains(&format!("create table if not exists {table}"))
                    && !lower.contains(&format!("create table {table}"))
            })
            .collect();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(MigrateError::new(format!(
                "Brain schema is missing: {}.",
                missing.join(", ")
            )))
        }
    }

    fn open_read(path: &Path) -> MigrateResult<Connection> {
        Ok(Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?)
    }

    fn has_table(connection: &Connection, table: &str) -> bool {
        connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
                params![table],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    fn table_count(connection: &Connection, table: &str) -> i64 {
        if !has_table(connection, table) {
            return 0;
        }
        connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0)
    }

    fn read_counts(path: &Path) -> MigrateResult<Counts> {
        let connection = open_read(path)?;
        if !has_table(&connection, "items") {
            return Err(MigrateError::new(
                "This database has no items table; is it the Haru Studio DB?",
            ));
        }
        let items_memories: i64 = connection.query_row(
            "SELECT count(*) FROM items WHERE kind='memory'",
            [],
            |row| row.get(0),
        )?;
        Ok(Counts {
            items_memories,
            brain_memories: table_count(&connection, "memories"),
            mappings: table_count(&connection, "brain_import"),
        })
    }

    /// UTC timestamp in the backup name format (colons and dots replaced).
    pub fn stamp(now_ms: i64) -> String {
        let seconds = now_ms.div_euclid(1000);
        let millis = now_ms.rem_euclid(1000);
        let days = seconds.div_euclid(86_400);
        let of_day = seconds.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}-{:02}-{:02}-{millis:03}Z",
            of_day / 3600,
            (of_day % 3600) / 60,
            of_day % 60
        )
    }

    fn civil_from_days(days: i64) -> (i64, u32, u32) {
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let year = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        (
            if month <= 2 { year + 1 } else { year },
            month,
            day,
        )
    }

    fn backup_path(backup_dir: &Path, now: i64) -> PathBuf {
        let stamp = stamp(now);
        let mut target = backup_dir.join(format!("studio-{stamp}.sqlite"));
        for n in 2.. {
            if !target.exists() {
                break;
            }
            target = backup_dir.join(format!("studio-{stamp}-{n}.sqlite"));
        }
        target
    }

    /// Validate paths and read the pre-migration counts without writing.
    pub fn plan(options: &MigrationOptions) -> MigrateResult<MigrationPlan> {
        let data = options.data_dir.clone();
        let db = options
            .db_path
            .clone()
            .unwrap_or_else(|| data.join("studio.sqlite"));
        let backup_dir = options.backup_dir.clone().unwrap_or_else(|| {
            data.parent()
                .map(|parent| parent.join("backups"))
                .unwrap_or_else(|| PathBuf::from("backups"))
        });
        let schema = options
            .schema_path
            .clone()
            .unwrap_or_else(|| default_schema(&data));
        if !db.exists() {
            return Err(MigrateError::new(format!(
                "No database at {}. Nothing to migrate.",
                db.display()
            )));
        }
        if !schema.exists() {
            return Err(MigrateError::new(format!(
                "Brain schema not found at {}.",
                schema.display()
            )));
        }
        let before = read_counts(&db)?;
        Ok(MigrationPlan {
            backup: backup_path(&backup_dir, options.now),
            db,
            backup_dir,
            schema,
            dry_run: options.dry_run,
            now: options.now,
            checkpoint: None,
            before,
        })
    }

    // -- backup and integrity ----------------------------------------------

    fn checkpoint(db: &Path) -> MigrateResult<Checkpoint> {
        let connection = Connection::open(db)?;
        connection.busy_timeout(Duration::from_millis(5000))?;
        let (busy, log, checkpointed): (i64, i64, i64) = connection.query_row(
            "PRAGMA wal_checkpoint(TRUNCATE)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        if busy == 1 {
            return Err(MigrateError::busy(
                "The database is in use (WAL checkpoint busy). Close Haru/START.cmd and run the migration again.",
            ));
        }
        Ok(Checkpoint { log, checkpointed })
    }

    fn copy_with_suffix(source: &Path, target: &Path) -> MigrateResult<()> {
        std::fs::copy(source, target)?;
        for suffix in ["-wal", "-shm"] {
            let from = PathBuf::from(format!("{}{suffix}", source.to_string_lossy()));
            if !from.exists() {
                continue;
            }
            let to = PathBuf::from(format!("{}{suffix}", target.to_string_lossy()));
            let _ = std::fs::copy(from, to);
        }
        Ok(())
    }

    fn quick_check(path: &Path) -> MigrateResult<String> {
        let connection = match open_read(path) {
            Ok(connection) => connection,
            Err(_) => Connection::open(path)?,
        };
        let value: String = connection.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        if value.to_lowercase() != "ok" {
            return Err(MigrateError::new(format!(
                "Backup verification failed: {}",
                value.chars().take(120).collect::<String>()
            )));
        }
        Ok(value)
    }

    /// Read-only integrity snapshot (quick_check, table and row counts).
    pub fn integrity_check(path: &Path) -> MigrateResult<Value> {
        if !path.exists() {
            return Err(MigrateError::new(format!(
                "No database at {}.",
                path.display()
            )));
        }
        let check = quick_check(path)?;
        let connection = open_read(path)?;
        Ok(json!({
            "ok": true,
            "quickCheck": check,
            "tables": table_count(&connection, "sqlite_master"),
            "items": has_table(&connection, "items"),
            "brainSchemaReady": crate::setup_helpers::brain_runtime::brain_schema_ready(path)
        }))
    }

    // -- import --------------------------------------------------------------

    fn display_name_for(connection: &Connection, scope: &str, user_id: &str) -> String {
        let mut statement = match connection.prepare(
            "SELECT body FROM items WHERE scope=? AND kind='person'",
        ) {
            Ok(statement) => statement,
            Err(_) => return format!("User {user_id}").chars().take(100).collect(),
        };
        let rows = match statement.query_map(params![scope], |row| row.get::<_, String>(0)) {
            Ok(rows) => rows,
            Err(_) => return format!("User {user_id}").chars().take(100).collect(),
        };
        for row in rows.flatten() {
            let Ok(body) = serde_json::from_str::<Value>(&row) else {
                continue;
            };
            if body.get("userId").and_then(Value::as_str) == Some(user_id) {
                let name = value_clean(body.get("name"));
                if !name.is_empty() {
                    return name.chars().take(100).collect();
                }
            }
        }
        format!("User {user_id}").chars().take(100).collect()
    }

    fn ensure_scope_and_person(
        connection: &Connection,
        scope: &str,
        user_id: &str,
        name: &str,
    ) -> MigrateResult<bool> {
        connection.execute(
            "INSERT OR IGNORE INTO scopes(id) VALUES(?)",
            params![scope],
        )?;
        let existing: Option<i64> = connection
            .query_row(
                "SELECT allowed FROM people WHERE scope=? AND user_id=?",
                params![scope, user_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(allowed) = existing {
            return Ok(allowed == 1);
        }
        connection.execute(
            "INSERT INTO people(scope,user_id,display_name,allowed) VALUES(?,?,?,1)",
            params![scope, user_id, name],
        )?;
        Ok(true)
    }

    fn load_rows(connection: &Connection) -> MigrateResult<Vec<MemoryRow>> {
        let mut statement = connection.prepare(
            "SELECT id, scope, body, updated FROM items WHERE kind='memory' ORDER BY updated, id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(MemoryRow {
                id: row.get(0)?,
                scope: row.get(1)?,
                body: row.get(2)?,
                updated: row.get::<_, Option<i64>>(3)?.unwrap_or(0),
            })
        })?;
        Ok(rows.filter_map(|row| row.ok()).collect())
    }

    fn apply_schema_and_import(
        connection: &mut Connection,
        schema: &str,
        now: i64,
    ) -> MigrateResult<ImportStats> {
        connection.busy_timeout(Duration::from_millis(5000))?;
        connection.execute_batch(schema)?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS brain_import(
                map_key TEXT PRIMARY KEY, old_kind TEXT NOT NULL, old_id TEXT NOT NULL,
                new_memory_id INTEGER NOT NULL, at_ms INTEGER NOT NULL)",
        )?;
        let rows = load_rows(connection)?;
        let mut stats = ImportStats {
            scanned: rows.len() as i64,
            ..ImportStats::default()
        };
        let transaction = connection.transaction()?;
        {
            let mut seen = transaction.prepare(
                "SELECT new_memory_id FROM brain_import WHERE map_key=?",
            )?;
            let mut find_memory = transaction.prepare(
                "SELECT id FROM memories WHERE scope=? AND subject=? AND kind=? AND predicate=? AND value=? AND object_user=''",
            )?;
            let mut insert_memory = transaction.prepare(
                "INSERT INTO memories(scope,subject,kind,predicate,value,object_user,status,origin,created_ms) VALUES(?,?,?,?,?,'',?,'self_report',?)",
            )?;
            let mut insert_map = transaction.prepare(
                "INSERT INTO brain_import(map_key,old_kind,old_id,new_memory_id,at_ms) VALUES(?,?,?,?,?)",
            )?;
            for row in &rows {
                let mapped = match map_memory_row(row, now) {
                    Ok(mapped) => mapped,
                    Err(_) => {
                        stats.invalid += 1;
                        continue;
                    }
                };
                let already: Option<i64> = seen
                    .query_row(params![mapped.import_key], |row| row.get(0))
                    .optional()?;
                if already.is_some() {
                    stats.skipped += 1;
                    continue;
                }
                let name = display_name_for(&transaction, &mapped.scope, &mapped.subject);
                if !ensure_scope_and_person(
                    &transaction,
                    &mapped.scope,
                    &mapped.subject,
                    &name,
                )? {
                    stats.blocked += 1;
                    continue;
                }
                let existing: Option<i64> = find_memory
                    .query_row(
                        params![
                            mapped.scope,
                            mapped.subject,
                            mapped.kind,
                            mapped.predicate,
                            mapped.value
                        ],
                        |row| row.get(0),
                    )
                    .optional()?;
                let memory_id = match existing {
                    Some(id) => {
                        stats.duplicates += 1;
                        id
                    }
                    None => {
                        insert_memory.execute(params![
                            mapped.scope,
                            mapped.subject,
                            mapped.kind,
                            mapped.predicate,
                            mapped.value,
                            mapped.status,
                            mapped.created_ms
                        ])?;
                        transaction.last_insert_rowid()
                    }
                };
                insert_map.execute(params![
                    mapped.import_key,
                    mapped.old_kind,
                    mapped.old_id,
                    memory_id,
                    now
                ])?;
                stats.imported += 1;
            }
        }
        transaction.commit()?;
        Ok(stats)
    }

    fn after_counts(connection: &Connection) -> AfterCounts {
        AfterCounts {
            brain_memories: table_count(connection, "memories"),
            mappings: table_count(connection, "brain_import"),
            active: status_count(connection, "active"),
            historical: status_count(connection, "historical"),
            review: status_count(connection, "review"),
            scopes: table_count(connection, "scopes"),
            people: table_count(connection, "people"),
        }
    }

    fn status_count(connection: &Connection, status: &str) -> i64 {
        if !has_table(connection, "memories") {
            return 0;
        }
        connection
            .query_row(
                "SELECT count(*) FROM memories WHERE status=?",
                params![status],
                |row| row.get(0),
            )
            .unwrap_or(0)
    }

    /// Backup, verify and (unless dry-run) apply the schema and import.
    ///
    /// The app tables are never modified or deleted. Re-running skips every
    /// row that already has a brain_import mapping.
    pub fn migrate(options: &MigrationOptions) -> MigrateResult<MigrationReport> {
        let mut plan = plan(options)?;
        plan.checkpoint = Some(checkpoint(&plan.db)?);
        let checkpoint = plan.checkpoint.expect("set");
        std::fs::create_dir_all(&plan.backup_dir)?;
        copy_with_suffix(&plan.db, &plan.backup)?;
        quick_check(&plan.backup)?;
        let schema = std::fs::read_to_string(&plan.schema)?;
        validate_schema(&schema)?;

        let target = if plan.dry_run {
            let scratch = std::env::temp_dir().join(format!(
                "kiku-migrate-dry-{}-{}.sqlite",
                std::process::id(),
                plan.now
            ));
            let _ = std::fs::remove_file(&scratch);
            std::fs::copy(&plan.backup, &scratch)?;
            Some(scratch)
        } else {
            None
        };
        let target_path = target.clone().unwrap_or_else(|| plan.db.clone());
        let result = (|| -> MigrateResult<(ImportStats, AfterCounts)> {
            let mut connection = Connection::open(&target_path)?;
            let stats = apply_schema_and_import(&mut connection, &schema, plan.now)?;
            let after = after_counts(&connection);
            Ok((stats, after))
        })();
        if let Some(scratch) = target {
            let _ = std::fs::remove_file(scratch);
        }
        let (stats, after) = result?;

        let rollback = if plan.dry_run {
            "Dry run only: the live database was not changed.".to_string()
        } else {
            format!(
                "Rollback: stop the app, delete {} (-wal/-shm), and copy {} back to {}. The brain tables are additive; to undo only the import, delete brain_import rows and the memories they reference.",
                plan.db.file_name().and_then(|name| name.to_str()).unwrap_or("studio.sqlite"),
                plan.backup
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("backup"),
                plan.db.display()
            )
        };

        Ok(MigrationReport {
            ok: true,
            dry_run: plan.dry_run,
            db: plan.db,
            backup: plan.backup,
            verified: true,
            checkpoint,
            before: plan.before,
            stats,
            after,
            rollback,
        })
    }
}
// ---------------------------------------------------------------------------
// Drama 3 cache storage (setup/drama3-storage.mjs)
// ---------------------------------------------------------------------------

pub mod drama3_storage {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    /// The cache holds one 20 GiB stripe, or two 10 GiB read stripes.
    pub const CACHE_GIB: u64 = 20;
    pub const GIB: u64 = 1024 * 1024 * 1024;
    pub const MIB: u64 = 1024 * 1024;
    /// 40 layers x 256 tokens per stripe slot.
    pub const STRIPE_LAYERS: u64 = 40;
    pub const STRIPE_TOKENS: u64 = 256;
    /// Free space a candidate volume must keep beyond the cache.
    pub const MINIMUM_FREE_BYTES: u64 =
        22 * GIB + STRIPE_LAYERS * STRIPE_TOKENS * 32;

    /// One fixed local volume from the PowerShell inventory.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct VolumeRow {
        pub letter: String,
        pub disk: i64,
        pub free: u64,
        pub uid: String,
    }

    /// Drive letter of a Windows path, uppercased.
    pub fn letter_of(path: &str) -> Option<char> {
        let bytes = path.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
        {
            Some((bytes[0] as char).to_ascii_uppercase())
        } else {
            None
        }
    }

    /// Candidate volumes: another physical disk, a distinct device id, at
    /// least the minimum free space, sorted by free space.
    pub fn candidates(rows: &[VolumeRow], source: &str) -> Vec<VolumeRow> {
        let Some(letter) = letter_of(source) else {
            return Vec::new();
        };
        let Some(primary) = rows.iter().find(|row| row.letter == letter.to_string()) else {
            return Vec::new();
        };
        let mut seen = HashSet::from([primary.uid.clone()]);
        let mut out: Vec<VolumeRow> = rows
            .iter()
            .filter(|row| row.disk != primary.disk)
            .filter(|row| !row.uid.is_empty())
            .filter(|row| {
                row.letter.len() == 1
                    && row
                        .letter
                        .bytes()
                        .next()
                        .is_some_and(|byte| byte.is_ascii_uppercase())
            })
            .filter(|row| row.free >= MINIMUM_FREE_BYTES)
            .cloned()
            .collect();
        out.sort_by(|left, right| right.free.cmp(&left.free));
        out.retain(|row| seen.insert(row.uid.clone()));
        out
    }

    /// Exact stripe size for one or two split reads.
    pub fn stripe_bytes(stripes: usize) -> Option<u64> {
        if !matches!(stripes, 1 | 2) {
            return None;
        }
        Some((2 * MIB / stripes as u64 + 32) * STRIPE_LAYERS * STRIPE_TOKENS)
    }

    /// Planned split read: one 20 GiB stripe or two 10 GiB stripes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SplitReadPlan {
        pub stripes: usize,
        pub bytes_per_stripe: u64,
        pub total_bytes: u64,
    }

    impl SplitReadPlan {
        /// Whole GiB in the cache (20 for both supported layouts).
        pub fn cache_gib(&self) -> u64 {
            self.total_bytes / GIB
        }
    }

    pub fn split_read_plan(stripes: usize) -> Result<SplitReadPlan, String> {
        let bytes = stripe_bytes(stripes)
            .ok_or_else(|| "A split read needs one or two cache stripes.".to_string())?;
        Ok(SplitReadPlan {
            stripes,
            bytes_per_stripe: bytes,
            total_bytes: bytes * stripes as u64,
        })
    }

    /// Keep only stripes that are absolute, end in .stripe and have exactly
    /// the expected split-read size.
    pub fn ready_stripes(paths: &[PathBuf]) -> Vec<PathBuf> {
        let Some(plan) = split_read_plan(paths.len()).ok() else {
            return Vec::new();
        };
        if paths.iter().all(|path| {
            path.is_absolute()
                && path.to_string_lossy().ends_with(".stripe")
                && std::fs::metadata(path)
                    .map(|metadata| metadata.is_file() && metadata.len() == plan.bytes_per_stripe)
                    .unwrap_or(false)
        }) {
            paths.to_vec()
        } else {
            Vec::new()
        }
    }

    /// LOCALAPPDATA/Kiku/Drama3/ssd on the same drive, otherwise
    /// <letter>:\Kiku-SSD-Cache.
    pub fn cache_directory(local_app_data: Option<&Path>, letter: char) -> PathBuf {
        let letter = letter.to_ascii_uppercase();
        match local_app_data {
            Some(base) if letter_of(&base.to_string_lossy()) == Some(letter) => {
                base.join("Kiku").join("Drama3").join("ssd")
            }
            _ => PathBuf::from(format!("{letter}:\\Kiku-SSD-Cache")),
        }
    }

    /// Cache directory validation: absolute and on the approved drive.
    pub fn validate_cache_directory(path: &Path, letter: char) -> Result<(), String> {
        if !path.is_absolute()
            || letter_of(&path.to_string_lossy()) != Some(letter.to_ascii_uppercase())
        {
            return Err("Cache location changed.".to_string());
        }
        Ok(())
    }

    /// Offers rendered for the bridge: drive letter and whole free GiB.
    pub fn offers(rows: &[VolumeRow]) -> Vec<serde_json::Value> {
        rows.iter()
            .map(|row| {
                serde_json::json!({
                    "letter": row.letter,
                    "freeGiB": row.free / GIB
                })
            })
            .collect()
    }

    /// profile.revision and paths must still describe this runtime before a
    /// cache is prepared.
    pub fn registration_ok(
        profile: &serde_json::Value,
        revision: &str,
        python: &str,
        paths: &[String],
    ) -> bool {
        profile.get("revision").and_then(serde_json::Value::as_str) == Some(revision)
            && profile.get("python").and_then(serde_json::Value::as_str) == Some(python)
            && profile
                .get("paths")
                .is_some_and(|value| value == &serde_json::json!(paths))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain_client::BrainError;
    use crate::bridge::BridgeRequest;
    use crate::store::Store;
    use axum::http::{HeaderMap, Method};
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::sync::Mutex;

    const OWNER: &str = "1481652833072713901";
    const GUEST: &str = "1481652833072713902";
    const SCOPE: &str = "100000000000000001:1481652833072713901";

    fn bridge_request(
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Value,
        authorized: bool,
    ) -> BridgeRequest {
        let mut map = HashMap::new();
        for (key, value) in query {
            map.insert((*key).to_string(), (*value).to_string());
        }
        BridgeRequest {
            method,
            path: path.to_string(),
            query: map,
            body,
            authorized,
            headers: HeaderMap::new(),
        }
    }

    fn store(dir: &std::path::Path) -> Store {
        Store::new(dir).expect("store")
    }

    #[derive(Default)]
    struct FakeBrain {
        calls: Mutex<Vec<Value>>,
        pages: Mutex<Vec<Value>>,
        pending: Mutex<Value>,
        status: Mutex<Value>,
    }

    impl FakeBrain {
        fn record(&self, value: Value) {
            self.calls.lock().unwrap().push(value);
        }

        fn calls(&self) -> Vec<Value> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl brain_bridge::BrainApi for FakeBrain {
        async fn health(&self) -> Result<Value, BrainError> {
            self.record(json!({"method": "health"}));
            Ok(json!({"status": "ok"}))
        }

        async fn status(&self) -> Result<Value, BrainError> {
            self.record(json!({"method": "status"}));
            Ok(self.status.lock().unwrap().clone())
        }

        async fn scopes(&self) -> Result<Value, BrainError> {
            self.record(json!({"method": "scopes"}));
            Ok(json!({"scopes": []}))
        }

        async fn pending(&self, scope: Option<&str>) -> Result<Value, BrainError> {
            self.record(json!({"method": "pending", "scope": scope}));
            Ok(self.pending.lock().unwrap().clone())
        }

        async fn snapshot(
            &self,
            scope: &str,
            users: &[String],
            limit: usize,
            cursor: Option<i64>,
        ) -> Result<Value, BrainError> {
            self.record(json!({
                "method": "snapshot",
                "scope": scope,
                "users": users,
                "limit": limit,
                "cursor": cursor
            }));
            let mut pages = self.pages.lock().unwrap();
            if pages.is_empty() {
                Ok(json!({"revision": 1, "nodes": [], "edges": []}))
            } else {
                Ok(pages.remove(0))
            }
        }

        async fn events(
            &self,
            scope: &str,
            users: &[String],
            after: i64,
            limit: usize,
        ) -> Result<Value, BrainError> {
            self.record(json!({
                "method": "events",
                "scope": scope,
                "users": users,
                "after": after,
                "limit": limit
            }));
            Ok(json!({"events": [{"seq": 4}], "head": 4}))
        }

        async fn person(
            &self,
            id: &str,
            scope: &str,
            users: &[String],
        ) -> Result<Value, BrainError> {
            self.record(json!({"method": "person", "id": id, "scope": scope, "users": users}));
            Ok(json!({"id": id}))
        }

        async fn memory(
            &self,
            id: &str,
            scope: &str,
            users: &[String],
        ) -> Result<Value, BrainError> {
            self.record(json!({"method": "memory", "id": id, "scope": scope, "users": users}));
            Ok(json!({"id": id}))
        }

        async fn search(
            &self,
            scope: &str,
            users: &[String],
            query: &str,
            limit: usize,
        ) -> Result<Value, BrainError> {
            self.record(json!({
                "method": "search",
                "scope": scope,
                "users": users,
                "query": query,
                "limit": limit
            }));
            Ok(json!({"results": []}))
        }

        async fn process(&self, scope: &str, session: &str) -> Result<Value, BrainError> {
            self.record(json!({"method": "process", "scope": scope, "session": session}));
            Ok(json!({"commit": null}))
        }

        async fn approve(&self, scope: &str, id: i64) -> Result<Value, BrainError> {
            self.record(json!({"method": "approve", "scope": scope, "id": id}));
            Ok(json!({"approved": id}))
        }

        async fn revoke(&self, scope: &str, user_id: &str) -> Result<Value, BrainError> {
            self.record(json!({"method": "revoke", "scope": scope, "userId": user_id}));
            Ok(json!({"revoked": true}))
        }

        async fn grant(
            &self,
            scope: &str,
            user_id: &str,
            name: &str,
        ) -> Result<Value, BrainError> {
            self.record(json!({
                "method": "grant",
                "scope": scope,
                "userId": user_id,
                "name": name
            }));
            Ok(json!({"granted": true}))
        }
    }

    struct ScriptedBrain {
        calls: Mutex<usize>,
        pages: Mutex<Vec<Value>>,
    }

    #[async_trait::async_trait]
    impl brain_bridge::BrainApi for ScriptedBrain {
        async fn health(&self) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn status(&self) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn scopes(&self) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn pending(&self, _scope: Option<&str>) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn snapshot(
            &self,
            _scope: &str,
            _users: &[String],
            _limit: usize,
            _cursor: Option<i64>,
        ) -> Result<Value, BrainError> {
            *self.calls.lock().unwrap() += 1;
            Ok(self.pages.lock().unwrap().remove(0))
        }
        async fn events(
            &self,
            _scope: &str,
            _users: &[String],
            _after: i64,
            _limit: usize,
        ) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn person(
            &self,
            _id: &str,
            _scope: &str,
            _users: &[String],
        ) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn memory(
            &self,
            _id: &str,
            _scope: &str,
            _users: &[String],
        ) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn search(
            &self,
            _scope: &str,
            _users: &[String],
            _query: &str,
            _limit: usize,
        ) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn process(&self, _scope: &str, _session: &str) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn approve(&self, _scope: &str, _id: i64) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn revoke(&self, _scope: &str, _user_id: &str) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
        async fn grant(
            &self,
            _scope: &str,
            _user_id: &str,
            _name: &str,
        ) -> Result<Value, BrainError> {
            Ok(Value::Null)
        }
    }

    #[test]
    fn scope_and_audience_validation_never_trusts_ui_values() {
        assert_eq!(brain_bridge::brain_scope(SCOPE).unwrap(), SCOPE);
        assert!(brain_bridge::brain_scope("@bot").is_err());
        assert!(brain_bridge::brain_scope("10:").is_err());
        assert_eq!(
            brain_bridge::brain_audience(&[], SCOPE).unwrap(),
            vec![OWNER.to_string()],
            "defaults to the scope owner"
        );
        assert_eq!(
            brain_bridge::brain_audience(
                &[OWNER.to_string(), GUEST.to_string(), OWNER.to_string()],
                SCOPE
            )
            .unwrap(),
            vec![OWNER.to_string(), GUEST.to_string()]
        );
        assert!(brain_bridge::brain_audience(&["abc".to_string()], SCOPE).is_err());
        let many: Vec<String> = (0..51)
            .map(|index| format!("1000000000000000{index:02}"))
            .collect();
        assert!(brain_bridge::brain_audience(&many, SCOPE).is_err());
        assert_eq!(brain_bridge::stream_cursor(Some("4.9"), None), 4);
        assert_eq!(brain_bridge::stream_cursor(None, Some("-2")), 0);
        let mut query = HashMap::new();
        query.insert("scope".to_string(), "x".to_string());
        assert!(!brain_bridge::is_desktop_overview(&query));
    }

    #[test]
    fn authorized_folders_merge_but_never_cross_people_or_scopes() {
        let people = [OWNER, GUEST]
            .iter()
            .map(|user_id| json!({"kind": "person", "id": format!("person:{user_id}"), "user_id": user_id}))
            .collect::<Vec<_>>();
        let facts = |subject: &str, id: i64, folder: Value| {
            json!({
                "id": format!("memory:{id}"),
                "kind": "memory",
                "subject": subject,
                "folder_path": folder,
                "status": "review"
            })
        };
        let first = [
            facts(OWNER, 1, json!(["Projects", "Kiku"])),
            facts(GUEST, 2, json!(["Projects", "Kiku"])),
        ];
        let last = [
            facts(OWNER, 3, json!(["projects", "KIKU"])),
            facts(OWNER, 4, Value::Null),
        ];
        let nodes: Vec<Value> = people
            .iter()
            .cloned()
            .chain(first.iter().cloned())
            .chain(last.iter().cloned())
            .collect();
        let edges: Vec<Value> = first
            .iter()
            .chain(last.iter())
            .map(|memory| {
                json!({
                    "from": format!("person:{}", memory["subject"].as_str().unwrap()),
                    "to": memory["id"],
                    "kind": "has_memory"
                })
            })
            .collect();
        let result = brain_bridge::project_brain_folders(SCOPE, 15, nodes, edges);
        let folders: Vec<&Value> = result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|node| node["kind"] == "topic")
            .collect();
        assert_eq!(folders.len(), 4);
        assert_eq!(
            folders.iter().map(|node| node["weight"].as_i64().unwrap()).collect::<Vec<_>>(),
            vec![2, 2, 1, 1]
        );
        let parent = |id: &str| {
            result["edges"]
                .as_array()
                .unwrap()
                .iter()
                .find(|edge| edge["to"] == id)
                .map(|edge| edge["from"].as_str().unwrap().to_string())
                .unwrap()
        };
        assert_eq!(parent("memory:1"), parent("memory:3"));
        assert_ne!(parent("memory:1"), parent("memory:2"));
        assert_eq!(parent(&parent(&parent("memory:1"))), format!("person:{OWNER}"));
        assert_eq!(parent("memory:4"), format!("person:{OWNER}"));
        assert_eq!(
            result["nodes"].as_array().unwrap().iter().filter(|node| node["status"] == "review").count(),
            4
        );
        assert_eq!(
            result,
            brain_bridge::project_brain_folders(SCOPE, 15, result["nodes"].as_array().unwrap().to_vec(), result["edges"].as_array().unwrap().to_vec())
        );
    }

    #[tokio::test]
    async fn multi_page_graph_retries_when_the_revision_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        let brain = ScriptedBrain {
            calls: Mutex::new(0),
            pages: Mutex::new(vec![
                json!({"revision": 1, "nodes": [{"id": "p"}], "edges": [], "has_more": true, "next_cursor": 1}),
                json!({"revision": 2, "nodes": [], "edges": [], "has_more": false}),
                json!({"revision": 2, "nodes": [{"id": "p"}], "edges": [], "has_more": true, "next_cursor": 1}),
                json!({"revision": 2, "nodes": [{"id": "p"}, {"id": "m"}], "edges": [{"id": "e", "from": "p", "to": "m"}], "has_more": false}),
            ]),
        };
        let result = brain_bridge::snapshot(
            &brain,
            &store,
            SCOPE,
            &[OWNER.to_string()],
            false,
            false,
        )
        .await;
        assert_eq!(result["revision"], 2);
        assert_eq!(
            result["nodes"].as_array().unwrap().iter().map(|node| node["id"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["p", "m"]
        );
        assert_eq!(result["edges"].as_array().unwrap().len(), 1);
        assert_eq!(*brain.calls.lock().unwrap(), 4);
    }

    #[tokio::test]
    async fn bridge_handlers_validate_and_shape_requests() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = store(dir.path());
        store
            .create(SCOPE, "person", &json!({"name": "Alex"}), &json!({"userId": OWNER}))
            .unwrap();
        let brain = FakeBrain::default();
        *brain.pending.lock().unwrap() = json!({
            "pending": [{"scope": SCOPE, "session": "s1", "rows": 3}]
        });
        *brain.status.lock().unwrap() = json!({
            "sessions": [{"scope": SCOPE, "session": "s1", "quarantined": true}]
        });

        let users = format!("{OWNER},{GUEST}");
        let request = bridge_request(
            Method::GET,
            "/api/brain/service/snapshot",
            &[("scope", SCOPE), ("users", &users)],
            Value::Null,
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(
            brain.calls().last().unwrap(),
            &json!({"method": "snapshot", "scope": SCOPE, "users": [OWNER, GUEST], "limit": 0, "cursor": null})
        );

        let request = bridge_request(
            Method::GET,
            "/api/brain/events",
            &[("scope", SCOPE), ("since", "4")],
            Value::Null,
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert_eq!(result["events"][0]["scope"], SCOPE);
        assert_eq!(result["events"][0]["source"], "brain-service");

        let request = bridge_request(
            Method::GET,
            &format!("/api/brain/node/person%3A{OWNER}"),
            &[("scope", SCOPE)],
            Value::Null,
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert_eq!(result["id"], OWNER);
        assert_eq!(brain.calls().last().unwrap()["id"], OWNER);

        let request = bridge_request(
            Method::GET,
            "/api/brain/service/approve",
            &[],
            json!({"scope": SCOPE, "id": 3}),
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert_eq!(result["error"], "Use POST.");

        let request = bridge_request(
            Method::POST,
            "/api/brain/service/approve",
            &[],
            json!({"scope": SCOPE, "id": 3}),
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert_eq!(result, json!({"ok": true, "approved": 3}));

        let request = bridge_request(
            Method::POST,
            "/api/brain/service/grant",
            &[],
            json!({"scope": SCOPE, "userId": GUEST, "name": "Sam"}),
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(brain.calls().last().unwrap()["method"], "grant");

        let request = bridge_request(
            Method::GET,
            "/api/brain/queue",
            &[],
            Value::Null,
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert_eq!(result["waiting"], 3);
        assert_eq!(result["blocked"], true);

        let request = bridge_request(
            Method::GET,
            "/api/brain/snapshot",
            &[],
            Value::Null,
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert!(result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["id"] == format!("profile:{OWNER}")));

        let request = bridge_request(
            Method::GET,
            "/api/brain/service/snapshot",
            &[("scope", "not-a-scope")],
            Value::Null,
            true,
        );
        let result = brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .unwrap();
        assert!(result["error"].as_str().unwrap().contains("Scope must look like"));

        let request = bridge_request(Method::GET, "/api/health", &[], Value::Null, true);
        assert!(brain_bridge::handle(&brain, &store, SCOPE, &request)
            .await
            .is_none());
        drop(brain);
    }

    #[test]
    fn schema_gate_is_read_only_and_requires_every_table() {
        use crate::setup_helpers::brain_runtime;
        use rusqlite::Connection;
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("brain.sqlite");
        assert!(!brain_runtime::brain_schema_ready(&database));
        assert!(!database.exists(), "the gate must not create a database");
        let connection = Connection::open(&database).unwrap();
        for table in ["brain_import", "scopes", "people", "transcripts", "checkpoints", "memories"] {
            connection
                .execute_batch(&format!("CREATE TABLE {table}(id INTEGER)"))
                .unwrap();
        }
        assert!(!brain_runtime::brain_schema_ready(&database));
        connection
            .execute_batch("CREATE TABLE events(id INTEGER)")
            .unwrap();
        drop(connection);
        assert!(brain_runtime::brain_schema_ready(&database));
    }

    #[test]
    fn launch_plan_uses_the_launcher_paths_and_arguments() {
        use crate::setup_helpers::brain_runtime::{self, BrainLaunchPlan};
        use rusqlite::Connection;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let exe = dir.path().join(crate::launcher::BRAIN_EXE);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        let database = data.join("studio.sqlite");
        let connection = Connection::open(&database).unwrap();
        for table in brain_runtime::REQUIRED_TABLES {
            connection
                .execute_batch(&format!("CREATE TABLE {table}(id INTEGER)"))
                .unwrap();
        }
        drop(connection);
        let plan = brain_runtime::brain_launch_plan(dir.path(), &data, &HashMap::new());
        assert_eq!(
            plan.as_launcher_plan(),
            crate::launcher::brain_plan(dir.path(), &data, &HashMap::new())
        );
        let BrainLaunchPlan::Start(launch) = plan.launch else {
            panic!("expected start");
        };
        assert_eq!(launch.exe, exe);
        assert_eq!(launch.database, database);
        assert_eq!(launch.port, crate::launcher::BRAIN_PORT);
        assert_eq!(
            launch.args(),
            vec![
                database.to_string_lossy().into_owned(),
                "serve".to_string(),
                "--port".to_string(),
                crate::launcher::BRAIN_PORT.to_string()
            ]
        );
        let host = HashMap::from([(
            "HARU_BRAIN_TOKEN".to_string(),
            "secret".to_string(),
        )]);
        assert!(matches!(
            brain_runtime::brain_launch_plan(dir.path(), &data, &host).launch,
            BrainLaunchPlan::Disabled(_)
        ));
        let host = HashMap::from([(
            "HARU_BRAIN_URL".to_string(),
            "https://brain.example.test".to_string(),
        )]);
        assert!(matches!(
            brain_runtime::brain_launch_plan(dir.path(), &data, &host).launch,
            BrainLaunchPlan::Disabled(_)
        ));
    }

    #[test]
    fn nerve_models_are_pinned_and_fresh_setup_checks_every_marker() {
        use crate::setup_helpers::nerve::{self, NerveInvocation};
        let models = nerve::nerve_models();
        assert_eq!(
            models.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(),
            vec!["asr-nemotron35-stream", "dialog-qwen3-0.6b-f32", "tts-voxcpm2"]
        );
        nerve::validate_models(&models).unwrap();
        assert_eq!(
            nerve::parse_nerve_args(&["--fresh".to_string()]).unwrap(),
            NerveInvocation::Fresh
        );
        assert_eq!(
            nerve::parse_nerve_args(&["--install".to_string()]).unwrap(),
            NerveInvocation::Install
        );
        assert!(nerve::parse_nerve_args(&["--other".to_string()]).is_err());
        assert!(nerve::parse_nerve_args(&["--fresh".to_string(), "x".to_string()]).is_err());

        let dir = tempfile::tempdir().unwrap();
        assert!(nerve::fresh_cascade(dir.path(), &HashMap::new()));
        for key in nerve::EXTERNAL_KEYS {
            assert!(!nerve::fresh_cascade(
                dir.path(),
                &HashMap::from([(key.to_string(), "active".to_string())])
            ));
            std::fs::write(dir.path().join(".env"), format!("{key}=active\n")).unwrap();
            assert!(!nerve::fresh_cascade(dir.path(), &HashMap::new()));
            std::fs::write(dir.path().join(".env"), format!("# {key}=ignored\n")).unwrap();
        }
        assert!(nerve::fresh_cascade(dir.path(), &HashMap::new()));
        for marker in [
            "tts-voices.json",
            "asr-model.json",
            "cascade-text-models.json",
            "model-state.json",
            "control-settings.json",
            "studio.sqlite",
        ] {
            let data = dir.path().join("data").join("companion-studio");
            std::fs::create_dir_all(&data).unwrap();
            let path = data.join(marker);
            std::fs::write(&path, "existing").unwrap();
            assert!(!nerve::fresh_cascade(dir.path(), &HashMap::new()), "{marker}");
            std::fs::remove_file(path).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("setup")).unwrap();
        let tools = dir.path().join("setup").join("tools.json");
        std::fs::write(&tools, "existing").unwrap();
        assert!(!nerve::fresh_cascade(dir.path(), &HashMap::new()));
    }

    #[test]
    fn nerve_install_plan_counts_partials_and_reserves_512_mib() {
        use crate::setup_helpers::nerve::{self, NerveFile, NerveModel};
        let model = NerveModel {
            id: "x".to_string(),
            label: "X".to_string(),
            role: "asr".to_string(),
            repo: "example/x".to_string(),
            revision: "a".repeat(40),
            license: "Apache-2.0".to_string(),
            dir: "x".to_string(),
            files: vec![NerveFile {
                name: "w.bin".to_string(),
                size: 100,
                sha256: "b".repeat(64),
            }],
        };
        let dir = tempfile::tempdir().unwrap();
        let plan = nerve::install_plan(dir.path(), &[model.clone()], 100).unwrap();
        assert_eq!(plan.needed_bytes, 100);
        assert_eq!(plan.required_bytes, 100 + nerve::DISK_HEADROOM);
        assert!(!plan.enough_space);
        let models_dir = dir.path().join("models").join("x");
        std::fs::create_dir_all(&models_dir).unwrap();
        std::fs::write(models_dir.join("w.bin.part"), vec![0u8; 40]).unwrap();
        let plan = nerve::install_plan(dir.path(), &[model.clone()], 1).unwrap();
        assert_eq!(plan.needed_bytes, 60);
        std::fs::write(models_dir.join("w.bin"), vec![0u8; 100]).unwrap();
        let plan = nerve::install_plan(dir.path(), &[model], 0).unwrap();
        assert_eq!(plan.needed_bytes, 0);
        assert_eq!(plan.required_bytes, nerve::DISK_HEADROOM);
        assert_eq!(nerve::declared_bytes(&nerve::nerve_models()[2]), 4_960_719_513);
    }

    // -- migration ---------------------------------------------------------

    const SCHEMA: &str = r#"
        PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS scopes(id TEXT PRIMARY KEY, epoch INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS people(scope TEXT NOT NULL, user_id TEXT NOT NULL, display_name TEXT NOT NULL, allowed INTEGER NOT NULL, PRIMARY KEY(scope,user_id));
        CREATE TABLE IF NOT EXISTS transcripts(id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, session TEXT NOT NULL, speaker TEXT NOT NULL, external_id TEXT NOT NULL, at_ms INTEGER NOT NULL, text TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS checkpoints(scope TEXT NOT NULL, session TEXT NOT NULL, last_id INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(scope,session));
        CREATE TABLE IF NOT EXISTS memories(id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, subject TEXT NOT NULL, kind TEXT NOT NULL, predicate TEXT NOT NULL, value TEXT NOT NULL, object_user TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'active', origin TEXT NOT NULL, created_ms INTEGER NOT NULL, UNIQUE(scope,id), UNIQUE(scope,subject,kind,predicate,value,object_user));
        CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, kind TEXT NOT NULL, entity_id INTEGER, at_ms INTEGER NOT NULL);
    "#;

    fn app_db(root: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let data = root.join("companion-studio");
        let backups = root.join("backups");
        std::fs::create_dir_all(&data).unwrap();
        let db = data.join("studio.sqlite");
        let connection = rusqlite::Connection::open(&db).unwrap();
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE items(id TEXT PRIMARY KEY, scope TEXT, kind TEXT, body TEXT, rev INTEGER, updated INTEGER);",
            )
            .unwrap();
        let rows = [
            ("a", "10:20", json!({"category": "work", "content": "Works at a bakery", "about": "Alex", "kind": "fact"}), 1000),
            ("a2", "10:20", json!({"category": "work", "content": "Works at a bakery", "about": "Alex", "kind": "fact"}), 1001),
            ("old", "10:20", json!({"category": "place", "content": "Lived in Munich", "about": "Alex", "kind": "fact", "validTo": 1}), 2000),
            ("b", "10:30", json!({"category": "hobby", "content": "Likes cats", "about": "Sam", "kind": "preference"}), 3000),
        ];
        for (id, scope, body, updated) in rows {
            connection
                .execute(
                    "INSERT INTO items VALUES (?,?,?,?,1,?)",
                    rusqlite::params![id, scope, "memory", body.to_string(), updated],
                )
                .unwrap();
        }
        drop(connection);
        let schema = root.join("schema.sql");
        std::fs::write(&schema, SCHEMA).unwrap();
        (data, backups, schema)
    }

    #[test]
    fn row_mapping_matches_kinds_predicates_and_subjects() {
        use crate::setup_helpers::migrate_brain as migrate;
        assert_eq!(migrate::brain_kind_for(&json!({"kind": "routine"})), "experience");
        assert_eq!(migrate::brain_kind_for(&json!({"kind": "caveat"})), "fact");
        assert_eq!(migrate::brain_kind_for(&json!({"category": "Favorite Food"})), "preference");
        assert_eq!(migrate::brain_kind_for(&json!({"category": "Work"})), "project");
        assert_eq!(migrate::brain_kind_for(&json!({"category": "Hobbies"})), "interest");
        assert_eq!(migrate::brain_kind_for(&json!({"category": "Trip"})), "experience");
        assert_eq!(migrate::predicate_for(&json!({"category": "Über Hobbys!"})), "uber_hobbys");
        assert_eq!(migrate::predicate_for(&json!({"category": "!!!"})), "imported");
        assert_eq!(migrate::subject_for("@bot"), "bot");
        assert_eq!(migrate::subject_for("10:20"), "20");
        assert_eq!(migrate::subject_for("g:weird name!"), "weirdname");
        assert_eq!(migrate::subject_for("g:"), "owner");
        assert_eq!(migrate::import_key("a"), "import:item:a");
        assert_eq!(migrate::stamp(0), "1970-01-01T00-00-00-000Z");
        let row = migrate::MemoryRow {
            id: "a".to_string(),
            scope: "10:20".to_string(),
            body: json!({"category": "work", "content": " Works   at a bakery ", "kind": "fact"}).to_string(),
            updated: 1000,
        };
        let mapped = migrate::map_memory_row(&row, 5).unwrap();
        assert_eq!(mapped.value, "Works at a bakery");
        assert_eq!(mapped.kind, "fact", "an explicit kind wins over the category");
        assert_eq!(mapped.predicate, "work");
        assert_eq!(mapped.status, "active");
        assert!(migrate::map_memory_row(&migrate::MemoryRow { body: "nope".to_string(), ..row }, 5).is_err());
        assert_eq!(migrate::validate_schema(SCHEMA).unwrap(), ());
        assert!(migrate::validate_schema("CREATE TABLE items(id)").is_err());
    }

    #[test]
    fn migration_is_idempotent_and_keeps_app_rows() {
        use crate::setup_helpers::migrate_brain as migrate;
        use rusqlite::Connection;
        let dir = tempfile::tempdir().unwrap();
        let (data, backups, schema) = app_db(dir.path());
        let options = migrate::MigrationOptions {
            data_dir: data.clone(),
            db_path: None,
            backup_dir: Some(backups.clone()),
            schema_path: Some(schema),
            dry_run: false,
            now: 1_000_000,
        };
        let report = migrate::migrate(&options).unwrap();
        assert_eq!(report.before.items_memories, 4);
        assert_eq!(report.stats.imported, 4);
        assert_eq!(report.stats.duplicates, 1);
        assert_eq!(report.after.brain_memories, 3);
        assert_eq!(report.after.mappings, 4);
        assert_eq!(report.after.active, 2);
        assert_eq!(report.after.historical, 1);
        assert_eq!(report.after.scopes, 2);
        assert_eq!(report.after.people, 2);
        assert!(report.verified);
        assert!(report.backup.exists());
        assert!(report.rollback.contains("Rollback"));
        let db = Connection::open(data.join("studio.sqlite")).unwrap();
        for id in ["a", "a2", "old", "b"] {
            assert!(db
                .query_row(
                    "SELECT 1 FROM brain_import WHERE map_key=?",
                    rusqlite::params![migrate::import_key(id)],
                    |_| Ok(())
                )
                .is_ok());
        }
        let memory: (String, i64, String) = db
            .query_row(
                "SELECT subject, created_ms, kind FROM memories WHERE value='Likes cats'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(memory, ("30".to_string(), 3000, "preference".to_string()));
        let duplicate_ids: (i64, i64) = db
            .query_row(
                "SELECT (SELECT new_memory_id FROM brain_import WHERE map_key=?), (SELECT new_memory_id FROM brain_import WHERE map_key=?)",
                rusqlite::params![migrate::import_key("a"), migrate::import_key("a2")],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(duplicate_ids.0, duplicate_ids.1);
        let items: i64 = db
            .query_row("SELECT count(*) FROM items WHERE kind='memory'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(items, 4, "app rows are untouched");
        drop(db);

        let second = migrate::migrate(&options).unwrap();
        assert_eq!(second.stats.imported, 0);
        assert_eq!(second.stats.skipped, 4);
        assert_eq!(second.after.brain_memories, 3);
        assert_eq!(second.after.mappings, 4);

        let check = migrate::integrity_check(&data.join("studio.sqlite")).unwrap();
        assert_eq!(check["ok"], true);
        assert_eq!(check["quickCheck"], "ok");
    }

    #[test]
    fn the_shipped_brain_schema_applies_with_fts_and_guards() {
        use crate::setup_helpers::migrate_brain as migrate;
        let dir = tempfile::tempdir().unwrap();
        let (data, backups, _) = app_db(dir.path());
        let schema = dir.path().join("schema.sql");
        std::fs::write(
            &schema,
            include_str!("../../Brain_Cascade_Starter/sql/schema.sql"),
        )
        .unwrap();
        let options = migrate::MigrationOptions {
            data_dir: data.clone(),
            db_path: None,
            backup_dir: Some(backups),
            schema_path: Some(schema),
            dry_run: false,
            now: 1,
        };
        let report = migrate::migrate(&options).unwrap();
        assert_eq!(report.stats.imported, 4);
        assert_eq!(report.after.brain_memories, 3);
        assert_eq!(report.after.mappings, 4);
        let db = rusqlite::Connection::open(data.join("studio.sqlite")).unwrap();
        let searchable: i64 = db
            .query_row(
                "SELECT count(*) FROM memory_fts WHERE value LIKE '%bakery%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(searchable >= 1, "the FTS trigger indexed the imported row");
    }

    #[test]
    fn dry_run_backs_up_but_leaves_the_live_database_untouched() {
        use crate::setup_helpers::migrate_brain as migrate;
        let dir = tempfile::tempdir().unwrap();
        let (data, backups, schema) = app_db(dir.path());
        let options = migrate::MigrationOptions {
            data_dir: data.clone(),
            db_path: None,
            backup_dir: Some(backups),
            schema_path: Some(schema),
            dry_run: true,
            now: 1,
        };
        let report = migrate::migrate(&options).unwrap();
        assert_eq!(report.dry_run, true);
        assert_eq!(report.stats.imported, 4);
        let db = rusqlite::Connection::open(data.join("studio.sqlite")).unwrap();
        let found: Option<String> = db
            .query_row(
                "SELECT name FROM sqlite_master WHERE name='memories'",
                [],
                |row| row.get(0),
            )
            .ok();
        assert!(found.is_none());
    }

    #[test]
    fn a_revoked_person_is_not_resurrected() {
        use crate::setup_helpers::migrate_brain as migrate;
        let dir = tempfile::tempdir().unwrap();
        let (data, backups, schema) = app_db(dir.path());
        let options = migrate::MigrationOptions {
            data_dir: data.clone(),
            db_path: None,
            backup_dir: Some(backups),
            schema_path: Some(schema),
            dry_run: false,
            now: 1,
        };
        migrate::migrate(&options).unwrap();
        let db = rusqlite::Connection::open(data.join("studio.sqlite")).unwrap();
        db.execute(
            "UPDATE people SET allowed=0 WHERE scope='10:20' AND user_id='20'",
            [],
        )
        .unwrap();
        db.execute(
            "DELETE FROM brain_import WHERE old_id IN ('a','a2','old')",
            [],
        )
        .unwrap();
        db.execute("DELETE FROM memories WHERE scope='10:20'", [])
            .unwrap();
        drop(db);
        let report = migrate::migrate(&options).unwrap();
        assert_eq!(report.stats.blocked, 3);
        assert_eq!(report.stats.imported, 0);
    }

    #[test]
    fn a_missing_database_fails_without_creating_anything() {
        use crate::setup_helpers::migrate_brain as migrate;
        let dir = tempfile::tempdir().unwrap();
        let options = migrate::MigrationOptions::new(dir.path().join("nope"));
        let error = migrate::migrate(&options).unwrap_err();
        assert!(error.message().contains("No database"));
        assert!(!dir.path().join("nope").exists());
    }

    // -- drama3 ------------------------------------------------------------

    #[test]
    fn a_different_partition_is_not_a_second_ssd() {
        use crate::setup_helpers::drama3_storage::{candidates, VolumeRow, GIB};
        let primary = VolumeRow {
            letter: "D".to_string(),
            disk: 1,
            free: 100 * GIB,
            uid: "first".to_string(),
        };
        let other = VolumeRow {
            letter: "E".to_string(),
            disk: 2,
            free: 60 * GIB,
            uid: "second".to_string(),
        };
        let rows = vec![
            primary.clone(),
            VolumeRow { letter: "C".to_string(), ..primary.clone() },
            other.clone(),
            VolumeRow { letter: "F".to_string(), ..other.clone() },
            VolumeRow {
                letter: "G".to_string(),
                disk: 3,
                free: 22 * GIB,
                uid: "low".to_string(),
            },
            VolumeRow {
                letter: "bad".to_string(),
                uid: "bad".to_string(),
                ..other.clone()
            },
        ];
        assert_eq!(candidates(&rows, "D:/Models"), vec![other]);
        assert!(candidates(&rows, "Z:/Models").is_empty());
        assert!(candidates(&rows, "//files/Models").is_empty());
    }

    #[test]
    fn split_read_plans_one_20_gib_or_two_10_gib_stripes() {
        use crate::setup_helpers::drama3_storage::{
            cache_directory, letter_of, split_read_plan, stripe_bytes, validate_cache_directory,
            GIB, STRIPE_LAYERS, STRIPE_TOKENS,
        };
        assert_eq!(letter_of("D:/Models"), Some('D'));
        assert_eq!(letter_of("//files/Models"), None);
        let overhead = STRIPE_LAYERS * STRIPE_TOKENS * 32;
        assert_eq!(stripe_bytes(1), Some(20 * GIB + overhead));
        assert_eq!(stripe_bytes(2), Some(10 * GIB + overhead));
        let one = split_read_plan(1).unwrap();
        assert_eq!(one.total_bytes, 20 * GIB + overhead);
        assert_eq!(one.cache_gib(), 20);
        let two = split_read_plan(2).unwrap();
        assert_eq!(two.total_bytes, 20 * GIB + 2 * overhead);
        assert_eq!(two.cache_gib(), 20);
        assert!(split_read_plan(0).is_err());
        assert!(split_read_plan(3).is_err());
        let local = std::path::Path::new("D:\\Users\\Kiku");
        assert_eq!(
            cache_directory(Some(local), 'D'),
            local.join("Kiku").join("Drama3").join("ssd")
        );
        assert_eq!(
            cache_directory(Some(local), 'E'),
            std::path::PathBuf::from("E:\\Kiku-SSD-Cache")
        );
        assert!(validate_cache_directory(&cache_directory(Some(local), 'D'), 'D').is_ok());
        assert!(validate_cache_directory(&cache_directory(Some(local), 'D'), 'E').is_err());
    }
}