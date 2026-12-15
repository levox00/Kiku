//! Force-directed knowledge-graph engine for the Brain workspace
//! (control/docs/BRAIN_GRAPH.md sections 5, 6, 7, 16).
//!
//! Pure data and geometry: no Rune elements, no network. `brain_ui.rs` mirrors
//! the reducer's graph into [`GraphView`], steps the simulation from `poll`,
//! and paints it with Rune primitives.
//!
//! The simulation uses a spatial hash grid, so repulsion and collision only
//! compare nodes in neighbouring cells - linear for bounded density instead of
//! the naive O(n²). It pauses once converged and re-activates only the
//! neighbourhood of a change; existing positions are always kept.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::brain::NodeKind;

mod branches;

/// Every node kind, in menu order.
pub const ALL_KINDS: [NodeKind; 8] = [
    NodeKind::SelfNode,
    NodeKind::Person,
    NodeKind::Memory,
    NodeKind::Topic,
    NodeKind::Entity,
    NodeKind::Candidate,
    NodeKind::Decision,
    NodeKind::Query,
];

const MIN_ZOOM: f32 = 0.06;
const MAX_ZOOM: f32 = 4.0;
/// A tiny graph should not fill the screen just because it fits.
const MAX_FIT_ZOOM: f32 = 1.4;
/// Time constant of the eased wheel zoom: ~95% of the way after 165 ms.
const ZOOM_TAU: f32 = 0.055;
/// Zoom difference below which the ease snaps to the target and stops.
const ZOOM_EPSILON: f32 = 0.001;
/// One wheel notch is a 12% zoom step.
const NOTCH_FACTOR: f32 = 1.12;
/// A single wheel event can never jump further than this.
const ZOOM_STEP_CLAMP: (f32, f32) = (0.72, 1.4);
/// Gain per point for precise (trackpad / high-resolution) deltas.
const PRECISE_ZOOM_GAIN: f32 = 0.0022;
/// Spatial hash cell size; also the repulsion cutoff.
const CELL: f32 = 120.0;
const MIN_ALPHA: f32 = 0.02;
const SPEED_CAP: f32 = 26.0;
const REVEAL_SECS: f32 = 0.34;
/// One step of the fixed simulation clock.
const STEP: f32 = 1.0 / 60.0;

// ---------------------------------------------------------------------------
// Input data (produced by brain::Graph)
// ---------------------------------------------------------------------------

/// One node as the reducer reports it.
#[derive(Clone, Debug)]
pub struct NodeMeta {
    pub id: String,
    pub kind: NodeKind,
    pub label: String,
    pub subtitle: String,
    pub status: String,
    pub at: u64,
    pub weight: u32,
}

impl NodeMeta {
    #[allow(dead_code)] // used by tests and by embedders building input data
    pub fn new(id: impl Into<String>, kind: NodeKind) -> Self {
        let id = id.into();
        Self { label: id.clone(), id, kind, subtitle: String::new(), status: String::new(), at: 0, weight: 0 }
    }
}

/// One edge as the reducer reports it.
#[derive(Clone, Debug)]
pub struct EdgeMeta {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub weight: u32,
}

impl EdgeMeta {
    #[allow(dead_code)] // used by tests and by embedders building input data
    pub fn new(from: impl Into<String>, to: impl Into<String>, kind: impl Into<String>) -> Self {
        Self { from: from.into(), to: to.into(), kind: kind.into(), weight: 1 }
    }
}

/// A full graph projection plus its data revision. `revision` lets [`GraphView::sync`]
/// skip unchanged data without comparing every node.
#[derive(Clone, Debug, Default)]
pub struct GraphData {
    pub revision: u64,
    pub nodes: Vec<NodeMeta>,
    pub edges: Vec<EdgeMeta>,
}

// ---------------------------------------------------------------------------
// Camera
// ---------------------------------------------------------------------------

/// Screen = world * zoom + offset, in canvas points.
///
/// With `auto_fit` the camera resolves against the node bounds and the
/// viewport every time it is used, so the first layout (whose size is only
/// known after the view was built) is framed correctly without extra state.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub offset: [f32; 2],
    pub zoom: f32,
    pub auto_fit: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self { offset: [0.0, 0.0], zoom: 1.0, auto_fit: true }
    }
}

impl Camera {
    pub fn screen(&self, world: [f32; 2]) -> [f32; 2] {
        [world[0] * self.zoom + self.offset[0], world[1] * self.zoom + self.offset[1]]
    }

    pub fn world(&self, screen: [f32; 2]) -> [f32; 2] {
        [(screen[0] - self.offset[0]) / self.zoom, (screen[1] - self.offset[1]) / self.zoom]
    }

    pub fn pan(&mut self, delta: [f32; 2]) {
        self.offset[0] += delta[0];
        self.offset[1] += delta[1];
        self.auto_fit = false;
    }

    /// Zoom by `factor` keeping the world point under `cursor` fixed.
    pub fn zoom_at(&mut self, factor: f32, cursor: [f32; 2]) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let anchor = self.world(cursor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.offset = [cursor[0] - anchor[0] * self.zoom, cursor[1] - anchor[1] * self.zoom];
        self.auto_fit = false;
    }

    /// Fit `bounds` into a `view`-sized viewport with `margin`; no-op when the
    /// user has taken over the camera.
    pub fn fitted(mut self, bounds: Option<([f32; 2], [f32; 2])>, view: [f32; 2], margin: f32) -> Self {
        if !self.auto_fit {
            return self;
        }
        let Some((min, max)) = bounds else { return self };
        let w = (max[0] - min[0]).max(1.0);
        let h = (max[1] - min[1]).max(1.0);
        let vw = (view[0] - 2.0 * margin).max(40.0);
        let vh = (view[1] - 2.0 * margin).max(40.0);
        self.zoom = (vw / w).min(vh / h).clamp(MIN_ZOOM, MAX_FIT_ZOOM);
        let c = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5];
        self.offset = [view[0] * 0.5 - c[0] * self.zoom, view[1] * 0.5 - c[1] * self.zoom];
        self
    }
}

/// The part of the graph a drill-down level lays out and shows.
#[derive(Clone, Debug, Default)]
pub struct Subgraph {
    pub ids: HashSet<String>,
    /// Node the focused layout is anchored around (the person).
    pub anchor: Option<String>,
}

/// An eased camera move between two views (level transitions).
#[derive(Clone, Copy, Debug)]
pub struct CameraTween {
    pub from_offset: [f32; 2],
    pub from_zoom: f32,
    pub to_offset: [f32; 2],
    pub to_zoom: f32,
    pub elapsed: f32,
    pub duration: f32,
}

/// An in-flight wheel zoom: the accumulated target, the screen point it is
/// anchored to, and the world point that must stay under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoomEase {
    pub target: f32,
    pub anchor: [f32; 2],
    pub world: [f32; 2],
}

// ---------------------------------------------------------------------------
// Engine state
// ---------------------------------------------------------------------------

/// One simulated node: reducer metadata plus its live position and animation.
#[derive(Clone, Debug)]
pub struct SimNode {
    pub id: String,
    pub kind: NodeKind,
    pub label: String,
    pub subtitle: String,
    pub status: String,
    pub at: u64,
    pub weight: u32,
    pub pos: [f32; 2],
    /// Stable target in the default layout, only for unambiguous ownership links.
    branch: Option<[f32; 2]>,
    pub vel: [f32; 2],
    pub pinned: bool,
    pub degree: u32,
    /// Hop distance from the self node, for the radial layout.
    pub depth: u32,
    pub radius: f32,
    /// Reveal progress 0..1.
    pub fade: f32,
    /// Eased hover/selection emphasis 0..1.
    pub hot: f32,
    /// Remaining retrieval highlight 0..1.
    pub pulse: f32,
}

/// One simulated edge.
#[derive(Clone, Debug)]
pub struct SimEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub weight: u32,
    /// Edge-reveal progress 0..1.
    pub reveal: f32,
    /// Remaining retrieval highlight 0..1.
    pub pulse: f32,
}

/// What the user lets through. Edges are excluded by kind so even a single kind can be hidden.
#[derive(Clone, Debug)]
pub struct Filter {
    pub kinds: BTreeSet<NodeKind>,
    pub hidden_edges: BTreeSet<String>,
    /// Lower bound on node timestamps, epoch ms.
    pub since: Option<u64>,
    /// Lower-cased search text; empty shows everything.
    pub text: String,
}

impl Default for Filter {
    fn default() -> Self {
        Self { kinds: ALL_KINDS.into(), hidden_edges: BTreeSet::new(), since: None, text: String::new() }
    }
}

impl Filter {
    pub fn kind_on(&self, kind: NodeKind) -> bool {
        self.kinds.contains(&kind)
    }

    pub fn toggle_kind(&mut self, kind: NodeKind) {
        if !self.kinds.remove(&kind) {
            self.kinds.insert(kind);
        }
    }

    pub fn edge_on(&self, kind: &str) -> bool {
        !self.hidden_edges.contains(kind)
    }

    pub fn node_ok(&self, node: &SimNode) -> bool {
        self.kinds.contains(&node.kind)
            && self.since.is_none_or(|t| node.at == 0 || node.at >= t)
            && (self.text.is_empty()
                || node.label.to_lowercase().contains(&self.text)
                || node.id.to_lowercase().contains(&self.text))
    }
}

/// Visual switches from the Display menu.
#[derive(Clone, Debug)]
pub struct Display {
    pub node_scale: f32,
    pub edge_width: f32,
    pub labels: bool,
    pub avatars: bool,
    pub grid: bool,
    pub relationships: bool,
    pub orphans: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self { node_scale: 1.0, edge_width: 1.0, labels: true, avatars: true, grid: true, relationships: true, orphans: true }
    }
}

/// Tunables from the Physics menu.
#[derive(Clone, Debug)]
pub struct Physics {
    pub repulsion: f32,
    pub link_strength: f32,
    pub link_distance: f32,
    pub damping: f32,
    pub gravity: f32,
    pub collision: f32,
    pub enabled: bool,
}

impl Default for Physics {
    fn default() -> Self {
        Self { repulsion: 1.0, link_strength: 1.0, link_distance: 1.0, damping: 0.86, gravity: 1.0, collision: 1.0, enabled: true }
    }
}

/// Layout presets from the Layout menu. They only change how the same real
/// graph is pulled into place - no data is invented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayoutMode {
    /// People have separate sectors. Owned folders and memories grow outward.
    #[default]
    Branches,
    /// Force-directed with plain springs.
    Organic,
    /// Haru anchored in the middle, people around, memories hanging off them.
    Character,
    /// Edge length follows hop distance from Haru.
    Radial,
    /// Same-kind nodes pull tighter, cross-kind edges stretch.
    Clustered,
    /// Kinds stack top-to-bottom by rank.
    Hierarchy,
}

/// Counters for the toolbar / the tree check.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub nodes: usize,
    pub edges: usize,
    pub steps: u64,
    pub kinetic: f32,
}

/// The whole engine: mirror of the reducer graph plus camera and interaction state.
#[derive(Clone, Debug)]
pub struct GraphView {
    pub nodes: Vec<SimNode>,
    pub edges: Vec<SimEdge>,
    index: HashMap<String, usize>,
    grid: HashMap<(i32, i32), Vec<usize>>,
    pub camera: Camera,
    /// Wheel zoom target while it eases towards the camera's zoom.
    pub zoom_ease: Option<ZoomEase>,
    /// Eased camera move for level transitions.
    pub camera_tween: Option<CameraTween>,
    /// Focused subgraph of the current drill-down level (None: whole brain).
    pub subgraph: Option<Subgraph>,
    /// Previous visibility, retained for a smooth transition in either direction.
    previous_subgraph: Option<Subgraph>,
    /// 0..1 fade of the rest of the graph while a level is entered.
    pub subgraph_fade: f32,
    pub selected: Option<String>,
    pub hover: Option<String>,
    pub pinned: BTreeSet<String>,
    /// Double-click focus: only this node's `focus_hops` neighbourhood stays lit.
    pub focus: Option<String>,
    pub focus_hops: u32,
    pub filter: Filter,
    pub display: Display,
    pub physics: Physics,
    pub layout: LayoutMode,
    /// Time scale of reveals and hover easing (Animation menu).
    pub anim_speed: f32,
    /// Snap every animation instead of easing it (Animation menu).
    pub reduced_motion: bool,
    /// Reveal new nodes / edges instead of showing them at once (Live menu).
    pub animate_nodes: bool,
    pub animate_edges: bool,
    /// Simulation vigour; 0 means converged and paused.
    pub alpha: f32,
    wake: HashSet<usize>,
    pub dragging: Option<String>,
    pub panning: bool,
    pub last_step: f64,
    /// Laid out for an incoming thread, but not yet drawn or interactive.
    pub deferred: HashSet<String>,
    pub data_revision: u64,
    primed: bool,
    /// The most recently added node, for the opt-in "follow new memories".
    pub last_added: Option<String>,
    pub stats: Stats,
}

impl Default for GraphView {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphView {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            index: HashMap::new(),
            grid: HashMap::new(),
            camera: Camera::default(),
            zoom_ease: None,
            camera_tween: None,
            subgraph: None,
            previous_subgraph: None,
            subgraph_fade: 1.0,
            selected: None,
            hover: None,
            pinned: BTreeSet::new(),
            focus: None,
            focus_hops: 1,
            filter: Filter::default(),
            display: Display::default(),
            physics: Physics::default(),
            layout: LayoutMode::default(),
            anim_speed: 1.0,
            reduced_motion: false,
            animate_nodes: true,
            animate_edges: true,
            alpha: 0.0,
            wake: HashSet::new(),
            dragging: None,
            panning: false,
            last_step: 0.0,
            deferred: HashSet::new(),
            data_revision: 0,
            primed: false,
            last_added: None,
            stats: Stats::default(),
        }
    }

    // -- camera ------------------------------------------------------------

    /// Bounds of the visible nodes, radius included, in world units.
    pub fn bounds(&self) -> Option<([f32; 2], [f32; 2])> {
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        // A focused level frames only what it shows.
        for node in self.nodes.iter().filter(|n| self.subgraph.as_ref().is_none_or(|f| f.ids.contains(&n.id))) {
            let r = node.radius * self.display.node_scale;
            min[0] = min[0].min(node.pos[0] - r);
            min[1] = min[1].min(node.pos[1] - r);
            max[0] = max[0].max(node.pos[0] + r);
            max[1] = max[1].max(node.pos[1] + r);
        }
        (min[0].is_finite() && min[0] <= max[0]).then_some((min, max))
    }

    /// The camera for this frame: auto-fitted while the user has not moved it.
    pub fn camera_at(&self, view: [f32; 2]) -> Camera {
        if !self.camera.auto_fit { return self.camera; }
        self.fit_target(view)
    }

    fn fit_target(&self, view: [f32; 2]) -> Camera {
        if self.subgraph.is_some() {
            // Both the breadcrumb/category row and zoom controls sit on
            // top of the canvas. A focused folder needs room on both sides.
            Camera::default().fitted(self.bounds(), view, 68.0)
        } else if view[1] < 360.0 {
            // Reserve the bottom row for controls without wasting the same space above.
            Camera::default().fitted(self.bounds(), [view[0], (view[1] - 48.0).max(1.0)], 14.0)
        } else {
            Camera::default().fitted(self.bounds(), view, 56.0)
        }
    }

    pub fn resize_camera(&mut self, old: [f32; 2], new: [f32; 2]) {
        for axis in 0..2 {
            let shift = (new[axis] - old[axis]) * 0.5;
            self.camera.offset[axis] += shift;
            if let Some(tween) = &mut self.camera_tween {
                tween.from_offset[axis] += shift;
                tween.to_offset[axis] += shift;
            }
            if let Some(ease) = &mut self.zoom_ease { ease.anchor[axis] += shift; }
        }
    }

    /// Take over the camera (pan/drag) from a resolved starting point.
    pub fn camera_edit(&mut self, view: [f32; 2]) -> &mut Camera {
        self.cancel_zoom();
        self.camera_tween = None;
        self.camera = self.camera_at(view);
        self.camera.auto_fit = false;
        &mut self.camera
    }

    /// Feed one wheel event into the zoom target instead of applying it at
    /// once. The world point under the cursor stays fixed for the whole eased
    /// sequence; every frame blends towards the accumulated target.
    pub fn wheel_zoom(&mut self, dy: f32, ticks: Option<f32>, cursor: [f32; 2], view: [f32; 2]) {
        if view[0] <= 1.0 || !dy.is_finite() {
            return;
        }
        self.zoom_toward(wheel_factor(dy, ticks), cursor, view);
    }

    /// Multiply the zoom target by `factor`, anchored at `cursor`.
    pub fn zoom_toward(&mut self, factor: f32, cursor: [f32; 2], view: [f32; 2]) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        self.camera = self.camera_at(view);
        self.camera.auto_fit = false;
        self.camera_tween = None;
        if self.reduced_motion {
            self.camera.zoom_at(factor, cursor);
            self.zoom_ease = None;
            return;
        }
        let base = self.zoom_ease.map(|ease| ease.target).unwrap_or(self.camera.zoom);
        let target = (base * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        // Re-anchor to the point under the cursor as it is *now*: the eased
        // camera then holds exactly that point under the cursor.
        let world = self.camera.world(cursor);
        self.zoom_ease = Some(ZoomEase { target, anchor: cursor, world });
    }

    /// Show and lay out only `subgraph` (or the whole brain again).
    pub fn set_subgraph(&mut self, subgraph: Option<Subgraph>) {
        self.previous_subgraph = self.subgraph.clone();
        self.subgraph_fade = if self.reduced_motion { 1.0 } else { 0.0 };
        self.subgraph = subgraph;
        self.reheat(1.0);
    }

    /// Glide the camera to `to` over `seconds`; cancels a pending wheel ease.
    pub fn tween_camera(&mut self, to: Camera, seconds: f32) {
        self.cancel_zoom();
        if self.reduced_motion {
            self.camera = to;
            self.camera_tween = None;
            return;
        }
        self.camera_tween = Some(CameraTween {
            from_offset: self.camera.offset,
            from_zoom: self.camera.zoom,
            to_offset: to.offset,
            to_zoom: to.zoom,
            elapsed: 0.0,
            duration: seconds.max(0.05),
        });
    }

    /// Fit a set of node ids (or everything) into `view`, with a zoom cap.
    pub fn camera_for(&self, ids: Option<&HashSet<String>>, view: [f32; 2], margin: f32, max_zoom: f32) -> Camera {
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for node in self.nodes.iter().filter(|n| ids.is_none_or(|set| set.contains(&n.id))) {
            let r = node.radius * self.display.node_scale;
            min[0] = min[0].min(node.pos[0] - r);
            min[1] = min[1].min(node.pos[1] - r);
            max[0] = max[0].max(node.pos[0] + r);
            max[1] = max[1].max(node.pos[1] + r);
        }
        if !min[0].is_finite() {
            return self.camera_at(view);
        }
        let w = (max[0] - min[0]).max(1.0);
        let h = (max[1] - min[1]).max(1.0);
        let vw = (view[0] - 2.0 * margin).max(40.0);
        let vh = (view[1] - 2.0 * margin).max(40.0);
        let zoom = (vw / w).min(vh / h).clamp(MIN_ZOOM, max_zoom);
        let c = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5];
        Camera { offset: [view[0] * 0.5 - c[0] * zoom, view[1] * 0.5 - c[1] * zoom], zoom, auto_fit: false }
    }

    /// Drop a pending wheel ease.
    pub fn cancel_zoom(&mut self) {
        self.zoom_ease = None;
    }

    /// Whether the wheel ease still has to run.
    pub fn zoom_easing(&self) -> bool {
        self.zoom_ease.is_some()
    }

    /// Frame everything (explicit "fit" action).
    pub fn fit(&mut self, view: [f32; 2]) {
        self.camera = self.camera_at(view);
        let target = self.fit_target(view);
        self.tween_camera(target, 0.32);
    }

    /// Re-center on the self node at the current zoom.
    pub fn center_self(&mut self, view: [f32; 2]) {
        self.zoom_ease = None;
        let Some(node) = self.nodes.iter().find(|n| n.kind == NodeKind::SelfNode) else {
            self.fit(view);
            return;
        };
        let zoom = self.camera_at(view).zoom;
        let target = Camera { offset: [view[0] * 0.5 - node.pos[0] * zoom, view[1] * 0.5 - node.pos[1] * zoom], zoom, auto_fit: false };
        self.camera = self.camera_at(view);
        self.tween_camera(target, 0.32);
    }

    /// Back to the default framing.
    pub fn reset_camera(&mut self, view: [f32; 2]) {
        self.zoom_ease = None;
        self.camera_tween = None;
        self.camera = self.fit_target(view);
    }

    /// Put one node in the middle at the current zoom.
    pub fn center_on_node(&mut self, id: &str, view: [f32; 2]) {
        self.zoom_ease = None;
        let Some(i) = self.node_index(id) else { return };
        let pos = self.nodes[i].pos;
        let zoom = self.camera_at(view).zoom;
        self.camera = Camera {
            offset: [view[0] * 0.5 - pos[0] * zoom, view[1] * 0.5 - pos[1] * zoom],
            zoom,
            auto_fit: false,
        };
    }

    /// Frame one node and its neighbourhood.
    pub fn focus_node(&mut self, id: &str, view: [f32; 2], hops: u32) {
        self.zoom_ease = None;
        self.focus = Some(id.to_string());
        self.focus_hops = hops.max(1);
        let ring = self.neighborhood_within(id, self.focus_hops);
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for node in self.nodes.iter().filter(|n| ring.contains(&n.id)) {
            min[0] = min[0].min(node.pos[0]);
            min[1] = min[1].min(node.pos[1]);
            max[0] = max[0].max(node.pos[0]);
            max[1] = max[1].max(node.pos[1]);
        }
        if min[0].is_finite() {
            let fitted = Camera { zoom: self.camera_at(view).zoom, auto_fit: true, ..Camera::default() }
                .fitted(Some((min, max)), view, 60.0);
            self.camera = Camera { auto_fit: false, ..fitted };
        }
    }

    // -- data --------------------------------------------------------------

    /// Mirror the reducer graph. Existing nodes keep their positions; new ones
    /// are placed next to a neighbour (or on their kind's ring) and wake only
    /// their locality. Returns true when the visible graph changed.
    pub fn sync(&mut self, data: &GraphData) -> bool {
        if data.revision == self.data_revision && data.nodes.len() == self.nodes.len() && data.edges.len() == self.edges.len() {
            return false;
        }
        let mut changed_ids: HashSet<String> = HashSet::new();
        let mut meta_changed = false;
        let incoming: HashSet<&str> = data.nodes.iter().map(|n| n.id.as_str()).collect();
        let before = self.nodes.len();
        self.nodes.retain(|n| incoming.contains(n.id.as_str()));
        if self.nodes.len() != before {
            changed_ids.extend(self.nodes.iter().map(|n| n.id.clone())); // conservative: removals re-wake the rest
        }
        self.index.clear();
        for (i, node) in self.nodes.iter().enumerate() {
            self.index.insert(node.id.clone(), i);
        }
        // Adjacency of the incoming data, to place new nodes next to a known neighbour.
        let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
        for edge in &data.edges {
            adjacency.entry(edge.from.as_str()).or_default().push(edge.to.as_str());
            adjacency.entry(edge.to.as_str()).or_default().push(edge.from.as_str());
        }
        let mut ordered: Vec<&NodeMeta> = data.nodes.iter().collect();
        ordered.sort_by_key(|n| (place_rank(n.kind), &n.id));
        // Lay out the first set of people around the character before relaxing.
        // Never redistribute existing people on subsequent events.
        let initial_people = !self.nodes.iter().any(|n| n.kind == NodeKind::Person);
        let first_new = self.nodes.len();
        let people = ordered.iter().filter(|n| n.kind == NodeKind::Person).count();
        let mut slot = 0;
        for meta in ordered {
            if let Some(&i) = self.index.get(&meta.id) {
                let node = &mut self.nodes[i];
                if node.kind != meta.kind || node.label != meta.label || node.subtitle != meta.subtitle
                    || node.status != meta.status || node.at != meta.at || node.weight != meta.weight
                {
                    node.kind = meta.kind;
                    node.label = meta.label.clone();
                    node.subtitle = meta.subtitle.clone();
                    node.status = meta.status.clone();
                    node.at = meta.at;
                    node.weight = meta.weight;
                    node.radius = projected_radius(meta);
                    meta_changed = true;
                }
                continue;
            }
            let pos = if initial_people && meta.kind == NodeKind::Person && people <= 32 {
                let angle = std::f32::consts::TAU * slot as f32 / people as f32 + 0.12;
                slot += 1;
                [angle.cos() * 235.0, angle.sin() * 164.0]
            } else {
                self.place_new(meta, &adjacency)
            };
            self.nodes.push(SimNode {
                id: meta.id.clone(),
                kind: meta.kind,
                label: meta.label.clone(),
                subtitle: meta.subtitle.clone(),
                status: meta.status.clone(),
                at: meta.at,
                weight: meta.weight,
                pos,
                branch: None,
                vel: [0.0, 0.0],
                pinned: false,
                degree: 0,
                depth: 6,
                radius: projected_radius(meta),
                fade: if self.primed && self.animate_nodes && !self.reduced_motion { 0.0 } else { 1.0 },
                hot: 0.0,
                pulse: 0.0,
            });
            self.index.insert(meta.id.clone(), self.nodes.len() - 1);
            self.last_added = Some(meta.id.clone());
            changed_ids.insert(meta.id.clone());
        }
        // Edges: rebuild, reusing reveal state of edges that already existed.
        let old: HashMap<(String, String, String), f32> = self
            .edges
            .iter()
            .map(|e| ((e.from.clone(), e.to.clone(), e.kind.clone()), e.reveal))
            .collect();
        let mut seen: HashSet<(String, String, String)> = HashSet::new();
        let mut edges = Vec::with_capacity(data.edges.len());
        for edge in &data.edges {
            if edge.from == edge.to {
                continue;
            }
            // Folder navigation needs parent -> child even when the child's
            // hashed ID sorts first. Other graph links remain undirected.
            let directed = matches!(edge.kind.as_str(),"has_folder"|"folder_memory");
            let (from, to) = if directed || edge.from <= edge.to { (edge.from.clone(), edge.to.clone()) } else { (edge.to.clone(), edge.from.clone()) };
            let key = (from.clone(), to.clone(), edge.kind.clone());
            if !seen.insert(key.clone()) {
                continue;
            }
            let reveal = old.get(&key).copied().unwrap_or(if self.primed && self.animate_edges && !self.reduced_motion { 0.0 } else { 1.0 });
            edges.push(SimEdge { from, to, kind: edge.kind.clone(), weight: edge.weight.max(1), reveal, pulse: 0.0 });
        }
        if edges.len() != self.edges.len() {
            changed_ids.extend(edges.iter().map(|e| e.from.clone()));
        }
        self.edges = edges;
        // A folder can change parents without changing either count.
        // Recompute targets only on data changes. Let existing branches ease
        // into their new places, with new nodes already on the right side.
        for (i, target) in branches::targets(self).into_iter().enumerate() {
            let node = &mut self.nodes[i];
            if self.layout == LayoutMode::Branches && node.branch != target {
                changed_ids.insert(node.id.clone());
                if i >= first_new && let Some(p) = target {
                    node.pos = p;
                }
            }
            node.branch = target;
        }
        // Degree, for size and label priority.
        for node in &mut self.nodes {
            node.degree = 0;
        }
        for edge in &self.edges {
            if let Some(&i) = self.index.get(&edge.from) {
                self.nodes[i].degree += 1;
            }
            if let Some(&j) = self.index.get(&edge.to) {
                self.nodes[j].degree += 1;
            }
        }
        // Hop depth from Haru, for the radial layout.
        let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
        for edge in &self.edges {
            adjacency.entry(edge.from.as_str()).or_default().push(edge.to.as_str());
            adjacency.entry(edge.to.as_str()).or_default().push(edge.from.as_str());
        }
        let mut depths: HashMap<String, u32> = HashMap::new();
        let mut frontier = vec!["self".to_string()];
        depths.insert("self".to_string(), 0);
        let mut level = 0u32;
        while !frontier.is_empty() && level < 6 {
            level += 1;
            let mut next = Vec::new();
            for id in frontier {
                if let Some(neighbours) = adjacency.get(id.as_str()) {
                    for neighbour in neighbours {
                        if !depths.contains_key(*neighbour) {
                            depths.insert((*neighbour).to_string(), level);
                            next.push((*neighbour).to_string());
                        }
                    }
                }
            }
            frontier = next;
        }
        for node in &mut self.nodes {
            node.depth = depths.get(&node.id).copied().unwrap_or(6);
        }
        self.data_revision = data.revision;
        let changed = !changed_ids.is_empty() || !self.primed || meta_changed;
        if changed {
            self.rebuild_grid();
            if !self.primed {
                self.primed = true;
                self.alpha = 1.0;
                let steps = if self.nodes.len() > 1200 { 40 } else if self.nodes.len() > 400 { 90 } else { 160 };
                self.warm_up(steps);
            } else {
                // Bounded animation on bursts: a large batch skips per-node
                // reveals (the data still appears at once) and only the
                // self/person nodes keep theirs.
                let burst = changed_ids.len() > 24;
                if burst {
                    for node in &mut self.nodes {
                        if node.fade < 1.0 && !matches!(node.kind, NodeKind::SelfNode | NodeKind::Person) {
                            node.fade = 1.0;
                        }
                    }
                }
                self.wake_around(&changed_ids, 2);
                self.alpha = self.alpha.max(0.55);
            }
        }
        self.stats.nodes = self.nodes.len();
        self.stats.edges = self.edges.len();
        changed
    }

    fn place_new(&self, meta: &NodeMeta, adjacency: &HashMap<&str, Vec<&str>>) -> [f32; 2] {
        let seed = hash64(&meta.id);
        let angle = unit(seed) * std::f32::consts::TAU;
        let jitter = 0.6 + unit(seed.rotate_left(17)) * 0.8;
        if let Some(neighbours) = adjacency.get(meta.id.as_str()) {
            for neighbour in neighbours {
                if let Some(&i) = self.index.get(*neighbour) {
                    let base = self.nodes[i].pos;
                    let reach = self.nodes[i].radius + projected_radius(meta) + 26.0 * jitter;
                    return [base[0] + angle.cos() * reach, base[1] + angle.sin() * reach];
                }
            }
        }
        let ring = match meta.kind {
            NodeKind::SelfNode => 0.0,
            NodeKind::Person => 150.0,
            NodeKind::Topic => 260.0,
            NodeKind::Memory => 210.0,
            _ => 320.0,
        };
        [angle.cos() * ring * jitter, angle.sin() * ring * jitter]
    }

    fn rebuild_grid(&mut self) {
        self.grid.clear();
        for (i, node) in self.nodes.iter().enumerate() {
            self.grid.entry(cell_of(node.pos)).or_default().push(i);
        }
    }

    fn wake_around(&mut self, changed: &HashSet<String>, hops: u32) {
        let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
        for edge in &self.edges {
            adjacency.entry(edge.from.as_str()).or_default().push(edge.to.as_str());
            adjacency.entry(edge.to.as_str()).or_default().push(edge.from.as_str());
        }
        let mut ring: HashSet<String> = changed.clone();
        let mut frontier: Vec<String> = changed.iter().cloned().collect();
        for _ in 0..hops {
            let mut next = Vec::new();
            for id in frontier {
                if let Some(neighbours) = adjacency.get(id.as_str()) {
                    for neighbour in neighbours {
                        if ring.insert((*neighbour).to_string()) {
                            next.push((*neighbour).to_string());
                        }
                    }
                }
            }
            frontier = next;
        }
        self.wake = ring.iter().filter_map(|id| self.index.get(id).copied()).collect();
    }

    // -- simulation --------------------------------------------------------

    /// Advance animations and the layout by the elapsed time. Returns true when
    /// another frame is needed.
    pub fn step(&mut self, now: f64) -> bool {
        let raw_dt = if self.last_step > 0.0 { (now - self.last_step).clamp(0.0, 0.1) as f32 } else { 0.0 };
        let dt = raw_dt * self.anim_speed.clamp(0.1, 4.0);
        self.last_step = now;
        let mut moving = false;
        // Eased wheel zoom: frame-rate independent, anchored at the cursor and
        // independent of the force simulation - it never wakes it.
        if raw_dt > 0.0 {
            if let Some(ease) = self.zoom_ease {
                let blend = 1.0 - (-raw_dt / ZOOM_TAU).exp();
                let next = self.camera.zoom + (ease.target - self.camera.zoom) * blend;
                if (ease.target - next).abs() <= ZOOM_EPSILON {
                    self.camera.zoom = ease.target;
                    self.zoom_ease = None;
                } else {
                    self.camera.zoom = next;
                }
                // Recompute the offset from the anchor every step, so the
                // world point under the cursor stays exactly fixed.
                self.camera.offset = [
                    ease.anchor[0] - ease.world[0] * self.camera.zoom,
                    ease.anchor[1] - ease.world[1] * self.camera.zoom,
                ];
                moving = true;
            }
        }
        // Level-transition camera glide.
        if raw_dt > 0.0 {
            if let Some(mut tween) = self.camera_tween {
                tween.elapsed += raw_dt;
                let t = (tween.elapsed / tween.duration).clamp(0.0, 1.0);
                let eased = t * t * (3.0 - 2.0 * t);
                self.camera.zoom = tween.from_zoom + (tween.to_zoom - tween.from_zoom) * eased;
                self.camera.offset = [
                    tween.from_offset[0] + (tween.to_offset[0] - tween.from_offset[0]) * eased,
                    tween.from_offset[1] + (tween.to_offset[1] - tween.from_offset[1]) * eased,
                ];
                self.camera.auto_fit = false;
                moving = true;
                self.camera_tween = if t >= 1.0 { None } else { Some(tween) };
            }
        }
        // Fade the rest of the brain out while a focused level is entered.
        if raw_dt > 0.0 && self.subgraph_fade < 1.0 {
            self.subgraph_fade = (self.subgraph_fade + raw_dt / 0.45).min(1.0);
            moving = true;
        }
        if dt > 0.0 {
            // Time-based hover fade: fast in, slower out, always from the
            // current value - a new target never restarts at the origin.
            let hover_ring = self.hover.clone().map(|id| self.neighborhood_within(&id, 1)).unwrap_or_default();
            let selected = self.selected.clone();
            for node in &mut self.nodes {
                let target = if hover_ring.contains(&node.id)
                    || selected.as_deref() == Some(node.id.as_str())
                    || self.hover.as_deref() == Some(node.id.as_str())
                {
                    1.0
                } else {
                    0.0
                };
                if (node.hot - target).abs() > 0.004 {
                    let tau = if target > node.hot { 0.055 } else { 0.18 };
                    node.hot += (target - node.hot) * (1.0 - (-dt / tau).exp());
                    moving = true;
                } else {
                    node.hot = target;
                }
                if node.fade < 1.0 {
                    node.fade = if self.reduced_motion { 1.0 } else { (node.fade + dt / REVEAL_SECS).min(1.0) };
                    moving = true;
                }
                if node.pulse > 0.0 {
                    node.pulse = (node.pulse - dt / 1.4).max(0.0);
                    moving = true;
                }
            }
            for edge in &mut self.edges {
                if edge.reveal < 1.0 {
                    edge.reveal = if self.reduced_motion { 1.0 } else { (edge.reveal + dt / REVEAL_SECS).min(1.0) };
                    moving = true;
                }
                if edge.pulse > 0.0 {
                    edge.pulse = (edge.pulse - dt / 1.4).max(0.0);
                    moving = true;
                }
            }
        }
        if self.physics.enabled && self.alpha > MIN_ALPHA {
            let steps = if dt > 0.0 { ((dt / STEP).round() as usize).clamp(1, 3) } else { 1 };
            for _ in 0..steps {
                self.relax();
                self.alpha *= 0.984;
                if self.alpha < MIN_ALPHA || self.stats.kinetic < 0.02 {
                    self.alpha = 0.0;
                    self.wake.clear();
                    break;
                }
            }
            self.stats.steps += steps as u64;
            moving = true;
        }
        moving || self.needs_frame()
    }

    /// Whether anything still animates. One neighbourhood query, not one per
    /// node, so this stays linear on large graphs.
    pub fn needs_frame(&self) -> bool {
        if self.zoom_easing() || self.camera_tween.is_some() || (self.subgraph_fade < 1.0)
            || (self.physics.enabled && self.alpha > MIN_ALPHA) || self.edges.iter().any(|e| e.reveal < 1.0 || e.pulse > 0.0)
        {
            return true;
        }
        let ring = self.hover.clone().map(|id| self.neighborhood_within(&id, 1)).unwrap_or_default();
        let selected = self.selected.as_deref();
        let hover = self.hover.as_deref();
        self.nodes.iter().any(|node| {
            if node.fade < 1.0 || node.pulse > 0.0 {
                return true;
            }
            let target = if ring.contains(&node.id) || selected == Some(node.id.as_str()) || hover == Some(node.id.as_str()) { 1.0 } else { 0.0 };
            (node.hot - target).abs() > 0.004
        })
    }

    /// Run the physics without time so the first frame already looks settled.
    fn warm_up(&mut self, steps: usize) {
        self.alpha = 1.0;
        self.wake = (0..self.nodes.len()).collect();
        self.rebuild_grid();
        for _ in 0..steps {
            self.relax();
            if self.stats.kinetic == 0.0 && self.layout == LayoutMode::Branches
                && self.nodes.iter().all(|node| node.branch == Some(node.pos)) {
                break;
            }
        }
        self.alpha = 0.35;
    }

    fn relax(&mut self) {
        let n = self.nodes.len();
        if n == 0 {
            self.stats.kinetic = 0.0;
            return;
        }
        let alpha = self.alpha.max(MIN_ALPHA);
        let active: Vec<bool> = if self.wake.is_empty() {
            vec![true; n]
        } else {
            (0..n).map(|i| self.wake.contains(&i)).collect()
        };
        let fixed: Vec<bool> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| {
                node.pinned
                    || self.dragging.as_deref() == Some(node.id.as_str())
                    || !active[i]
                    // Only the focused level is laid out; the rest holds still.
                    || self.subgraph.as_ref().is_some_and(|focused| !focused.ids.contains(&node.id))
                    || self.subgraph.as_ref().and_then(|focused| focused.anchor.as_deref()) == Some(node.id.as_str())
            })
            .collect();
        let focused = self.subgraph.clone();
        let placed = |i: usize| self.layout == LayoutMode::Branches && self.nodes[i].branch.is_some();
        let mut disp = vec![[0.0f32; 2]; n];
        let repulsion = 2600.0 * self.physics.repulsion;
        // Repulsion between nodes in neighbouring cells only.
        for i in 0..n {
            if fixed[i] || placed(i) {
                continue;
            }
            let pi = self.nodes[i].pos;
            let (cx, cy) = cell_of(pi);
            for gx in (cx - 1)..=(cx + 1) {
                for gy in (cy - 1)..=(cy + 1) {
                    let Some(bucket) = self.grid.get(&(gx, gy)) else { continue };
                    for &j in bucket {
                        if j == i {
                            continue;
                        }
                        if focused.as_ref().is_some_and(|f| !f.ids.contains(&self.nodes[j].id)) {
                            continue;
                        }
                        let pj = self.nodes[j].pos;
                        let mut delta = [pi[0] - pj[0], pi[1] - pj[1]];
                        let d2 = delta[0] * delta[0] + delta[1] * delta[1];
                        if d2 > CELL * CELL {
                            continue;
                        }
                        let dist = d2.sqrt().max(0.6);
                        let force = (repulsion * alpha / (dist * dist)).min(14.0);
                        delta[0] /= dist;
                        delta[1] /= dist;
                        disp[i][0] += delta[0] * force;
                        disp[i][1] += delta[1] * force;
                        if !fixed[j] {
                            disp[j][0] -= delta[0] * force;
                            disp[j][1] -= delta[1] * force;
                        }
                    }
                }
            }
        }
        // Springs along real edges.
        for edge in &self.edges {
            let (Some(&i), Some(&j)) = (self.index.get(&edge.from), self.index.get(&edge.to)) else { continue };
            if (fixed[i] || placed(i)) && (fixed[j] || placed(j)) {
                continue;
            }
            if focused.as_ref().is_some_and(|f| !(f.ids.contains(&edge.from) && f.ids.contains(&edge.to))) {
                continue;
            }
            let a = self.nodes[i].pos;
            let b = self.nodes[j].pos;
            let mut delta = [b[0] - a[0], b[1] - a[1]];
            let dist = (delta[0] * delta[0] + delta[1] * delta[1]).sqrt().max(0.5);
            let base = rest_length(self.nodes[i].kind, self.nodes[j].kind);
            let readable = if focused.is_some() { 1.25 } else { 1.0 };
            let rest = readable * match self.layout {
                LayoutMode::Radial => (self.nodes[i].depth + self.nodes[j].depth).max(2) as f32 * 42.0,
                LayoutMode::Clustered if self.nodes[i].kind == self.nodes[j].kind => base * 0.72,
                LayoutMode::Clustered => base * 1.3,
                _ => base,
            } * self.physics.link_distance;
            let force = (dist - rest) * 0.022 * self.physics.link_strength * alpha;
            delta[0] /= dist;
            delta[1] /= dist;
            if !fixed[i] {
                disp[i][0] += delta[0] * force;
                disp[i][1] += delta[1] * force;
            }
            if !fixed[j] {
                disp[j][0] -= delta[0] * force;
                disp[j][1] -= delta[1] * force;
            }
        }
        // Gravity towards Haru - or towards the focused person's node.
        let center = focused
            .as_ref()
            .and_then(|f| f.anchor.as_ref())
            .and_then(|id| self.index.get(id))
            .map(|&i| self.nodes[i].pos)
            .unwrap_or([0.0, 0.0]);
        let origin = self.node("self").filter(|n| n.pinned).map_or([0.0; 2], |n| n.pos);
        for i in 0..n {
            if fixed[i] {
                continue;
            }
            if self.layout == LayoutMode::Branches && let Some(target) = self.nodes[i].branch {
                // A cross-link is evidence of a relationship, not an instruction
                // to pull a person's branch back through the middle.
                let spacing = self.physics.link_distance.max(0.65);
                for k in 0..2 {
                    disp[i][k] = (origin[k] + target[k] * spacing - self.nodes[i].pos[k])
                        * 0.13 * alpha;
                }
                continue;
            }
            let g = if self.nodes[i].kind == NodeKind::SelfNode {
                match self.layout {
                    LayoutMode::Character => 0.12,
                    LayoutMode::Radial | LayoutMode::Hierarchy => 0.05,
                    _ => 0.09,
                }
            } else if focused.is_none() && self.layout == LayoutMode::Organic && self.nodes[i].depth > 1 {
                0.0015 * self.physics.gravity
            } else {
                match self.layout {
                    LayoutMode::Radial => 0.004,
                    LayoutMode::Hierarchy => 0.005,
                    _ => 0.008 * self.physics.gravity,
                }
            };
            // A soft radial constraint reserves room for each person's neighbours.
            // Limit it to the organic overview so other layouts retain their own forces.
            if focused.is_none() && self.layout == LayoutMode::Organic && self.nodes[i].kind == NodeKind::Person && self.nodes[i].depth == 1 {
                let [x, y] = self.nodes[i].pos;
                let distance = x.hypot(y * 1.42).max(1.0);
                let pull = (240.0 * self.physics.link_distance / distance - 1.0) * 0.065 * alpha;
                disp[i][0] += x * pull;
                disp[i][1] += y * pull;
            }
            disp[i][0] -= (self.nodes[i].pos[0] - center[0]) * g * alpha;
            disp[i][1] -= (self.nodes[i].pos[1] - center[1]) * g * alpha;
            if self.layout == LayoutMode::Hierarchy {
                let target = place_rank(self.nodes[i].kind) as f32 * 96.0 - 240.0;
                disp[i][1] += (target - self.nodes[i].pos[1]) * 0.02 * alpha;
            }
        }
        // Integrate with damping and a speed cap.
        let damping = self.physics.damping.clamp(0.5, 0.98);
        let mut kinetic = 0.0f32;
        for i in 0..n {
            if fixed[i] {
                self.nodes[i].vel = [0.0, 0.0];
                continue;
            }
            let node = &mut self.nodes[i];
            node.vel[0] = (node.vel[0] + disp[i][0]) * damping;
            node.vel[1] = (node.vel[1] + disp[i][1]) * damping;
            let speed = (node.vel[0] * node.vel[0] + node.vel[1] * node.vel[1]).sqrt();
            if speed > SPEED_CAP {
                node.vel[0] *= SPEED_CAP / speed;
                node.vel[1] *= SPEED_CAP / speed;
            }
            node.pos[0] += node.vel[0];
            node.pos[1] += node.vel[1];
            if !node.pos[0].is_finite() || !node.pos[1].is_finite() {
                // NaN guard: never let one bad step poison the layout.
                node.pos = [0.0, 0.0];
                node.vel = [0.0, 0.0];
            }
            kinetic += node.vel[0] * node.vel[0] + node.vel[1] * node.vel[1];
        }
        // Collision: position-based separation, two passes.
        for _ in 0..2 {
            let mut corr = vec![[0.0f32; 2]; n];
            for i in 0..n {
                let pi = self.nodes[i].pos;
                if focused.as_ref().is_some_and(|f| !f.ids.contains(&self.nodes[i].id)) {
                    continue;
                }
                let ri = self.radius_at(i, 1.0) + self.physics.collision * 2.0;
                let (cx, cy) = cell_of(pi);
                for gx in (cx - 1)..=(cx + 1) {
                    for gy in (cy - 1)..=(cy + 1) {
                        let Some(bucket) = self.grid.get(&(gx, gy)) else { continue };
                        for &j in bucket {
                            if j <= i {
                                continue;
                            }
                            if focused.as_ref().is_some_and(|f| !f.ids.contains(&self.nodes[j].id)) {
                                continue;
                            }
                            let pj = self.nodes[j].pos;
                            let rj = self.radius_at(j, 1.0) + self.physics.collision * 2.0;
                            let mut delta = [pi[0] - pj[0], pi[1] - pj[1]];
                            let dist = (delta[0] * delta[0] + delta[1] * delta[1]).sqrt();
                            let both_people = self.nodes[i].kind == NodeKind::Person && self.nodes[j].kind == NodeKind::Person;
                            let min = if both_people { (ri + rj).max(92.0) } else { ri + rj };
                            if dist >= min || (fixed[i] && fixed[j]) {
                                continue;
                            }
                            let push = (min - dist) * if fixed[i] || fixed[j] { 1.0 } else { 0.5 };
                            if dist <= 0.0001 {
                                let angle = unit(hash64(&self.nodes[j].id)) * std::f32::consts::TAU;
                                delta = [angle.cos(), angle.sin()];
                            } else {
                                delta[0] /= dist;
                                delta[1] /= dist;
                            }
                            if !fixed[i] {
                                corr[i][0] += delta[0] * push;
                                corr[i][1] += delta[1] * push;
                            }
                            if !fixed[j] {
                                corr[j][0] -= delta[0] * push;
                                corr[j][1] -= delta[1] * push;
                            }
                        }
                    }
                }
            }
            for (i, node) in self.nodes.iter_mut().enumerate() {
                node.pos[0] += corr[i][0];
                node.pos[1] += corr[i][1];
            }
        }
        self.stats.kinetic = kinetic;
        self.rebuild_grid();
    }

    // -- queries -----------------------------------------------------------

    pub fn node(&self, id: &str) -> Option<&SimNode> {
        self.index.get(id).map(|&i| &self.nodes[i])
    }

    pub fn node_index(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }

    pub fn has_node(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }

    /// Screen radius in points at the resolved camera.
    pub fn screen_radius(&self, i: usize, view: [f32; 2]) -> f32 {
        self.radius_at(i, self.camera_at(view).zoom)
    }

    /// Use the frame's resolved camera. Auto-fitting scans all nodes.
    pub fn radius_at(&self, i: usize, zoom: f32) -> f32 {
        let node = &self.nodes[i];
        let (min, scale) = match node.kind {
            NodeKind::SelfNode => (12.0, 1.26),
            NodeKind::Person => (8.0, if self.display.avatars { 1.58 + 0.14 * node.hot } else { 1.16 }),
            _ => (2.0, 1.20),
        };
        // Avoid turning a tight fan into a solid band at overview zoom.
        // Keep the larger hit target in hit() regardless of the dot size.
        let min = if self.layout == LayoutMode::Branches {
            match node.kind {
                NodeKind::SelfNode => (zoom * 108.0).clamp(7.0, min),
                NodeKind::Person => (zoom * 48.0).clamp(4.0, min),
                NodeKind::Memory | NodeKind::Topic => (zoom * 12.0).clamp(1.3, min),
                _ => min,
            }
        } else { min };
        (node.radius * self.display.node_scale * zoom * scale).clamp(min, 64.0)
    }

    /// Nearest node under a canvas point, generous enough to grab small dots.
    pub fn hit(&self, point: [f32; 2], view: [f32; 2]) -> Option<usize> {
        let camera = self.camera_at(view);
        let world = camera.world(point);
        let (cx, cy) = cell_of(world);
        let mut best: Option<(f32, usize)> = None;
        for gx in (cx - 1)..=(cx + 1) {
            for gy in (cy - 1)..=(cy + 1) {
                let Some(bucket) = self.grid.get(&(gx, gy)) else { continue };
                for &i in bucket {
                    let node = &self.nodes[i];
                    if self.deferred.contains(&node.id) || !self.filter.node_ok(node) || self.subgraph.as_ref().is_some_and(|group| !group.ids.contains(&node.id)) {
                        continue;
                    }
                    let hit_radius = (self.radius_at(i, camera.zoom).max(8.0) / camera.zoom).max(4.0);
                    let dx = world[0] - node.pos[0];
                    let dy = world[1] - node.pos[1];
                    let d = (dx * dx + dy * dy).sqrt();
                    if d <= hit_radius {
                        let score = d / hit_radius;
                        if best.is_none_or(|(b, _)| score < b) {
                            best = Some((score, i));
                        }
                    }
                }
            }
        }
        best.map(|(_, i)| i)
    }

    /// Ids within `hops` of `id`, including `id` itself.
    pub fn neighborhood_within(&self, id: &str, hops: u32) -> HashSet<String> {
        let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
        for edge in &self.edges {
            adjacency.entry(edge.from.as_str()).or_default().push(edge.to.as_str());
            adjacency.entry(edge.to.as_str()).or_default().push(edge.from.as_str());
        }
        let mut ring: HashSet<String> = HashSet::from([id.to_string()]);
        let mut frontier = vec![id.to_string()];
        for _ in 0..hops.max(1) {
            let mut next = Vec::new();
            for current in frontier {
                if let Some(neighbours) = adjacency.get(current.as_str()) {
                    for neighbour in neighbours {
                        if ring.insert((*neighbour).to_string()) {
                            next.push((*neighbour).to_string());
                        }
                    }
                }
            }
            frontier = next;
        }
        ring
    }

    /// Whether the focus mode dims this node.
    pub fn focus_dim(&self, id: &str) -> bool {
        match &self.focus {
            Some(anchor) => !self.neighborhood_within(anchor, self.focus_hops).contains(id),
            None => false,
        }
    }

    /// Drawable alpha for a node after filter/focus/animation.
    pub fn node_alpha(&self, i: usize) -> f32 {
        if self.deferred.contains(&self.nodes[i].id) { return 0.0; }
        self.layout_alpha(i)
    }

    /// The moving tip needs the destination's geometry, still respecting filters.
    pub fn layout_alpha(&self, i: usize) -> f32 {
        let node = &self.nodes[i];
        if !self.filter.node_ok(node) {
            return 0.0;
        }
        if !self.display.orphans && node.degree == 0 && node.kind != NodeKind::SelfNode {
            return 0.0;
        }
        let dim = if self.focus_dim(&node.id) && self.selected.as_deref() != Some(node.id.as_str()) && self.hover.as_deref() != Some(node.id.as_str()) {
            0.16
        } else {
            1.0
        };
        let base_alpha = node.fade * dim;
        let visible = |subgraph: &Option<Subgraph>| subgraph.as_ref().is_none_or(|group| group.ids.contains(&node.id));
        let from = if visible(&self.previous_subgraph) { 1.0 } else { 0.0 };
        let to = if visible(&self.subgraph) { 1.0 } else { 0.0 };
        let t = self.subgraph_fade;
        base_alpha * (from + (to - from) * (t * t * (3.0 - 2.0 * t)))
    }

    /// Visible nodes, viewport-culled.
    pub fn visible_nodes(&self, view: [f32; 2]) -> Vec<usize> {
        let camera = self.camera_at(view);
        let mut out = Vec::new();
        for i in 0..self.nodes.len() {
            if self.node_alpha(i) <= 0.01 {
                continue;
            }
            let screen = camera.screen(self.nodes[i].pos);
            let r = self.radius_at(i, camera.zoom) + 30.0;
            if screen[0] + r < 0.0 || screen[0] - r > view[0] || screen[1] + r < 0.0 || screen[1] - r > view[1] {
                continue;
            }
            out.push(i);
        }
        out
    }

    /// Nodes that get a label, by priority, capped to `budget` (LOD).
    pub fn label_nodes(&self, view: [f32; 2], budget: usize) -> Vec<usize> {
        if !self.display.labels {
            return Vec::new();
        }
        let zoom = self.camera_at(view).zoom;
        let mut rows: Vec<(f32, usize)> = Vec::new();
        for i in self.visible_nodes(view) {
            let node = &self.nodes[i];
            let selected = self.selected.as_deref() == Some(node.id.as_str());
            let hovered = self.hover.as_deref() == Some(node.id.as_str());
            let radius = self.radius_at(i, zoom);
            let mut priority = match node.kind {
                NodeKind::SelfNode => 900.0,
                NodeKind::Person => 700.0,
                NodeKind::Topic => 520.0,
                NodeKind::Candidate | NodeKind::Decision => 430.0,
                NodeKind::Query => 390.0,
                NodeKind::Entity => 350.0,
                NodeKind::Memory => 250.0,
            };
            priority += node.weight.min(50) as f32 + radius * 4.0;
            if selected {
                priority += 1000.0;
            }
            if hovered {
                priority += 800.0;
            }
            let threshold = match node.kind {
                NodeKind::Memory => 0.72,
                _ => 0.3,
            };
            if !(zoom >= threshold || selected || hovered || radius >= 10.0) {
                continue;
            }
            rows.push((priority, i));
        }
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        rows.truncate(budget);
        rows.into_iter().map(|(_, i)| i).collect()
    }

    /// Edge alpha after filtering, focus and reveal.
    pub fn edge_alpha(&self, edge: &SimEdge) -> f32 {
        if !self.display.relationships || !self.filter.edge_on(&edge.kind) {
            return 0.0;
        }
        let (Some(&from), Some(&to)) = (self.index.get(&edge.from), self.index.get(&edge.to)) else { return 0.0 };
        let a = self.node_alpha(from);
        let b = self.node_alpha(to);
        if a <= 0.01 || b <= 0.01 {
            return 0.0;
        }
        let focus = if self.focus_dim(&edge.from) && self.focus_dim(&edge.to) { 0.15 } else { 1.0 };
        edge.reveal * a.min(b) * focus
    }

    /// How strongly an edge is emphasized by hover/selection/pulse.
    pub fn edge_heat(&self, edge: &SimEdge) -> f32 {
        let mut heat = 0.0f32;
        if let Some(hover) = &self.hover {
            if edge.from == *hover || edge.to == *hover {
                heat = heat.max(1.0);
            }
        }
        if let Some(selected) = &self.selected {
            if edge.from == *selected || edge.to == *selected {
                heat = heat.max(0.85);
            }
        }
        heat.max(edge.pulse)
    }

    /// Highlight memories actually used by a retrieval event.
    pub fn pulse_retrieval(&mut self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let set: HashSet<&str> = ids.iter().map(String::as_str).collect();
        for node in &mut self.nodes {
            if set.contains(node.id.as_str()) || ids.iter().any(|id| node.id.ends_with(id.as_str())) {
                node.pulse = 1.0;
            }
        }
        for edge in &mut self.edges {
            if set.contains(edge.from.as_str()) || set.contains(edge.to.as_str()) {
                edge.pulse = edge.pulse.max(0.7);
            }
        }
    }

    /// Wake the simulation (layout/physics change, replay).
    pub fn reheat(&mut self, alpha: f32) {
        self.alpha = self.alpha.max(alpha).clamp(0.0, 1.0);
        self.wake.clear();
    }

    /// Run the physics to rest right away (the "Replay layout" action).
    pub fn settle_now(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let steps = if self.nodes.len() > 1200 { 40 } else if self.nodes.len() > 400 { 90 } else { 160 };
        self.warm_up(steps);
    }

    /// Show the current data with no motion: used while the visualization is
    /// paused, so fresh data still appears but nothing eases or drifts.
    pub fn finish_animations(&mut self) {
        self.subgraph_fade = 1.0;
        if let Some(tween) = self.camera_tween.take() {
            self.camera = Camera { offset: tween.to_offset, zoom: tween.to_zoom, auto_fit: false };
        }
        if let Some(ease) = self.zoom_ease.take() {
            self.camera.zoom = ease.target;
            self.camera.offset = [
                ease.anchor[0] - ease.world[0] * ease.target,
                ease.anchor[1] - ease.world[1] * ease.target,
            ];
        }
        let hover_ring = self.hover.clone().map(|id| self.neighborhood_within(&id, 1)).unwrap_or_default();
        let hover = self.hover.clone();
        let selected = self.selected.clone();
        for node in &mut self.nodes {
            let lit = hover_ring.contains(&node.id)
                || selected.as_deref() == Some(node.id.as_str())
                || hover.as_deref() == Some(node.id.as_str());
            node.fade = 1.0;
            node.pulse = 0.0;
            node.hot = if lit { 1.0 } else { 0.0 };
        }
        for edge in &mut self.edges {
            edge.reveal = 1.0;
            edge.pulse = 0.0;
        }
        self.halt();
    }

    /// Clear per-frame bookkeeping after the window has been hidden or paused.
    pub fn halt(&mut self) {
        self.alpha = 0.0;
        self.wake.clear();
    }
}

/// Base world radius by kind and real degree. No invented importance values:
/// the only inputs are the entity type and the number of stored relations,
/// grown by sqrt(degree) so hubs stand out without one node swallowing the
/// view, then clamped per kind to keep the hierarchy
fn projected_radius(meta: &NodeMeta) -> f32 {
    let radius = base_radius(meta.kind,meta.weight);
    if meta.kind==NodeKind::Topic && meta.subtitle=="folder" { radius+2.0 } else { radius }
}

/// self > person > topic > memory.
pub fn base_radius(kind: NodeKind, weight: u32) -> f32 {
    let growth = (weight as f32).sqrt();
    let radius = match kind {
        NodeKind::SelfNode => 20.0 + growth * 0.35,
        NodeKind::Person => 10.0 + growth * 1.5,
        NodeKind::Topic => 5.0 + growth * 0.9,
        NodeKind::Memory => 2.4 + growth * 0.55,
        NodeKind::Candidate => 5.0 + growth * 1.2,
        NodeKind::Decision | NodeKind::Query => 5.0 + growth * 1.0,
        NodeKind::Entity => 4.5 + growth * 1.2,
    };
    let (min, max) = match kind {
        NodeKind::SelfNode => (20.0, 23.0),
        NodeKind::Person => (10.0, 15.0),
        NodeKind::Topic => (5.0, 8.0),
        NodeKind::Memory => (2.4, 4.8),
        _ => (4.0, 10.0),
    };
    radius.clamp(min, max)
}

fn rest_length(a: NodeKind, b: NodeKind) -> f32 {
    use NodeKind::*;
    match (a, b) {
        (SelfNode, Person) | (Person, SelfNode) => 148.0,
        (SelfNode, Memory) | (Memory, SelfNode) => 120.0,
        (SelfNode, _) | (_, SelfNode) => 130.0,
        (Person, Memory) | (Memory, Person) => 78.0,
        (Person, Topic) | (Topic, Person) => 108.0,
        (Memory, Topic) | (Topic, Memory) => 66.0,
        (Memory, Memory) => 58.0,
        (Person, Person) => 140.0,
        _ => 84.0,
    }
}

fn place_rank(kind: NodeKind) -> u8 {
    match kind {
        NodeKind::SelfNode => 0,
        NodeKind::Person => 1,
        NodeKind::Topic => 2,
        NodeKind::Entity => 3,
        NodeKind::Candidate | NodeKind::Decision => 4,
        NodeKind::Query => 5,
        NodeKind::Memory => 6,
    }
}

/// One event's zoom factor. A notched wheel is normalized per notch (12%);
/// precise/fractional deltas are continuous in points. Both are clamped so a
/// single event can never jump, however large the delta.
pub fn wheel_factor(dy: f32, ticks: Option<f32>) -> f32 {
    let raw = match ticks {
        Some(ticks) if ticks != 0.0 => NOTCH_FACTOR.powf(-ticks),
        _ => (-dy * PRECISE_ZOOM_GAIN).exp(),
    };
    raw.clamp(ZOOM_STEP_CLAMP.0, ZOOM_STEP_CLAMP.1)
}

fn cell_of(p: [f32; 2]) -> (i32, i32) {
    ((p[0] / CELL).floor() as i32, (p[1] / CELL).floor() as i32)
}

/// FNV-1a, stable across runs so headless layouts are deterministic.
fn hash64(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in s.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn unit(hash: u64) -> f32 {
    ((hash >> 11) as f64 / (1u64 << 53) as f64) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(pairs: &[(&str, NodeKind)], edges: &[(&str, &str)]) -> GraphData {
        GraphData {
            revision: 1,
            nodes: pairs.iter().map(|(id, kind)| NodeMeta::new(*id, *kind)).collect(),
            edges: edges.iter().map(|(a, b)| EdgeMeta::new(*a, *b, "link")).collect(),
        }
    }

    #[test]
    fn radius_hierarchy_is_distinct_and_grows_sublinearly() {
        assert!(base_radius(NodeKind::SelfNode, 0) > base_radius(NodeKind::Person, 0));
        assert!(base_radius(NodeKind::Person, 0) > base_radius(NodeKind::Topic, 0));
        assert!(base_radius(NodeKind::Topic, 0) > base_radius(NodeKind::Memory, 0));
        let low = base_radius(NodeKind::Memory, 1);
        let mid = base_radius(NodeKind::Memory, 4);
        let high = base_radius(NodeKind::Memory, 16);
        assert!(mid > low && high > mid, "grows with degree");
        assert!(high - mid < (mid - low) * 2.5, "sqrt, not linear growth");
        assert!(base_radius(NodeKind::Person, 100000) <= 19.0, "clamped");
        assert!(base_radius(NodeKind::Memory, 0) >= 2.4, "never vanishes");
    }

    #[test]
    fn resize_preserves_the_world_center_during_camera_motion() {
        let mut view = GraphView::new();
        view.camera = Camera { offset: [100.0, 100.0], zoom: 1.0, auto_fit: false };
        view.tween_camera(Camera { offset: [300.0, 200.0], zoom: 2.0, auto_fit: false }, 0.32);
        view.resize_camera([800.0, 600.0], [600.0, 500.0]);
        assert_eq!(view.camera.offset, [0.0, 50.0]);
        assert_eq!(view.camera_tween.unwrap().to_offset, [200.0, 150.0]);
        view.finish_animations();
        assert_eq!(view.camera.offset, [200.0, 150.0]);
        assert!(view.camera_tween.is_none());
    }

    #[test]
    fn camera_round_trip() {
        let cam = Camera { offset: [13.0, -7.0], zoom: 1.7, auto_fit: false };
        for p in [[0.0, 0.0], [100.0, -42.0], [-8.5, 17.25]] {
            let back = cam.world(cam.screen(p));
            assert!((back[0] - p[0]).abs() < 1e-3 && (back[1] - p[1]).abs() < 1e-3);
        }
    }

    #[test]
    fn zoom_keeps_the_cursor_point_fixed() {
        let mut cam = Camera::default();
        let cursor = [321.0, 208.0];
        let before = cam.world(cursor);
        cam.zoom_at(1.8, cursor);
        let after = cam.world(cursor);
        assert!((before[0] - after[0]).abs() < 1e-3 && (before[1] - after[1]).abs() < 1e-3);
        assert!(!cam.auto_fit);
    }

    #[test]
    fn wheel_zoom_eases_monotonically_and_holds_the_anchor() {
        let mut view = GraphView::new();
        view.sync(&data(&[("self", NodeKind::SelfNode)], &[]));
        view.alpha = 0.0; // isolate the camera from the force simulation
        let size = [800.0, 600.0];
        view.camera = Camera { offset: [400.0, 300.0], zoom: 1.0, auto_fit: false };
        view.step(0.0); // prime the frame clock
        let cursor = [512.0, 341.0];
        let anchor = view.camera_at(size).world(cursor);
        view.wheel_zoom(-60.0, None, cursor, size);
        let target = view.zoom_ease.expect("ease started").target;
        assert!(target > 1.0);
        let mut last = view.camera.zoom;
        let mut now = 0.0;
        let mut frames = 0;
        while view.zoom_easing() && frames < 240 {
            now += 1.0 / 60.0;
            view.step(now);
            frames += 1;
            assert!(view.camera.zoom >= last - 1e-6, "zoom is monotonic");
            assert!(view.camera.zoom <= target + 1e-6, "never overshoots");
            let under = view.camera_at(size).world(cursor);
            assert!((under[0] - anchor[0]).abs() < 0.01 && (under[1] - anchor[1]).abs() < 0.01, "anchor stays fixed");
            last = view.camera.zoom;
        }
        assert!(!view.zoom_easing(), "ease settles");
        assert!((view.camera.zoom - target).abs() < 1e-4);
        assert!(frames > 3, "must take several frames, got {frames}");
        assert_eq!(view.alpha, 0.0, "the camera never wakes the simulation");
    }

    #[test]
    fn wheel_zoom_normalizes_notches_and_clamps() {
        let mut view = GraphView::new();
        view.sync(&data(&[("self", NodeKind::SelfNode)], &[]));
        let size = [800.0, 600.0];
        view.camera = Camera { offset: [400.0, 300.0], zoom: 1.0, auto_fit: false };
        // One notch is a ~12% step, independent of the raw pixel delta.
        view.wheel_zoom(-120.0, Some(-1.0), [400.0, 300.0], size);
        let target = view.zoom_ease.expect("ease").target;
        assert!((target - 1.12).abs() < 1e-3, "one notch, got {target}");
        // A huge single event is clamped instead of jumping.
        view.zoom_ease = None;
        view.camera.zoom = 1.0;
        view.wheel_zoom(-100000.0, None, [400.0, 300.0], size);
        let target = view.zoom_ease.expect("ease").target;
        assert!(target <= 1.4 + 1e-3, "clamped, got {target}");
        // Many events accumulate into one target, bounded by MAX_ZOOM.
        for _ in 0..60 {
            view.wheel_zoom(-120.0, Some(-1.0), [400.0, 300.0], size);
        }
        assert!(view.zoom_ease.expect("ease").target <= MAX_ZOOM);
    }

    #[test]
    fn subgraph_hides_the_rest_after_the_fade() {
        let mut view = GraphView::new();
        view.sync(&data(&[("a", NodeKind::Person), ("b", NodeKind::Memory), ("c", NodeKind::Memory)], &[("a", "b")]));
        view.set_subgraph(Some(Subgraph { ids: HashSet::from(["a".to_string(), "b".to_string()]), anchor: Some("a".to_string()) }));
        let c = view.node_index("c").unwrap();
        assert!(view.node_alpha(c) > 0.5, "still visible right after the switch");
        let mut now = 0.0;
        for _ in 0..40 {
            now += 1.0 / 60.0;
            view.step(now);
        }
        assert_eq!(view.node_alpha(c), 0.0, "unrelated node is gone");
        assert!(view.node_alpha(view.node_index("a").unwrap()) > 0.9);
    }

    #[test]
    fn focused_layout_never_moves_the_rest() {
        let mut view = GraphView::new();
        view.sync(&data(
            &[("a", NodeKind::Person), ("b", NodeKind::Memory), ("c", NodeKind::Memory), ("d", NodeKind::Person)],
            &[("a", "b"), ("c", "d")],
        ));
        let before_c = view.node("c").unwrap().pos;
        let before_d = view.node("d").unwrap().pos;
        view.set_subgraph(Some(Subgraph { ids: HashSet::from(["a".to_string(), "b".to_string()]), anchor: Some("a".to_string()) }));
        let mut now = 0.0;
        for _ in 0..120 {
            now += 1.0 / 60.0;
            view.step(now);
        }
        assert_eq!(view.node("c").unwrap().pos, before_c, "unfocused node holds still");
        assert_eq!(view.node("d").unwrap().pos, before_d, "unfocused node holds still");
    }

    #[test]
    fn camera_tween_eases_to_the_target_and_stops() {
        let mut view = GraphView::new();
        view.sync(&data(&[("a", NodeKind::Person)], &[]));
        view.step(0.0);
        let from = view.camera_at([800.0, 600.0]);
        view.camera = from;
        let target = Camera { offset: [123.0, 45.0], zoom: 2.0, auto_fit: false };
        view.tween_camera(target, 0.4);
        let mut now = 0.0;
        let mut samples = Vec::new();
        while view.camera_tween.is_some() && samples.len() < 120 {
            now += 1.0 / 60.0;
            view.step(now);
            samples.push(view.camera.zoom);
        }
        assert!(samples.len() > 5, "eased over frames, got {}", samples.len());
        assert!(samples.iter().all(|z| *z >= from.zoom - 1e-4 && *z <= 2.0 + 1e-4), "monotonic between start and target");
        assert!(samples[0] < 2.0 - 1e-3, "no jump on the first frame");
        assert!((view.camera.zoom - 2.0).abs() < 1e-4 && (view.camera.offset[0] - 123.0).abs() < 1e-4);
    }

    #[test]
    fn fit_centers_the_bounds() {
        let cam = Camera::default().fitted(Some(([-100.0, -50.0], [100.0, 50.0])), [800.0, 600.0], 40.0);
        let center = cam.screen([0.0, 0.0]);
        assert!((center[0] - 400.0).abs() < 1e-3 && (center[1] - 300.0).abs() < 1e-3);
        assert!(cam.zoom > 0.0 && cam.zoom <= MAX_ZOOM);
    }

    #[test]
    fn simulation_converges_and_stays_finite() {
        let mut view = GraphView::new();
        let d = data(
            &[("self", NodeKind::SelfNode), ("p1", NodeKind::Person), ("p2", NodeKind::Person), ("m1", NodeKind::Memory), ("m2", NodeKind::Memory)],
            &[("self", "p1"), ("self", "p2"), ("p1", "m1"), ("p2", "m2")],
        );
        view.sync(&d);
        // Warm-up already ran; a few more steps must converge, not drift.
        let mut now = 0.0;
        for _ in 0..400 {
            now += 1.0 / 60.0;
            view.step(now);
        }
        assert_eq!(view.alpha, 0.0, "simulation pauses once converged");
        for node in &view.nodes {
            assert!(node.pos[0].is_finite() && node.pos[1].is_finite());
            assert!(node.pos[0].abs() < 5000.0 && node.pos[1].abs() < 5000.0);
        }
    }

    #[test]
    fn springs_pull_connected_nodes_towards_rest_length() {
        let mut view = GraphView::new();
        let d = data(&[("a", NodeKind::Person), ("b", NodeKind::Memory)], &[("a", "b")]);
        view.sync(&d);
        let mut now = 0.0;
        for _ in 0..600 {
            now += 1.0 / 60.0;
            view.step(now);
        }
        let a = view.node("a").unwrap().pos;
        let b = view.node("b").unwrap().pos;
        let dist = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        let rest = rest_length(NodeKind::Person, NodeKind::Memory);
        assert!((dist - rest).abs() < rest * 0.9, "distance {dist} vs rest {rest}");
    }

    #[test]
    fn collision_separates_overlapping_nodes() {
        let mut view = GraphView::new();
        let d = data(&[("a", NodeKind::Person), ("b", NodeKind::Person)], &[]);
        view.sync(&d);
        let a = view.node_index("a").unwrap();
        let b = view.node_index("b").unwrap();
        let r = view.nodes[a].radius + view.nodes[b].radius;
        view.nodes[a].pos = [0.0, 0.0];
        view.nodes[b].pos = [0.5, 0.0];
        view.alpha = 1.0;
        view.wake = [a, b].into_iter().collect();
        let mut now = 0.0;
        for _ in 0..90 {
            now += 1.0 / 60.0;
            view.step(now);
        }
        let pa = view.nodes[a].pos;
        let pb = view.nodes[b].pos;
        let dist = ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2)).sqrt();
        assert!(dist > r * 0.8, "separated {dist} for radius sum {r}");
    }

    #[test]
    fn sync_keeps_existing_positions() {
        let mut view = GraphView::new();
        let d = data(&[("a", NodeKind::Person), ("b", NodeKind::Person)], &[("a", "b")]);
        view.sync(&d);
        let before = view.node("a").unwrap().pos;
        view.sync(&d);
        assert_eq!(view.node("a").unwrap().pos, before);
    }

    #[test]
    fn hit_test_picks_the_nearest_node() {
        let mut view = GraphView::new();
        let d = data(&[("a", NodeKind::Person), ("b", NodeKind::Memory)], &[]);
        view.sync(&d);
        view.nodes[0].pos = [-100.0, 0.0];
        view.nodes[1].pos = [100.0, 0.0];
        view.rebuild_grid();
        let view_size = [800.0, 600.0];
        // Put the world origin at the viewport center like the fitted camera does.
        view.camera = Camera { offset: [400.0, 300.0], zoom: 1.0, auto_fit: false };
        // b sits at world x=100 -> screen x=500; a at -100 -> screen x=300.
        assert_eq!(view.nodes[view.hit([300.0, 300.0], view_size).unwrap()].id, "a");
        assert_eq!(view.nodes[view.hit([500.0, 300.0], view_size).unwrap()].id, "b");
        assert!(view.hit([0.0, 0.0], view_size).is_none());
    }

    #[test]
    fn label_lod_respects_the_budget_and_priority() {
        let mut view = GraphView::new();
        let mut nodes = vec![("self", NodeKind::SelfNode)];
        for i in 0..40 {
            nodes.push((Box::leak(format!("m{i}").into_boxed_str()) as &str, NodeKind::Memory));
        }
        view.sync(&data(&nodes, &[]));
        view.camera = Camera { offset: [400.0, 300.0], zoom: 1.0, auto_fit: false };
        let labels = view.label_nodes([800.0, 600.0], 12);
        assert_eq!(labels.len(), 12);
        assert_eq!(view.nodes[labels[0]].kind, NodeKind::SelfNode);
    }

    #[test]
    fn filter_hides_kinds_and_search_text() {
        let mut view = GraphView::new();
        view.sync(&data(&[("a", NodeKind::Person), ("b", NodeKind::Memory)], &[]));
        view.filter.toggle_kind(NodeKind::Memory);
        assert_eq!(view.visible_nodes([800.0, 600.0]).len(), 1);
        view.filter.toggle_kind(NodeKind::Memory);
        view.filter.text = "zzz".into();
        assert!(view.visible_nodes([800.0, 600.0]).is_empty());
    }

    #[test]
    fn large_batches_skip_most_reveals_but_keep_the_data() {
        let mut view = GraphView::new();
        view.sync(&data(&[("self", NodeKind::SelfNode)], &[]));
        let mut pairs = vec![("self", NodeKind::SelfNode)];
        for i in 0..40 {
            pairs.push((Box::leak(format!("m{i}").into_boxed_str()) as &str, NodeKind::Memory));
        }
        let edges: Vec<(&str, &str)> = (0..40).map(|i| ("self", pairs[i + 1].0)).collect();
        view.sync(&data(&pairs, &edges));
        assert_eq!(view.nodes.len(), 41, "every node of the batch is in the data");
        let still_revealing = view.nodes.iter().filter(|n| n.fade < 1.0).count();
        assert!(still_revealing <= 1, "a burst reveals at most the self/person nodes, got {still_revealing}");
    }

    #[test]
    fn every_layout_mode_converges_without_nan() {
        for mode in [LayoutMode::Branches, LayoutMode::Organic, LayoutMode::Character, LayoutMode::Radial, LayoutMode::Clustered, LayoutMode::Hierarchy] {
            let mut view = GraphView::new();
            view.layout = mode;
            view.sync(
                &data(
                    &[("self", NodeKind::SelfNode), ("p1", NodeKind::Person), ("p2", NodeKind::Person), ("t1", NodeKind::Topic), ("m1", NodeKind::Memory), ("m2", NodeKind::Memory)],
                    &[("self", "p1"), ("self", "p2"), ("p1", "m1"), ("p2", "m2"), ("m1", "t1")],
                ),
            );
            let mut now = 0.0;
            for _ in 0..240 {
                now += 1.0 / 60.0;
                view.step(now);
            }
            for node in &view.nodes {
                assert!(node.pos[0].is_finite() && node.pos[1].is_finite(), "{mode:?} produced NaN");
            }
        }
    }

    #[test]
    fn focus_dim_only_dims_outside_the_ring() {
        let mut view = GraphView::new();
        view.sync(&data(&[("a", NodeKind::Person), ("b", NodeKind::Memory), ("c", NodeKind::Memory)], &[("a", "b")]));
        view.focus = Some("a".into());
        view.focus_hops = 1;
        assert!(!view.focus_dim("b"));
        assert!(view.focus_dim("c"));
    }
}
