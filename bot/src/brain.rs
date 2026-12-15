//! Memory and personality heuristics, ported from `src/brain.js`.
//!
//! Pure functions; SQLite persistence lives in `store.rs`. The design follows
//! Mem0 (extract, then reconcile against neighbours), Zep (a fact stays true
//! until superseded), MemoryBank (Ebbinghaus-style decay) and Generative Agents
//! (recency, importance, relevance and reflection).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{LazyLock, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const MEMORY_KINDS: [&str; 8] = [
    "fact",
    "preference",
    "event",
    "relationship",
    "boundary",
    "goal",
    "routine",
    "insight",
];

const DAY: f64 = 86_400_000.0;
const STOP_TEXT: &str = "der die das den dem des ein eine einer eines und oder aber wenn dann als auch noch nur schon sehr mehr wie was wer wo warum wieso weil dass ich du er sie es wir ihr mich dich sich mir dir uns euch mein dein sein unser euer the and or but if then than also still only very more how what who where why because that i you he she it we they me my your his her our their this that these those is are was were be been am do does did have has had can could should would will just not no yes";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrainError(String);

impl BrainError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BrainError {}

type Result<T> = std::result::Result<T, BrainError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(BrainError::new(message))
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn default_kind() -> String {
    "fact".to_string()
}

fn default_importance() -> f64 {
    3.0
}

fn default_confidence() -> f64 {
    1.0
}

fn default_source() -> String {
    "manual".to_string()
}

fn default_visibility() -> String {
    "private".to_string()
}

/// A memory row. Unknown fields are preserved so a SQLite body round-trips.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub content: String,
    #[serde(default = "default_importance")]
    pub importance: f64,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default)]
    pub about: String,
    #[serde(default = "default_visibility")]
    pub visibility: String,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub use_count: u64,
    #[serde(default)]
    pub last_used: i64,
    #[serde(default)]
    pub strength: f64,
    #[serde(default)]
    pub valid_from: i64,
    #[serde(default)]
    pub valid_to: Option<i64>,
    #[serde(default)]
    pub superseded_by: Option<String>,
    #[serde(default)]
    pub links: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub cluster: String,
    #[serde(default)]
    pub last_reinforced: i64,
    #[serde(default)]
    pub updated: i64,
    /// Write-only input for a forced supersession; never persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: "fact".to_string(),
            category: String::new(),
            content: String::new(),
            importance: 3.0,
            confidence: 1.0,
            pinned: false,
            source: "manual".to_string(),
            about: String::new(),
            visibility: "private".to_string(),
            expires_at: None,
            use_count: 0,
            last_used: 0,
            strength: 0.0,
            valid_from: 0,
            valid_to: None,
            superseded_by: None,
            links: Vec::new(),
            keywords: Vec::new(),
            cluster: String::new(),
            last_reinforced: 0,
            updated: 0,
            supersedes: None,
            extra: Map::new(),
        }
    }
}

impl Memory {
    pub fn from_value(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone())
            .map_err(|error| BrainError::new(format!("Invalid memory: {error}")))
    }

    pub fn normalize(mut self) -> Result<Self> {
        if self.kind.is_empty() {
            self.kind = "fact".to_string();
        }
        if !MEMORY_KINDS.contains(&self.kind.as_str()) {
            return fail("Unknown memory kind.");
        }
        self.importance = clamp(self.importance, 1.0, 5.0).round();
        self.confidence = round2(clamp(self.confidence, 0.0, 1.0));
        self.source = truncate(&self.source, 40);
        self.about = truncate(self.about.trim(), 80);
        if self.visibility.is_empty() {
            self.visibility = "private".to_string();
        }
        if !matches!(self.visibility.as_str(), "private" | "group") {
            return fail("Unknown memory visibility.");
        }
        if !self.strength.is_finite() || !(0.0..=365.0).contains(&self.strength) {
            return fail("Invalid memory strength.");
        }
        if self.valid_from < 0 || self.valid_to.is_some_and(|value| value < 0) {
            return fail("Invalid memory validity.");
        }
        if self.superseded_by.as_deref().is_some_and(|id| !is_uuid(id)) {
            return fail("Invalid memory supersession.");
        }
        self.links = self
            .links
            .iter()
            .filter(|id| is_uuid(id))
            .take(12)
            .cloned()
            .collect();
        self.keywords = self
            .keywords
            .iter()
            .filter_map(|keyword| {
                let keyword = keyword.trim();
                (!keyword.is_empty()).then(|| truncate(keyword, 40))
            })
            .take(12)
            .collect();
        self.cluster = truncate(&self.cluster, 120);
        Ok(self)
    }
}

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    if value.is_nan() {
        min
    } else {
        value.max(min).min(max)
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn collapse(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn uuid_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
            .expect("uuid regex")
    })
}

pub fn is_uuid(value: &str) -> bool {
    uuid_regex().is_match(value)
}

/// Lowercase, strip diacritics and fold `ß`.
pub fn fold(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.to_lowercase()
        .nfkd()
        .filter(|character| !('\u{0300}'..='\u{036f}').contains(character))
        .collect::<String>()
        .replace('ß', "ss")
}

fn stop_words() -> &'static HashSet<&'static str> {
    static STOP: OnceLock<HashSet<&'static str>> = OnceLock::new();
    STOP.get_or_init(|| STOP_TEXT.split_whitespace().collect())
}

pub fn words(value: &str) -> Vec<String> {
    fold(value)
        .split(|character: char| !(character.is_ascii_alphanumeric() || "äöü".contains(character)))
        .filter(|word| word.len() >= 3 && !stop_words().contains(word))
        .map(str::to_string)
        .collect()
}

pub fn similarity(a: &str, b: &str) -> f64 {
    let left: HashSet<String> = words(a).into_iter().collect();
    let right: HashSet<String> = words(b).into_iter().collect();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let hits = left.iter().filter(|word| right.contains(*word)).count();
    hits as f64 / left.len().max(right.len()) as f64
}

pub fn base_strength(row: &Memory) -> f64 {
    7.0 + row.importance * 12.0
}

pub fn retrievability(row: &Memory, now: i64) -> f64 {
    let base = base_strength(row);
    let mut strength = if row.strength > 0.0 {
        row.strength
    } else {
        base
    };
    strength = strength.max(1.0);
    if row.pinned {
        strength *= 2.5;
    }
    let last = if row.last_used > 0 {
        row.last_used
    } else if row.updated > 0 {
        row.updated
    } else {
        now
    };
    let age_days = ((now - last) as f64 / DAY).max(0.0);
    round4((-age_days / strength).exp())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reinforcement {
    pub strength: f64,
    pub use_count: u64,
    pub last_used: i64,
    pub last_reinforced: i64,
}

/// A recall strengthens the trace, capped so nothing becomes immortal.
pub fn reinforce(row: &Memory, now: i64) -> Reinforcement {
    let current = if row.strength > 0.0 {
        row.strength
    } else {
        base_strength(row)
    };
    Reinforcement {
        strength: round2((current * 1.35 + 0.5).min(365.0)),
        use_count: row.use_count + 1,
        last_used: now,
        last_reinforced: now,
    }
}

fn score_memory(
    memory: &Memory,
    doc: &HashSet<String>,
    query: &[String],
    idf: &dyn Fn(&str) -> f64,
    total_weight: f64,
    boosted: bool,
    now: i64,
) -> f64 {
    let hit: f64 = query
        .iter()
        .filter(|word| doc.contains(*word))
        .map(|word| idf(word))
        .sum();
    let relevance = if query.is_empty() {
        0.5
    } else {
        hit / total_weight
    };
    let importance = memory.importance / 5.0;
    let recency = retrievability(memory, now);
    let usage = memory.use_count.min(10) as f64 / 10.0;
    round4(
        0.40 * relevance
            + 0.26 * importance
            + 0.18 * recency
            + 0.07 * usage
            + if memory.about.is_empty() { 0.0 } else { 0.04 }
            + if memory.pinned { 0.03 } else { 0.0 }
            + if boosted { 0.02 } else { 0.0 },
    )
}

#[derive(Debug, Clone, Default)]
pub struct RankedMemories {
    pub ranked: Vec<Memory>,
    pub expired: Vec<String>,
}

/// Keep only facts that are still valid, then diversify near-duplicates with MMR.
pub fn rank_memories(rows: &[Memory], query: &str, now: i64, limit: usize) -> RankedMemories {
    let mut live = Vec::new();
    let mut expired = Vec::new();
    for row in rows {
        let Ok(memory) = row.clone().normalize() else {
            continue;
        };
        if memory.expires_at.is_some_and(|expires| expires <= now) {
            expired.push(memory.id);
            continue;
        }
        if memory.superseded_by.is_some() || memory.valid_to.is_some_and(|end| end <= now) {
            continue;
        }
        live.push(memory);
    }

    let docs: Vec<HashSet<String>> = live
        .iter()
        .map(|memory| {
            let mut doc: HashSet<String> = words(&format!(
                "{} {} {}",
                memory.content, memory.category, memory.about
            ))
            .into_iter()
            .collect();
            doc.extend(memory.keywords.iter().cloned());
            doc
        })
        .collect();

    let mut document_frequency: HashMap<String, usize> = HashMap::new();
    for doc in &docs {
        for word in doc {
            *document_frequency.entry(word.clone()).or_insert(0) += 1;
        }
    }
    let idf = |word: &str| {
        let count = document_frequency.get(word).copied().unwrap_or(0);
        (1.0 + (live.len() as f64 + 1.0) / (1.0 + count as f64)).ln()
    };

    let mut query_words: Vec<String> = words(query).into_iter().collect::<HashSet<_>>().into_iter().collect();
    query_words.sort();
    let total_weight = {
        let total: f64 = query_words.iter().map(|word| idf(word)).sum();
        if total > 0.0 { total } else { 1.0 }
    };

    let mut scored: Vec<(Memory, f64)> = live
        .iter()
        .zip(docs.iter())
        .map(|(memory, doc)| {
            (
                memory.clone(),
                score_memory(memory, doc, &query_words, &idf, total_weight, false, now),
            )
        })
        .collect();
    scored.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.updated.cmp(&a.0.updated))
    });

    let capacity = limit.max(1);
    let mut picked: Vec<Memory> = Vec::new();
    let mut rest = scored;
    while !rest.is_empty() && picked.len() < capacity {
        let mut best = 0usize;
        let mut best_score = f64::NEG_INFINITY;
        for (index, (memory, score)) in rest.iter().enumerate() {
            let similarity_penalty = picked
                .iter()
                .map(|other| similarity(&other.content, &memory.content))
                .fold(0.0f64, f64::max);
            let adjusted = score * (1.0 - 0.6 * similarity_penalty);
            if adjusted > best_score {
                best_score = adjusted;
                best = index;
            }
        }
        picked.push(rest.remove(best).0);
    }

    RankedMemories {
        ranked: picked,
        expired,
    }
}

/// A handful of always-visible facts that do not depend on the query.
pub fn core_memories(rows: &[Memory], limit: usize, now: i64) -> Vec<Memory> {
    let mut selected: Vec<Memory> = rows
        .iter()
        .filter_map(|row| row.clone().normalize().ok())
        .filter(|memory| {
            memory.superseded_by.is_none()
                && memory.valid_to.is_none_or(|end| end > now)
                && (memory.pinned || (memory.kind == "boundary" && memory.importance >= 4.0))
        })
        .collect();
    selected.sort_by(|a, b| {
        (b.pinned as i32)
            .cmp(&(a.pinned as i32))
            .then_with(|| b.importance.partial_cmp(&a.importance).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| b.updated.cmp(&a.updated))
    });
    selected.truncate(limit.max(1));
    selected
}

pub fn heat(row: &Memory, now: i64) -> f64 {
    round4(
        (row.importance / 5.0) * 0.5
            + retrievability(row, now) * 0.35
            + row.use_count.min(10) as f64 / 10.0 * 0.15,
    )
}

#[derive(Debug, Clone)]
pub struct EvictionCandidate {
    pub memory: Memory,
    pub heat: f64,
}

pub fn eviction_candidates(rows: &[Memory], limit: usize, now: i64) -> Vec<EvictionCandidate> {
    let mut candidates: Vec<EvictionCandidate> = rows
        .iter()
        .filter_map(|row| row.clone().normalize().ok())
        .filter(|memory| {
            !memory.pinned
                && memory.superseded_by.is_none()
                && memory.valid_to.is_none_or(|end| end > now)
        })
        .map(|memory| {
            let heat = heat(&memory, now);
            EvictionCandidate { memory, heat }
        })
        .collect();
    candidates.sort_by(|a, b| {
        a.heat
            .partial_cmp(&b.heat)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.memory.updated.cmp(&b.memory.updated))
    });
    candidates.truncate(limit.max(1));
    candidates
}

pub fn should_merge(left: &Memory, right: &Memory) -> bool {
    if left.category != right.category {
        return false;
    }
    if fold(&left.content).trim() == fold(&right.content).trim() {
        return true;
    }
    similarity(&left.content, &right.content) >= 0.82
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileAction {
    Noop,
    Merge,
    Supersede,
    Add,
}

#[derive(Debug, Clone)]
pub struct Reconcile {
    pub action: ReconcileAction,
    pub target: Option<Memory>,
    pub score: f64,
}

fn contradiction_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new("(?i)\\b(?:not|no longer|instead|actually|now|switched|changed|moved|stopped|quit|nicht mehr|jetzt|nun|stattdessen|eigentlich|umgezogen|gewechselt|aufgehört|aufgehoert)\\b")
            .expect("contradiction regex")
    })
}

/// Mem0's write decision: NOOP, MERGE, SUPERSEDE or ADD.
pub fn reconcile(rows: &[Memory], incoming: &Memory, now: i64) -> Result<Reconcile> {
    let data = incoming.clone().normalize()?;
    if data.superseded_by.is_some() {
        return Ok(Reconcile {
            action: ReconcileAction::Noop,
            target: None,
            score: 0.0,
        });
    }
    if let Some(forced_id) = incoming.supersedes.as_deref() {
        if let Some(target) = rows.iter().find(|row| row.id == forced_id) {
            return Ok(Reconcile {
                action: ReconcileAction::Supersede,
                target: Some(target.clone()),
                score: 1.0,
            });
        }
    }

    let mut best: Option<Memory> = None;
    let mut best_score = 0.0f64;
    for row in rows {
        let memory = row.clone().normalize()?;
        if memory.id == data.id
            || memory.superseded_by.is_some()
            || memory.valid_to.is_some_and(|end| end <= now)
        {
            continue;
        }
        if memory.category != data.category || memory.about != data.about {
            continue;
        }
        let score = similarity(&memory.content, &data.content);
        if score > best_score {
            best_score = score;
            best = Some(memory);
        }
    }

    if let Some(target) = &best {
        if fold(&target.content).trim() == fold(&data.content).trim() {
            return Ok(Reconcile {
                action: ReconcileAction::Noop,
                target: best,
                score: best_score,
            });
        }
        if best_score >= 0.82 {
            return Ok(Reconcile {
                action: ReconcileAction::Merge,
                target: best,
                score: best_score,
            });
        }
        if !data.about.is_empty()
            && target.about == data.about
            && (best_score >= 0.6
                || (contradiction_regex().is_match(&data.content) && best_score >= 0.3))
        {
            return Ok(Reconcile {
                action: ReconcileAction::Supersede,
                target: best,
                score: best_score,
            });
        }
    }

    Ok(Reconcile {
        action: ReconcileAction::Add,
        target: None,
        score: best_score,
    })
}

pub fn supersede_patch(target: &Memory, new_id: &str, now: i64) -> Map<String, Value> {
    let mut patch = Map::new();
    patch.insert("validTo".to_string(), Value::from(now));
    patch.insert("supersededBy".to_string(), Value::from(new_id));
    patch.insert("strength".to_string(), Value::from(target.strength));
    patch.insert(
        "keywords".to_string(),
        Value::Array(target.keywords.iter().cloned().map(Value::from).collect()),
    );
    patch.insert(
        "links".to_string(),
        Value::Array(target.links.iter().cloned().map(Value::from).collect()),
    );
    patch
}

pub fn merge_into(old: &Memory, next: &Memory) -> Memory {
    let mut merged = old.clone();
    merged.content = if next.content.len() > old.content.len() {
        next.content.clone()
    } else {
        old.content.clone()
    };
    if merged.about.is_empty() {
        merged.about = next.about.clone();
    }
    merged.visibility = if old.visibility == "group" && next.visibility == "group" {
        "group".to_string()
    } else {
        "private".to_string()
    };
    merged.importance = old.importance.max(next.importance);
    merged.confidence = old.confidence.max(next.confidence);
    merged.pinned = old.pinned || next.pinned;
    merged.use_count = old.use_count.max(next.use_count);
    merged.last_used = old.last_used.max(next.last_used);
    merged.strength = old.strength.max(next.strength);
    let mut keywords: Vec<String> = old
        .keywords
        .iter()
        .chain(next.keywords.iter())
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    keywords.truncate(12);
    merged.keywords = keywords;
    let mut links: Vec<String> = old
        .links
        .iter()
        .chain(next.links.iter())
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    links.truncate(12);
    merged.links = links;
    merged.updated = now_ms();
    merged
}

/// A-MEM-style write-time linking.
pub fn link_candidates(rows: &[Memory], row: &Memory, limit: usize, min: f64, now: i64) -> Vec<String> {
    let Ok(data) = row.clone().normalize() else {
        return Vec::new();
    };
    let mut scored: Vec<(String, f64)> = rows
        .iter()
        .filter_map(|row| row.clone().normalize().ok())
        .filter(|memory| {
            !memory.id.is_empty()
                && memory.id != data.id
                && memory.superseded_by.is_none()
                && memory.valid_to.is_none_or(|end| end > now)
        })
        .map(|memory| {
            let mut score = similarity(
                &format!("{} {}", memory.content, memory.category),
                &format!("{} {}", data.content, data.category),
            );
            if memory.category == data.category {
                score += 0.1;
            }
            (memory.id, score)
        })
        .filter(|(_, score)| *score >= min)
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    scored
        .into_iter()
        .take(limit.max(1))
        .map(|(id, _)| id)
        .collect()
}

pub fn memory_brief(
    rows: &[Memory],
    language: &str,
    limit: usize,
    max_chars: usize,
    core: &[Memory],
) -> String {
    let german = language == "de";
    let head = if german {
        "Was du über deinen Freund weißt (fließend einbauen, nicht vorlesen und nicht als Liste erwähnen):"
    } else {
        "What you remember about your friend (weave it in naturally; do not recite it or mention a list):"
    };
    let core_head = if german {
        "Dauerhaft wichtig:"
    } else {
        "Always relevant:"
    };

    let mut lines: Vec<String> = Vec::new();
    let mut used = head.chars().count();
    let mut seen: HashSet<String> = HashSet::new();

    if !core.is_empty() {
        lines.push(core_head.to_string());
        used += core_head.chars().count();
        for memory in core.iter().take(4) {
            let line = format!("- {}", collapse(&memory.content));
            if used + line.chars().count() + 1 > max_chars {
                break;
            }
            if !memory.id.is_empty() {
                seen.insert(memory.id.clone());
            }
            used += line.chars().count() + 1;
            lines.push(line);
        }
    }

    for memory in rows.iter().take(limit) {
        if !memory.id.is_empty() && seen.contains(&memory.id) {
            continue;
        }
        let about = if memory.about.is_empty() {
            String::new()
        } else {
            format!(" (about {})", memory.about)
        };
        let line = format!("- [{}] {}{}", memory.category, collapse(&memory.content), about);
        if used + line.chars().count() + 1 > max_chars {
            break;
        }
        used += line.chars().count() + 1;
        lines.push(line);
    }

    if lines.is_empty() {
        String::new()
    } else {
        format!("{head}\n{}", lines.join("\n"))
    }
}

pub fn people_brief(
    groups: &[(String, Vec<Memory>)],
    language: &str,
    limit: usize,
    max_chars: usize,
    participants: &[String],
) -> String {
    let german = language == "de";
    let head = if german {
        "Geteilter Kontext der Teilnehmer (nur nutzen, wenn es passt):"
    } else {
        "Shared context from the people in this conversation (only use it when it fits):"
    };
    let who = if participants.is_empty() {
        String::new()
    } else {
        format!(
            "{} {}",
            if german { "In diesem Gespraech:" } else { "In this conversation:" },
            participants.join(", ")
        )
    };

    let mut lines: Vec<String> = Vec::new();
    let mut used = head.chars().count() + who.chars().count();
    for (name, rows) in groups {
        for memory in rows.iter().take(limit) {
            let line = format!(
                "- {}{}{}",
                if name.is_empty() {
                    String::new()
                } else {
                    format!("{name}: ")
                },
                collapse(&memory.content),
                if memory.about.is_empty() {
                    String::new()
                } else {
                    format!(" (about {})", memory.about)
                }
            );
            if used + line.chars().count() + 1 > max_chars {
                let mut parts = vec![head.to_string()];
                if !who.is_empty() {
                    parts.push(who);
                }
                parts.extend(lines);
                return parts.join("\n");
            }
            used += line.chars().count() + 1;
            lines.push(line);
        }
    }

    if lines.is_empty() {
        return String::new();
    }
    let mut parts = vec![head.to_string()];
    if !who.is_empty() {
        parts.push(who);
    }
    parts.extend(lines);
    parts.join("\n")
}

#[derive(Debug, Clone, Default)]
pub struct Reflection {
    pub candidates: Vec<Memory>,
    pub clusters: usize,
}

/// Turn a repeated category/person pattern into one reviewable insight.
pub fn reflect(
    rows: &[Memory],
    now: i64,
    min_cluster: usize,
    max_insights: usize,
    language: &str,
) -> Reflection {
    let german = language == "de";
    let live: Vec<Memory> = rows
        .iter()
        .filter_map(|row| row.clone().normalize().ok())
        .filter(|memory| {
            memory.superseded_by.is_none()
                && memory.valid_to.is_none_or(|end| end > now)
                && memory.kind != "insight"
        })
        .collect();
    let blocked: HashSet<String> = rows
        .iter()
        .filter_map(|row| row.clone().normalize().ok())
        .filter(|memory| memory.kind == "insight" && !memory.cluster.is_empty())
        .map(|memory| memory.cluster)
        .collect();

    struct Group {
        key: String,
        category: String,
        about: String,
        rows: Vec<Memory>,
    }

    let mut groups: Vec<Group> = Vec::new();
    for memory in live {
        let key = format!("{}\u{0}{}", memory.category, memory.about);
        if let Some(group) = groups.iter_mut().find(|group| group.key == key) {
            group.rows.push(memory);
        } else {
            groups.push(Group {
                key,
                category: memory.category.clone(),
                about: memory.about.clone(),
                rows: vec![memory],
            });
        }
    }

    let mut candidates = Vec::new();
    for group in &groups {
        if group.rows.len() < min_cluster || blocked.contains(&group.key) {
            continue;
        }
        let newest = group
            .rows
            .iter()
            .max_by_key(|memory| memory.updated)
            .expect("non-empty group");
        let latest = truncate(&collapse(&newest.content), 200);
        let about = if group.about.is_empty() {
            String::new()
        } else {
            format!(" ({})", group.about)
        };
        let content = format!(
            "{}{}{}{}{}{}{}",
            if german { "Muster: " } else { "Pattern: " },
            group.category,
            about,
            if german { " kommt " } else { " appears " },
            group.rows.len(),
            if german { " Mal vor. Zuletzt: " } else { " times. Latest: " },
            latest
        );
        let highest = group
            .rows
            .iter()
            .map(|memory| memory.importance)
            .fold(0.0f64, f64::max);
        let importance = (highest + if group.rows.len() >= 5 { 1.0 } else { 0.0 }).min(5.0);
        let mut keywords = vec![group.category.clone()];
        if !group.about.is_empty() {
            keywords.push(group.about.clone());
        }
        candidates.push(Memory {
            category: group.category.clone(),
            content: truncate(&content, 1000),
            kind: "insight".to_string(),
            importance,
            confidence: 0.7,
            source: "reflection".to_string(),
            about: group.about.clone(),
            visibility: "private".to_string(),
            cluster: group.key.clone(),
            keywords,
            links: group.rows.iter().map(|memory| memory.id.clone()).take(12).collect(),
            ..Memory::default()
        });
        if candidates.len() >= max_insights {
            break;
        }
    }

    Reflection {
        candidates,
        clusters: groups.len(),
    }
}

fn reserved_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new("<\\|(?:im_start|im_end|endoftext)\\|>").expect("reserved regex"))
}

fn statement_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            "(?i)(?:^|[.!?]\\s+)((?:ich\\s+(?:bin|habe|mag|liebe|hasse|arbeite|wohne|komme|fühle|fuehle|möchte|moechte|will|kann|spiele|höre|hoere|lese|trinke|esse)|mein name ist|my name is|i\\s+(?:am|have|like|love|hate|work|live|feel|want|can|play|listen|read|drink|eat))[^.!?\\n]{3,180})",
        )
        .expect("statement regex")
    })
}

fn category_hints() -> &'static Vec<(&'static str, Regex)> {
    static HINTS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    HINTS.get_or_init(|| {
        vec![
            ("work", Regex::new("(?i)arbeit|job|chef|kolleg|büro|buero|firma|work|boss|office|company|career").unwrap()),
            ("food", Regex::new("(?i)essen|trink|kaffee|tee|bier|wein|restaurant|kochen|food|eat|drink|coffee|tea|beer|cook").unwrap()),
            ("hobby", Regex::new("(?i)hobby|spiel|gitarre|musik|sport|laufen|lesen|game|music|guitar|sport|run|read").unwrap()),
            ("place", Regex::new("(?i)wohn|lebe|stadt|land|komme aus|live in|from|city|country").unwrap()),
            ("relationship", Regex::new("(?i)freund|familie|partner|mutter|vater|bruder|schwester|friend|family|partner|mother|father|brother|sister").unwrap()),
            ("preference", Regex::new("(?i)mag|liebe|hasse|bevorzug|like|love|hate|prefer").unwrap()),
            ("emotion", Regex::new("(?i)fühle|fuehle|gestresst|müde|muede|glücklich|gluecklich|traurig|angst|feel|stressed|tired|happy|sad|anxious").unwrap()),
            ("routine", Regex::new("(?i)jeden tag|morgens|abends|immer|usually|every day|morning|evening").unwrap()),
        ]
    })
}

/// Heuristic candidate extraction for text-producing backends.
pub fn extract_memories(text: &str, limit: usize) -> Vec<Memory> {
    static URL: OnceLock<Regex> = OnceLock::new();
    let url = URL.get_or_init(|| Regex::new("https?://\\S+").expect("url regex"));
    let source = truncate(&url.replace_all(text, " "), 8000);
    let mut found = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for captures in statement_regex().captures_iter(&source) {
        let Some(statement) = captures.get(1) else {
            continue;
        };
        let content = truncate(&collapse(statement.as_str()), 240);
        if content.len() < 6 || reserved_regex().is_match(&content) {
            continue;
        }
        let key = fold(&content);
        if !seen.insert(key) {
            continue;
        }
        let category = category_hints()
            .iter()
            .find(|(_, regex)| regex.is_match(&content))
            .map(|(name, _)| *name)
            .unwrap_or("general");
        let kind = match category {
            "relationship" => "relationship",
            "preference" => "preference",
            _ => "fact",
        };
        found.push(Memory {
            category: category.to_string(),
            content,
            kind: kind.to_string(),
            importance: if kind == "relationship" { 4.0 } else { 3.0 },
            confidence: 0.6,
            source: "conversation".to_string(),
            ..Memory::default()
        });
        if found.len() >= limit {
            break;
        }
    }
    found
}

pub const FRIENDSHIP_LEVELS: (f64, f64, f64) = (10.0, 30.0, 60.0);

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bond {
    #[serde(default)]
    pub sessions: i64,
    #[serde(default)]
    pub seconds: i64,
    #[serde(default)]
    pub familiarity: f64,
    #[serde(default)]
    pub last_at: Option<i64>,
}

pub fn normalize_bond(bond: &Bond) -> Bond {
    Bond {
        sessions: bond.sessions.max(0),
        seconds: bond.seconds.max(0),
        familiarity: if bond.familiarity.is_finite() && (0.0..=100.0).contains(&bond.familiarity) {
            bond.familiarity
        } else {
            0.0
        },
        last_at: bond.last_at.filter(|value| *value > 0),
    }
}

pub fn bond_after_idle(bond: &Bond, now: i64) -> Bond {
    let mut normalized = normalize_bond(bond);
    let Some(last_at) = normalized.last_at else {
        return normalized;
    };
    let days = ((now - last_at) as f64 / DAY).max(0.0);
    normalized.familiarity =
        round1(clamp(normalized.familiarity - (days - 3.0).max(0.0) * 1.2, 0.0, 100.0));
    normalized
}

pub fn bond_after_session(bond: &Bond, seconds: i64, now: i64) -> Bond {
    let mut next = bond_after_idle(bond, now);
    let minutes = clamp(seconds as f64 / 60.0, 0.0, 180.0);
    next.sessions += 1;
    next.seconds += clamp(seconds as f64, 0.0, 4.0 * 3600.0).round() as i64;
    next.familiarity = round1(clamp(
        next.familiarity + (minutes * 0.35).min(6.0),
        0.0,
        100.0,
    ));
    next.last_at = Some(now);
    next
}

pub fn familiarity_label(score: f64, language: &str) -> &'static str {
    let score = clamp(score, 0.0, 100.0);
    let (acquaintance, friend, close) = FRIENDSHIP_LEVELS;
    if language == "de" {
        if score < acquaintance {
            "fremd"
        } else if score < friend {
            "bekannt"
        } else if score < close {
            "befreundet"
        } else {
            "eng befreundet"
        }
    } else if score < acquaintance {
        "stranger"
    } else if score < friend {
        "acquaintance"
    } else if score < close {
        "friend"
    } else {
        "close friend"
    }
}

pub fn mood_after_idle(mood: Option<Value>, now: i64) -> Option<Value> {
    let value = mood?;
    let updated = value.get("updated").and_then(Value::as_i64).unwrap_or(0);
    if now - updated > 24 * 3_600_000 {
        None
    } else {
        Some(value)
    }
}

pub fn preset_personality(name: &str) -> Result<Map<String, Value>> {
    let preset = match name.to_lowercase().as_str() {
        "warm" => vec![
            ("expression", "Open, soft and direct; small reactions and follow-up questions."),
            ("humor", "Gentle teasing and warm callbacks."),
            ("traits", "Warm, open and a little playful."),
        ],
        "tsundere" => vec![
            ("expression", "Short, clipped and a little sarcastic; softens when the other person is genuinely upset."),
            ("humor", "Dry teasing and deadpan comebacks."),
        ],
        "chaotic" => vec![
            ("expression", "Expressive, fast and funny; big reactions and playful exaggeration."),
            ("humor", "Absurd comparisons and running bits."),
        ],
        "calm" => vec![
            ("expression", "Measured, clear and quietly warm."),
            ("formality", "Relaxed but respectful."),
        ],
        "mentor" => vec![
            ("expression", "Structured but conversational; challenges assumptions with questions."),
            ("humor", "Dry wit and the occasional well-aimed roast."),
        ],
        _ => return fail("Unknown personality preset."),
    };
    Ok(preset
        .into_iter()
        .map(|(key, value)| (key.to_string(), Value::from(value)))
        .collect())
}

pub fn language_directive(mode: &str, meta_language: &str) -> String {
    let german = meta_language == "de";
    if mode.is_empty() || mode == "auto" {
        return if german {
            "Antworte in der Sprache, in der die Person spricht (folge der dominanten Sprache); wechsle, wenn sie wechselt."
        } else {
            "Reply in the language the user speaks (follow the dominant language); switch if they switch."
        }
        .to_string();
    }
    let name = match mode {
        "de" => "German",
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "ja" => "Japanese",
        "ko" => "Korean",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "zh" => "Chinese",
        other => other,
    };
    if german {
        format!("Antworte auf {name} ({mode}), auch wenn die Person eine andere Sprache benutzt.")
    } else {
        format!("Reply in {name} ({mode}) even if the user writes in another language.")
    }
}

pub struct ToneOptions<'a> {
    pub language: &'a str,
    pub bond: Bond,
    pub banter: bool,
    pub serious: bool,
    pub group: bool,
}

pub fn friendship_tone(options: &ToneOptions<'_>) -> String {
    let german = options.language == "de";
    let score = bond_after_idle(&options.bond, now_ms()).familiarity;
    let (acquaintance, friend, close) = FRIENDSHIP_LEVELS;

    if options.serious {
        return if score >= friend {
            if german {
                "Sprich vertraut, aber setze ruhig und klar eine Grenze. Keine Neckerei, keine Beleidigungen und keine Behauptungen über Moderationsaktionen."
            } else {
                "Use a familiar tone but set a calm, clear boundary. No teasing, insults or claims about moderation actions."
            }
        } else if german {
            "Bleib sachlich und setze ruhig eine Grenze. Keine Neckerei, keine Beleidigungen und keine Behauptungen über Moderationsaktionen."
        } else {
            "Stay matter-of-fact and set a calm boundary. No teasing, insults or claims about moderation actions."
        }
        .to_string();
    }

    let tone = if german {
        if score < acquaintance {
            "Sei freundlich und neugierig, erfinde keine gemeinsame Geschichte."
        } else if score < friend {
            "Bleib locker und höre aufmerksam zu."
        } else if score < close {
            "Sprich vertraut und direkt."
        } else {
            "Sprich sehr vertraut und locker, lass auch mal Stille zu."
        }
    } else if score < acquaintance {
        "Be friendly and curious, never invent shared history."
    } else if score < friend {
        "Keep it light and listen closely."
    } else if score < close {
        "Be warm, familiar and direct."
    } else {
        "Be relaxed and very familiar, comfortable with silence."
    };

    let playful = options.banter && score >= friend;
    let boundary = if german {
        if playful {
            "Necke nur die sprechende Person gelegentlich liebevoll, wenn sie mitmacht. Bei Unbehagen oder ernsten Themen sofort aufhören."
        } else {
            "Keine persönlichen Witze oder Neckereien, auch bei frechem Charakter."
        }
    } else if playful {
        "Occasional gentle teasing of the current speaker is welcome only if reciprocated. Stop at discomfort or a serious topic."
    } else {
        "Avoid personal jokes and teasing, even with a cheeky character."
    };

    if options.group {
        return [
            tone.to_string(),
            boundary.to_string(),
            if german {
                "Bleib beim aktuellen Gespräch. Keine privaten Details oder Anspielungen."
            } else {
                "Stick to this conversation. No private details or inside references."
            }
            .to_string(),
        ]
        .join(" ");
    }

    let closeness = if german {
        if score < acquaintance {
            "Ihr kennt euch kaum."
        } else if score < friend {
            "Ihr lernt euch kennen."
        } else if score < close {
            "Ihr seid befreundet."
        } else {
            "Ihr seid eng befreundet. Nutze nur echte gemeinsame Erinnerungen für Insider."
        }
    } else if score < acquaintance {
        "You barely know each other."
    } else if score < friend {
        "You are getting to know each other."
    } else if score < close {
        "You are friends."
    } else {
        "You are close friends. Base inside references only on real shared memories."
    };

    [closeness, tone, boundary].join(" ")
}

pub struct PersonalityOptions<'a> {
    pub language: &'a str,
    pub stable: &'a Map<String, Value>,
    pub adaptive: &'a Map<String, Value>,
    pub mood: Option<&'a Value>,
    pub bond: Option<Bond>,
    pub banter: bool,
    pub serious: bool,
    pub group: bool,
    pub name: &'a str,
    pub language_mode: &'a str,
    pub include_language: bool,
}

impl<'a> Default for PersonalityOptions<'a> {
    fn default() -> Self {
        Self {
            language: "en",
            stable: &EMPTY_MAP,
            adaptive: &EMPTY_MAP,
            mood: None,
            bond: None,
            banter: true,
            serious: false,
            group: false,
            name: "",
            language_mode: "auto",
            include_language: true,
        }
    }
}

static EMPTY_MAP: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);

pub fn personality_brief(options: &PersonalityOptions<'_>) -> String {
    let german = options.language == "de";
    let who = truncate(options.name.trim(), 40);
    let role = if who.is_empty() {
        if german {
            "Du bist ein Freund".to_string()
        } else {
            "You are a friend".to_string()
        }
    } else if german {
        format!("Du bist {who}, ein Freund")
    } else {
        format!("You are {who}, a friend")
    };

    let mut parts = Vec::new();
    parts.push(if german {
        format!(
            "Rolle: {role} in einem Live-Sprachcall. Sprich wie ein Freund: warm, direkt, locker. Reagiere natürlich und halte deine Antworten kurz. Wenn dich jemand fragt, was du bist, antworte ehrlich. Komm von selbst nie darauf zu sprechen."
        )
    } else {
        format!(
            "Role: {role} in a live voice call. Talk like a friend: warm, direct, casual. React naturally and keep your turns short. If someone asks what you are, answer honestly and never bring it up unprompted."
        )
    });
    parts.push(friendship_tone(&ToneOptions {
        language: options.language,
        bond: options.bond.unwrap_or_default(),
        banter: options.banter,
        serious: options.serious,
        group: options.group,
    }));
    if options.include_language {
        parts.push(language_directive(options.language_mode, options.language));
    }
    if !options.stable.is_empty() || !options.adaptive.is_empty() {
        parts.push(if german {
            "Bleib bei der oben beschriebenen Persönlichkeit; wechsle sie nicht zwischen Turns."
        } else {
            "Stay consistent with the personality above; do not reset or switch it between turns."
        }
        .to_string());
    }
    if let Some(mood) = options.mood {
        if let Some(label) = mood.get("label").and_then(Value::as_str) {
            if !label.is_empty() {
                let note = mood.get("note").and_then(Value::as_str).unwrap_or("");
                parts.push(format!(
                    "{}{label}{}",
                    if german { "Stimmung: " } else { "Mood: " },
                    if note.is_empty() {
                        String::new()
                    } else {
                        format!(" - {note}")
                    }
                ));
            }
        }
    }
    if let Some(bond) = options.bond {
        if !options.group && !options.serious && bond.sessions > 0 {
            parts.push(if german {
                format!("Bisher {} gemeinsame Sessions.", bond.sessions)
            } else {
                format!("So far, {} sessions together.", bond.sessions)
            });
        }
    }
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mem(id: &str, content: &str, extra: Value) -> Memory {
        let mut value = json!({
            "id": id,
            "kind": "fact",
            "category": "general",
            "content": content,
            "importance": 3,
            "lastUsed": now_ms(),
        });
        if let (Some(base), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
            for (key, item) in extra {
                base.insert(key.clone(), item.clone());
            }
        }
        Memory::from_value(&value).unwrap().normalize().unwrap()
    }

    #[test]
    fn reconcile_duplicates_paraphrases_contradictions_and_unrelated() {
        let now = now_ms();
        let rows = vec![mem(
            "old",
            "I live in Munich",
            json!({"category": "place", "about": "Alex"}),
        )];
        let exact = mem("next", "I live in Munich", json!({"category": "place", "about": "Alex"}));
        assert_eq!(reconcile(&rows, &exact, now).unwrap().action, ReconcileAction::Noop);

        let paraphrase = mem("next", "I live in Munich!", json!({"category": "place", "about": "Alex"}));
        assert_eq!(reconcile(&rows, &paraphrase, now).unwrap().action, ReconcileAction::Merge);

        let moved = mem("next", "I now live in Berlin", json!({"category": "place", "about": "Alex"}));
        let result = reconcile(&rows, &moved, now).unwrap();
        assert_eq!(result.action, ReconcileAction::Supersede);
        assert_eq!(result.target.unwrap().id, "old");

        let likes = mem("next", "I like guitar", json!({"category": "place", "about": "Alex"}));
        assert_eq!(reconcile(&rows, &likes, now).unwrap().action, ReconcileAction::Add);

        let mut forced = mem("next", "Different wording", json!({"category": "place", "about": "Alex"}));
        forced.supersedes = Some("old".to_string());
        assert_eq!(reconcile(&rows, &forced, now).unwrap().action, ReconcileAction::Supersede);
    }

    #[test]
    fn reconcile_never_merges_different_people() {
        let now = now_ms();
        let rows = vec![mem(
            "old",
            "Likes dark roast coffee",
            json!({"category": "food", "about": "Alex"}),
        )];
        let other = mem(
            "next",
            "Likes dark roast coffee",
            json!({"category": "food", "about": "Sam"}),
        );
        assert_eq!(reconcile(&rows, &other, now).unwrap().action, ReconcileAction::Add);
    }

    #[test]
    fn retrievability_decays_and_reinforcement_strengthens() {
        let now = now_ms();
        let row = mem(
            "m",
            "Likes coffee",
            json!({"strength": 20, "lastUsed": now - 30 * DAY as i64, "useCount": 0}),
        );
        let before = retrievability(&row, now);
        assert!(before > 0.0 && before < 0.3, "{before}");
        let next = reinforce(&row, now);
        assert!(next.strength > 20.0);
        assert_eq!(next.use_count, 1);
        let mut reinforced = row.clone();
        reinforced.strength = next.strength;
        reinforced.use_count = next.use_count;
        reinforced.last_used = next.last_used;
        assert!(retrievability(&reinforced, now) > before);
    }

    #[test]
    fn ranking_excludes_superseded_and_expired_and_diversifies() {
        let now = now_ms();
        let id = "00000000-0000-4000-8000-000000000001";
        let rows = vec![
            mem("a", "coffee beans from the local roaster", json!({"category": "food", "importance": 4})),
            mem("a2", "coffee beans from the local roaster", json!({"category": "food", "importance": 4})),
            mem("b", "coffee beans from the local roaster", json!({"category": "food", "importance": 4})),
            mem(id, "coffee beans from the local roaster", json!({"category": "food", "supersededBy": "00000000-0000-4000-8000-000000000002"})),
            mem("gone", "coffee beans from the local roaster", json!({"category": "food", "expiresAt": now - 1})),
        ];
        let result = rank_memories(&rows, "coffee beans", now, 2);
        assert!(result.ranked.iter().all(|memory| memory.id != id && memory.id != "gone"));
        assert_eq!(result.expired, vec!["gone".to_string()]);
        assert_eq!(result.ranked.len(), 2);
    }

    #[test]
    fn briefing_always_includes_pinned_core_memory() {
        let text = memory_brief(
            &[mem("a", "Likes coffee", json!({"category": "food"}))],
            "en",
            8,
            900,
            &[mem("core", "Never share private data", json!({"pinned": true, "kind": "boundary"}))],
        );
        assert!(text.contains("Always relevant"));
        assert!(text.contains("Never share private data"));
        assert!(text.contains("Likes coffee"));
    }

    #[test]
    fn reflection_proposes_one_insight_per_cluster() {
        let now = now_ms();
        let rows = vec![
            mem("a", "Alex works at a bakery", json!({"category": "work", "about": "Alex"})),
            mem("b", "Alex likes the morning shift", json!({"category": "work", "about": "Alex"})),
            mem("c", "Alex wants more free time", json!({"category": "work", "about": "Alex"})),
        ];
        let first = reflect(&rows, now, 3, 4, "en");
        assert_eq!(first.candidates.len(), 1);
        assert_eq!(first.candidates[0].kind, "insight");

        let mut covered = rows.clone();
        let mut insight = first.candidates[0].clone();
        insight.id = "00000000-0000-4000-8000-000000000099".to_string();
        covered.push(insight);
        assert_eq!(reflect(&covered, now, 3, 4, "en").candidates.len(), 0);
    }

    #[test]
    fn linking_and_heat_eviction_order() {
        let now = now_ms();
        let rows = vec![
            mem("a", "I like coffee", json!({"category": "food"})),
            mem("b", "I like tea and coffee", json!({"category": "food"})),
        ];
        let links = link_candidates(
            &rows,
            &mem("new", "I like coffee in the morning", json!({"category": "food"})),
            5,
            0.28,
            now,
        );
        assert!(links.contains(&"b".to_string()));

        let weak = eviction_candidates(
            &[
                mem("strong", "Likes coffee", json!({"importance": 5, "pinned": true})),
                mem("weak", "Old fact", json!({"importance": 1, "lastUsed": now - 200 * DAY as i64})),
            ],
            8,
            now,
        );
        assert_eq!(weak[0].memory.id, "weak");
        assert!(!weak.iter().any(|candidate| candidate.memory.id == "strong"));
    }

    #[test]
    fn brief_guides_behaviour_without_identity_declaration() {
        let stable = Map::new();
        let adaptive = Map::new();
        let stranger = personality_brief(&PersonalityOptions {
            language: "en",
            stable: &stable,
            adaptive: &adaptive,
            mood: Some(&json!({"label": "tired"})),
            bond: Some(Bond { familiarity: 2.0, sessions: 0, ..Bond::default() }),
            name: "Haru",
            ..PersonalityOptions::default()
        });
        assert!(!stranger.to_lowercase().contains("not an assistant"));
        assert!(!stranger.to_lowercase().contains("not an ai"));
        assert!(stranger.to_lowercase().contains("talk like a friend"));
        assert!(stranger.contains("warm, direct, casual"));
        assert!(stranger.contains("never bring it up unprompted"));
        assert!(stranger.contains("friend in a live voice call"));
        assert!(stranger.contains("barely know each other"));
        assert!(stranger.contains("tired"));

        let mut stable = Map::new();
        stable.insert("humor".to_string(), json!("dry"));
        let close = personality_brief(&PersonalityOptions {
            language: "en",
            stable: &stable,
            adaptive: &adaptive,
            bond: Some(Bond { familiarity: 85.0, sessions: 14, ..Bond::default() }),
            name: "Haru",
            ..PersonalityOptions::default()
        });
        assert!(close.contains("close friends"));
        assert!(close.contains("do not reset"));
        assert!(close.contains("14 sessions"));

        let de = personality_brief(&PersonalityOptions {
            language: "de",
            stable: &stable,
            adaptive: &adaptive,
            bond: Some(Bond { familiarity: 45.0, sessions: 3, ..Bond::default() }),
            name: "Haru",
            ..PersonalityOptions::default()
        });
        assert!(de.contains("warm, direkt, locker"));
        assert!(de.contains("befreundet"));

        let brief = memory_brief(&[mem("a", "Likes coffee", json!({"category": "food"}))], "en", 8, 900, &[]);
        assert!(brief.contains("about your friend"));
        assert!(brief.contains("do not recite"));
    }

    #[test]
    fn extraction_finds_first_person_statements() {
        let found = extract_memories("Hi. I like coffee and I work at a bakery. My name is Alex.", 8);
        assert!(found.iter().any(|memory| memory.content.contains("I like coffee")));
    }
}