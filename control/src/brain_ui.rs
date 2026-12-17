//! Brain workspace: the live knowledge graph as the page's main view
//! (control/docs/BRAIN_GRAPH.md phases 1-3). The force-directed engine is in
//! `graph.rs`; this module owns its Rune presentation, the inspector, the
//! activity drawer and the compact graph menus.
//!
//! Data is real only: the graph comes from the brain snapshot / event stream
//! through the reducer (`brain.rs`), never from a mock table. The `brain-rich`
//! family of preview scenes is marked Demo on the graph.

mod links;
mod captions;
pub(super) use captions::preview_live;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use rune::tok::type_;
use rune::{
    Cx, Drag, El, Icon, LineCap, Phase, PointerEvent, ScrollSpec, Shape, TextEdit, TextStyle, Tx,
    WheelEvent, col, el, icon, oklch, oklcha, row, text, text_input,
};

use crate::brain::{BrainEvent, NodeKind};
use crate::graph::{self, GraphView, LayoutMode};
use crate::{State, ago, base, card_bottom, card_top, dim, flatten_pairs, ink, line, muted, panel, pressable, raised, rim};

const CONTEXT_W: f32 = 190.0;
const TOOLBAR_H: f32 = 64.0;
const ACTIVITY_H: f32 = 38.0;
const LABEL_BUDGET: usize = 220;
const INSPECTOR_DEFAULT: f32 = 340.0;

fn micro() -> TextStyle {
    TextStyle::new(11.0, 500.0)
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
    Folder(String, Vec<String>),
}

impl FocusLevel {
    pub fn person(&self) -> Option<&str> {
        match self {
            FocusLevel::Overview => None,
            FocusLevel::Person(person) => Some(person),
            FocusLevel::Category(person, _) | FocusLevel::Folder(person, _) => Some(person),
        }
    }

    pub fn category(&self) -> Option<&str> {
        match self {
            FocusLevel::Category(_, category) => Some(category),
            _ => None,
        }
    }

    fn anchor(&self) -> Option<&str> {
        if let Self::Folder(_, path) = self { return path.last().map(String::as_str); }
        self.person()
    }

    pub fn parent(&self) -> FocusLevel {
        match self {
            FocusLevel::Overview => FocusLevel::Overview,
            FocusLevel::Person(_) => FocusLevel::Overview,
            FocusLevel::Category(person, _) => FocusLevel::Person(person.clone()),
            FocusLevel::Folder(person, path) if path.len() > 1 =>
                FocusLevel::Folder(person.clone(), path[..path.len()-1].to_vec()),
            FocusLevel::Folder(person, _) => FocusLevel::Person(person.clone()),
        }
    }
}

// Only a scoped count and a coarse state reach the activity bar. An old
// scope's outstanding read is discarded with the rest of the graph.
#[derive(Default)]
struct QueueStatus {
    job: Option<std::thread::JoinHandle<Option<String>>>,
    at: Option<Instant>,
    label: Option<String>,
}

impl QueueStatus {
    fn poll(&mut self, tx: &mut Tx) -> bool {
        if self.job.as_ref().is_some_and(|job| job.is_finished()) {
            let next = self.job.take().unwrap().join().ok().flatten();
            self.at = Some(Instant::now());
            let changed = next != self.label;
            self.label = next;
            tx.wake_after(Duration::from_secs(3));
            return changed;
        }
        if self.job.is_none() && self.at.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)) {
            self.job = Some(std::thread::spawn(crate::bridge::brain_queue));
        }
        if self.job.is_some() {
            tx.wake_after(Duration::from_millis(100));
        }
        false
    }
}

pub(super) fn preview_queue(s: &mut State) {
    crate::seed_folders(s);
    s.brain_ui.queue.label = Some("3 pending".into());
}

/// Everything the Brain workspace keeps besides the reducer and the engine.
pub struct BrainUi {
    captions: captions::Feed,
    pub portraits: crate::portraits::Portraits,
    queue: QueueStatus,
    pub view: GraphView,
    /// Last laid-out canvas size, needed by pointer/wheel handlers.
    pub canvas: [f32; 2],
    /// Last pointer position in canvas points (double press has no point).
    pub pointer: [f32; 2],
    link: Option<links::Preview>,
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
    pub connection_glints: bool,
    pub highlight_retrieval: bool,
    pub follow_selected: bool,
    pub follow_new: bool,
    pub speed: f32,
    pub intensity: f32,
    pub reduced_motion: bool,
    pub(crate) system_reduced_motion: bool,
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
            portraits: Default::default(),
            queue: Default::default(),
            captions: Default::default(),
            view: GraphView::new(),
            canvas: [0.0, 0.0],
            pointer: [0.0, 0.0],
            link: None,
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
            connection_glints: true,
            highlight_retrieval: true,
            follow_selected: false,
            follow_new: false,
            speed: 1.0,
            intensity: 1.0,
            reduced_motion: false,
            system_reduced_motion: false,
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
    if !ui.stream_live && !ui.ever_ok && (!ui.last_error.is_empty() || !ui.snapshot_error.is_empty()) {
        return LiveState::Offline;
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
    let captions_changed = captions::tick(s, now, tx, active);
    if !active {
        s.brain_ui.link = None;
        s.brain_ui.view.hover = None;
        return false;
    }
    let query = s.brain_ui.search.text.trim().to_lowercase();
    let search_changed = query != s.brain_ui.view.filter.text;
    if search_changed { s.brain_ui.view.filter.text = query; }
    // Menu state is the source of truth for the engine's motion switches.
    let (speed, reduced, animate_nodes, animate_edges) = (
        s.brain_ui.speed,
        s.brain_ui.reduced_motion || s.brain_ui.system_reduced_motion || s.brain_ui.paused,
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
    let mut changed = search_changed || captions_changed;
    let sync = s.brain_ui.graph_signature != Some(signature);
    if sync {
        s.brain_ui.graph_signature = Some(signature);
        let data = s.brain.graph().data();
        let incoming = captions::new_memories(s, &data);
        changed |= s.brain_ui.view.sync(&data);
        captions::prepare(s, incoming);
        s.brain_ui.node_colors = graph_node_colors(&s.brain_ui.view);
        // A callback can remove the last member and thus its whole branch.
        // Walk up to a surviving parent without keeping old detail text.
        let entering = s.brain_ui.level_pending;
        while let Some(anchor) = s.brain_ui.level.anchor() {
            if s.brain_ui.view.has_node(anchor) || entering { break; }
            s.brain_ui.level = s.brain_ui.level.parent();
            s.brain_ui.level_pending = true;
        }
        // Refresh membership as new memories arrive, without reframing the
        // user's camera or restarting the focus transition on each event.
        if !s.brain_ui.level_pending {
            if let Some(ids) = focus_ids(s, &s.brain_ui.level) {
                if let Some(focused) = s.brain_ui.view.subgraph.as_mut() {
                    focused.ids = ids;
                    focused.anchor = s.brain_ui.level.anchor().map(str::to_string);
                } else {
                    s.brain_ui.view.set_subgraph(Some(graph::Subgraph { ids, anchor: s.brain_ui.level.anchor().map(str::to_string) }));
                    s.brain_ui.view.subgraph_fade = 1.0;
                }
            }
        }
    }
    changed |= captions::advance(s);
    if (sync || search_changed) && s.brain_ui.link.as_ref().is_some_and(|link| {
        !s.brain_ui.view.edges.iter().any(|e| link.matches(e) && s.brain_ui.view.edge_alpha(e) > 0.15)
    }) {
        s.brain_ui.link = None;
        changed = true;
    }
    if !s.brain_ui.dev && !s.offline {
        changed |= s.brain_ui.queue.poll(tx);
        changed |= crate::portraits::finish_import(s, tx);
        changed |= s.brain_ui.portraits.poll(&s.brain_ui.view, sync, tx);
    }
    // Focus only after syncing: otherwise a person opened at startup would
    // capture an empty set of memories before the graph is projected.
    if s.brain_ui.level_pending {
        s.brain_ui.level_pending = false;
        apply_focus(s, s.brain_ui.canvas);
        changed = true;
    }
    let target = s.brain_ui.memory_focus.as_deref().or(s.brain_ui.view.selected.as_deref());
    if target != Some(s.brain_ui.detail_for.as_str()) && s.brain_ui.inspector_open {
        s.brain_ui.detail = None;
        s.brain_ui.detail_error.clear();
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
            if !s.brain_ui.view.deferred.contains(&id) { s.brain_ui.view.center_on_node(&id, s.brain_ui.canvas); }
        }
    }
    if reduced {
        // Pause stops the visualization only: the data above still landed.
        s.brain_ui.view.finish_animations();
    }
    changed |= s.brain_ui.view.step(now);
    rebuild_activity(s, now);
    if s.brain_ui.view.needs_frame() && !reduced {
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
    s.brain_ui.captions = Default::default();
    s.brain_ui.link = None;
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
    s.brain_ui.last_seq = 0;
    s.brain_ui.activity_rev = u64::MAX;
    s.brain_ui.node_colors.clear();
    s.brain_ui.portraits = Default::default();
    s.brain_ui.queue = Default::default();
    s.brain_ui.notice.clear();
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
    // Folders are navigation derived from the current authorized snapshot.
    // The persistent Brain service only has details for people and facts.
    if id.starts_with("folder:") || id=="self" { return; }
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
    s.brain_ui.link = None;
    if s.brain_ui.follow_selected && s.brain_ui.canvas[0] > 1.0 {
        s.brain_ui.view.center_on_node(id, s.brain_ui.canvas);
    }
    s.brain_ui.view.selected = Some(id.to_string());
    s.brain_ui.inspector_open = true;
    s.brain_ui.memory_focus = None;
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
    s.brain_ui.link = None;
    let Some(kind) = s.brain_ui.view.node(id).map(|node| node.kind) else { return };
    match kind {
        NodeKind::Person | NodeKind::SelfNode => open_person(s, id),
        NodeKind::Topic if id.starts_with("folder:") => open_folder(s, id),
        NodeKind::Memory => {
            s.brain_ui.memory_focus = Some(id.to_string());
            s.brain_ui.inspector_open = false;
            s.brain_ui.detail_at = None;
        }
        _ => select_node(s, id),
    }
}

fn open_person(s: &mut State, person: &str) {
    s.brain_ui.level = FocusLevel::Person(person.to_string());
    apply_focus(s, s.brain_ui.canvas);
}

fn open_folder(s: &mut State, id: &str) {
    let view = &s.brain_ui.view;
    let mut path = Vec::new();
    let mut cursor = id;
    while cursor.starts_with("folder:") {
        if path.len() >= 2 { return; }
        let Some(edge) = view.edges.iter().find(|e| e.kind=="has_folder" && e.to==cursor) else { return; };
        path.push(cursor.to_owned());
        cursor = &edge.from;
    }
    if path.is_empty() || !view.node(cursor).is_some_and(|n| matches!(n.kind, NodeKind::Person | NodeKind::SelfNode)) { return; }
    path.reverse();
    s.brain_ui.level = FocusLevel::Folder(cursor.to_owned(), path);
    apply_focus(s, s.brain_ui.canvas);
}

fn child_folders(s: &State, parent: &str) -> Vec<(String, String, usize)> {
    let view = &s.brain_ui.view;
    let mut folders: Vec<_> = view.edges.iter()
        .filter(|edge| edge.kind=="has_folder" && edge.from==parent)
        .filter_map(|edge| view.node(&edge.to))
        .map(|node| (node.id.clone(), node.label.clone(), node.weight as usize)).collect();
    folders.sort_by(|a,b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    folders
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
        // All authorized nodes form the network. Only roots carry permanent labels.
        return None;
    };
    let anchor = level.anchor().unwrap_or(person);
    let mut ids: HashSet<String> = HashSet::from([anchor.to_string()]);
    match level {
        FocusLevel::Folder(..) => {
            for edge in &s.brain_ui.view.edges {
                if edge.from==anchor && matches!(edge.kind.as_str(),"has_folder"|"folder_memory") {
                    ids.insert(edge.to.clone());
                }
            }
        }
        FocusLevel::Category(_, category) => {
            for id in category_memory_ids(s, person, category) {
                if s.brain_ui.view.has_node(&id) {
                    ids.insert(id);
                }
            }
        }
        _ => {
            // Grouped snapshots expose folders. Older services provide direct memories.
            for edge in &s.brain_ui.view.edges {
                if edge.from==person && edge.kind=="has_folder" {
                    ids.insert(edge.to.clone());
                    continue;
                }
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
    s.brain_ui.link = None;
    s.brain_ui.view.hover = None;
    let level = s.brain_ui.level.clone();
    if view[0] <= 1.0 {
        // Before the first layout the subgraph can switch but the camera
        // stays auto-fitted until a real viewport exists.
        if let Some(ids) = focus_ids(s, &level) {
            s.brain_ui.view.set_subgraph(Some(graph::Subgraph { ids, anchor: level.anchor().map(str::to_string) }));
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
            s.brain_ui.view.set_subgraph(Some(graph::Subgraph { ids: ids.clone(), anchor: level.anchor().map(str::to_string) }));
            let margin = (view[1] * 0.24).clamp(68.0, 96.0);
            let target = s.brain_ui.view.camera_for(Some(&ids), view, margin, 2.1);
            s.brain_ui.level_zoom = target.zoom;
            s.brain_ui.view.tween_camera(target, 0.38);
        }
        None => {
            s.brain_ui.view.set_subgraph(None);
            s.brain_ui.view.fit(view);
        }
    }
    s.brain_ui.detail_at = None;
    s.brain_ui.view.selected = level.anchor().map(str::to_string);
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
    let (width, height) = cx.window_size();
    let workspace_w = width - if width < 670.0 { 60.0 } else if compact { 172.0 } else { 208.0 };
    let system_reduced = cx.system_reduced_motion();
    let docked = s.brain_ui.inspector_open && workspace_w >= 860.0 && height >= 670.0;
    let dock_w = inspector_width(s, workspace_w, docked);
    let view = cx.layout_size("brain-canvas").unwrap_or([
        workspace_w - if docked { dock_w + 5.0 } else { 0.0 },
        (height - 58.0 - TOOLBAR_H - ACTIVITY_H - 2.0).max(1.0),
    ]);
    let mut body = row().w_full().grow(1.0).min_h(0.0)
        .child(col().grow(1.0).min_w(0.0).min_h(0.0).h_full()
            .child(graph_area(s, view, s.brain_ui.inspector_open && !docked, system_reduced))
            .child(captions::panel_view(s, view, height, system_reduced)));
    if docked { body = body.child(inspector_dock(s, dock_w, idle_enabled(s, system_reduced)).key("brain-inspector-dock")
        .transition(inspector_transition(s, system_reduced))); }
    let page = col().key("brain-workspace").transition(crate::page_transition(system_reduced || s.brain_ui.reduced_motion))
        .transition_motion(rune::Curve::tween(0.18, rune::Easing::EASE_OUT), rune::Curve::tween(0.12, rune::Easing::EASE_IN))
        .grow(1.0).min_w(0.0).h_full().min_h(0.0).fill(panel())
        .child(toolbar(s, compact));
    crate::model_tasks::with_warnings(s,page)
        .child(el().w_full().h(1.0).fill(line()))
        .child(body)
        .child(el().w_full().h(1.0).fill(line()))
        .child(activity_bar(s, compact))
}

pub(crate) fn idle_enabled(s: &State, system_reduced: bool) -> bool {
    s.animations && !s.brain_ui.paused && !s.brain_ui.reduced_motion && !system_reduced
}

fn inspector_transition(s: &State, reduced: bool) -> rune::Transition {
    if reduced || s.brain_ui.reduced_motion { rune::Transition::none() }
    else { rune::Transition::offset(16.0, 0.0).combined(rune::Transition::opacity()) }
}

fn inspector_width(s: &State, workspace_w: f32, docked: bool) -> f32 {
    if !docked {
        return 0.0;
    }
    // Keep the graph at 65-75% of the workspace whenever the window allows it.
    let max_for_graph = (workspace_w * 0.28).max(250.0);
    s.brain_ui.inspector_w.clamp(250.0, max_for_graph.min(460.0))
}

// ---------------------------------------------------------------------------
// Toolbar
// ---------------------------------------------------------------------------

fn toolbar(s: &State, compact: bool) -> El {
    let ui = &s.brain_ui;
    let state = live_state(s);
    let accent = s.tint.accent();
    let mut bar = row().w_full().h(TOOLBAR_H).px(if compact { 9.0 } else { 20.0 })
        .center_y().gap(if compact { 4.0 } else { 9.0 })
        .child(crate::panel_surface(s, 0.0, "brain-toolbar-surface"));
    if !compact { bar = bar.child(icon(&crate::ICON_BRAIN, 22.0).color(ink())); }
    bar = bar.child(text("Brain").font(TextStyle::new(if compact { 17.0 } else { 21.0 }, 650.0)).color(ink()));
    if !compact || ui.dev {
        bar = bar.child(row().h(22.0).px(8.0).radius(11.0).center().gap(6.0)
            .fill(if state.active() && !ui.dev { accent.alpha(0.10) } else { raised() })
            .child(el().key("brain-live-dot").size(6.0, 6.0).radius(3.0)
                .fill(if state.active() || ui.dev { accent } else { dim() }))
            .child(text(if ui.dev { "Demo" } else { state.label() }).key("brain-live-state").font(micro()).color(muted())));
    }
    bar.child(el().grow(1.0).min_w(0.0))
        .child(search_field(s, compact))
        .child(tool_button(s, &ICON_FILTER, "Filter", ui.panel == Some(Panel::Filter), |st| toggle_panel(st, Panel::Filter)))
        .child(tool_button(s, &ICON_SLIDERS, "Graph controls", ui.panel == Some(Panel::Controls), |st| toggle_panel(st, Panel::Controls)))
        .child(tool_button(s, &ICON_PANEL, "Inspector", ui.inspector_open, |st| {
            st.brain_ui.link = None;
            st.brain_ui.inspector_open = !st.brain_ui.inspector_open;
            st.brain_ui.panel = None;
            st.brain_ui.context = None;
            st.brain_ui.drawer = false;
            st.brain_ui.memory_focus = None;
        }))
}

fn toggle_panel(s: &mut State, panel: Panel) {
    s.brain_ui.link = None;
    let ui = &mut s.brain_ui;
    ui.panel = (ui.panel != Some(panel)).then_some(panel);
    ui.context = None;
    ui.drawer = false;
    ui.inspector_open = false;
}

static ICON_SEARCH: Icon = Icon { name: "search-nodes", view: 16.0, body: r#"<circle cx="6.8" cy="6.8" r="4.8" stroke="currentColor" fill="none" stroke-width="1.3"/><path d="M10.3 10.3L14 14" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"# };

fn search_field(s: &State, compact: bool) -> El {
    let mut field = row().h(34.0).radius(9.0).fill(base()).border(1.0, line()).center_y().gap(7.0).px(9.0);
    field = if compact { field.grow(2.0).min_w(65.0) } else { field.w(230.0) };
    field.child(icon(&ICON_SEARCH, 15.0).color(dim()))
        .child(text_input(&s.brain_ui.search, type_::LABEL).key("brain-search").label("Search nodes").color(ink())
            .placeholder(if compact { "Search" } else { "Search nodes" }, dim())
            .grow(1.0).min_w(0.0).single_line()
            .on_edit(|st: &mut State| &mut st.brain_ui.search))
}

fn tool_button(s: &State, icon_ref: &'static Icon, tip: &'static str, active: bool, press: impl Fn(&mut State) + 'static) -> El {
    crate::controls::compact(s, tip, active, el().size(32.0, 32.0).radius(8.0).center()
        .role("button").label(tip).help(tip)
        .on_press(press)
        .child(icon(icon_ref, 17.0).color(if active { base() } else { ink() })))
}

// ---------------------------------------------------------------------------
// Graph canvas
// ---------------------------------------------------------------------------

struct NodeDraw {
    ai: bool,
    root: bool,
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

fn owner_tint(tint: [f32; 3], owner: [f32; 3]) -> [f32; 3] {
    if tint[0] == tint[1] && tint[1] == tint[2] {
        let [r, g, b] = owner;
        return [0.26 + 0.22 * r + 0.61 * g + 0.17 * b; 3];
    }
    std::array::from_fn(|k| (owner[k] * 0.87 + tint[k] * 0.26 + 0.08).min(1.0))
}

fn review_color(s: &State) -> rune::Color {
    if s.tint.monochrome() { ink() } else { oklch(0.84, 0.115, 77.0) }
}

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
    highlight: bool,
    trunk: bool,
    a: [f32; 2],
    b: [f32; 2],
    alpha: f32,
    heat: f32,
    reveal: f32,
    weight: u32,
}

fn graph_area(s: &State, view: [f32; 2], overlay: bool, system_reduced_motion: bool) -> El {
    let engine = &s.brain_ui.view;
    let camera = engine.camera_at(view);
    let visible = engine.visible_nodes(view);
    // Give visible root names first choice of space, even with labels off.
    let candidates = if s.brain_ui.level == FocusLevel::Overview {
        visible.clone()
    } else {
        engine.label_nodes(view, LABEL_BUDGET)
    };
    let mut labels: Vec<usize> = candidates.into_iter()
        .filter(|&i| show_graph_label(&s.brain_ui.level, engine.nodes[i].kind)
            || (engine.nodes[i].kind==NodeKind::Topic && engine.nodes[i].id.starts_with("folder:")
                && (engine.nodes[i].subtitle=="folder" || engine.nodes.len()<=60)))
        .collect();
    if s.brain_ui.level == FocusLevel::Overview {
        labels.sort_by_key(|&i| match engine.nodes[i].kind {
            NodeKind::Person if engine.hover.as_deref() == Some(&engine.nodes[i].id) => 0,
            NodeKind::SelfNode => 1, NodeKind::Person => 2, _ if engine.nodes[i].subtitle=="folder" => 3, _ => 4,
        });
        links::add_memory_labels(engine, &mut labels);
    }
    let motion = idle_enabled(s, system_reduced_motion);
    let spot = if motion { crate::mouse::local(s, "brain-canvas") } else { crate::mouse::Spot::default() };
    // Eased presence of the hover (the hovered node's own `hot`): drives the
    // recede of everything unrelated, so it fades in and out, never snaps.
    let hover_presence = engine.hover.as_ref().and_then(|id| engine.node(id)).map(|node| node.hot).unwrap_or(0.0);
    let tint = s.tint.shader_rgb();
    let mut draw_nodes = Vec::with_capacity(visible.len());
    for &i in &visible {
        let node = &engine.nodes[i];
        let screen = camera.screen(node.pos);
        let proximity = spot.proximity(screen, [170.0; 2]);
        let pos = screen;
        let alpha = engine.node_alpha(i) * (1.0 - 0.25 * hover_presence * (1.0 - node.hot));
        let ai = node.kind == NodeKind::SelfNode;
        let review = node.status == "review" || node.kind == NodeKind::Candidate;
        draw_nodes.push(NodeDraw {
            ai,
            pos,
            radius: engine.radius_at(i, camera.zoom),
            root: matches!(node.kind, NodeKind::SelfNode | NodeKind::Person),
            tint: if ai { tint } else if review {
                if s.tint.monochrome() { [1.0; 3] } else { [1.0, 0.76, 0.43] }
            } else {
                owner_tint(tint, s.brain_ui.node_colors.get(&node.id).copied().unwrap_or(NEUTRAL_NODE_COLOR))
            },
            alpha,
            hot: if s.brain_ui.link.as_ref().is_some_and(|p| p.includes(&node.id)) { 1.0 } else { node.hot },
            pulse: node.pulse,
            selected: engine.selected.as_deref() == Some(node.id.as_str()),
            pinned: engine.pinned.contains(&node.id),
            review,
            proximity: proximity * (camera.zoom * 3.0).min(1.0),
        });
    }
    let mut active_link = None;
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
            let highlight = alpha > 0.15 && s.brain_ui.link.as_ref().is_some_and(|p| p.matches(edge));
            if highlight { active_link = Some(edge); }
            draw_edges.push(EdgeDraw {
                highlight,
                trunk: matches!(engine.nodes[a].kind, NodeKind::SelfNode | NodeKind::Person)
                    && matches!(engine.nodes[b].kind, NodeKind::SelfNode | NodeKind::Person),
                a: pa,
                b: pb,
                alpha,
                heat: if highlight { 1.0 } else { engine.edge_heat(edge) },
                reveal: edge.reveal,
                weight: edge.weight,
            });
        }
    }
    let edge_width = engine.display.edge_width;
    let intensity = s.brain_ui.intensity;
    let accent = s.tint.accent();
    let reflections = if motion && s.brain_ui.connection_glints && intensity > 0.0 {
        connection_layer(&draw_edges, tint, s.brain_ui.speed, intensity, view)
    } else { zero() };
    let shape = move |_size: [f32; 2], _scale: f32| build_shape(&draw_edges, edge_width, intensity, accent);
    let mut area = el().key("brain-canvas").grow(1.0).min_w(0.0).min_h(0.0).w_full()
        .fill(oklch(0.085, 0.0, 0.0))
        .clip_rounded(0.0)
        .on_layout(move |st: &mut State, [_, _, w, h]| {
            st.brain_ui.system_reduced_motion = system_reduced_motion;
            let previous = st.brain_ui.canvas;
            if previous[0] > 1.0 && !st.brain_ui.view.camera.auto_fit {
                st.brain_ui.view.resize_camera(previous, [w, h]);
            }
            st.brain_ui.canvas = [w, h];
        })
        .cursor(if engine.panning || engine.dragging.is_some() {
            rune::Cursor::Grabbing
        } else if engine.hover.is_some() || s.brain_ui.link.as_ref().is_some_and(|p| !p.locked) {
            rune::Cursor::Pointer
        } else { rune::Cursor::Default })
        .on_hover_change(|st: &mut State, inside: bool, _tx: &mut Tx| {
            if !inside {
                st.brain_ui.view.hover = None;
                if st.brain_ui.link.as_ref().is_some_and(|p| !p.locked) { st.brain_ui.link = None; }
            }
        })
        .on_pointer_move_local(move |st: &mut State, ev: PointerEvent, _tx: &mut Tx| links::hover(st, ev, overlay))
        .on_drag(move |st: &mut State, d: &mut Drag, _: &mut Tx| graph_drag(st, d, overlay))
        .on_wheel(graph_wheel)
        .on_secondary_press_local(|st: &mut State, ev: PointerEvent, _tx: &mut Tx| {
            let view = [ev.w, ev.h];
            let hit = st.brain_ui.view.hit([ev.x, ev.y], view);
            let node = hit.map(|i| st.brain_ui.view.nodes[i].id.clone());
            st.brain_ui.link = None;
            // Keep the portrait visible beside the menu. Freeze the anchor at click time.
            let mut at = [ev.x, ev.y];
            if let Some(i) = hit.filter(|&i| st.brain_ui.view.nodes[i].kind == NodeKind::Person) {
                let graph = &st.brain_ui.view;
                let camera = graph.camera_at(view);
                let x = camera.screen(graph.nodes[i].pos)[0];
                let gap = graph.radius_at(i, camera.zoom) + 14.0;
                at[0] = if x + gap + CONTEXT_W <= view[0] - 4.0 { x + gap } else { x - gap - CONTEXT_W };
            }
            st.brain_ui.context = Some(ContextMenu { at, node });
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
    area = area.child(crate::ribbon_layer(s, motion, false, "brain-background"));
    if engine.display.grid {
        area = area.child(el().key("brain-grid").absolute(0.0, 0.0).w_full().h_full().shader(grid_shader(camera, spot, tint)));
    }
    let (label_overlay, hover_labeled) = label_layer(s, view, &labels, &visible, motion);
    area = area
        .child(el().absolute(0.0, 0.0).w_full().h_full().shape_with(shape))
        .child(reflections)
        .child(captions::threads(s, view, motion))
        .child(node_layer(&draw_nodes, intensity, motion, s.brain_ui.speed))
        .child(if engine.display.avatars { monogram_layer(s, view) } else { zero() })
        .child(label_overlay)
        .child(hover_tip(s, view, hover_labeled))
        .child(memory_strip(s, view))
        .child(level_layer(s, view).key("level-layer"))
        .child(zoom_controls(s, view))
        .child(if let Some(edge) = active_link { links::card(s, view, edge) } else { hint_line(s, view).key("graph-hint") });
    if s.brain_ui.view.nodes.len() <= 1 {
        area = area.child(empty_state(s, view));
    } else if visible.is_empty() && (!engine.filter.text.is_empty() || engine.filter.since.is_some()
        || engine.nodes.iter().any(|node| !engine.filter.kind_on(node.kind))) {
        area = area.child(el().absolute(0.0, view[1] * 0.42).w_full().center()
            .child(text("No matching nodes in view").font(type_::BODY).color(muted())));
    }
    if !s.brain_ui.notice.is_empty() {
        area = area.child(el().absolute(8.0, (view[1] - 26.0).max(8.0)).h(20.0).px(8.0).radius(6.0).center()
            .fill(oklcha(0.0, 0.0, 0.0, 0.6)).border(1.0, line())
            .child(text(s.brain_ui.notice.clone()).font(micro()).color(muted())));
    }
    if overlay {
        let w = (view[0] - 16.0).clamp(200.0, INSPECTOR_DEFAULT);
        area = area.child(el().key("brain-inspector-overlay").transition(inspector_transition(s, system_reduced_motion))
            .absolute(view[0] - w - 8.0, 8.0).w(w).h((view[1] - 16.0).max(1.0))
            .radius(12.0).border(1.0, rim()).clip_rounded(12.0).child(inspector_panel(s, motion)));
    }
    area.child(drawer_layer(s, view)).child(panel_layer(s, view)).child(context_menu(s, view))
}

fn graph_drag(s: &mut State, d: &mut Drag, overlay: bool) {
    let view = [d.w, d.h];
    match d.phase {
        Phase::Down => {
            s.brain_ui.pointer = [d.x, d.y];
            s.brain_ui.link = None;
            s.brain_ui.context = None;
            s.brain_ui.memory_focus = None;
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
                // Hold the preview steady until this becomes a pan or a click.
                if !overlay && links::can_pick(&s.brain_ui) {
                    s.brain_ui.link = links::at(&s.brain_ui.view, [d.x, d.y], view);
                }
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
                if s.brain_ui.link.is_some() {
                    if d.dx.hypot(d.dy) < 5.0 { return; }
                    s.brain_ui.link = None;
                }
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
                if travel < 5.0 && !d.cancelled() {
                    activate_node(s, &id);
                }
            }
            if std::mem::take(&mut s.brain_ui.view.panning) {
                if travel < 5.0 && !d.cancelled() && links::can_pick(&s.brain_ui) {
                    if let Some(link) = &mut s.brain_ui.link { link.locked = true; }
                } else {
                    s.brain_ui.link = None;
                }
            }
        }
    }
}

fn graph_wheel(s: &mut State, ev: WheelEvent, _tx: &mut Tx) -> bool {
    s.brain_ui.link = None;
    let view = s.brain_ui.canvas;
    if view[0] <= 1.0 {
        return false;
    }
    // Zooming out past the current level's threshold goes back one level,
    // animated by the level tween instead of a plain zoom.
    let factor = graph::wheel_factor(ev.dy, ev.ticks);
    if factor > 1.0 && s.brain_ui.level == FocusLevel::Overview {
        let current = s.brain_ui.view.zoom_ease.map(|ease| ease.target).unwrap_or_else(|| s.brain_ui.view.camera_at(view).zoom);
        let boundary = s.brain_ui.view.camera_for(None, view, 56.0, 1.4).zoom * 1.35;
        if current * factor >= boundary {
            let camera = s.brain_ui.view.camera_at(view);
            let cursor = [ev.x, ev.y];
            let nearest = s.brain_ui.view.nodes.iter().filter(|n| matches!(n.kind, NodeKind::SelfNode | NodeKind::Person) && s.brain_ui.view.filter.node_ok(n)).map(|n| {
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
    } else if s.brain_ui.drawer {
        s.brain_ui.drawer = false;
    } else if s.brain_ui.link.is_some() {
        s.brain_ui.link = None;
    } else if s.brain_ui.inspector_open {
        s.brain_ui.inspector_open = false;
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

// Limit shader passes even in a dense graph. Hovered connections take priority.
fn connection_layer(edges: &[EdgeDraw], tint: [f32; 3], speed: f32, intensity: f32, view: [f32; 2]) -> El {
    let mut layer = el().key("brain-reflections").absolute(0.0, 0.0).w_full().h_full();
    let hot = edges.iter().enumerate().filter(|(_, e)| e.heat > 0.15);
    let idle = edges.iter().enumerate().filter(|(_, e)| e.trunk && e.heat <= 0.15);
    for (i, edge) in hot.chain(idle).filter(|(_, e)| e.reveal >= 0.99 && e.alpha > 0.15).take(12) {
        let [x, y] = edge.a;
        let [u, v] = edge.b;
        let (dx, dy) = (u - x, v - y);
        let len = dx.hypot(dy);
        if len < 46.0 { continue; }
        let bend = links::bend(len);
        let pad = 14.0 + 0.5 * bend;
        let left = (x.min(u) - pad).max(0.0);
        let top = (y.min(v) - pad).max(0.0);
        let w = (x.max(u) + pad).min(view[0]) - left;
        let h = (y.max(v) + pad).min(view[1]) - top;
        if w <= 0.0 || h <= 0.0 { continue; }
        let shader = rune::ElementShader::new(rune::ShaderSpec::new(include_str!("connection.wgsl")))
            .uniform_vec4([x - left, y - top, dx, dy])
            .uniform_vec4([tint[0], tint[1], tint[2], intensity * edge.alpha * (0.75 + 0.35 * edge.heat)])
            .uniform_vec4([bend, speed * (0.21 + 0.012 * (i % 4) as f32), 0.32 + i as f32 * 0.618, 0.0])
            .with_clock();
        layer = layer.child(el().absolute(left, top).size(w, h).shader(shader));
    }
    layer
}

fn build_shape(edges: &[EdgeDraw], edge_width: f32, intensity: f32, accent: rune::Color) -> Shape {
    let mut shape = Shape::new();
    for edge in edges {
        let heat = edge.heat.min(1.0) * intensity;
        let strength = if edge.trunk { 0.49 } else { 0.24 } + edge.weight.min(5) as f32 * 0.016;
        let color = muted().mix(accent, if edge.trunk { 0.82 } else { 0.24 })
            .alpha(((strength + 0.36 * heat) * edge.alpha).min(0.94));
        let width = ((if edge.trunk { 1.55 } else { 1.0 }) + heat * 0.8) * edge_width;
        // De Casteljau keeps a revealing edge on the same path.
        let control = links::control(edge.a, edge.b);
        let mix = |a: [f32; 2], b: [f32; 2]| [a[0] + (b[0] - a[0]) * edge.reveal, a[1] + (b[1] - a[1]) * edge.reveal];
        let c = mix(edge.a, control);
        let end = mix(c, mix(control, edge.b));
        let path = rune::Path::new().move_to(edge.a).quad_to(c, end);
        if edge.highlight {
            shape = shape.stroke_path(&path, width + 7.0, LineCap::Round, accent.alpha(0.13));
            shape = shape.stroke_path(&path, width + 0.8, LineCap::Round, accent);
        } else {
            shape = shape.stroke_path(&path, width, LineCap::Round, color);
        }
    }
    shape
}

// -- grid shader ------------------------------------------------------------

const GRID_WGSL: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = max(u_rune.size, vec2<f32>(1.0));
    let off = vec2<f32>(rune_param(0), rune_param(1));
    let zoom = clamp(rune_param(2), 0.0001, 100.0);
    let px = in.uv * size;
    let delta = px - vec2<f32>(rune_param(4), rune_param(5));
    let near = exp(-dot(delta,delta) / 14400.0) * rune_param(6);
    // Warp only the decorative lattice. The graph and hit targets stay aligned.
    let world = (px - off + delta * near * 0.115) / zoom;
    // Cross-fade between octaves instead of popping between grid spacings.
    let power = log2(28.0 / zoom);
    let g = world / exp2(floor(power));
    let a = length((fract(g + 0.5) - 0.5) / max(fwidth(g), vec2<f32>(0.0001)));
    let b = length((fract(g * 0.5 + 0.5) - 0.5) * 2.0 / max(fwidth(g), vec2<f32>(0.0001)));
    let dot = mix(1.0 - smoothstep(0.35, 1.05, a), 1.0 - smoothstep(0.35, 1.05, b), fract(power));
    let tint = vec3<f32>(rune_param(8), rune_param(9), rune_param(10));
    let alpha = dot * (0.145 + 0.68 * near);
    return vec4<f32>(mix(vec3<f32>(0.78), tint, near) * alpha, alpha);
}
"#;

// Analytic contours stay crisp at fractional zoom. Review nodes have hollow centres.
const NODE_WGSL: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let radius = rune_param(0);
    let code = u32(rune_param(2));
    let hot = clamp(rune_param(3), 0.0, 1.0);
    let root = rune_param(7);
    let selected = f32((code >> 6u) & 1u);
    let p = (in.uv - 0.5) * u_rune.size;
    let d = length(p) - radius;
    let aa = max(fwidth(d) * 0.65, 0.4);
    let mask = 1.0 - smoothstep(-aa, aa, d);
    let tint = vec3<f32>(rune_param(4), rune_param(5), rune_param(6));
    let review = (code & 16u) != 0u;
    let ai = (code & 8u) != 0u;
    let y = p.y / max(radius, 1.0);
    let rim = smoothstep(-2.0, -0.5, d);
    var color = tint * (0.90 - y * 0.10 + hot * 0.13);
    if root > 0.0 {
        color = mix(vec3<f32>(0.05) + tint * (0.18 - y * 0.065 + hot * 0.12), tint, rim);
    }
    if review { color = mix(vec3<f32>(0.09), tint, smoothstep(-2.6, -1.3, d)); }
    if (code & 32u) != 0u {
        color = mix(color, vec3<f32>(1.0), 1.0 - smoothstep(0.8, 1.9, length(p - vec2<f32>(0.55, -0.55) * radius)));
    }
    let t = u_rune.time * rune_param(8);
    let ring = 1.0 - smoothstep(0.2, 1.05, abs(d - 4.0));
    var outer = ring * max(selected, 0.37 * root + hot * 0.45) + exp(-max(d, 0.0) * 0.32) * (root * 0.18 + hot * 0.13);
    if root > 0.0 && !ai {
        let angle = t * 0.72 + hot * 0.28 + rune_param(9);
        let normal = p / max(length(p), 0.01);
        let glint = pow(abs(dot(normal, vec2<f32>(cos(angle), sin(angle)))), 9.0);
        let power = rune_param(10);
        let halo = exp(-0.055 * d * d);
        outer += power * (ring * 0.60 * glint + halo * (0.19 * glint + 0.18 * hot));
    }
    if ai {
        let axis = vec2<f32>(cos(t), sin(t));
        let alignment = abs(dot(p / max(length(p), 0.01), axis));
        let orbit = 1.0 - smoothstep(0.25, 1.15, abs(d - 7.5));
        outer += orbit * (0.07 + 0.93 * pow(alignment, 5.0));
        color = tint * (0.91 - 0.07 * y + 0.06 * cos(dot(p, axis) * 0.11 + t));
    }
    let alpha = mix(min(outer, 1.0), 1.0, mask) * rune_param(1);
    return vec4<f32>(mix(tint, color, mask) * alpha, alpha);
}
"#;

fn node_layer(nodes: &[NodeDraw], intensity: f32, motion: bool, speed: f32) -> El {
    let mut layer = el().absolute(0.0, 0.0).w_full().h_full();
    for (index, node) in nodes.iter().enumerate() {
        if node.alpha <= 0.01 { continue; }
        // Plain memory dots batch with normal rounded UI geometry. Reserve a
        // separate shader pass for marked nodes and the larger identity discs.
        if !node.root && !node.review && !node.pinned && !node.selected {
            let gain = 0.94 + (node.hot * 0.14 + node.proximity * 0.14 + node.pulse * 0.20) * intensity;
            let [r, g, b] = node.tint.map(|v| rune::color::srgb_decode((v * gain).min(1.0)));
            let radius = node.radius + node.proximity * intensity * 0.95;
            layer = layer.child(el().absolute(node.pos[0] - radius, node.pos[1] - radius)
                .size(radius * 2.0, radius * 2.0).radius(radius)
                .fill(rune::Color { r, g, b, a: node.alpha }));
            continue;
        }
        let code = if node.ai { 8.0 } else { 0.0 }
            + if node.review { 16.0 } else { 0.0 }
            + if node.pinned { 32.0 } else { 0.0 }
            + if node.selected { 64.0 } else { 0.0 };
        let r = node.radius.max(1.3);
        let side = (r + 10.0) * 2.0;
        let shader = rune::ElementShader::new(rune::ShaderSpec::new(NODE_WGSL))
            .uniform_vec4([r, node.alpha, code, (node.hot + node.proximity * 0.50 + node.pulse * 0.3) * intensity])
            .uniform_vec4([node.tint[0], node.tint[1], node.tint[2], if node.root { 1.0 } else { 0.0 }])
            .uniform_vec4([speed * 0.85, index as f32 * 2.4, intensity, 0.0]);
        let shader = if node.root && motion && intensity > 0.0 { shader.with_clock() } else { shader };
        layer = layer.child(el().absolute(node.pos[0] - side * 0.5, node.pos[1] - side * 0.5)
            .size(side, side).shader(shader));
    }
    layer
}

fn grid_shader(camera: graph::Camera, spot: crate::mouse::Spot, tint: [f32; 3]) -> rune::ElementShader {
    rune::ElementShader::new(rune::ShaderSpec::new(GRID_WGSL))
        .uniform_vec4([camera.offset[0], camera.offset[1], camera.zoom, 0.0])
        .uniform_vec4(spot.uniform())
        .uniform_vec4([tint[0], tint[1], tint[2], 0.0])
}

// -- labels -----------------------------------------------------------------

/// Screen rects taken by chrome, so labels never collide with controls.
fn chrome_rects(s: &State, view: [f32; 2]) -> Vec<[f32; 4]> {
    let mut rects = Vec::new();
    let lift = if s.brain_ui.drawer { drawer_height(view) + 8.0 } else { 0.0 };
    if s.brain_ui.link.as_ref().is_some_and(|p| p.locked) { rects.push(links::bounds(view)); }
    rects.push([view[0] - 220.0, view[1] - 62.0 - lift, 220.0, 62.0]);
    if s.brain_ui.level != FocusLevel::Overview {
        let has_strip = match &s.brain_ui.level {
            FocusLevel::Person(_) => true,
            FocusLevel::Folder(..) => s.brain_ui.view.edges.iter().any(|e|
                e.kind == "has_folder" && Some(e.from.as_str()) == s.brain_ui.level.anchor()),
            _ => false,
        };
        rects.push([0.0, 0.0, view[0], if has_strip { 68.0 } else { 32.0 }]);
    }
    if s.brain_ui.drawer {
        let h = drawer_height(view);
        rects.push([0.0, view[1] - h - 8.0, view[0], h + 8.0]);
    }
    if s.brain_ui.panel.is_some() {
        let w = (view[0] - 16.0).clamp(220.0, 348.0);
        let h = (view[1] - 24.0).clamp(120.0, 335.0);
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
        FocusLevel::Person(_) | FocusLevel::Category(_, _) | FocusLevel::Folder(..) => !matches!(kind, NodeKind::Person | NodeKind::SelfNode),
    }
}

// Reserve visible dots as well as text. Horizontal bands keep crowded
// overviews from scanning the entire graph for each placement attempt.
#[derive(Default)]
struct LabelSpace(HashMap<i32, Vec<[f32; 4]>>);

impl LabelSpace {
    fn bands([_, y, _, h]: [f32; 4]) -> std::ops::RangeInclusive<i32> {
        ((y - 2.0) / 32.0).floor() as i32..=((y + h + 2.0) / 32.0).floor() as i32
    }

    fn reserve(&mut self, rect: [f32; 4]) {
        for band in Self::bands(rect) {
            self.0.entry(band).or_default().push(rect);
        }
    }

    fn fits(&self, rect: [f32; 4], view: [f32; 2], pad: f32) -> bool {
        let [x,y,w,h] = rect;
        x >= 0.0 && y >= 0.0 && x + w <= view[0] && y + h <= view[1]
            && Self::bands(rect).all(|band| self.0.get(&band).is_none_or(|taken|
                !taken.iter().any(|other| overlap(other, &rect, pad))))
    }
}

fn label_layer(s: &State, view: [f32; 2], ids: &[usize], visible: &[usize], motion:bool) -> (El, bool) {
    let engine = &s.brain_ui.view;
    let camera = engine.camera_at(view);
    let mut hover_labeled = false;
    let mut layer = el().absolute(0.0, 0.0).w_full().h_full();
    // Greedy placement in priority order: a label that would collide with
    // chrome or an already-placed label is skipped (LOD, not overlap).
    let mut placed = LabelSpace::default();
    for rect in chrome_rects(s, view) { placed.reserve(rect); }
    let compact = camera.zoom < 0.55;
    for &i in visible {
        let node = &engine.nodes[i];
        let radius = engine.radius_at(i, camera.zoom);
        let at = camera.screen(node.pos);
        let r = radius + if compact { 1.0 } else { 3.0 };
        placed.reserve([at[0] - r, at[1] - r, 2.0 * r, 2.0 * r]);
    }
    let (bubbles,named)=captions::bubbles(s,view,&mut placed,motion);
    for &i in ids {
        let node = &engine.nodes[i];
        if named.contains(&node.id) {continue}
        if s.brain_ui.memory_focus.as_deref() == Some(node.id.as_str()) { continue; }
        let screen = camera.screen(node.pos);
        if screen[0] < 0.0 || screen[0] > view[0] || screen[1] < 0.0 || screen[1] > view[1] { continue; }
        if s.brain_ui.panel.is_some() && screen[0] > view[0] - 356.0 && screen[1] < 343.0 { continue; }
        let radius = engine.radius_at(i, camera.zoom);
        let is_overview_root = s.brain_ui.level == FocusLevel::Overview && matches!(node.kind, NodeKind::Person | NodeKind::SelfNode);
        let opacity = if is_overview_root { engine.node_alpha(i).max(0.8) } else { engine.node_alpha(i) * (0.9 + 0.1 * node.hot) };
        let category_level = matches!(s.brain_ui.level, FocusLevel::Category(..) | FocusLevel::Folder(..));
        let (mut width, style, lines) = match (category_level, node.kind) {
            (_, NodeKind::SelfNode | NodeKind::Person) if compact => (135.0, micro(), 1),
            // Inside a category the stored text itself is the label.
            (true, NodeKind::Memory) => (290.0f32.min(view[0] - 16.0), type_::LABEL, 1),
            (_, NodeKind::Memory) => (140.0f32.min(view[0] - 8.0), micro(), 1),
            (_, NodeKind::Topic) if node.subtitle=="folder" => (160.0f32.min(view[0]-8.0), type_::LABEL, 1),
            (_, NodeKind::Topic) => (140.0f32.min(view[0] - 8.0), micro(), 1),
            _ => (170.0f32.min(view[0] - 8.0), type_::LABEL, 1),
        };
        if is_overview_root || node.kind==NodeKind::Topic || category_level {
            let extra = if node.kind==NodeKind::Topic { 5 } else if node.status=="review" { 12 } else { 0 };
            let estimated = (graph_label(&node.label, node.kind).chars().count().min(40)+extra) as f32 * 8.0 + 10.0;
            width = width.min(estimated.max(38.0));
        }
        let x = (screen[0] - width * 0.5).clamp(4.0, (view[0] - width - 4.0).max(4.0));
        // Alternate above/below a node when labels are tall, so neighbouring
        // readable labels do not stack on each other.
        let prefer_above = (category_level && node.kind == NodeKind::Memory && i % 2 == 1)
            || (is_overview_root && screen[1] < view[1] * 0.40);
        let gap = if compact { 4.0 } else { 8.0 };
        let below = screen[1] + radius + gap;
        let line_height = (style.size * LINE_HEIGHT_EM).ceil();
        let above = screen[1] - radius - gap - lines as f32 * line_height;
        let candidates = if prefer_above { [above, below] } else { [below, above] };
        let height = line_height * lines as f32;
        let side_y = screen[1] - height * 0.5;
        let alternatives = if is_overview_root || category_level || node.kind==NodeKind::Topic { 2 } else { 0 };
        let rect = candidates.into_iter().map(|y| [x, y, width, height])
            .chain([[screen[0]+radius+gap,side_y,width,height],
                    [screen[0]-radius-gap-width,side_y,width,height]])
            .chain((1..=alternatives).flat_map(|step|
                [[x,below+step as f32*18.0,width,height],[x,above-step as f32*18.0,width,height]]))
            .find(|rect| placed.fits(*rect, view, if compact { 0.5 } else { 2.0 }));
        let Some([x,y,_,_]) = rect else { continue };
        hover_labeled |= engine.hover.as_deref() == Some(&node.id);
        let cap = if category_level && node.kind == NodeKind::Memory { 160 } else { 40 };
        let name = if node.kind==NodeKind::Topic && node.id.starts_with("folder:") {
            format!("{} · {}", node.label, s.brain_ui.captions.folder_count(&node.id, node.weight))
        } else if category_level && node.kind==NodeKind::Memory && node.status=="review" {
            format!("In review · {}", node.label)
        } else { graph_label(&node.label, node.kind) };
        let label = if name.chars().count() > cap { name.chars().take(cap - 1).collect::<String>() + "…" } else { name.to_string() };
        placed.reserve([x, y, width, height]);
        layer = layer.child(
            el().key(format!("label-{}", node.id)).absolute(x, y).w(width).center()
                .child(text(label).font(style).color(if node.kind==NodeKind::Topic && node.id.starts_with("folder:") { ink().alpha(opacity) } else { ink_for(node.kind, opacity) }).max_lines(lines).truncate()
                    .px(3.0).radius(4.0).fill(base().alpha(0.82))),
        );
    }
    (layer.child(bubbles), hover_labeled)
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

fn portrait(s: &State, id: &str, size: f32) -> Option<El> {
    if !s.brain_ui.view.display.avatars { return None; }
    let pixels = s.brain_ui.portraits.get(id)?;
    Some(el().size(size, size).radius(size * 0.5).clip_rounded(size * 0.5).pixels(pixels))
}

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
        let radius = engine.radius_at(i, camera.zoom);
        let at = camera.screen(node.pos);
        let side = (radius - 2.0) * 2.0;
        if let Some(face) = portrait(s, &node.id, side) {
            layer = layer.child(face.key(format!("portrait-{}", node.id))
                .absolute(at[0] - side * 0.5, at[1] - side * 0.5)
                .opacity(alpha).transition(crate::page_transition(s.brain_ui.reduced_motion || s.brain_ui.system_reduced_motion || s.brain_ui.paused)));
            continue;
        }
        // Keep the picture clickable at overview zoom. Only text needs a larger disc.
        if radius < 11.0 { continue; }
        let Some(initial) = display_name(&node.label, node.kind).chars().next().map(|c| c.to_uppercase().to_string()) else { continue };
        let size = monogram_size(radius);
        let is_ai = node.kind == NodeKind::SelfNode;
        let width = if is_ai { radius * 1.48 } else { monogram_width(size) };
        let height = if is_ai { width } else { size * LINE_HEIGHT_EM };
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
                .child(if is_ai { icon(&crate::ICON_KIKU, width).color(panel().alpha(alpha)) }
                    else { text(initial).font(TextStyle::new(size, 600.0)).color(ink().alpha(alpha)) }),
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
        NodeKind::Memory => (0.96, 1.0),
    };
    oklcha(l, 0.0, 0.0, (a * alpha).clamp(0.0, 1.0))
}

// -- overlays ---------------------------------------------------------------

fn hover_tip(s: &State, view: [f32; 2], hover_labeled: bool) -> El {
    // Keep an identity reachable when no permanent label fits next to it.
    let Some(id) = &s.brain_ui.view.hover else { return zero() };
    let Some(node) = s.brain_ui.view.node(id) else { return zero() };
    if s.brain_ui.memory_focus.is_some()
        || (matches!(node.kind, NodeKind::SelfNode | NodeKind::Person)
            && (hover_labeled || s.brain_ui.level != FocusLevel::Overview))
    { return zero(); }
    let camera = s.brain_ui.view.camera_at(view);
    let at = camera.screen(node.pos);
    let w = 250.0f32.min(view[0] - 16.0);
    let x = (at[0] + 14.0).clamp(4.0, (view[0] - w - 4.0).max(4.0));
    let y = (at[1] - 8.0).clamp(4.0, (view[1] - 70.0).max(4.0));
    col().absolute(x, y).w(w).padding(8.0).radius(8.0).gap(2.0)
        .fill(oklch(0.15, 0.0, 0.0))
        .gradient(card_top(), card_bottom())
        .border(1.0, line())
        .shadow(10.0, 26.0, oklcha(0.0, 0.0, 0.0, 0.55))
        .child(text(node.label.clone()).font(type_::LABEL).color(ink()).w_full().max_lines(2).truncate())
        .child(text(format!("{} · {} links", if node.status == "review" { "In review" } else { node.kind.label() }, node.degree)).font(micro()).color(dim()).w_full().max_lines(1).truncate())
}

fn hint_line(s: &State, view: [f32; 2]) -> El {
    if s.brain_ui.captions.visible() || s.brain_ui.view.nodes.len() <= 1 || view[0] < 620.0 || s.brain_ui.drawer { return zero(); }
    let hint = if s.brain_ui.level == FocusLevel::Overview {
        "Select a person, folder or link   ·   Drag to pan   ·   Scroll to zoom"
    } else { "Open a folder or memory   ·   Esc to go back" };
    el().absolute(20.0, view[1] - 44.0).h(22.0).center()
        .child(text(hint).font(micro()).color(dim()))
}

fn zoom_controls(s: &State, view: [f32; 2]) -> El {
    let lift = if s.brain_ui.drawer { drawer_height(view) + 8.0 } else { 0.0 };
    let zoom = s.brain_ui.view.camera_at(view).zoom;
    let button = |label: &'static str, factor: f32| {
        pressable(el().size(30.0, 30.0).radius(7.0).center().label(label)
            .on_press(move |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.zoom_toward(factor, [view[0] * 0.5, view[1] * 0.5], view);
            })
            .child(text(label).font(TextStyle::new(17.0, 500.0)).color(ink())))
    };
    row().absolute((view[0] - 215.0).max(4.0), (view[1] - 55.0 - lift).max(4.0))
        .center().gap(2.0).padding(4.0).radius(11.0).fill(panel()).border(1.0, rim())
        .shadow(4.0, 14.0, base().alpha(0.5))
        .child(button("−", 0.8))
        .child(el().key("zoom-scrub").size(48.0, 30.0).radius(7.0).center()
            .hover_fill(raised()).cursor(rune::Cursor::ResizeEw).help("Drag to zoom · Double-click for 100%")
            .on_double_press(|st: &mut State| {
                let view = st.brain_ui.canvas;
                let camera = st.brain_ui.view.camera_edit(view);
                camera.zoom_at(1.0 / camera.zoom, [view[0] * 0.5, view[1] * 0.5]);
            })
            .on_drag(|st: &mut State, d: &mut Drag, _: &mut Tx| {
                let view = st.brain_ui.canvas;
                let graph = &mut st.brain_ui.view;
                match d.phase {
                    Phase::Down => {
                        st.brain_ui.link = None;
                        d.data = graph.camera_at(view).zoom;
                    }
                    Phase::Move => {
                        let camera = graph.camera_edit(view);
                        let target = d.data * 2.0_f32.powf(d.dx / 110.0);
                        camera.zoom_at(target / camera.zoom, [view[0] * 0.5, view[1] * 0.5]);
                    }
                    Phase::Up => {}
                }
            })
            .child(text(format!("{:.0}%", zoom * 100.0)).font(type_::LABEL).color(ink())))
        .child(button("+", 1.25))
        .child(el().size(1.0, 18.0).fill(line()))
        .child(tool_button(s, &ICON_FIT, "Fit graph", false, |st| st.brain_ui.view.fit(st.brain_ui.canvas)))
        .child(tool_button(s, &ICON_TARGET, "Center AI", false, |st| st.brain_ui.view.center_self(st.brain_ui.canvas)))
}

fn empty_state(s: &State, view: [f32; 2]) -> El {
    let offline = matches!(live_state(s), LiveState::Offline | LiveState::Reconnecting);
    let (title, detail) = if offline {
        ("Brain offline", "Start Kiku to reconnect automatically.")
    } else if s.brain_ui.view.nodes.is_empty() {
        ("Connecting to Brain", "Waiting for the local memory service.")
    } else {
        ("No memories yet", "New memories will appear here as they are stored.")
    };
    let w = (view[0] - 16.0).clamp(120.0, 320.0);
    let has_node = !s.brain_ui.view.nodes.is_empty();
    let top = view[1] * 0.5 + if has_node { 78.0 } else { -54.0 };
    col().absolute((view[0] - w) * 0.5, top.min(view[1] - 110.0).max(4.0)).w(w).center().gap(7.0)
        .child(if has_node { zero() } else { icon(&crate::ICON_BRAIN, 46.0).color(s.tint.accent()) })
        .child(text(title).font(TextStyle::new(17.0, 600.0)).color(ink()))
        .child(text(detail).font(type_::LABEL).color(muted()))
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
    if let FocusLevel::Folder(_, path) = &s.brain_ui.level {
        let target = person_id.clone();
        crumbs = crumbs.child(crumb(&person_label,true,move |st| open_person(st,&target)));
        for (i,key) in path.iter().enumerate() {
            let Some(folder) = s.brain_ui.view.node(key) else { continue; };
            let target = key.clone();
            crumbs = crumbs.child(text("/").font(micro()).color(dim()))
                .child(crumb(&folder.label,i+1<path.len(),move |st| open_folder(st,&target)));
        }
    } else if let Some(category) = s.brain_ui.level.category() {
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
        .on_press(|st: &mut State| pop_level(st))
        .child(icon(&ICON_CHEVRON_LEFT, 10.0).color(muted()))
        .child(text("Back").font(micro()).color(muted())));
    let mut layer = el().absolute(0.0, 0.0).w_full().h_full();
    layer = layer.child(el().absolute(8.0, 8.0).w((view[0] - 16.0).max(60.0))
        .child(row().w_full().center_y().gap(6.0)
            .child(back)
            .child(el().h(22.0).grow(1.0).min_w(0.0).px(6.0).radius(6.0).center_y().scroll_x()
                .fill(oklcha(0.0, 0.0, 0.0, 0.5)).border(1.0, line())
                .child(crumbs))));
    if matches!(s.brain_ui.level, FocusLevel::Person(_) | FocusLevel::Folder(..)) {
        let mut categories = child_folders(s,s.brain_ui.level.anchor().unwrap_or_default());
        if categories.is_empty() && matches!(s.brain_ui.level,FocusLevel::Person(_)) {
            categories = person_categories(s,&person_id).into_iter()
                .map(|(key,count)| { let label=category_label(&key); (key,label,count) }).collect();
        }
        if !categories.is_empty() {
            let mut strip = row().gap(4.0).h(22.0);
            for (kind, label, count) in categories {
                let key = kind.clone();
                strip = strip.child(pressable(el().key(format!("cat-{kind}")).h(22.0).px(7.0).radius(5.0).center().gap(5.0)
                    .fill(oklcha(0.0, 0.0, 0.0, 0.5)).border(1.0, line())
                    .hover_fill(oklcha(0.98, 0.0, 0.0, 0.06))
                    .on_press(move |st: &mut State| if key.starts_with("folder:") { open_folder(st,&key) } else { open_category(st,&key) })
                    .child(text(label).font(micro()).color(muted()))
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
    let Some(id) = &s.brain_ui.memory_focus else { return zero().key("memory-empty") };
    let Some(node) = s.brain_ui.view.node(id) else { return zero() };
    let detail = if s.brain_ui.detail_for == *id { s.brain_ui.detail.as_ref().map(|d| &d["memory"]).filter(|v| v.is_object()) } else { None };
    let content = detail.map(|m| text_of(m, &["content", "value", "text", "summary"]))
        .filter(|t| !t.is_empty()).unwrap_or_else(|| node.label.clone());
    let camera = s.brain_ui.view.camera_at(view);
    let at = camera.screen(node.pos);
    let radius = s.brain_ui.view.node_index(id).map(|i| s.brain_ui.view.screen_radius(i, view)).unwrap_or(8.0);
    let width = 260.0f32.min((view[0] - 16.0).max(80.0));
    let x = (at[0] - width * 0.5).clamp(4.0, (view[0] - width - 4.0).max(4.0));
    let pending = node.status=="review";
    let height = if pending { 138. } else { 100. };
    let y = (at[1] + radius + 8.0).clamp(4.0, (view[1] - height).max(4.0));
    let mut popup=col().gap(6.).key("memory-inline").absolute(x,y).w(width).padding(10.0).radius(9.0).fill(panel()).border(1.0, rim())
        .child(text(content).font(type_::BODY).color(ink()).w_full().max_lines(4).truncate());
    if pending {
        let target=id.clone();
        popup=popup.child(chip(s, "Review suggestion", true, move |st| select_node(st,&target)));
    }
    popup
}

// ---------------------------------------------------------------------------
// Context menu
// ---------------------------------------------------------------------------

fn context_menu(s: &State, view: [f32; 2]) -> El {
    let Some(ctx) = &s.brain_ui.context else { return zero() };
    let node = ctx.node.clone();
    let picture = node.as_deref().filter(|id| can_change_portrait(s, id));
    let custom = picture.is_some_and(|id| s.brain_ui.portraits.custom(id));
    let rows = if node.is_none() { 4 } else { 7 + usize::from(picture.is_some()) + usize::from(custom) };
    let compact = view[1] < 250.0;
    let padding = if compact { 3.0 } else { 4.0 };
    let margin = if compact { 1.0 } else { 3.0 };
    let separators = usize::from(node.is_some()) + usize::from(picture.is_some());
    let height = 2.0 + padding * 2.0 + rows as f32 * 24.0 + separators as f32 * (1.0 + margin * 2.0);
    let w = CONTEXT_W.min((view[0] - 8.0).max(1.0));
    let h = height.min((view[1] - 8.0).max(1.0));
    let x = ctx.at[0].clamp(4.0, (view[0] - w - 4.0).max(4.0));
    let y = ctx.at[1].clamp(4.0, (view[1] - h - 4.0).max(4.0));
    let mut menu = col().w_full().padding(padding);
    if let Some(id) = picture {
        let key = id.to_owned();
        menu = menu.child(pressable(el().key("Change picture").w_full().h(24.0).px(8.0).radius(5.0).center_y()
            .on_press_tx(move |st: &mut State, tx: &mut Tx| pick_portrait(st, &key, tx))
            .child(text("Change picture…").font(type_::LABEL).color(ink()))));
        if custom {
            let key = id.to_owned();
            menu = menu.child(pressable(el().key("Use Discord").w_full().h(24.0).px(8.0).radius(5.0).center_y()
                .on_press_tx(move |st: &mut State, tx: &mut Tx| {
                    st.brain_ui.context = None;
                    crate::portraits::choose(st, &key, None, tx);
                })
                .child(text("Use Discord").font(micro()).color(muted()))));
        }
        menu = menu.child(el().w_full().h(1.0).fill(line()).my(margin));
    }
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
            .child(el().w_full().h(1.0).fill(line()).my(margin))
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
    col().key("node-context").absolute(x,y).w(w).h(h).radius(8.0)
        .transition(crate::controls::popover(idle_enabled(s, s.brain_ui.system_reduced_motion)))
        .fill(oklch(0.15, 0.0, 0.0)).gradient(card_top(), card_bottom())
        .border(1.0, line()).shadow(12.0, 30.0, oklcha(0.0, 0.0, 0.0, 0.6))
        .clip_rounded(8.0)
        .child(crate::panel_surface(s, 8.0, "brain-menu-surface"))
        .child(col().w_full().h_full().scroll(ScrollSpec::default()).child(menu))
}

fn menu_item(label: &str, enabled: bool, press: impl Fn(&mut State) + 'static) -> El {
    let mut item = el().key(label).w_full().h(24.0).px(8.0).radius(5.0).center_y()
        .hover_fill(oklcha(0.98, 0.0, 0.0, 0.06));
    if enabled {
        item = pressable(item.on_press(move |st: &mut State| { st.brain_ui.context = None; press(st); })).press_scale(0.985);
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

fn panel_shell(s: &State, view: [f32; 2], title: &'static str, body: El) -> El {
    let w = (view[0] - 16.0).clamp(220.0, 348.0);
    let h = (view[1] - 24.0).clamp(120.0, 335.0);
    col().key("brain-panel").transition(crate::page_transition(s.brain_ui.system_reduced_motion || s.brain_ui.reduced_motion))
        .absolute((view[0] - w - 8.0).max(8.0), 8.0).w(w).h(h)
        .radius(10.0)
        .fill(oklch(0.145, 0.0, 0.0))
        .gradient(card_top(), card_bottom())
        .border(1.0, line())
        .shadow(14.0, 34.0, oklcha(0.0, 0.0, 0.0, 0.6))
        .clip_rounded(10.0)
        .child(crate::panel_surface(s, 10.0, "brain-panel-surface"))
        .child(row().w_full().h(38.0).px(12.0).center().gap(6.0)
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
    let mut tab_row = row().w_full().gap(3.0).flex_wrap();
    for (i, label) in tabs.iter().enumerate() {
        let active = s.brain_ui.panel_tab == i;
        tab_row = tab_row.child(crate::controls::compact(s, label, active, el().h(24.0).px(6.0).radius(6.0).center()
            .on_press(move |st: &mut State| st.brain_ui.panel_tab = i)
            .child(text(*label).font(micro()).color(if active { base() } else { ink() }))));
    }
    let body = match s.brain_ui.panel_tab {
        0 => layout_tab(s),
        1 => display_tab(s),
        2 => physics_tab(s),
        3 => live_tab(s),
        _ => animation_tab(s),
    };
    panel_shell(s, view, "GRAPH CONTROLS", col().w_full().gap(8.0).child(tab_row)
        .child(body.key(format!("graph-controls-{}", s.brain_ui.panel_tab))
            .transition(crate::page_transition(!idle_enabled(s, s.brain_ui.system_reduced_motion)))))
}

fn layout_tab(s: &State) -> El {
    let modes = [
        (LayoutMode::Branches, "Branches"),
        (LayoutMode::Organic, "Organic"),
        (LayoutMode::Character, "Character"),
        (LayoutMode::Radial, "Radial"),
        (LayoutMode::Clustered, "Clustered"),
        (LayoutMode::Hierarchy, "Hierarchy"),
    ];
    let mut chips = col().w_full().gap(4.0);
    for chunk in modes.chunks(2) {
        let mut line = row().w_full().gap(4.0).flex_wrap();
        for (mode, label) in chunk {
            let active = s.brain_ui.view.layout == *mode;
            let mode = *mode;
            line = line.child(chip(s, label, active, move |st: &mut State| {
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
            .child(chip(s, "Replay", false, |st: &mut State| st.brain_ui.view.settle_now()))
            .child(chip(s, "Resume", false, |st: &mut State| st.brain_ui.view.reheat(1.0))))
        .child(section_label("CAMERA"))
        .child(row().w_full().gap(4.0)
            .child(chip(s, "Fit", false, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.fit(view);
            }))
            .child(chip(s, "Center", false, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.center_self(view);
            }))
            .child(chip(s, "Reset", false, |st: &mut State| {
                let view = st.brain_ui.canvas;
                st.brain_ui.view.reset_camera(view);
            })))
}

fn display_tab(s: &State) -> El {
    let d = &s.brain_ui.view.display;
    col().w_full().gap(6.0)
        .child(slider("Node size", d.node_scale, 0.5, 1.8, |st, v| st.brain_ui.view.display.node_scale = v))
        .child(slider("Edge thickness", d.edge_width, 0.4, 2.4, |st, v| st.brain_ui.view.display.edge_width = v))
        .child(toggle(s, "Labels", d.labels, |st| st.brain_ui.view.display.labels = !st.brain_ui.view.display.labels))
        .child(toggle(s, "Profile pictures and AI mark", d.avatars, |st| st.brain_ui.view.display.avatars = !st.brain_ui.view.display.avatars))
        .child(toggle(s, "Grid", d.grid, |st| st.brain_ui.view.display.grid = !st.brain_ui.view.display.grid))
        .child(toggle(s, "Relationships", d.relationships, |st| st.brain_ui.view.display.relationships = !st.brain_ui.view.display.relationships))
        .child(toggle(s, "Orphan nodes", d.orphans, |st| st.brain_ui.view.display.orphans = !st.brain_ui.view.display.orphans))
}

fn physics_tab(s: &State) -> El {
    let p = &s.brain_ui.view.physics;
    col().w_full().gap(6.0)
        .child(toggle(s, "Simulation", p.enabled, |st| st.brain_ui.view.physics.enabled = !st.brain_ui.view.physics.enabled))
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
        .child(toggle(s, "Pause visualization", ui.paused, |st| {
            st.brain_ui.paused = !st.brain_ui.paused;
            if st.brain_ui.paused {
                st.brain_ui.view.halt();
            } else {
                st.brain_ui.view.reheat(0.5);
            }
        }))
        .child(toggle(s, "Animate new nodes", ui.animate_new, |st| st.brain_ui.animate_new = !st.brain_ui.animate_new))
        .child(toggle(s, "Animate new edges", ui.animate_edges, |st| st.brain_ui.animate_edges = !st.brain_ui.animate_edges))
        .child(toggle(s, "Highlight retrieval", ui.highlight_retrieval, |st| st.brain_ui.highlight_retrieval = !st.brain_ui.highlight_retrieval))
        .child(toggle(s, "Follow selected", ui.follow_selected, |st| st.brain_ui.follow_selected = !st.brain_ui.follow_selected))
        .child(toggle(s, "Follow new memories", ui.follow_new, |st| st.brain_ui.follow_new = !st.brain_ui.follow_new))
        .child(text("Pausing stops only this visualization - never the AI's memory.").font(micro()).color(dim()).w_full())
}

fn animation_tab(s: &State) -> El {
    let ui = &s.brain_ui;
    let mut fps = row().w_full().gap(4.0);
    for (limit, label) in [(60u32, "60 fps"), (30, "30 fps"), (0, "Unlimited")] {
        let active = ui.fps_limit == limit;
        fps = fps.child(chip(s, label, active, move |st: &mut State| st.brain_ui.fps_limit = limit));
    }
    col().w_full().gap(6.0)
        .child(slider("Animation speed", ui.speed, 0.3, 2.0, |st, v| st.brain_ui.speed = v))
        .child(slider("Motion intensity", ui.intensity, 0.0, 1.6, |st, v| st.brain_ui.intensity = v))
        .child(toggle(s, "Connection glints", ui.connection_glints, |st| st.brain_ui.connection_glints = !st.brain_ui.connection_glints))
        .child(toggle(s, "Reduced motion", ui.reduced_motion, |st| {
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
        let mut line = row().w_full().gap(4.0).flex_wrap();
        for (kind, count) in chunk {
            let on = engine.filter.kind_on(*kind);
            let kind = *kind;
            line = line.child(chip(s, &format!("{} {}", kind.label(), count), on, move |st: &mut State| {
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
        let mut line = row().w_full().gap(4.0).flex_wrap();
        for (kind, count) in chunk {
            let on = engine.filter.edge_on(kind);
            let key = kind.clone();
            line = line.child(chip(s, &format!("{} {}", kind, count), on, move |st: &mut State| {
                let hidden = &mut st.brain_ui.view.filter.hidden_edges;
                if !hidden.remove(&key) { hidden.insert(key.clone()); }
            }));
        }
        edge_chips = edge_chips.child(line);
    }
    let mut dates = row().w_full().gap(4.0).flex_wrap();
    let now = now_ms();
    for (label, window) in [("All", 0u64), ("24 h", 24 * 3600 * 1000), ("7 d", 7 * 24 * 3600 * 1000), ("30 d", 30 * 24 * 3600 * 1000)] {
        let active = match (engine.filter.since, window) {
            (None, 0) => true,
            (Some(since), w) if w > 0 => now.saturating_sub(since).abs_diff(w) < 3600 * 1000,
            _ => false,
        };
        dates = dates.child(chip(s, label, active, move |st: &mut State| {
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
            .child(chip(s, "Reset filters", false, |st: &mut State| {
                st.brain_ui.view.filter = graph::Filter::default();
                st.brain_ui.search = TextEdit::new("");
            }))
            .child(chip(s, "Clear search", false, |st: &mut State| {
                st.brain_ui.view.filter.text.clear();
                st.brain_ui.search = TextEdit::new("");
            }))
            .child(chip(s, "Resync", false, |st: &mut State| {
                st.brain.request_resync();
                st.brain_ui.force_snapshot = true;
            }))))
}

// -- small controls ---------------------------------------------------------

fn section_label(label: &str) -> El {
    text(label).font(micro()).color(dim()).w_full()
}

fn chip(s: &State, label: &str, active: bool, press: impl Fn(&mut State) + 'static) -> El {
    crate::controls::compact(s, label, active, el().h(24.0).px(8.0).radius(6.0).center()
        .on_press(press)
        .child(text(label.to_string()).font(micro()).color(if active { base() } else { muted() })))
}

fn toggle(s: &State, label: &str, on: bool, press: impl Fn(&mut State) + 'static) -> El {
    row().w_full().h(22.0).center()
        .child(text(label.to_string()).font(micro()).color(if on { muted() } else { dim() }))
        .child(el().grow(1.0))
        .child(crate::controls::compact(s, label, on,
            el().role("switch").label(label.to_owned()).checked(on)
                .w(30.0).h(17.0).radius(9.0).on_press(press)
                .child(el().absolute(2.0, 2.0).offset(if on { 13.0 } else { 0.0 }, 0.0)
                    .offset_motion(rune::tok::motion::SNAPPY)
                    .size(13.0, 13.0).radius(7.0).fill(if on { base() } else { muted() }))))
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

fn inspector_dock(s: &State, width: f32, idle: bool) -> El {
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
        .child(el().w(width).h_full().min_h(0.0).child(inspector_panel(s, idle)))
}

fn inspector_panel(s: &State, idle: bool) -> El {
    let selected = s.brain_ui.view.selected.as_ref().and_then(|id| s.brain_ui.view.node(id));
    let (title, kind_line) = match selected {
        Some(node) => (node.label.clone(), format!("{} · {}", node.kind.label(), node.id)),
        None => ("Inspector".to_string(), "Network overview".to_string()),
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
    let mut tab_row = row().w_full().px(12.0).py(7.0).gap(3.0).flex_wrap();
    for (i, label) in tabs.iter().enumerate() {
        let active = i == tab;
        tab_row = tab_row.child(crate::controls::compact(s, label, active, el().h(24.0).px(6.0).radius(6.0).center()
            .on_press(move |st: &mut State| st.brain_ui.inspector_tab = i)
            .child(text(*label).font(micro()).color(if active { base() } else { ink() }))));
    }
    col().w_full().h_full().min_h(0.0)
        .fill(panel()).border(1.0, line())
        .child(crate::surface(s, crate::Surface::Inspector, idle, "inspector-texture"))
        .child(row().w_full().px(16.0).py(14.0).center_y().gap(6.0)
            .child(selected.and_then(|n| portrait(s, &n.id, 42.0)
                .map(|face| portrait_shortcut(s, &n.id, face.key("inspector-picture")))).unwrap_or_else(zero))
            .child(col().gap(3.0).grow(1.0).min_w(0.0)
                .child(text(title).font(TextStyle::new(16.0, 620.0)).color(ink()).w_full().max_lines(1).truncate())
                .child(text(kind_line).font(type_::LABEL).color(dim()).w_full().max_lines(1).truncate()))
            .child(pressable(el().key("inspector-close").size(20.0, 20.0).radius(5.0).center()
                .on_press(|st: &mut State| st.brain_ui.inspector_open = false)
                .child(icon(&ICON_CLOSE, 11.0).color(muted())))))
        .child(el().w_full().h(1.0).fill(line()))
        .child(if selected.is_some() { tab_row } else { zero() })
        .child(col().key(format!("inspector-scroll-{}", s.brain_ui.inspector_for)).w_full().grow(1.0).min_h(0.0)
            .scroll(ScrollSpec::default()).padding(16.0).gap(10.0)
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

fn can_change_portrait(s: &State, id: &str) -> bool {
    !s.brain_ui.dev && crate::portraits::discord_id(id).is_some()
        && s.brain_ui.view.node(id).is_some_and(|n| n.kind == NodeKind::Person)
}

fn pick_portrait(st: &mut State, id: &str, tx: &mut Tx) {
    st.brain_ui.context = None;
    if !can_change_portrait(st, id) { return; }
    let key = id.to_owned();
    let all = [crate::portraits::IMAGES, crate::portraits::VIDEOS].concat();
    let options = rune::FileDialogOptions {
        title: "Choose picture or first frame of a video".into(), ..Default::default()
    }.filter("Pictures and videos", &all)
        .filter("Pictures", crate::portraits::IMAGES)
        .filter("Videos (first frame)", crate::portraits::VIDEOS).add_to_recent(false);
    tx.open_file(options, move |st: &mut State, result, tx| match result {
        Ok(Some(file)) => crate::portraits::choose(st, &key, Some(file), tx),
        Ok(None) => (),
        Err(_) => st.brain_ui.notice = "Could not open the media picker.".into(),
    });
}

fn portrait_shortcut(s: &State, id: &str, item: El) -> El {
    if !can_change_portrait(s, id) { return item; }
    let key = id.to_owned();
    item.on_secondary_press_local(move |st: &mut State, _, tx: &mut Tx| pick_portrait(st, &key, tx))
        .help("Right-click to change picture")
}

fn portrait_controls(s: &State, id: &str) -> El {
    let custom = s.brain_ui.portraits.custom(id);
    let key = id.to_owned();
    let mut buttons = row().w_full().gap(6.0).flex_wrap()
        .child(pressable(el().key("change-portrait").h(29.0).px(10.0).center().radius(7.0).fill(raised())
            .on_press_tx(move |st: &mut State, tx: &mut Tx| pick_portrait(st, &key, tx))
            .child(text("Choose picture").font(type_::LABEL).color(ink()))));
    if custom {
        let key = id.to_owned();
        buttons = buttons.child(pressable(el().key("reset-portrait").h(29.0).px(10.0).center().radius(7.0).border(1.0, line())
            .on_press_tx(move |st: &mut State, tx: &mut Tx| crate::portraits::choose(st, &key, None, tx))
            .child(text("Use Discord").font(type_::LABEL).color(ink()))));
    }
    col().w_full().gap(6.0)
        .child(section_label(if custom { "LOCAL PICTURE" } else { "DISCORD PICTURE" }))
        .child(buttons)
        .child(text("Saved on this PC. GIFs and videos use the first frame.").font(micro()).color(dim()).w_full())
}

pub(super) fn preview_vocabulary(s:&mut State) {
    use serde_json::json;
    s.brain_ui.dev=true;
    s.brain_ui.origin="demo";
    s.identity_name="Kiku".into();
    s.tab=crate::Tab::Brain;
    s.brain.apply_snapshot(&json!({"revision":14,"nodes":[
        {"id":"self","kind":"self","label":"Kiku"},
        {"id":"person:Alex","kind":"person","label":"Alex"},
        {"id":"folder:vocab","kind":"topic","subtype":"folder","label":"Vocabulary","weight":2},
        {"id":"folder:slang","kind":"topic","subtype":"subfolder","label":"Slang","weight":2},
        {"id":"memory:1","kind":"memory","label":"Waffel = Feierabend","status":"review"},
        {"id":"memory:2","kind":"memory","label":"Schere = mein Fehler","status":"active"},
        {"id":"folder:communication","kind":"topic","subtype":"folder","label":"Communication","weight":1},
        {"id":"folder:jokes","kind":"topic","subtype":"subfolder","label":"Inside jokes","weight":1},
        {"id":"memory:3","kind":"memory","label":"Gurkenzeit = die lange Ladepause","status":"review"}],
        "edges":[{"from":"self","to":"person:Alex","kind":"self-person"},
        {"from":"self","to":"folder:vocab","kind":"has_folder"},
        {"from":"folder:vocab","to":"folder:slang","kind":"has_folder"},
        {"from":"folder:slang","to":"memory:1","kind":"folder_memory"},
        {"from":"folder:slang","to":"memory:2","kind":"folder_memory"},
        {"from":"person:Alex","to":"folder:communication","kind":"has_folder"},
        {"from":"folder:communication","to":"folder:jokes","kind":"has_folder"},
        {"from":"folder:jokes","to":"memory:3","kind":"folder_memory"}]}));
    s.brain.set_self("Kiku");
    s.brain_ui.view.sync(&s.brain.graph().data());
    s.brain_ui.portraits.demo();
    select_node(s,"memory:1");
    s.brain_ui.detail_for="memory:1".into();
    s.brain_ui.detail=Some(json!({"memory":{"id":1,"predicate":"slang","kind":"communication","subject":"Alex","status":"review","value":"Waffel = Feierabend"},
       "evidence":[{"speaker":"Alex","quote":"Nee, bei uns bedeutet Waffel einfach Feierabend."}]}));
}

fn approve_suggestion(st:&mut State, id:i64) {
    if st.offline || st.brain_ui.dev || st.brain_ui.detail_for!=format!("memory:{id}") ||
        st.brain_ui.view.selected.as_deref()!=Some(&st.brain_ui.detail_for) { return; }
    let mut request=serde_json::json!({"id":id});
    if let Ok(scope)=std::env::var("HARU_BRAIN_SCOPE") {
        if !scope.is_empty(){ request["scope"]=scope.into(); }
    }
    match crate::bridge::post("/api/brain/service/approve",&request) {
        Ok(v) if v["ok"]==true => {
            st.brain_ui.detail=None;
            st.brain_ui.detail_for.clear();
            st.brain_ui.detail_error.clear();
            st.brain_ui.force_snapshot=true;
            st.brain.request_resync();
        }
        _ => st.brain_ui.detail_error="Could not approve. Reopen this suggestion and try again.".into(),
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
    if node.status == "review" || node.kind == NodeKind::Candidate {
        body = body.child(text("In review").font(type_::LABEL).color(review_color(s)));
    }
    if node.pinned { body = body.child(section_label("PINNED")); }
    if !s.brain_ui.detail_error.is_empty() {
        body = body.child(text(s.brain_ui.detail_error.clone()).font(micro()).color(dim()).w_full().max_lines(2).truncate());
    }
    match node.kind {
        NodeKind::Person => {
            if can_change_portrait(s, id) {
                body = body.child(portrait_controls(s, id));
            }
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
                if let Some(meaning)=match memory["predicate"].as_str(){
                    Some("slang")=>Some("Vocabulary · Slang"),
                    Some("inside_joke")=>Some("Communication · Inside jokes"),
                    _=>None,
                } {
                    body=body.child(kv("Folder",meaning.to_string()));
                }
                if let Some(source)=detail.as_ref().and_then(|d| d["evidence"].as_array()).and_then(|rows|rows.first()) {
                    if let Some(quote)=source["quote"].as_str().filter(|q|!q.is_empty()) {
                        body=body.child(section_label("SOURCE"))
                            .child(text(quote.to_owned()).font(type_::BODY).color(muted()).w_full().wrap_anywhere());
                        if let Some(n)=memory["id"].as_i64().filter(|n| *n>0 && *id==format!("memory:{n}") &&
                            s.brain_ui.detail_for==*id && memory["status"]=="review" && node.status=="review" &&
                            source["speaker"].as_str().is_some() && source["speaker"]==memory["subject"]) {
                            body=body.child(text("Use in replies for authorized listeners.")
                                .font(micro()).color(muted()).w_full().wrap_anywhere())
                                .child(chip(s,"Approve memory",true,move |st|approve_suggestion(st,n)).key("brain-approve-memory"));
                        }
                    }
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
    let ui = &s.brain_ui;
    let engine = &ui.view;
    let mut people: Vec<_> = engine.nodes.iter().filter(|n| n.kind == NodeKind::Person).collect();
    people.sort_by_key(|n| &n.label);
    let memories = engine.nodes.iter().filter(|n| n.kind == NodeKind::Memory).count();
    let review = engine.nodes.iter().filter(|n| n.kind == NodeKind::Candidate || n.status == "review").count();
    let mut stats = row().w_full().gap(8.0);
    for (name, count) in [("People", people.len()), ("Memories", memories), ("Review", review)] {
        stats = stats.child(col().grow(1.0).gap(4.0)
            .child(text(count.to_string()).font(TextStyle::new(22.0, 620.0)).color(ink()))
            .child(text(name).font(micro()).color(muted())));
    }
    let mut body = col().w_full().gap(14.0).child(stats)
        .child(el().h(1.0).w_full().fill(line()));
    if !people.is_empty() {
        let mut list = col().w_full().gap(4.0);
        for node in people.iter().take(40) {
            let id = node.id.clone();
            let label = display_name(&node.label, node.kind);
            let initial = label.chars().next().unwrap_or('?').to_uppercase().to_string();
            let [r, g, b] = owner_tint(s.tint.shader_rgb(), person_color(&id)).map(rune::color::srgb_decode);
            let color = rune::Color { r, g, b, a: 1.0 }.mix(ink(), 0.18);
            let face = portrait(s, &id, 32.0).unwrap_or_else(|| el().size(32.0, 32.0).radius(16.0).center()
                .fill(color.alpha(0.12)).border(1.0, color.alpha(0.4))
                .child(text(initial).font(type_::LABEL).color(color)));
            let hover_id = id.clone();
            list = list.child(portrait_shortcut(s, &node.id, pressable(row().key(format!("browse-{id}")).w_full().h(44.0).px(6.0).gap(10.0).center_y().radius(8.0)
                .fill(if engine.hover.as_deref() == Some(id.as_str()) { s.tint.accent().alpha(0.10) } else { base().alpha(0.0) })
                .on_hover_change(move |st: &mut State, inside: bool, _: &mut Tx| {
                    let hover = &mut st.brain_ui.view.hover;
                    if inside { *hover = Some(hover_id.clone()); }
                    else if hover.as_deref() == Some(&hover_id) { *hover = None; }
                })
                .on_press(move |st: &mut State| open_person(st, &id))
                .child(face)
                .child(text(label.to_string()).font(type_::BODY).color(ink()).min_w(0.0).grow(1.0).max_lines(1).truncate())
                .child(text(format!("{} links", node.degree)).font(micro()).color(dim())))));
        }
        let heading = if people.len() > 40 { "PEOPLE  ·  FIRST 40" } else { "PEOPLE" };
        body = body.child(col().key("inspector-people").w_full().gap(14.0)
            .child(section_label(heading)).child(list).child(el().h(1.0).w_full().fill(line())));
    }
    body.child(section_label("GRAPH"))
        .child(kv("Source", if ui.dev { "Demo data".into() } else { live_state(s).label().into() }))
        .child(kv("Nodes", engine.nodes.len().to_string()))
        .child(kv("Links", engine.edges.len().to_string()))
        .child(kv("Revision", s.brain.graph().revision().to_string()))
        .child(kv("Snapshot", s.brain.snapshot_rev().to_string()))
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
    let ui = &s.brain_ui;
    let engine = &ui.view;
    let summary = match &ui.queue.label {
        Some(label) if compact => label.clone(),
        Some(label) => format!("{} nodes   ·   {label}", engine.nodes.len()),
        None => format!("{} nodes   ·   {} links", engine.nodes.len(), engine.edges.len()),
    };
    let review = engine.nodes.iter().filter(|n| n.status == "review" || n.kind == NodeKind::Candidate).count();
    let mut bar = row().w_full().h(ACTIVITY_H).px(if compact { 10.0 } else { 20.0 }).center_y().gap(10.0)
        .fill(panel())
        .child(crate::panel_surface(s, 0.0, "brain-activity-surface"))
        .child(icon(&crate::ICON_BRAIN, 16.0).color(s.tint.accent()))
        .child(text(summary).font(micro()).color(muted()));
    if !compact && review > 0 {
        bar = bar.child(el().size(8.0, 8.0).radius(4.0).border(1.6, review_color(s)))
            .child(text(format!("{review} in review")).font(micro()).color(muted()));
    }
    if compact && !ui.dev { bar = bar.child(text(live_state(s).label()).font(micro()).color(dim())); }
    bar.child(el().grow(1.0).min_w(0.0))
        .child(pressable(row().key("activity-toggle").h(26.0).px(8.0).radius(6.0).center().gap(7.0)
            .fill(if ui.drawer { raised() } else { panel() })
            .on_press(|st: &mut State| {
                st.brain_ui.link = None;
                st.brain_ui.drawer = !st.brain_ui.drawer;
                st.brain_ui.context = None;
                st.brain_ui.panel = None;
                st.brain_ui.inspector_open = false;
            })
            .child(icon(&crate::ICON_TEST_CENTER, 16.0).color(muted()))
            .child(text(format!("Activity  {}", s.brain.len())).font(type_::LABEL).color(muted()))
            .child(icon(if ui.drawer { &ICON_CHEVRON_DOWN } else { &ICON_CHEVRON_UP }, 13.0).color(dim()))))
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
    el().key("activity-drawer-layer").transition(crate::page_transition(s.brain_ui.system_reduced_motion || s.brain_ui.reduced_motion))
        .absolute(6.0, (view[1] - height - 6.0).max(6.0))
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
            .on_press(move |st: &mut State| { st.brain_ui.activity_filter = i; st.brain_ui.activity_rev = u64::MAX; })
            .child(text(*label).font(micro()).color(if active { base() } else { ink() }))));
    }
    let count = s.brain_ui.activity.len();
    col().key("activity-drawer").w_full().h_full().min_h(0.0)
        .radius(9.0)
        .clip_rounded(9.0)
        .border(1.0, line())
        .shadow(10.0, 28.0, oklcha(0.0, 0.0, 0.0, 0.55))
        .linear_gradient(std::f32::consts::PI, [(0.0, oklch(0.135, 0.0, 0.0)), (1.0, panel())])
        .child(crate::panel_surface(s, 9.0, "brain-drawer-surface"))
        .child(row().w_full().h(28.0).px(10.0).center().gap(8.0)
            .child(el().grow(1.0).min_w(0.0).scroll_x().child(chips))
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
    fn picture_action_opens_picker_in_small_canvas_for_discord_person_only() {
        let mut s = State::default();
        let key = "person:100000000000000001";
        s.brain_ui.view.sync(&graph::GraphData {
            revision: 1,
            nodes: vec![graph::NodeMeta::new(key, NodeKind::Person)],
            edges: vec![],
        });
        s.brain_ui.context = Some(ContextMenu { at: [359.0,237.0], node: Some(key.into()) });
        assert!(!can_change_portrait(&s,"self"));
        let scene = |st: &State, _: &mut Cx<State>| el().w_full().h_full().child(context_menu(st, [360.0,238.0]));
        let mut rt = rune::Runtime::new(s, scene, (360.0,238.0), rune::Env::new(true,1.0));
        rt.frame(0.0);
        let [x,y,w,h] = rt.presented("Change picture").unwrap().0;
        assert!(x > 0.0 && y > 0.0 && x+w <= 360.0);
        let [_,y2,_,h2] = rt.presented("Clear selection").unwrap().0;
        assert!(y2+h2 <= 238.0);
        rt.pointer_down(x+w/2.0,y+h/2.0);
        rt.pointer_up(x+w/2.0,y+h/2.0);
        rt.frame(0.1);
        let (_,options) = rt.file_dialog().expect("picture picker");
        assert_eq!(options.filters.len(), 3);
        rt.resolve_file_dialog(None).unwrap();
        rt.frame(0.35);
        assert!(rt.presented("node-context").is_none());
    }

    #[test]
    fn portraits_clear_on_scope_change_and_motion_respects_pause_and_accessibility() {
        let mut s = State::default();
        crate::seed_brain(&mut s);
        assert!(s.brain_ui.portraits.get("person:Alex").is_some());
        assert!(idle_enabled(&s, false));
        assert!(!idle_enabled(&s, true));
        s.brain_ui.paused = true;
        assert!(!idle_enabled(&s, false));
        s.brain_ui.paused = false;
        s.brain_ui.reduced_motion = true;
        assert!(!idle_enabled(&s, false));
        s.brain_ui.reduced_motion = false;
        s.animations = false;
        assert!(!idle_enabled(&s, false));
        invalidate_scope(&mut s);
        assert!(s.brain_ui.portraits.get("person:Alex").is_none());
    }

    #[test]
    fn default_graph_is_monochrome_including_people_and_review() {
        let s = State::default();
        assert!(s.tint.shader_rgb().iter().all(|v| (v - 1.0).abs() <= f32::EPSILON));
        for owner in [person_color("person:a"), NEUTRAL_NODE_COLOR, SELF_NODE_COLOR] {
            let [r, g, b] = owner_tint(s.tint.shader_rgb(), owner);
            assert_eq!(r, g);
            assert_eq!(r, b);
        }
        let review = review_color(&s);
        assert!((review.r - review.g).abs() < 0.00001 && (review.g - review.b).abs() < 0.00001);
    }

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
    fn vocabulary_and_inside_jokes_are_separate_and_reviewable() {
        let mut s=State::default();
        preview_vocabulary(&mut s);
        assert!(s.brain_ui.inspector_open);
        assert_eq!(s.brain_ui.detail_for,"memory:1");
        activate_node(&mut s,"self");
        assert_eq!(child_folders(&s,"self")[0].1,"Vocabulary");
        activate_node(&mut s,"folder:slang");
        let ids=focus_ids(&s,&s.brain_ui.level).unwrap();
        assert!(ids.contains("memory:1") && !ids.contains("memory:3"));
        activate_node(&mut s,"folder:jokes");
        assert_eq!(s.brain_ui.level.person(),Some("person:Alex"));
        assert!(focus_ids(&s,&s.brain_ui.level).unwrap().contains("memory:3"));
    }

    #[test]
    fn folders_drill_down_one_level_at_a_time_and_preserve_review_status() {
        let mut s=State::default();
        crate::seed_folders(&mut s);
        s.brain_ui.view.sync(&s.brain.graph().data());
        let members=|s:&State| focus_ids(s,&s.brain_ui.level).unwrap();
        activate_node(&mut s,"person:Alex");
        assert_eq!(child_folders(&s,"person:Alex").len(),4);
        assert_eq!(members(&s).len(),5);
        activate_node(&mut s,"folder:Projects");
        assert_eq!(members(&s),HashSet::from(["folder:Projects".into(),"folder:Kiku".into()]));
        assert_eq!(child_folders(&s,"folder:Projects")[0].2,3);
        activate_node(&mut s,"folder:Kiku");
        assert_eq!(members(&s).len(),4);
        assert!(members(&s).contains("memory:Projects-2"));
        assert_eq!(s.brain_ui.view.node("memory:Projects-2").unwrap().status,"review");
        assert!(!members(&s).contains("memory:Profile-0"));
        pop_level(&mut s);
        assert_eq!(s.brain_ui.level.anchor(),Some("folder:Projects"));
        pop_level(&mut s);
        assert_eq!(s.brain_ui.level,FocusLevel::Person("person:Alex".into()));
        go_overview(&mut s);
        activate_node(&mut s,"folder:Music");
        assert_eq!(s.brain_ui.level.parent().anchor(),Some("folder:Interests"));
        invalidate_scope(&mut s);
        assert_eq!(s.brain_ui.level,FocusLevel::Overview);
        assert!(s.brain_ui.view.nodes.is_empty());
    }

    #[test]
    fn labels_avoid_nodes_previous_labels_and_the_canvas_edge() {
        let view = [340.0,210.0];
        let mut layout = LabelSpace::default();
        layout.reserve([76.0,62.0,8.0,8.0]); // dot across a band boundary
        layout.reserve([99.0,88.0,120.0,16.0]);
        assert!(!layout.fits([63.0,53.0,80.0,16.0],view,2.0));
        assert!(!layout.fits([100.0,71.0,40.0,16.0],view,2.0));
        assert!(!layout.fits([255.0,60.0,100.0,16.0],view,2.0));
        assert!(layout.fits([87.0,60.0,80.0,16.0],view,2.0));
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
