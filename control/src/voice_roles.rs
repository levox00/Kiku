//! Read the Lab router's snapshot. A saved fallback is not a second resident model.
use super::*;

pub(super) fn lab(s: &State) -> Option<&ModelRow> {
    if !s.models_valid || s.offline || s.uses_duplex() {
        return None;
    }
    let mut chosen = s
        .models
        .iter()
        .filter(|m| m.component && role_rank(&m.role) == 3 && m.active);
    let voice = chosen.next()?;
    (chosen.next().is_none()
        && voice.id == "tts-kiku-lab"
        && voice.installed
        && voice.runtime_ready != Some(false)
        && voice.configuration_issue.is_empty())
    .then_some(voice)
}

pub(super) fn shared(s: &State, role: &str) -> bool {
    let Some(voice) = lab(s) else {
        return false;
    };
    if !voice.loaded || voice.resources["labRouting"][role] != "shared" {
        return false;
    }
    let mut active = s
        .models
        .iter()
        .filter(|m| m.role == role && (m.active || m.loaded));
    active
        .next()
        .is_some_and(|m| m.active && m.loaded && m.id == format!("lab-shared-{role}"))
        && active.next().is_none()
}

pub(super) fn summary(s: &State) -> Option<String> {
    let voice = lab(s)?;
    let status = |role: &str| {
        if shared(s, role) {
            return "Shared";
        }
        match voice.resources["labRouting"][role].as_str() {
            Some("pending") => "Check on load",
            Some("fallback") => "Dedicated fallback",
            Some("external") => "External",
            Some("shared") => "Checking route",
            _ => "Separate",
        }
    };
    Some(format!(
        "Conversation · {}    Brain · {}",
        status("dialog"),
        status("brain")
    ))
}

pub(super) fn note(s: &State) -> El {
    if let Some(label) = summary(s) {
        text(label)
            .key("lab-role-summary")
            .font(type_::LABEL)
            .color(muted())
            .w_full()
            .max_lines(3)
    } else {
        el().h(0.0)
    }
}

pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.offline = false;
    s.duplex = false;
    s.tab = Tab::Overview;
    s.models.retain(|m| m.role != "tts" && m.role != "dialog");
    s.models.push(ModelRow {
        id: "tts-kiku-lab".into(),
        role: "tts".into(),
        label: "Lab voice · Demo".into(),
        component: true,
        active: true,
        installed: true,
        loaded: true,
        runtime_ready: Some(true),
        resources: serde_json::json!({"labRouting":{"dialog":"shared","brain":"dedicated"}}),
        ..Default::default()
    });
    s.models.push(ModelRow {
        id: "lab-shared-dialog".into(),
        role: "dialog".into(),
        label: "Demo · Shared".into(),
        component: true,
        active: true,
        installed: true,
        loaded: true,
        runtime_ready: Some(true),
        ..Default::default()
    });
    s.tts_view = serde_json::json!({"model":"kiku-lab","models":[{"id":"kiku-lab","label":"Lab voice · Demo"}]});
    s.resident_models = serde_json::json!({"state":"configured","models":[{"label":"Whisper Small","role":"asr"},{"label":"Lab voice · Demo","role":"tts"}]});
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overview_only_collapses_the_confirmed_shared_stage() {
        let mut s = State::default();
        preview(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1230., 990.), rune::Env::new(true, 1.0));
        rt.frame(0.);
        assert!(rt.presented("overview-stage-1").is_none());
        assert!(rt.presented("overview-stage-3").is_some());
        assert!(rt.presented("lab-role-summary").is_some());
        assert_eq!(model_text(&rt.state), "Lab voice · Demo");
        assert_eq!(model_state(&rt.state).0, "SHARED");
        rt.update(|st, _| {
            st.models.retain(|m| m.id != "lab-shared-dialog");
            st.models
                .iter_mut()
                .find(|m| m.role == "tts")
                .unwrap()
                .resources["labRouting"]["dialog"] = serde_json::json!("fallback");
        });
        rt.frame(1.);
        assert!(rt.presented("overview-stage-1").is_some());
    }

    #[test]
    fn only_a_verified_unique_lab_route_replaces_a_text_stage() {
        let mut s = State::default();
        s.models_valid = true;
        s.offline = false;
        s.duplex = false;
        let active = |id: &str, role: &str| ModelRow {
            id: id.into(),
            role: role.into(),
            component: true,
            installed: true,
            active: true,
            loaded: true,
            ..Default::default()
        };
        let mut voice = active("tts-kiku-lab", "tts");
        voice.resources = serde_json::json!({"labRouting":{"dialog":"shared","brain":"dedicated"}});
        s.models = vec![voice, active("lab-shared-dialog", "dialog")];
        assert!(shared(&s, "dialog"));
        assert!(!shared(&s, "brain"));
        s.models[0].loaded = false;
        assert!(!shared(&s, "dialog"));
        s.models[0].loaded = true;
        s.models.push(active("dialog-local", "dialog"));
        assert!(!shared(&s, "dialog"));
        s.models.pop();
        s.models[0].resources["labRouting"]["dialog"] = serde_json::json!("fallback");
        assert!(!shared(&s, "dialog"));
        s.models[0].resources["labRouting"]["dialog"] = serde_json::json!("shared");
        s.offline = true;
        assert!(!shared(&s, "dialog"));
    }
}
