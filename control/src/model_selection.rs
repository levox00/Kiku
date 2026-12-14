//! A model remains selected while a different edition or preset is being inspected.
use super::*;

/// Draw over the card surface, including shader-backed library cards. This layer
/// never changes the size or hit targets of the controls inside the card.
pub(super) fn outline(s: &State, card: El, selected: bool, radius: f32) -> El {
    if !selected {
        return card;
    }
    card.child(
        el().absolute(0., 0.)
            .w_full()
            .h_full()
            .radius(radius)
            .border(2., s.tint.accent())
            .a11y_hidden(),
    )
}

pub(super) fn marker(s: &State, scope: &str, id: &str, name: &str) -> El {
    el().key(format!("selected-{scope}-{id}"))
        .role("img")
        .label(format!("Selected model · {name}"))
        .size(18., 18.)
        .radius(9.)
        .center()
        .fill(s.tint.accent())
        .child(icon(&controls::CHECK, 13.).color(base()).a11y_hidden())
}

/// The button fill tracks the edition shown in the card. Only the edition
/// actually assigned to this role carries a check, even when unloaded.
pub(super) fn variant(s: &State, family: &str, model: &ModelRow, chip: &str, viewing: bool) -> El {
    let family = family.to_owned();
    let id = model.id.clone();
    let key = format!("variant-{id}");
    let selected = model.active;
    let color = match (viewing, selected) {
        (true, _) => base(),
        (_, true) => s.tint.accent(),
        _ => muted(),
    };
    let mut button = row()
        .h(24.)
        .px(7.)
        .radius(6.)
        .gap(3.)
        .center()
        .role("button")
        .label(if selected {
            format!("{chip} · Selected model")
        } else {
            chip.to_owned()
        })
        .description(if viewing {
            "Viewing this edition"
        } else {
            "View this edition"
        })
        .on_press(move |st: &mut State| {
            st.model_choices.insert(family.clone(), id.clone());
        });
    if selected {
        button = button.child(
            icon(&controls::CHECK, 13.)
                .key(format!("selected-{key}"))
                .color(color)
                .a11y_hidden(),
        );
    }
    let button = controls::compact(
        s,
        &key,
        viewing,
        button.child(text(chip.to_owned()).font(micro_tok()).color(color)),
    );
    if selected && !viewing {
        button.border(1.5, s.tint.accent())
    } else {
        button
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_and_ranking_keep_the_assigned_edition() {
        let mut s = State::default();
        conversation_rating::qwen_preview(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1080., 1800.), rune::Env::new(true, 1.));
        rt.frame(0.);
        let variant = "selected-variant-dialog-qwen35-heretic";
        let card = "selected-model-dialog-qwen35-heretic";
        assert!(rt.presented(variant).is_some());
        assert!(rt.presented(card).is_none());
        rt.click("variant-dialog-qwen35-heretic");
        rt.frame(1.);
        assert!(rt.presented(card).is_some());
        rt.click("variant-dialog-qwen35-4b-q6");
        rt.frame(2.);
        assert!(rt.presented(card).is_none());
        assert!(rt.presented(variant).is_some());
        assert!(rt.presented("selected-model-dialog-qwen35-4b-q6").is_none());
        rt.update(|st, _| st.rating_sort = Some(conversation_rating::Metric::Overall));
        rt.frame(3.);
        assert!(rt.presented(card).is_some());
        assert!(rt.presented(variant).is_none());
        assert!(rt.presented("selected-model-dialog-qwen35-4b-q6").is_none());
    }

    #[test]
    fn voice_selection_follows_the_saved_route() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            col().w_full().child(kiku_lab::voices(s, 2))
        }
        let mut s = State::default();
        seed_voice_drama(&mut s);
        let mut rt = rune::Runtime::new(s, scene, (1000., 2000.), rune::Env::new(true, 1.));
        rt.frame(0.);
        assert!(rt.presented("selected-voice-voxcpm2").is_some());
        assert!(rt.presented("selected-voice-drama-3").is_none());
        rt.update(|st, _| kiku_lab::preview(st, false));
        rt.frame(1.);
        assert!(rt.presented("selected-lab-echo").is_none());
        rt.update(|st, _| {
            st.tts_view["model"] = "kiku-lab".into();
            st.tts_view["lab"] = serde_json::json!({"model":"echo","voice":"1"});
        });
        rt.frame(2.);
        assert!(rt.presented("selected-lab-echo").is_some());
    }
}
