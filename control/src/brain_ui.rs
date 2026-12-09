//! Brain workspace: the live knowledge graph as the page's main view
//! (control/docs/BRAIN_GRAPH.md phases 1-3). The force-directed engine is in
//! `graph.rs`; this module owns its Rune presentation, the inspector, the
//! activity drawer and the compact graph menus.
//!
//! Data is real only: the graph comes from the brain snapshot / event stream
//! through the reducer (`brain.rs`), never from a mock table. The `brain-rich`
//! dev scene is the one exception and is marked DEV on screen.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use rune::tok::type_;
use rune::{
    Cx, Drag, El, Icon, LineCap, Phase, PointerEvent, ScrollSpec, Shape, TextEdit, TextStyle, Tx,
    WheelEvent, col, el, icon, oklch, oklcha, row, text, text_input,
};

use crate::brain::{BrainEvent, NodeKind};
use crate::graph::{self, GraphView, LayoutMode};
use crate::{State, ago, base, card_bottom, card_top, dim, flatten_pairs, ink, line, muted, panel, pressable, raised};

const TOOLBAR_H: f32 = 42.0;
const ACTIVITY_H: f32 = 30.0;
const LABEL_BUDGET: usize = 220;
const INSPECTOR_DEFAULT: f32 = 340.0;

fn micro() -> TextStyle {
    TextStyle::new(10.0, 500.0)
}

fn zero() -> El {
    el().size(0.0, 0.0)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Controls,
    Filter,
}

#[derive(Clone, Debug)]
pub struct ActivityRow {
    pub seq: u64,
    pub summary: String,
    pub ago: String,
    pub badge: &'static str,
    pub target: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ContextMenu {
    pub at: [f32; 2],
    pub node: Option<String>,
}

/// One drill-down level of the Brain workspace: the whole brain, one person's
/// brain, or one category inside it. Memory detail is shown in place, not as
/// another level.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FocusLevel {
    #[default]
    Overview,
    Person(String),
    Category(String, String),
}

impl FocusLevel {
    pub fn person(&self) -> Option<&str> {
        match self {
            FocusLevel::Overview => None,
            FocusLevel::Person(person) => Some(person),
            FocusLevel::Category(person, _) => Some(person),
        }
    }

    pub fn category(&self) -> Option<&str> {
        match self {
            FocusLevel::Category(_, category) => Some(category),
            _ => None,
        }
    }

    pub fn parent(&self) -> FocusLevel {
        match self {
            FocusLevel::Overview => FocusLevel::Overview,
            FocusLevel::Person(_) => FocusLevel::Overview,
            FocusLevel::Category(person, _) => FocusLevel::Person(person.clone()),
        }
    }
}

/// Everything the Brain workspace keeps besides the reducer and the engine.
pub struct BrainUi {
    pub view: GraphView,
    /// Last laid-out canvas size, needed by pointer/wheel handlers.
    pub canvas: [f32; 2],
    /// Last pointer position in canvas points (double press has no point).
    pub pointer: [f32; 2],
    /// Whether the pointer is currently over the graph canvas.
    pub pointer_inside: bool,
    pub inspector_open: bool,
    pub inspector_w: f32,
    pub inspector_tab: usize,
    pub inspector_for: String,
    pub drawer: bool,
    pub activity_filter: usize,
    pub activity: Vec<ActivityRow>,
    pub activity_rev: u64,
    pub activity_at: Option<Instant>,
    pub panel: Option<Panel>,
    pub panel_tab: usize,
    pub search: TextEdit,
    pub context: Option<ContextMenu>,
    pub detail: Option<serde_json::Value>,
    pub detail_for: String,
    pub detail_rev: u64,
    pub detail_at: Option<Instant>,
    pub detail_error: String,
    pub snapshot_tried: bool,
    pub snapshot_at: Option<Instant>,
    pub snapshot_error: String,
    pub stream_live: bool,
    pub ever_ok: bool,
    pub last_ok: Option<Instant>,
    pub last_error: String,
    pub last_seq: u64,
    pub paused: bool,
    pub animate_new: bool,
    pub animate_edges: bool,
    pub highlight_retrieval: bool,
    pub follow_selected: bool,
    pub follow_new: bool,
    pub speed: f32,
    pub intensity: f32,
    pub reduced_motion: bool,
    /// 0 = every frame, else the cap in frames per second.
    pub fps_limit: u32,
    pub notice: String,
    pub dev: bool,
    /// Current drill-down level and the camera zoom it was entered at
    /// (the wheel-out pop threshold is relative to it).
    pub level: FocusLevel,
    pub level_zoom: f32,
    /// A level was set without running its focus transition yet.
    pub level_pending: bool,
    /// Memory whose full text is shown in the in-place strip.
    pub memory_focus: Option<String>,
    pub origin: &'static str,
    pub force_snapshot: bool,
    /// Last (revision, nodes, edges) mirrored into the engine.
    graph_signature: Option<(u64, u64, u64)>,
    /// Cached colors derived from real ownership links, refreshed with the graph.
    node_colors: HashMap<String, [f32; 3]>,
    /// Backoff after a failed brain read, so the UI thread does not retry a
    /// dead endpoint on every poll.
    pub retry_at: Option<Instant>,
}

impl Default for BrainUi {
    fn default() -> Self {
        Self {
            view: GraphView::new(),
            canvas: [0.0, 0.0],
            pointer: [0.0, 0.0],
            pointer_inside: false,
            inspector_open: false,
            inspector_w: INSPECTOR_DEFAULT,
            inspector_tab: 0,
            inspector_for: String::new(),
            drawer: false,
            activity_filter: 0,
            activity: Vec::new(),
            activity_rev: u64::MAX,
            activity_at: None,
            panel: None,
            panel_tab: 0,
            search: TextEdit::new(""),
            context: None,
            detail: None,
            detail_for: String::new(),
            detail_rev: u64::MAX,
            detail_at: None,
            detail_error: String::new(),
            snapshot_tried: false,
            snapshot_at: None,
            snapshot_error: String::new(),
            stream_live: false,
            ever_ok: false,
            last_ok: None,
            last_error: String::new(),
            last_seq: 0,
            paused: false,
            animate_new: true,
            animate_edges: true,
            highlight_retrieval: true,
            follow_selected: false,
            follow_new: false,
            speed: 1.0,
            intensity: 1.0,
            reduced_motion: false,
            fps_limit: 0,
            notice: String::new(),
            dev: false,
            level: FocusLevel::Overview,
            level_zoom: 1.0,
            level_pending: false,
            memory_focus: None,
            origin: "none",
            force_snapshot: false,
            graph_signature: None,
            node_colors: HashMap::new(),
            retry_at: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Live state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveState {
    Live,
    Connecting,
    Synchronizing,
    Reconnecting,
    Paused,
    Offline,
}

impl LiveState {
    pub fn label(self) -> &'static str {
        match self {
            LiveState::Live => "LIVE",
            LiveState::Connecting => "CONNECTING",
            LiveState::Synchronizing => "SYNCING",
            LiveState::Reconnecting => "RECONNECTING",
            LiveState::Paused => "PAUSED",
            LiveState::Offline => "OFFLINE",
        }
    }

    /// Only a working sync may light the indicator.
    pub fn active(self) -> bool {
        matches!(self, LiveState::Live)
    }
}

fn live_state(s: &State) -> LiveState {
    let ui = &s.brain_ui;
    if ui.paused {
        return LiveState::Paused;
    }
    if s.brain.needs_resync() {
        return LiveState::Synchronizing;
    }
    if ui.stream_live {
        return LiveState::Live;
    }
    let age = ui.last_ok.map(|t| t.elapsed().as_secs_f32()).unwrap_or(f32::INFINITY);
    if age < 3.5 {
        LiveState::Live
    } else if ui.ever_ok && age < 45.0 {
        LiveState::Reconnecting
    } else if ui.ever_ok {
        LiveState::Offline
    } else if !ui.last_error.is_empty() || !ui.snapshot_error.is_empty() {
        LiveState::Offline
    } else {
        LiveState::Connecting
    }
}

/// A successful brain read: marks the connection as usable.
pub fn mark_ok(s: &mut State) {
    s.brain_ui.ever_ok = true;
    s.brain_ui.last_ok = Some(Instant::now());
    s.brain_ui.last_error.clear();
    s.brain_ui.retry_at = None;
}

/// Whether a failed brain read may be retried (8 s backoff).
pub fn retry_ready(s: &State) -> bool {
    s.brain_ui.retry_at.is_none_or(|t| t.elapsed().as_secs_f32() > 8.0)
}

/// Record a failed brain read and back off.
pub fn mark_fail(s: &mut State, error: String) {
    s.brain_ui.last_error = error;
    s.brain_ui.retry_at = Some(Instant::now());
}

/// Fold one event into the workspace (called for both SSE and polling).
pub fn observe(s: &mut State, ev: &BrainEvent) {
    s.brain_ui.last_seq = ev.seq;
    s.brain_ui.last_ok = Some(Instant::now());
    s.brain_ui.ever_ok = true;
    if s.brain_ui.highlight_retrieval && matches!(ev.kind.as_str(), "MemoryRetrieved" | "memory_retrieved") {
        s.brain_ui.view.pulse_retrieval(&ev.ids);
    }
    if s.brain_ui.animate_new && ev.kind.to_ascii_lowercase().contains("memory") {
        // The reveal itself is driven by sync(); this just keeps the engine hot.
        s.brain_ui.view.reheat(0.3);
    }
}

// ---------------------------------------------------------------------------
// Per-frame work
// ---------------------------------------------------------------------------

/// Step the engine and mirror new data. `active` is true while the Brain page
/// is the shown page: no graph work while it is hidden.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx, active: bool) -> bool {
    s.brain_ui.stream_live = s.brain_live;
    if !active {
        return false;
    }
    // Menu state is the source of truth for the engine's motion switches.
    let (speed, reduced, animate_nodes, animate_edges) = (
        s.brain_ui.speed,
        s.brain_ui.reduced_motion,
        s.brain_ui.animate_new,
        s.brain_ui.animate_edges,
    );
    s.brain_ui.view.anim_speed = speed;
    s.brain_ui.view.reduced_motion = reduced;
    s.brain_ui.view.animate_nodes = animate_nodes;
    s.brain_ui.view.animate_edges = animate_edges;
    // Only rebuild the projection when the graph actually moved: no work while idle.
    let signature = {
        let graph = s.brain.graph();
        (graph.revision(), graph.node_count() as u64, graph.edge_count() as u64)
    };
    let mut changed = false;
    if s.brain_ui.graph_signature != Some(signature) {
        s.brain_ui.graph_signature = Some(signature);
        let data = s.brain.graph().data();
        changed = s.brain_ui.view.sync(&data);
        s.brain_ui.node_colors = graph_node_colors(&s.brain_ui.view);
        // Refresh membership as new memories arrive, without reframing the
        // user's camera or restarting the focus transition on each event.
        if !s.brain_ui.level_pending {
            if let Some(ids) = focus_ids(s, &s.brain_ui.level) {
                if let Some(focused) = s.brain_ui.view.subgraph.as_mut() {
                    focused.ids = ids;
                } else {
                    s.brain_ui.view.set_subgraph(Some(graph::Subgraph { ids, anchor: s.brain_ui.level.person().map(str::to_string) }));
                    s.brain_ui.view.subgraph_fade = 1.0;
                }
            }
        }
    }
    // Focus only after syncing: otherwise a person opened at startup would
    // capture an empty set of memories before the graph is projected.
    if s.brain_ui.level_pending {
        s.brain_ui.level_pending = false;
        apply_focus(s, s.brain_ui.canvas);
        changed = true;
    }
    // A vanished selection drops cleanly; the inspector never shows stale ids.
    if let Some(id) = s.brain_ui.view.selected.clone() {
        if !s.brain_ui.view.has_node(&id) {
            s.brain_ui.view.selected = None;
        }
    }
    if let Some(id) = s.brain_ui.view.hover.clone() {
        if !s.brain_ui.view.has_node(&id) {
            s.brain_ui.view.hover = None;
        }
    }
    // Follow new memories is opt-in: the camera never moves by itself otherwise.
    if changed && s.brain_ui.follow_new && s.brain_ui.canvas[0] > 1.0 {
        if let Some(id) = s.brain_ui.view.last_added.clone() {
            s.brain_ui.view.center_on_node(&id, s.brain_ui.canvas);
        }
    }
    if s.brain_ui.paused {
        // Pause stops the visualization only: the data above still landed.
        s.brain_ui.view.finish_animations();
    }
    changed |= s.brain_ui.view.step(now);
    rebuild_activity(s, now);
    if s.brain_ui.view.needs_frame() && !s.brain_ui.paused {
        let ms = if s.brain_ui.fps_limit == 0 { 0 } else { 1000 / s.brain_ui.fps_limit.max(1) };
        tx.wake_after(Duration::from_millis(ms as u64));
    }
    changed
}

fn rebuild_activity(s: &mut State, now: f64) {
    let since = s.brain.since();
    let stamp_fresh = s.brain_ui.activity_at.is_none_or(|t| t.elapsed().as_millis() > 900);
    if s.brain_ui.activity_rev == since && !(s.brain_ui.drawer && stamp_fresh) {
        return;
    }
    let _ = now;
    let filter = s.brain_ui.activity_filter;
    let mut rows = Vec::new();
    for ev in s.brain.recent(240) {
        let badge = ev.badge();
        let keep = match filter {
            1 => badge == "MEMORY",
            2 => badge == "PERSON" || badge == "ENTITY",
            3 => badge == "RECALL",
            4 => badge == "REVIEW",
            _ => true,
        };
        if !keep {
            continue;
        }
        rows.push(ActivityRow {
            seq: ev.seq,
            summary: ev.summary(),
            ago: ago(ev.at),
            badge,
            target: target_of(ev),
        });
    }
    s.brain_ui.activity = rows;
    s.brain_ui.activity_rev = since;
    s.brain_ui.activity_at = Some(Instant::now());
}

fn target_of(ev: &BrainEvent) -> Option<String> {
    let id = ev.primary_id()?;
    if id.contains(':') {
        return Some(id.to_string());
    }
    match ev.badge() {
        "PERSON" => Some(format!("person:{id}")),
        "MEMORY" | "RECALL" | "REVIEW" => Some(format!("memory:{id}")),
        _ => Some(id.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Network reads
// ---------------------------------------------------------------------------

/// One-second brain refresh: snapshot when needed, details for the selection.
pub fn refresh(s: &mut State) {
    if !s.brain_ui.snapshot_tried || s.brain.needs_resync() || s.brain_ui.force_snapshot {
        s.brain_ui.force_snapshot = false;
        refresh_snapshot(s);
    }
    refresh_detail(s);
}

/// Do not keep previously authorized graph or detail data on screen after
/// the service disconnects or announces a scope reset.
pub fn invalidate_scope(s: &mut State) {
    s.brain.invalidate_scope();
    let camera=s.brain_ui.view.camera;
    s.brain_ui.view=GraphView::new();
    s.brain_ui.view.camera=camera;
    s.brain_ui.level=FocusLevel::Overview;
    s.brain_ui.level_pending=false;
    s.brain_ui.memory_focus=None;
    s.brain_ui.inspector_open=false;
    s.brain_ui.inspector_for.clear();
    s.brain_ui.context=None;
    s.brain_ui.detail=None;
    s.brain_ui.detail_for.clear();
    s.brain_ui.activity.clear();
    s.events.clear();
    s.brain_ui.node_colors.clear();
    s.brain_ui.graph_signature=None;
    s.brain_ui.retry_at=None;
    s.brain_ui.snapshot_tried=false;
    s.brain_ui.force_snapshot=true;
}

fn refresh_snapshot(s: &mut State) {
    if !s.brain_ui.force_snapshot && !retry_ready(s) {
        return;
    }
    let scope = std::env::var("HARU_BRAIN_SCOPE").unwrap_or_default();
    let users = std::env::var("HARU_BRAIN_USERS").unwrap_or_default();
    match crate::bridge::brain_snapshot(&scope, &users, 4000) {
        Ok(value) => {
            if s.brain.apply_snapshot(&value) {
                mark_ok(s);
                s.brain_ui.snapshot_error.clear();
                s.brain_ui.origin = "snapshot";
            } else {
                s.brain_ui.snapshot_error = "snapshot without graph data".to_string();
                s.brain_ui.last_error = s.brain_ui.snapshot_error.clone();
            }
        }
        Err(error) => {
            s.brain_ui.snapshot_error = error.clone();
            mark_fail(s, error);
        }
    }
    s.brain_ui.snapshot_tried = true;
    s.brain_ui.snapshot_at = Some(Instant::now());
}

fn refresh_detail(s: &mut State) {
    // The memory strip and a focused level need details even when the side
    // inspector is closed.
    let target = if let Some(id) = &s.brain_ui.memory_focus {
        Some(id.clone())
    } else if s.brain_ui.inspector_open {
        s.brain_ui.view.selected.clone()
    } else {
        s.brain_ui.level.person().map(str::to_string)
    };
    let Some(id) = target else { return };
    let rev = s.brain.graph().revision();
    let stale = s.brain_ui.detail_for != id || s.brain_ui.detail_rev != rev;
    if !stale || s.brain_ui.detail_at.is_some_and(|t| t.elapsed().as_millis() < 400) || !retry_ready(s) {
        return;
    }
    s.brain_ui.detail_at = Some(Instant::now());
    match crate::bridge::brain_node(&id) {
        Ok(value) => {
            s.brain_ui.detail = Some(value);
            s.brain_ui.detail_error.clear();
            mark_ok(s);
        }
        Err(error) => {
            s.brain_ui.detail = None;
            mark_fail(s, error.clone());
            s.brain_ui.detail_error = error;
        }
    }
    s.brain_ui.detail_for = id;
    s.brain_ui.detail_rev = rev;
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn select_node(s: &mut State, id: &str) {
    if s.brain_ui.follow_selected && s.brain_ui.canvas[0] > 1.0 {
        s.brain_ui.view.center_on_node(id, s.brain_ui.canvas);
    }
    s.brain_ui.view.selected = Some(id.to_string());
    s.brain_ui.inspector_open = false;
    s.brain_ui.inspector_for = id.to_string();
    s.brain_ui.inspector_tab = 0;
    s.brain_ui.detail_at = None;
    s.brain_ui.context = None;
}

/// Act on a node from anywhere (activity, inspector); a deleted entity only
/// yields a notice.
fn jump_to(s: &mut State, id: &str) {
    if !s.brain_ui.view.has_node(id) {
        s.brain_ui.notice = format!("{id} is no longer in the graph");
        return;
    }
    s.brain_ui.notice.clear();
    let in_level = s.brain_ui.view.subgraph.as_ref().is_none_or(|focused| focused.ids.contains(id));
    if !in_level {
        go_overview(s);
    } else if s.brain_ui.canvas[0] > 1.0 {
        s.brain_ui.view.center_on_node(id, s.brain_ui.canvas);
    }
    activate_node(s, id);
}

/// What a click on a node does: people drill in, memories open their text in
/// place, everything else inspects.
fn activate_node(s: &mut State, id: &str) {
    let Some(kind) = s.brain_ui.view.node(id).map(|node| node.kind) else { return };
    match kind {
        NodeKind::Person | NodeKind::SelfNode => open_person(s, id),
        NodeKind::Memory => {
            s.brain_ui.memory_focus = Some(id.to_string());
            s.brain_ui.inspector_open = false;
            s.brain_ui.detail_at = None;
        }
        _ => { select_node(s, id); s.brain_ui.memory_focus = Some(id.to_string()); },
    }
}

fn open_person(s: &mut State, person: &str) {
    s.brain_ui.level = FocusLevel::Person(person.to_string());
    apply_focus(s, s.brain_ui.canvas);
}

fn open_category(s: &mut State, category: &str) {
    let Some(person) = s.brain_ui.level.person().map(str::to_string) else { return };
    s.brain_ui.level = FocusLevel::Category(person, category.to_string());
    apply_focus(s, s.brain_ui.canvas);
}

fn pop_level(s: &mut State) {
    let parent = s.brain_ui.level.parent();
    if parent == s.brain_ui.level {
        return;
    }
    s.brain_ui.level = parent;
    apply_focus(s, s.brain_ui.canvas);
}

fn go_overview(s: &mut State) {
    s.brain_ui.level = FocusLevel::Overview;
    apply_focus(s, s.brain_ui.canvas);
}

/// The node ids a level shows; None means the whole brain.
fn focus_ids(s: &State, level: &FocusLevel) -> Option<HashSet<String>> {
    let Some(person) = level.person() else {
        return Some(s.brain_ui.view.nodes.iter().filter(|n| matches!(n.kind, NodeKind::SelfNode | NodeKind::Person)).map(|n| n.id.clone()).collect());
    };
    let mut ids: HashSet<String> = HashSet::from([person.to_string()]);
    match level {
        FocusLevel::Category(_, category) => {
            for id in category_memory_ids(s, person, category) {
                if s.brain_ui.view.has_node(&id) {
                    ids.insert(id);
                }
            }
        }
        _ => {
            // One person's brain: their node plus every memory it connects to.
            for edge in &s.brain_ui.view.edges {
                let other = if edge.from == person { &edge.to } else if edge.to == person { &edge.from } else { continue };
                if s.brain_ui.view.node(other).is_some_and(|node| node.kind == NodeKind::Memory) {
                    ids.insert(other.clone());
                }
            }
        }
    }
    Some(ids)
}

/// Memory node ids of one person's category: the bridge's grouped detail
/// first (real kinds), then the graph's own subtype.
fn category_memory_ids(s: &State, person: &str, category: &str) -> Vec<String> {
    let mut ids = Vec::new();
    if s.brain_ui.detail_for == person {
        if let Some(rows) = s.brain_ui.detail.as_ref().and_then(|d| d["memories"].get(category)).and_then(|v| v.as_array()) {
            for m in rows {
                if let Some(id) = m["id"].as_str() {
                    ids.push(memory_node_id(id));
                }
            }
        }
    }
    if ids.is_empty() {
        for edge in &s.brain_ui.view.edges {
            let other = if edge.from == person { &edge.to } else if edge.to == person { &edge.from } else { continue };
            if let Some(node) = s.brain_ui.view.node(other) {
                if node.kind == NodeKind::Memory && node.subtitle.eq_ignore_ascii_case(category) {
                    ids.push(other.clone());
                }
            }
        }
    }
    ids
}

/// Categories of one person, largest first: grouped detail when it is loaded,
/// otherwise the memory subtypes the graph carries.
fn person_categories(s: &State, person: &str) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    if s.brain_ui.detail_for == person {
        if let Some(map) = s.brain_ui.detail.as_ref().and_then(|d| d["memories"].as_object()) {
            for (kind, rows) in map {
                counts.insert(kind.clone(), rows.as_array().map(Vec::len).unwrap_or(0));
            }
        }
    }
    if counts.is_empty() {
        for edge in &s.brain_ui.view.edges {
            let other = if edge.from == person { &edge.to } else if edge.to == person { &edge.from } else { continue };
            if let Some(node) = s.brain_ui.view.node(other) {
                if node.kind == NodeKind::Memory {
                    let kind = if node.subtitle.is_empty() { "memory".to_string() } else { node.subtitle.clone() };
                    *counts.entry(kind).or_default() += 1;
                }
            }
        }
    }
    let mut rows: Vec<(String, usize)> = counts.into_iter().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows
}

/// English heading for a stored memory kind.
fn category_label(kind: &str) -> String {
    match kind.to_ascii_lowercase().as_str() {
        "fact" => "Facts".to_string(),
        "preference" => "Preferences".to_string(),
        "event" => "Events".to_string(),
        "relationship" => "Relationships".to_string(),
        "boundary" => "Boundaries".to_string(),
        "goal" => "Goals".to_string(),
        "routine" => "Routines".to_string(),
        "insight" => "Insights".to_string(),
        "family" => "Family".to_string(),
        "project" | "projects" => "Projects".to_string(),
        "interest" | "interests" => "Interests".to_string(),
        "communication" => "Communication".to_string(),
        "memory" | "memories" => "Memories".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => "Memories".to_string(),
            }
        }
    }
}

/// Apply a level: focus the subgraph, settle just it, glide the camera there.
fn apply_focus(s: &mut State, view: [f32; 2]) {
    let level = s.brain_ui.level.clone();
    if view[0] <= 1.0 {
        // Before the first layout the subgraph can switch but the camera
        // stays auto-fitted until a real viewport exists.
        if let Some(ids) = focus_ids(s, &level) {
            s.brain_ui.view.set_subgraph(Some(graph::Subgraph { ids, anchor: level.person().map(str::to_string) }));
        } else {
            s.brain_ui.view.set_subgraph(None);
        }
        // No viewport, no entry animation: show the level as entered.
        s.brain_ui.view.subgraph_fade = 1.0;
        s.brain_ui.memory_focus = None;
        s.brain_ui.panel = None;
        s.brain_ui.context = None;
        return;
    }
    s.brain_ui.view.camera = s.brain_ui.view.camera_at(view);
    match focus_ids(s, &level) {
        Some(ids) => {
            s.brain_ui.view.set_subgraph(Some(graph::Subgraph { ids: ids.clone(), anchor: level.person().map(str::to_string) }));
            // Lay the focused subgraph out before framing it: the tween then
            // goes to its final place, not to a half-settled one.
            let target = s.brain_ui.view.camera_for(Some(&ids), view, if level.person().is_some() { 96.0 } else { 46.0 }, if level.person().is_some() { 2.1 } else { 1.4 });
            s.brain_ui.level_zoom = target.zoom;
            s.brain_ui.view.tween_camera(target, 0.6);
        }
        None => {
            s.brain_ui.view.set_subgraph(None);
            let target = s.brain_ui.view.camera_for(None, view, 46.0, 1.4);
            s.brain_ui.level_zoom = target.zoom;
            s.brain_ui.view.tween_camera(target, 0.6);
        }
    }
    s.brain_ui.detail_at = None;
    s.brain_ui.view.selected = level.person().map(str::to_string);
    s.brain_ui.inspector_open = false;
    s.brain_ui.memory_focus = None;
    s.brain_ui.panel = None;
    s.brain_ui.context = None;
}

fn toggle_pin(s: &mut State, id: &str) {
    if s.brain_ui.view.pinned.remove(id) {
        if let Some(i) = s.brain_ui.view.node_index(id) {
            s.brain_ui.view.nodes[i].pinned = false;
        }
    } else {
        s.brain_ui.view.pinned.insert(id.to_string());
        if let Some(i) = s.brain_ui.view.node_index(id) {
            s.brain_ui.view.nodes[i].pinned = true;
        }
    }
    s.brain_ui.view.reheat(0.2);
}

// ---------------------------------------------------------------------------
// Workspace
// ---------------------------------------------------------------------------

pub fn workspace(s: &State, cx: &mut Cx<State>, compact: bool) -> El {
    let view = cx.layout_size("brain-canvas").unwrap_or([640.0, 420.0]);
    let main = col().grow(1.0).min_w(0.0).min_h(0.0).h_full()
        .child(toolbar(s, compact))
        .child(el().w_full().h(1.0).fill(line()))
        .child(graph_area(s, view, false, cx.system_reduced_motion()));
    // grow, not w_full: the sidebar shares this row, so 100% would overflow it.
    col().key("brain-workspace").grow(1.0).min_w(0.0).h_full().min_h(0.0)
        .linear_gradient(std::f32::consts::PI, [(0.0, oklch(0.105, 0.0, 0.0)), (1.0, base())])
        .child(main)
}

fn inspector_width(s: &State, workspace_w: f32, docked: bool) -> f32 {
    if !docked {
        return 0.0;
    }
    // Keep the graph at 65-75% of the workspace whenever the window allows it.
    let max_for_graph = (workspace_w * 0.34).max(250.0);
    s.brain_ui.inspector_w.clamp(250.0, max_for_graph.min(460.0))
}

// ---------------------------------------------------------------------------
// Toolbar
// ---------------------------------------------------------------------------

fn toolbar(s: &State, compact: bool) -> El {
    let state = live_state(s);
    let mut bar = row().w_full().h(TOOLBAR_H).px(if compact { 8.0 } else { 12.0 }).center().gap(if compact { 5.0 } else { 8.0 })
        .fill(panel())
        .child(text("Brain").font(type_::TITLE).color(ink()))
        .child(el().key("brain-live-dot").size(6.0, 6.0).radius(3.0)
            .fill(if state.active() { ink() } else { dim() })
            .shadow(0.0, if state.active() { 8.0 } else { 0.0 }, oklcha(0.98, 0.0, 0.0, 0.4)))
        .child(el().key("brain-live-state").child(text(state.label()).font(micro()).color(if state.active() { ink() } else { dim() })));
    if state.active() {
        bar = bar.child(el().size(5.0, 5.0).radius(3.0).fill(oklcha(0.98, 0.0, 0.0, 0.35)));
    }
    if s.brain_ui.dev {
        bar = bar.child(el().key("brain-dev").h(16.0).px(5.0).radius(4.0).center()
            .fill(raised()).border(1.0, line())
            .child(text(if compact { "DEV" } else { "DEV SCENE" }).font(micro()).color(muted())));
    }
    if !compact {
        bar = bar.child(text(format!("{} nodes · {} edges · rev {}", s.brain_ui.view.nodes.len(), s.brain_ui.view.edges.len(), s.brain.graph().revision()))
            .font(micro()).color(dim()));
    }
    bar = bar.child(el().grow(1.0)).child(search_field(s, compact));
    if !compact {
        bar = bar.child(tool_button(&ICON_FIT, "Full brain", false, |st: &mut State| go_overview(st)));
    }
    bar
}

fn search_field(s: &State, compact: bool) -> El {
    let mut field = el().h(26.0).radius(7.0).fill(oklcha(0.0, 0.0, 0.0, 0.25)).border(1.0, line()).center_y().px(7.0);
    field = if compact { field.grow(1.0).min_w(48.0) } else { field.w(210.0) };
    field.child(
        text_input(&s.brain_ui.search, micro()).key("brain-search").label("Search nodes").color(ink())
            .placeholder("Search nodes", dim())
            .w_full().single_line()
            .on_edit(|st: &mut State| {
                let query = st.brain_ui.search.text.trim().to_lowercase();
                st.brain_ui.view.filter.text = query;
                &mut st.brain_ui.search
            }),
    )
}

fn tool_button(icon_ref: &'static Icon, tip: &'static str, active: bool, press: impl Fn(&mut State) + 'static) -> El {
    pressable(el().key(tip).size(26.0, 26.0).radius(7.0).center()
        .role("button").label(tip)
        .fill(if active { raised() } else { oklcha(0.0, 0.0, 0.0, 0.0) })
        .border(1.0, if active { line() } else { oklcha(0.0, 0.0, 0.0, 0.0) })
        .on_press(press)
        .child(icon(icon_ref, 14.0).color(if active { ink() } else { muted() })))
}

// ---------------------------------------------------------------------------
// Graph canvas
// ---------------------------------------------------------------------------

struct NodeDraw {
    pos: [f32; 2],
    radius: f32,
    tint: [f32; 3],
    alpha: f32,
    hot: f32,
    pulse: f32,
    selected: bool,
    pinned: bool,
    review: bool,
    /// 0..1 cursor proximity.
    proximity: f32,
}

const NEUTRAL_NODE_COLOR: [f32; 3] = [0.56, 0.60, 0.62];
const SELF_NODE_COLOR: [f32; 3] = [0.72, 0.69, 0.62];

/// Stable muted hue from the person's ID, not their layout or display name.
fn person_color(id: &str) -> [f32; 3] {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in id.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    // Avalanche nearby IDs (e.g. sequential Discord IDs) across the palette.
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58476d1ce4e5b9);
    hash ^= hash >> 27;
    hash = hash.wrapping_mul(0x94d049bb133111eb);
    hash ^= hash >> 31;
    let hue = 0.26 + ((hash >> 32) as f32 / u32::MAX as f32) * 0.68;
    let saturation = 0.32;
    let lightness = 0.58;
    let chroma = (1.0_f32 - (2.0_f32 * lightness - 1.0_f32).abs()) * saturation;
    let x = chroma * (1.0 - ((hue * 6.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (hue * 6.0) as u32 {
        0 => (chroma, x, 0.0), 1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x), 3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma), _ => (chroma, 0.0, x),
    };
    let m = lightness - chroma * 0.5;
    [r + m, g + m, b + m]
}

/// Propagate an owner's color along real graph links, without crossing another
/// owner or treating retrieval queries/decisions as evidence of ownership.
/// Equally close owners leave a node neutral, including shared descendants.
fn graph_node_colors(view: &GraphView) -> HashMap<String, [f32; 3]> {
    const SHARED: usize = usize::MAX - 1;
    let n = view.nodes.len();
    let index: HashMap<&str, usize> = view.nodes.iter().enumerate()
        .map(|(i, node)| (node.id.as_str(), i)).collect();
    let is_owner = |i: usize| matches!(view.nodes[i].kind, NodeKind::SelfNode | NodeKind::Person);
    let is_transient = |i: usize| matches!(view.nodes[i].kind, NodeKind::Query | NodeKind::Decision);
    let mut links = vec![Vec::new(); n];
    for edge in &view.edges {
        if edge.kind == "retrieved" { continue; }
        let (Some(&a), Some(&b)) = (index.get(edge.from.as_str()), index.get(edge.to.as_str())) else { continue };
        if is_transient(a) || is_transient(b) { continue; }
        links[a].push(b);
        links[b].push(a);
    }
    let mut distance = vec![usize::MAX; n];
    let mut owner = vec![None; n];
    let mut queue = VecDeque::new();
    for i in 0..n {
        if is_owner(i) { distance[i] = 0; owner[i] = Some(i); queue.push_back(i); }
    }
    while let Some(i) = queue.pop_front() {
        for &next in &links[i] {
            if is_owner(next) { continue; }
            let next_distance = distance[i] + 1;
            if next_distance < distance[next] {
                distance[next] = next_distance;
                owner[next] = owner[i];
                queue.push_back(next);
            } else if next_distance == distance[next] && owner[next] != owner[i] && owner[next] != Some(SHARED) {
                owner[next] = Some(SHARED);
                queue.push_back(next);
            }
        }
    }
    view.nodes.iter().enumerate().map(|(i, node)| {
        let tint = match owner[i] {
            Some(root) if root != SHARED && view.nodes[root].kind == NodeKind::SelfNode => SELF_NODE_COLOR,
            Some(root) if root != SHARED => person_color(&view.nodes[root].id),
            _ => NEUTRAL_NODE_COLOR,
        };
        (node.id.clone(), tint)
    }).collect()
}

struct EdgeDraw {
    a: [f32; 2],
    b: [f32; 2],
    alpha: f32,
    heat: f32,
    reveal: f32,
    weight: u32,
}

fn graph_area(s: &State, view: [f32; 2], _overlay: bool, system_reduced_motion: bool) -> El {
    let engine = &s.brain_ui.view;
    let camera = engine.camera_at(view);
    let visible = engine.visible_nodes(view);
    // Root names remain visible in the overview even at low zoom or when
    // the ordinary label budget/display setting would suppress them.
    let candidates = if s.brain_ui.level == FocusLevel::Overview {
        visible.clone()
    } else {
        engine.label_nodes(view, LABEL_BUDGET)
    };
    let labels: Vec<usize> = candidates.into_iter()
        .filter(|&i| show_graph_label(&s.brain_ui.level, engine.nodes[i].kind))
        .collect();
    let pointer = if s.brain_ui.pointer_inside { Some(s.brain_ui.pointer) } else { None };
    // Eased presence of the hover (the hovered node's own `hot`): drives the
    // recede of everything unrelated, so it fades in and out, never snaps.
    let hover_presence = engine.hover.as_ref().and_then(|id| engine.node(id)).map(|node| node.hot).unwrap_or(0.0);
    let mut draw_nodes = Vec::with_capacity(visible.len());
    for &i in &visible {
        let node = &engine.nodes[i];
        let screen = camera.screen(node.pos);
        let proximity = pointer
            .map(|p| {
                let dx = screen[0] - p[0];
                let dy = screen[1] - p[1];
                (1.0 - ((dx * dx + dy * dy).sqrt() / 190.0)).clamp(0.0, 1.0)
            })
            .unwrap_or(0.0);
        let pos = screen;
        let alpha = engine.node_alpha(i) * (1.0 - 0.25 * hover_presence * (1.0 - node.hot));
        draw_nodes.push(NodeDraw {
            pos,
            radius: engine.screen_radius(i, view),
            tint: s.brain_ui.node_colors.get(&node.id).copied().unwrap_or(NEUTRAL_NODE_COLOR),
            alpha,
            hot: node.hot,
            pulse: node.pulse,
            selected: engine.selected.as_deref() == Some(node.id.as_str()),
            pinned: engine.pinned.contains(&node.id),
            review: node.status == "review" || node.kind == NodeKind::Candidate,
            proximity,
        });
    }
    let mut draw_edges = Vec::with_capacity(engine.edges.len());
    if engine.display.relationships {
        for edge in &engine.edges {
            let alpha = engine.edge_alpha(edge);
            if alpha <= 0.01 {
                continue;
            }
            let (Some(a), Some(b)) = (engine.node_index(&edge.from), engine.node_index(&edge.to)) else { continue };
            let pa = camera.screen(engine.nodes[a].pos);
            let pb = camera.screen(engine.nodes[b].pos);
            if (pa[0] < -40.0 && pb[0] < -40.0) || (pa[0] > view[0] + 40.0 && pb[0] > view[0] + 40.0)
                || (pa[1] < -40.0 && pb[1] < -40.0) || (pa[1] > view[1] + 40.0 && pb[1] > view[1] + 40.0)
            {
                continue;
            }
            draw_edges.push(EdgeDraw {
                a: pa,
                b: pb,
                alpha,
                heat: engine.edge_heat(edge),
                reveal: edge.reveal,
                weight: edge.weight,
            });
        }
    }
    let edge_width = engine.display.edge_width;
    let intensity = s.brain_ui.intensity;
    let shape = move |_size: [f32; 2], _scale: f32| build_shape(&draw_edges, edge_width, intensity);
    let mut area = el().key("brain-canvas").grow(1.0).min_w(0.0).min_h(0.0).h_full()
        .fill(oklch(0.085, 0.0, 0.0))
        .clip_rounded(0.0)
        .on_layout(|st: &mut State, [_, _, w, h]| {
            st.brain_ui.canvas = [w, h];
        })
        .on_hover_change(|st: &mut State, inside: bool, _tx: &mut Tx| st.brain_ui.pointer_inside = inside)
        .on_pointer_move_local(|st: &mut State, ev: PointerEvent, _tx: &mut Tx| {
            st.brain_ui.pointer = [ev.x, ev.y];
            let view = [ev.w, ev.h];
            let hit = st.brain_ui.view.hit([ev.x, ev.y], view);
            let id = hit.map(|i| st.brain_ui.view.nodes[i].id.clone());
            if st.brain_ui.view.hover != id {
                st.brain_ui.view.hover = id;
            }
        })
        .on_drag(graph_drag)
        .on_wheel(graph_wheel)
        .on_secondary_press_local(|st: &mut State, ev: PointerEvent, _tx: &mut Tx| {
            let view = [ev.w, ev.h];
            let hit = st.brain_ui.view.hit([ev.x, ev.y], view);
            let node = hit.map(|i| st.brain_ui.view.nodes[i].id.clone());
            st.brain_ui.context = Some(ContextMenu { at: [ev.x, ev.y], node });
            st.brain_ui.panel = None;
        })
        .on_double_press(|st: &mut State| {
            let view = st.brain_ui.canvas;
            if let Some(i) = st.brain_ui.view.hit(st.brain_ui.pointer, view) {
                let id = st.brain_ui.view.nodes[i].id.clone();
                activate_node(st, &id);
            }
        })
        .on_escape(|st: &mut State, _tx: &mut Tx| escape(st));
    let motion = s.animations && !s.brain_ui.paused && !s.brain_ui.reduced_motion && !system_reduced_motion;
    area = area.child(brain_background(pointer, motion));
    if engine.display.grid {
        area = area.child(el().key("brain-grid").absolute(0.0, 0.0).w_full().h_full().shader(grid_shader(camera)));
    }
    area = area
        .child(el().absolute(0.0, 0.0).w_full().h_full().shape_with(shape))
        .child(node_layer(&draw_nodes, intensity))
        .child(label_layer(s, view, &labels))
        .child(hover_tip(s, view))
        .child(memory_strip(s, view))
        .child(level_layer(s, view))
        .child(zoom_controls(s, view))
        .child(scale_readout(s, view))
        .child(hint_line(s, view));
    if s.brain_ui.view.nodes.len() <= 1 {
        area = area.child(empty_state(s, view));
    }
    if !s.brain_ui.notice.is_empty() {
        area = area.child(el().absolute(8.0, (view[1] - 26.0).max(8.0)).h(20.0).px(8.0).radius(6.0).center()
            .fill(oklcha(0.0, 0.0, 0.0, 0.6)).border(1.0, line())
            .child(text(s.brain_ui.notice.clone()).font(micro()).color(muted())));
    }
    area
}

fn graph_drag(s: &mut State, d: &mut Drag, _tx: &mut Tx) {
    let view = [d.w, d.h];
    match d.phase {
        Phase::Down => {
            s.brain_ui.pointer = [d.x, d.y];
            s.brain_ui.context = None;
            let hit = s.brain_ui.view.hit([d.x, d.y], view);
            if let Some(i) = hit {
                let id = s.brain_ui.view.nodes[i].id.clone();
                let camera = s.brain_ui.view.camera_at(view);
                let world = camera.world([d.x, d.y]);
                let pos = s.brain_ui.view.nodes[i].pos;
                d.set_data_xy([pos[0] - world[0], pos[1] - world[1]]);
                d.data = i as f32;
                s.brain_ui.view.dragging = Some(id.clone());
                s.brain_ui.view.nodes[i].pinned = true;
                s.brain_ui.view.selected = Some(id.clone());
                s.brain_ui.context = None;
                s.brain_ui.detail_at = None;
            } else {
                s.brain_ui.view.panning = true;
                d.set_data_xy([d.x, d.y]);
                s.brain_ui.view.selected = None;
            }
        }
        Phase::Move => {
            s.brain_ui.pointer = [d.x, d.y];
            if s.brain_ui.view.dragging.is_some() {
                let i = d.data as usize;
                let camera = s.brain_ui.view.camera_at(view);
                let world = camera.world([d.x, d.y]);
                let grab = d.data_xy();
                if let Some(node) = s.brain_ui.view.nodes.get_mut(i) {
                    node.pos = [world[0] + grab[0], world[1] + grab[1]];
                    node.vel = [0.0, 0.0];
                }
                s.brain_ui.view.reheat(0.25);
            } else if s.brain_ui.view.panning {
                let last = d.data_xy();
                let delta = [d.x - last[0], d.y - last[1]];
                d.set_data_xy([d.x, d.y]);
                s.brain_ui.view.camera_edit(view).pan(delta);
            }
        }
        Phase::Up => {
            let travel = (d.dx * d.dx + d.dy * d.dy).sqrt();
            if let Some(id) = s.brain_ui.view.dragging.take() {
                if let Some(i) = s.brain_ui.view.node_index(&id) {
                    s.brain_ui.view.nodes[i].pinned = s.brain_ui.view.pinned.contains(&id);
                }
                s.brain_ui.view.reheat(0.3);
                // A click, not a drag: people drill in, memories open in place.
                if travel < 5.0 {
                    activate_node(s, &id);
                }
            }
            s.brain_ui.view.panning = false;
        }
    }
}

fn graph_wheel(s: &mut State, ev: WheelEvent, _tx: &mut Tx) -> bool {
    let view = s.brain_ui.canvas;
    if view[0] <= 1.0 {
        return false;
    }
    // Zooming out past the current level's threshold goes back one level,
    // animated by the level tween instead of a plain zoom.
    let factor = graph::wheel_factor(ev.dy, ev.ticks);
    if factor > 1.0 && s.brain_ui.level == FocusLevel::Overview {
        let current = s.brain_ui.view.zoom_ease.map(|ease| ease.target).unwrap_or_else(|| s.brain_ui.view.camera_at(view).zoom);
        let roots = focus_ids(s, &FocusLevel::Overview).unwrap_or_default();
        let boundary = s.brain_ui.view.camera_for(Some(&roots), view, 46.0, 1.4).zoom * 1.35;
        if current * factor >= boundary {
            let camera = s.brain_ui.view.camera_at(view);
            let cursor = [ev.x, ev.y];
            let nearest = s.brain_ui.view.nodes.iter().filter(|n| roots.contains(&n.id)).map(|n| {
                let at = camera.screen(n.pos);
                let d = ((at[0]-cursor[0]).powi(2)+(at[1]-cursor[1]).powi(2)).sqrt();
                (d, n.id.clone())
            }).filter(|(distance, _)| *distance < 110.0).min_by(|a,b| a.0.total_cmp(&b.0));
            if let Some((_, id)) = nearest { open_person(s, &id); return true; }
        }
    }
    if factor < 1.0 && s.brain_ui.level != FocusLevel::Overview {
        let current = s.brain_ui.view.zoom_ease.map(|ease| ease.target).unwrap_or_else(|| s.brain_ui.view.camera_at(view).zoom);
        if current * factor < s.brain_ui.level_zoom * 0.6 {
            pop_level(s);
            return true;
        }
    }
    // Accumulate into a target; the engine eases the camera towards it once
    // per frame, so a burst of high-resolution events is coalesced and the
    // point under the cursor never moves.
    s.brain_ui.view.wheel_zoom(ev.dy, ev.ticks, [ev.x, ev.y], view);
    true
}

fn escape(s: &mut State) {
    if s.brain_ui.context.is_some() {
        s.brain_ui.context = None;
    } else if s.brain_ui.panel.is_some() {
        s.brain_ui.panel = None;
    } else if !s.brain_ui.notice.is_empty() {
        s.brain_ui.notice.clear();
    } else if s.brain_ui.memory_focus.is_some() {
        s.brain_ui.memory_focus = None;
    } else if s.brain_ui.level != FocusLevel::Overview {
        pop_level(s);
    } else if s.brain_ui.view.selected.is_some() {
        s.brain_ui.view.selected = None;
    } else if s.brain_ui.view.focus.is_some() {
        s.brain_ui.view.focus = None;
    }
}

// -- shape ------------------------------------------------------------------

fn build_shape(edges: &[EdgeDraw], edge_width: f32, intensity: f32) -> Shape {
    let mut shape = Shape::new();
    for edge in edges {
        let alpha = edge.alpha;
        if alpha <= 0.01 {
            continue;
        }
        let end = [
            edge.a[0] + (edge.b[0] - edge.a[0]) * edge.reveal,
            edge.a[1] + (edge.b[1] - edge.a[1]) * edge.reveal,
        ];
        let base = edge_base(edge.weight) * alpha;
        let heat = edge.heat.min(1.0) * intensity;
        let color = oklcha(0.9, 0.0, 0.0, (base + 0.30 * heat * alpha).min(0.7));
        let width = (0.6 + heat * 0.9) * edge_width;
        shape = shape.line(edge.a, end, width, LineCap::Round, color);
    }
    shape
}

fn edge_base(weight: u32) -> f32 {
    (0.035 + (weight.min(6) as f32) * 0.008).min(0.08)
}

// -- grid shader ------------------------------------------------------------

const GRID_WGSL: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = max(u_rune.size, vec2<f32>(1.0));
    let off = vec2<f32>(rune_param(0), rune_param(1));
    let zoom = clamp(rune_param(2), 0.0001, 100.0);
    let px = in.uv * size;
    let world = (px - off) / zoom;
    // One grid step per power of two, so the on-screen spacing stays 36..72 px.
    let raw = 36.0 / zoom;
    let step = exp2(ceil(log2(max(raw, 1.0))));
    let g = world / step;
    let fw = max(fwidth(g), vec2<f32>(1e-4));
    let dist = abs(fract(g + vec2<f32>(0.5)) - vec2<f32>(0.5)) / fw;
    let minor = 1.0 - smoothstep(0.0, 1.0, min(dist.x, dist.y));
    let gm = g * 0.25;
    let fwm = max(fwidth(gm), vec2<f32>(1e-4));
    let distm = abs(fract(gm + vec2<f32>(0.5)) - vec2<f32>(0.5)) / fwm;
    let major = 1.0 - smoothstep(0.0, 1.0, min(distm.x, distm.y));
    let axis_x = 1.0 - smoothstep(0.0, 1.4, abs(world.x) * zoom);
    let axis_y = 1.0 - smoothstep(0.0, 1.4, abs(world.y) * zoom);
    let axis = max(axis_x, axis_y);
    let alpha = minor * 0.022 + major * 0.03 + axis * 0.045;
    // Premultiplied alpha, as the Rune shader pipeline expects.
    return vec4<f32>(vec3<f32>(0.86) * alpha, alpha);
}
"#;

// A continuous silk-like field: no decorative points and no tiled cells. The
// pointer bends the field itself, while reduced motion keeps a static canvas.
pub(crate) const BRAIN_BACKGROUND_WGSL: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = max(u_rune.size, vec2<f32>(1.0));
    let aspect = size.x / size.y;
    var p = (in.uv - vec2<f32>(0.5)) * vec2<f32>(aspect, 1.0);
    let mouse = (vec2<f32>(rune_param(0), rune_param(1)) / size - vec2<f32>(0.5)) * vec2<f32>(aspect, 1.0);
    let delta = p - mouse;
    let influence = exp(-dot(delta, delta) * 10.0) * rune_param(2);
    p = p - delta * influence * 0.36;
    let t = u_rune.time * rune_param(3) * 0.12;
    let flow = p.y * 6.0 + p.x * 2.7 + sin(p.x * 2.8 - t) * 0.65 + sin(p.y * 3.0 + t * 0.6) * 0.32;
    let folds = pow(0.5 + 0.5 * cos(flow), 5.0);
    let fine = pow(0.5 + 0.5 * cos(flow * 2.2 + sin(p.x * 1.7 + t) * 0.8), 18.0);
    let light = 0.034 + folds * 0.060 + fine * 0.025 + influence * 0.018;
    return vec4<f32>(vec3<f32>(light * 0.91, light * 0.96, light), 1.0);
}
"#;

fn brain_background(pointer: Option<[f32; 2]>, motion: bool) -> El {
    let p = pointer.unwrap_or([0.0, 0.0]);
    let shader = rune::ElementShader::new(rune::ShaderSpec::new(BRAIN_BACKGROUND_WGSL))
        .uniform_vec4([p[0], p[1], if pointer.is_some() { 1.0 } else { 0.0 }, if motion { 1.0 } else { 0.0 }]);
    let shader = if motion { shader.with_clock() } else { shader };
    el().key("brain-background").absolute(0.0, 0.0).w_full().h_full().shader(shader)
}

// Analytic distance fields keep every node smooth at any zoom, without the
// stacked polygon discs and concentric rings used by the old material.
const NODE_WGSL: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let radius = rune_param(0);
    let opacity = rune_param(1);
    let code = rune_param(2);
    let review = floor(code / 16.0) - floor(code / 32.0) * 2.0;
    let pinned = floor(code / 32.0) - floor(code / 64.0) * 2.0;
    let selected = floor(code / 64.0);
    let p = (in.uv - vec2<f32>(0.5)) * u_rune.size;
    let d = length(p) - radius;
    let aa = max(fwidth(d), 0.7);
    let mask = 1.0 - smoothstep(-aa, aa, d);
    let tint = vec3<f32>(rune_param(4), rune_param(5), rune_param(6));
    let normal = p / max(radius, 1.0);
    let diffuse = clamp(0.73 - normal.y * 0.14 - normal.x * 0.08, 0.48, 1.0);
    let rim = 1.0 - smoothstep(-1.5, 0.0, d);
    let gloss = exp(-dot(normal - vec2<f32>(-0.32, -0.4), normal - vec2<f32>(-0.32, -0.4)) * 5.0) * 0.14;
    let bright = rune_param(3) * 0.14 + selected * 0.18;
    var color = tint * (diffuse + bright) + vec3<f32>(gloss + (1.0 - rim) * 0.10);
    // Review and pinned status remain distinguishable without extra rings.
    color = color * (1.0 - review * 0.12);
    let mark = (1.0 - smoothstep(0.6, 1.5, length(p - vec2<f32>(radius * 0.55, -radius * 0.55)))) * pinned;
    color = mix(color, vec3<f32>(0.95), mark);
    let alpha = mask * opacity;
    return vec4<f32>(color * alpha, alpha);
}
"#;

fn node_layer(nodes: &[NodeDraw], intensity: f32) -> El {
    let mut layer = el().absolute(0.0, 0.0).w_full().h_full();
    for node in nodes {
        if node.alpha <= 0.01 { continue; }
        let code = if node.review { 16.0 } else { 0.0 }
            + if node.pinned { 32.0 } else { 0.0 }
            + if node.selected { 64.0 } else { 0.0 };
        let r = node.radius.max(1.3);
        let side = (r + 2.0) * 2.0;
        let shader = rune::ElementShader::new(rune::ShaderSpec::new(NODE_WGSL))
            .uniform_vec4([r, node.alpha, code, (node.hot + node.proximity * 0.25 + node.pulse * 0.3) * intensity])
            .uniform_vec4([node.tint[0], node.tint[1], node.tint[2], 0.0]);
        layer = layer.child(el().absolute(node.pos[0] - side * 0.5, node.pos[1] - side * 0.5)
            .size(side, side).shader(shader));
    }
    layer
}

fn grid_shader(camera: graph::Camera) -> rune::ElementShader {
    rune::ElementShader::new(rune::ShaderSpec::new(GRID_WGSL))
        .uniform_vec4([camera.offset[0], camera.offset[1], camera.zoom, 0.0])
}

// -- labels -----------------------------------------------------------------

/// Screen rects taken by chrome, so labels never collide with controls.
fn chrome_rects(s: &State, view: [f32; 2]) -> Vec<[f32; 4]> {
    let mut rects = Vec::new();
    let lift = if s.brain_ui.drawer { drawer_height(view) + 8.0 } else { 0.0 };
    rects.push([view[0] - 118.0, view[1] - 34.0 - lift, 116.0, 32.0]);
    if s.brain_ui.level != FocusLevel::Overview {
        rects.push([0.0, 0.0, view[0], 68.0]);
    }
    if s.brain_ui.drawer {
        let h = drawer_height(view);
        rects.push([0.0, view[1] - h - 8.0, view[0], h + 8.0]);
    }
    if s.brain_ui.panel.is_some() {
        let w = (view[0] - 16.0).clamp(220.0, 348.0);
        let h = (view[1] - 24.0).clamp(120.0, 420.0);
        rects.push([(view[0] - w - 8.0).max(8.0), 8.0, w, h]);
    }
    rects
}

fn overlap(a: &[f32; 4], b: &[f32; 4], pad: f32) -> bool {
    a[0] < b[0] + b[2] + pad && b[0] < a[0] + a[2] + pad && a[1] < b[1] + b[3] + pad && b[1] < a[1] + a[3] + pad
}

fn display_name(label: &str, kind: NodeKind) -> &str {
    if kind == NodeKind::Person { label.strip_prefix("person:").unwrap_or(label) } else { label }
}

fn graph_label(label: &str, kind: NodeKind) -> String {
    let name = display_name(label, kind);
    if kind == NodeKind::SelfNode {
        if name.trim().is_empty() || name.eq_ignore_ascii_case("self") { "AI".into() }
        else { format!("AI · {name}") }
    } else { name.to_string() }
}

fn show_graph_label(level: &FocusLevel, kind: NodeKind) -> bool {
    match level {
        FocusLevel::Overview => matches!(kind, NodeKind::Person | NodeKind::SelfNode),
        FocusLevel::Person(_) | FocusLevel::Category(_, _) => !matches!(kind, NodeKind::Person | NodeKind::SelfNode),
    }
}

fn label_layer(s: &State, view: [f32; 2], ids: &[usize]) -> El {
    let engine = &s.brain_ui.view;
    let camera = engine.camera_at(view);
    let mut layer = el().absolute(0.0, 0.0).w_full().h_full();
    // Greedy placement in priority order: a label that would collide with
    // chrome or an already-placed label is skipped (LOD, not overlap).
    let mut placed: Vec<[f32; 4]> = chrome_rects(s, view);
    // The initials inside big nodes are placed first: they own their space.
    for i in std::iter::empty::<usize>() {
        let node = &engine.nodes[i];
        if !matches!(node.kind, NodeKind::SelfNode | NodeKind::Person) || engine.node_alpha(i) <= 0.2 {
            continue;
        }
        let radius = engine.screen_radius(i, view);
        if radius < 11.0 {
            continue;
        }
        let size = monogram_size(radius);
        let at = camera.screen(node.pos);
        placed.push([at[0] - monogram_width(size) * 0.5, at[1] - size * LINE_HEIGHT_EM * 0.5, monogram_width(size), size * LINE_HEIGHT_EM]);
    }
    for &i in ids {
        let node = &engine.nodes[i];
        if s.brain_ui.memory_focus.as_deref() == Some(node.id.as_str()) { continue; }
        let screen = camera.screen(node.pos);
        let radius = engine.screen_radius(i, view);
        let is_overview_root = s.brain_ui.level == FocusLevel::Overview && matches!(node.kind, NodeKind::Person | NodeKind::SelfNode);
        let opacity = if is_overview_root { engine.node_alpha(i).max(0.8) } else { engine.node_alpha(i) * (0.6 + 0.4 * node.hot) };
        let category_level = matches!(s.brain_ui.level, FocusLevel::Category(..));
        let (mut width, style, lines) = match (category_level, node.kind) {
            // Inside a category the stored text itself is the label.
            (true, NodeKind::Memory) => (210.0f32.min(view[0] - 16.0), type_::LABEL, 3),
            (_, NodeKind::Memory) => (140.0f32.min(view[0] - 8.0), micro(), 1),
            (_, NodeKind::Topic) => (140.0f32.min(view[0] - 8.0), micro(), 1),
            _ => (170.0f32.min(view[0] - 8.0), type_::LABEL, 1),
        };
        if is_overview_root {
            let estimated = graph_label(&node.label, node.kind).chars().count().min(40) as f32 * 8.0 + 10.0;
            width = width.min(estimated.max(38.0));
        }
        let x = (screen[0] - width * 0.5).clamp(4.0, (view[0] - width - 4.0).max(4.0));
        // Alternate above/below a node when labels are tall, so neighbouring
        // readable labels do not stack on each other.
        let prefer_above = category_level && node.kind == NodeKind::Memory && i % 2 == 1;
        let below = screen[1] + radius + 3.0;
        let above = screen[1] - radius - 3.0 - lines as f32 * 16.0;
        let candidates = if prefer_above { [above, below] } else { [below, above] };
        let rect = candidates
            .into_iter()
            .filter(|y| *y <= view[1] - 15.0 && *y + lines as f32 * 16.0 >= 0.0)
            .map(|y| [x, y, width, 15.0 * lines as f32])
            .find(|rect| !placed.iter().any(|other| overlap(other, rect, 2.0)))
            .or_else(|| if is_overview_root {
                (1..=12).flat_map(|step| [below + step as f32 * 18.0, above - step as f32 * 18.0])
                    .filter(|y| *y >= 0.0 && *y <= view[1] - 15.0)
                    .map(|y| [x, y, width, 15.0])
                    .find(|rect| !placed.iter().any(|other| overlap(other, rect, 2.0)))
            } else { None })
            // Never silently omit a visible root name in the overview.
            // In especially dense layouts its label may overlap another one.
            .or_else(|| is_overview_root.then(|| [x, below.clamp(0.0, (view[1] - 15.0).max(0.0)), width, 15.0]));
        let Some(rect) = rect else { continue };
        let y = rect[1];
        let cap = if category_level && node.kind == NodeKind::Memory { 160 } else { 40 };
        let name = graph_label(&node.label, node.kind);
        let label = if name.chars().count() > cap { name.chars().take(cap - 1).collect::<String>() + "…" } else { name.to_string() };
        placed.push(rect);
        layer = layer.child(
            text(label).key(format!("label-{}", node.id)).font(style).color(ink_for(node.kind, opacity))
                .w(width).max_lines(lines).truncate().absolute(x, y),
        );
    }
    layer
}

/// Rune's line box for Inter is 1.25 em.
const LINE_HEIGHT_EM: f32 = 1.25;
/// Inter metrics: ascent 0.9688, descent 0.2412, cap height 0.727 em. With the
/// 1.25 em line box the cap's optical centre is 0.6253 em below its top, while
/// the box centre is at 0.625 em - the tiny difference is the cap correction.
const CAP_CENTER_EM: f32 = 0.6253;

fn cap_shift(size: f32) -> f32 {
    (CAP_CENTER_EM - LINE_HEIGHT_EM * 0.5) * size
}

/// Size of the initial drawn inside a big node, and its box width.
fn monogram_size(radius: f32) -> f32 {
    (radius * 0.72).clamp(9.0, 15.0)
}

fn monogram_width(size: f32) -> f32 {
    size + 8.0
}

/// The initial inside nodes large enough for it - the neutral stand-in the
/// brief allows when no character image or Discord avatar is in the data.
fn monogram_layer(s: &State, view: [f32; 2]) -> El {
    let engine = &s.brain_ui.view;
    let camera = engine.camera_at(view);
    let mut layer = el().absolute(0.0, 0.0).w_full().h_full();
    for (i, node) in engine.nodes.iter().enumerate() {
        if !matches!(node.kind, NodeKind::SelfNode | NodeKind::Person) {
            continue;
        }
        let alpha = engine.node_alpha(i);
        if alpha <= 0.2 {
            continue;
        }
        let radius = engine.screen_radius(i, view);
        if radius < 11.0 {
            continue;
        }
        let Some(initial) = display_name(&node.label, node.kind).chars().next().map(|c| c.to_uppercase().to_string()) else { continue };
        let at = camera.screen(node.pos);
        let size = monogram_size(radius);
        let width = monogram_width(size);
        let height = size * LINE_HEIGHT_EM;
        if at[0] - width * 0.5 < 0.0 || at[0] + width * 0.5 > view[0] || at[1] - height * 0.5 < 0.0 || at[1] + height * 0.5 > view[1] {
            continue;
        }
        // Optical centering on both axes: the wrapper centers the glyph box,
        // and the cap-height correction puts the cap's centre - not the line
        // box's - exactly on the node centre, for every node size.
        layer = layer.child(
            el().key(format!("mono-{}", node.id))
                .absolute(at[0] - width * 0.5, at[1] - height * 0.5 + cap_shift(size))
                .w(width).h(height).center()
                .child(text(initial).font(TextStyle::new(size, 600.0)).color(oklcha(0.97, 0.0, 0.0, alpha * 0.92))),
        );
    }
    layer
}

fn ink_for(kind: NodeKind, alpha: f32) -> rune::Color {
    let (l, a) = match kind {
        NodeKind::SelfNode => (0.97, 1.0),
        NodeKind::Person => (0.9, 0.88),
        NodeKind::Topic => (0.74, 0.8),
        NodeKind::Candidate => (0.6, 0.8),
        NodeKind::Query | NodeKind::Decision => (0.62, 0.75),
        NodeKind::Entity => (0.62, 0.7),
        NodeKind::Memory => (0.66, 0.66),
    };
    oklcha(l, 0.0, 0.0, (a * alpha).clamp(0.0, 1.0))
}

// -- overlays ---------------------------------------------------------------

fn hover_tip(s: &State, view: [f32; 2]) -> El {
    // Overview names are already rendered at their points; do not turn the
    // newly visible names into a second inspector-style hover card.
    if s.brain_ui.level == FocusLevel::Overview { return zero(); }
    let Some(id) = &s.brain_ui.view.hover else { return zero() };
    let Some(node) = s.brain_ui.view.node(id) else { return zero() };
    if !show_graph_label(&s.brain_ui.level, node.kind) { return zero(); }
    let camera = s.brain_ui.view.camera_at(view);
    let at = camera.screen(node.pos);
    let w = 250.0f32.min(view[0] - 16.0);
    let x = (at[0] + 14.0).clamp(4.0, (view[0] - w - 4.0).max(4.0));
    let y = (at[1] - 8.0).clamp(4.0, (view[1] - 70.0).max(4.0));
    el().absolute(x, y).w(w).padding(8.0).radius(8.0).gap(2.0)
        .fill(oklch(0.15, 0.0, 0.0))
        .gradient(card_top(), card_bottom())
        .border(1.0, line())
        .shadow(10.0, 26.0, oklcha(0.0, 0.0, 0.0, 0.55))
        .child(text(node.label.clone()).font(type_::LABEL).color(ink()).w_full().max_lines(2).truncate())
        .child(text(format!("{} · {} · {}", node.kind.label(), node.degree, node.id)).font(micro()).color(dim()).w_full().max_lines(1).truncate())
}

fn scale_readout(s: &State, view: [f32; 2]) -> El {
    let zoom = s.brain_ui.view.camera_at(view).zoom;
    el().absolute(8.0, (view[1] - 20.0).max(4.0)).h(14.0).px(5.0).radius(4.0).center()
        .fill(oklcha(0.0, 0.0, 0.0, 0.35))
        .child(text(format!("{:.0}%", zoom * 100.0)).font(micro()).color(dim()))
}

fn hint_line(s: &State, view: [f32; 2]) -> El {
    if s.brain_ui.view.nodes.is_empty() || view[0] < 560.0 || s.brain_ui.level != FocusLevel::Overview {
        return zero();
    }
    el().absolute(8.0, (view[1] - 20.0).max(4.0)).ml(44.0).h(14.0).center()
        .child(text("drag to pan · scroll to zoom · click to inspect · double-click to focus").font(micro()).color(dim()))
}

fn zoom_controls(s: &State, view: [f32; 2]) -> El {
    // A thin strip in the bottom-right corner: at 420 px a tall column would
    // cover most labels of the centre node.
    let lift = if s.brain_ui.drawer { drawer_height(view) + 8.0 } else { 0.0 };
    let x = (view[0] - 116.0).max(4.0);
    let y = (view[1] - 30.0 - lift).max(4.0);
    let button = |label: &'static str, press: fn(&mut State)| {
        pressable(el().size(24.0, 24.0).radius(6.0).center().fill(oklcha(0.0, 0.0, 0.0, 0.45)).border(1.0, line())
            .on_press(press)
            .child(text(label).font(type_::LABEL).color(muted())))
    };
    row().absolute(x, y).gap(3.0)
        .child(button("+", |st: &mut State| {
            let view = st.brain_ui.canvas;
            st.brain_ui.view.zoom_toward(1.25, [view[0] * 0.5, view[1] * 0.5], view);
        }))
        .child(button("−", |st: &mut State| {
            let view = st.brain_ui.canvas;
            st.brain_ui.view.zoom_toward(0.8, [view[0] * 0.5, view[1] * 0.5], view);
        }))
        .child(button("⤢", |st: &mut State| {
            let view = st.brain_ui.canvas;
            st.brain_ui.view.fit(view);
        }))
        .child(button("⌖", |st: &mut State| {
            let view = st.brain_ui.canvas;
            st.brain_ui.view.center_self(view);
        }))
}

fn empty_state(s: &State, view: [f32; 2]) -> El {
    let state = live_state(s);
    let detail = if !s.brain_ui.snapshot_error.is_empty() {
        s.brain_ui.snapshot_error.clone()
    } else if !s.brain_ui.last_error.is_empty() {
        s.brain_ui.last_error.clone()
    } else {
        "Start Kiku or the brain service; memories appear here as they are stored.".to_string()
    };
    // Anchor under Haru's node *and its label*, so the hint never covers
    // either of them.
    let camera = s.brain_ui.view.camera_at(view);
    let anchor = s.brain_ui.view.nodes.iter().enumerate().find(|(_, n)| n.kind == NodeKind::SelfNode);
    let (x, y) = match anchor {
        Some((i, node)) => {
            let at = camera.screen(node.pos);
            let radius = s.brain_ui.view.screen_radius(i, view);
            (
                (at[0] - 150.0).clamp(6.0, (view[0] - 306.0).max(6.0)),
                (at[1] + radius + 24.0).clamp(6.0, (view[1] - 60.0).max(6.0)),
            )
        }
        None => (8.0, view[1] * 0.42),
    };
    el().absolute(x, y).w((view[0] - x - 44.0).clamp(120.0, 300.0)).gap(4.0)
        .child(text("No memories yet").font(type_::BODY).color(muted()))
        .child(text(detail).font(micro()).color(dim()).w_full().max_lines(3).truncate())
        .child(text(state.label()).font(micro()).color(dim()))
}

// ---------------------------------------------------------------------------
// Drill-down chrome: breadcrumb, category headings, in-place memory text
// ---------------------------------------------------------------------------

fn level_layer(s: &State, view: [f32; 2]) -> El {
    if s.brain_ui.level == FocusLevel::Overview {
        return zero();
    }
    let person_id = s.brain_ui.level.person().unwrap_or_default().to_string();
    let person_label = s.brain_ui.view.node(&person_id).map(|node| node.label.clone()).unwrap_or_else(|| person_id.clone());
    let mut crumbs = row().center().gap(4.0);
    crumbs = crumbs.child(crumb("Brain", true, |st: &mut State| go_overview(st)));
    crumbs = crumbs.child(text("/").font(micro()).color(dim()));
    if let Some(category) = s.brain_ui.level.category() {
        let target = person_id.clone();
        crumbs = crumbs
            .child(pressable(el().key("crumb-person").h(18.0).px(4.0).radius(4.0).center()
                .hover_fill(oklcha(0.98, 0.0, 0.0, 0.06))
                .on_press(move |st: &mut State| open_person(st, &target))
                .child(text(person_label.clone()).font(micro()).color(muted()))))
            .child(text("/").font(micro()).color(dim()))
            .child(text(category_label(category)).font(micro()).color(ink()));
    } else {
        crumbs = crumbs.child(text(person_label).font(micro()).color(ink()));
    }
    let back = pressable(el().key("brain-back").h(22.0).px(7.0).radius(6.0).center().gap(4.0)
        .fill(oklcha(0.0, 0.0, 0.0, 0.5)).border(1.0, line())
        .on_press(|st: &mut State| go_overview(st))
        .child(icon(&ICON_CHEVRON_LEFT, 10.0).color(muted()))
        .child(text("Full brain").font(micro()).color(muted())));
    let mut layer = el().absolute(0.0, 0.0).w_full().h_full();
    layer = layer.child(el().absolute(8.0, 8.0).w((view[0] - 16.0).max(60.0))
        .child(row().w_full().center().gap(6.0).flex_wrap()
            .child(el().h(22.0).px(6.0).radius(6.0).center()
                .fill(oklcha(0.0, 0.0, 0.0, 0.5)).border(1.0, line())
                .child(crumbs))
            .child(back)));
    // Category headings exist only at the person level.
    if matches!(s.brain_ui.level, FocusLevel::Person(_)) {
        let categories = person_categories(s, &person_id);
        if !categories.is_empty() {
            let mut strip = row().gap(4.0).h(22.0);
            for (kind, count) in categories {
                let key = kind.clone();
                strip = strip.child(pressable(el().key(format!("cat-{kind}")).h(22.0).px(7.0).radius(5.0).center().gap(5.0)
                    .fill(oklcha(0.0, 0.0, 0.0, 0.5)).border(1.0, line())
                    .hover_fill(oklcha(0.98, 0.0, 0.0, 0.06))
                    .on_press(move |st: &mut State| open_category(st, &key))
                    .child(text(category_label(&kind)).font(micro()).color(muted()))
                    .child(text(count.to_string()).font(micro()).color(dim()))));
            }
            layer = layer.child(el().absolute(8.0, 38.0).w((view[0] - 16.0).max(60.0)).h(22.0)
                .scroll_x().child(strip));
        }
    }
    layer
}

fn crumb(label: &str, clickable: bool, press: impl Fn(&mut State) + 'static) -> El {
    let short = if label.chars().count() > 22 { label.chars().take(21).collect::<String>() + "…" } else { label.to_string() };
    let label_el = text(short).font(micro()).color(if clickable { muted() } else { ink() }).max_lines(1).truncate();
    if clickable {
        pressable(el().h(18.0).px(4.0).radius(4.0).center().on_press(press).child(label_el))
    } else {
        label_el
    }
}

fn memory_strip(s: &State, view: [f32; 2]) -> El {
    let Some(id) = &s.brain_ui.memory_focus else { return zero() };
    let Some(node) = s.brain_ui.view.node(id) else { return zero() };
    let detail = if s.brain_ui.detail_for == *id { s.brain_ui.detail.as_ref().map(|d| &d["memory"]).filter(|v| v.is_object()) } else { None };
    let content = detail.map(|m| text_of(m, &["content", "value", "text", "summary"]))
        .filter(|t| !t.is_empty()).unwrap_or_else(|| node.label.clone());
    let camera = s.brain_ui.view.camera_at(view);
    let at = camera.screen(node.pos);
    let radius = s.brain_ui.view.node_index(id).map(|i| s.brain_ui.view.screen_radius(i, view)).unwrap_or(8.0);
    let width = 260.0f32.min((view[0] - 16.0).max(80.0));
    let x = (at[0] - width * 0.5).clamp(4.0, (view[0] - width - 4.0).max(4.0));
    let y = (at[1] + radius + 8.0).clamp(4.0, (view[1] - 64.0).max(4.0));
    el().key("memory-inline").absolute(x,y).w(width)
        .child(text(content).font(type_::BODY).color(ink()).w_full().max_lines(4).truncate())
}

// ---------------------------------------------------------------------------
// Context menu
// ---------------------------------------------------------------------------

fn context_menu(s: &State, view: [f32; 2]) -> El {
    let Some(ctx) = &s.brain_ui.context else { return zero() };
    let w = 184.0f32.min(view[0] - 8.0);
    let x = ctx.at[0].clamp(4.0, (view[0] - w - 4.0).max(4.0));
    let y = ctx.at[1].clamp(4.0, (view[1] - 180.0).max(4.0));
    let node = ctx.node.clone();
    let mut menu = col().absolute(x, y).w(w).padding(4.0).radius(8.0)
        .fill(oklch(0.15, 0.0, 0.0))
        .gradient(card_top(), card_bottom())
        .border(1.0, line())
        .shadow(12.0, 30.0, oklcha(0.0, 0.0, 0.0, 0.6));
    if let Some(id) = node {
        let pinned = s.brain_ui.view.pinned.contains(&id);
        let focus = s.brain_ui.view.focus.as_deref() == Some(id.as_str());
        menu = menu
            .child(menu_item("Open inspector", true, {
                let id = id.clone();
                move |st: &mut State| select_node(st, &id)
            }))
            .child(menu_item("Focus neighbourhood", true, {
                let id = id.clone();
                move |st: &mut State| {
                    let view = st.brain_ui.canvas;
                    st.brain_ui.view.focus_node(&id, view, 1);
                    select_node(st, &id);
                }
            }))
            .child(menu_item(if pinned { "Unpin node" } else { "Pin node" }, true, {
                let id = id.clone();
                move |st: &mut State| toggle_pin(st, &id)
            }))
            .child(menu_item("Expand neighbours", focus, {
                let id = id.clone();
                move |st: &mut State| {
                    st.brain_ui.view.focus = Some(id.clone());
                    st.brain_ui.view.focus_hops = (st.brain_ui.view.focus_hops + 1).min(6);
                }
            }))
            .child(menu_item("Collapse focus", focus, |st: &mut State| {
                st.brain_ui.view.focus = None;
                st.brain_ui.view.focus_hops = 1;
            }))
            .child(menu_item("Center on node", true, {
                let id = id.clone();
                move |st: &mut State| {
                    let view = st.brain_ui.canvas;
                    st.brain_ui.view.center_on_node(&id, view);
                }
            }))
            .child(el().w_full().h(1.0).fill(line()).my(3.0))
            .child(menu_item("Clear selection", true, |st: &mut State| st.brain_ui.view.selected = None));
    } else {
        menu = menu
            .child(menu_item("Fit graph", true, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.fit(view);
            }))
            .child(menu_item("Center on the AI", true, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.center_self(view);
            }))
            .child(menu_item("Reset camera", true, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.reset_camera(view);
            }))
            .child(menu_item("Replay layout", true, |st: &mut State| st.brain_ui.view.settle_now()));
    }
    menu
}

fn menu_item(label: &str, enabled: bool, press: impl Fn(&mut State) + 'static) -> El {
    let mut item = el().key(label).w_full().h(24.0).px(8.0).radius(5.0).center_y()
        .hover_fill(oklcha(0.98, 0.0, 0.0, 0.06));
    if enabled {
        item = item.on_press(press);
    }
    item.child(text(label).font(micro()).color(if enabled { muted() } else { dim() }))
}

// ---------------------------------------------------------------------------
// Controls / filter panels
// ---------------------------------------------------------------------------

fn panel_layer(s: &State, view: [f32; 2]) -> El {
    match s.brain_ui.panel {
        Some(Panel::Controls) => controls_panel(s, view),
        Some(Panel::Filter) => filter_panel(s, view),
        None => zero(),
    }
}

fn panel_shell(_s: &State, view: [f32; 2], title: &'static str, body: El) -> El {
    let w = (view[0] - 16.0).clamp(220.0, 348.0);
    let h = (view[1] - 24.0).clamp(120.0, 420.0);
    col().key("brain-panel").absolute((view[0] - w - 8.0).max(8.0), 8.0).w(w).h(h)
        .radius(10.0)
        .fill(oklch(0.145, 0.0, 0.0))
        .gradient(card_top(), card_bottom())
        .border(1.0, line())
        .shadow(14.0, 34.0, oklcha(0.0, 0.0, 0.0, 0.6))
        .clip_rounded(10.0)
        .child(row().w_full().h(30.0).px(10.0).center().gap(6.0)
            .child(text(title).font(micro()).color(ink()))
            .child(el().grow(1.0))
            .child(pressable(el().size(20.0, 20.0).radius(5.0).center()
                .on_press(|st: &mut State| st.brain_ui.panel = None)
                .child(icon(&ICON_CLOSE, 12.0).color(muted())))))
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default())
            .padding(10.0).gap(8.0).child(body))
}

fn controls_panel(s: &State, view: [f32; 2]) -> El {
    let tabs = ["Layout", "Display", "Physics", "Live", "Animation"];
    let mut tab_row = row().w_full().gap(3.0);
    for (i, label) in tabs.iter().enumerate() {
        let active = s.brain_ui.panel_tab == i;
        tab_row = tab_row.child(pressable(el().key(*label).h(20.0).px(6.0).radius(5.0).center()
            .fill(if active { raised() } else { oklcha(0.0, 0.0, 0.0, 0.0) })
            .on_press(move |st: &mut State| st.brain_ui.panel_tab = i)
            .child(text(*label).font(micro()).color(if active { ink() } else { dim() }))));
    }
    let body = match s.brain_ui.panel_tab {
        0 => layout_tab(s),
        1 => display_tab(s),
        2 => physics_tab(s),
        3 => live_tab(s),
        _ => animation_tab(s),
    };
    panel_shell(s, view, "GRAPH CONTROLS", col().w_full().gap(8.0).child(tab_row).child(body))
}

fn layout_tab(s: &State) -> El {
    let modes = [
        (LayoutMode::Organic, "Organic"),
        (LayoutMode::Character, "Character"),
        (LayoutMode::Radial, "Radial"),
        (LayoutMode::Clustered, "Clustered"),
        (LayoutMode::Hierarchy, "Hierarchy"),
    ];
    let mut chips = col().w_full().gap(4.0);
    for chunk in modes.chunks(2) {
        let mut line = row().w_full().gap(4.0);
        for (mode, label) in chunk {
            let active = s.brain_ui.view.layout == *mode;
            let mode = *mode;
            line = line.child(chip(label, active, move |st: &mut State| {
                st.brain_ui.view.layout = mode;
                st.brain_ui.view.reheat(0.9);
            }));
        }
        chips = chips.child(line);
    }
    col().w_full().gap(8.0)
        .child(section_label("LAYOUT"))
        .child(chips)
        .child(row().w_full().gap(4.0)
            .child(chip("Replay", false, |st: &mut State| st.brain_ui.view.settle_now()))
            .child(chip("Resume", false, |st: &mut State| st.brain_ui.view.reheat(1.0))))
        .child(section_label("CAMERA"))
        .child(row().w_full().gap(4.0)
            .child(chip("Fit", false, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.fit(view);
            }))
            .child(chip("Center", false, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.center_self(view);
            }))
            .child(chip("Reset", false, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.reset_camera(view);
            })))
}

fn display_tab(s: &State) -> El {
    let d = &s.brain_ui.view.display;
    col().w_full().gap(6.0)
        .child(slider("Node size", d.node_scale, 0.5, 1.8, |st, v| st.brain_ui.view.display.node_scale = v))
        .child(slider("Edge thickness", d.edge_width, 0.4, 2.4, |st, v| st.brain_ui.view.display.edge_width = v))
        .child(toggle("Labels", d.labels, |st| st.brain_ui.view.display.labels = !st.brain_ui.view.display.labels))
        .child(toggle("Avatars", d.avatars, |st| st.brain_ui.view.display.avatars = !st.brain_ui.view.display.avatars))
        .child(toggle("Grid", d.grid, |st| st.brain_ui.view.display.grid = !st.brain_ui.view.display.grid))
        .child(toggle("Relationships", d.relationships, |st| st.brain_ui.view.display.relationships = !st.brain_ui.view.display.relationships))
        .child(toggle("Orphan nodes", d.orphans, |st| st.brain_ui.view.display.orphans = !st.brain_ui.view.display.orphans))
}

fn physics_tab(s: &State) -> El {
    let p = &s.brain_ui.view.physics;
    col().w_full().gap(6.0)
        .child(toggle("Simulation", p.enabled, |st| st.brain_ui.view.physics.enabled = !st.brain_ui.view.physics.enabled))
        .child(slider("Repulsion", p.repulsion, 0.2, 2.2, |st, v| {
            st.brain_ui.view.physics.repulsion = v;
            st.brain_ui.view.reheat(0.5);
        }))
        .child(slider("Link strength", p.link_strength, 0.2, 2.2, |st, v| {
            st.brain_ui.view.physics.link_strength = v;
            st.brain_ui.view.reheat(0.5);
        }))
        .child(slider("Link distance", p.link_distance, 0.5, 2.0, |st, v| {
            st.brain_ui.view.physics.link_distance = v;
            st.brain_ui.view.reheat(0.5);
        }))
        .child(slider("Damping", p.damping, 0.5, 0.97, |st, v| st.brain_ui.view.physics.damping = v))
        .child(slider("Center gravity", p.gravity, 0.0, 2.5, |st, v| {
            st.brain_ui.view.physics.gravity = v;
            st.brain_ui.view.reheat(0.4);
        }))
        .child(slider("Collision", p.collision, 0.0, 3.0, |st, v| {
            st.brain_ui.view.physics.collision = v;
            st.brain_ui.view.reheat(0.4);
        }))
}

fn live_tab(s: &State) -> El {
    let ui = &s.brain_ui;
    col().w_full().gap(6.0)
        .child(toggle("Live updates", !ui.paused, |st| {
            st.brain_ui.paused = !st.brain_ui.paused;
            if st.brain_ui.paused {
                st.brain_ui.view.halt();
            } else {
                st.brain_ui.view.reheat(0.5);
            }
        }))
        .child(toggle("Pause visualization", ui.paused, |st| {
            st.brain_ui.paused = !st.brain_ui.paused;
            if st.brain_ui.paused {
                st.brain_ui.view.halt();
            } else {
                st.brain_ui.view.reheat(0.5);
            }
        }))
        .child(toggle("Animate new nodes", ui.animate_new, |st| st.brain_ui.animate_new = !st.brain_ui.animate_new))
        .child(toggle("Animate new edges", ui.animate_edges, |st| st.brain_ui.animate_edges = !st.brain_ui.animate_edges))
        .child(toggle("Highlight retrieval", ui.highlight_retrieval, |st| st.brain_ui.highlight_retrieval = !st.brain_ui.highlight_retrieval))
        .child(toggle("Follow selected", ui.follow_selected, |st| st.brain_ui.follow_selected = !st.brain_ui.follow_selected))
        .child(toggle("Follow new memories", ui.follow_new, |st| st.brain_ui.follow_new = !st.brain_ui.follow_new))
        .child(text("Pausing stops only this visualization - never the AI's memory.").font(micro()).color(dim()).w_full())
}

fn animation_tab(s: &State) -> El {
    let ui = &s.brain_ui;
    let mut fps = row().w_full().gap(4.0);
    for (limit, label) in [(60u32, "60 fps"), (30, "30 fps"), (0, "Unlimited")] {
        let active = ui.fps_limit == limit;
        fps = fps.child(chip(label, active, move |st: &mut State| st.brain_ui.fps_limit = limit));
    }
    col().w_full().gap(6.0)
        .child(slider("Animation speed", ui.speed, 0.3, 2.0, |st, v| st.brain_ui.speed = v))
        .child(slider("Motion intensity", ui.intensity, 0.0, 1.6, |st, v| st.brain_ui.intensity = v))
        .child(toggle("Reduced motion", ui.reduced_motion, |st| {
            st.brain_ui.reduced_motion = !st.brain_ui.reduced_motion;
            if st.brain_ui.reduced_motion {
                for node in &mut st.brain_ui.view.nodes {
                    node.fade = 1.0;
                }
                for edge in &mut st.brain_ui.view.edges {
                    edge.reveal = 1.0;
                }
            }
        }))
        .child(section_label("FRAME LIMIT"))
        .child(fps)
}

fn filter_panel(s: &State, view: [f32; 2]) -> El {
    let engine = &s.brain_ui.view;
    let mut counts: BTreeMap<NodeKind, usize> = BTreeMap::new();
    for node in &engine.nodes {
        *counts.entry(node.kind).or_default() += 1;
    }
    let mut kind_chips = col().w_full().gap(4.0);
    let kinds: Vec<(NodeKind, usize)> = counts.into_iter().collect();
    for chunk in kinds.chunks(3) {
        let mut line = row().w_full().gap(4.0);
        for (kind, count) in chunk {
            let on = engine.filter.kind_on(*kind);
            let kind = *kind;
            line = line.child(chip(&format!("{} {}", kind.label(), count), on, move |st: &mut State| {
                st.brain_ui.view.filter.toggle_kind(kind);
            }));
        }
        kind_chips = kind_chips.child(line);
    }
    let mut edge_counts: BTreeMap<String, usize> = BTreeMap::new();
    for edge in &engine.edges {
        *edge_counts.entry(edge.kind.clone()).or_default() += 1;
    }
    let mut edge_chips = col().w_full().gap(4.0);
    let edge_kinds: Vec<(String, usize)> = edge_counts.into_iter().take(18).collect();
    for chunk in edge_kinds.chunks(2) {
        let mut line = row().w_full().gap(4.0);
        for (kind, count) in chunk {
            let on = engine.filter.edge_on(kind);
            let key = kind.clone();
            line = line.child(chip(&format!("{} {}", kind, count), on, move |st: &mut State| {
                if st.brain_ui.view.filter.edges.is_empty() {
                    // Everything is shown: the first click starts by hiding this kind.
                    let all: BTreeSet<String> = st.brain_ui.view.edges.iter().map(|e| e.kind.clone()).collect();
                    st.brain_ui.view.filter.edges = all.into_iter().filter(|k| *k != key).collect();
                    return;
                }
                let filter = &mut st.brain_ui.view.filter;
                if !filter.edges.remove(&key) {
                    filter.edges.insert(key.clone());
                }
            }));
        }
        edge_chips = edge_chips.child(line);
    }
    let mut dates = row().w_full().gap(4.0);
    let now = now_ms();
    for (label, window) in [("All", 0u64), ("24 h", 24 * 3600 * 1000), ("7 d", 7 * 24 * 3600 * 1000), ("30 d", 30 * 24 * 3600 * 1000)] {
        let active = match (engine.filter.since, window) {
            (None, 0) => true,
            (Some(since), w) if w > 0 => now.saturating_sub(since).abs_diff(w) < 3600 * 1000,
            _ => false,
        };
        dates = dates.child(chip(label, active, move |st: &mut State| {
            st.brain_ui.view.filter.since = if window == 0 { None } else { Some(now_ms().saturating_sub(window)) };
        }));
    }
    panel_shell(s, view, "FILTER GRAPH", col().w_full().gap(8.0)
        .child(section_label("ENTITY TYPE"))
        .child(if kinds.is_empty() { text("No nodes yet").font(micro()).color(dim()) } else { kind_chips })
        .child(section_label("RELATIONSHIP"))
        .child(if engine.edges.is_empty() { text("No relationships yet").font(micro()).color(dim()) } else { edge_chips })
        .child(section_label("UPDATED"))
        .child(dates)
        .child(row().w_full().gap(4.0)
            .child(chip("Reset filters", false, |st: &mut State| {
                st.brain_ui.view.filter = graph::Filter::default();
            }))
            .child(chip("Clear search", false, |st: &mut State| {
                st.brain_ui.view.filter.text.clear();
                st.brain_ui.search = TextEdit::new("");
            }))
            .child(chip("Resync", false, |st: &mut State| {
                st.brain.request_resync();
                st.brain_ui.force_snapshot = true;
            }))))
}

// -- small controls ---------------------------------------------------------

fn section_label(label: &str) -> El {
    text(label).font(micro()).color(dim()).w_full()
}

fn chip(label: &str, active: bool, press: impl Fn(&mut State) + 'static) -> El {
    pressable(el().key(label).h(22.0).px(8.0).radius(5.0).center()
        .fill(if active { raised() } else { oklcha(0.0, 0.0, 0.0, 0.0) })
        .border(1.0, if active { line() } else { oklcha(0.0, 0.0, 0.0, 0.0) })
        .on_press(press)
        .child(text(label.to_string()).font(micro()).color(if active { ink() } else { muted() })))
}

fn toggle(label: &str, on: bool, press: impl Fn(&mut State) + 'static) -> El {
    row().w_full().h(22.0).center()
        .child(text(label.to_string()).font(micro()).color(if on { muted() } else { dim() }))
        .child(el().grow(1.0))
        .child(pressable(el().w(30.0).h(17.0).radius(9.0).fill(if on { oklcha(0.92, 0.0, 0.0, 0.85) } else { oklch(0.27, 0.0, 0.0) })
            .on_press(press)
            .child(el().absolute(if on { 15.0 } else { 2.0 }, 2.0).size(13.0, 13.0).radius(7.0).fill(if on { base() } else { muted() }))))
}

fn slider(label: &str, value: f32, min: f32, max: f32, set: impl Fn(&mut State, f32) + 'static) -> El {
    let t = ((value - min) / (max - min)).clamp(0.0, 1.0);
    col().w_full().gap(2.0)
        .child(row().w_full()
            .child(text(label.to_string()).font(micro()).color(dim()))
            .child(el().grow(1.0))
            .child(text(format!("{value:.2}")).font(micro()).color(muted())))
        .child(el().w_full().h(14.0).center_y()
            .on_drag(move |st: &mut State, d: &mut Drag, _tx: &mut Tx| {
                if d.phase != Phase::Up {
                    let t = (d.x / d.w.max(1.0)).clamp(0.0, 1.0);
                    set(st, min + t * (max - min));
                }
            })
            .child(row().w_full().h(14.0).center_y()
                .child(el().w_frac(t).h(2.0).radius(1.0).fill(oklcha(0.95, 0.0, 0.0, 0.35)))
                .child(el().size(8.0, 8.0).radius(4.0).fill(ink()))
                .child(el().grow(1.0))))
}

// ---------------------------------------------------------------------------
// Inspector
// ---------------------------------------------------------------------------

fn inspector_dock(s: &State, width: f32) -> El {
    row().h_full().min_h(0.0)
        .child(el().w(5.0).h_full().hover_fill(oklcha(0.98, 0.0, 0.0, 0.05))
            .on_drag(|st: &mut State, d: &mut Drag, _tx: &mut Tx| {
                if d.phase == Phase::Down {
                    d.set_data_xy([st.brain_ui.inspector_w, 0.0]);
                }
                if d.phase == Phase::Move {
                    let start = d.data_xy()[0];
                    st.brain_ui.inspector_w = (start - d.dx).clamp(240.0, 460.0);
                }
            }))
        .child(el().w(width).h_full().min_h(0.0).child(inspector_panel(s)))
}

fn inspector_panel(s: &State) -> El {
    let selected = s.brain_ui.view.selected.as_ref().and_then(|id| s.brain_ui.view.node(id));
    let (title, kind_line) = match selected {
        Some(node) => (node.label.clone(), format!("{} · {}", node.kind.label(), node.id)),
        None => ("Brain overview".to_string(), "nothing selected".to_string()),
    };
    let tabs = inspector_tabs(s);
    let tab = s.brain_ui.inspector_tab.min(tabs.len().saturating_sub(1));
    let body = match tabs.get(tab).copied().unwrap_or("Overview") {
        "Memories" => inspector_memories(s),
        "Links" => inspector_links(s),
        "Timeline" => inspector_timeline(s),
        "Character" => inspector_character(s),
        _ => inspector_overview(s),
    };
    let mut tab_row = row().w_full().px(10.0).pb(6.0).gap(3.0);
    for (i, label) in tabs.iter().enumerate() {
        let active = i == tab;
        tab_row = tab_row.child(pressable(el().key(*label).h(20.0).px(6.0).radius(5.0).center()
            .fill(if active { raised() } else { oklcha(0.0, 0.0, 0.0, 0.0) })
            .on_press(move |st: &mut State| st.brain_ui.inspector_tab = i)
            .child(text(*label).font(micro()).color(if active { ink() } else { dim() }))));
    }
    col().w_full().h_full().min_h(0.0)
        .linear_gradient(std::f32::consts::FRAC_PI_2, [(0.0, oklch(0.14, 0.0, 0.0)), (1.0, panel())])
        .child(row().w_full().px(10.0).pt(9.0).pb(4.0).center().gap(6.0)
            .child(col().gap(1.0).min_w(0.0)
                .child(text(title).font(type_::LABEL).color(ink()).max_lines(1).truncate())
                .child(text(kind_line).font(micro()).color(dim()).max_lines(1).truncate()))
            .child(el().grow(1.0))
            .child(pressable(el().key("inspector-close").size(20.0, 20.0).radius(5.0).center()
                .on_press(|st: &mut State| st.brain_ui.inspector_open = false)
                .child(icon(&ICON_CLOSE, 11.0).color(muted())))))
        .child(el().w_full().h(1.0).fill(line()))
        .child(tab_row)
        .child(col().key(format!("inspector-scroll-{}", s.brain_ui.inspector_for)).w_full().grow(1.0).min_h(0.0)
            .scroll(ScrollSpec::default()).padding(10.0).gap(8.0)
            .child(body))
}

fn inspector_tabs(s: &State) -> Vec<&'static str> {
    let Some(id) = &s.brain_ui.view.selected else { return vec!["Overview"] };
    let Some(node) = s.brain_ui.view.node(id) else { return vec!["Overview"] };
    match node.kind {
        NodeKind::SelfNode => vec!["Overview", "Memories", "Character", "Links"],
        NodeKind::Person => vec!["Overview", "Memories", "Links", "Timeline"],
        NodeKind::Memory => vec!["Overview", "Links"],
        NodeKind::Topic | NodeKind::Query => vec!["Overview", "Memories"],
        _ => vec!["Overview", "Links"],
    }
}

fn inspector_overview(s: &State) -> El {
    let Some(id) = &s.brain_ui.view.selected else {
        return overview_summary(s);
    };
    let Some(node) = s.brain_ui.view.node(id) else {
        return text("This node is no longer in the graph.").font(micro()).color(dim());
    };
    let detail = &s.brain_ui.detail;
    let mut body = col().w_full().gap(8.0);
    // Identity header: monogram + name + stable id.
    let monogram = node.label.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "·".to_string());
    body = body.child(row().w_full().center().gap(8.0)
        .child(el().size(30.0, 30.0).radius(15.0).center()
            .fill(oklcha(0.98, 0.0, 0.0, 0.08))
            .border(1.0, oklcha(0.95, 0.0, 0.0, 0.2))
            .child(text(monogram).font(type_::LABEL).color(ink())))
        .child(col().gap(1.0).min_w(0.0)
            .child(text(node.label.clone()).font(type_::BODY).color(ink()).max_lines(1).truncate())
            .child(text(format!("{} · {}", node.kind.label(), node.id)).font(micro()).color(dim()).max_lines(1).truncate()))
        .child(el().grow(1.0))
        .child(if node.pinned { text("PINNED").font(micro()).color(muted()) } else { zero() }));
    if !s.brain_ui.detail_error.is_empty() {
        body = body.child(text(s.brain_ui.detail_error.clone()).font(micro()).color(dim()).w_full().max_lines(2).truncate());
    }
    match node.kind {
        NodeKind::Person => {
            if let Some(person) = detail.as_ref().map(|d| &d["person"]).filter(|v| v.is_object()) {
                body = body.child(kv("User", text_of(person, &["userId", "id"])));
                body = body.child(kv("Platform", "Discord".to_string()));
                body = body.child(kv("First seen", time_of(person, &["firstSeen"])));
                body = body.child(kv("Updated", time_of(person, &["lastUpdate", "updated"])));
                body = body.child(kv("Seen", count_of(person, &["seen"])));
                let scopes = person["scopes"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                if !scopes.is_empty() {
                    body = body.child(kv("Scopes", scopes));
                }
            } else {
                body = body.child(kv("Updated", if node.at > 0 { ago(node.at) } else { "–".to_string() }));
                body = body.child(kv("Connections", node.degree.to_string()));
            }
            body = body.child(section_label("MEMORY GROUPS")).child(memory_groups_preview(s, 4));
        }
        NodeKind::SelfNode => {
            body = body.child(kv("Name", s.identity_name.clone()));
            body = body.child(kv("Mood", if s.identity_mood.is_empty() { "–".to_string() } else { s.identity_mood.clone() }));
            if !s.identity_traits.is_empty() {
                body = body.child(kv("Traits", s.identity_traits.join(" · ")));
            }
            if let Some(character) = detail.as_ref().map(|d| &d["self"]["character"]).filter(|v| v.is_object()) {
                body = body.child(section_label("CHARACTER"));
                body = body.child(pairs_block(character, 8));
            }
            if let Some(memories) = detail.as_ref().and_then(|d| d["self"]["memories"].as_array()) {
                body = body.child(section_label("MEMORIES")).child(memory_list(s, memories, 8));
            }
        }
        NodeKind::Memory => {
            if let Some(memory) = detail.as_ref().map(|d| &d["memory"]).filter(|v| v.is_object()) {
                let content = text_of(memory, &["content", "value", "text", "summary"]);
                if !content.is_empty() {
                    body = body.child(text(content).font(type_::BODY).color(muted()).w_full());
                }
                for key in ["kind", "category", "about", "scope", "status"] {
                    let value = text_of(memory, &[key]);
                    if !value.is_empty() {
                        body = body.child(kv(&capitalize(key), value));
                    }
                }
                body = body.child(kv("Updated", time_of(memory, &["updated", "at", "created"])));
                let sources = &memory["sources"];
                if sources.is_array() || sources.is_object() {
                    body = body.child(section_label("SOURCES")).child(pairs_block(sources, 6));
                }
                let links = &memory["links"];
                if links.is_array() && !links.as_array().unwrap().is_empty() {
                    body = body.child(section_label("LINKS")).child(pairs_block(links, 8));
                }
            } else {
                body = body.child(text(node.label.clone()).font(type_::BODY).color(muted()).w_full());
                body = body.child(kv("Updated", if node.at > 0 { ago(node.at) } else { "–".to_string() }));
            }
        }
        _ => {
            body = body.child(kv("Connections", node.degree.to_string()));
            if let Some(memories) = detail.as_ref().and_then(|d| d["topic"]["memories"].as_array()) {
                body = body.child(section_label("MEMORIES")).child(memory_list(s, memories, 20));
            }
        }
    }
    body
}

fn overview_summary(s: &State) -> El {
    let engine = &s.brain_ui.view;
    let persons = engine.nodes.iter().filter(|n| n.kind == NodeKind::Person).count();
    let memories = engine.nodes.iter().filter(|n| n.kind == NodeKind::Memory).count();
    let review = engine.nodes.iter().filter(|n| n.kind == NodeKind::Candidate).count();
    let state = live_state(s);
    col().w_full().gap(8.0)
        .child(text("Select a node to inspect it. The graph is the real memory projection of this brain.").font(micro()).color(muted()).w_full())
        .child(kv("Connection", state.label().to_string()))
        .child(kv("Nodes", engine.nodes.len().to_string()))
        .child(kv("Edges", engine.edges.len().to_string()))
        .child(kv("People", persons.to_string()))
        .child(kv("Memories", memories.to_string()))
        .child(kv("In review", review.to_string()))
        .child(kv("Data revision", s.brain.graph().revision().to_string()))
        .child(kv("Snapshot rev", s.brain.snapshot_rev().to_string()))
        .child(kv("Last event", if s.brain_ui.last_seq == 0 { "–".to_string() } else { format!("#{}", s.brain_ui.last_seq) }))
        .child(kv("Snapshot", if s.brain_ui.snapshot_error.is_empty() { "connected".to_string() } else { "unavailable".to_string() }))
        .child(el().w_full().h(1.0).fill(line()))
        .child(section_label("LEGEND"))
        .child(legend_line(NodeKind::SelfNode, "The AI character"))
        .child(legend_line(NodeKind::Person, "Discord people"))
        .child(legend_line(NodeKind::Topic, "Topics and tags"))
        .child(legend_line(NodeKind::Memory, "Stored memories"))
        .child(legend_line(NodeKind::Candidate, "Proposed, not confirmed"))
}

fn legend_line(kind: NodeKind, label: &str) -> El {
    let r = graph::base_radius(kind, 3).clamp(2.0, 10.0);
    row().w_full().h(18.0).center().gap(7.0)
        .child(el().size(r * 2.0, r * 2.0).radius(r).fill(oklcha(0.35, 0.0, 0.0, 0.15)).border(1.0, oklcha(0.95, 0.0, 0.0, 0.5)))
        .child(text(label.to_string()).font(micro()).color(dim()))
}

fn inspector_memories(s: &State) -> El {
    let self_memories: Vec<serde_json::Value> =
        s.brain_ui.detail.as_ref().and_then(|d| d["self"]["memories"].as_array()).cloned().unwrap_or_default();
    let groups = detail_groups(s);
    if self_memories.is_empty() && groups.is_empty() {
        return text("No memories grouped under this node yet.").font(micro()).color(dim());
    }
    let mut body = col().w_full().gap(8.0);
    if !self_memories.is_empty() {
        body = body.child(memory_list(s, &self_memories, 100));
    }
    body.child(memory_groups_full(s))
}

fn inspector_timeline(s: &State) -> El {
    let mut rows: Vec<(u64, String, String)> = Vec::new();
    for (kind, group) in detail_groups(s) {
        for m in group {
            let id = text_of(&m, &["id"]);
            let at = m["at"].as_u64().or_else(|| m["updated"].as_u64()).unwrap_or(0);
            let content = text_of(&m, &["content", "value", "text", "summary"]);
            let label = if content.is_empty() { id.clone() } else { content };
            rows.push((at, kind.clone(), format!("{label} · {id}")));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let mut list = col().w_full().gap(4.0);
    if rows.is_empty() {
        list = list.child(text("No timestamped memories yet.").font(micro()).color(dim()));
    }
    for (_, kind, label) in rows.into_iter().take(80) {
        list = list.child(row().w_full().padding(5.0).radius(5.0).fill(panel()).gap(6.0)
            .child(text(kind).font(micro()).color(dim()))
            .child(el().grow(1.0))
            .child(text(label).font(micro()).color(muted()).truncate()));
    }
    list
}

fn inspector_links(s: &State) -> El {
    let Some(id) = &s.brain_ui.view.selected else {
        return text("No selection.").font(micro()).color(dim());
    };
    let mut by_kind: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for edge in &s.brain_ui.view.edges {
        let other = if &edge.from == id { Some(&edge.to) } else if &edge.to == id { Some(&edge.from) } else { None };
        if let Some(other) = other {
            if let Some(node) = s.brain_ui.view.node(other) {
                by_kind.entry(edge.kind.clone()).or_default().push(node.label.clone());
            }
        }
    }
    let mut body = col().w_full().gap(8.0);
    if by_kind.is_empty() {
        body = body.child(text("No stored relationships for this node.").font(micro()).color(dim()));
    }
    for (kind, mut labels) in by_kind {
        labels.sort();
        labels.dedup();
        body = body.child(section_label(&kind.to_uppercase().replace('_', " ")))
            .child(text(labels.join(" · ")).font(micro()).color(muted()).w_full());
    }
    body
}

fn inspector_character(s: &State) -> El {
    let mut body = col().w_full().gap(8.0);
    if let Some(character) = s.brain_ui.detail.as_ref().map(|d| &d["self"]["character"]).filter(|v| v.is_object()) {
        body = body.child(pairs_block(character, 30));
    } else {
        body = body.child(text("No character record loaded from the brain.").font(micro()).color(dim()));
    }
    if let Some(personality) = s.brain_ui.detail.as_ref().map(|d| &d["self"]["personality"]).filter(|v| v.is_object()) {
        body = body.child(section_label("PERSONALITY"))
            .child(kv("Mode", text_of(personality, &["mode"])))
            .child(kv("Mood", text_of(&personality["mood"], &["label", "note"])))
            .child(pairs_block(&personality["stable"], 12))
            .child(pairs_block(&personality["adaptive"], 8));
    }
    body
}

fn detail_groups(s: &State) -> Vec<(String, Vec<serde_json::Value>)> {
    let Some(detail) = &s.brain_ui.detail else { return Vec::new() };
    let memories = &detail["memories"];
    if let Some(map) = memories.as_object() {
        map.iter().map(|(kind, rows)| (kind.clone(), rows.as_array().cloned().unwrap_or_default())).collect()
    } else if let Some(rows) = memories.as_array() {
        vec![("memories".to_string(), rows.clone())]
    } else {
        Vec::new()
    }
}

fn memory_groups_preview(s: &State, limit: usize) -> El {
    let mut body = col().w_full().gap(6.0);
    let groups = detail_groups(s);
    if groups.is_empty() {
        return text("No grouped memories reported.").font(micro()).color(dim());
    }
    for (kind, rows) in groups.into_iter().take(limit) {
        body = body.child(group_header(&kind, rows.len()))
            .child(memory_list(s, &rows, 3));
    }
    body
}

fn memory_groups_full(s: &State) -> El {
    let mut body = col().w_full().gap(6.0);
    for (kind, rows) in detail_groups(s) {
        body = body.child(group_header(&kind, rows.len()))
            .child(memory_list(s, &rows, 100));
    }
    body
}

fn group_header(kind: &str, count: usize) -> El {
    row().w_full().h(18.0).center().gap(6.0)
        .child(text(capitalize(kind)).font(micro()).color(muted()))
        .child(el().h(1.0).grow(1.0).fill(line()))
        .child(text(count.to_string()).font(micro()).color(dim()))
}

fn memory_list(s: &State, rows: &[serde_json::Value], limit: usize) -> El {
    let mut list = col().w_full().gap(3.0);
    if rows.is_empty() {
        return list.child(text("none").font(micro()).color(dim()));
    }
    for m in rows.iter().take(limit) {
        let raw_id = text_of(m, &["id"]);
        let id = memory_node_id(&raw_id);
        let exists = s.brain_ui.view.has_node(&id);
        let content = text_of(m, &["content", "value", "text", "summary"]);
        let kind = text_of(m, &["kind", "category", "type"]);
        let at = m["at"].as_u64().or_else(|| m["updated"].as_u64()).unwrap_or(0);
        let label = if content.is_empty() { raw_id.clone() } else { content };
        list = list.child(row().key(format!("mem-{raw_id}")).w_full().padding(6.0).radius(6.0)
            .fill(oklcha(0.98, 0.0, 0.0, 0.015))
            .hover_fill(oklcha(0.98, 0.0, 0.0, 0.05))
            .gap(5.0)
            .on_press(move |st: &mut State| jump_to(st, &id))
            .child(el().size(4.0, 4.0).radius(2.0).mt(5.0).fill(if exists { ink() } else { dim() }))
            .child(col().gap(1.0).min_w(0.0).grow(1.0)
                .child(text(label).font(micro()).color(if exists { muted() } else { dim() }).w_full().max_lines(2).truncate())
                .child(row().gap(5.0)
                    .child(text(kind).font(micro()).color(dim()))
                    .child(text(if at > 0 { ago(at) } else { String::new() }).font(micro()).color(dim()))
                    .child(text(raw_id).font(micro()).color(dim()).truncate()))));
    }
    if rows.len() > limit {
        list = list.child(text(format!("showing {limit} of {}", rows.len())).font(micro()).color(dim()));
    }
    list
}

fn memory_node_id(raw: &str) -> String {
    if raw.contains(':') { raw.to_string() } else { format!("memory:{raw}") }
}

// -- small building blocks --------------------------------------------------

fn kv(key: &str, value: String) -> El {
    if value.is_empty() {
        return zero();
    }
    row().w_full().gap(6.0)
        .child(text(key.to_string()).font(micro()).color(dim()).w(74.0))
        .child(text(value).font(micro()).color(muted()).grow(1.0))
}

fn pairs_block(value: &serde_json::Value, limit: usize) -> El {
    let mut body = col().w_full().gap(2.0);
    if value.is_null() {
        return body;
    }
    for (i, line) in flatten_pairs(value).into_iter().take(limit).enumerate() {
        body = body.child(text(line).key(format!("pair-{i}")).font(micro()).color(muted()).w_full());
    }
    body
}

fn text_of(value: &serde_json::Value, keys: &[&str]) -> String {
    for key in keys {
        match value.get(*key) {
            Some(serde_json::Value::String(s)) if !s.is_empty() => return s.clone(),
            Some(serde_json::Value::Number(n)) => return n.to_string(),
            Some(serde_json::Value::Bool(b)) => return b.to_string(),
            _ => {}
        }
    }
    String::new()
}

fn time_of(value: &serde_json::Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(at) = value.get(*key).and_then(|v| v.as_u64()) {
            if at > 0 {
                return format!("{} ago", ago(crate::brain::normalize_at(at).min(now_ms()).max(1)));
            }
        }
    }
    String::new()
}

fn count_of(value: &serde_json::Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(n) = value.get(*key).and_then(|v| v.as_u64()) {
            return n.to_string();
        }
    }
    String::new()
}

fn capitalize(raw: &str) -> String {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Activity
// ---------------------------------------------------------------------------

fn activity_bar(s: &State, compact: bool) -> El {
    let state = live_state(s);
    let latest = s.brain_ui.activity.first();
    let summary = latest.map(|r| r.summary.clone()).unwrap_or_else(|| "no brain events yet".to_string());
    row().w_full().h(ACTIVITY_H).px(10.0).center().gap(7.0)
        .fill(panel())
        .child(el().size(5.0, 5.0).radius(3.0).fill(if state.active() { ink() } else { dim() }))
        .child(text("LATEST").font(micro()).color(dim()))
        .child(el().grow(1.0).min_w(0.0).center_y()
            .child(text(summary).font(micro()).color(muted()).w_full().max_lines(1).truncate()))
        .child(text(format!("{} events", s.brain.len())).font(micro()).color(dim()))
        .child(pressable(el().key("activity-toggle").h(20.0).px(7.0).radius(5.0).center()
            .fill(if s.brain_ui.drawer { raised() } else { oklcha(0.0, 0.0, 0.0, 0.0) })
            .border(1.0, line())
            .on_press(|st: &mut State| st.brain_ui.drawer = !st.brain_ui.drawer)
            .child(row().center().gap(4.0)
                .child(text("Activity").font(micro()).color(if s.brain_ui.drawer { ink() } else { muted() }))
                .child(icon(if s.brain_ui.drawer { &ICON_CHEVRON_DOWN } else { &ICON_CHEVRON_UP }, 10.0).color(dim())))))
        .child(if compact { zero() } else { text(s.brain_ui.origin.to_uppercase()).font(micro()).color(dim()) })
}

/// Bottom-anchored drawer: an overlay on the graph, never a layout change of
/// it (resizing the canvas on a runtime toggle proved unreliable, and the
/// brief wants the graph to stay the main area while the drawer is open).
fn drawer_height(view: [f32; 2]) -> f32 {
    // Same height rule as the rest of the compact layout, from the canvas width.
    if view[0] < 760.0 { 140.0f32 } else { 196.0f32 }.min((view[1] - 16.0).max(60.0))
}

fn drawer_layer(s: &State, view: [f32; 2]) -> El {
    if !s.brain_ui.drawer {
        return zero();
    }
    let height = drawer_height(view);
    el().key("activity-drawer-layer").absolute(6.0, (view[1] - height - 6.0).max(6.0))
        .w((view[0] - 12.0).max(120.0)).h(height)
        .child(activity_drawer(s))
}

fn activity_drawer(s: &State) -> El {
    let filters = ["All", "Memories", "People", "Recall", "Review"];
    // No w_full here: this row sits inside the drawer header next to the
    // title, the counter and the close button.
    let mut chips = row().gap(3.0);
    for (i, label) in filters.iter().enumerate() {
        let active = s.brain_ui.activity_filter == i;
        chips = chips.child(pressable(el().key(*label).h(19.0).px(6.0).radius(4.0).center()
            .fill(if active { raised() } else { oklcha(0.0, 0.0, 0.0, 0.0) })
            .on_press(move |st: &mut State| st.brain_ui.activity_filter = i)
            .child(text(*label).font(micro()).color(if active { ink() } else { dim() }))));
    }
    let count = s.brain_ui.activity.len();
    col().key("activity-drawer").w_full().h_full().min_h(0.0)
        .radius(9.0)
        .clip_rounded(9.0)
        .border(1.0, line())
        .shadow(10.0, 28.0, oklcha(0.0, 0.0, 0.0, 0.55))
        .linear_gradient(std::f32::consts::PI, [(0.0, oklch(0.135, 0.0, 0.0)), (1.0, panel())])
        .child(row().w_full().h(28.0).px(10.0).center().gap(8.0)
            .child(text("ACTIVITY").font(micro()).color(ink()))
            .child(chips)
            .child(el().grow(1.0))
            .child(text(format!("{count} shown")).font(micro()).color(dim()))
            .child(pressable(el().size(18.0, 18.0).radius(4.0).center()
                .on_press(|st: &mut State| st.brain_ui.drawer = false)
                .child(icon(&ICON_CLOSE, 10.0).color(dim())))))
        .child(el().w_full().h(1.0).fill(line()))
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default())
            .child(col().w_full().key("activity-rows").growth(rune::GrowthSpec::default()).virtual_rows(
                count,
                30.0,
                |st: &State, i| format!("act-{}", st.brain_ui.activity.get(i).map(|r| r.seq).unwrap_or(0)).into(),
                |st: &State, i| activity_row(st, i),
            )))
}

fn activity_row(s: &State, i: usize) -> El {
    let Some(entry) = s.brain_ui.activity.get(i) else {
        return el().h(30.0);
    };
    let target = entry.target.clone();
    let mut row_el = row().key(format!("act-{}", entry.seq)).w_full().h(30.0).px(10.0).center().gap(7.0)
        .hover_fill(oklcha(0.98, 0.0, 0.0, 0.04));
    if target.is_some() {
        row_el = row_el.on_press(move |st: &mut State| {
            if let Some(id) = &target {
                jump_to(st, id);
            }
        });
    }
    row_el
        .child(el().h(16.0).px(5.0).radius(4.0).center().fill(raised())
            .child(text(entry.badge).font(micro()).color(muted())))
        .child(el().grow(1.0).min_w(0.0).center_y()
            .child(text(entry.summary.clone()).font(micro()).color(muted()).w_full().max_lines(1).truncate()))
        .child(text(format!("#{}", entry.seq)).font(micro()).color(dim()))
        .child(text(entry.ago.clone()).font(micro()).color(dim()).w(64.0))
}

// ---------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------

static ICON_SLIDERS: Icon = Icon { name: "sliders", view: 16.0, body: r#"<path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11" stroke="currentColor"/><circle cx="6" cy="4.5" r="1.6" fill="currentColor"/><circle cx="10.5" cy="8" r="1.6" fill="currentColor"/><circle cx="5" cy="11.5" r="1.6" fill="currentColor"/>"# };
static ICON_FILTER: Icon = Icon { name: "filter", view: 16.0, body: r#"<path d="M2 3h12l-4.6 5.2v4.6l-2.8 1.4V8.2L2 3Z" stroke="currentColor" fill="none"/>"# };
static ICON_FIT: Icon = Icon { name: "fit", view: 16.0, body: r#"<path d="M2 6V2h4M10 2h4v4M14 10v4h-4M6 14H2v-4" stroke="currentColor" fill="none"/>"# };
static ICON_TARGET: Icon = Icon { name: "target", view: 16.0, body: r#"<circle cx="8" cy="8" r="4.2" stroke="currentColor" fill="none"/><path d="M8 1v3M8 12v3M1 8h3M12 8h3" stroke="currentColor"/>"# };
static ICON_CLOSE: Icon = Icon { name: "close", view: 16.0, body: r#"<path d="M4 4l8 8M12 4l-8 8" stroke="currentColor"/>"# };
static ICON_PANEL: Icon = Icon { name: "panel", view: 16.0, body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.5" stroke="currentColor" fill="none"/><path d="M10 2.5v11" stroke="currentColor"/>"# };
static ICON_CHEVRON_LEFT: Icon = Icon { name: "chevron-left", view: 16.0, body: r#"<path d="M10 4l-4 4 4 4" stroke="currentColor" fill="none"/>"# };
static ICON_CHEVRON_UP: Icon = Icon { name: "chevron-up", view: 16.0, body: r#"<path d="M4 10l4-4 4 4" stroke="currentColor" fill="none"/>"# };
static ICON_CHEVRON_DOWN: Icon = Icon { name: "chevron-down", view: 16.0, body: r#"<path d="M4 6l4 4 4-4" stroke="currentColor" fill="none"/>"# };
#[cfg(test)]
mod presentation_tests {
    use super::*;

    #[test]
    fn colors_follow_connected_owners_and_keep_shared_or_unrelated_nodes_neutral() {
        use crate::graph::{EdgeMeta, GraphData, NodeMeta};
        let nodes = vec![
            NodeMeta::new("self", NodeKind::SelfNode),
            NodeMeta::new("person:a", NodeKind::Person),
            NodeMeta::new("person:b", NodeKind::Person),
            NodeMeta::new("self-memory", NodeKind::Memory),
            NodeMeta::new("a-memory", NodeKind::Memory),
            NodeMeta::new("a-detail", NodeKind::Entity),
            NodeMeta::new("shared", NodeKind::Memory),
            NodeMeta::new("orphan", NodeKind::Memory),
            NodeMeta::new("search", NodeKind::Query),
        ];
        let edges = vec![
            EdgeMeta::new("self", "person:a", "seen"),
            EdgeMeta::new("self", "self-memory", "reference"),
            EdgeMeta::new("person:a", "a-memory", "reference"),
            EdgeMeta::new("a-memory", "a-detail", "reference"),
            EdgeMeta::new("person:a", "shared", "reference"),
            EdgeMeta::new("person:b", "shared", "reference"),
            EdgeMeta::new("search", "orphan", "retrieved"),
            EdgeMeta::new("search", "a-memory", "retrieved"),
        ];
        let mut view = GraphView::new();
        view.sync(&GraphData { revision: 1, nodes, edges });
        let colors = graph_node_colors(&view);
        assert_eq!(colors["self"], SELF_NODE_COLOR);
        assert_eq!(colors["self-memory"], SELF_NODE_COLOR);
        assert_eq!(colors["person:a"], person_color("person:a"));
        assert_eq!(colors["a-memory"], colors["person:a"]);
        assert_eq!(colors["a-detail"], colors["person:a"]);
        assert_ne!(colors["person:a"], colors["person:b"]);
        assert_eq!(colors["shared"], NEUTRAL_NODE_COLOR);
        assert_eq!(colors["orphan"], NEUTRAL_NODE_COLOR);
        assert_eq!(colors["search"], NEUTRAL_NODE_COLOR);
        assert_ne!(person_color("person:123"), person_color("person:124"));
    }

    #[test]
    fn overview_only_labels_major_nodes_until_a_person_is_opened() {
        assert!(show_graph_label(&FocusLevel::Overview, NodeKind::Person));
        assert!(show_graph_label(&FocusLevel::Overview, NodeKind::SelfNode));
        assert!(!show_graph_label(&FocusLevel::Overview, NodeKind::Memory));
        assert!(!show_graph_label(&FocusLevel::Overview, NodeKind::Topic));
        assert!(show_graph_label(&FocusLevel::Person("person:Alex".into()), NodeKind::Memory));
        assert!(!show_graph_label(&FocusLevel::Person("person:Alex".into()), NodeKind::Person));
        assert!(!show_graph_label(&FocusLevel::Person("self".into()), NodeKind::SelfNode));
        assert!(!show_graph_label(&FocusLevel::Person("person:Alex".into()), NodeKind::SelfNode));
        assert!(!show_graph_label(&FocusLevel::Category("person:Alex".into(), "interests".into()), NodeKind::Person));
        assert_eq!(display_name("person:Alex", NodeKind::Person), "Alex");
        assert_eq!(graph_label("Nova", NodeKind::SelfNode), "AI · Nova");
        assert_eq!(graph_label("self", NodeKind::SelfNode), "AI");
        assert_eq!(graph_label("", NodeKind::SelfNode), "AI");
    }

    #[test]
    fn overview_renders_root_names_even_when_optional_labels_are_disabled() {
        use crate::graph::{GraphData, NodeMeta};
        fn scene(s: &State, _: &mut Cx<State>) -> El { graph_area(s,[800.0,600.0],false,false) }
        let mut state=State::default();
        let mut a=NodeMeta::new("person:a",NodeKind::Person);a.label="Alex".into();
        let mut b=NodeMeta::new("person:b",NodeKind::Person);b.label="Sam".into();
        let mut own=NodeMeta::new("self",NodeKind::SelfNode);own.label="Nova".into();
        state.brain_ui.view.sync(&GraphData{revision:1,nodes:vec![a,b,own],edges:vec![]});
        state.brain_ui.view.nodes[0].pos=[-120.0,0.0];state.brain_ui.view.nodes[1].pos=[120.0,0.0];state.brain_ui.view.nodes[2].pos=[0.0,0.0];
        state.brain_ui.view.display.labels=false;
        let mut rt=rune::Runtime::new(state,scene,(800.0,600.0),rune::Env::new(true,1.0));
        rt.frame(0.0);
        assert!(rt.presented("label-person:a").is_some());
        assert!(rt.presented("label-person:b").is_some());
        assert!(rt.presented("label-self").is_some());
        rt.update(|st,_|st.brain_ui.level=FocusLevel::Person("person:a".into()));rt.frame(1.0);
        assert!(rt.presented("label-person:a").is_none());
        assert!(rt.presented("label-person:b").is_none());
        assert!(rt.presented("label-self").is_none());
        rt.update(|st,_|st.brain_ui.level=FocusLevel::Person("self".into()));rt.frame(2.0);
        assert!(rt.presented("label-self").is_none());
    }
}
