//! Conversation scores are editorial reviews of exact GGUF files.
//! No scoring, model loading or network access takes place in the renderer.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Metric {
    Overall,
    Speakers,
    Corrections,
    Grounding,
    Conversation,
}

const SKILLS: [(Metric, &str); 4] = [
    (Metric::Speakers, "Speakers"),
    (Metric::Corrections, "Corrections"),
    (Metric::Grounding, "Facts"),
    (Metric::Conversation, "Dialogue"),
];

struct Score<'a> {
    skills: [u8; 4],
    note: &'a str,
}

impl Score<'_> {
    fn overall(&self) -> u8 {
        let total: u16 = self.skills.iter().map(|&x| x as u16).sum();
        ((total * 100 + 18) / 36) as u8
    }

    fn key(&self, metric: Metric) -> (u8, u8) {
        let overall = self.overall();
        let value = SKILLS
            .iter()
            .position(|(m, _)| *m == metric)
            .map_or(overall, |i| self.skills[i]);
        (value, overall)
    }
}

fn read(model: &ModelRow) -> Option<Score<'_>> {
    let review = model.resources.get("conversationReview")?;
    let marks = review["scores"].as_array()?;
    if model.role != "dialog" || marks.len() != 12 {
        return None;
    }
    let mut skills = [0; 4];
    for (i, mark) in marks.iter().enumerate() {
        skills[i / 3] += mark.as_u64().filter(|n| *n <= 3)? as u8;
    }
    Some(Score {
        skills,
        note: review["note"].as_str()?,
    })
}

pub(super) fn card(s: &State, model: &ModelRow) -> El {
    let Some(score) = read(model) else {
        return text("Kiku rating · Unrated").font(micro_tok()).color(dim());
    };
    let mut panel = col().w_full().gap(6.0).child(
        row()
            .w_full()
            .center()
            .gap(6.0)
            .child(text("Kiku rating").font(type_::LABEL).color(muted()))
            .child(el().grow(1.0))
            .child(
                text(format!("{} / 100", score.overall()))
                    .font(type_::LABEL)
                    .color(s.tint.accent()),
            ),
    );
    if let Some(selected) = s.rating_sort {
        for (line, values) in SKILLS.chunks(2).enumerate() {
            let mut pair = row().w_full().gap(9.0);
            for (i, (metric, label)) in values.iter().enumerate() {
                let n = score.skills[line * 2 + i];
                let color = if selected == *metric {
                    s.tint.accent()
                } else {
                    muted()
                };
                let mut bar = row().w_full().h(4.0).gap(2.0);
                for part in 0..9 {
                    bar = bar.child(el().grow(1.0).h(4.0).radius(1.5).fill(if part < n {
                        color
                    } else {
                        raised()
                    }));
                }
                pair = pair.child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            row()
                                .w_full()
                                .center()
                                .child(text(*label).font(micro_tok()).color(color))
                                .child(el().grow(1.0))
                                .child(text(format!("{n}/9")).font(micro_tok()).color(color)),
                        )
                        .child(bar),
                );
            }
            panel = panel.child(pair);
        }
        panel = panel.child(
            text(score.note.to_owned())
                .font(type_::LABEL)
                .color(muted())
                .w_full()
                .max_lines(5),
        );
    }
    panel
}

fn sort_models(models: &mut [&ModelRow], metric: Metric) {
    // An observed zero is a rating. Missing scores always follow every tested file.
    models.sort_by(|a, b| {
        let key = |m: &ModelRow| read(m).map(|score| score.key(metric));
        key(b)
            .cmp(&key(a))
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub(super) fn toggle(s: &State) -> El {
    let active = s.rating_sort.is_some();
    controls::tab(s,"dialog-rating",active,el().h(28.0).px(10.0).radius(7.0).center()
        .label("Sort by Kiku rating")
        .description("Show individual editions ordered by score. Press again to return to model families.")
        .on_press(|st:&mut State| st.rating_sort = if st.rating_sort.is_some() { None } else { Some(Metric::Overall) })
        .child(text("↓ Kiku rating").font(type_::LABEL).color(if active { base() } else { ink() })))
}

pub(super) fn ranking(
    s: &State,
    mut models: Vec<&ModelRow>,
    metric: Metric,
    pipeline: &str,
    columns: usize,
) -> El {
    sort_models(&mut models, metric);
    let count = models.iter().filter(|m| read(m).is_some()).count();
    let mut controls_row = row().w_full().gap(5.0).flex_wrap();
    for (m, label) in std::iter::once((Metric::Overall, "Overall")).chain(SKILLS) {
        let active = m == metric;
        let key = format!("rating-{label}");
        controls_row = controls_row.child(controls::compact(
            s,
            &key,
            active,
            el().h(25.0)
                .px(8.0)
                .radius(6.0)
                .center()
                .label(format!("Rank by {label}"))
                .on_press(move |st: &mut State| st.rating_sort = Some(m))
                .child(
                    text(label)
                        .font(micro_tok())
                        .color(if active { base() } else { muted() }),
                ),
        ));
    }
    let subtitle = format!(
        "{count} of {} editions rated · 4 English group chats · 12 replies scored 0–3 each",
        models.len()
    );
    let mut grid = col().w_full().gap(9.0).child(controls_row).child(
        text(subtitle)
            .font(type_::LABEL)
            .color(muted())
            .w_full()
            .max_lines(3),
    );
    let limit = *s.model_group_limits.get("dialog-ratings").unwrap_or(&6);
    let columns = columns.clamp(1, 3);
    for chunk in models[..limit.min(models.len())].chunks(columns) {
        let mut line = row().w_full().items_start().gap(8.0);
        for index in 0..columns {
            let mut cell = col().grow(1.0).min_w(0.0);
            if let Some(m) = chunk.get(index) {
                cell = cell.child(model_tile(s, m, &m.label, el().h(0.0), true, pipeline));
            }
            line = line.child(cell);
        }
        grid = grid.child(line);
    }
    if models.len() > limit {
        grid = grid.child(controls::button(
            s,
            "more-dialog-ratings",
            el().h(30.0)
                .px(12.0)
                .radius(7.0)
                .self_start()
                .center()
                .fill(raised())
                .on_press(|st: &mut State| {
                    *st.model_group_limits
                        .entry("dialog-ratings".into())
                        .or_insert(6) += 6
                })
                .child(
                    text(format!("Show more editions ({})", models.len() - limit))
                        .font(type_::LABEL)
                        .color(ink()),
                ),
        ));
    }
    grid
}

pub(super) fn preview(s: &mut State) {
    seed_compact_models(s);
    s.rating_sort = Some(Metric::Overall);
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../../src/models/conversation-ratings.json")).unwrap();
    for review in data["ratings"].as_array().unwrap() {
        let id = review["id"].as_str().unwrap();
        if let Some(m) = s.models.iter_mut().find(|m| m.id == id) {
            m.installed = true;
            m.resources["conversationReview"] = review.clone();
        }
    }
}

pub(super) fn qwen_preview(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Models;
    s.model_task = None;
    s.duplex = false;
    s.models.clear();
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../../src/models/conversation-ratings.json")).unwrap();
    let edition = "dialog-qwen35-4b-abliterated-q6";
    for (id, quant, installed) in [
        ("dialog-qwen35-4b-q6", "Q6_K", true),
        ("dialog-qwen35-4b-q8", "Q8_0", false),
        (edition, "Q6_K", true),
        ("dialog-qwen35-heretic", "Q8_0", true),
    ] {
        let (_, title, variant) = model_family(id).unwrap();
        let mut resources = serde_json::json!({});
        if id == edition {
            resources = serde_json::json!({"source":"mradermacher","downloadBytes":3464056128u64,"fullGpuMiB":4608});
        }
        if let Some(review) = data["ratings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
        {
            resources["conversationReview"] = review.clone();
        }
        s.models.push(ModelRow {
            id: id.into(),
            label: format!("{title} · {variant}"),
            role: "dialog".into(),
            component: true,
            detail: format!("llama.cpp · {quant}"),
            installed,
            support: "experimental".into(),
            runtime_ready: Some(true),
            active: id == "dialog-qwen35-heretic",
            pipelines: vec!["cascade".into()],
            resources,
            ..Default::default()
        });
    }
    s.model_choices
        .insert("dialog-qwen35-4b".into(), edition.into());
}

#[cfg(test)]
mod tests {
    use super::*;
    fn edition(id: &str, scores: &[u8]) -> ModelRow {
        ModelRow {
            id: id.into(),
            label: id.into(),
            role: "dialog".into(),
            resources: serde_json::json!({"conversationReview":{"note":"Review","scores":scores}}),
            ..Default::default()
        }
    }
    #[test]
    fn abliterated_q6_targets_its_own_download_and_use_actions() {
        for width in [420., 1180.] {
            let mut s = State::default();
            qwen_preview(&mut s);
            let id = "dialog-qwen35-4b-abliterated-q6";
            assert_eq!(model_family(id).unwrap().2, "Abliterated · Q6_K");
            let mut rt = rune::Runtime::new(s, view, (width, 1400.), rune::Env::new(true, 1.0));
            rt.frame(0.);
            assert!(rt.presented(&format!("model-use-{id}")).is_some());
            rt.update(|st, _| st.models.iter_mut().find(|m| m.id == id).unwrap().installed = false);
            rt.frame(0.5);
            assert!(rt.presented(&format!("model-download-{id}")).is_some());
            rt.click("variant-dialog-qwen35-4b-q6");
            rt.frame(1.);
            assert!(rt.presented("model-use-dialog-qwen35-4b-q6").is_some());
            rt.click(&format!("variant-{id}"));
            rt.frame(1.5);
            assert!(rt.presented(&format!("model-download-{id}")).is_some());
            assert!(rt
                .state
                .models
                .iter()
                .any(|m| m.id == "dialog-qwen35-heretic" && m.active));
        }
    }
    #[test]
    fn ratings_require_complete_valid_turn_scores_and_exact_role() {
        assert!(read(&ModelRow::default()).is_none());
        assert!(read(&edition("partial", &[3; 11])).is_none());
        assert!(read(&edition("invalid", &[4; 12])).is_none());
        let mut m = edition("perfect", &[3; 12]);
        assert_eq!(read(&m).unwrap().overall(), 100);
        m.role = "brain".into();
        assert!(read(&m).is_none());
    }
    #[test]
    fn skill_sort_keeps_measured_zero_above_unrated() {
        let first = edition("a", &[2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3]);
        let second = edition("b", &[3, 3, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1]);
        let zero = edition("d", &[0; 12]);
        let missing = edition("c", &[]);
        let mut models = [&missing, &second, &zero, &first];
        sort_models(&mut models, Metric::Overall);
        assert_eq!(models.map(|m| m.id.as_str()), ["a", "b", "d", "c"]);
        assert_eq!(read(models[0]).unwrap().overall(), 92);
        sort_models(&mut models, Metric::Speakers);
        assert_eq!(models.map(|m| m.id.as_str()), ["b", "a", "d", "c"]);
        sort_models(&mut models, Metric::Grounding);
        assert_eq!(models.map(|m| m.id.as_str()), ["a", "b", "d", "c"]);
    }
    #[test]
    fn ranked_editions_have_independent_actions_and_return_to_grouped_cards() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            let refs: Vec<_> = s.models.iter().collect();
            col().size(900.0, 1700.0).child(model_group(
                s,
                "Conversation",
                "Text model",
                &ICON_MODELS,
                &refs,
                true,
                "cascade",
                2,
            ))
        }
        let mut state = State::default();
        seed_compact_models(&mut state);
        state.models.retain(|m| {
            matches!(
                m.id.as_str(),
                "dialog-minicpm5-2b-original" | "dialog-minicpm5-2b-abliterated"
            )
        });
        for m in &mut state.models {
            let original = m.id.ends_with("original");
            m.installed = original;
            let marks = if original {
                [1; 12]
            } else {
                [3, 3, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0]
            };
            m.resources["conversationReview"] = serde_json::json!({"scores":marks,"note":"Review"});
        }
        let mut rt = rune::Runtime::new(state, scene, (900.0, 1700.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        let mut tick = 0.0;
        let mut click = |rt: &mut rune::Runtime<State>, key: &str| {
            let [x, y, w, h] = rt.presented(key).expect(key).0;
            rt.pointer_move(x + w / 2.0, y + h / 2.0);
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            tick += 1.0;
            rt.frame(tick);
            rt.frame(tick + 0.5);
        };
        let variant = "variant-dialog-minicpm5-2b-original";
        let a = "model-use-dialog-minicpm5-2b-original";
        let b = "model-download-dialog-minicpm5-2b-abliterated";
        assert!(rt.presented(variant).is_some());
        click(&mut rt, "dialog-rating");
        assert!(rt.presented(variant).is_none());
        let x = |rt: &rune::Runtime<State>, key: &str| rt.presented(key).expect(key).0[0];
        assert!(x(&rt, a) < x(&rt, b));
        click(&mut rt, "rating-Speakers");
        assert!(x(&rt, b) < x(&rt, a));
        click(&mut rt, "rating-Facts");
        assert!(x(&rt, a) < x(&rt, b));
        click(&mut rt, "dialog-rating");
        assert!(rt.presented(variant).is_some());
    }
}
