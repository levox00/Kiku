use super::*;

// Credentials stay with the host. This form only edits a model and a public
// provider voice ID. Switching providers always restores that provider's form.
pub(super) struct VoiceForm {
    provider: String,
    model: String,
    voice: TextEdit,
}

impl VoiceForm {
    pub(super) fn new() -> Self {
        Self { provider: String::new(), model: String::new(), voice: TextEdit::new("") }
    }

    fn load(&mut self, provider: &str, api: &serde_json::Value) {
        self.provider = provider.to_string();
        self.model = api["model"].as_str().unwrap_or_default().into();
        self.voice = TextEdit::new(api["voice"].as_str().unwrap_or_default());
    }
}

pub(super) fn edit(st: &mut State, provider: &str) {
    let Some(row) = st.tts_view["models"].as_array().and_then(|rows| {
        rows.iter().find(|row| row["id"] == provider && row["api"].is_object())
    }) else { return };
    st.api_voice.load(provider, &row["api"]);
    st.tts_edit_model = provider.to_string();
    st.tts_choose = false;
    st.tts_notice.clear();
}

pub(super) fn sync(st: &mut State) {
    let active = st.tts_view["model"].as_str().unwrap_or_default();
    if st.tts_edit_model.is_empty() && active != st.api_voice.provider {
        if let Some(api) = st.tts_view["models"].as_array().and_then(|rows| {
            rows.iter().find(|row| row["id"] == active && row["api"].is_object())
        }) {
            st.api_voice.load(active, &api["api"]);
        }
    }
}

pub(super) fn editor(s: &State, row_data: &serde_json::Value) -> El {
    let api = &row_data["api"];
    let configured = api["configured"] == true;
    let form = &s.api_voice;
    let name = row_data["label"].as_str().unwrap_or("Speech API");
    let key_status = if configured { "API key configured" } else { "Add a key to use this provider." };
    let mut models = row().w_full().flex_wrap().center_y().gap(8.0);
    for model in api["models"].as_array().into_iter().flatten().filter_map(|m| m.as_str()) {
        let current = model == form.model;
        let choice = model.to_string();
        models = models.child(controls::tab(s, &format!("tts-api-model-{model}"), current,
            el().h(32.0).px(12.0).radius(8.0).center().role("button").label(choice.clone())
                .focusable(true).press_on_return()
                .on_press(move |st: &mut State| { st.api_voice.model = choice.clone(); st.tts_notice.clear(); })
                .child(text(model.to_string()).font(type_::LABEL).color(if current { base() } else { ink() }))));
    }
    let ready = configured && !form.voice.text.trim().is_empty() && row_data["id"] == form.provider;
    col().w_full().gap(10.0)
        .child(row().w_full().flex_wrap().center_y().gap(10.0)
            .child(text(key_status).font(type_::LABEL).color(muted()))
            .child(navigation::link(s,"tts-api-keys",Destination::Settings(SettingsSection::ApiKeys))))
        .child(text("Speech model").font(type_::LABEL).color(muted()))
        .child(models)
        .child(text("Provider voice ID").font(type_::LABEL).color(muted()))
        .child(el().w_full().h(34.0).px(10.0).radius(8.0).fill(panel()).border(1.0,line()).center_y()
            .child(text_input(&form.voice,type_::BODY).key("tts-api-voice").label("Provider voice ID").color(ink())
                .w_full().single_line().on_edit(|st: &mut State| &mut st.api_voice.voice)))
        .child(text(format!("{name} receives spoken reply text from Cascade calls and voice tests. Replies may include memories. Charges may apply."))
            .key("tts-api-notice").font(type_::LABEL).color(muted()).w_full().max_lines(8))
        .child(model_action_button(s,"tts-api-use","Use API voice",ready, |st: &mut State| {
            if st.brain_ui.dev { return; }
            update_tts(st,serde_json::json!({"action":"api","id":st.api_voice.provider,
                "model":st.api_voice.model,"voice":st.api_voice.voice.text.trim()}));
        }).self_start())
}
