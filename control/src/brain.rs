//! Live Brain event model, reducer and derived graph (control/docs/LIVE_BRAIN.md, LB0).
//!
//! The wire shape is exactly what `/api/brain/events` returns: the store's
//! `eventsSince` rows - `{seq, id, type, at, ...payload}` - so the polling
//! fallback and the SSE stream feed the same [`Reducer`]. The brain service's
//! snake_case events and its `/snapshot` projection are accepted too, with the
//! same defensive parsing. Everything here is data-only: no drawing, no
//! network.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde_json::Value;

use crate::graph::{EdgeMeta, GraphData, NodeMeta};

/// How many events the reducer retains. The graph keeps its derived state, so
/// evicting an old event never removes a node that later events did not touch.
pub const EVENT_CAP: usize = 500;

/// One brain event, deserialized from a `/api/brain/events` item.
///
/// Only fields the store actually emits are modelled; anything else lands in
/// [`BrainEvent::extra`] so a newer server cannot break an older UI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrainEvent {
    /// Monotonic event sequence (the outbox AUTOINCREMENT).
    pub seq: u64,
    /// Event id - or the affected item id, because `eventsSince` spreads the
    /// payload over the envelope and the payload's `id` wins.
    pub id: String,
    /// Event type, e.g. `MemoryCreated` (`type` on the wire).
    pub kind: String,
    /// Epoch milliseconds when the event was written.
    pub at: u64,
    /// Store scope, e.g. `guild:123`.
    pub scope: String,
    /// Profile kind of the affected item, e.g. `memory` or
    /// `memoryCandidate` (`kind` on the wire).
    pub profile: String,
    /// Property names the mutation touched.
    pub changed: Vec<String>,
    /// Affected item ids for bulk events (bulk delete, retrieval).
    pub ids: Vec<String>,
    /// Number of affected items when the event reports it.
    pub count: u64,
    /// Retrieval query, when the event is a retrieval.
    pub query: String,
    /// Retrieval category filter, when the event is a retrieval.
    pub category: String,
    /// Free-form reason, e.g. `all memories cleared`.
    pub reason: String,
    /// Documented contract fields (LIVE_BRAIN.md section 3) - tolerated and
    /// used when present, though the store does not emit all of them yet.
    pub memory: String,
    pub entity: String,
    pub person: String,
    pub character: String,
    pub source: String,
    pub refs: Vec<String>,
    /// Every field this version does not know about, kept verbatim.
    pub extra: BTreeMap<String, Value>,
}

fn take_str(fields: &mut BTreeMap<String, Value>, key: &str) -> String {
    match fields.remove(key) {
        Some(Value::String(s)) => s,
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn take_u64(fields: &mut BTreeMap<String, Value>, key: &str) -> u64 {
    match fields.remove(key) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn take_strs(fields: &mut BTreeMap<String, Value>, key: &str) -> Vec<String> {
    match fields.remove(key) {
        Some(Value::Array(items)) => items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        Some(Value::String(s)) => vec![s],
        _ => Vec::new(),
    }
}

/// Seconds or milliseconds from any source - always stored as epoch ms.
pub fn normalize_at(at: u64) -> u64 {
    if at > 0 && at < 100_000_000_000 { at * 1000 } else { at }
}

impl BrainEvent {
    /// Parse one event item. Returns `None` for anything that is not an event
    /// object (an empty envelope, a non-object, ...).
    pub fn from_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let mut fields: BTreeMap<String, Value> = obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let mut ev = BrainEvent {
            seq: take_u64(&mut fields, "seq"),
            kind: take_str(&mut fields, "type"),
            at: take_u64(&mut fields, "at"),
            ..BrainEvent::default()
        };
        if ev.kind.is_empty() {
            // The service calls it `kind`; the app's store calls the profile `kind`.
            ev.kind = take_str(&mut fields, "kind");
        } else {
            ev.profile = take_str(&mut fields, "kind");
        }
        ev.id = take_str(&mut fields, "id");
        ev.scope = take_str(&mut fields, "scope");
        ev.changed = take_strs(&mut fields, "changed");
        ev.ids = take_strs(&mut fields, "ids");
        ev.count = take_u64(&mut fields, "count");
        ev.query = take_str(&mut fields, "query");
        ev.category = take_str(&mut fields, "category");
        ev.reason = take_str(&mut fields, "reason");
        ev.memory = take_str(&mut fields, "memory");
        ev.entity = take_str(&mut fields, "entity");
        ev.person = take_str(&mut fields, "person");
        ev.character = take_str(&mut fields, "character");
        ev.source = take_str(&mut fields, "source");
        ev.refs = take_strs(&mut fields, "refs");
        if ev.at == 0 {
            for key in ["at_ms", "created_at", "createdAt", "timestamp", "time"] {
                let at = take_u64(&mut fields, key);
                if at > 0 {
                    ev.at = at;
                    break;
                }
            }
        }
        ev.at = normalize_at(ev.at);
        // Id aliases: keep the graph fed even when a payload names the item by role.
        let alias = |fields: &BTreeMap<String, Value>, key: &str| {
            fields.get(key).and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
        };
        let memory_id = alias(&fields, "memory_id");
        let entity_id = alias(&fields, "entity_id");
        let person_id = alias(&fields, "person_id");
        if ev.id.is_empty() {
            ev.id = memory_id.clone().or_else(|| entity_id.clone()).or_else(|| person_id.clone()).unwrap_or_default();
        }
        if ev.memory.is_empty() {
            ev.memory = memory_id.clone().unwrap_or_default();
        }
        if ev.entity.is_empty() {
            ev.entity = entity_id.clone().unwrap_or_default();
        }
        if ev.person.is_empty() {
            ev.person = person_id.clone().unwrap_or_default();
        }
        if let Some(memory_id) = memory_id {
            let reference = if memory_id.starts_with("memory:") { memory_id } else { format!("memory:{memory_id}") };
            if !ev.refs.contains(&reference) {
                ev.refs.push(reference);
            }
        }
        if let Some(person_id) = person_id {
            // Person events may carry a local row UUID here. Do not turn that
            // into a graph person: userId is the canonical Discord identity.
            if !matches!(ev.kind.as_str(), "PersonSeen" | "person_seen" | "person_changed") {
                let reference = if person_id.starts_with("person:") { person_id } else { format!("person:{person_id}") };
                if !ev.refs.contains(&reference) {
                    ev.refs.push(reference);
                }
            }
        }
        ev.extra = fields;
        if ev.kind.is_empty() && ev.seq == 0 {
            return None;
        }
        Some(ev)
    }

    /// The item this event is about, when it names one.
    pub fn primary_id(&self) -> Option<&str> {
        if !self.id.is_empty() {
            Some(&self.id)
        } else if !self.memory.is_empty() {
            Some(&self.memory)
        } else if !self.entity.is_empty() {
            Some(&self.entity)
        } else {
            None
        }
    }

    /// One-line activity text, mirroring the Brain timeline.
    pub fn summary(&self) -> String {
        match self.kind.as_str() {
            "MemoryCreated" | "memory_created" => "Memory stored".to_string(),
            "MemoryUpdated" | "memory_updated" => format!("Memory updated ({})", self.changed.join(", ")),
            "MemoryArchived" | "memory_archived" => "Memory archived".to_string(),
            "MemoryDeleted" | "memory_deleted" => format!("Memory deleted ({})", if self.count > 0 { self.count } else { 1 }),
            "MemoryRetrieved" | "memory_retrieved" => format!("Retrieved {} memories", self.count),
            "PersonSeen" | "person_seen" => {
                let who = self.person_key().unwrap_or_default();
                if who.is_empty() { "Person seen".to_string() } else { format!("Saw {who}") }
            }
            "EntityCreated" | "EntityUpdated" | "EntityDeleted" => {
                let what = if self.profile.is_empty() { "entity" } else { &self.profile };
                format!("{} {}", what, self.kind.trim_start_matches("Entity").to_lowercase())
            }
            "person_changed" => "Person updated".to_string(),
            "memory_proposed" => "Memory proposed - review".to_string(),
            "memory_approved" => "Memory approved".to_string(),
            "memory_rejected" => "Memory rejected".to_string(),
            "memory_evidence_added" => "Memory evidence added".to_string(),
            "batch_committed" => format!("Batch committed ({})", if self.count > 0 { self.count } else { 1 }),
            "scope_reset" => "Scope reset - resyncing".to_string(),
            other => {
                // Unknown types still show their human-readable payload line.
                let detail = self.extra.get("summary")
                    .or_else(|| self.extra.get("text"))
                    .or_else(|| self.extra.get("transcript"))
                    .and_then(|v| v.as_str());
                match detail {
                    Some(detail) => format!("{other} · {detail}"),
                    None => other.to_string(),
                }
            }
        }
    }

    /// Identity is the Discord user ID, never a display name or local row UUID.
    pub fn discord_person_id(&self) -> Option<String> {
        let explicit = self.extra.get("userId").or_else(|| self.extra.get("user_id"))
            .and_then(|v| match v { Value::String(s) => Some(s.clone()), Value::Number(n) => Some(n.to_string()), _ => None });
        let raw = explicit.or_else(|| (!self.person.is_empty()).then(|| self.person.clone()))?;
        let id = raw.strip_prefix("person:").unwrap_or(&raw);
        if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) { return None; }
        Some(id.to_string())
    }

    /// Human-readable name for activity text; it is not an identity key.
    pub fn person_key(&self) -> Option<String> {
        self.extra.get("name").or_else(|| self.extra.get("label")).and_then(|v| v.as_str())
            .filter(|s| !s.is_empty()).map(str::to_string)
            .or_else(|| self.discord_person_id())
    }

    /// A short activity badge: MEMORY, RECALL, PERSON, REVIEW, EVENT.
    pub fn badge(&self) -> &'static str {
        let kind = self.kind.to_ascii_lowercase();
        if kind.contains("retrieved") || kind == "memory_retrieved" {
            "RECALL"
        } else if kind.contains("candidate") || kind == "memory_proposed" {
            "REVIEW"
        } else if kind.contains("person") {
            "PERSON"
        } else if kind.contains("memory") {
            "MEMORY"
        } else if kind.contains("entity") {
            "ENTITY"
        } else {
            "EVENT"
        }
    }
}

/// Node kinds the graph view can draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKind {
    /// The AI itself, always present once an identity is known.
    SelfNode,
    Memory,
    Entity,
    /// A proposed memory waiting for approval.
    Candidate,
    /// A person that was seen/spoken to.
    Person,
    Topic,
    Query,
    Decision,
}

impl NodeKind {
    /// Map a wire kind defensively; unknown kinds stay visible as generic entities.
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "self" | "character" | "bot" | "assistant" | "haru" | "ai" => NodeKind::SelfNode,
            "person" | "user" | "people" | "discord_user" | "member" => NodeKind::Person,
            "memory" | "fact" | "item" | "preference" | "interest" | "experience" | "project" | "goal" => NodeKind::Memory,
            "topic" | "tag" | "theme" | "cluster" => NodeKind::Topic,
            "candidate" | "review" | "memory_candidate" | "memorycandidate" | "proposal" | "pending" => NodeKind::Candidate,
            "decision" | "resolution" => NodeKind::Decision,
            "query" | "retrieval" | "search" => NodeKind::Query,
            _ => NodeKind::Entity,
        }
    }

    /// Short human name for menus and the inspector.
    pub fn label(self) -> &'static str {
        match self {
            NodeKind::SelfNode => "Self",
            NodeKind::Memory => "Memory",
            NodeKind::Entity => "Entity",
            NodeKind::Candidate => "Review",
            NodeKind::Person => "Person",
            NodeKind::Topic => "Topic",
            NodeKind::Query => "Query",
            NodeKind::Decision => "Decision",
        }
    }
}

/// Edge kinds the event reducer knows how to name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeKind {
    Retrieved,
    Candidate,
    Resolution,
    Reference,
    Seen,
}

impl EdgeKind {
    pub fn key(self) -> &'static str {
        match self {
            EdgeKind::Retrieved => "retrieved",
            EdgeKind::Candidate => "candidate",
            EdgeKind::Resolution => "resolution",
            EdgeKind::Reference => "reference",
            EdgeKind::Seen => "seen",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphNode {
    pub id: String,
    pub kind: NodeKind,
    pub label: String,
    pub last_seq: u64,
    pub archived: bool,
    /// `approved` / `rejected` once a candidate was resolved.
    pub state: Option<String>,
    /// Wire subtype: memory kind, `discord-user`, `tag`, ...
    pub subtype: String,
    /// Last update, epoch ms.
    pub at: u64,
    /// Real degree or memory count, never an invented importance.
    pub weight: u32,
    /// Review status (`review`, `active`, `archived`, ...).
    pub status: String,
    /// Avatar reference when the source provides one.
    pub avatar: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
    /// How often this edge was observed (retrieval hits accumulate).
    pub weight: u32,
    pub last_seq: u64,
}

/// Small derived graph: nodes keyed by their stable id, plus edges from
/// snapshots, retrieval, candidate and resolution events. Data only.
#[derive(Clone, Debug, Default)]
pub struct Graph {
    nodes: BTreeMap<String, GraphNode>,
    edges: BTreeMap<(String, String, String), GraphEdge>,
    /// Highest sequence folded in - the graph's data revision.
    revision: u64,
    /// Haru's display name, kept for the self node across snapshot reloads.
    self_name: String,
}

impl Graph {
    fn ensure(&mut self, id: &str, kind: NodeKind, label: String, seq: u64) -> &mut GraphNode {
        let node = self.nodes.entry(id.to_string()).or_insert_with(|| GraphNode {
            id: id.to_string(),
            kind,
            label: String::new(),
            last_seq: 0,
            archived: false,
            state: None,
            subtype: String::new(),
            at: 0,
            weight: 0,
            status: String::new(),
            avatar: String::new(),
        });
        node.kind = kind;
        node.last_seq = node.last_seq.max(seq);
        if node.label.is_empty() {
            node.label = label;
        }
        self.revision = self.revision.max(seq);
        node
    }

    fn link(&mut self, from: &str, to: &str, kind: EdgeKind, seq: u64) {
        let key = (from.to_string(), to.to_string(), kind.key().to_string());
        let edge = self.edges.entry(key).or_insert_with(|| GraphEdge {
            from: from.to_string(),
            to: to.to_string(),
            kind: kind.key().to_string(),
            weight: 0,
            last_seq: seq,
        });
        edge.weight = edge.weight.saturating_add(1);
        edge.last_seq = edge.last_seq.max(seq);
        self.revision = self.revision.max(seq);
    }

    fn unlink(&mut self, from: &str, to: &str, kind: EdgeKind) {
        self.edges.remove(&(from.to_string(), to.to_string(), kind.key().to_string()));
    }

    fn remove(&mut self, id: &str) {
        self.nodes.remove(id);
        self.edges.retain(|(from, to, _), _| from != id && to != id);
    }

    /// Highest sequence folded into this graph.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Keep the self node labelled with the AI's own name.
    pub fn set_self(&mut self, name: &str) {
        if !name.is_empty() {
            self.self_name = name.to_string();
        }
        let label = if self.self_name.is_empty() { "self".to_string() } else { self.self_name.clone() };
        let node = self.ensure("self", NodeKind::SelfNode, label.clone(), 0);
        node.label = label;
    }

    /// Replace the whole graph with a `/snapshot` (or legacy `/api/brain/graph`)
    /// projection. Returns the revision the snapshot represents.
    pub fn apply_snapshot(&mut self, value: &Value) -> Option<u64> {
        let root = snapshot_root(value)?;
        let revision = root.get("revision").and_then(as_u64).unwrap_or(0);
        self.nodes.clear();
        self.edges.clear();
        if let Some(rows) = root.get("nodes").and_then(Value::as_array) {
            for raw in rows {
                let Some(node) = parse_snapshot_node(raw, revision) else { continue };
                self.nodes.insert(node.id.clone(), node);
            }
        }
        let known: HashSet<String> = self.nodes.keys().cloned().collect();
        if let Some(rows) = root.get("edges").and_then(Value::as_array) {
            for raw in rows {
                let Some((from, to, kind, weight)) = parse_snapshot_edge(raw) else { continue };
                // Only real, present entities: a dangling edge is dropped, not invented.
                if !known.contains(&from) || !known.contains(&to) {
                    continue;
                }
                let key = (from.clone(), to.clone(), kind.clone());
                let edge = self.edges.entry(key).or_insert_with(|| GraphEdge {
                    from,
                    to,
                    kind,
                    weight: 0,
                    last_seq: revision,
                });
                edge.weight = edge.weight.saturating_add(weight.max(1));
            }
        }
        // Character-centric projection: Haru is always the center, and when the
        // snapshot carries no self relations at all, each known person gets the
        // real "Haru knows this person" edge (the same projection the Node
        // bridge already makes).
        self.set_self("");
        let has_self_edge = self.edges.keys().any(|(from, to, _)| from == "self" || to == "self");
        if !has_self_edge {
            let people: Vec<String> = self
                .nodes
                .values()
                .filter(|n| n.kind == NodeKind::Person)
                .map(|n| n.id.clone())
                .collect();
            for person in people {
                let from = "self".to_string();
                let to = person;
                let kind = "self-person".to_string();
                let key = (from.clone(), to.clone(), kind.clone());
                self.edges.entry(key).or_insert_with(|| GraphEdge { from, to, kind, weight: 1, last_seq: revision });
            }
        }
        self.revision = self.revision.max(revision);
        Some(revision)
    }

    /// Fold one event into the graph.
    pub fn apply(&mut self, ev: &BrainEvent) {
        let seq = ev.seq;
        match ev.kind.as_str() {
            "MemoryCreated" | "MemoryUpdated" | "MemoryArchived" | "MemoryDeleted"
            | "memory_created" | "memory_updated" | "memory_archived" | "memory_deleted" => {
                if ev.kind.ends_with("Deleted") || ev.kind.ends_with("deleted") {
                    if let Some(id) = ev.primary_id() {
                        self.remove(id);
                    }
                    for id in &ev.ids {
                        self.remove(id);
                    }
                } else if let Some(id) = ev.primary_id() {
                    let archived = ev.kind.ends_with("Archived") || ev.kind.ends_with("archived");
                    let node = self.ensure(id, NodeKind::Memory, short(id), seq);
                    node.archived = archived;
                    node.at = node.at.max(ev.at);
                    // The stored memory's own category, when the payload has one.
                    if !ev.category.is_empty() {
                        node.subtype = ev.category.clone();
                    }
                }
            }
            "MemoryRetrieved" | "memory_retrieved" => {
                let (anchor, kind, label) = if !ev.query.is_empty() {
                    (format!("query:{}", ev.query), NodeKind::Query, ev.query.clone())
                } else if !ev.category.is_empty() {
                    (format!("topic:{}", ev.category), NodeKind::Topic, ev.category.clone())
                } else {
                    ("query:*".to_string(), NodeKind::Query, "retrieval".to_string())
                };
                self.ensure(&anchor, kind, label, seq);
                for id in &ev.ids {
                    self.ensure(id, NodeKind::Memory, short(id), seq);
                    self.link(&anchor, id, EdgeKind::Retrieved, seq);
                }
            }
            "EntityCreated" | "EntityUpdated" | "EntityDeleted" => {
                if let Some(id) = ev.primary_id() {
                    let candidate = ev.profile == "memoryCandidate";
                    let decision = ev.changed.iter().find(|c| *c == "approved" || *c == "rejected").cloned();
                    if ev.kind == "EntityDeleted" && !candidate {
                        self.remove(id);
                    } else {
                        let label = format!("{}:{}", if ev.profile.is_empty() { "entity" } else { &ev.profile }, short(id));
                        let node = self.ensure(id, if candidate { NodeKind::Candidate } else { NodeKind::Entity }, label, seq);
                        if let Some(decision) = decision {
                            node.state = Some(decision.clone());
                            let target = format!("decision:{decision}");
                            self.ensure(&target, NodeKind::Decision, decision, seq);
                            self.unlink(id, "decision:pending", EdgeKind::Candidate);
                            self.link(id, &target, EdgeKind::Resolution, seq);
                        } else if candidate && ev.kind == "EntityCreated" {
                            self.ensure("decision:pending", NodeKind::Decision, "pending".to_string(), seq);
                            self.link(id, "decision:pending", EdgeKind::Candidate, seq);
                        }
                    }
                }
            }
            "PersonSeen" | "person_seen" | "person_changed" => {
                if let Some(user_id) = ev.discord_person_id() {
                    let id = format!("person:{user_id}");
                    let name = ev.person_key().unwrap_or_else(|| user_id.clone());
                    self.set_self("");
                    let node = self.ensure(&id, NodeKind::Person, name.clone(), seq);
                    node.label = name;
                    node.at = node.at.max(ev.at);
                    self.link("self", &id, EdgeKind::Seen, seq);
                }
            }
            "memory_proposed" => {
                if let Some(id) = ev.primary_id() {
                    let node = self.ensure(id, NodeKind::Candidate, short(id), seq);
                    node.status = "review".to_string();
                    node.at = node.at.max(ev.at);
                    self.ensure("decision:pending", NodeKind::Decision, "pending".to_string(), seq);
                    self.link(id, "decision:pending", EdgeKind::Candidate, seq);
                }
            }
            "memory_approved" | "memory_rejected" => {
                if let Some(id) = ev.primary_id() {
                    let approved = ev.kind == "memory_approved";
                    let node = self.ensure(id, if approved { NodeKind::Memory } else { NodeKind::Candidate }, short(id), seq);
                    node.status = if approved { "active".to_string() } else { "rejected".to_string() };
                    node.state = Some(if approved { "approved".to_string() } else { "rejected".to_string() });
                    let target = if approved { "decision:approved" } else { "decision:rejected" };
                    self.ensure(target, NodeKind::Decision, if approved { "approved" } else { "rejected" }.to_string(), seq);
                    self.unlink(id, "decision:pending", EdgeKind::Candidate);
                    self.link(id, target, EdgeKind::Resolution, seq);
                }
            }
            "memory_evidence_added" => {
                if let Some(id) = ev.primary_id() {
                    let node = self.ensure(id, NodeKind::Memory, short(id), seq);
                    node.at = node.at.max(ev.at);
                }
            }
            "batch_committed" => {
                for id in &ev.ids {
                    let node = self.ensure(id, NodeKind::Memory, short(id), seq);
                    node.at = node.at.max(ev.at);
                }
            }
            _ => {}
        }
        // Documented contract refs (topic:rust, mem_..., person:...): generic edges.
        if let Some(id) = ev.primary_id() {
            for reference in &ev.refs {
                let kind = if reference.starts_with("topic:") {
                    NodeKind::Topic
                } else if reference.starts_with("mem_") || reference.starts_with("memory:") {
                    NodeKind::Memory
                } else if reference.starts_with("person:") {
                    NodeKind::Person
                } else {
                    NodeKind::Entity
                };
                self.ensure(reference, kind, reference.clone(), seq);
                self.link(id, reference, EdgeKind::Reference, seq);
            }
        }
        self.revision = self.revision.max(seq);
    }

    #[allow(dead_code)] // consumed by the inspector; exercised by the reducer tests
    pub fn node(&self, id: &str) -> Option<&GraphNode> {
        self.nodes.get(id)
    }

    #[allow(dead_code)] // the graph view mirrors these; exercised by the reducer tests
    pub fn nodes(&self) -> impl Iterator<Item = &GraphNode> {
        self.nodes.values()
    }

    #[allow(dead_code)] // the graph view mirrors these; exercised by the reducer tests
    pub fn edges(&self) -> impl Iterator<Item = &GraphEdge> {
        self.edges.values()
    }

    #[allow(dead_code)] // shown by the Brain workspace; exercised by the reducer tests
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    #[allow(dead_code)] // shown by the Brain workspace; exercised by the reducer tests
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// The graph in the engine's input shape, with degrees as real weights.
    pub fn data(&self) -> GraphData {
        let mut degree: HashMap<&str, u32> = HashMap::new();
        for edge in self.edges.values() {
            *degree.entry(edge.from.as_str()).or_default() += 1;
            *degree.entry(edge.to.as_str()).or_default() += 1;
        }
        GraphData {
            revision: self.revision,
            nodes: self
                .nodes
                .values()
                .map(|n| NodeMeta {
                    id: n.id.clone(),
                    kind: n.kind,
                    label: n.label.clone(),
                    subtitle: if n.subtype.is_empty() { n.status.clone() } else { n.subtype.clone() },
                    status: n.status.clone(),
                    at: n.at,
                    // A folder's weight counts descendant memories. The
                    // incoming edge to its parent isn't another memory.
                    weight: if n.kind == NodeKind::Topic && n.id.starts_with("folder:") { n.weight }
                        else { n.weight.max(degree.get(n.id.as_str()).copied().unwrap_or(0)) },
                })
                .collect(),
            edges: self
                .edges
                .values()
                .map(|e| EdgeMeta { from: e.from.clone(), to: e.to.clone(), kind: e.kind.clone(), weight: e.weight })
                .collect(),
        }
    }
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

fn as_u64(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)).or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn text_of(v: &Value, keys: &[&str]) -> String {
    for key in keys {
        match v.get(*key) {
            Some(Value::String(s)) if !s.is_empty() => return s.clone(),
            Some(Value::Number(n)) => return n.to_string(),
            _ => {}
        }
    }
    String::new()
}

fn num_of(v: &Value, keys: &[&str]) -> u64 {
    for key in keys {
        if let Some(n) = v.get(*key).and_then(as_u64) {
            return n;
        }
    }
    0
}

/// The object carrying `nodes`: the root, or one of the envelopes a bridge or
/// the service may wrap it in.
fn snapshot_root(value: &Value) -> Option<&Value> {
    let candidates = [value, &value["snapshot"], &value["data"], &value["data"]["snapshot"], &value["graph"]];
    candidates.into_iter().find(|v| v.get("nodes").is_some_and(Value::is_array))
}

fn clean_text(raw: &str, limit: usize) -> String {
    let flat = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let mut out: String = flat.chars().take(limit).collect();
    if let Some(cut) = out.rfind(' ') {
        out.truncate(cut);
    }
    out.push('…');
    out
}

fn parse_snapshot_node(raw: &Value, revision: u64) -> Option<GraphNode> {
    let id = text_of(raw, &["id", "node_id", "nodeId", "key"]);
    if id.is_empty() {
        return None;
    }
    let kind_raw = text_of(raw, &["kind", "type", "node_type", "nodeType", "category"]);
    let kind = if id == "self" || id.starts_with("self:") { NodeKind::SelfNode } else { NodeKind::parse(&kind_raw) };
    let label_raw = text_of(raw, &["label", "name", "title", "displayName", "content", "value", "summary"]);
    let label = if label_raw.is_empty() { clean_text(&id, 48) } else { clean_text(&label_raw, 90) };
    let status = text_of(raw, &["status", "state", "review", "reviewStatus"]);
    Some(GraphNode {
        id,
        kind,
        label,
        last_seq: revision,
        archived: status == "archived" || status == "deleted",
        state: None,
        subtype: text_of(raw, &["subtype", "memory_kind", "memoryKind", "category", "role"]),
        at: normalize_at(num_of(raw, &["at", "updated", "updated_at", "updatedAt", "created", "created_at", "createdAt", "timestamp", "lastSeen"])),
        weight: num_of(raw, &["weight", "degree", "count"]).min(u32::MAX as u64) as u32,
        status,
        avatar: text_of(raw, &["avatar", "avatarUrl", "avatar_url", "image", "imageUrl", "icon"]),
    })
}

fn parse_snapshot_edge(raw: &Value) -> Option<(String, String, String, u32)> {
    let from = text_of(raw, &["from", "source", "src", "from_id", "fromId"]);
    let to = text_of(raw, &["to", "target", "dst", "to_id", "toId"]);
    if from.is_empty() || to.is_empty() {
        return None;
    }
    let kind = text_of(raw, &["kind", "type", "rel", "relation", "label"]);
    let kind = if kind.is_empty() { "link".to_string() } else { kind.to_ascii_lowercase().replace([' ', '-'], "_") };
    let weight = num_of(raw, &["weight", "count", "hits"]).max(1).min(u32::MAX as u64) as u32;
    Some((from, to, kind, weight))
}

/// Bounded, deduplicated event log plus the graph derived from it.
#[derive(Debug, Default)]
pub struct Reducer {
    events: VecDeque<BrainEvent>,
    seen: HashSet<u64>,
    /// Highest sequence evicted from the window: anything at or below it was
    /// already applied once and is dropped on replay.
    floor: u64,
    since: u64,
    graph: Graph,
    /// Revision of the last snapshot; older replayed events are already in it.
    snapshot_rev: u64,
    /// A `scope_reset` (or a detected gap) asked for a fresh snapshot.
    resync: bool,
}

impl Reducer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Highest sequence applied - the `since` cursor for reconnects.
    pub fn since(&self) -> u64 {
        self.since
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Newest-first view for the activity list.
    pub fn recent(&self, limit: usize) -> impl Iterator<Item = &BrainEvent> {
        self.events.iter().rev().take(limit)
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// Keep the graph's self node labelled with the AI's own name.
    pub fn set_self(&mut self, name: &str) {
        self.graph.set_self(name);
    }

    /// Revision of the applied snapshot (0 when none).
    pub fn snapshot_rev(&self) -> u64 {
        self.snapshot_rev
    }

    /// Whether a fresh snapshot is needed (scope reset or a detected gap).
    pub fn needs_resync(&self) -> bool {
        self.resync
    }

    /// Ask for a fresh snapshot on the next poll.
    pub fn request_resync(&mut self) {
        self.resync = true;
    }

    /// Drop scoped content before a permission recheck or reconnect.
    pub fn invalidate_scope(&mut self) {
        self.graph.nodes.clear();
        self.graph.edges.clear();
        self.graph.revision = 0;
        self.events.clear();
        self.seen.clear();
        self.floor = 0;
        self.since = 0;
        self.snapshot_rev = 0;
        self.resync = true;
    }

    /// Replace the graph with a snapshot. The event log is kept for the activity feed.
    pub fn apply_snapshot(&mut self, value: &Value) -> bool {
        let Some(revision) = self.graph.apply_snapshot(value) else { return false };
        self.snapshot_rev = revision;
        self.since = self.since.max(revision);
        self.resync = false;
        true
    }

    /// Apply one event. Returns false for a duplicate, an invalid event, or one
    /// older than the retained window (already applied and evicted).
    pub fn push(&mut self, ev: BrainEvent) -> bool {
        if ev.seq == 0 || !self.seen.insert(ev.seq) {
            return false;
        }
        if ev.seq <= self.floor {
            self.seen.remove(&ev.seq);
            return false;
        }
        // A snapshot already contains everything up to its revision; replaying
        // older events must not duplicate nodes.
        if ev.seq > self.snapshot_rev && ev.source != "brain-service" {
            self.graph.apply(&ev);
        }
        if ev.kind == "person_changed" && ev.discord_person_id().is_none() {
            // Some service events carry no identity; refresh instead of guessing.
            self.resync = true;
        }
        // Service events contain IDs only, not the current node text/status.
        // Refresh from the same scoped source rather than inventing details.
        if ev.source == "brain-service" && ev.seq > self.snapshot_rev { self.resync = true; }
        if matches!(ev.kind.as_str(), "scope_reset" | "ScopeReset") {
            self.resync = true;
        }
        self.since = self.since.max(ev.seq);
        // Keep seq order even when a reconnect replays events out of order.
        let at = self.events.partition_point(|e| e.seq < ev.seq);
        self.events.insert(at, ev);
        while self.events.len() > EVENT_CAP {
            if let Some(old) = self.events.pop_front() {
                self.floor = self.floor.max(old.seq);
                self.seen.remove(&old.seq);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(value: Value) -> BrainEvent {
        BrainEvent::from_json(&value).expect("parses")
    }

    #[test]
    fn invalidation_discards_cached_scoped_graph_and_event_data() {
        let mut reducer=Reducer::new();
        assert!(reducer.apply_snapshot(&json!({"revision": 4, "nodes": [{"id":"person:1","kind":"person","label":"Private"}], "edges": []})));
        reducer.push(event(json!({"seq":5,"kind":"person_changed","source":"brain-service"})));
        reducer.invalidate_scope();
        assert_eq!(reducer.graph().node_count(),0);
        assert_eq!(reducer.len(),0);
        assert_eq!(reducer.since(),0);
        assert!(reducer.needs_resync());
    }

    #[test]
    fn service_events_trigger_snapshot_refresh_without_inventing_nodes() {
        let mut reducer=Reducer::new();
        assert!(reducer.apply_snapshot(&json!({"revision": 4, "nodes": [], "edges": []})));
        let ev=event(json!({"seq": 5, "kind": "memory_proposed", "entity_id": 7, "at_ms": 1796671200000u64, "source": "brain-service"}));
        assert_eq!(ev.at,1796671200000u64);
        assert!(reducer.push(ev));
        assert!(reducer.needs_resync());
        assert!(!reducer.graph().nodes.contains_key("7"));
        assert!(reducer.apply_snapshot(&json!({"revision":5,"nodes":[{"id":"memory:7","kind":"memory","label":"Real value"}],"edges":[]})));
        assert!(!reducer.needs_resync());
        assert!(reducer.graph().nodes.contains_key("memory:7"));
    }

    #[test]
    fn parses_the_store_shape() {
        let ev = event(json!({
            "seq": 7, "id": "mem-1", "type": "MemoryCreated", "at": 1_796_671_209_366u64,
            "scope": "guild:1", "kind": "memory", "changed": ["text", "category"]
        }));
        assert_eq!(ev.seq, 7);
        assert_eq!(ev.id, "mem-1");
        assert_eq!(ev.kind, "MemoryCreated");
        assert_eq!(ev.profile, "memory");
        assert_eq!(ev.changed, vec!["text", "category"]);
        assert_eq!(ev.at, 1_796_671_209_366);
    }

    #[test]
    fn tolerates_unknown_fields_and_rejects_non_events() {
        let ev = event(json!({ "seq": 2, "type": "MemoryCreated", "future": { "nested": true } }));
        assert!(ev.extra.contains_key("future"));
        assert!(BrainEvent::from_json(&json!({})).is_none());
        assert!(BrainEvent::from_json(&json!("nope")).is_none());
    }

    #[test]
    fn parses_the_service_event_shape() {
        let ev = event(json!({
            "seq": 9, "kind": "memory_approved", "at": 1_796_671_209, "scope": "guild:1",
            "memory_id": "42", "person_id": "7"
        }));
        assert_eq!(ev.kind, "memory_approved");
        assert_eq!(ev.id, "42");
        assert_eq!(ev.memory, "42");
        // Seconds are normalized to milliseconds; ids become references.
        assert_eq!(ev.at, 1_796_671_209_000);
        assert!(ev.refs.contains(&"memory:42".to_string()));
        assert!(ev.refs.contains(&"person:7".to_string()));
    }

    #[test]
    fn rejects_duplicate_sequences() {
        let mut reducer = Reducer::new();
        let ev = event(json!({ "seq": 3, "id": "m1", "type": "MemoryCreated" }));
        assert!(reducer.push(ev.clone()));
        assert!(!reducer.push(ev));
        assert_eq!(reducer.len(), 1);
        assert_eq!(reducer.since(), 3);
    }

    #[test]
    fn orders_out_of_order_events() {
        let mut reducer = Reducer::new();
        for seq in [3, 1, 2] {
            assert!(reducer.push(event(json!({ "seq": seq, "id": format!("m{seq}"), "type": "MemoryCreated" }))));
        }
        let seqs: Vec<u64> = reducer.events.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![1, 2, 3]);
        assert_eq!(reducer.since(), 3);
    }

    #[test]
    fn caps_retained_events() {
        let mut reducer = Reducer::new();
        for seq in 1..=EVENT_CAP as u64 + 25 {
            reducer.push(event(json!({ "seq": seq, "type": "MemoryRetrieved" })));
        }
        assert_eq!(reducer.len(), EVENT_CAP);
        assert_eq!(reducer.recent(1).next().unwrap().seq, EVENT_CAP as u64 + 25);
        assert_eq!(reducer.events.front().unwrap().seq, 26);
    }

    #[test]
    fn builds_memory_nodes_and_retrieval_edges() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({ "seq": 1, "id": "m1", "type": "MemoryCreated", "kind": "memory" })));
        reducer.push(event(json!({ "seq": 2, "id": "m2", "type": "MemoryCreated", "kind": "memory" })));
        reducer.push(event(json!({ "seq": 3, "type": "MemoryRetrieved", "ids": ["m1", "m2"], "count": 2, "query": "rust" })));
        reducer.push(event(json!({ "seq": 4, "type": "MemoryRetrieved", "ids": ["m1"], "count": 1, "query": "rust" })));
        let graph = reducer.graph();
        assert_eq!(graph.node_count(), 3);
        assert_eq!(graph.node("query:rust").unwrap().kind, NodeKind::Query);
        let edge = graph.edges().find(|e| e.from == "query:rust" && e.to == "m1").unwrap();
        assert_eq!(edge.kind, "retrieved");
        assert_eq!(edge.weight, 2);
    }

    #[test]
    fn candidate_resolution_rewires_the_decision_edge() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({ "seq": 1, "id": "c1", "type": "EntityCreated", "kind": "memoryCandidate" })));
        assert!(reducer.graph().edges().any(|e| e.kind == "candidate" && e.to == "decision:pending"));
        reducer.push(event(json!({ "seq": 2, "id": "c1", "type": "EntityDeleted", "kind": "memoryCandidate", "changed": ["approved"] })));
        let graph = reducer.graph();
        assert_eq!(graph.node("c1").unwrap().state.as_deref(), Some("approved"));
        assert!(graph.edges().any(|e| e.kind == "resolution" && e.to == "decision:approved"));
        assert!(!graph.edges().any(|e| e.kind == "candidate" && e.to == "decision:pending"));
    }

    #[test]
    fn delete_removes_the_node_and_its_edges() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({ "seq": 1, "id": "m1", "type": "MemoryCreated" })));
        reducer.push(event(json!({ "seq": 2, "type": "MemoryRetrieved", "ids": ["m1"], "query": "x" })));
        assert_eq!(reducer.graph().edge_count(), 1);
        reducer.push(event(json!({ "seq": 3, "id": "m1", "type": "MemoryDeleted" })));
        assert!(reducer.graph().node("m1").is_none());
        assert_eq!(reducer.graph().edge_count(), 0);
    }

    #[test]
    fn archive_marks_the_node() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({ "seq": 1, "id": "m1", "type": "MemoryArchived" })));
        assert!(reducer.graph().node("m1").unwrap().archived);
    }

    #[test]
    fn contract_refs_become_edges() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({ "seq": 1, "id": "m1", "type": "MemoryUpdated", "refs": ["topic:rust", "person:alex"] })));
        let graph = reducer.graph();
        assert_eq!(graph.node("topic:rust").unwrap().kind, NodeKind::Topic);
        assert!(graph.edges().any(|e| e.kind == "reference" && e.to == "person:alex"));
    }

    #[test]
    fn person_seen_connects_to_self() {
        let mut reducer = Reducer::new();
        reducer.set_self("Nova");
        reducer.push(event(json!({ "seq": 1, "type": "PersonSeen", "userId": "123", "name": "Alex" })));
        let graph = reducer.graph();
        assert_eq!(graph.node("self").unwrap().label, "Nova");
        assert_eq!(graph.node("person:123").unwrap().label, "Alex");
        assert!(graph.edges().any(|e| e.kind == "seen" && e.from == "self" && e.to == "person:123"));
    }

    #[test]
    fn discord_user_events_update_snapshot_person_without_name_duplicates() {
        let mut reducer = Reducer::new();
        reducer.apply_snapshot(&json!({"revision": 10, "nodes": [{"id":"person:123", "kind":"person", "label":"Old name"}], "edges": []}));
        reducer.push(event(json!({"seq":11,"type":"PersonSeen","personId":"row-uuid","userId":"123","name":"New display"})));
        reducer.push(event(json!({"seq":12,"type":"PersonSeen","personId":"another-uuid","user_id":"123","name":"Renamed"})));
        reducer.push(event(json!({"seq":13,"type":"PersonSeen","name":"Renamed","personId":"unknown-row"})));
        reducer.push(event(json!({"seq":14,"type":"PersonSeen","name":"Still renamed","person_id":"local-row-uuid","user_id":"123"})));
        let graph = reducer.graph();
        assert_eq!(graph.node("person:123").unwrap().label,"Still renamed");
        assert!(graph.node("person:New display").is_none());
        assert!(graph.node("person:Renamed").is_none());
        assert!(graph.node("person:row-uuid").is_none());
        assert!(graph.node("person:local-row-uuid").is_none());
        assert_eq!(graph.nodes().filter(|n| n.kind == NodeKind::Person).count(),1);
    }

    #[test]
    fn same_display_name_never_merges_distinct_discord_users() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({"seq":1,"type":"PersonSeen","userId":"123","name":"Alex"})));
        reducer.push(event(json!({"seq":2,"type":"PersonSeen","userId":"456","name":"Alex"})));
        assert_eq!(reducer.graph().nodes().filter(|n| n.kind == NodeKind::Person).count(),2);
        assert!(reducer.graph().node("person:123").is_some());
        assert!(reducer.graph().node("person:456").is_some());
    }

    #[test]
    fn nameless_service_event_requests_resync_without_inventing_a_person() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({"seq":1,"type":"person_changed","name":"Alex","id":"unrelated"})));
        assert!(reducer.needs_resync());
        assert!(reducer.graph().node("person:Alex").is_none());
        assert!(reducer.graph().node("person:unrelated").is_none());
    }

    #[test]
    fn snapshot_replaces_the_graph_and_seeds_person_links() {
        let mut reducer = Reducer::new();
        reducer.set_self("Haru");
        assert!(reducer.apply_snapshot(&json!({
            "revision": 12,
            "nodes": [
                { "id": "person:1", "kind": "person", "label": "Alex" },
                { "id": "memory:9", "kind": "memory", "label": "likes rust", "status": "active" }
            ],
            "edges": [
                { "from": "person:1", "to": "memory:9", "kind": "has_memory" }
            ]
        })));
        let graph = reducer.graph();
        assert_eq!(reducer.snapshot_rev(), 12);
        assert_eq!(graph.node("person:1").unwrap().kind, NodeKind::Person);
        assert_eq!(graph.node("memory:9").unwrap().status, "active");
        // No self edge in the snapshot, so the projection connects Haru to the person.
        assert!(graph.edges().any(|e| e.kind == "self-person" && e.from == "self"));
        assert!(!reducer.needs_resync());
    }

    #[test]
    fn events_older_than_the_snapshot_do_not_duplicate_nodes() {
        let mut reducer = Reducer::new();
        reducer.set_self("Haru");
        reducer.apply_snapshot(&json!({
            "revision": 5,
            "nodes": [{ "id": "memory:1", "kind": "memory", "label": "kept" }],
            "edges": []
        }));
        // Replayed history: already inside the snapshot.
        reducer.push(event(json!({ "seq": 4, "id": "memory:1", "type": "MemoryCreated" })));
        // Newer event: applies.
        reducer.push(event(json!({ "seq": 6, "id": "memory:2", "type": "MemoryCreated" })));
        let graph = reducer.graph();
        assert_eq!(graph.node("memory:1").unwrap().label, "kept");
        assert!(graph.node("memory:2").is_some());
        assert_eq!(graph.node_count(), 3);
    }

    #[test]
    fn scope_reset_requests_a_resync() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({ "seq": 2, "kind": "scope_reset" })));
        assert!(reducer.needs_resync());
        reducer.apply_snapshot(&json!({ "revision": 2, "nodes": [], "edges": [] }));
        assert!(!reducer.needs_resync());
    }

    #[test]
    fn service_review_events_are_visible_as_candidates() {
        let mut reducer = Reducer::new();
        reducer.push(event(json!({ "seq": 1, "kind": "memory_proposed", "memory_id": "7" })));
        assert_eq!(reducer.graph().node("7").unwrap().kind, NodeKind::Candidate);
        assert_eq!(reducer.graph().node("7").unwrap().status, "review");
        reducer.push(event(json!({ "seq": 2, "kind": "memory_approved", "memory_id": "7" })));
        assert_eq!(reducer.graph().node("7").unwrap().kind, NodeKind::Memory);
        assert_eq!(reducer.graph().node("7").unwrap().status, "active");
    }

    #[test]
    fn snapshot_accepts_envelopes_and_aliases() {
        let mut reducer = Reducer::new();
        reducer.set_self("Haru");
        assert!(reducer.apply_snapshot(&json!({
            "ok": true,
            "data": { "snapshot": {
                "revision": 21,
                "nodes": [
                    { "node_id": "person:7", "type": "discord-user", "name": "Mika", "updatedAt": 1_796_671_209u64 },
                    { "id": "memory:3", "kind": "memory", "content": "prefers short answers", "memory_kind": "preference", "weight": 4 }
                ],
                "edges": [{ "source": "person:7", "target": "memory:3", "relation": "has memory", "count": 2 }]
            }}
        })));
        let graph = reducer.graph();
        assert_eq!(graph.revision(), 21);
        assert_eq!(graph.node("person:7").unwrap().kind, NodeKind::Person);
        assert_eq!(graph.node("person:7").unwrap().at, 1_796_671_209_000, "seconds normalize to ms");
        assert_eq!(graph.node("memory:3").unwrap().subtype, "preference");
        let edge = graph.edges().find(|e| e.from == "person:7").unwrap();
        assert_eq!(edge.kind, "has_memory");
        assert_eq!(edge.weight, 2);
    }

    #[test]
    fn snapshot_drops_dangling_edges() {
        let mut reducer = Reducer::new();
        reducer.set_self("Haru");
        reducer.apply_snapshot(&json!({
            "revision": 2,
            "nodes": [{ "id": "person:1", "kind": "person" }],
            "edges": [{ "from": "person:1", "to": "memory:missing", "kind": "has_memory" }]
        }));
        assert!(
            !reducer.graph().edges().any(|e| e.to == "memory:missing" || e.from == "memory:missing"),
            "no edge to an entity that does not exist"
        );
    }

    #[test]
    fn data_projects_the_graph_for_the_engine() {
        let mut reducer = Reducer::new();
        reducer.set_self("Haru");
        reducer.apply_snapshot(&json!({
            "revision": 3,
            "nodes": [{ "id": "person:1", "kind": "person", "label": "Alex" }],
            "edges": []
        }));
        let data = reducer.graph().data();
        assert_eq!(data.revision, 3);
        assert!(data.nodes.iter().any(|n| n.id == "person:1"));
        let person = data.nodes.iter().find(|n| n.id == "person:1").unwrap();
        assert!(person.weight >= 1, "degree is a real weight");
    }
}
