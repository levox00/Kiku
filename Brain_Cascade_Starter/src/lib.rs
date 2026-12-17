pub mod actor;
pub mod http;
mod memory_policy;
pub mod retention;
pub mod scheduler;
pub mod service;

use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const SCHEMA: &str = include_str!("../sql/schema.sql");
pub const PROMPT: &str = include_str!("../prompts/extract.md");
pub const OUTPUT_SCHEMA: &str = include_str!("../prompts/candidate.schema.json");

pub const DEFAULT_BATCH_ROWS: usize = 24;
pub const DEFAULT_BATCH_BYTES: usize = 8000;
pub const MAX_SNAPSHOT_PAGE: usize = 2000;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 180
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-:.".contains(&c))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Utterance {
    pub scope: String,
    pub session: String,
    pub speaker: String,
    pub external_id: String,
    pub at_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Transcript {
    pub id: i64,
    pub speaker: String,
    pub at_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Memory {
    pub id: i64,
    pub subject: String,
    pub kind: String,
    pub predicate: String,
    pub value: String,
    pub object_user: String,
    pub status: String,
    pub origin: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Batch {
    pub scope: String,
    pub session: String,
    pub epoch: i64,
    pub cursor: i64,
    pub high: i64,
    pub people: Vec<Person>,
    pub new_transcripts: Vec<Transcript>,
    pub context_only: Vec<Transcript>,
    pub existing_memories: Vec<Memory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub transcript_id: i64,
    pub subject: String,
    pub kind: String,
    pub predicate: String,
    pub value: String,
    pub object_user: String,
    pub quote: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub candidates: Vec<Candidate>,
    pub overflow: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Commit {
    pub cursor: i64,
    pub created: usize,
    pub evidence_added: usize,
    pub review: usize,
    pub filtered: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub seq: i64,
    pub kind: String,
    pub entity_id: Option<i64>,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub revision: i64,
    pub nodes: Vec<Value>,
    pub edges: Vec<Value>,
}

/// One page of the graph projection. `next_cursor` is the memory id to pass
/// back as `cursor` for the next page; `None` means the projection is complete.
#[derive(Debug, Clone, Serialize)]
pub struct SnapshotPage {
    pub revision: i64,
    pub nodes: Vec<Value>,
    pub edges: Vec<Value>,
    pub next_cursor: Option<i64>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonDetail {
    pub person: Person,
    pub memories: Vec<Memory>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EvidenceView {
    pub transcript_id: i64,
    pub speaker: String,
    pub at_ms: i64,
    pub quote: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryDetail {
    pub memory: Memory,
    pub evidence: Vec<EvidenceView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScopeInfo {
    pub id: String,
    pub epoch: i64,
    pub people: i64,
    pub memories: i64,
    pub last_event_seq: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PruneReport {
    pub transcripts_deleted: usize,
    pub events_deleted: usize,
    pub wal_checkpoint: Option<(i64, i64, i64)>,
    pub vacuumed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingSession {
    pub scope: String,
    pub session: String,
    pub rows: i64,
    pub characters: i64,
    pub oldest_ms: i64,
}

pub struct Store {
    db: Connection,
}

fn memory_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: r.get(0)?,
        subject: r.get(1)?,
        kind: r.get(2)?,
        predicate: r.get(3)?,
        value: r.get(4)?,
        object_user: r.get(5)?,
        status: r.get(6)?,
        origin: r.get(7)?,
    })
}

fn permitted(db: &Connection, scope: &str, user: &str) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT allowed FROM people WHERE scope=?1 AND user_id=?2",
            params![scope, user],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(0)
        == 1)
}

fn cursor(db: &Connection, scope: &str, session: &str) -> Result<i64> {
    Ok(db
        .query_row(
            "SELECT last_id FROM checkpoints WHERE scope=?1 AND session=?2",
            params![scope, session],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn epoch(db: &Connection, scope: &str) -> Result<i64> {
    Ok(
        db.query_row("SELECT epoch FROM scopes WHERE id=?1", [scope], |r| {
            r.get(0)
        })?,
    )
}

fn event(db: &Connection, scope: &str, kind: &str, id: Option<i64>) -> Result<()> {
    db.execute(
        "INSERT INTO events(scope,kind,entity_id,at_ms) VALUES(?1,?2,?3,?4)",
        params![scope, kind, id, now_ms()],
    )?;
    Ok(())
}

fn audience(db: &Connection, scope: &str, users: &[String]) -> Result<()> {
    ensure!(!users.is_empty(), "empty audience");
    for u in users {
        ensure!(permitted(db, scope, u)?, "audience not authorized");
    }
    Ok(())
}

fn people(db: &Connection, scope: &str) -> Result<Vec<Person>> {
    let mut s = db.prepare(
        "SELECT user_id,display_name FROM people WHERE scope=?1 AND allowed=1 ORDER BY user_id",
    )?;
    let rows = s.query_map([scope], |r| {
        Ok(Person {
            id: r.get(0)?,
            name: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn memories(db: &Connection, scope: &str, limit: i64) -> Result<Vec<Memory>> {
    let mut s = db.prepare("SELECT id,subject,kind,predicate,value,object_user,status,origin FROM memories WHERE scope=?1 ORDER BY id DESC LIMIT ?2")?;
    let rows = s.query_map(params![scope, limit], memory_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;",
        )?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db })
    }

    /// Secondary connection for read paths (WAL allows concurrent readers).
    /// Never runs the schema and refuses writes.
    pub fn open_readonly(path: impl AsRef<Path>) -> Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA query_only=ON; PRAGMA foreign_keys=ON;")?;
        Ok(Self { db })
    }

    pub fn ping(&self) -> Result<()> {
        self.db.query_row("SELECT 1", [], |_| Ok(()))?;
        Ok(())
    }

    pub fn secure_delete(&self) -> Result<bool> {
        Ok(self
            .db
            .query_row("PRAGMA secure_delete", [], |r| r.get::<_, i64>(0))?
            != 0)
    }

    // Only trusted application consent flow may call this, never the model.
    pub fn grant(&mut self, scope: &str, user: &str, name: &str) -> Result<()> {
        ensure!(
            valid_id(scope) && valid_id(user) && name.chars().count() <= 100,
            "invalid identity"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT OR IGNORE INTO scopes(id) VALUES(?1)", [scope])?;
        tx.execute("INSERT INTO people(scope,user_id,display_name,allowed) VALUES(?1,?2,?3,1) ON CONFLICT(scope,user_id) DO UPDATE SET display_name=excluded.display_name,allowed=1",params![scope,user,name])?;
        tx.execute("UPDATE scopes SET epoch=epoch+1 WHERE id=?1", [scope])?;
        event(&tx, scope, "person_changed", None)?;
        tx.commit()?;
        Ok(())
    }

    pub fn ingest(&mut self, u: &Utterance) -> Result<i64> {
        ensure!(
            [&u.scope, &u.session, &u.speaker, &u.external_id]
                .iter()
                .all(|s| valid_id(s))
                && u.at_ms >= 0
                && !u.text.trim().is_empty()
                && u.text.len() <= 4096,
            "invalid transcript"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(permitted(&tx, &u.scope, &u.speaker)?, "consent required");
        tx.execute("INSERT INTO transcripts(scope,session,speaker,external_id,at_ms,text) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(scope,session,external_id) DO NOTHING",params![u.scope,u.session,u.speaker,u.external_id,u.at_ms,u.text])?;
        let (id, speaker, at, text): (i64, String, i64, String) = tx.query_row(
            "SELECT id,speaker,at_ms,text FROM transcripts WHERE scope=?1 AND session=?2 AND external_id=?3",
            params![u.scope, u.session, u.external_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        ensure!(
            speaker == u.speaker && at == u.at_ms && text == u.text,
            "external ID reused with different data"
        );
        tx.commit()?;
        Ok(id)
    }

    pub fn batch(
        &mut self,
        scope: &str,
        session: &str,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<Option<Batch>> {
        ensure!(
            (1..=64).contains(&max_rows) && (4096..=32000).contains(&max_bytes),
            "invalid batch limits"
        );
        let tx = self.db.transaction()?;
        let ep = epoch(&tx, scope)?;
        let cur = cursor(&tx, scope, session)?;
        let mut selected = Vec::new();
        let mut bytes = 0;
        {
            let mut st = tx.prepare("SELECT t.id,t.speaker,t.at_ms,t.text FROM transcripts t JOIN people p ON p.scope=t.scope AND p.user_id=t.speaker AND p.allowed=1 WHERE t.scope=?1 AND t.session=?2 AND t.id>?3 ORDER BY t.id LIMIT ?4")?;
            let rows = st.query_map(params![scope, session, cur, max_rows as i64], |r| {
                Ok(Transcript {
                    id: r.get(0)?,
                    speaker: r.get(1)?,
                    at_ms: r.get(2)?,
                    text: r.get(3)?,
                })
            })?;
            for r in rows {
                let r = r?;
                if bytes + r.text.len() > max_bytes && !selected.is_empty() {
                    break;
                }
                bytes += r.text.len();
                selected.push(r);
            }
        }
        if selected.is_empty() {
            return Ok(None);
        }
        let high = selected.last().unwrap().id;
        let ctx = {
            let mut st = tx.prepare("SELECT t.id,t.speaker,t.at_ms,t.text FROM transcripts t JOIN people p ON p.scope=t.scope AND p.user_id=t.speaker AND p.allowed=1 WHERE t.scope=?1 AND t.session=?2 AND t.id<=?3 ORDER BY t.id DESC LIMIT 2")?;
            let rows = st.query_map(params![scope, session, cur], |r| {
                Ok(Transcript {
                    id: r.get(0)?,
                    speaker: r.get(1)?,
                    at_ms: r.get(2)?,
                    text: r.get(3)?,
                })
            })?;
            let mut v = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            v.reverse();
            v
        };
        let b = Batch {
            scope: scope.into(),
            session: session.into(),
            epoch: ep,
            cursor: cur,
            high,
            people: people(&tx, scope)?,
            new_transcripts: selected,
            context_only: ctx,
            existing_memories: memories(&tx, scope, 12)?,
        };
        tx.commit()?;
        Ok(Some(b))
    }

    // The caller schedules due sessions; oldest age uses epoch milliseconds from STT.
    pub fn pending_sessions(&self) -> Result<Vec<PendingSession>> {
        let mut st = self.db.prepare("SELECT t.scope,t.session,COUNT(*),COALESCE(SUM(length(t.text)),0),MIN(t.at_ms) FROM transcripts t LEFT JOIN checkpoints c ON c.scope=t.scope AND c.session=t.session JOIN people p ON p.scope=t.scope AND p.user_id=t.speaker AND p.allowed=1 WHERE t.id>COALESCE(c.last_id,0) GROUP BY t.scope,t.session ORDER BY MIN(t.at_ms)")?;
        let rows = st.query_map([], |r| {
            Ok(PendingSession {
                scope: r.get(0)?,
                session: r.get(1)?,
                rows: r.get(2)?,
                characters: r.get(3)?,
                oldest_ms: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn commit(&mut self, b: &Batch, p: &Proposal) -> Result<Commit> {
        ensure!(
            !p.overflow,
            "model reports overflow: retry with smaller batch"
        );
        ensure!(p.candidates.len() <= 12, "too many candidates");
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            epoch(&tx, &b.scope)? == b.epoch && cursor(&tx, &b.scope, &b.session)? == b.cursor,
            "stale batch; reload"
        );
        ensure!(b.high > b.cursor, "empty range");
        // Recheck authoritative database rather than trusting a caller-mutated batch.
        let ids = {
            let mut st = tx.prepare(
                "SELECT id FROM transcripts WHERE scope=?1 AND session=?2 AND id>?3 AND id<=?4 ORDER BY id",
            )?;
            let rows = st.query_map(params![b.scope, b.session, b.cursor, b.high], |r| {
                r.get::<_, i64>(0)
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        ensure!(
            ids == b.new_transcripts.iter().map(|t| t.id).collect::<Vec<_>>()
                && ids.last() == Some(&b.high),
            "noncontiguous batch"
        );
        let mut out = Commit {
            cursor: b.high,
            created: 0,
            evidence_added: 0,
            review: 0,
            filtered: 0,
        };
        for c in &p.candidates {
            ensure!(ids.contains(&c.transcript_id), "source not in new batch");
            let (speaker, text): (String, String) = tx.query_row(
                "SELECT speaker,text FROM transcripts WHERE scope=?1 AND id=?2",
                params![b.scope, c.transcript_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure!(
                speaker == c.subject && permitted(&tx, &b.scope, &c.subject)?,
                "wrong speaker or consent revoked"
            );
            ensure!(
                !c.quote.trim().is_empty() && c.quote.len() <= 1024 && text.contains(&c.quote),
                "source quote not exact"
            );
            ensure!(
                !c.value.trim().is_empty()
                    && c.value.len() <= 512
                    && !c.predicate.is_empty()
                    && c.predicate.len() <= 64
                    && c.predicate
                        .bytes()
                        .all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == b'_'),
                "invalid candidate text"
            );
            ensure!(
                [
                    "preference",
                    "interest",
                    "project",
                    "goal",
                    "experience",
                    "fact",
                    "relationship",
                    "communication"
                ]
                .contains(&c.kind.as_str()),
                "invalid kind"
            );
            ensure!(
                (c.kind == "relationship"
                    && !c.object_user.is_empty()
                    && c.object_user != c.subject
                    && permitted(&tx, &b.scope, &c.object_user)?)
                    || (c.kind != "relationship" && c.object_user.is_empty()),
                "invalid relationship target"
            );
            if !memory_policy::useful(c, &text) {
                out.filtered += 1;
                continue;
            }
            let value = c.value.trim();
            let key = memory_policy::duplicate_key(value);
            // A repeated self-report can move between fact and interest. Only
            // reuse across these two labels for the same complete utterance.
            let existing = {
                let mut stmt = tx.prepare_cached(
                    "SELECT m.id,m.value,m.status FROM memories m
                     WHERE m.scope=?1 AND m.subject=?2 AND m.predicate=?4 AND m.object_user=?5
                     AND (m.kind=?3 OR (
                        m.kind IN ('fact','interest') AND ?3 IN ('fact','interest')
                        AND ?6=?7 AND EXISTS (
                            SELECT 1 FROM evidence e JOIN transcripts t
                              ON t.scope=e.scope AND t.id=e.transcript_id
                            WHERE e.scope=m.scope AND e.memory_id=m.id AND t.speaker=m.subject
                              AND e.quote=?6 AND t.text=?6
                        )
                     ))
                     ORDER BY m.status='historical',m.kind<>?3,m.id",
                )?;
                let mut rows = stmt.query(params![
                    b.scope,
                    c.subject,
                    c.kind,
                    c.predicate,
                    c.object_user,
                    c.quote,
                    text
                ])?;
                let mut found = None;
                while let Some(row) = rows.next()? {
                    if memory_policy::duplicate_key(&row.get::<_, String>(1)?) == key {
                        found = Some((row.get::<_, i64>(0)?, row.get::<_, String>(2)?));
                        break;
                    }
                }
                found
            };
            let mid = if let Some((id, status)) = &existing {
                if status == "historical" {
                    out.filtered += 1;
                    continue;
                }
                *id
            } else {
                // MVP conservative: all unverified candidates go to review. App must explicitly approve.
                let origin = if c.kind == "relationship" {
                    "reported_relationship"
                } else {
                    "self_report"
                };
                tx.execute("INSERT INTO memories(scope,subject,kind,predicate,value,object_user,status,origin,created_ms) VALUES(?1,?2,?3,?4,?5,?6,'review',?7,?8)",params![b.scope,c.subject,c.kind,c.predicate,value,c.object_user,origin,now_ms()])?;
                let id = tx.last_insert_rowid();
                out.created += 1;
                out.review += 1;
                event(&tx, &b.scope, "memory_proposed", Some(id))?;
                id
            };
            let added = tx.execute(
                "INSERT OR IGNORE INTO evidence(scope,memory_id,transcript_id,quote) VALUES(?1,?2,?3,?4)",
                params![b.scope, mid, c.transcript_id, c.quote],
            )?;
            out.evidence_added += added;
            if added > 0 && existing.is_some() {
                event(&tx, &b.scope, "memory_evidence_added", Some(mid))?;
            }
        }
        tx.execute("INSERT INTO checkpoints(scope,session,last_id) VALUES(?1,?2,?3) ON CONFLICT(scope,session) DO UPDATE SET last_id=excluded.last_id",params![b.scope,b.session,b.high])?;
        event(&tx, &b.scope, "batch_committed", None)?;
        tx.commit()?;
        Ok(out)
    }

    // Explicit operator review only. Never call from untrusted model output.
    pub fn approve(&mut self, scope: &str, id: i64) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE memories SET status='active' WHERE scope=?1 AND id=?2 AND status='review'",
            params![scope, id],
        )?;
        ensure!(n == 1, "memory not pending in scope");
        event(&tx, scope, "memory_approved", Some(id))?;
        tx.commit()?;
        Ok(())
    }

    pub fn retrieve(
        &self,
        scope: &str,
        users: &[String],
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>> {
        audience(&self.db, scope, users)?;
        let words = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .take(12)
            .map(|s| format!("\"{}\"", s))
            .collect::<Vec<_>>();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let mut st = self.db.prepare("SELECT m.id,m.subject,m.kind,m.predicate,m.value,m.object_user,m.status,m.origin FROM memory_fts JOIN memories m ON m.id=memory_fts.rowid WHERE memory_fts MATCH ?1 AND m.scope=?2 AND m.status='active' ORDER BY bm25(memory_fts),m.id DESC LIMIT ?3")?;
        let rows = st.query_map(
            params![words.join(" OR "), scope, limit.min(30) as i64],
            memory_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn snapshot(&mut self, scope: &str, users: &[String]) -> Result<Snapshot> {
        let page = self.snapshot_page(scope, users, MAX_SNAPSHOT_PAGE, None)?;
        Ok(Snapshot {
            revision: page.revision,
            nodes: page.nodes,
            edges: page.edges,
        })
    }

    /// Paginated graph projection. Person nodes are repeated on every page
    /// (they are few); memory nodes/edges are paged in ascending, stable id
    /// order so the UI can resume from `next_cursor` without duplicates.
    pub fn snapshot_page(
        &mut self,
        scope: &str,
        users: &[String],
        limit: usize,
        cursor: Option<i64>,
    ) -> Result<SnapshotPage> {
        ensure!(limit >= 1, "limit must be >= 1");
        let limit = limit.min(MAX_SNAPSHOT_PAGE);
        let tx = self.db.transaction()?;
        audience(&tx, scope, users)?;
        let rev = tx.query_row(
            "SELECT COALESCE(MAX(seq),0) FROM events WHERE scope=?1",
            [scope],
            |r| r.get(0),
        )?;
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        for p in people(&tx, scope)? {
            nodes.push(json!({
                "id": format!("person:{}", p.id),
                "kind": "person",
                "user_id": p.id,
                "label": p.name
            }));
        }
        let after = cursor.unwrap_or(0);
        let mut mems = {
            let mut st = tx.prepare("SELECT id,subject,kind,predicate,value,object_user,status,origin FROM memories WHERE scope=?1 AND id>?2 ORDER BY id ASC LIMIT ?3")?;
            let rows = st.query_map(params![scope, after, (limit + 1) as i64], memory_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let has_more = mems.len() > limit;
        if has_more {
            mems.truncate(limit);
        }
        let next_cursor = if has_more {
            mems.last().map(|m| m.id)
        } else {
            None
        };
        for m in mems {
            let id = format!("memory:{}", m.id);
            nodes.push(json!({
                "id": id,
                "kind": "memory",
                "memory_id": m.id,
                "subject": m.subject,
                "memory_kind": m.kind,
                "predicate": m.predicate,
                "folder_path": memory_policy::folder_path(&m),
                "label": m.value,
                "status": m.status,
                "origin": m.origin
            }));
            edges.push(json!({
                "id": format!("subject:{}", m.id),
                "from": format!("person:{}", m.subject),
                "to": id,
                "kind": "has_memory"
            }));
            if !m.object_user.is_empty() {
                edges.push(json!({
                    "id": format!("object:{}", m.id),
                    "from": id,
                    "to": format!("person:{}", m.object_user),
                    "kind": "reported_relationship"
                }));
            }
        }
        tx.commit()?;
        Ok(SnapshotPage {
            revision: rev,
            nodes,
            edges,
            next_cursor,
            has_more,
        })
    }

    pub fn events_after(&self, scope: &str, users: &[String], seq: i64) -> Result<Vec<Event>> {
        audience(&self.db, scope, users)?;
        let mut st = self.db.prepare(
            "SELECT seq,kind,entity_id,at_ms FROM events WHERE scope=?1 AND seq>?2 ORDER BY seq LIMIT 200",
        )?;
        let rows = st.query_map(params![scope, seq], |r| {
            Ok(Event {
                seq: r.get(0)?,
                kind: r.get(1)?,
                entity_id: r.get(2)?,
                at_ms: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn revoke(&mut self, scope: &str, user: &str) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE people SET allowed=0,display_name='' WHERE scope=?1 AND user_id=?2",
            params![scope, user],
        )?;
        tx.execute("DELETE FROM memories WHERE scope=?1 AND (subject=?2 OR object_user=?2 OR id IN(SELECT e.memory_id FROM evidence e JOIN transcripts t ON t.scope=e.scope AND t.id=e.transcript_id WHERE e.scope=?1 AND t.speaker=?2))",params![scope,user])?;
        tx.execute(
            "DELETE FROM transcripts WHERE scope=?1 AND speaker=?2",
            params![scope, user],
        )?;
        tx.execute("UPDATE scopes SET epoch=epoch+1 WHERE id=?1", [scope])?;
        event(&tx, scope, "scope_reset", None)?;
        tx.commit()?;
        Ok(())
    }

    pub fn person(&self, scope: &str, users: &[String], user_id: &str) -> Result<PersonDetail> {
        audience(&self.db, scope, users)?;
        let person = self
            .db
            .query_row(
                "SELECT user_id,display_name FROM people WHERE scope=?1 AND user_id=?2 AND allowed=1",
                params![scope, user_id],
                |r| {
                    Ok(Person {
                        id: r.get(0)?,
                        name: r.get(1)?,
                    })
                },
            )
            .optional()?
            .context("person not found or not authorized")?;
        let mut st = self.db.prepare("SELECT id,subject,kind,predicate,value,object_user,status,origin FROM memories WHERE scope=?1 AND (subject=?2 OR object_user=?2) ORDER BY id DESC LIMIT 500")?;
        let rows = st.query_map(params![scope, user_id], memory_row)?;
        Ok(PersonDetail {
            person,
            memories: rows.collect::<rusqlite::Result<Vec<_>>>()?,
        })
    }

    pub fn memory(&self, scope: &str, users: &[String], id: i64) -> Result<MemoryDetail> {
        audience(&self.db, scope, users)?;
        let memory = self
            .db
            .query_row(
                "SELECT id,subject,kind,predicate,value,object_user,status,origin FROM memories WHERE scope=?1 AND id=?2",
                params![scope, id],
                memory_row,
            )
            .optional()?
            .context("memory not found in scope")?;
        let mut st = self.db.prepare("SELECT e.transcript_id,t.speaker,t.at_ms,e.quote FROM evidence e JOIN transcripts t ON t.scope=e.scope AND t.id=e.transcript_id WHERE e.scope=?1 AND e.memory_id=?2 ORDER BY e.transcript_id")?;
        let rows = st.query_map(params![scope, id], |r| {
            Ok(EvidenceView {
                transcript_id: r.get(0)?,
                speaker: r.get(1)?,
                at_ms: r.get(2)?,
                quote: r.get(3)?,
            })
        })?;
        Ok(MemoryDetail {
            memory,
            evidence: rows.collect::<rusqlite::Result<Vec<_>>>()?,
        })
    }

    pub fn scopes(&self) -> Result<Vec<ScopeInfo>> {
        let mut st = self.db.prepare("SELECT s.id,s.epoch,(SELECT COUNT(*) FROM people p WHERE p.scope=s.id AND p.allowed=1),(SELECT COUNT(*) FROM memories m WHERE m.scope=s.id),COALESCE((SELECT MAX(seq) FROM events e WHERE e.scope=s.id),0) FROM scopes s ORDER BY s.id")?;
        let rows = st.query_map([], |r| {
            Ok(ScopeInfo {
                id: r.get(0)?,
                epoch: r.get(1)?,
                people: r.get(2)?,
                memories: r.get(3)?,
                last_event_seq: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn prune_transcripts(&mut self, before_ms: i64) -> Result<usize> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute("DELETE FROM transcripts WHERE at_ms < ?1", [before_ms])?;
        tx.commit()?;
        Ok(n)
    }

    pub fn prune_events(&mut self, before_ms: i64) -> Result<usize> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute("DELETE FROM events WHERE at_ms < ?1", [before_ms])?;
        tx.commit()?;
        Ok(n)
    }

    pub fn checkpoint_truncate(&mut self) -> Result<(i64, i64, i64)> {
        Ok(self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?)
    }

    pub fn prune(
        &mut self,
        transcript_before_ms: Option<i64>,
        event_before_ms: Option<i64>,
        checkpoint: bool,
        vacuum: bool,
    ) -> Result<PruneReport> {
        let mut out = PruneReport {
            transcripts_deleted: 0,
            events_deleted: 0,
            wal_checkpoint: None,
            vacuumed: false,
        };
        if let Some(ms) = transcript_before_ms {
            out.transcripts_deleted = self.prune_transcripts(ms)?;
        }
        if let Some(ms) = event_before_ms {
            out.events_deleted = self.prune_events(ms)?;
        }
        if checkpoint {
            out.wal_checkpoint = Some(self.checkpoint_truncate()?);
        }
        if vacuum {
            self.db.execute_batch("VACUUM")?;
            out.vacuumed = true;
        }
        Ok(out)
    }

    /// Compact copy of the live database (no WAL, no deleted pages).
    pub fn backup_to(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        ensure!(!path.exists(), "backup target already exists");
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let sql = format!(
            "VACUUM INTO '{}'",
            path.to_string_lossy().replace('\'', "''")
        );
        self.db.execute_batch(&sql)?;
        Ok(())
    }
}

/// Minimal store surface the brain worker needs, so it can run against the
/// DB actor instead of a directly owned connection.
pub trait BrainBackend {
    fn next_batch(
        &mut self,
        scope: &str,
        session: &str,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<Option<Batch>>;
    fn commit_batch(&mut self, batch: &Batch, proposal: &Proposal) -> Result<Commit>;
}

impl BrainBackend for Store {
    fn next_batch(
        &mut self,
        scope: &str,
        session: &str,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<Option<Batch>> {
        self.batch(scope, session, max_rows, max_bytes)
    }

    fn commit_batch(&mut self, batch: &Batch, proposal: &Proposal) -> Result<Commit> {
        self.commit(batch, proposal)
    }
}

pub trait Extractor {
    fn extract(&self, b: &Batch) -> Result<Proposal>;
}

pub struct LocalLlama {
    pub port: u16,
    pub timeout: Duration,
}

// Couple every short evidence quote to its own ID and speaker in the
// decoding grammar. A small model can select a source without retyping
// names, punctuation, or long Discord IDs. The transaction still verifies
// all of these fields against the current database, even for local output.
fn extraction_schema(batch: &Batch) -> Result<Value> {
    let mut schema: Value = serde_json::from_str(OUTPUT_SCHEMA)?;
    let item = &mut schema["properties"]["candidates"]["items"];
    let mut options = Vec::new();
    for row in &batch.new_transcripts {
        let mut choice = item.clone();
        let fields = &mut choice["properties"];
        fields["transcript_id"] = json!({"const":row.id});
        fields["subject"] = json!({"const":row.speaker});
        // Avoid expanding long transcripts into the grammar. They still
        // require an exact, bounded excerpt under the original schema.
        if row.text.len() <= 1024 {
            fields["quote"] = json!({"const":row.text});
        }
        // A relationship is the only kind with a second person. Constrain
        // this branch separately so an ordinary fact cannot name a target.
        let line = row.text.to_lowercase();
        let others: Vec<_> = batch
            .people
            .iter()
            .filter(|p| p.id != row.speaker)
            // Shared display names alone cannot identify a relationship.
            .filter(|p| {
                let name = p.name.trim().to_lowercase();
                (p.id.len() >= 17
                    && p.id.bytes().all(|c| c.is_ascii_digit())
                    && line
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|word| word == p.id))
                    || (!name.is_empty()
                        && line.match_indices(&name).any(|(i, _)| {
                            !line[..i].ends_with(char::is_alphanumeric)
                                && !line[i + name.len()..].starts_with(char::is_alphanumeric)
                        })
                        && batch
                            .people
                            .iter()
                            .filter(|x| x.name.trim().to_lowercase() == name)
                            .count()
                            == 1)
            })
            .map(|p| &p.id)
            .collect();
        if !others.is_empty() {
            let mut relationship = choice.clone();
            relationship["properties"]["kind"] = json!({"const":"relationship"});
            relationship["properties"]["object_user"] = json!({"enum":others});
            options.push(relationship);
        }
        let fields = &mut choice["properties"];
        fields["kind"]["enum"]
            .as_array_mut()
            .context("missing memory kinds")?
            .retain(|kind| kind != "relationship");
        fields["object_user"] = json!({"const":""});
        options.push(choice);
    }
    ensure!(!options.is_empty(), "no eligible evidence");
    *item = json!({"anyOf":options});
    Ok(schema)
}

#[test]
fn grammar_binds_evidence_to_its_speaker_and_excludes_old_context() {
    let transcript = |id, speaker: &str, text: &str| Transcript {
        id,
        speaker: speaker.to_string(),
        at_ms: 0,
        text: text.to_string(),
    };
    let batch = Batch {
        scope: "room".into(),
        session: "call".into(),
        epoch: 0,
        cursor: 9,
        high: 11,
        people: vec![
            Person {
                id: "a".into(),
                name: "Alex".into(),
            },
            Person {
                id: "b".into(),
                name: "Sam".into(),
            },
        ],
        context_only: vec![transcript(9, "a", "Old context")],
        new_transcripts: vec![
            transcript(10, "a", "Ich spiele Jazz mit Sam!"),
            transcript(11, "b", &"ä".repeat(513)),
        ],
        existing_memories: vec![],
    };
    let schema = extraction_schema(&batch).unwrap();
    let choices = &schema["properties"]["candidates"]["items"]["anyOf"];
    assert_eq!(choices.as_array().unwrap().len(), 3);
    assert_eq!(
        choices[0]["properties"]["object_user"]["enum"],
        json!(["b"])
    );
    let short = &choices[1]["properties"];
    assert_eq!(short["object_user"]["const"], "");
    assert_eq!(short["transcript_id"]["const"], 10);
    assert_eq!(short["subject"]["const"], "a");
    assert_eq!(short["quote"]["const"], "Ich spiele Jazz mit Sam!");
    assert_eq!(choices[2]["properties"]["quote"], json!({"type":"string"}));
    assert!(!schema.to_string().contains("Old context"));
}

impl Extractor for LocalLlama {
    fn extract(&self, b: &Batch) -> Result<Proposal> {
        self.run(b, None)
    }
}

/// Only the Studio launcher supplies a per-run capability. A separately
/// started Brain keeps its normal local extractor. Check both halves before
/// handing any transcript to the host, even if its port was taken over.
pub struct StudioExtractor {
    pub local: LocalLlama,
    pub key: String,
}

impl Extractor for StudioExtractor {
    fn extract(&self, b: &Batch) -> Result<Proposal> {
        self.local.run(b, Some(&self.key))
    }
}

impl LocalLlama {
    fn run(&self, b: &Batch, studio_key: Option<&str>) -> Result<Proposal> {
        let schema = extraction_schema(b)?;
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(self.timeout)
            .build()?;
        let body = json!({"messages":[{"role":"system","content":PROMPT},{"role":"user","content":serde_json::to_string(b)?}],"temperature":0.1,"max_tokens":2048,"stream":false,"chat_template_kwargs":{"enable_thinking":false},"response_format":{"type":"json_object","schema":schema}});
        let mut request = client.post(format!(
            "http://127.0.0.1:{}/v1/chat/completions",
            self.port
        ));
        if let Some(key) = studio_key {
            ensure!(key.len() == 64 && key.is_ascii(), "invalid Studio key");
            let (token, proof) = key.split_at(32);
            let host = || {
                client
                    .post("http://127.0.0.1:8765/api/brain/extract")
                    .bearer_auth(token)
            };
            let route: Value = host()
                .json(&json!({"probe":true}))
                .send()?
                .error_for_status()?
                .json()?;
            ensure!(route["proof"].as_str() == Some(proof), "Studio unavailable");
            if route["shared"] == true {
                request = host();
            } else {
                ensure!(route["shared"] == false, "unknown Brain route");
            }
        }
        let response: Value = request.json(&body).send()?.error_for_status()?.json()?;
        let c = &response["choices"][0];
        ensure!(
            c["finish_reason"].as_str() == Some("stop"),
            "incomplete model output"
        );
        let text = c["message"]["content"]
            .as_str()
            .context("missing model JSON")?;
        ensure!(text.len() < 65536, "model response too large");
        serde_json::from_str(text).context("invalid model JSON")
    }
}

/// One brain batch over any `BrainBackend`. On overflow the batch is split;
/// callers loop until `Ok(None)` when draining a backlog.
pub fn process_with<B: BrainBackend, E: Extractor + ?Sized>(
    store: &mut B,
    model: &E,
    scope: &str,
    session: &str,
) -> Result<Option<Commit>> {
    let mut rows = DEFAULT_BATCH_ROWS;
    loop {
        let Some(b) = store.next_batch(scope, session, rows, DEFAULT_BATCH_BYTES)? else {
            return Ok(None);
        };
        let p = model.extract(&b)?;
        if p.overflow {
            if b.new_transcripts.len() == 1 {
                bail!("single utterance overflow; review manually");
            }
            rows = (b.new_transcripts.len() / 2).max(1);
            continue;
        }
        return Ok(Some(store.commit_batch(&b, &p)?));
    }
}

/// A single background worker calls this after a timer/token/silence trigger.
pub fn process_once(
    store: &mut Store,
    model: &impl Extractor,
    scope: &str,
    session: &str,
) -> Result<Option<Commit>> {
    process_with(store, model, scope, session)
}
