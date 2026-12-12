//! Connections use the same screen-space curve for drawing and picking.
//! Keep identity across live snapshots, never a row index or a copy of the label.
use super::*;
use graph::SimEdge;

pub(super) struct Preview {
    from: String,
    to: String,
    kind: String,
    pub(super) locked: bool,
}

impl Preview {
    pub(super) fn matches(&self, edge: &SimEdge) -> bool {
        self.from == edge.from && self.to == edge.to && self.kind == edge.kind
    }

    pub(super) fn includes(&self, id: &str) -> bool {
        self.from == id || self.to == id
    }
}

pub(super) fn bend(length: f32) -> f32 {
    (length * 0.115).min(34.0)
}

pub(super) fn control(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx.hypot(dy);
    let offset = bend(length) / length.max(0.001);
    [a[0] + dx * 0.5 - dy * offset, a[1] + dy * 0.5 + dx * offset]
}

fn distance_sq(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    // The control point sits on the perpendicular bisector, so the projection
    // onto the chord gives the Bézier parameter without sampling the path.
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1.0 {
        return f32::INFINITY;
    }
    let t = ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len_sq;
    if !(0.0..=1.0).contains(&t) {
        return f32::INFINITY;
    }
    let c = control(a, b);
    let delta =
        |i: usize| (1.0 - t).powi(2) * a[i] + 2.0 * t * (1.0 - t) * c[i] + t * t * b[i] - p[i];
    delta(0).powi(2) + delta(1).powi(2)
}

pub(super) fn at(graph: &GraphView, point: [f32; 2], view: [f32; 2]) -> Option<Preview> {
    if !graph.display.relationships || graph.subgraph_fade < 0.99 || graph.camera_tween.is_some() {
        return None;
    }
    let camera = graph.camera_at(view);
    let mut best = 7.0_f32.powi(2);
    let mut closest = None;
    for edge in &graph.edges {
        if edge.reveal < 0.99 {
            continue;
        }
        let (Some(a), Some(b)) = (graph.node(&edge.from), graph.node(&edge.to)) else {
            continue;
        };
        let (a, b) = (camera.screen(a.pos), camera.screen(b.pos));
        // At most 17 points of bow and 7 points of hit tolerance.
        if (0..2).any(|i| point[i] < a[i].min(b[i]) - 24.0 || point[i] > a[i].max(b[i]) + 24.0) {
            continue;
        }
        let distance = distance_sq(point, a, b);
        if distance < best && graph.edge_alpha(edge) > 0.15 {
            best = distance;
            closest = Some(edge);
        }
    }
    closest.map(|edge| Preview {
        from: edge.from.clone(),
        to: edge.to.clone(),
        kind: edge.kind.clone(),
        locked: false,
    })
}

pub(super) fn can_pick(ui: &BrainUi) -> bool {
    ui.panel.is_none()
        && ui.context.is_none()
        && !ui.drawer
        && ui.memory_focus.is_none()
        && ui.notice.is_empty()
        && ui.view.dragging.is_none()
        && !ui.view.panning
}

pub(super) fn hover(s: &mut State, ev: PointerEvent, overlay: bool) {
    let point = [ev.x, ev.y];
    let view = [ev.w, ev.h];
    let blocked = (overlay && ev.x > ev.w - INSPECTOR_DEFAULT - 8.0)
        || chrome_rects(s, view)
            .iter()
            .any(|r| overlap(r, &[ev.x, ev.y, 1.0, 1.0], 0.0));
    let ui = &mut s.brain_ui;
    ui.pointer = point;
    let locked = ui.link.as_ref().is_some_and(|p| p.locked);
    if ui.view.panning {
        return;
    }
    if blocked || ui.view.dragging.is_some() || ui.context.is_some() {
        if !locked {
            ui.link = None;
        }
        if !overlay {
            ui.view.hover = None;
        }
        return;
    }
    ui.view.hover = ui
        .view
        .hit(point, view)
        .map(|i| ui.view.nodes[i].id.clone());
    if !locked {
        ui.link = if ui.view.hover.is_none() && can_pick(ui) && !overlay {
            at(&ui.view, point, view)
        } else {
            None
        };
    }
}

pub(super) fn add_memory_labels(view: &GraphView, labels: &mut Vec<usize>) {
    if !view.display.labels || !view.display.relationships {
        return;
    }
    let Some(id) = view.hover.as_deref() else {
        return;
    };
    if !view
        .node(id)
        .is_some_and(|node| node.kind == NodeKind::Person)
    {
        return;
    }
    let limit = labels.len() + 8;
    for edge in &view.edges {
        let other = if edge.from == id {
            &edge.to
        } else if edge.to == id {
            &edge.from
        } else {
            continue;
        };
        if let Some(i) = view.node_index(other)
            && view.nodes[i].kind == NodeKind::Memory
            && view.edge_alpha(edge) > 0.15
            && !labels.contains(&i)
        {
            labels.push(i);
            if labels.len() == limit {
                break;
            }
        }
    }
}

pub(super) fn bounds(view: [f32; 2]) -> [f32; 4] {
    let lift = if view[0] < 580.0 { 52.0 } else { 0.0 };
    let height = if view[1] < 340.0 { 50.0 } else { 86.0 };
    [
        14.0,
        (view[1] - 14.0 - height - lift).max(4.0),
        (view[0] - 28.0).clamp(1.0, 336.0),
        height,
    ]
}

fn endpoint(s: &State, key: &'static str, id: &str, locked: bool) -> El {
    let Some(node) = s.brain_ui.view.node(id) else {
        return zero();
    };
    let label = graph_label(&node.label, node.kind);
    let face = portrait(s, id, 23.0).unwrap_or_else(|| {
        let glyph = match node.kind {
            NodeKind::SelfNode => icon(&crate::ICON_KIKU, 17.0).color(panel()),
            NodeKind::Person => text(
                label
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string(),
            )
            .font(micro())
            .color(panel()),
            _ => icon(&crate::ICON_BRAIN, 15.0).color(panel()),
        };
        el().size(23.0, 23.0)
            .radius(11.5)
            .center()
            .fill(s.tint.accent())
            .child(glyph)
    });
    let button = row()
        .key(key)
        .min_w(0.0)
        .grow(1.0)
        .h(36.0)
        .px(7.0)
        .center_y()
        .gap(7.0)
        .radius(8.0)
        .fill(raised())
        .border(1.0, rim())
        .child(face)
        .child(
            text(label.clone())
                .min_w(0.0)
                .grow(1.0)
                .max_lines(1)
                .truncate()
                .font(type_::LABEL)
                .color(ink()),
        );
    if !locked {
        return button;
    }
    let id = id.to_owned();
    pressable(
        button
            .label(format!("Open {label}"))
            .help(label)
            .on_press(move |st: &mut State| {
                if st.brain_ui.view.has_node(&id) {
                    st.brain_ui.view.selected = Some(id.clone());
                    activate_node(st, &id);
                }
            }),
    )
}

pub(super) fn card(s: &State, view: [f32; 2], edge: &SimEdge) -> El {
    let [x, y, w, h] = bounds(view);
    let locked = s.brain_ui.link.as_ref().is_some_and(|p| p.locked);
    let compact = view[1] < 340.0;
    let close = || {
        pressable(
            el().key("link-close")
                .size(22.0, 22.0)
                .radius(6.0)
                .center()
                .label("Close connection")
                .on_press(|st: &mut State| st.brain_ui.link = None)
                .child(icon(&ICON_CLOSE, 12.0).color(ink())),
        )
    };
    let hint = || {
        text(if locked {
            "Choose what to open"
        } else {
            "Click line to pin"
        })
        .font(micro())
        .color(muted())
    };
    // Show the AI or person before their memory, regardless of internal ID order.
    let rank = |id: &str| match s.brain_ui.view.node(id).map(|n| n.kind) {
        Some(NodeKind::SelfNode) => 0,
        Some(NodeKind::Person) => 1,
        _ => 2,
    };
    let from = endpoint(s, "link-from", &edge.from, locked);
    let to = endpoint(s, "link-to", &edge.to, locked);
    let (left, right) = if rank(&edge.from) <= rank(&edge.to) {
        (from, to)
    } else {
        (to, from)
    };
    let mut body = col()
        .key("link-preview")
        .transition(crate::page_transition(!idle_enabled(
            s,
            s.brain_ui.system_reduced_motion,
        )))
        .absolute(x, y)
        .size(w, h)
        .padding(if compact { 6.0 } else { 10.0 })
        .gap(6.0)
        .radius(13.0)
        .fill(panel())
        .border(1.0, rim())
        .shadow(7.0, 20.0, base().alpha(0.65))
        .child(crate::panel_surface(s, 13.0, "link-texture"));
    let mut choices = row()
        .w_full()
        .center_y()
        .gap(5.0)
        .child(left)
        .child(el().size(12.0, 1.0).fill(s.tint.accent().alpha(0.65)))
        .child(right);
    if compact {
        choices = choices.child(if locked { close() } else { hint() });
    } else {
        let title = match edge.kind.as_str() {
            "self-person" | "self_person" | "seen" => "Profiles",
            "memory" => "Linked memory",
            "retrieved" => "Retrieval",
            "candidate" => "Review",
            "reference" => "Reference",
            "resolution" => "Resolution",
            _ => "Connection",
        };
        let mut header = row()
            .w_full()
            .h(22.0)
            .center_y()
            .gap(7.0)
            .child(icon(&crate::ICON_BRAIN, 14.0).color(s.tint.accent()))
            .child(text(title).font(type_::LABEL).color(ink()))
            .child(el().grow(1.0))
            .child(hint());
        if locked {
            header = header.child(close());
        }
        body = body.child(header);
    }
    let body = body.child(choices);
    if locked {
        body.on_drag(|_: &mut State, _: &mut Drag, _: &mut Tx| {})
    } else {
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graph::{EdgeMeta, GraphData, NodeMeta};

    fn sample() -> State {
        let mut s = State::default();
        s.brain_ui.dev = true;
        s.animations = false;
        let g = &mut s.brain_ui.view;
        g.sync(&GraphData {
            revision: 1,
            nodes: vec![
                NodeMeta::new("person:a", NodeKind::Person),
                NodeMeta::new("memory:b", NodeKind::Memory),
            ],
            edges: vec![EdgeMeta::new("person:a", "memory:b", "memory")],
        });
        g.camera.auto_fit = false;
        // sync sorts undirected endpoints by ID. The memory starts this curve.
        assert_eq!(g.edges[0].from, "memory:b");
        g.nodes[1].pos = [200.0, 200.0];
        g.nodes[0].pos = [600.0, 200.0];
        s
    }

    fn scene(s: &State, _: &mut Cx<State>) -> El {
        graph_area(s, [800.0, 600.0], false, false)
    }

    #[test]
    fn only_visible_curves_are_pickable_and_labels_obey_filters() {
        let mut s = sample();
        let g = &mut s.brain_ui.view;
        let view = [800.0, 600.0];
        let midpoint = [400.0, 217.0];
        assert!(at(g, [400.0, 200.0], view).is_none());
        assert!(at(g, midpoint, view).unwrap().matches(&g.edges[0]));
        assert!(at(g, [400.0, 224.1], view).is_none());
        assert!(distance_sq(midpoint, midpoint, midpoint).is_infinite());
        g.hover = Some("person:a".into());
        let mut labels = vec![0];
        add_memory_labels(g, &mut labels);
        assert_eq!(labels, vec![0, 1]);
        labels.clear();
        g.display.labels = false;
        add_memory_labels(g, &mut labels);
        assert!(labels.is_empty());
        g.display.labels = true;
        g.filter.hidden_edges.insert("memory".into());
        add_memory_labels(g, &mut labels);
        assert!(labels.is_empty());
        assert!(at(g, midpoint, view).is_none());
        g.filter.hidden_edges.clear();
        g.display.relationships = false;
        assert!(at(g, midpoint, view).is_none());
        g.display.relationships = true;
        g.edges[0].reveal = 0.1;
        assert!(at(g, midpoint, view).is_none());
    }

    #[test]
    fn preview_pins_then_opens_a_memory_without_changing_levels() {
        let mut rt = rune::Runtime::new(sample(), scene, (800.0, 600.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        rt.pointer_move(400.0, 217.0);
        rt.frame(0.1);
        assert!(rt.presented("link-preview").is_some());
        assert!(rt.presented("link-close").is_none());
        rt.pointer_down(400.0, 217.0);
        rt.frame(0.15);
        assert!(rt.presented("link-preview").is_some());
        rt.pointer_up(400.0, 217.0);
        rt.frame(0.2);
        assert!(rt.presented("link-close").is_some());
        let [x, y, w, h] = rt.presented("link-from").unwrap().0;
        let (x, y) = (x + w * 0.5, y + h * 0.5);
        rt.pointer_move(x, y);
        rt.frame(0.3);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.4);
        assert!(rt.presented("memory-inline").is_some());
        assert!(rt.state.brain_ui.link.is_none());
        assert_eq!(rt.state.brain_ui.memory_focus.as_deref(), Some("memory:b"));
        assert_eq!(rt.state.brain_ui.level, FocusLevel::Overview);
    }

    #[test]
    fn dragging_from_a_link_pans_even_when_returning_to_the_start() {
        let mut rt = rune::Runtime::new(sample(), scene, (800.0, 600.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        rt.pointer_down(400.0, 217.0);
        rt.pointer_move(420.0, 247.0);
        rt.frame(0.1);
        assert_eq!(rt.state.brain_ui.view.camera.offset, [20.0, 30.0]);
        rt.pointer_move(400.0, 217.0);
        rt.pointer_up(400.0, 217.0);
        rt.frame(0.2);
        assert!(rt.state.brain_ui.link.is_none());
        assert_eq!(rt.state.brain_ui.view.camera.offset, [0.0, 0.0]);
        rt.pointer_down(400.0, 217.0);
        rt.pointer_up(400.0, 217.0);
        rt.frame(0.3);
        assert!(rt.state.brain_ui.link.as_ref().unwrap().locked);
        escape(&mut rt.state);
        assert!(rt.state.brain_ui.link.is_none());
    }

    #[test]
    fn horizontal_zoom_keeps_canvas_center_fixed() {
        let mut rt = rune::Runtime::new(sample(), scene, (800.0, 600.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        let [x, y, w, h] = rt.presented("zoom-scrub").unwrap().0;
        let (x, y) = (x + w * 0.5, y + h * 0.5);
        rt.pointer_down(x, y);
        rt.pointer_move(x + 110.0, y + 15.0);
        rt.pointer_up(x + 110.0, y + 15.0);
        rt.frame(0.1);
        let camera = rt.state.brain_ui.view.camera;
        assert!((camera.zoom - 2.0).abs() < 0.001);
        assert_eq!(camera.world([400.0, 300.0]), [400.0, 300.0]);
    }
}
