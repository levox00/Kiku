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
    arrivals: HashMap<String, Arrival>,
    offset: usize,
    collapsed: bool,
    history: bool,
    appeared: HashMap<u64, f64>,
    sampled: f64,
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
            self.arrivals.clear();
            self.appeared.clear();
            self.history = false;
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
        let rows = list(&v["rows"]);
        self.appeared
            .retain(|id, _| rows.iter().any(|r| num(&r["id"]) == *id));
        for row in rows {
            self.appeared.entry(num(&row["id"])).or_insert(self.now);
        }
        self.sampled = self.now;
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
    let moving =
        s.animations
            && !s.brain_ui.paused
            && !s.brain_ui.system_reduced_motion
            && !s.brain_ui.reduced_motion
            && !f.collapsed
            && (f.rows().iter().any(|r| {
                r["partial"] == true || (HOLD - 0.2..HOLD + EXIT + 0.1).contains(&f.age(r))
            }) || f.appeared.values().any(|t| now - t < 0.3)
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

const CC: Icon = Icon {
    name: "closed-captions",
    view: 20.,
    body: r#"<rect x="1.5" y="3.5" width="17" height="13" rx="3" fill="none" stroke="currentColor"/><path d="M8.5 8a2.5 2.5 0 1 0 0 4M15 8a2.5 2.5 0 1 0 0 4" stroke="currentColor" fill="none"/>"#,
};

const NEXT: Icon = Icon {
    name: "next-caption",
    view: 16.0,
    body: r#"<path d="M6 4l4 4-4 4" stroke="currentColor" fill="none"/>"#,
};

fn builder_status(v: &Value) -> &'static str {
    match string(&v["builder"]) {
        "pending" => "Brain queued",
        "processing" => "Brain checking…",
        "empty" => "No new facts",
        "checked" => "Brain checked",
        "filtered" => "No eligible facts",
        "review" => "Awaiting review",
        "linked" => "Evidence linked",
        "retry" => "Check delayed",
        "blocked" => "Check blocked",
        _ => "",
    }
}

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
    let person = subject_id(s, r);
    let route = owner_path(&s.brain_ui.view, string(&l["node"]));
    if route.first().is_some_and(|root| root == "self") && l["category"] == "Slang" {
        return std::iter::once(person).chain(route).collect();
    }
    if route.first() == Some(&person) {
        route
    } else {
        vec![person]
    }
}

fn owner_path(graph: &GraphView, node: &str) -> Vec<String> {
    let mut id = node.to_owned();
    let mut route = vec![];
    while !id.is_empty()
        && route.len() < 4
        && !id.starts_with("person:")
        && !id.starts_with("profile:")
    {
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
    route.push(id);
    route.reverse();
    route
}

// The graph snapshot and the evidence receipt are independent. Reserve the
// layout slot immediately, but start the flight only once both are present.
const TRAVEL: f32 = 2.1;
const RECEIPT_WAIT: f64 = 3.0; // one 1.8 s poll plus local IPC

struct Arrival {
    path: Vec<String>,
    deadline: f64,
    link: Option<u64>,
}

fn animated(s: &State) -> bool {
    let ui = &s.brain_ui;
    idle_enabled(s, ui.system_reduced_motion)
        && ui.animate_new
        && ui.animate_edges
        && !ui.drawer
        && ui.captions.visible()
        && !ui.captions.collapsed
}

pub(super) fn new_memories(s: &State, data: &graph::GraphData) -> Vec<String> {
    let graph = &s.brain_ui.view;
    if !animated(s) || graph.nodes.is_empty() || s.brain_ui.captions.rows().is_empty() {
        return Vec::new();
    }
    data.nodes
        .iter()
        .filter(|n| {
            matches!(n.kind, NodeKind::Memory | NodeKind::Candidate)
                && n.id.starts_with("memory:")
                && !graph.has_node(&n.id)
        })
        .map(|n| n.id.clone())
        .collect()
}

pub(super) fn prepare(s: &mut State, incoming: Vec<String>) {
    for id in incoming {
        let path = owner_path(&s.brain_ui.view, &id);
        if path.len() < 2
            || !s
                .brain_ui
                .captions
                .rows()
                .iter()
                .any(|r| r["bot"] != true && (path[0] == "self" || string(&r["person"]) == path[0]))
        {
            continue;
        }
        let f = &mut s.brain_ui.captions;
        f.arrivals.insert(
            id,
            Arrival {
                path,
                deadline: f.now + RECEIPT_WAIT,
                link: None,
            },
        );
    }
}

// Expiry, deletion, loss of a receipt or disabling motion must never leave a
// point invisible. No changes are made to Brain's data or review status.
pub(super) fn advance(s: &mut State) -> bool {
    let animate = animated(s);
    let ui = &mut s.brain_ui;
    let f = &mut ui.captions;
    let graph = &mut ui.view;
    if !animate {
        f.arrivals.clear();
    }
    if f.arrivals.is_empty() && graph.deferred.is_empty() {
        return false;
    }
    let links = list(&f.data["links"]);
    let rows = list(&f.data["rows"]);
    f.arrivals.retain(|id, a| {
        if !graph.has_node(id) {
            return false;
        }
        let matching = links.iter().find(|l| {
            string(&l["node"]) == id
                && a.link.is_none_or(|key| num(&l["id"]) == key)
                && rows.iter().any(|r| {
                    r["id"] == l["row"]
                        && (string(&r["person"]) == a.path[0]
                            || (a.path[0] == "self"
                                && l["category"] == "Slang"
                                && r["bot"] != true))
                })
        });
        if let Some(l) = matching {
            let key = num(&l["id"]);
            if a.link.is_none() {
                a.link = Some(key);
                f.started.insert(key, f.now);
            }
            return f
                .started
                .get(&key)
                .is_some_and(|t| ((f.now - t) as f32) < TRAVEL);
        }
        a.link.is_none() && f.now < a.deadline
    });
    let changed = graph.deferred.len() != f.arrivals.len()
        || f.arrivals.keys().any(|id| !graph.deferred.contains(id));
    if changed {
        graph.deferred.clear();
        graph.deferred.extend(f.arrivals.keys().cloned());
    }
    changed
}

impl Feed {
    pub(super) fn folder_count(&self, id: &str, total: u32) -> u32 {
        total.saturating_sub(
            self.arrivals
                .values()
                .filter(|a| a.path.iter().any(|p| p == id))
                .count() as u32,
        )
    }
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

fn reply_phase(phase: &str) -> &'static str {
    match phase {
        "listening" => "Listening",
        "mic" => "Mic active",
        "hearing" => "Speech detected",
        "transcribing" => "Transcribing",
        "drafting" => "Drafting reply",
        "preparing" => "Preparing reply",
        "waiting" => "Waiting for response",
        "generating" => "Generating reply",
        "voice" => "Preparing voice",
        "speaking" => "Speaking",
        "complete" => "Reply complete",
        "held" => "Playback paused",
        "paused" => "Replies paused",
        "asr-off" => "Recognition off",
        _ => "Status unavailable",
    }
}

fn reply_notice(code: &str) -> &'static str {
    match code {
        "" => "",
        "interrupted" => "Reply interrupted",
        "timeout" => "Response timed out",
        "limit" => "Rate limit reached",
        "auth" => "Access denied",
        "unavailable" => "Model unavailable",
        "incomplete" => "Incomplete reply",
        "dialog" => "Model error",
        "tts" => "Voice output failed",
        "asr" => "Recognition failed",
        _ => "Reply failed",
    }
}

fn reply_bar(s: &State, width: f32) -> El {
    let f = &s.brain_ui.captions;
    let reply = &f.data["reply"];
    let phase = if s.offline && !f.demo {
        "Studio offline"
    } else if f.data["paused"] == true {
        "Replies paused"
    } else if f.data["active"] == false || (!f.visible() && f.sampled == 0.) {
        "Waiting for call"
    } else {
        reply_phase(string(&reply["phase"]))
    };
    let code = string(&reply["notice"]);
    let notice = reply_notice(code);
    let accent = s.tint.accent();
    let warning = if code == "interrupted" {
        oklch(0.82, 0.13, 80.)
    } else {
        oklch(0.78, 0.15, 30.)
    };
    let mut title = phase.to_owned();
    if !string(&reply["input"]).is_empty() {
        title.push_str(" · ");
        title.push_str(reply_phase(string(&reply["input"])));
    }
    if reply["queued"] == true {
        title.push_str(" · Next queued");
    }
    let elapsed = num(&reply["elapsedMs"]);
    if elapsed > 0 && width >= 580. {
        title.push_str(&format!("  {:.1} s", elapsed as f64 / 1000.));
    }
    let model = string(&reply["model"]);
    let compact = width < 900.;
    let mut status = row()
        .h(24.)
        .w_full()
        .center_y()
        .gap(9.)
        .child(
            el().size(7., 7.)
                .radius(4.)
                .fill(if f.visible() { accent } else { muted() }),
        )
        .child(
            text(title.clone())
                .help(title)
                .font(TextStyle::new(13., 600.))
                .color(ink())
                .min_w(0.)
                .max_lines(1)
                .truncate(),
        );
    let source = text(model.to_owned())
        .help(model.to_owned())
        .font(type_::LABEL)
        .color(muted())
        .grow(1.)
        .min_w(0.)
        .max_lines(1)
        .truncate();
    let issue = text(notice)
        .font(type_::LABEL)
        .color(warning)
        .help(notice)
        .max_lines(1)
        .truncate();
    let mut bar = col().key("reply-status").min_w(0.).grow(1.);
    if compact {
        let mut detail = row().w_full().h(20.).center_y().gap(8.);
        if !notice.is_empty() {
            detail = detail.child(issue);
        }
        bar = bar.child(status).child(detail.child(source));
    } else {
        status = status.child(el().size(1., 13.).fill(line())).child(source);
        if !notice.is_empty() {
            status = status.child(issue);
        }
        bar = bar.child(status.h(36.));
    }
    bar
}

pub(super) fn panel_view(s: &State, view: [f32; 2], height: f32, reduced: bool) -> El {
    let f = &s.brain_ui.captions;
    if !f.visible() {
        return if s.joined || s.local.active {
            row()
                .w_full()
                .h(52.)
                .center_y()
                .px(12.)
                .child(reply_bar(s, view[0]))
        } else {
            zero()
        };
    }
    let w = view[0];
    let h = if height < 660. { 99. } else { 121. };
    let n = capacity(w);
    let mut strip = col()
        .key("call-captions")
        .w_full()
        .fill(panel())
        .clip_rounded(0.);
    if f.history && !f.collapsed {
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
    let mut bar = row()
        .h(if w < 900. { 54. } else { 46. })
        .w_full()
        .center_y()
        .gap(8.)
        .px(12.)
        .child(reply_bar(s, w));
    let builder = builder_status(&f.data);
    if w >= 1080. && builder.is_empty() {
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
    bar = bar.child(
        el().size(6., 6.)
            .radius(3.)
            .fill(color)
            .help(status(&f.data)),
    );
    if !builder.is_empty() {
        let detail = format!("{} · {}", status(&f.data), builder);
        bar = bar.child(
            text(if w >= 1000. {
                detail.clone()
            } else if w < 500. {
                match string(&f.data["builder"]) {
                    "pending" => "Wait",
                    "processing" => "Scan",
                    "review" => "Review",
                    "retry" => "Retry",
                    "blocked" => "Error",
                    "linked" => "Link",
                    _ => "Done",
                }
                .to_owned()
            } else {
                builder.to_owned()
            })
            .key("brain-builder-status")
            .help(detail)
            .font(if w < 500. { micro() } else { type_::LABEL })
            .color(ink())
            .max_lines(1)
            .truncate(),
        );
    } else if w >= 600. {
        bar = bar.child(text(status(&f.data)).font(type_::LABEL).color(color));
    }
    if f.history && f.rows().len() > n {
        let end = f.rows().len().saturating_sub(f.offset);
        if w >= 700. {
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
    if !f.collapsed {
        bar = bar.child(tool_button(
            s,
            if f.history {
                &ICON_CHEVRON_DOWN
            } else {
                &ICON_CHEVRON_UP
            },
            if f.history {
                "Close transcript history"
            } else {
                "Open transcript history"
            },
            f.history,
            |st| {
                let f = &mut st.brain_ui.captions;
                f.history ^= true;
                f.offset = 0;
            },
        ));
    }
    strip.child(bar.child(tool_button(
        s,
        &CC,
        if f.collapsed {
            "Show captions"
        } else {
            "Hide captions"
        },
        !f.collapsed,
        |st| {
            let f = &mut st.brain_ui.captions;
            f.collapsed ^= true;
            f.history = false;
            f.offset = 0;
        },
    )))
}

// Elapsed time since the last final transcript or audible output frame.
// Between host snapshots, use the Studio clock for continuous fades.
const HOLD: f32 = 3.0;
const EXIT: f32 = 0.48;
const ENTER: f32 = 0.22;

fn smooth(x: f32) -> f32 {
    let u = x.clamp(0., 1.);
    u * u * (3. - 2. * u)
}

impl Feed {
    fn age(&self, r: &Value) -> f32 {
        num(&r["age"]) as f32 / 1000. + (self.now - self.sampled).max(0.) as f32
    }
    fn opacity(&self, r: &Value, motion: bool) -> f32 {
        let age = self.age(r);
        let partial = r["partial"] == true;
        if !motion {
            return if partial || age < HOLD { 1. } else { 0. };
        }
        let born = self
            .appeared
            .get(&num(&r["id"]))
            .copied()
            .unwrap_or(self.now);
        let enter = smooth(((self.now - born).max(0.) as f32 + 0.016) / ENTER);
        enter
            * if partial {
                1.
            } else {
                1. - smooth((age - HOLD) / EXIT)
            }
    }
    fn active_rows(&self) -> Vec<&Value> {
        let mut speakers = HashSet::new();
        let mut rows = self
            .rows()
            .iter()
            .rev()
            .filter(|r| speakers.insert(string(&r["person"])))
            .filter(|r| r["partial"] == true || self.age(r) < HOLD + EXIT)
            .collect::<Vec<_>>();
        rows.reverse();
        rows
    }
}

// Reserve the speaker's name together with their text before lower-priority
// topic labels are placed. A side placement keeps the next portrait clear.
fn position(
    space: &LabelSpace,
    view: [f32; 2],
    p: [f32; 2],
    radius: f32,
    w: f32,
    h: f32,
    bot: bool,
) -> Option<[f32; 4]> {
    let x = (p[0] - w * 0.5).clamp(4., (view[0] - w - 4.).max(4.));
    let below = p[1] + radius + 9.;
    let right = p[0] + radius + 13.;
    let left = p[0] - radius - w - 13.;
    let above = p[1] - radius - h - 9.;
    let mid = p[1] - h * 0.5;
    // Reserve opposing sides for a pair of speakers near the graph centre.
    // Tiny layout shifts across the centre line must not flip the preference.
    let sides = if bot { [right, left] } else { [left, right] };
    let alternatives = [
        if bot { [right, mid] } else { [x, below] },
        if bot { [x, below] } else { [left, mid] },
        [sides[1], mid],
        [x, above],
        [sides[0], below],
        [sides[1], below],
        [sides[0], above],
        [sides[1], above],
    ];
    alternatives
        .into_iter()
        .map(|[a, b]| [a, b, w, h])
        .find(|rect| space.fits(*rect, view, 3.))
}

pub(super) fn bubbles(
    s: &State,
    view: [f32; 2],
    space: &mut LabelSpace,
    motion: bool,
) -> (El, HashSet<String>) {
    let f = &s.brain_ui.captions;
    let mut layer = el().absolute(0., 0.).w_full().h_full();
    let mut named = HashSet::new();
    if !f.visible() || f.collapsed || s.brain_ui.drawer || view[0] < 120. {
        return (layer, named);
    }
    let graph = &s.brain_ui.view;
    let cam = graph.camera_at(view);
    for r in f.active_rows() {
        let alpha = f.opacity(r, motion);
        if alpha <= 0.001 {
            continue;
        }
        let id = subject_id(s, r);
        let idx = graph.node_index(&id);
        let (p, radius) = if let Some(i) = idx {
            if graph.node_alpha(i) < 0.1 {
                continue;
            }
            let at = cam.screen(graph.nodes[i].pos);
            if at[0] < 0. || at[0] > view[0] || at[1] < 0. || at[1] > view[1] {
                continue;
            }
            (at, graph.radius_at(i, cam.zoom))
        } else {
            // A participant can speak before the first profile snapshot.
            ([view[0] * 0.5, 4.], 0.)
        };
        let said = string(&r["text"]);
        let partial = r["partial"] == true;
        let bot = r["bot"] == true;
        let cap: f32 = if view[0] < 590. { 184. } else { 244. };
        let w = cap.min(view[0] - 10.);
        let h = if view[1] < 360. { 65. } else { 82. };
        let mut spot = position(space, view, p, radius, w, h, bot);
        if spot.is_none() {
            // On dense graphs search outwards for the nearest free area.
            let small = w.min(166.);
            let mut best = f32::MAX;
            let mut y = 5.;
            while y + 65. < view[1] {
                let mut x = 5.;
                while x + small < view[0] {
                    let rect = [x, y, small, 65.];
                    let score = (x + small / 2. - p[0]).powi(2) + (y + 32. - p[1]).powi(2);
                    if score < best && space.fits(rect, view, 1.) {
                        spot = Some(rect);
                        best = score
                    }
                    x += 20.;
                }
                y += 17.;
            }
        }
        let Some([x, y, width, height]) = spot else {
            continue;
        };
        space.reserve([x, y, width, height]);
        named.insert(id.clone());
        let color = if partial || bot {
            s.tint.accent()
        } else {
            ink()
        };
        let name = if bot {
            format!("AI · {}", string(&r["name"]))
        } else {
            string(&r["name"]).to_string()
        };
        let mut header = row().center().gap(6.).w_full().h(17.);
        if partial {
            header = header.child(wave(color, if motion { f.now as f32 * 7. } else { 0. }));
        }
        header = header.child(
            text(name)
                .font(TextStyle::new(12., 650.))
                .color(color)
                .max_lines(1)
                .truncate(),
        );
        let lines = if height > 70. { 3 } else { 2 };
        let content = if said.is_empty() {
            "Listening…".to_string()
        } else {
            said.to_string()
        };
        let end = [
            p[0].clamp(x + 8., x + width - 8.),
            p[1].clamp(y + 4., y + height - 4.),
        ];
        if idx.is_some() {
            let dist = (p[0] - end[0]).hypot(p[1] - end[1]).max(1.);
            let path = rune::Path::new()
                .move_to(lerp(p, end, (radius / dist).min(1.)))
                .line_to(end);
            layer = layer.child(el().absolute(0., 0.).w_full().h_full().shape(
                Shape::new().stroke_path(&path, 1.3, LineCap::Round, color.alpha(0.54 * alpha)),
            ));
        }
        let bubble = col()
            .key(format!("speech-{}", num(&r["id"])))
            .absolute(x, y)
            .size(width, height)
            .center()
            .px(10.)
            .py(6.)
            .gap(3.)
            .radius(10.)
            .clip_rounded(10.)
            .opacity(alpha)
            .fill(panel().mix(color, 0.015).alpha(0.98))
            .border(1., color.alpha(0.36))
            .child(header)
            .child(
                el().w_full().center().child(
                    text(content)
                        .key(format!("spoken-text-{}", num(&r["id"])))
                        .w(width - 24.)
                        .font(TextStyle::new(13., 470.))
                        .color(ink())
                        .max_lines(lines)
                        .elide_head(),
                ),
            );
        layer = layer.child(bubble);
    }
    (layer, named)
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

// Ease the whole trip once. Equal time per edge would make the tip jump
// in speed at short folder links and rush through a long final branch.
fn thread_progress(age: f32, start: f32, length: f32, total: f32) -> f32 {
    if age >= TRAVEL {
        return 1.;
    }
    let distance = smooth(age / TRAVEL) * total;
    // Keep the arrival halo on the exact same clock as the new point.
    ((distance - start) / length).clamp(
        0.,
        if start + length >= total {
            1. - f32::EPSILON
        } else {
            1.
        },
    )
}

pub(super) fn threads(s: &State, view: [f32; 2], motion: bool) -> El {
    let f = &s.brain_ui.captions;
    if !f.visible() || f.collapsed || s.brain_ui.drawer {
        return zero();
    }
    let mut layer = el().absolute(0., 0.).w_full().h_full();
    let graph = &s.brain_ui.view;
    let cam = graph.camera_at(view);
    let mut latest = HashSet::new();
    for r in f.rows().iter().rev() {
        let current = latest.insert(string(&r["person"]));
        let who = subject_id(s, r);
        let Some(idx) = graph.node_index(&who) else {
            continue;
        };
        if graph.node_alpha(idx) < 0.1 {
            continue;
        }
        let at = cam.screen(graph.nodes[idx].pos);
        if current && (r["partial"] == true || (r["bot"] == true && f.age(r) < 0.35)) {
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
        for link in list(&f.data["links"])
            .iter()
            .filter(|l| l["row"] == r["id"])
        {
            let age = f.elapsed(link);
            if age >= 4.0 {
                continue;
            }
            let route = branch(s, r, link);
            let travel_age = if motion && animated(s) { age } else { TRAVEL };
            let mut last = at;
            let mut total = 0.;
            let segments: Vec<_> = route
                .iter()
                .skip(1)
                .map_while(|id| {
                    let j = graph.node_index(id)?;
                    let b = cam.screen(graph.nodes[j].pos);
                    let length = (b[0] - last[0]).hypot(b[1] - last[1]).max(0.001);
                    last = b;
                    let start = total;
                    total += length;
                    Some((j, b, start, length))
                })
                .collect();
            let alpha = if motion {
                ((4. - age) * 1.25).clamp(0., 1.)
            } else {
                1.
            };
            let tone = review_color(s);
            let mut shape = Shape::new();
            let mut a = at;
            layer = layer.child(halo(
                at,
                graph.radius_at(idx, cam.zoom) + 4.,
                tone.alpha(alpha),
            ));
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
            for (j, b, start, length) in segments {
                if graph.layout_alpha(j) < 0.05 {
                    break;
                }
                let d = links::control(a, b);
                let t = thread_progress(travel_age, start, length, total);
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
            if travel_age < TRAVEL && route.len() > 1 {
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
        rows.push(json!({"id":i+1,"name":name,"text":content,"bot":bot,"partial":part,"person":person,"age":((age-if *stream {2.4}else if bot{1.8}else{0.}).max(0.)*1000.) as u64}));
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
    let (phase, start) = match now {
        t if t < 2.4 => ("hearing", 0.),
        t if t < 3.4 => ("generating", 2.4),
        t if t < 5.2 => ("speaking", 2.4),
        t if t < 8.2 => ("listening", 0.),
        t if t < 10.6 => ("hearing", 0.),
        t if t < 11. => ("generating", 10.6),
        t if t < 12.8 => ("speaking", 10.6),
        t if t < 16.1 => ("listening", 0.),
        _ => ("generating", 16.1),
    };
    let elapsed = if start > 0. {
        ((now - start) * 1000.) as u64
    } else {
        0
    };
    f.apply(
        json!({"active":true,"id":"demo","rows":rows,"links":links,"asr":true,"access":"available","builder":if links.is_empty() {"processing"} else {"review"},
        "reply":{"phase":phase,"model":"Local · Qwen3.5 4B","elapsedMs":elapsed}}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_status_survives_hidden_captions_and_never_renders_raw_errors() {
        let mut s = State::default();
        s.brain_ui.captions.collapsed = true;
        demo_tick(&mut s, 2.8);
        let f = &s.brain_ui.captions;
        assert!(f.collapsed && f.visible());
        assert_eq!(
            reply_phase(string(&f.data["reply"]["phase"])),
            "Generating reply"
        );
        assert_eq!(builder_status(&json!({"builder":"empty"})), "No new facts");
        assert_eq!(builder_status(&json!({"builder":"private"})), "");
        assert_eq!(reply_notice("interrupted"), "Reply interrupted");
        assert_eq!(reply_notice("provider body"), "Reply failed");
        assert_eq!(reply_phase("private"), "Status unavailable");
        let _ = reply_bar(&s, 330.);
        let _ = reply_bar(&s, 900.);
    }

    fn project(s: &mut State) {
        let data = s.brain.graph().data();
        let incoming = new_memories(s, &data);
        s.brain_ui.view.sync(&data);
        prepare(s, incoming);
        advance(s);
        s.brain_ui.view.finish_animations();
    }

    fn session() -> State {
        let mut s = State::default();
        s.animations = true;
        demo_tick(&mut s, 4.);
        project(&mut s);
        s
    }

    #[test]
    fn thread_eases_across_the_whole_path_and_lands_on_time() {
        // A 20px branch followed by 80px. Half-time is 50px from the speaker.
        let second = |time| thread_progress(time, 20., 80., 100.);
        assert_eq!(thread_progress(0., 0., 20., 100.), 0.);
        assert_eq!(thread_progress(TRAVEL * 0.5, 0., 20., 100.), 1.);
        assert_eq!(second(TRAVEL * 0.5), 0.375);
        assert!(thread_progress(TRAVEL * 0.25, 0., 100., 100.) < 0.2);
        assert!(thread_progress(TRAVEL * 0.75, 0., 100., 100.) > 0.8);
        assert!(second(TRAVEL - 0.00001) < 1.);
        assert_eq!(second(TRAVEL), 1.);
    }

    #[test]
    fn only_a_new_point_and_its_edge_wait_for_the_tip() {
        let mut s = session();
        demo_tick(&mut s, 5.6);
        project(&mut s);
        let id = "memory:Piano";
        let view = [1200., 900.];
        let i = s.brain_ui.view.node_index(id).unwrap();
        demo_tick(&mut s, 7.69);
        advance(&mut s);
        let g = &s.brain_ui.view;
        let pos = g.camera_at(view).screen(g.nodes[i].pos);
        assert!(g.layout_alpha(i) > 0.9);
        assert!(!g.visible_nodes(view).contains(&i));
        assert_ne!(g.hit(pos, view), Some(i));
        assert_eq!(
            g.edge_alpha(g.edges.iter().find(|e| e.to == id).unwrap()),
            0.
        );
        assert_eq!(s.brain_ui.captions.folder_count("folder:Music", 3), 2);
        assert!(g.node_alpha(g.node_index("memory:Jazz").unwrap()) > 0.);
        demo_tick(&mut s, 7.70);
        assert!(advance(&mut s));
        let g = &s.brain_ui.view;
        assert!(g.node_alpha(i) > 0.9);
        assert_eq!(g.hit(pos, view), Some(i));
        assert!(g.edge_alpha(g.edges.iter().find(|e| e.to == id).unwrap()) > 0.);
        assert_eq!(s.brain_ui.captions.folder_count("folder:Music", 3), 3);
        // New evidence for an existing point must not hide it again.
        s.brain_ui.captions.data["links"][0]["id"] = json!(99);
        project(&mut s);
        assert!(s.brain_ui.view.deferred.is_empty());
    }

    #[test]
    fn either_delivery_order_starts_a_full_flight_when_both_inputs_exist() {
        for snapshot_first in [true, false] {
            let mut s = session();
            demo_tick(&mut s, 5.6);
            if snapshot_first {
                s.brain_ui.captions.data["links"] = json!([]);
                project(&mut s);
                assert!(s.brain_ui.view.deferred.contains("memory:Piano"));
            }
            demo_tick(&mut s, 7.5);
            project(&mut s);
            assert_eq!(s.brain_ui.captions.started[&10], 7.5);
            demo_tick(&mut s, 9.59);
            advance(&mut s);
            assert!(s.brain_ui.view.deferred.contains("memory:Piano"));
            demo_tick(&mut s, 9.61);
            advance(&mut s);
            assert!(s.brain_ui.view.deferred.is_empty());
        }
    }

    #[test]
    fn missing_receipts_reduced_motion_and_initial_snapshots_never_strand_dots() {
        let mut s = session();
        demo_tick(&mut s, 5.6);
        s.brain_ui.captions.data["links"] = json!([]);
        project(&mut s);
        s.brain_ui.captions.now += RECEIPT_WAIT + 0.01;
        assert!(advance(&mut s));
        assert!(s.brain_ui.view.deferred.is_empty());
        demo_tick(&mut s, 12.3);
        project(&mut s);
        assert!(s.brain_ui.view.deferred.contains("memory:Watercolor"));
        s.brain_ui.reduced_motion = true;
        advance(&mut s);
        assert!(s.brain_ui.view.deferred.is_empty());
        s.brain_ui.reduced_motion = false;
        s.brain_ui.view = GraphView::new();
        project(&mut s);
        assert!(s.brain_ui.view.deferred.is_empty());
    }

    #[test]
    fn clock_follows_final_audio_and_live_updates_do_not_restart_the_fade() {
        let mut f = Feed::default();
        let data = |partial, age| json!({"id":"call","active":true,"rows":[{"id":1,"person":"self","age":age,"partial":partial}]});
        f.apply(data(true, 0));
        assert!(f.opacity(&f.rows()[0], true) < 0.1);
        f.now = 0.25;
        assert_eq!(f.opacity(&f.rows()[0], true), 1.);
        f.now = 12.;
        assert_eq!(f.opacity(&f.rows()[0], true), 1.);
        f.apply(data(false, 0));
        assert_eq!(f.opacity(&f.rows()[0], true), 1.);
        f.now = 15.24;
        assert!((f.opacity(&f.rows()[0], true) - 0.5).abs() < 0.01);
        assert_eq!(f.opacity(&f.rows()[0], false), 0.);
        f.now = 15.5;
        assert!(f.active_rows().is_empty());
        assert_eq!(f.rows().len(), 1);
    }

    #[test]
    fn same_name_profiles_have_separate_captions_and_never_resurrect_old_lines() {
        let mut f = Feed::default();
        f.apply(json!({"active":true,"id":"call","rows":[
            {"id":1,"person":"person:a","name":"Alex","partial":true,"age":0},
            {"id":2,"person":"person:b","name":"Alex","partial":true,"age":0},
            {"id":3,"person":"person:a","name":"Alex","age":100}
        ]}));
        assert_eq!(
            f.active_rows()
                .iter()
                .map(|r| num(&r["id"]))
                .collect::<Vec<_>>(),
            [2, 3]
        );
        f.now = 5.;
        assert_eq!(f.active_rows().len(), 1);
        assert_eq!(f.active_rows()[0]["id"], 2);
    }

    #[test]
    fn assistant_stays_in_place_as_another_caption_fades() {
        let view = [980., 540.];
        let mut space = LabelSpace::default();
        space.reserve([473., 252., 36., 36.]);
        space.reserve([471., 142., 36., 36.]);
        let kiku =
            |space: &LabelSpace| position(space, view, [491., 270.], 18., 244., 82., true).unwrap();
        let alone = kiku(&space);
        let other = position(&space, view, [489., 160.], 18., 244., 82., false).unwrap();
        space.reserve(other);
        assert_eq!(alone, kiku(&space));
    }

    #[test]
    fn live_names_and_text_fit_without_opening_history() {
        fn scene(s: &State, cx: &mut Cx<State>) -> El {
            let (w, h) = cx.window_size();
            col()
                .w_full()
                .h_full()
                .child(graph_area(s, [w, h - 42.], false, true))
                .child(panel_view(s, [w, h - 42.], h, true))
        }
        for (w, h) in [(580., 480.), (1050., 760.)] {
            let mut s = State::default();
            demo_tick(&mut s, 12.);
            s.brain_ui.view.sync(&s.brain.graph().data());
            s.brain_ui.view.finish_animations();
            let mut rt = rune::Runtime::new(s, scene, (w, h), rune::Env::new(true, 1.));
            rt.frame(0.);
            let a = rt.presented("speech-3").unwrap().0;
            let b = rt.presented("speech-4").unwrap().0;
            assert!(!overlap(&a, &b, 0.));
            for (id, [x, y, width, height]) in [(3, a), (4, b)] {
                let [tx, ty, tw, th] = rt.presented(&format!("spoken-text-{id}")).unwrap().0;
                assert!(
                    tx >= x && ty >= y && tx + tw <= x + width + 0.5 && ty + th <= y + height + 0.5
                );
                assert!(x >= 0. && y >= 0. && x + width <= w + 0.5 && y + height <= h - 41.);
            }
            assert!(rt.presented("caption-4").is_none());
        }
    }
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
            s.brain_ui.captions.history = true;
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
            let [x, _, w, h] = rt.presented("reply-status").unwrap().0;
            assert!(
                x >= 0. && w > 150. && x + w <= width && h > 20.,
                "{width}: {x} {w} {h}"
            );
        }
    }
}
