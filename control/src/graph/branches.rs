//! A radial hierarchy for the ownership part of Brain. Target positions
//! are computed on snapshot changes, never during drawing or hit-testing.
use super::{GraphView, NodeKind};
use std::f32::consts::TAU;
#[cfg(test)]
mod tests;

pub(super) fn targets(view: &GraphView) -> Vec<Option<[f32; 2]>> {
    use NodeKind::{Memory, Person, SelfNode, Topic};
    let nodes = &view.nodes;
    let n = nodes.len();
    let mut target = vec![None; n];
    let Some(center) = nodes.iter().position(|p| p.kind == SelfNode) else {
        return target;
    };
    target[center] = Some([0.0; 2]);
    // The reducer may sort undirected endpoints. Folder edges, by contrast,
    // have explicit direction. Do not assign shared memories to a random owner.
    let mut parents = vec![None; n];
    let mut shared = vec![false; n];
    for edge in &view.edges {
        let (Some(a), Some(b)) = (view.node_index(&edge.from), view.node_index(&edge.to)) else {
            continue;
        };
        let (parent, child) = match (nodes[a].kind, nodes[b].kind, edge.kind.as_str()) {
            (Person | Topic, Topic, "has_folder") | (Topic, Memory, "folder_memory") => (a, b),
            (Person, Memory, "has_memory" | "memory" | "reference") => (a, b),
            (Memory, Person, "has_memory" | "memory" | "reference") => (b, a),
            _ => continue,
        };
        shared[child] |= parents[child].is_some_and(|p| p != parent);
        parents[child] = Some(parent);
    }
    let mut children = vec![Vec::new(); n];
    for (i, node) in nodes.iter().enumerate() {
        if node.kind == Person {
            children[center].push(i);
        } else if let Some(owner) = parents[i]
            && !shared[i]
        {
            children[owner].push(i);
        }
    }
    // A unique parent per child guarantees that cycles can only be in
    // detached components. They remain in the ordinary force simulation.
    let mut order = vec![center];
    let mut at = 0;
    while at < order.len() {
        let group = &mut children[order[at]];
        group.sort_unstable_by_key(|&i| &nodes[i].id);
        order.extend(group.iter().copied());
        at += 1;
    }
    // Reserve room for descendant leaves, and enough arc for small folders.
    let mut weight = vec![1.0_f32; n];
    for &i in order.iter().rev() {
        let minimum = match nodes[i].kind {
            Person => 5.0,
            Topic => 2.5,
            _ => 1.0,
        };
        weight[i] = children[i]
            .iter()
            .map(|&j| weight[j])
            .sum::<f32>()
            .max(minimum);
    }

    // One person gets a forward-facing fan beside the AI. For multiple
    // people, fan out from the center with a small gap between owners.
    let people = children[center].len();
    let offset = if people == 1 { 145.0 } else { 0.0 };
    let mut radius = vec![0.0_f32; n];
    let mut angle = vec![0.0_f32; n];
    let mut span = vec![0.0_f32; n];
    span[center] = TAU;
    let mut lane = 0;
    for &i in &order {
        let group = &children[i];
        if group.is_empty() {
            continue;
        }
        let total: f32 = group.iter().map(|&j| weight[j]).sum();
        let mut start = angle[i] - span[i] * 0.5;
        for &j in group {
            // Reserve half the overview for equal-sized identity sectors so
            // that a single prolific person cannot swallow the others.
            let fraction = weight[j] / total;
            let share = if i == center {
                0.5 / people as f32 + 0.5 * fraction
            } else {
                fraction
            };
            let width = span[i] * share;
            let a = start + width * 0.5;
            start += width;
            angle[j] = a;
            span[j] = if i == center {
                (width * 0.91).min(2.40)
            } else {
                width
            };
            let distance = if i == center {
                (people as f32 * 112.0 / TAU).max(190.0) - offset
            } else if nodes[j].kind == Memory {
                // In dense leaf groups alternate nearby rays across several
                // rings to keep the graph compact.
                let base = radius[i] + 106.0;
                let rows = (40.0 / (base * width)).ceil().max(1.0) as usize;
                let distance = base + (lane % rows) as f32 * 48.0;
                lane += 1;
                distance
            } else {
                (radius[i] + 128.0).max(54.0 / width)
            };
            radius[j] = distance;
            target[j] = Some([offset + distance * a.cos(), distance * a.sin()]);
        }
    }
    target
}
