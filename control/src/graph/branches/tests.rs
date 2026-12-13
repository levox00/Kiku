use super::super::{EdgeMeta, GraphData, GraphView, LayoutMode, NodeKind::*, NodeMeta, Subgraph};

fn family(people: usize, folders: usize, topics: usize, facts: usize) -> GraphData {
    let mut g = GraphData {
        revision: 1,
        nodes: vec![NodeMeta::new("self", SelfNode)],
        ..GraphData::default()
    };
    for p in 0..people {
        let person = format!("person:{p}");
        g.nodes.push(NodeMeta::new(&person, Person));
        g.edges.push(EdgeMeta::new("self", &person, "self-person"));
        for f in 0..folders {
            let folder = format!("folder:{p}/{f}");
            let mut item = NodeMeta::new(&folder, Topic);
            item.subtitle = "folder".into();
            item.weight = (topics * facts) as u32;
            g.nodes.push(item);
            g.edges.push(EdgeMeta::new(&person, &folder, "has_folder"));
            for t in 0..topics {
                let topic = format!("folder:{p}/{f}/{t}");
                let mut item = NodeMeta::new(&topic, Topic);
                item.subtitle = "subfolder".into();
                item.weight = facts as u32;
                g.nodes.push(item);
                g.edges.push(EdgeMeta::new(&folder, &topic, "has_folder"));
                for m in 0..facts {
                    let memory = format!("memory:{p}/{f}/{t}/{m}");
                    g.nodes.push(NodeMeta::new(&memory, Memory));
                    g.edges
                        .push(EdgeMeta::new(&topic, &memory, "folder_memory"));
                }
            }
        }
    }
    g
}

fn verify(view: &GraphView, data: &GraphData) {
    let zooms = [
        1.0,
        view.camera_at([340.0, 210.0]).zoom,
        view.camera_at([1000.0, 730.0]).zoom,
    ];
    for e in &data.edges {
        let [x, y] = view.node(&e.from).unwrap().pos;
        let [u, v] = view.node(&e.to).unwrap().pos;
        assert!(u.hypot(v) > x.hypot(y), "folded {} -> {}", e.from, e.to);
    }
    for (i, node) in view.nodes.iter().enumerate() {
        for (j, other) in view.nodes.iter().enumerate().take(i) {
            let distance = (node.pos[0] - other.pos[0]).hypot(node.pos[1] - other.pos[1]);
            for zoom in zooms {
                assert!(
                    distance * zoom >= view.radius_at(i, zoom) + view.radius_at(j, zoom),
                    "{} overlaps {} at {zoom}x",
                    node.id,
                    other.id
                );
            }
        }
    }
}

#[test]
fn folders_never_fold_over_people_or_one_another() {
    for mut graph in [
        family(1, 4, 2, 6),
        family(6, 4, 2, 6),
        family(3, 2, 1, 80),
        family(12, 1, 1, 7),
    ] {
        let mut view = GraphView::new();
        assert_eq!(view.layout, LayoutMode::Branches);
        view.sync(&graph);
        verify(&view, &graph);
        let before: Vec<_> = view.nodes.iter().map(|n| n.pos).collect();
        graph.nodes.reverse();
        graph.edges.reverse();
        graph.revision += 1;
        view.sync(&graph);
        assert_eq!(before, view.nodes.iter().map(|n| n.pos).collect::<Vec<_>>());
        view.settle_now();
        verify(&view, &graph);
    }
}

#[test]
fn branch_growth_keeps_pins_selection_and_camera() {
    let mut view = GraphView::new();
    view.sync(&family(2, 2, 1, 2));
    let person = "person:0";
    let p = view.node_index(person).unwrap();
    let pos = view.nodes[p].pos;
    view.nodes[p].pinned = true;
    view.pinned.insert(person.into());
    view.selected = Some(person.into());
    view.camera.auto_fit = false;
    view.camera.zoom = 1.75;
    let mut graph = family(2, 3, 2, 3);
    graph.revision = 2;
    view.sync(&graph);
    view.settle_now();
    assert_eq!(view.nodes[p].pos, pos);
    assert_eq!(view.selected.as_deref(), Some(person));
    assert_eq!(view.camera.zoom, 1.75);
    verify(&view, &graph);
    let sibling = view.node("person:1").unwrap().pos;
    view.set_subgraph(Some(Subgraph {
        ids: [person, "folder:0/0", "folder:0/1"]
            .map(String::from)
            .into(),
        anchor: Some(person.into()),
    }));
    view.settle_now();
    assert_eq!(view.nodes[p].pos, pos);
    assert_eq!(view.node("person:1").unwrap().pos, sibling);
}

#[test]
fn narrow_folder_keeps_the_anchor_and_children_clear_of_controls() {
    let mut view = GraphView::new();
    view.sync(&family(1, 4, 1, 3));
    let anchor = "folder:0/3/0";
    let ids = [
        "folder:0/3/0",
        "memory:0/3/0/0",
        "memory:0/3/0/1",
        "memory:0/3/0/2",
    ]
    .map(String::from);
    view.set_subgraph(Some(Subgraph {
        ids: ids.clone().into(),
        anchor: Some(anchor.into()),
    }));
    let camera = view.camera_at([360.0, 207.0]);
    for id in ids {
        let i = view.node_index(&id).unwrap();
        let y = camera.screen(view.nodes[i].pos)[1];
        let r = view.radius_at(i, camera.zoom);
        assert!(y - r > 60.0 && y + r < 207.0 - 55.0, "{id} covered at {y}");
    }
}

#[test]
fn legacy_direct_memories_expand_but_cross_links_do_not_assign_an_owner() {
    let mut graph = family(2, 0, 0, 0);
    graph.nodes.push(NodeMeta::new("memory:a", Memory));
    graph
        .edges
        .push(EdgeMeta::new("person:0", "memory:a", "has_memory"));
    graph
        .edges
        .push(EdgeMeta::new("person:1", "memory:a", "retrieved"));
    let mut view = GraphView::new();
    view.sync(&graph);
    let [x, y] = view.node("memory:a").unwrap().pos;
    let [u, v] = view.node("person:0").unwrap().pos;
    assert!(x.hypot(y) > u.hypot(v) && x * u + y * v > 0.0);
    graph.revision += 1;
    graph
        .edges
        .push(EdgeMeta::new("person:1", "memory:a", "has_memory"));
    view.sync(&graph);
    assert!(view.node("memory:a").unwrap().branch.is_none());
}

#[test]
fn coincident_nodes_separate_without_moving_a_pin() {
    let mut view = GraphView::new();
    view.layout = LayoutMode::Organic;
    let data = family(2, 0, 0, 0);
    view.sync(&data);
    let (a, b) = (
        view.node_index("person:0").unwrap(),
        view.node_index("person:1").unwrap(),
    );
    view.nodes[a].pinned = true;
    view.nodes[a].pos = [240.0, 0.0];
    view.nodes[b].pos = view.nodes[a].pos;
    view.nodes[b].vel = [0.0; 2];
    view.physics.repulsion = 0.0;
    view.physics.link_strength = 0.0;
    view.physics.gravity = 0.0;
    view.rebuild_grid();
    view.reheat(1.0);
    view.relax();
    assert_eq!(view.nodes[a].pos, [240.0, 0.0]);
    assert_ne!(view.nodes[a].pos, view.nodes[b].pos);
}
