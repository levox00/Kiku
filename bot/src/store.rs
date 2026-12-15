//! SQLite persistence, ported from `src/store.js`.
//!
//! The schema is shared with the Rust Brain service: `people`, `brain_event`
//! and the profile tables keep their existing names and shapes. Bodies are
//! stored as JSON so profiles written by the JavaScript app stay readable.

use std::fmt;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::brain::{self, Bond, BrainError, Memory};

const KINDS: [&str; 6] = [
    "character",
    "voice",
    "memory",
    "proposal",
    "memoryCandidate",
    "person",
];
const LANGUAGES: [&str; 9] = ["de", "en", "es", "pt", "fr", "zh", "ja", "ru", "ko"];

#[derive(Debug)]
pub enum StoreError {
    Message(String),
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
    Brain(BrainError),
}

impl StoreError {
    pub fn message(&self) -> String {
        match self {
            Self::Message(message) => message.clone(),
            Self::Io(error) => error.to_string(),
            Self::Sqlite(error) => error.to_string(),
            Self::Json(error) => error.to_string(),
            Self::Brain(error) => error.message().to_string(),
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<BrainError> for StoreError {
    fn from(error: BrainError) -> Self {
        Self::Brain(error)
    }
}

type Result<T> = std::result::Result<T, StoreError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(StoreError::Message(message.into()))
}

fn ensure(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        fail(message)
    }
}

fn now() -> i64 {
    brain::now_ms()
}

fn is_digits(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn account_of(scope: &str) -> Option<&str> {
    let mut parts = scope.split(':');
    let guild = parts.next()?;
    let user = parts.next()?;
    if parts.next().is_some() || !is_digits(guild, 1, 20) || !is_digits(user, 1, 20) {
        return None;
    }
    Some(user)
}

fn text(value: &Value, max: usize, required: bool) -> Result<String> {
    let Some(value) = value.as_str() else {
        return fail(format!(
            "Enter {} characters.",
            if required {
                format!("1–{max}")
            } else {
                format!("up to {max}")
            }
        ));
    };
    if value.chars().count() > max || (required && value.trim().is_empty()) {
        return fail(format!(
            "Enter {} characters.",
            if required {
                format!("1–{max}")
            } else {
                format!("up to {max}")
            }
        ));
    }
    Ok(value.trim().to_string())
}

fn field_specs(kind: &str) -> &'static [(&'static str, usize)] {
    match kind {
        "character" => &[
            ("name", 80),
            ("description", 650),
            ("traits", 350),
            ("speakingStyle", 350),
            ("humor", 250),
            ("expression", 250),
            ("behavior", 350),
            ("interests", 250),
            ("dislikes", 250),
            ("relationship", 350),
            ("situation", 350),
            ("gender", 40),
            ("backchannel", 10),
            ("language", 10),
            ("otherName", 80),
        ],
        "personality" => &[
            ("traits", 350),
            ("expression", 250),
            ("humor", 250),
            ("formality", 200),
            ("socialStyle", 200),
            ("initiative", 200),
            ("responseLength", 200),
            ("habits", 300),
            ("vocabulary", 300),
            ("boundaries", 450),
            ("spontaneity", 200),
        ],
        "voice" => &[
            ("name", 80),
            ("description", 500),
            ("language", 10),
            ("speakingStyle", 250),
            ("emotion", 250),
        ],
        "memory" => &[("category", 80), ("content", 1000)],
        "person" => &[("name", 80)],
        _ => &[],
    }
}

fn clean(kind: &str, input: &Value, partial: bool) -> Result<Value> {
    ensure(input.is_object(), "Invalid profile.")?;
    let Some(object) = input.as_object() else {
        return fail("Invalid profile.");
    };
    let mut out = Map::new();
    for (key, max) in field_specs(kind) {
        if let Some(value) = object.get(*key) {
            let required = matches!(*key, "name" | "category" | "content");
            out.insert(key.to_string(), Value::from(text(value, *max, required)?));
        } else if !partial {
            out.insert((*key).to_string(), Value::from(""));
        }
    }
    if !partial && matches!(kind, "character" | "voice") {
        ensure(
            out.get("name").and_then(Value::as_str).is_some_and(|name| !name.is_empty()),
            "Name required.",
        )?;
    }
    if !partial && kind == "memory" {
        ensure(
            out.get("category").and_then(Value::as_str).is_some_and(|value| !value.is_empty())
                && out.get("content").and_then(Value::as_str).is_some_and(|value| !value.is_empty()),
            "Category and content required.",
        )?;
    }
    if matches!(kind, "character" | "voice") {
        if let Some(language) = out.get("language").and_then(Value::as_str) {
            if !language.is_empty() {
                ensure(LANGUAGES.contains(&language), "Unsupported language.")?;
            }
        }
    }
    if kind == "character" {
        if let Some(gender) = out.get("gender").and_then(Value::as_str) {
            if !gender.is_empty() {
                ensure(
                    matches!(gender, "female" | "male"),
                    "Native gender field: female, male, or empty; other identities can be described in the persona.",
                )?;
            }
        }
        if let Some(backchannel) = out.get("backchannel").and_then(Value::as_str) {
            if !backchannel.is_empty() {
                ensure(
                    matches!(backchannel, "low" | "mid" | "high"),
                    "Backchannels: low, mid, high, or empty.",
                )?;
            }
        }
    }
    Ok(Value::Object(out))
}

fn memory_body(input: &Value, partial: bool) -> Result<Value> {
    let mut base = clean("memory", input, partial)?;
    if let Some(content) = base.get("content").and_then(Value::as_str) {
        ensure(
            !content.contains("<|im_start|>")
                && !content.contains("<|im_end|>")
                && !content.contains("<|endoftext|>"),
            "Reserved model tokens are not allowed.",
        )?;
    }
    let memory = Memory::from_value(input)?.normalize()?;
    let meta = serde_json::to_value(&memory)?;
    let Some(meta) = meta.as_object() else {
        return fail("Invalid memory.");
    };
    let object = base.as_object_mut().expect("object");
    for key in ["kind", "importance", "confidence", "about", "visibility"] {
        if !partial || input.get(key).is_some() {
            if let Some(value) = meta.get(key) {
                object.insert(key.to_string(), value.clone());
            }
        }
    }
    for key in [
        "pinned",
        "source",
        "expiresAt",
        "strength",
        "validFrom",
        "validTo",
        "supersededBy",
        "links",
        "keywords",
        "cluster",
    ] {
        if input.get(key).is_some() {
            if let Some(value) = meta.get(key) {
                object.insert(key.to_string(), value.clone());
            }
        }
    }
    Ok(base)
}

fn parse_body(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|_| Value::Object(Map::new()))
}

fn row_value(id: String, kind: String, rev: i64, updated: i64, body: String) -> Value {
    let mut out = Map::new();
    out.insert("id".to_string(), Value::from(id));
    out.insert("kind".to_string(), Value::from(kind));
    out.insert("rev".to_string(), Value::from(rev));
    out.insert("updated".to_string(), Value::from(updated));
    if let Value::Object(body) = parse_body(&body) {
        for (key, value) in body {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn default_prefs() -> Value {
    json!({
        "character": null,
        "voice": null,
        "mode": "manual",
        "stable": {},
        "adaptive": {},
        "adaptiveMeta": {},
        "autoMemory": false,
        "callMemory": true,
        "confirmMemory": true,
        "memoryLimit": 8,
        "memoryChars": 900,
        "mood": null,
        "bond": {"sessions": 0, "seconds": 0, "familiarity": 0, "lastAt": null}
    })
}

fn merge_object(base: &mut Value, patch: &Value) {
    if let (Some(base), Some(patch)) = (base.as_object_mut(), patch.as_object()) {
        for (key, value) in patch {
            base.insert(key.clone(), value.clone());
        }
    }
}

fn emit_conn(conn: &Connection, event_type: &str, payload: &Value) -> Result<(i64, String)> {
    let id = format!("evt_{}", Uuid::new_v4().simple());
    let scope = payload.get("scope").and_then(Value::as_str);
    conn.execute(
        "INSERT INTO brain_event(id,type,at,scope,payload) VALUES (?,?,?,?,?)",
        params![id, event_type, now(), scope, payload.to_string()],
    )?;
    let seq = conn.last_insert_rowid();
    if seq % 512 == 0 {
        conn.execute("DELETE FROM brain_event WHERE seq<=?", params![seq - 5000])?;
    }
    Ok((seq, id))
}

fn get_conn(conn: &Connection, scope: &str, kind: &str, id: &str) -> Result<Value> {
    ensure(KINDS.contains(&kind), "Unknown profile kind.")?;
    let row = conn
        .query_row(
            "SELECT id,kind,rev,updated,body FROM items WHERE scope=? AND kind=? AND id=?",
            params![scope, kind, id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    match row {
        Some((id, kind, rev, updated, body)) => Ok(row_value(id, kind, rev, updated, body)),
        None => fail("Profile not found or access denied."),
    }
}

fn list_conn(
    conn: &Connection,
    scope: &str,
    kind: &str,
    offset: usize,
    limit: usize,
    query: &str,
    category: &str,
) -> Result<Vec<Value>> {
    ensure(KINDS.contains(&kind), "Unknown profile kind.")?;
    if kind == "memoryCandidate" {
        conn.execute(
            "DELETE FROM items WHERE scope=? AND kind='memoryCandidate' AND updated<?",
            params![scope, now() - 86_400_000],
        )?;
    }
    let mut statement = conn.prepare(
        "SELECT id,kind,rev,updated,body FROM items WHERE scope=? AND kind=? ORDER BY updated DESC,id LIMIT 1000",
    )?;
    let rows = statement.query_map(params![scope, kind], |row| {
        Ok(row_value(
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    let query = query.to_lowercase();
    let mut out = Vec::new();
    for row in rows {
        let row = row?;
        if !query.is_empty() && !row.to_string().to_lowercase().contains(&query) {
            continue;
        }
        if !category.is_empty() && row.get("category").and_then(Value::as_str) != Some(category) {
            continue;
        }
        out.push(row);
    }
    Ok(out.into_iter().skip(offset).take(limit).collect())
}

fn prefs_conn(conn: &Connection, scope: &str) -> Result<Value> {
    let stored = conn
        .query_row(
            "SELECT body FROM prefs WHERE scope=?",
            params![scope],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let mut prefs = default_prefs();
    if let Some(stored) = stored {
        merge_object(&mut prefs, &parse_body(&stored));
    }
    if let Some(user) = account_of(scope) {
        let has_call_memory = prefs.get("callMemory").is_some();
        if !has_call_memory {
            if let Some(prefs) = prefs.as_object_mut() {
                // v0.48 defaults automatic call memory on for every guest scope.
                prefs.insert("callMemory".to_string(), Value::from(true));
            }
        }
        let account = conn
            .query_row(
                "SELECT bond,banter FROM account_bonds WHERE user_id=?",
                params![user],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        if let Some((bond, banter)) = account {
            if let Some(prefs) = prefs.as_object_mut() {
                prefs.insert("bond".to_string(), parse_body(&bond));
                prefs.insert("banter".to_string(), Value::from(banter != 0));
            }
        }
    }
    Ok(prefs)
}

/// Whether automatic call memory is enabled for a scope.
pub fn call_memory_on(prefs: &Value) -> bool {
    prefs
        .get("callMemory")
        .or_else(|| prefs.get("autoMemory"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

fn changes_bond(patch: &Value) -> bool {
    patch.get("bond").is_some() || patch.get("banter").is_some()
}

fn write_prefs_conn(
    conn: &Connection,
    scope: &str,
    patch: &Value,
    previous: &Value,
) -> Result<Value> {
    let mut prefs = previous.clone();
    merge_object(&mut prefs, patch);
    if patch.get("autoMemory").is_some() && patch.get("callMemory").is_none() {
        if let Some(prefs) = prefs.as_object_mut() {
            prefs.insert(
                "callMemory".to_string(),
                Value::from(patch.get("autoMemory").and_then(Value::as_bool).unwrap_or(false)),
            );
        }
    }
    if patch.get("autoMemory") == Some(&Value::Bool(false)) {
        conn.execute(
            "DELETE FROM items WHERE scope=? AND kind='memoryCandidate'",
            params![scope],
        )?;
    }
    let mut local = prefs.clone();
    if let Some(user) = account_of(scope) {
        if let Some(local) = local.as_object_mut() {
            local.remove("bond");
            local.remove("banter");
        }
        if changes_bond(patch) {
            let bond: Bond = serde_json::from_value(
                prefs.get("bond").cloned().unwrap_or_else(|| json!({})),
            )?;
            let bond = brain::normalize_bond(&bond);
            let banter = prefs
                .get("banter")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if bond.sessions > 0 {
                if let Some(local) = local.as_object_mut() {
                    local.insert("lastVoiceAt".to_string(), Value::from(bond.last_at.unwrap_or(0)));
                }
            }
            if let Some(prefs) = prefs.as_object_mut() {
                prefs.insert("bond".to_string(), serde_json::to_value(&bond)?);
                prefs.insert("banter".to_string(), Value::from(banter));
            }
            conn.execute(
                "INSERT INTO account_bonds VALUES (?,?,?) ON CONFLICT(user_id) DO UPDATE SET bond=excluded.bond,banter=excluded.banter",
                params![user, serde_json::to_value(&bond)?.to_string(), if banter { 1 } else { 0 }],
            )?;
        }
    }
    conn.execute(
        "INSERT INTO prefs VALUES (?,?) ON CONFLICT(scope) DO UPDATE SET body=excluded.body",
        params![scope, local.to_string()],
    )?;
    Ok(prefs)
}

fn speaker_name(value: Option<&str>, user_id: &str) -> String {
    let label = value.unwrap_or("").trim();
    if label.is_empty()
        || label == user_id
        || label == format!("User {user_id}")
        || label.matches(char::is_numeric).count() >= 17
    {
        "Unknown speaker".to_string()
    } else {
        label.to_string()
    }
}

pub struct Store {
    connection: Connection,
}

impl Store {
    pub fn new(root: &Path) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        let connection = Connection::open(root.join("studio.sqlite"))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA foreign_keys=ON;
             PRAGMA busy_timeout=5000;
             CREATE TABLE IF NOT EXISTS items (id TEXT PRIMARY KEY, scope TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL, rev INTEGER NOT NULL, updated INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS items_scope ON items(scope,kind,updated);
             CREATE TABLE IF NOT EXISTS history (id TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE, rev INTEGER NOT NULL, body TEXT NOT NULL, updated INTEGER NOT NULL, PRIMARY KEY(id,rev));
             CREATE TABLE IF NOT EXISTS prefs (scope TEXT PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS personality_history (scope TEXT NOT NULL, id TEXT PRIMARY KEY, body TEXT NOT NULL, updated INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS globals (guild TEXT PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS observations (scope TEXT NOT NULL, fingerprint TEXT NOT NULL, body TEXT NOT NULL, updated INTEGER NOT NULL, PRIMARY KEY(scope,fingerprint));
             CREATE TABLE IF NOT EXISTS brain_event (seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, type TEXT NOT NULL, at INTEGER NOT NULL, scope TEXT, payload TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS brain_event_scope ON brain_event(scope,seq);
             CREATE TABLE IF NOT EXISTS account_bonds (user_id TEXT PRIMARY KEY, bond TEXT NOT NULL, banter INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS moderation_scores (guild_id TEXT NOT NULL, user_id TEXT NOT NULL, reset_key TEXT NOT NULL UNIQUE, points INTEGER NOT NULL CHECK(points BETWEEN 1 AND 1000000), last_hit INTEGER NOT NULL, PRIMARY KEY(guild_id,user_id));
             CREATE INDEX IF NOT EXISTS moderation_recent ON moderation_scores(guild_id,last_hit DESC,user_id);",
        )?;
        Ok(Self { connection })
    }

    fn tx<T>(&mut self, run: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let transaction = self.connection.transaction()?;
        let value = run(&transaction)?;
        transaction.commit()?;
        Ok(value)
    }

    pub fn close(self) {}

    pub fn emit(&self, event_type: &str, payload: &Value) -> Result<(i64, String)> {
        emit_conn(&self.connection, event_type, payload)
    }

    pub fn events_since(&self, seq: i64, limit: usize, scope: Option<&str>) -> Result<Vec<Value>> {
        let limit = limit.clamp(1, 1000) as i64;
        let mut statement = self.connection.prepare(
            "SELECT seq,id,type,at,payload FROM brain_event WHERE seq>? AND (scope=? OR scope IS NULL) ORDER BY seq LIMIT ?",
        )?;
        let rows = statement.query_map(params![seq, scope, limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, id, event_type, at, payload) = row?;
            let mut value = match parse_body(&payload) {
                Value::Object(object) => object,
                _ => Map::new(),
            };
            value.insert("seq".to_string(), Value::from(seq));
            value.insert("id".to_string(), Value::from(id));
            value.insert("type".to_string(), Value::from(event_type));
            value.insert("at".to_string(), Value::from(at));
            out.push(Value::Object(value));
        }
        Ok(out)
    }

    pub fn event_head(&self) -> Result<i64> {
        Ok(self
            .connection
            .query_row("SELECT COALESCE(MAX(seq),0) FROM brain_event", [], |row| {
                row.get(0)
            })?)
    }

    pub fn prefs(&self, scope: &str) -> Result<Value> {
        prefs_conn(&self.connection, scope)
    }

    pub fn set_prefs(&mut self, scope: &str, patch: &Value) -> Result<Value> {
        let previous = self.prefs(scope)?;
        if account_of(scope).is_some() && changes_bond(patch) {
            return self.tx(|transaction| write_prefs_conn(transaction, scope, patch, &previous));
        }
        write_prefs_conn(&self.connection, scope, patch, &previous)
    }

    pub fn get(&self, scope: &str, kind: &str, id: &str) -> Result<Value> {
        get_conn(&self.connection, scope, kind, id)
    }

    pub fn list(
        &self,
        scope: &str,
        kind: &str,
        offset: usize,
        limit: usize,
        query: &str,
        category: &str,
    ) -> Result<Vec<Value>> {
        list_conn(&self.connection, scope, kind, offset, limit, query, category)
    }

    pub fn create(&mut self, scope: &str, kind: &str, input: &Value, extra: &Value) -> Result<Value> {
        ensure(KINDS.contains(&kind), "Unknown profile kind.")?;
        let count: i64 = self.connection.query_row(
            "SELECT count(*) FROM items WHERE scope=? AND kind=?",
            params![scope, kind],
            |row| row.get(0),
        )?;
        let limit = if kind == "memory" { 1000 } else { 100 };
        ensure(count < limit, "Profile limit reached.")?;

        let body = if matches!(kind, "proposal" | "memoryCandidate") {
            extra.clone()
        } else if kind == "memory" {
            let mut body = memory_body(input, false)?;
            let object = body.as_object_mut().expect("memory object");
            let user = scope.split(':').nth(1).unwrap_or("");
            object.insert("by".to_string(), Value::from(user));
            merge_object(&mut body, extra);
            body
        } else {
            let mut body = clean(kind, input, false)?;
            merge_object(&mut body, extra);
            body
        };

        let id = Uuid::new_v4().to_string();
        let at = now();
        self.tx(|transaction| {
            transaction.execute(
                "INSERT INTO items VALUES (?,?,?,?,?,?)",
                params![id, scope, kind, body.to_string(), 1, at],
            )?;
            let (seq, event_id) = emit_conn(
                transaction,
                if kind == "memory" { "MemoryCreated" } else { "EntityCreated" },
                &json!({"scope": scope, "kind": kind, "id": id, "changed": body.as_object().map(|object| object.keys().cloned().collect::<Vec<_>>()).unwrap_or_default()}),
            )?;
            let _ = (seq, event_id);
            Ok(())
        })?;
        self.get(scope, kind, &id)
    }

    pub fn update(
        &mut self,
        scope: &str,
        kind: &str,
        id: &str,
        patch: &Value,
        expected: i64,
        extra: &Value,
    ) -> Result<Value> {
        let at = now();
        self.tx(|transaction| {
            let old = get_conn(transaction, scope, kind, id)?;
            ensure(
                old.get("rev").and_then(Value::as_i64) == Some(expected),
                "Profile changed; reopen the page.",
            )?;
            let mut body = old.as_object().cloned().unwrap_or_default();
            let previous_body = body.clone();
            // Keep the memory kind from the body; the column kind is only a
            // fallback for profiles that do not store one.
            for key in ["id", "rev", "updated"] {
                body.remove(key);
            }
            let mut previous = Value::Object(body.clone());
            let patch = if kind == "memory" {
                memory_body(patch, true)?
            } else {
                clean(kind, patch, true)?
            };
            merge_object(&mut previous, &patch);
            merge_object(&mut previous, extra);
            let next = previous;
            let next_body = next.as_object().cloned().unwrap_or_default();
            let next_body = Value::Object(next_body);
            if matches!(kind, "character" | "voice") {
                transaction.execute(
                    "INSERT INTO history VALUES (?,?,?,?)",
                    params![id, expected, Value::Object(previous_body).to_string(), old.get("updated").and_then(Value::as_i64).unwrap_or(0)],
                )?;
                transaction.execute(
                    "DELETE FROM history WHERE id=? AND rev<=?",
                    params![id, expected - 25],
                )?;
            }
            transaction.execute(
                "UPDATE items SET body=?,rev=rev+1,updated=? WHERE id=? AND scope=?",
                params![next_body.to_string(), at, id, scope],
            )?;
            let archived = kind == "memory"
                && (patch.get("validTo").and_then(Value::as_i64).unwrap_or(0) > 0
                    || patch.get("expiresAt").and_then(Value::as_i64).unwrap_or(0) > 0);
            emit_conn(
                transaction,
                if kind == "memory" {
                    if archived { "MemoryArchived" } else { "MemoryUpdated" }
                } else {
                    "EntityUpdated"
                },
                &json!({"scope": scope, "kind": kind, "id": id}),
            )?;
            Ok(())
        })?;
        self.get(scope, kind, id)
    }

    pub fn history(&self, scope: &str, kind: &str, id: &str) -> Result<Vec<Value>> {
        self.get(scope, kind, id)?;
        let mut statement = self
            .connection
            .prepare("SELECT rev,updated,body FROM history WHERE id=? ORDER BY rev DESC LIMIT 25")?;
        let rows = statement.query_map(params![id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (rev, updated, body) = row?;
            out.push(json!({"rev": rev, "updated": updated, "body": parse_body(&body)}));
        }
        Ok(out)
    }

    pub fn revert(&mut self, scope: &str, kind: &str, id: &str, rev: i64) -> Result<Value> {
        let current = self.get(scope, kind, id)?;
        let Some(entry) = self.history(scope, kind, id)?.into_iter().find(|entry| entry.get("rev").and_then(Value::as_i64) == Some(rev)) else {
            return fail("Version not available.");
        };
        let patch = entry.get("body").cloned().unwrap_or_else(|| json!({}));
        let expected = current.get("rev").and_then(Value::as_i64).unwrap_or(0);
        self.update(scope, kind, id, &patch, expected, &json!({}))
    }

    pub fn activate(&mut self, scope: &str, kind: &str, id: &str) -> Result<Value> {
        ensure(
            matches!(kind, "character" | "voice"),
            "Not an active profile type.",
        )?;
        self.get(scope, kind, id)?;
        self.set_prefs(scope, &json!({kind: id}))
    }

    pub fn duplicate(&mut self, scope: &str, kind: &str, id: &str) -> Result<Value> {
        let old = self.get(scope, kind, id)?;
        let name = old.get("name").and_then(Value::as_str).unwrap_or("");
        let name = format!("{} (copy)", name.chars().take(68).collect::<String>());
        let mut input = old.clone();
        if let Some(object) = input.as_object_mut() {
            object.insert("name".to_string(), Value::from(name));
            for key in ["id", "kind", "rev", "updated"] {
                object.remove(key);
            }
        }
        let extra = if kind == "voice" {
            json!({
                "reference": old.get("reference").cloned(),
                "quality": old.get("quality").cloned(),
                "native": old.get("native").cloned().unwrap_or_else(|| json!({})),
                "post": old.get("post").cloned().unwrap_or_else(|| json!({})),
                "consent": old.get("consent").cloned()
            })
        } else {
            json!({})
        };
        self.create(scope, kind, &input, &extra)
    }

    pub fn remove(&mut self, scope: &str, kind: &str, id: &str, expected: i64) -> Result<Value> {
        self.tx(|transaction| {
            let old = get_conn(transaction, scope, kind, id)?;
            ensure(
                old.get("rev").and_then(Value::as_i64) == Some(expected),
                "Profile changed; reopen the page.",
            )?;
            transaction.execute(
                "DELETE FROM items WHERE id=? AND scope=?",
                params![id, scope],
            )?;
            emit_conn(
                transaction,
                if kind == "memory" { "MemoryDeleted" } else { "EntityDeleted" },
                &json!({"scope": scope, "kind": kind, "id": id}),
            )?;
            let prefs = prefs_conn(transaction, scope)?;
            if prefs.get(kind).and_then(Value::as_str) == Some(id) {
                write_prefs_conn(transaction, scope, &json!({kind: null}), &prefs)?;
            }
            Ok(old)
        })
    }

    pub fn bootstrap(&mut self, scope: &str) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        if prefs.get("initialized").and_then(Value::as_bool).unwrap_or(false) {
            return Ok(prefs);
        }
        let profile = if let Some(id) = prefs.get("character").and_then(Value::as_str) {
            self.get(scope, "character", id)?
        } else if let Some(first) = self.list(scope, "character", 0, 1, "", "")?.into_iter().next() {
            first
        } else {
            self.create(
                scope,
                "character",
                &json!({"name": "Kiku", "description": "Warm, friendly, conversational and respectful.", "language": "en"}),
                &json!({}),
            )?
        };
        let profile_id = profile.get("id").and_then(Value::as_str).unwrap_or("");
        self.set_prefs(scope, &json!({"initialized": true, "character": profile_id}))
    }

    pub fn clear_all_memories(&mut self, scope: &str) -> Result<usize> {
        let removed = self.connection.execute(
            "DELETE FROM items WHERE scope=? AND kind='memory'",
            params![scope],
        )?;
        let candidates = self.connection.execute(
            "DELETE FROM items WHERE scope=? AND kind='memoryCandidate'",
            params![scope],
        )?;
        self.emit(
            "MemoryDeleted",
            &json!({"scope": scope, "kind": "memory", "reason": "all memories cleared"}),
        )?;
        Ok(removed + candidates)
    }

    pub fn clear_memory(&mut self, scope: &str, category: &str) -> Result<usize> {
        ensure(!category.is_empty(), "Select a category.")?;
        let rows = self.list(scope, "memory", 0, 1000, "", category)?;
        for row in &rows {
            if let Some(id) = row.get("id").and_then(Value::as_str) {
                self.connection.execute(
                    "DELETE FROM items WHERE id=? AND scope=?",
                    params![id, scope],
                )?;
            }
        }
        if !rows.is_empty() {
            self.emit(
                "MemoryDeleted",
                &json!({"scope": scope, "kind": "memory", "reason": "category cleared", "count": rows.len()}),
            )?;
        }
        Ok(rows.len())
    }

    /// Pin the v0.48 default for an existing guest without rewriting other prefs.
    pub fn pin_call_default(&mut self, scope: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE prefs SET body=json_set(body,'$.callMemory',json('true')) WHERE scope=? AND json_type(body,'$.callMemory') IS NULL AND json_type(body,'$.autoMemory')='false'",
            params![scope],
        )?;
        Ok(())
    }

    pub fn globals(&self, guild: &str) -> Result<Value> {
        Ok(self
            .connection
            .query_row(
                "SELECT body FROM globals WHERE guild=?",
                params![guild],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|body| parse_body(&body))
            .unwrap_or_else(|| json!({})))
    }

    pub fn set_global(&mut self, guild: &str, key: &str, value: Value) -> Result<Value> {
        let mut data = self.globals(guild)?;
        if let Some(object) = data.as_object_mut() {
            object.insert(key.to_string(), value);
        }
        self.connection.execute(
            "INSERT INTO globals VALUES (?,?) ON CONFLICT(guild) DO UPDATE SET body=excluded.body",
            params![guild, data.to_string()],
        )?;
        Ok(data)
    }

    pub fn identity(&self) -> Result<Value> {
        let prefs = self.prefs("@bot")?;
        let name = prefs
            .get("identity")
            .and_then(|identity| identity.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = if name.is_empty() { "Kiku" } else { &name.chars().take(60).collect::<String>() };
        let traits = prefs
            .get("stable")
            .and_then(|stable| stable.get("traits"))
            .or_else(|| prefs.get("adaptive").and_then(|adaptive| adaptive.get("traits")))
            .and_then(Value::as_str)
            .unwrap_or("");
        Ok(json!({
            "name": name,
            "traits": traits.chars().take(350).collect::<String>(),
            "mood": prefs.get("mood").and_then(|mood| mood.get("label")).cloned().unwrap_or(Value::Null)
        }))
    }

    pub fn set_identity(&mut self, name: &str) -> Result<Value> {
        let name = text(&Value::from(name), 60, true)?;
        let prefs = self.prefs("@bot")?;
        let identity = prefs.get("identity").cloned().unwrap_or_else(|| json!({}));
        let mut identity = identity;
        merge_object(&mut identity, &json!({"name": name}));
        self.set_prefs("@bot", &json!({"identity": identity}))?;
        self.identity()
    }
    fn memory_value(memory: &Memory) -> Result<Value> {
        let mut value = serde_json::to_value(memory)?;
        if let Some(object) = value.as_object_mut() {
            object.remove("id");
            object.remove("updated");
            object.remove("supersedes");
        }
        Ok(value)
    }

    fn memory_rows(&self, scope: &str) -> Result<Vec<Memory>> {
        Ok(self
            .list(scope, "memory", 0, 1000, "", "")?
            .iter()
            .filter_map(|value| Memory::from_value(value).ok())
            .filter_map(|memory| memory.normalize().ok())
            .collect())
    }

    /// Mem0-style write path: reconcile against neighbours, link the result.
    pub fn remember(&mut self, scope: &str, input: &Value, source: &str) -> Result<Value> {
        let mut body = input.clone();
        if body.get("source").is_none() {
            merge_object(&mut body, &json!({"source": source}));
        }
        let data = Memory::from_value(&memory_body(&body, false)?)?.normalize()?;
        let rows = self.list(scope, "memory", 0, 1000, "", "")?;
        let existing: Vec<Memory> = rows
            .iter()
            .filter_map(|value| Memory::from_value(value).ok())
            .filter_map(|memory| memory.normalize().ok())
            .collect();
        let decision = brain::reconcile(&existing, &data, now())?;
        match decision.action {
            brain::ReconcileAction::Noop => {
                if let Some(target) = decision.target {
                    Ok(json!({"state": "duplicate", "memory": Self::memory_value(&target)?}))
                } else {
                    Ok(json!({"state": "duplicate"}))
                }
            }
            brain::ReconcileAction::Merge => {
                let Some(target) = decision.target else {
                    return fail("Merge without a target.");
                };
                let row = self.get(scope, "memory", &target.id)?;
                let expected = row.get("rev").and_then(Value::as_i64).unwrap_or(0);
                let merged = brain::merge_into(&target, &data);
                let patch = Self::memory_value(&merged)?;
                let memory = self.update(scope, "memory", &target.id, &patch, expected, &json!({}))?;
                Ok(json!({"state": "merged", "memory": memory}))
            }
            brain::ReconcileAction::Supersede => {
                let target = decision.target;
                let links = brain::link_candidates(&existing, &data, 5, 0.28, now());
                let mut created_input = Self::memory_value(&data)?;
                merge_object(
                    &mut created_input,
                    &json!({"validFrom": now(), "links": links}),
                );
                let created = self.create(scope, "memory", &created_input, &json!({}))?;
                if let Some(target) = target {
                    let row = self.get(scope, "memory", &target.id)?;
                    let expected = row.get("rev").and_then(Value::as_i64).unwrap_or(0);
                    let new_id = created.get("id").and_then(Value::as_str).unwrap_or("");
                    let patch = brain::supersede_patch(&target, new_id, now());
                    self.update(scope, "memory", &target.id, &Value::Object(patch), expected, &json!({}))?;
                    Ok(json!({"state": "superseded", "memory": created, "replaced": target.id}))
                } else {
                    Ok(json!({"state": "created", "memory": created}))
                }
            }
            brain::ReconcileAction::Add => {
                let links = brain::link_candidates(&existing, &data, 5, 0.28, now());
                let mut created_input = Self::memory_value(&data)?;
                merge_object(
                    &mut created_input,
                    &json!({"validFrom": now(), "links": links}),
                );
                let created = self.create(scope, "memory", &created_input, &json!({}))?;
                Ok(json!({"state": "created", "memory": created}))
            }
        }
    }

    pub fn retrieve(
        &mut self,
        scope: &str,
        query: &str,
        category: &str,
        kind: &str,
        about: &str,
        visibility: &str,
        limit: usize,
        touch: bool,
    ) -> Result<Vec<Value>> {
        let at = now();
        let mut rows = self.list(scope, "memory", 0, 1000, "", "")?;
        rows.retain(|row| {
            (category.is_empty() || row.get("category").and_then(Value::as_str) == Some(category))
                && (kind.is_empty() || row.get("kind").and_then(Value::as_str) == Some(kind))
                && (about.is_empty() || row.get("about").and_then(Value::as_str) == Some(about))
                && (visibility.is_empty()
                    || row.get("visibility").and_then(Value::as_str).unwrap_or("private") == visibility)
        });
        let memories: Vec<Memory> = rows
            .iter()
            .filter_map(|value| Memory::from_value(value).ok())
            .filter_map(|memory| memory.normalize().ok())
            .collect();
        let mut ranked = brain::rank_memories(&memories, query, at, limit).ranked;
        if touch && !ranked.is_empty() {
            for memory in &mut ranked {
                let reinforcement = brain::reinforce(memory, at);
                memory.strength = reinforcement.strength;
                memory.use_count = reinforcement.use_count;
                memory.last_used = reinforcement.last_used;
                memory.last_reinforced = reinforcement.last_reinforced;
                let row = self.get(scope, "memory", &memory.id)?;
                let mut body = row.as_object().cloned().unwrap_or_default();
                for key in ["id", "rev", "updated"] {
                    body.remove(key);
                }
                body.insert("strength".to_string(), Value::from(reinforcement.strength));
                body.insert("useCount".to_string(), Value::from(reinforcement.use_count));
                body.insert("lastUsed".to_string(), Value::from(reinforcement.last_used));
                body.insert("lastReinforced".to_string(), Value::from(reinforcement.last_reinforced));
                self.connection.execute(
                    "UPDATE items SET body=? WHERE id=? AND scope=?",
                    params![Value::Object(body).to_string(), memory.id, scope],
                )?;
            }
            self.emit(
                "MemoryRetrieved",
                &json!({"scope": scope, "ids": ranked.iter().map(|m| m.id.clone()).collect::<Vec<_>>(), "count": ranked.len(), "query": query, "category": category}),
            )?;
        }
        ranked
            .iter()
            .map(Self::memory_value)
            .collect::<Result<Vec<_>>>()
    }

    pub fn memory_briefing(
        &mut self,
        scope: &str,
        query: &str,
        category: &str,
        kind: &str,
        about: &str,
        visibility: &str,
        language: &str,
        limit: Option<usize>,
        max_chars: Option<usize>,
        touch: bool,
    ) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        let configured = prefs.get("memoryLimit").and_then(Value::as_u64).unwrap_or(8);
        let count = limit.unwrap_or(configured as usize).clamp(1, 20);
        let rows = self.retrieve(scope, query, category, kind, about, visibility, count, touch)?;
        let memories: Vec<Memory> = rows
            .iter()
            .filter_map(|value| Memory::from_value(value).ok())
            .filter_map(|memory| memory.normalize().ok())
            .collect();
        let all = self.memory_rows(scope)?;
        let core = brain::core_memories(&all, 4, now());
        let chars = max_chars
            .or_else(|| prefs.get("memoryChars").and_then(Value::as_u64).map(|value| value as usize))
            .unwrap_or(900)
            .clamp(200, 1600);
        let text = brain::memory_brief(&memories, language, count, chars, &core);
        Ok(json!({
            "text": text,
            "ids": memories.iter().map(|memory| memory.id.clone()).collect::<Vec<_>>(),
            "coreIds": core.iter().map(|memory| memory.id.clone()).collect::<Vec<_>>(),
            "rows": rows,
            "core": core.iter().map(Self::memory_value).collect::<Result<Vec<_>>>()?
        }))
    }

    pub fn memory_stats(&self, scope: &str) -> Result<Value> {
        let rows = self.memory_rows(scope)?;
        let at = now();
        let mut categories: Map<String, Value> = Map::new();
        let mut kinds: Map<String, Value> = Map::new();
        let mut visibility: Map<String, Value> = Map::new();
        visibility.insert("private".to_string(), Value::from(0));
        visibility.insert("group".to_string(), Value::from(0));
        let mut pinned = 0;
        let mut importance = 0.0;
        let mut strength = 0.0;
        let mut retrievability = 0.0;
        let mut linked = 0;
        let mut superseded = 0;
        let mut expired = 0;
        let mut insights = 0;
        for row in &rows {
            let category = if row.category.is_empty() { "general" } else { &row.category };
            let count = categories.get(category).and_then(Value::as_i64).unwrap_or(0) + 1;
            categories.insert(category.to_string(), Value::from(count));
            let kind = if row.kind.is_empty() { "fact" } else { &row.kind };
            let count = kinds.get(kind).and_then(Value::as_i64).unwrap_or(0) + 1;
            kinds.insert(kind.to_string(), Value::from(count));
            if row.pinned {
                pinned += 1;
            }
            if row.superseded_by.is_some() {
                superseded += 1;
            }
            if row.expires_at.is_some_and(|value| value <= at) {
                expired += 1;
            }
            if row.kind == "insight" {
                insights += 1;
            }
            if !row.links.is_empty() {
                linked += 1;
            }
            importance += row.importance;
            strength += if row.strength > 0.0 { row.strength } else { brain::base_strength(row) };
            retrievability += brain::retrievability(row, at);
            let key = if row.visibility == "group" { "group" } else { "private" };
            let count = visibility.get(key).and_then(Value::as_i64).unwrap_or(0) + 1;
            visibility.insert(key.to_string(), Value::from(count));
        }
        let total = rows.len();
        let active = total.saturating_sub(superseded + expired) as i64;
        Ok(json!({
            "total": total,
            "active": active.max(0),
            "pinned": pinned,
            "kinds": kinds,
            "categories": categories,
            "visibility": visibility,
            "linked": linked,
            "superseded": superseded,
            "expired": expired,
            "insights": insights,
            "averageImportance": if total == 0 { 0.0 } else { (importance / total as f64 * 10.0).round() / 10.0 },
            "averageStrength": if total == 0 { 0.0 } else { (strength / total as f64 * 10.0).round() / 10.0 },
            "averageRetrievability": if total == 0 { 0.0 } else { (retrievability / total as f64 * 100.0).round() / 100.0 },
            "candidates": self.list(scope, "memoryCandidate", 0, 100, "", "")?.len()
        }))
    }

    pub fn reflect(&mut self, scope: &str, min_cluster: usize, max_insights: usize, language: &str) -> Result<Value> {
        let rows = self.memory_rows(scope)?;
        let reflection = brain::reflect(&rows, now(), min_cluster, max_insights, language);
        let pending: Vec<String> = self
            .list(scope, "memoryCandidate", 0, 100, "", "")?
            .iter()
            .filter_map(|row| row.get("candidate").and_then(|candidate| candidate.get("cluster")).and_then(Value::as_str).map(str::to_string))
            .collect();
        let mut created = 0;
        for candidate in &reflection.candidates {
            if pending.contains(&candidate.cluster) {
                continue;
            }
            let candidate = Self::memory_value(candidate)?;
            self.create(
                scope,
                "memoryCandidate",
                &json!({}),
                &json!({"candidate": candidate, "important": true}),
            )?;
            created += 1;
        }
        Ok(json!({"clusters": reflection.clusters, "candidates": reflection.candidates.len(), "created": created}))
    }

    pub fn consolidate(&mut self, scope: &str, language: &str) -> Result<Value> {
        let mut rows = self.list(scope, "memory", 0, 1000, "", "")?;
        rows.sort_by_key(|row| row.get("updated").and_then(Value::as_i64).unwrap_or(0));
        let mut kept: Vec<Value> = Vec::new();
        let mut merged = 0;
        for row in rows {
            let row_memory = Memory::from_value(&row)?.normalize()?;
            if row_memory.superseded_by.is_some()
                || row_memory.expires_at.is_some_and(|value| value <= now())
            {
                continue;
            }
            let target = kept.iter().find(|candidate| {
                Memory::from_value(candidate)
                    .ok()
                    .is_some_and(|candidate| brain::should_merge(&candidate, &row_memory))
            });
            let Some(target) = target else {
                kept.push(row);
                continue;
            };
            let target_id = target.get("id").and_then(Value::as_str).unwrap_or("");
            let target_rev = target.get("rev").and_then(Value::as_i64).unwrap_or(0);
            let merged_memory = brain::merge_into(&Memory::from_value(target)?.normalize()?, &row_memory);
            let patch = Self::memory_value(&merged_memory)?;
            self.update(scope, "memory", target_id, &patch, target_rev, &json!({}))?;
            let row_id = row.get("id").and_then(Value::as_str).unwrap_or("");
            let row_rev = row.get("rev").and_then(Value::as_i64).unwrap_or(0);
            self.remove(scope, "memory", row_id, row_rev)?;
            merged += 1;
        }
        let insight = self.reflect(scope, 3, 4, language)?;
        let all = self.memory_rows(scope)?;
        let weak: Vec<Value> = brain::eviction_candidates(&all, 8, now())
            .iter()
            .map(|candidate| {
                json!({
                    "id": candidate.memory.id,
                    "content": candidate.memory.content,
                    "category": candidate.memory.category,
                    "heat": candidate.heat,
                    "importance": candidate.memory.importance,
                    "lastUsed": candidate.memory.last_used
                })
            })
            .collect();
        Ok(json!({
            "merged": merged,
            "insights": insight.get("created").cloned().unwrap_or(Value::from(0)),
            "clusters": insight.get("clusters").cloned().unwrap_or(Value::from(0)),
            "weak": weak
        }))
    }

    pub fn forget_memory(&mut self, scope: &str, id: &str) -> Result<Value> {
        let row = self.get(scope, "memory", id)?;
        let rev = row.get("rev").and_then(Value::as_i64).unwrap_or(0);
        self.update(scope, "memory", id, &json!({"expiresAt": now(), "validTo": now()}), rev, &json!({}))
    }

    pub fn pin_memory(&mut self, scope: &str, id: &str, pinned: bool) -> Result<Value> {
        let row = self.get(scope, "memory", id)?;
        let rev = row.get("rev").and_then(Value::as_i64).unwrap_or(0);
        self.update(scope, "memory", id, &json!({"pinned": pinned}), rev, &json!({}))
    }

    pub fn offer_memory(&mut self, scope: &str, input: &Value, important: bool) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        if !prefs.get("autoMemory").and_then(Value::as_bool).unwrap_or(false) {
            return Ok(json!({"state": "disabled"}));
        }
        let data = memory_body(input, false)?;
        let data_memory = Memory::from_value(&data)?.normalize()?;
        let existing = self.list(scope, "memory", 0, 1000, "", "")?;
        if existing.iter().filter_map(|row| Memory::from_value(row).ok()).any(|row| brain::should_merge(&row, &data_memory)) {
            return Ok(json!({"state": "duplicate"}));
        }
        let confirm = prefs.get("confirmMemory").and_then(Value::as_bool).unwrap_or(true);
        if !confirm && !important {
            let saved = self.remember(scope, &data, "automatic")?;
            return Ok(json!({"state": "saved", "memory": saved.get("memory").cloned().unwrap_or(Value::Null)}));
        }
        self.connection.execute(
            "DELETE FROM items WHERE scope=? AND kind='memoryCandidate' AND updated<?",
            params![scope, now() - 86_400_000],
        )?;
        let candidate = self.create(
            scope,
            "memoryCandidate",
            &json!({}),
            &json!({"candidate": data, "important": important}),
        )?;
        Ok(json!({"state": "pending", "candidate": candidate}))
    }

    pub fn collect_memory(&mut self, scope: &str, input: &Value, confirmed: bool, important: bool) -> Result<Option<Value>> {
        let prefs = self.prefs(scope)?;
        if !prefs.get("autoMemory").and_then(Value::as_bool).unwrap_or(false) {
            return Ok(None);
        }
        let confirm = prefs.get("confirmMemory").and_then(Value::as_bool).unwrap_or(true);
        if (confirm || important) && !confirmed {
            return Ok(None);
        }
        let saved = self.remember(scope, input, "automatic")?;
        Ok(saved.get("memory").cloned())
    }

    pub fn resolve_memory(&mut self, scope: &str, id: &str, approve: bool) -> Result<Option<Value>> {
        let candidate = self.get(scope, "memoryCandidate", id)?;
        let updated = candidate.get("updated").and_then(Value::as_i64).unwrap_or(0);
        ensure(updated >= now() - 86_400_000, "Memory proposal expired.")?;
        let mut result = None;
        if approve {
            ensure(
                self.prefs(scope)?.get("autoMemory").and_then(Value::as_bool).unwrap_or(false),
                "Automatic memory is disabled.",
            )?;
            let body = candidate.get("candidate").cloned().unwrap_or_else(|| json!({}));
            let source = body.get("source").and_then(Value::as_str).unwrap_or("candidate");
            let saved = self.remember(scope, &body, source)?;
            result = saved.get("memory").cloned();
        }
        self.connection.execute(
            "DELETE FROM items WHERE scope=? AND id=?",
            params![scope, id],
        )?;
        self.emit(
            "EntityDeleted",
            &json!({"scope": scope, "kind": "memoryCandidate", "id": id, "changed": if approve { vec!["approved"] } else { vec!["rejected"] }}),
        )?;
        Ok(result)
    }

    pub fn expire_memories(&mut self, scope: &str) -> Result<usize> {
        let at = now();
        let rows = self.memory_rows(scope)?;
        let mut removed = 0;
        for row in rows {
            if row.expires_at.is_some_and(|value| value <= at) {
                self.connection.execute(
                    "DELETE FROM items WHERE id=? AND scope=?",
                    params![row.id, scope],
                )?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub fn has_brain_people(&self) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='people'",
                [],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn profile_revoked(&self, scope: &str, user_id: &str) -> Result<bool> {
        if !self.has_brain_people()? {
            return Ok(false);
        }
        Ok(self
            .connection
            .query_row(
                "SELECT 1 FROM people WHERE scope=? AND user_id=? AND allowed=0",
                params![scope, user_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn note_person(&mut self, scope: &str, user_id: &str, name: &str, transcript: Option<&str>) -> Result<Value> {
        ensure(
            !scope.is_empty() && scope.len() <= 64,
            "Invalid scope.",
        )?;
        let uid: String = user_id.trim().chars().take(40).collect();
        ensure(!uid.is_empty(), "A Discord user id is required.")?;
        let label = {
            let name = name.trim().chars().take(80).collect::<String>();
            if name.is_empty() { format!("User {uid}") } else { name }
        };
        let said = transcript.map(|text| {
            let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
            collapsed.chars().take(500).collect::<String>()
        });
        self.tx(|transaction| {
            let existing = transaction
                .query_row(
                    "SELECT id,kind,rev,updated,body FROM items WHERE scope=? AND kind='person' AND json_valid(body) AND json_extract(body,'$.userId')=? ORDER BY updated DESC LIMIT 1",
                    params![scope, uid],
                    |row| {
                        Ok(row_value(
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, i64>(3)?,
                            row.get::<_, String>(4)?,
                        ))
                    },
                )
                .optional()?;
            let at = now();
            let Some(row) = existing else {
                let id = Uuid::new_v4().to_string();
                let body = json!({
                    "userId": uid,
                    "name": label,
                    "transcript": said.clone().unwrap_or_default(),
                    "lastTranscript": said.clone().unwrap_or_default(),
                    "seen": 1,
                    "firstSeen": at,
                    "lastSeen": at
                });
                transaction.execute(
                    "INSERT INTO items VALUES (?,?,?,?,?,?)",
                    params![id, scope, "person", body.to_string(), 1, at],
                )?;
                let person = get_conn(transaction, scope, "person", &id)?;
                let event = emit_conn(
                    transaction,
                    "PersonSeen",
                    &json!({"scope": scope, "personId": id, "userId": uid, "label": person.get("name"), "name": person.get("name"), "transcript": said.as_ref().map(|text| text.chars().take(160).collect::<String>())}),
                )?;
                return Ok(json!({"person": person, "event": {"seq": event.0, "id": event.1}, "repeated": false}));
            };
            if let Some(said) = &said {
                if row.get("lastTranscript").and_then(Value::as_str) == Some(said.as_str()) {
                    return Ok(json!({"person": row, "event": null, "repeated": true}));
                }
            }
            let mut body = row.as_object().cloned().unwrap_or_default();
            for key in ["id", "kind", "rev", "updated"] {
                body.remove(key);
            }
            body.insert("name".to_string(), Value::from(label));
            body.insert("seen".to_string(), Value::from(row.get("seen").and_then(Value::as_i64).unwrap_or(1) + 1));
            body.insert("lastSeen".to_string(), Value::from(at));
            if let Some(said) = &said {
                body.insert("transcript".to_string(), Value::from(said.clone()));
                body.insert("lastTranscript".to_string(), Value::from(said.clone()));
            }
            let id = row.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            transaction.execute(
                "UPDATE items SET body=?,rev=rev+1,updated=? WHERE id=? AND scope=?",
                params![Value::Object(body).to_string(), at, id, scope],
            )?;
            let person = get_conn(transaction, scope, "person", &id)?;
            let event = emit_conn(
                transaction,
                "PersonSeen",
                &json!({"scope": scope, "personId": id, "userId": uid, "label": person.get("name"), "name": person.get("name"), "transcript": said.as_ref().map(|text| text.chars().take(160).collect::<String>())}),
            )?;
            Ok(json!({"person": person, "event": {"seq": event.0, "id": event.1}, "repeated": false}))
        })
    }

    pub fn ensure_call_profile(&mut self, guild_id: &str, user_id: &str, name: &str) -> Result<bool> {
        if !is_digits(guild_id, 17, 20) || !is_digits(user_id, 17, 20) {
            return Ok(false);
        }
        let scope = format!("{guild_id}:{user_id}");
        if self.profile_revoked(&scope, user_id)? {
            return Ok(false);
        }
        if self
            .connection
            .query_row(
                "SELECT 1 FROM items WHERE scope=? AND kind='person' AND json_valid(body) AND json_extract(body,'$.userId')=? LIMIT 1",
                params![scope, user_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Ok(false);
        }
        self.note_person(&scope, user_id, name, None)?;
        Ok(true)
    }

    pub fn call_profiles(&self, scope: &str) -> Result<Vec<Value>> {
        if !is_digits(scope.split(':').next().unwrap_or(""), 17, 20)
            || !is_digits(scope.split(':').nth(1).unwrap_or(""), 17, 20)
        {
            return Ok(Vec::new());
        }
        let guild = scope.split(':').next().unwrap_or("");
        let mut statement = self.connection.prepare(
            "SELECT scope,body FROM items WHERE scope GLOB ? AND kind='person' AND json_valid(body) ORDER BY updated DESC",
        )?;
        let rows = statement.query_map(params![format!("{guild}:*")], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut people: Vec<Value> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for row in rows {
            let (row_scope, body) = row?;
            let body = parse_body(&body);
            let Some(user_id) = body.get("userId").and_then(Value::as_str) else {
                continue;
            };
            let Some(name) = body.get("name").and_then(Value::as_str) else {
                continue;
            };
            if !is_digits(user_id, 17, 20)
                || row_scope != format!("{guild}:{user_id}")
                || name.trim().is_empty()
                || seen.contains(user_id)
            {
                continue;
            }
            if self.profile_revoked(&row_scope, user_id)? {
                continue;
            }
            seen.insert(user_id.to_string());
            people.push(json!({"userId": user_id, "name": name.chars().take(80).collect::<String>()}));
        }
        Ok(people)
    }

    pub fn friendship(&self, guild_id: &str, user_id: &str) -> Result<Value> {
        let prefs = self.prefs(&format!("{guild_id}:{user_id}"))?;
        let bond: Bond = serde_json::from_value(prefs.get("bond").cloned().unwrap_or_else(|| json!({})))?;
        let score = brain::bond_after_idle(&bond, now()).familiarity;
        Ok(json!({"score": score, "banter": prefs.get("banter").and_then(Value::as_bool).unwrap_or(true)}))
    }

    pub fn friendships(&self, guild_id: &str) -> Result<Vec<Value>> {
        ensure(is_digits(guild_id, 1, 20), "Open Studio in a server.")?;
        let prefix = format!("{guild_id}:");
        let mut statement = self.connection.prepare(
            "SELECT scope,body,updated FROM items WHERE scope GLOB ? AND kind='person' AND json_valid(body)",
        )?;
        let rows = statement.query_map(params![format!("{prefix}*")], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
        })?;
        struct Speaker { name: Option<String>, seen: i64 }
        let mut speakers: std::collections::HashMap<String, Speaker> = std::collections::HashMap::new();
        for row in rows {
            let (scope, body, updated) = row?;
            let body = parse_body(&body);
            let user = scope.strip_prefix(&prefix).unwrap_or("");
            if !is_digits(user, 1, 20) {
                continue;
            }
            let entry = speakers.entry(user.to_string()).or_insert(Speaker { name: None, seen: 0 });
            if updated >= entry.seen {
                entry.seen = updated;
                entry.name = body.get("name").and_then(Value::as_str).map(str::to_string);
            }
        }
        let mut out: Vec<Value> = Vec::new();
        for (user, speaker) in speakers {
            let prefs = prefs_conn(&self.connection, &format!("{prefix}{user}"))?;
            let bond: Bond = serde_json::from_value(prefs.get("bond").cloned().unwrap_or_else(|| json!({})))?;
            let bond = brain::bond_after_idle(&bond, now());
            let banter = prefs.get("banter").and_then(Value::as_bool).unwrap_or(true);
            out.push(json!({
                "name": speaker_name(speaker.name.as_deref(), &user),
                "score": bond.familiarity,
                "level": brain::familiarity_label(bond.familiarity, "en"),
                "sessions": bond.sessions,
                "seconds": bond.seconds,
                "banter": banter
            }));
        }
        out.sort_by(|a, b| {
            b.get("score").and_then(Value::as_f64).unwrap_or(0.0)
                .partial_cmp(&a.get("score").and_then(Value::as_f64).unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        out.truncate(50);
        Ok(out)
    }

    pub fn record_session(&mut self, scope: &str, seconds: i64) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        let bond: Bond = serde_json::from_value(prefs.get("bond").cloned().unwrap_or_else(|| json!({})))?;
        let next = brain::bond_after_session(&bond, seconds, now());
        self.set_prefs(scope, &json!({"bond": serde_json::to_value(next)?}))
    }

    pub fn set_mood(&mut self, scope: &str, mood: Option<Value>) -> Result<Value> {
        let Some(mood) = mood else {
            self.set_prefs(scope, &json!({"mood": null}))?;
            return Ok(Value::Null);
        };
        ensure(mood.is_object(), "Invalid mood.")?;
        let label = text(&mood.get("label").cloned().unwrap_or(Value::Null), 40, true)?;
        let note = text(&mood.get("note").cloned().unwrap_or_else(|| json!("")), 200, false)?;
        let energy = value_between(&mood, "energy", 50.0)?;
        let warmth = value_between(&mood, "warmth", 50.0)?;
        let next = json!({"label": label, "note": note, "energy": energy.round(), "warmth": warmth.round(), "updated": now()});
        self.set_prefs(scope, &json!({"mood": next}))?;
        Ok(next)
    }

    pub fn personality(&mut self, scope: &str, patch: &Value) -> Result<Value> {
        self.tx(|transaction| {
            let prefs = prefs_conn(transaction, scope)?;
            let at = now();
            transaction.execute(
                "INSERT INTO personality_history VALUES (?,?,?,?)",
                params![scope, Uuid::new_v4().to_string(), json!({"mode": prefs.get("mode"), "stable": prefs.get("stable"), "adaptive": prefs.get("adaptive")}).to_string(), at],
            )?;
            transaction.execute(
                "DELETE FROM personality_history WHERE scope=? AND id NOT IN (SELECT id FROM personality_history WHERE scope=? ORDER BY updated DESC,rowid DESC LIMIT 25)",
                params![scope, scope],
            )?;
            if patch.get("mode").and_then(Value::as_str) == Some("manual") {
                transaction.execute("DELETE FROM items WHERE scope=? AND kind='proposal'", params![scope])?;
                transaction.execute("DELETE FROM observations WHERE scope=?", params![scope])?;
            }
            let mut next = patch.clone();
            if let Some(stable) = patch.get("stable") {
                let mut merged = prefs.get("stable").cloned().unwrap_or_else(|| json!({}));
                merge_object(&mut merged, &clean("personality", stable, true)?);
                merge_object(&mut next, &json!({"stable": merged}));
            }
            write_prefs_conn(transaction, scope, &next, &prefs)
        })
    }

    pub fn personality_history(&self, scope: &str) -> Result<Vec<Value>> {
        let mut statement = self.connection.prepare(
            "SELECT id,body,updated FROM personality_history WHERE scope=? ORDER BY updated DESC,rowid DESC LIMIT 25",
        )?;
        let rows = statement.query_map(params![scope], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, body, updated) = row?;
            out.push(json!({"id": id, "body": parse_body(&body), "updated": updated}));
        }
        Ok(out)
    }

    pub fn revert_personality(&mut self, scope: &str, id: &str) -> Result<Value> {
        let Some(entry) = self.personality_history(scope)?.into_iter().find(|entry| entry.get("id").and_then(Value::as_str) == Some(id)) else {
            return fail("History not found.");
        };
        let body = entry.get("body").cloned().unwrap_or_else(|| json!({}));
        self.tx(|transaction| {
            let prefs = prefs_conn(transaction, scope)?;
            transaction.execute(
                "INSERT INTO personality_history VALUES (?,?,?,?)",
                params![scope, Uuid::new_v4().to_string(), json!({"mode": prefs.get("mode"), "stable": prefs.get("stable"), "adaptive": prefs.get("adaptive")}).to_string(), now()],
            )?;
            write_prefs_conn(transaction, scope, &body, &prefs)
        })
    }

    pub fn propose(&mut self, scope: &str, patch: &Value, reason: &str) -> Result<Option<Value>> {
        let prefs = self.prefs(scope)?;
        if prefs.get("mode").and_then(Value::as_str) == Some("manual") {
            return Ok(None);
        }
        let changes = clean("personality", patch, true)?;
        ensure(
            changes.as_object().is_some_and(|object| !object.is_empty()),
            "No changes proposed.",
        )?;
        let reason = text(&Value::from(reason), 500, true)?;
        let proposal = self.create(
            scope,
            "proposal",
            &json!({}),
            &json!({"changes": changes, "reason": reason}),
        )?;
        Ok(Some(proposal))
    }

    pub fn resolve_proposal(&mut self, scope: &str, id: &str, approve: bool) -> Result<Value> {
        self.tx(|transaction| {
            let proposal = get_conn(transaction, scope, "proposal", id)?;
            let prefs = prefs_conn(transaction, scope)?;
            if approve {
                ensure(
                    prefs.get("mode").and_then(Value::as_str) != Some("manual"),
                    "Adaptation is disabled.",
                )?;
                transaction.execute(
                    "INSERT INTO personality_history VALUES (?,?,?,?)",
                    params![scope, Uuid::new_v4().to_string(), json!({"mode": prefs.get("mode"), "stable": prefs.get("stable"), "adaptive": prefs.get("adaptive")}).to_string(), now()],
                )?;
                let mut adaptive = prefs.get("adaptive").cloned().unwrap_or_else(|| json!({}));
                let changes = proposal.get("changes").cloned().unwrap_or_else(|| json!({}));
                merge_object(&mut adaptive, &changes);
                write_prefs_conn(transaction, scope, &json!({"adaptive": adaptive}), &prefs)?;
            }
            transaction.execute("DELETE FROM items WHERE id=? AND scope=?", params![id, scope])?;
            prefs_conn(transaction, scope)
        })
    }

    pub fn set_learned_trait(&mut self, scope: &str, key: &str, value: &str, confidence: f64) -> Result<Value> {
        ensure(
            field_specs("personality").iter().any(|(name, _)| *name == key),
            "Unknown personality trait.",
        )?;
        let prefs = self.prefs(scope)?;
        let mut adaptive = prefs.get("adaptive").cloned().unwrap_or_else(|| json!({}));
        let mut meta = prefs.get("adaptiveMeta").cloned().unwrap_or_else(|| json!({}));
        let next = value.trim().chars().take(400).collect::<String>();
        if next.is_empty() {
            if let Some(adaptive) = adaptive.as_object_mut() { adaptive.remove(key); }
            if let Some(meta) = meta.as_object_mut() { meta.remove(key); }
        } else {
            merge_object(&mut adaptive, &json!({key: next}));
            merge_object(&mut meta, &json!({key: {"confidence": confidence.clamp(0.0, 1.0), "updated": now()}}));
        }
        self.personality(scope, &json!({"adaptive": adaptive, "adaptiveMeta": meta}))
    }

    pub fn personality_preset(&mut self, scope: &str, name: &str) -> Result<Value> {
        let preset = brain::preset_personality(name)?;
        self.personality(scope, &json!({"stable": clean("personality", &Value::Object(preset), false)?}))
    }

    pub fn personality_decay(&mut self, scope: &str, max_age_days: i64) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        let mut adaptive = prefs.get("adaptive").cloned().unwrap_or_else(|| json!({}));
        let mut meta = prefs.get("adaptiveMeta").cloned().unwrap_or_else(|| json!({}));
        let at = now();
        let mut removed = 0;
        if let (Some(adaptive_object), Some(meta_object)) = (adaptive.as_object_mut(), meta.as_object_mut()) {
            let keys: Vec<String> = meta_object.keys().cloned().collect();
            for key in keys {
                if !adaptive_object.contains_key(&key) {
                    continue;
                }
                let updated = meta_object.get(&key).and_then(|entry| entry.get("updated")).and_then(Value::as_i64).unwrap_or(0);
                if (at - updated) as f64 / 86_400_000.0 > max_age_days as f64 {
                    adaptive_object.remove(&key);
                    meta_object.remove(&key);
                    removed += 1;
                }
            }
        }
        if removed > 0 {
            self.personality(scope, &json!({"adaptive": adaptive, "adaptiveMeta": meta}))?;
        }
        Ok(json!({"removed": removed, "remaining": adaptive.as_object().map(|object| object.len()).unwrap_or(0)}))
    }

    pub fn reset_bond(&mut self, scope: &str) -> Result<Value> {
        self.set_prefs(scope, &json!({"bond": {"sessions": 0, "seconds": 0, "familiarity": 0, "lastAt": null}}))
    }

    pub fn moderation_score(&self, guild_id: &str, user_id: &str, reset_minutes: i64, at: i64) -> Result<i64> {
        let cutoff = moderation_cutoff(reset_minutes, at)?;
        Ok(self
            .connection
            .query_row(
                "SELECT points FROM moderation_scores WHERE guild_id=? AND user_id=? AND last_hit>?",
                params![guild_id, user_id, cutoff],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    pub fn discard_expired_moderation_scores(&self, guild_id: &str, reset_minutes: i64, at: i64) -> Result<()> {
        let cutoff = moderation_cutoff(reset_minutes, at)?;
        self.connection.execute(
            "DELETE FROM moderation_scores WHERE guild_id=? AND last_hit<=?",
            params![guild_id, cutoff],
        )?;
        Ok(())
    }

    pub fn set_moderation_score(&self, guild_id: &str, user_id: &str, points: i64, at: i64) -> Result<i64> {
        ensure(is_digits(guild_id, 1, 20), "Invalid Discord ID.")?;
        ensure(is_digits(user_id, 1, 20), "Invalid Discord ID.")?;
        ensure(at >= 0, "Invalid moderation timestamp.")?;
        ensure(points >= 0, "Invalid moderation points.")?;
        if points == 0 {
            self.connection.execute(
                "DELETE FROM moderation_scores WHERE guild_id=? AND user_id=?",
                params![guild_id, user_id],
            )?;
            return Ok(0);
        }
        let total = points.min(1_000_000);
        self.connection.execute(
            "INSERT INTO moderation_scores(guild_id,user_id,reset_key,points,last_hit) VALUES (?,?,?,?,?) ON CONFLICT(guild_id,user_id) DO UPDATE SET points=excluded.points,last_hit=excluded.last_hit",
            params![guild_id, user_id, Uuid::new_v4().to_string(), total, at],
        )?;
        Ok(total)
    }

    pub fn moderation_scores(&self, guild_id: &str, reset_minutes: i64, at: i64) -> Result<Vec<Value>> {
        ensure(is_digits(guild_id, 1, 20), "Invalid Discord ID.")?;
        let cutoff = moderation_cutoff(reset_minutes, at)?;
        let mut statement = self.connection.prepare(
            "SELECT reset_key,user_id,points FROM moderation_scores WHERE guild_id=? AND last_hit>? ORDER BY last_hit DESC,user_id LIMIT 100",
        )?;
        let rows = statement.query_map(params![guild_id, cutoff], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (key, user_id, points) = row?;
            let name = self
                .connection
                .query_row(
                    "SELECT json_extract(body,'$.name') FROM items WHERE scope=? AND kind='person' AND json_valid(body) AND json_extract(body,'$.userId')=? ORDER BY updated DESC LIMIT 1",
                    params![format!("{guild_id}:{user_id}"), user_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            out.push(json!({"key": key, "name": speaker_name(name.as_deref(), &user_id), "points": points}));
        }
        Ok(out)
    }

    pub fn reset_moderation_score(&self, guild_id: &str, key: &str) -> Result<bool> {
        ensure(is_digits(guild_id, 1, 20), "Invalid Discord ID.")?;
        if key.len() != 36 {
            return Ok(false);
        }
        Ok(self.connection.execute(
            "DELETE FROM moderation_scores WHERE guild_id=? AND reset_key=?",
            params![guild_id, key],
        )? == 1)
    }

    pub fn snapshot(&self, scope: &str) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        let character = match prefs.get("character").and_then(Value::as_str) {
            Some(id) => self.get(scope, "character", id)?,
            None => Value::Null,
        };
        let voice = match prefs.get("voice").and_then(Value::as_str) {
            Some(id) => self.get(scope, "voice", id)?,
            None => Value::Null,
        };
        Ok(json!({
            "preferences": prefs,
            "character": character,
            "voice": voice,
            "memories": self.list(scope, "memory", 0, 1000, "", "")?
        }))
    }

    pub fn capture_text(&mut self, scope: &str, transcript: &str, name: &str) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        let user_id = scope.split(':').nth(1).unwrap_or("");
        if !user_id.is_empty() {
            let excerpt = if prefs.get("autoMemory").and_then(Value::as_bool).unwrap_or(false) {
                Some(transcript)
            } else {
                None
            };
            self.note_person(scope, user_id, name, excerpt)?;
        }
        if !prefs.get("autoMemory").and_then(Value::as_bool).unwrap_or(false) {
            return Ok(json!({"state": "disabled", "saved": 0, "pending": 0}));
        }
        let mut saved = 0;
        let mut pending = 0;
        for candidate in brain::extract_memories(transcript, 8) {
            let important = candidate.importance >= 5.0;
            let input = Self::memory_value(&candidate)?;
            let result = self.offer_memory(scope, &input, important)?;
            match result.get("state").and_then(Value::as_str) {
                Some("saved") => saved += 1,
                Some("pending") => pending += 1,
                _ => {}
            }
        }
        Ok(json!({"state": "captured", "saved": saved, "pending": pending}))
    }

    pub fn group_briefing(
        &self,
        guild_id: &str,
        participants: &[(String, String)],
        language: &str,
        limit: usize,
        max_chars: usize,
    ) -> Result<Value> {
        let mut groups: Vec<(String, Vec<Memory>)> = Vec::new();
        let mut names = Vec::new();
        for (id, name) in participants.iter().take(8) {
            let scope = format!("{guild_id}:{id}");
            let mut rows: Vec<Memory> = self
                .list(&scope, "memory", 0, 1000, "", "")?
                .iter()
                .filter_map(|value| Memory::from_value(value).ok())
                .filter_map(|memory| memory.normalize().ok())
                .filter(|memory| memory.visibility == "group")
                .collect();
            rows.sort_by(|a, b| {
                (b.pinned as i32)
                    .cmp(&(a.pinned as i32))
                    .then_with(|| b.importance.partial_cmp(&a.importance).unwrap_or(std::cmp::Ordering::Equal))
                    .then_with(|| b.updated.cmp(&a.updated))
            });
            if !rows.is_empty() {
                if !name.is_empty() {
                    names.push(name.clone());
                }
                groups.push((name.clone(), rows));
            }
        }
        let text = brain::people_brief(&groups, language, limit, max_chars, &names);
        Ok(json!({
            "text": text,
            "groups": groups.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(),
            "count": groups.iter().map(|(_, rows)| rows.len()).sum::<usize>()
        }))
    }

    pub fn observe_adaptation(
        &mut self,
        scope: &str,
        interaction_id: &str,
        patch: &Value,
        reason: &str,
    ) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        if prefs.get("mode").and_then(Value::as_str) == Some("manual") {
            return Ok(json!({"state": "disabled"}));
        }
        let changes = clean("personality", patch, true)?;
        let changes_object = changes.as_object().cloned().unwrap_or_default();
        ensure(!changes_object.is_empty(), "No changes proposed.")?;
        ensure(
            !interaction_id.is_empty() && interaction_id.len() <= 128,
            "Invalid observation ID.",
        )?;
        let reason = text(&Value::from(reason), 500, true)?;
        let mut entries: Vec<(String, Value)> = changes_object.into_iter().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let canonical = serde_json::to_string(&entries)?;
        let fingerprint = format!("{:x}", Sha256::digest(canonical.as_bytes()));
        let at = now();
        self.tx(|transaction| {
            transaction.execute(
                "DELETE FROM observations WHERE scope=? AND updated<?",
                params![scope, at - 30 * 86_400_000],
            )?;
            let old = transaction
                .query_row(
                    "SELECT body FROM observations WHERE scope=? AND fingerprint=?",
                    params![scope, fingerprint],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            let count: i64 = transaction.query_row(
                "SELECT count(*) FROM observations WHERE scope=?",
                params![scope],
                |row| row.get(0),
            )?;
            if old.is_none() && count >= 100 {
                return Ok(json!({"state": "limit"}));
            }
            let mut body = old
                .as_deref()
                .map(parse_body)
                .unwrap_or_else(|| json!({"ids": [], "proposed": false}));
            let ids = body
                .get("ids")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if body.get("proposed").and_then(Value::as_bool).unwrap_or(false)
                || ids.iter().any(|value| value.as_str() == Some(interaction_id))
            {
                return Ok(json!({"state": "duplicate"}));
            }
            let mut ids = ids;
            ids.push(Value::from(interaction_id));
            let threshold = if prefs.get("mode").and_then(Value::as_str) == Some("hybrid") {
                5
            } else {
                3
            };
            let mut proposal = Value::Null;
            if ids.len() >= threshold {
                let id = Uuid::new_v4().to_string();
                transaction.execute(
                    "INSERT INTO items VALUES (?,?,?,?,?,?)",
                    params![id, scope, "proposal", json!({"changes": changes, "reason": reason}).to_string(), 1, at],
                )?;
                emit_conn(
                    transaction,
                    "EntityCreated",
                    &json!({"scope": scope, "kind": "proposal", "id": id}),
                )?;
                proposal = json!({"id": id, "changes": changes, "reason": reason});
                body = json!({"ids": ids, "proposed": true});
            } else {
                body = json!({"ids": ids, "proposed": false});
            }
            transaction.execute(
                "INSERT INTO observations VALUES (?,?,?,?) ON CONFLICT(scope,fingerprint) DO UPDATE SET body=excluded.body,updated=excluded.updated",
                params![scope, fingerprint, body.to_string(), at],
            )?;
            if !proposal.is_null() {
                Ok(json!({"state": "pending", "proposal": proposal}))
            } else {
                Ok(json!({"state": "observed", "count": body.get("ids").and_then(Value::as_array).map(|ids| ids.len()).unwrap_or(0), "threshold": threshold}))
            }
        })
    }

    pub fn export(&self, scope: &str, kind: &str, id: &str) -> Result<Value> {
        let row = self.get(scope, kind, id)?;
        Ok(json!({"schema": 1, "kind": kind, "data": clean(kind, &row, false)?}))
    }

    pub fn import(&mut self, scope: &str, kind: &str, document: &Value) -> Result<Value> {
        ensure(
            document.get("schema").and_then(Value::as_i64) == Some(1)
                && document.get("kind").and_then(Value::as_str) == Some(kind),
            "Invalid export format.",
        )?;
        ensure(
            matches!(kind, "character" | "memory"),
            "Voice imports require an authorized reference upload.",
        )?;
        let data = document.get("data").cloned().unwrap_or_else(|| json!({}));
        self.create(scope, kind, &data, &json!({}))
    }

    pub fn export_memories(&self, scope: &str) -> Result<Value> {
        let rows = self.list(scope, "memory", 0, 1000, "", "")?;
        Ok(json!({"schema": 1, "kind": "memories", "data": rows}))
    }

    pub fn import_memories(&mut self, scope: &str, document: &Value) -> Result<Vec<Value>> {
        let rows = document.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
        ensure(
            document.get("schema").and_then(Value::as_i64) == Some(1)
                && document.get("kind").and_then(Value::as_str) == Some("memories")
                && rows.len() <= 1000,
            "Invalid memory export.",
        )?;
        let mut imported = Vec::new();
        for row in rows {
            imported.push(self.create(scope, "memory", &row, &json!({}))?);
        }
        Ok(imported)
    }

    pub fn export_personal(&self, scope: &str) -> Result<Value> {
        let prefs = self.prefs(scope)?;
        let characters: Vec<Value> = self
            .list(scope, "character", 0, 100, "", "")?
            .iter()
            .map(|row| {
                json!({
                    "key": row.get("id").cloned().unwrap_or(Value::Null),
                    "data": clean("character", row, false).unwrap_or_else(|_| json!({}))
                })
            })
            .collect();
        Ok(json!({
            "schema": 1,
            "kind": "personalBackup",
            "data": {
                "characters": characters,
                "activeCharacter": prefs.get("character").cloned().unwrap_or(Value::Null),
                "memories": self.list(scope, "memory", 0, 1000, "", "")?,
                "personality": {
                    "mode": prefs.get("mode").cloned().unwrap_or(Value::from("manual")),
                    "stable": prefs.get("stable").cloned().unwrap_or_else(|| json!({})),
                    "adaptive": prefs.get("adaptive").cloned().unwrap_or_else(|| json!({})),
                    "adaptiveMeta": prefs.get("adaptiveMeta").cloned().unwrap_or_else(|| json!({})),
                    "mood": prefs.get("mood").cloned().unwrap_or(Value::Null),
                    "bond": prefs.get("bond").cloned().unwrap_or(Value::Null),
                    "memoryLimit": prefs.get("memoryLimit").cloned().unwrap_or(Value::from(8)),
                    "memoryChars": prefs.get("memoryChars").cloned().unwrap_or(Value::from(900))
                },
                "privacy": {
                    "autoMemory": prefs.get("autoMemory").cloned().unwrap_or(Value::from(false)),
                    "confirmMemory": prefs.get("confirmMemory").cloned().unwrap_or(Value::from(true))
                }
            }
        }))
    }

    pub fn import_personal(&mut self, scope: &str, document: &Value) -> Result<Value> {
        let data = document.get("data").and_then(Value::as_object).ok_or_else(|| {
            StoreError::Message("Invalid personal backup.".to_string())
        })?;
        ensure(
            document.get("schema").and_then(Value::as_i64) == Some(1)
                && document.get("kind").and_then(Value::as_str) == Some("personalBackup"),
            "Invalid personal backup.",
        )?;
        let characters = data.get("characters").and_then(Value::as_array).cloned().unwrap_or_default();
        let memories = data.get("memories").and_then(Value::as_array).cloned().unwrap_or_default();
        ensure(
            characters.len() <= 100 && memories.len() <= 1000,
            "Invalid backup limits.",
        )?;
        let personality = data.get("personality").and_then(Value::as_object).cloned().unwrap_or_default();
        let privacy = data.get("privacy").and_then(Value::as_object).cloned().unwrap_or_default();
        ensure(
            matches!(personality.get("mode").and_then(Value::as_str), Some("manual" | "adaptive" | "hybrid"))
                && privacy.get("autoMemory").and_then(Value::as_bool).is_some()
                && privacy.get("confirmMemory").and_then(Value::as_bool).is_some(),
            "Invalid backup settings.",
        )?;
        self.tx(|transaction| {
            let mut ids = std::collections::HashMap::new();
            for item in characters {
                let key = item.get("key").and_then(Value::as_str).unwrap_or("");
                ensure(!key.is_empty() && !ids.contains_key(key), "Invalid character identifier.")?;
                let id = Uuid::new_v4().to_string();
                let body = clean("character", item.get("data").unwrap_or(&json!({})), false)?;
                transaction.execute(
                    "INSERT INTO items VALUES (?,?,?,?,?,?)",
                    params![id, scope, "character", body.to_string(), 1, now()],
                )?;
                ids.insert(key.to_string(), id);
            }
            for memory in memories {
                let body = memory_body(&memory, false)?;
                let id = Uuid::new_v4().to_string();
                transaction.execute(
                    "INSERT INTO items VALUES (?,?,?,?,?,?)",
                    params![id, scope, "memory", body.to_string(), 1, now()],
                )?;
            }
            let mut patch = json!({
                "stable": clean("personality", personality.get("stable").unwrap_or(&json!({})), true)?,
                "adaptive": clean("personality", personality.get("adaptive").unwrap_or(&json!({})), true)?,
                "mode": personality.get("mode").cloned().unwrap_or(Value::from("manual")),
                "autoMemory": privacy.get("autoMemory").cloned().unwrap_or(Value::from(false)),
                "confirmMemory": privacy.get("confirmMemory").cloned().unwrap_or(Value::from(true))
            });
            if let Some(active) = ids.get(data.get("activeCharacter").and_then(Value::as_str).unwrap_or("")) {
                merge_object(&mut patch, &json!({"character": active}));
            }
            let prefs = prefs_conn(transaction, scope)?;
            write_prefs_conn(transaction, scope, &patch, &prefs)?;
            Ok(json!({"characters": ids.len(), "memories": data.get("memories").and_then(Value::as_array).map(|rows| rows.len()).unwrap_or(0)}))
        })
    }
}

fn moderation_cutoff(reset_minutes: i64, at: i64) -> Result<i64> {
    ensure(at >= 0, "Invalid moderation timestamp.")?;
    ensure(reset_minutes >= 0 && reset_minutes <= i64::MAX / 60_000, "Invalid moderation reset interval.")?;
    Ok(if reset_minutes == 0 { -1 } else { at - reset_minutes * 60_000 })
}

fn value_between(value: &Value, key: &str, fallback: f64) -> Result<f64> {
    let number = value.get(key).and_then(Value::as_f64).unwrap_or(fallback);
    ensure((0.0..=100.0).contains(&number), "Mood values must be 0-100.")?;
    Ok(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUILD: &str = "123456789012345678";
    const USER: &str = "123456789012345679";

    fn scope() -> String {
        format!("{GUILD}:{USER}")
    }

    fn store() -> (Store, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        (store, dir)
    }

    #[test]
    fn prefs_items_and_history_round_trip() {
        let (mut store, _dir) = store();
        let scope = scope();
        let prefs = store.prefs(&scope).unwrap();
        assert_eq!(prefs["mode"], "manual");
        assert_eq!(prefs["memoryLimit"], 8);

        store.set_prefs(&scope, &json!({"autoMemory": true})).unwrap();
        let profile = store
            .create(
                &scope,
                "character",
                &json!({"name": "Kiku", "description": "Warm.", "language": "en"}),
                &json!({}),
            )
            .unwrap();
        let id = profile["id"].as_str().unwrap().to_string();
        assert_eq!(profile["name"], "Kiku");
        assert_eq!(profile["rev"], 1);

        let updated = store
            .update(&scope, "character", &id, &json!({"description": "Warm and direct."}), 1, &json!({}))
            .unwrap();
        assert_eq!(updated["rev"], 2);
        assert_eq!(updated["description"], "Warm and direct.");
        assert_eq!(store.history(&scope, "character", &id).unwrap().len(), 1);

        let reverted = store.revert(&scope, "character", &id, 1).unwrap();
        assert_eq!(reverted["description"], "Warm.");
    }

    #[test]
    fn memory_reconciles_supersedes_and_reinforces() {
        let (mut store, _dir) = store();
        let scope = scope();
        let first = store
            .remember(
                &scope,
                &json!({"category": "place", "content": "I live in Munich", "about": "Alex"}),
                "manual",
            )
            .unwrap();
        assert_eq!(first["state"], "created");
        let id = first["memory"]["id"].as_str().unwrap().to_string();

        let duplicate = store
            .remember(
                &scope,
                &json!({"category": "place", "content": "I live in Munich", "about": "Alex"}),
                "manual",
            )
            .unwrap();
        assert_eq!(duplicate["state"], "duplicate");

        let moved = store
            .remember(
                &scope,
                &json!({"category": "place", "content": "I now live in Berlin", "about": "Alex"}),
                "manual",
            )
            .unwrap();
        assert_eq!(moved["state"], "superseded");
        assert_eq!(moved["replaced"], id);
        assert!(store.get(&scope, "memory", &id).unwrap()["supersededBy"].is_string());

        let recalled = store
            .retrieve(&scope, "live berlin", "", "", "", "", 5, true)
            .unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0]["content"], "I now live in Berlin");
        assert!(recalled[0]["strength"].as_f64().unwrap() > 0.0);

        let stronger = store
            .retrieve(&scope, "berlin", "", "", "", "", 1, true)
            .unwrap();
        assert!(stronger[0]["strength"].as_f64().unwrap() > recalled[0]["strength"].as_f64().unwrap());
    }

    #[test]
    fn reflection_creates_one_candidate_and_consolidation_merges() {
        let (mut store, _dir) = store();
        let scope = scope();
        for content in [
            "Alex works at a bakery",
            "Alex likes the morning shift",
            "Alex wants more free time",
        ] {
            store
                .remember(&scope, &json!({"category": "work", "content": content, "about": "Alex"}), "manual")
                .unwrap();
        }
        let first = store.reflect(&scope, 3, 4, "en").unwrap();
        assert_eq!(first["created"], 1);
        assert_eq!(store.reflect(&scope, 3, 4, "en").unwrap()["created"], 0);

        store
            .create(&scope, "memory", &json!({"category": "hobby", "content": "Likes dark roast coffee", "about": "Alex"}), &json!({}))
            .unwrap();
        store
            .create(&scope, "memory", &json!({"category": "hobby", "content": "Likes dark roast coffee", "about": "Alex"}), &json!({}))
            .unwrap();
        let before = store.memory_stats(&scope).unwrap()["total"].as_i64().unwrap();
        let result = store.consolidate(&scope, "en").unwrap();
        assert_eq!(result["merged"], 1);
        assert_eq!(store.memory_stats(&scope).unwrap()["total"].as_i64().unwrap(), before - 1);
        assert!(result["weak"].as_array().is_some_and(|weak| !weak.is_empty()));
    }

    #[test]
    fn people_sessions_moderation_and_friendship() {
        let (mut store, _dir) = store();
        let scope = scope();
        let first = store
            .note_person(&scope, USER, "Alex", Some("Hello there"))
            .unwrap();
        assert_eq!(first["repeated"], false);
        let repeat = store
            .note_person(&scope, USER, "Alex", Some("Hello there"))
            .unwrap();
        assert_eq!(repeat["repeated"], true);

        let profile = store.ensure_call_profile(GUILD, USER, "Alex").unwrap();
        assert_eq!(profile, false);
        let people = store.call_profiles(&scope).unwrap();
        assert_eq!(people.len(), 1);
        assert_eq!(people[0]["name"], "Alex");

        store.record_session(&scope, 600).unwrap();
        let friendship = store.friendship(GUILD, USER).unwrap();
        assert!(friendship["score"].as_f64().unwrap() > 0.0);
        assert!(friendship["banter"].as_bool().unwrap());
        let roster = store.friendships(GUILD).unwrap();
        assert_eq!(roster.len(), 1);

        let at = now();
        store.set_moderation_score(GUILD, USER, 2, at).unwrap();
        assert_eq!(store.moderation_score(GUILD, USER, 10, at).unwrap(), 2);
        let scores = store.moderation_scores(GUILD, 10, at).unwrap();
        assert_eq!(scores.len(), 1);
        assert_eq!(scores[0]["points"], 2);
        let key = scores[0]["key"].as_str().unwrap();
        assert!(store.reset_moderation_score(GUILD, key).unwrap());
        assert_eq!(store.moderation_score(GUILD, USER, 10, at).unwrap(), 0);
    }

    #[test]
    fn personality_history_and_decay() {
        let (mut store, _dir) = store();
        let scope = scope();
        store
            .personality(
                &scope,
                &json!({
                    "mode": "adaptive",
                    "adaptive": {"humor": "dry", "vocabulary": "casual"},
                    "adaptiveMeta": {
                        "humor": {"confidence": 0.7, "updated": now() - 60 * 86_400_000i64},
                        "vocabulary": {"confidence": 0.8, "updated": now()}
                    }
                }),
            )
            .unwrap();
        let result = store.personality_decay(&scope, 45).unwrap();
        assert_eq!(result["removed"], 1);
        assert_eq!(result["remaining"], 1);
        assert!(store.prefs(&scope).unwrap()["adaptive"].get("humor").is_none());
        assert!(!store.personality_history(&scope).unwrap().is_empty());
        assert_eq!(store.personality_decay(&scope, 45).unwrap()["removed"], 0);
    }

    #[test]
    fn snapshot_exposes_prefs_profiles_and_memories() {
        let (mut store, _dir) = store();
        let scope = scope();
        store
            .remember(&scope, &json!({"category": "food", "content": "Likes coffee"}), "manual")
            .unwrap();
        let snapshot = store.snapshot(&scope).unwrap();
        assert_eq!(snapshot["preferences"]["mode"], "manual");
        assert!(snapshot["memories"].as_array().is_some_and(|rows| rows.len() == 1));
    }
}