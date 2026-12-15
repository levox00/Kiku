//! Private per-call speech view. Events and graph snapshots remain text-free
//! with respect to the call feed. Only receipt links may light up a path.
use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Feed {
    job: Option<std::thread::JoinHandle<Option<Value>>>,
    next: f64,
    now: f64,
    data: Value,
    started: HashMap<u64, f64>,
    offset: usize,
    collapsed: bool,
    demo: bool,
    demo_step: usize,
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn string(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn num(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

impl Feed {
    pub(super) fn visible(&self) -> bool {
        self.data["active"] == true
    }
    fn rows(&self) -> &[Value] {
        list(&self.data["rows"])
    }
    fn receipt(&self, row: &Value) -> Option<&Value> {
        list(&self.data["links"])
            .iter()
            .rev()
            .find(|l| l["row"] == row["id"])
    }
    fn elapsed(&self, l: &Value) -> f32 {
        (self.now - self.started.get(&num(&l["id"])).copied().unwrap_or(0.0)) as f32
    }
    fn apply(&mut self, v: Value) {
        if v["id"] != self.data["id"] {
            self.offset = 0;
            self.started.clear();
        }
        let links = list(&v["links"]);
        self.started
            .retain(|id, _| links.iter().any(|l| num(&l["id"]) == *id));
        for l in links {
            self.started.entry(num(&l["id"])).or_insert(self.now);
        }
        if self.offset > 0 {
            if let Some(anchor) = self.rows().iter().rev().nth(self.offset) {
                self.offset = list(&v["rows"])
                    .iter()
                    .rev()
                    .position(|r| r["id"] == anchor["id"])
                    .unwrap_or(0);
            }
        }
        self.data = v;
    }
    fn cards(&self, width: f32) -> Vec<&Value> {
        let count = capacity(width);
        let mut rows = self
            .rows()
            .iter()
            .rev()
            .skip(self.offset)
            .take(count)
            .collect::<Vec<_>>();
        rows.reverse();
        if self.offset == 0 && count > 1 {
            // Give a late receipt a visible origin even after several replies.
            if let Some(source) = list(&self.data["links"])
                .iter()
                .rev()
                .find(|l| self.elapsed(l) < 4.0)
                .and_then(|l| self.rows().iter().find(|r| r["id"] == l["row"]))
            {
                if !rows.contains(&source) && rows.first().is_some_and(|r| r["partial"] != true) {
                    rows[0] = source;
                }
            }
        }
        rows
    }
}
fn capacity(w: f32) -> usize {
    if w >= 855.0 {
        3
    } else if w >= 535.0 {
        2
    } else {
        1
    }
}

pub(super) fn tick(s: &mut State, now: f64, tx: &mut Tx, active: bool) -> bool {
    if !active || (!s.brain_ui.dev && (!(s.joined || s.local.active) || s.offline)) {
        if !s.brain_ui.captions.demo {
            let shown = s.brain_ui.captions.visible();
            s.brain_ui.captions = Feed::default();
            return shown;
        }
        return false;
    }
    if s.brain_ui.captions.demo {
        demo_tick(s, now);
    } else if s.brain_ui.dev {
        return false;
    }
    let f = &mut s.brain_ui.captions;
    f.now = now;
    let mut changed = f.demo;
    if !f.demo {
        if f.job.as_ref().is_some_and(|job| job.is_finished()) {
            let data = f
                .job
                .take()
                .unwrap()
                .join()
                .ok()
                .flatten()
                .unwrap_or_default();
            changed = f.data != data;
            f.apply(data);
            f.next = now + if f.visible() { 0.16 } else { 0.7 };
        }
        if f.job.is_none() && now >= f.next {
            f.job = Some(std::thread::spawn(crate::bridge::brain_captions));
        }
    }
    let moving = s.animations
        && !s.brain_ui.paused
        && !s.brain_ui.system_reduced_motion
        && !s.brain_ui.reduced_motion
        && !f.collapsed
        && (f.rows().iter().any(|r| r["partial"] == true)
            || f.started.values().any(|t| now - t < 4.2));
    tx.wake_after(Duration::from_millis(if moving || f.demo {
        24
    } else if f.job.is_some() {
        32
    } else {
        160
    }));
    changed || moving
}

const NEXT: Icon = Icon {
    name: "next-caption",
    view: 16.0,
    body: r#"<path d="M6 4l4 4-4 4" stroke="currentColor" fill="none"/>"#,
};

fn status(v: &Value) -> &'static str {
    match string(&v["access"]) {
        "available" => "Brain available",
        "restricted" => "Recall restricted",
        "duplex" => "Session memory only",
        "offline" => "Brain unavailable",
        _ => "Checking Brain",
    }
}

fn wave(color: rune::Color, phase: f32) -> El {
    let mut strip = row().h(16.0).center_y().gap(2.0);
    for i in 0..5 {
        let h = 4.0 + (phase + i as f32 * 1.1).sin().abs() * [5., 10., 12., 8., 5.][i];
        strip = strip.child(el().size(2., h).radius(1.).fill(color));
    }
    strip
}

fn subject_id(s: &State, r: &Value) -> String {
    let id = string(&r["person"]);
    if !s.brain_ui.view.has_node(id)
        && let Some(part) = id.strip_prefix("person:")
    {
        return format!("profile:{part}");
    }
    id.into()
}

// A path is useful only when its graph branch really ends at the speaker.
// A private profile never borrows a same-numbered memory from another scope.
fn branch(s: &State, r: &Value, l: &Value) -> Vec<String> {
    let graph = &s.brain_ui.view;
    let person = subject_id(s, r);
    let mut id = string(&l["node"]).to_owned();
    let mut route = vec![];
    while !id.is_empty() && route.len() < 4 && id != person {
        let Some(edge) = graph.edges.iter().find(|edge| {
            edge.to == id
                && matches!(
                    edge.kind.as_str(),
                    "has_folder" | "folder_memory" | "has_memory"
                )
        }) else {
            break;
        };
        route.push(id);
        id = edge.from.clone();
    }
    if id != person {
        route.clear()
    }
    route.push(person);
    route.reverse();
    route
}

fn label(s: &State, r: &Value, l: &Value) -> String {
    let path = branch(s, r, l);
    let labels: Vec<_> = path
        .iter()
        .filter_map(|id| s.brain_ui.view.node(id))
        .filter(|n| n.kind == NodeKind::Topic)
        .map(|n| n.label.split(" · ").next().unwrap_or(""))
        .collect();
    let category = if labels.is_empty() {
        string(&l["category"]).to_owned()
    } else {
        labels.join("  /  ")
    };
    format!(
        "{}  ·  {}",
        if l["review"] == true {
            "In review"
        } else {
            "Linked"
        },
        category
    )
}

fn caption(s: &State, r: &Value, h: f32, w: f32, motion: bool) -> El {
    let f = &s.brain_ui.captions;
    let partial = r["partial"] == true;
    let bot = r["bot"] == true;
    let receipt = f.receipt(r);
    let accent = s.tint.accent();
    let color = if receipt.is_some() {
        review_color(s)
    } else if bot || partial {
        accent
    } else {
        muted()
    };
    let name = string(&r["name"]);
    let mut header = row()
        .w_full()
        .h(22.)
        .center_y()
        .gap(8.)
        .child(portrait(s, &subject_id(s, r), 22.).unwrap_or_else(|| {
            el().size(22., 22.)
                .radius(11.)
                .center()
                .fill(if bot { accent } else { color.alpha(0.15) })
                .child(if bot {
                    icon(&crate::ICON_KIKU, 15.).color(panel())
                } else {
                    text(
                        name.chars()
                            .next()
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string(),
                    )
                    .font(micro())
                    .color(ink())
                })
        }))
        .child(
            text(name.to_string())
                .font(TextStyle::new(13., 650.))
                .color(ink())
                .min_w(0.)
                .grow(1.)
                .max_lines(1)
                .truncate(),
        );
    if partial {
        header = header
            .child(wave(color, if motion { f.now as f32 * 7. } else { 0. }))
            .child(
                text(if string(&r["text"]).is_empty() {
                    "Speaking"
                } else {
                    "Live"
                })
                .font(micro())
                .color(color),
            );
    } else if bot {
        header = header.child(text("Voice").font(micro()).color(color));
    } else {
        header = header.child(text("Transcript").font(micro()).color(dim()));
    }
    let content = string(&r["text"]);
    let mut card = col()
        .key(format!("caption-{}", num(&r["id"])))
        .w(w)
        .h(h)
        .radius(11.)
        .border(
            1.,
            if receipt.is_some() || partial {
                color.alpha(0.57)
            } else {
                rim()
            },
        )
        .fill(if receipt.is_some() || bot || partial {
            panel().mix(color, 0.017)
        } else {
            raised()
        })
        .px(13.)
        .py(10.)
        .gap(6.)
        .child(header)
        .child(
            col()
                .w_full()
                .grow(1.)
                .min_h(0.)
                .scroll(ScrollSpec::default())
                .child(
                    text(if content.is_empty() {
                        "Listening…".to_string()
                    } else {
                        content.to_owned()
                    })
                    .w_full()
                    .font(TextStyle::new(14., 450.))
                    .color(if content.is_empty() { dim() } else { ink() }),
                ),
        );
    if let Some(link) = receipt {
        let description = label(s, r, link);
        card = card.child(
            row()
                .h(16.)
                .center_y()
                .gap(6.)
                .w_full()
                .child(icon(&crate::ICON_BRAIN, 13.).color(color))
                .child(
                    text(description.clone())
                        .font(micro())
                        .color(color)
                        .help(description)
                        .min_w(0.)
                        .grow(1.)
                        .max_lines(1)
                        .truncate(),
                ),
        );
    }
    card
}

fn card_w(width: f32) -> f32 {
    ((width - 24. + 10.) / capacity(width) as f32 - 10.).max(1.)
}

pub(super) fn panel_view(s: &State, view: [f32; 2], height: f32, reduced: bool) -> El {
    let f = &s.brain_ui.captions;
    if !f.visible() {
        return zero();
    }
    let w = view[0];
    let h = if height < 660. { 99. } else { 121. };
    let n = capacity(w);
    let mut strip = col()
        .key("call-captions")
        .w_full()
        .fill(panel())
        .clip_rounded(0.);
    if !f.collapsed {
        let mut group = row().w_full().h(h).px(12.).gap(10.);
        let rows = f.cards(w);
        if rows.is_empty() {
            let description = if f.data["asr"] == false {
                "Speech recognition is off."
            } else {
                "Waiting for speech…"
            };
            group = group.child(
                el().grow(1.)
                    .h(h)
                    .radius(10.)
                    .border(1., line())
                    .center()
                    .child(text(description).font(type_::BODY).color(muted())),
            );
        }
        for r in rows {
            group = group.child(caption(s, r, h, card_w(w), idle_enabled(s, reduced)));
        }
        strip = strip.child(group);
    }
    let mut bar = row().h(42.).w_full().center_y().gap(8.).px(12.);
    if w >= 450. {
        bar = bar.child(icon(&crate::ICON_MIC, 15.).color(ink())).child(
            text("Live captions")
                .font(TextStyle::new(13., 600.))
                .color(ink()),
        );
    }
    let color = if f.data["access"] == "available" {
        s.tint.accent()
    } else {
        muted()
    };
    bar = bar.child(el().size(6., 6.).radius(3.).fill(color)).child(
        text(status(&f.data))
            .font(type_::LABEL)
            .color(color)
            .min_w(0.)
            .grow(1.)
            .max_lines(1)
            .truncate(),
    );
    if f.rows().len() > n {
        let end = f.rows().len().saturating_sub(f.offset);
        if w > 405. {
            bar = bar.child(
                text(if f.offset == 0 {
                    "Latest".to_string()
                } else {
                    format!("{} / {}", end, f.rows().len())
                })
                .font(micro())
                .color(muted()),
            );
        }
        bar = bar
            .child(tool_button(
                s,
                &ICON_CHEVRON_LEFT,
                "Earlier captions",
                false,
                move |st| {
                    let f = &mut st.brain_ui.captions;
                    f.offset = (f.offset + 1).min(f.rows().len().saturating_sub(n));
                    f.collapsed = false;
                },
            ))
            .child(tool_button(s, &NEXT, "Latest captions", false, |st| {
                st.brain_ui.captions.offset = 0;
                st.brain_ui.captions.collapsed = false;
            }));
    }
    strip.child(bar.child(tool_button(
        s,
        if f.collapsed {
            &ICON_CHEVRON_UP
        } else {
            &ICON_CHEVRON_DOWN
        },
        if f.collapsed {
            "Show captions"
        } else {
            "Hide captions"
        },
        false,
        |st| st.brain_ui.captions.collapsed ^= true,
    )))
}

fn lerp(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}
fn halo(pos: [f32; 2], radius: f32, color: rune::Color) -> El {
    el().absolute(pos[0] - radius, pos[1] - radius)
        .size(radius * 2., radius * 2.)
        .radius(radius)
        .border(1.6, color)
}

pub(super) fn threads(s: &State, view: [f32; 2], motion: bool) -> El {
    let f = &s.brain_ui.captions;
    if !f.visible() || f.collapsed || s.brain_ui.drawer {
        return zero();
    }
    let mut layer = el().absolute(0., 0.).w_full().h_full();
    let graph = &s.brain_ui.view;
    let cam = graph.camera_at(view);
    let cw = card_w(view[0]);
    for (col, r) in f.cards(view[0]).iter().enumerate() {
        let receipt = f.receipt(r);
        let who = subject_id(s, r);
        let Some(idx) = graph.node_index(&who) else {
            continue;
        };
        if graph.node_alpha(idx) < 0.1 {
            continue;
        }
        let at = cam.screen(graph.nodes[idx].pos);
        if r["partial"] == true || (r["bot"] == true && num(&r["age"]) < 2100) {
            let radius = graph.radius_at(idx, cam.zoom) + 7.;
            layer = layer.child(halo(at, radius, s.tint.accent()));
            if motion {
                let p = (f.now as f32 * 0.9).fract();
                layer = layer.child(halo(
                    at,
                    radius + 12. * p,
                    s.tint.accent().alpha((1. - p) * 0.45),
                ));
            }
        }
        let Some(link) = receipt else { continue };
        let age = f.elapsed(link);
        if age >= 4.0 {
            continue;
        }
        let route = branch(s, r, link);
        let total = route.len() as f32;
        let progress = if motion {
            (age / 2.1).clamp(0., 1.)
        } else {
            1.
        };
        let alpha = if motion {
            ((4. - age) * 1.25).clamp(0., 1.)
        } else {
            1.
        };
        let tone = review_color(s);
        let mut shape = Shape::new();
        let mut a = [12. + (cw + 10.) * col as f32 + cw * 0.5, view[1]];
        let mut tip = a;
        // Participants outside the inspected scope have a profile, but no
        // visible branch. End at their own root and show only the category.
        if route.len() == 1 && at[0] > 82. && at[0] < view[0] - 82. && at[1] > 72. {
            layer = layer.child(
                el().absolute(at[0] - 76., at[1] - 65.)
                    .size(152., 24.)
                    .radius(12.)
                    .center()
                    .fill(panel())
                    .border(1., tone.alpha(alpha * 0.6))
                    .child(
                        text(string(&link["category"]).to_string())
                            .font(micro())
                            .color(tone.alpha(alpha)),
                    ),
            );
        }
        for (i, id) in route.iter().enumerate() {
            let Some(j) = graph.node_index(id) else { break };
            if graph.node_alpha(j) < 0.05 {
                break;
            }
            let b = cam.screen(graph.nodes[j].pos);
            let d = if i == 0 {
                [a[0], b[1] + (a[1] - b[1]) * 0.35]
            } else {
                links::control(a, b)
            };
            let t = if total == 1. {
                (progress * 1.7).min(1.)
            } else if i == 0 {
                (progress * 2.).min(1.)
            } else {
                ((progress - 0.5) * 2. * (total - 1.) - (i - 1) as f32).clamp(0., 1.)
            };
            let ctrl = lerp(a, d, t);
            tip = lerp(ctrl, lerp(d, b, t), t);
            let path = rune::Path::new().move_to(a).quad_to(ctrl, tip);
            shape = shape
                .stroke_path(&path, 7., LineCap::Round, tone.alpha(alpha * 0.10))
                .stroke_path(&path, 1.65, LineCap::Round, tone.alpha(alpha * 0.9));
            if t < 1. {
                break;
            }
            layer = layer.child(halo(
                b,
                graph.radius_at(j, cam.zoom) + 4.,
                tone.alpha(alpha),
            ));
            a = b;
        }
        layer = layer.child(el().absolute(0., 0.).w_full().h_full().shape(shape));
        if progress < 1. {
            layer = layer
                .child(
                    el().absolute(tip[0] - 8., tip[1] - 8.)
                        .size(16., 16.)
                        .radius(8.)
                        .fill(tone.alpha(0.25)),
                )
                .child(
                    el().absolute(tip[0] - 3., tip[1] - 3.)
                        .size(6., 6.)
                        .radius(3.)
                        .fill(ink()),
                );
        }
    }
    layer
}

pub(crate) fn preview_live(s: &mut State) {
    if !cfg!(debug_assertions) {
        return;
    }
    s.tab = crate::Tab::Brain;
    s.brain_ui.dev = true;
    s.brain_ui.origin = "demo";
    s.brain_ui.captions.demo = true;
    s.identity_name = "Kiku".into();
    if !std::env::args().any(|a| a == "brain-live-mono") {
        s.tint = crate::tint::Tint::parse("#81DFCE").unwrap();
    }
    s.joined = true;
    s.animations = true;
    s.brain_ui.portraits.demo();
    demo_tick(s, 0.);
}

fn demo_tick(s: &mut State, now: f64) {
    let step = 1 + usize::from(now >= 5.6) + usize::from(now >= 12.2);
    if step != s.brain_ui.captions.demo_step {
        s.brain_ui.captions.demo_step = step;
        let mut nodes = vec![];
        let mut edges = vec![];
        for (name, category, sub, items) in [
            ("Alex", "Interests", "Music", vec!["Jazz", "Bass"]),
            ("Alex", "Projects", "Studio", vec!["Acoustic panels"]),
            ("Mika", "Interests", "Art", vec!["Pencil sketches"]),
            (
                "Mika",
                "Preferences",
                "Travel",
                vec!["Night trains", "City breaks"],
            ),
        ] {
            let root = format!("person:{name}");
            let key = format!("folder:{name}-{category}");
            let subkey = format!("folder:{sub}");
            nodes.push(json!({"id":root,"kind":"person","label":name}));
            let weight = items.len()
                + usize::from((sub == "Music" && step >= 2) || (sub == "Art" && step >= 3));
            nodes.push(json!({"id":key,"kind":"topic","subtype":"folder","label":category,"weight":weight}));
            nodes.push(json!({"id":subkey,"kind":"topic","subtype":"subfolder","label":sub,"weight":weight}));
            edges.push(json!({"from":root,"to":key,"kind":"has_folder"}));
            edges.push(json!({"from":key,"to":subkey,"kind":"has_folder"}));
            for item in items {
                let id = format!("memory:{item}");
                nodes.push(json!({"id":id,"kind":"memory","label":item,"status":"active"}));
                edges.push(json!({"from":subkey,"to":id,"kind":"folder_memory"}));
            }
        }
        for (sub, label) in [("Music", "Piano"), ("Art", "Watercolor")]
            .iter()
            .take(step - 1)
        {
            let id = format!("memory:{label}");
            nodes.push(json!({"id":id,"label":label,"kind":"memory","status":"review"}));
            edges.push(json!({"from":format!("folder:{sub}"),"to":id,"kind":"folder_memory"}));
        }
        s.brain
            .apply_snapshot(&json!({"revision":30+step,"nodes":nodes,"edges":edges}));
        s.brain.set_self("Kiku");
    }
    let mut rows = Vec::new();
    let mut links = Vec::new();
    for (i, (start, name, line, stream)) in [
        (0.0, "Alex", "I play piano in a jazz trio.", true),
        (3.4, "Kiku", "Do you play together every week?", false),
        (
            8.2,
            "Mika",
            "I paint their concert posters in watercolor.",
            true,
        ),
        (11.0, "Kiku", "Mika, do you have a favorite poster?", false),
        (16.1, "Alex", "The blue one from our first show!", false),
    ]
    .iter()
    .enumerate()
    {
        if now < *start {
            continue;
        }
        let age = now - start;
        let bot = *name == "Kiku";
        let part = *stream && age < 2.4;
        let content = if part {
            let words = line.split_whitespace();
            let count = (age / 2.4 * words.clone().count() as f64).floor() as usize;
            words.take(count).collect::<Vec<_>>().join(" ")
        } else {
            line.to_string()
        };
        let person = if bot {
            "self".to_string()
        } else {
            format!("person:{name}")
        };
        rows.push(json!({"id":i+1,"name":name,"text":content,"bot":bot,"partial":part,"person":person,"age":(age*1000.) as u64}));
    }
    if step >= 2 {
        links.push(
            json!({"id":10,"row":1,"node":"memory:Piano","category":"Interests","review":true}),
        );
    }
    if step >= 3 {
        links.push(json!({"id":11,"row":3,"node":"memory:Watercolor","category":"Interests","review":true}));
    }
    let f = &mut s.brain_ui.captions;
    f.now = now;
    f.apply(json!({"active":true,"id":"demo","rows":rows,"links":links,"asr":true,"access":"available"}));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_evidence_has_an_origin_but_never_moves_the_history_reader() {
        let mut f = Feed::default();
        let data = json!({"id":"one","active":true,"rows":[{"id":1},{"id":2},{"id":3},{"id":4}],
          "links":[{"id":5,"row":1}]});
        f.apply(data.clone());
        assert_eq!(f.cards(980.)[0]["id"], 1);
        f.now = 4.5;
        f.apply(data);
        assert_eq!(f.cards(980.)[0]["id"], 2);
        f.offset = 2;
        f.apply(
            json!({"id":"one","active":true,"rows":[{"id":1},{"id":2},{"id":3},{"id":4},{"id":6}]}),
        );
        assert_eq!(f.cards(400.)[0]["id"], 2);
        f.apply(json!({"id":"two","active":true,"rows":[]}));
        assert_eq!(f.offset, 0);
        assert!(f.started.is_empty());
    }
    #[test]
    fn evidence_must_end_at_the_right_person_even_in_reduced_motion() {
        let mut s = State::default();
        s.brain_ui.reduced_motion = true;
        demo_tick(&mut s, 14.4);
        s.brain_ui.view.sync(&s.brain.graph().data());
        let f = &s.brain_ui.captions;
        let alex = &f.rows()[0];
        let mika = &f.rows()[2];
        let link = f.receipt(mika).unwrap();
        assert_eq!(
            branch(&s, mika, link),
            [
                "person:Mika",
                "folder:Mika-Interests",
                "folder:Art",
                "memory:Watercolor"
            ]
        );
        assert_eq!(branch(&s, alex, link), ["person:Alex"]);
        assert!(!idle_enabled(&s, false));
        assert!(label(&s, mika, link).contains("Interests  /  Art"));
    }
    #[test]
    fn captions_fit_small_and_large_windows_and_keep_the_canvas_available() {
        fn scene(s: &State, cx: &mut Cx<State>) -> El {
            let (w, h) = cx.window_size();
            col()
                .w_full()
                .h_full()
                .child(el().key("graph-space").grow(1.).min_h(0.).w_full())
                .child(panel_view(s, [w, h], h, true))
        }
        for (width, count) in [(360., 1), (630., 2), (970., 3)] {
            let mut s = State::default();
            demo_tick(&mut s, 14.4);
            let mut rt = rune::Runtime::new(s, scene, (width, 600.), rune::Env::new(true, 1.));
            rt.frame(0.);
            let mut prev = 0.;
            for id in (5 - count)..=4 {
                let [x, _, w, _] = rt
                    .presented(&format!("caption-{id}"))
                    .unwrap_or_else(|| panic!("missing {id} at {width}"))
                    .0;
                assert!(x >= prev && x + w <= width + 0.5);
                prev = x + w;
            }
            assert!(rt.presented("graph-space").unwrap().0[3] > 440.);
            rt.update(|st, _| st.brain_ui.captions.collapsed = true);
            // presented() includes elements still exiting the scene.
            rt.frame(0.1);
            rt.frame(0.6);
            assert!(rt.presented("graph-space").unwrap().0[3] > 540.);
            assert!(rt.presented("caption-4").is_none());
        }
    }
}
