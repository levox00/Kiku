use super::*;

// Credentials stay with the host. This form only edits a model and a public
// provider voice ID. Switching providers always restores that provider's form.
pub(super) struct VoiceForm {
    provider: String,
    model: String,
    voice: TextEdit,
    search: TextEdit,
    model_page: usize,
    page: usize,
    query: String,
    fetch: Option<Fetch>,
    attempted: bool,
    configured: bool,
    catalog: Value,
    revision: Value,
    pub alert: String,
    last: u64,
}

impl VoiceForm {
    pub(super) fn new() -> Self {
        Self {
            provider: String::new(),
            model: String::new(),
            voice: TextEdit::new(""),
            search: TextEdit::new(""),
            model_page: 0,
            page: 0,
            query: String::new(),
            fetch: None,
            attempted: false,
            configured: false,
            catalog: Value::Null,
            revision: Value::Null,
            alert: String::new(),
            last: 0,
        }
    }

    fn load(&mut self, provider: &str, api: &serde_json::Value) {
        if self.provider != provider
            || self.revision != api["revision"]
            || self.configured != (api["configured"] == true)
        {
            self.fetch = None;
            self.attempted = false;
            self.configured = api["configured"] == true;
            self.revision = api["revision"].clone();
            self.catalog = Value::Null;
            self.search = TextEdit::new("");
            self.page = 0;
        }
        self.provider = provider.to_string();
        self.model = api["model"].as_str().unwrap_or_default().into();
        self.model_page = api["models"]
            .as_array()
            .and_then(|a| a.iter().position(|v| v == &self.model))
            .unwrap_or(0)
            / 6;
        self.voice = TextEdit::new(api["voice"].as_str().unwrap_or_default());
    }
}

pub(super) fn edit(st: &mut State, provider: &str) {
    let Some(row) = st.tts_view["models"].as_array().and_then(|rows| {
        rows.iter()
            .find(|row| row["id"] == provider && row["api"].is_object())
    }) else {
        return;
    };
    st.api_voice.load(provider, &row["api"]);
    st.tts_edit_model = provider.to_string();
    st.tts_choose = false;
    st.tts_notice.clear();
}

pub(super) fn sync(st: &mut State) {
    let err = &st.tts_view["speechError"];
    if let Some(at) = err["at"].as_u64().filter(|v| *v > st.api_voice.last) {
        st.api_voice.last = at;
        st.api_voice.alert = err["message"].as_str().unwrap_or_default().into();
    }
    if let Some(row) = st.tts_view["models"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == st.api_voice.provider))
    {
        let api = &row["api"];
        if st.api_voice.revision != api["revision"]
            || st.api_voice.configured != (api["configured"] == true)
        {
            st.api_voice
                .load(row["id"].as_str().unwrap_or_default(), api);
        }
    }
    let active = st.tts_view["model"].as_str().unwrap_or_default();
    if st.tts_edit_model.is_empty() && active != st.api_voice.provider {
        if let Some(api) = st.tts_view["models"].as_array().and_then(|rows| {
            rows.iter()
                .find(|row| row["id"] == active && row["api"].is_object())
        }) {
            st.api_voice.load(active, &api["api"]);
        }
    }
}

type Value = serde_json::Value;
type Fetch = std::thread::JoinHandle<Result<Value, String>>;

fn request(st: &mut State, force: bool) {
    let f = &mut st.api_voice;
    if st.brain_ui.dev || f.fetch.is_some() {
        return;
    }
    let id = f.provider.clone();
    f.attempted = true;
    f.fetch = Some(std::thread::spawn(move || {
        let mut v =
            bridge::save_voice(&serde_json::json!({"action":"catalog","id":id,"force":force}))?;
        Ok(v["catalog"].take())
    }));
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.brain_ui.dev {
        return false;
    }
    if let Some(job) = &s.api_voice.fetch {
        if !job.is_finished() {
            tx.wake_after(std::time::Duration::from_millis(100));
            return false;
        }
        let result = s.api_voice.fetch.take().unwrap().join();
        match result {
            Ok(Ok(data)) => {
                if let Some(msg) = data["error"].as_str().or_else(|| data["warning"].as_str()) {
                    s.api_voice.alert = msg.into();
                } else if !data["voices"].is_array() {
                    s.api_voice.alert = "No voice list received. Try Fetch again.".into();
                } else {
                    s.api_voice.alert.clear();
                }
                if data["voices"].is_array() {
                    s.api_voice.catalog = data;
                }
            }
            _ => s.api_voice.alert = "Voice fetch failed. Check Studio and try again.".into(),
        }
        refresh_tts(s);
        return true;
    }
    let f = &s.api_voice;
    if s.tab == Tab::Voices
        && !s.tts_choose
        && !f.attempted
        && (f.configured || f.provider == "api-openrouter")
        && (s.tts_edit_model == f.provider
            || (s.tts_edit_model.is_empty() && s.tts_view["model"] == f.provider))
    {
        request(s, false);
        tx.wake_after(std::time::Duration::from_millis(100));
        return true;
    }
    false
}

pub(super) fn overlay(s: &State, root: El, width: f32) -> El {
    if s.api_voice.alert.is_empty() {
        return root;
    }
    let w = (width - 24.).clamp(160., 380.);
    root.child(
        col()
            .absolute(width - w - 12., 12.)
            .w(w)
            .padding(14.)
            .gap(10.)
            .radius(10.)
            .fill(raised())
            .border(1., rim())
            .child(text("API voice error").font(type_::BODY).color(ink()))
            .child(
                text(s.api_voice.alert.clone())
                    .key("tts-api-alert")
                    .w_full()
                    .max_lines(7)
                    .font(type_::LABEL)
                    .color(ink()),
            )
            .child(
                model_action_button(s, "tts-api-dismiss", "Dismiss", true, |st| {
                    st.api_voice.alert.clear()
                })
                .self_start(),
            ),
    )
}

fn picker(s: &State) -> El {
    let f = &s.api_voice;
    let fetching = f.fetch.is_some();
    let mut list = col().w_full().gap(8.);
    let rows = f.catalog["voices"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let query = f.search.text.trim().to_lowercase();
    let options: Vec<_> = rows
        .iter()
        .filter(|v| f.provider != "api-openrouter" || v["model"] == f.model)
        .filter(|v| {
            query.is_empty()
                || ["name", "group", "id"].iter().any(|k| {
                    v[*k]
                        .as_str()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&query)
                })
        })
        .collect();
    let pages = options.len().div_ceil(6).max(1);
    let page = if f.query == query {
        f.page.min(pages - 1)
    } else {
        0
    };
    let label = if fetching { "Fetching…" } else { "Fetch" };
    let count = if rows.is_empty() {
        "Voice library".into()
    } else {
        format!(
            "{} voices{}",
            options.len(),
            if f.catalog["limited"] == true {
                " · Provider limit"
            } else {
                ""
            }
        )
    };
    list = list.child(
        row()
            .w_full()
            .center_y()
            .gap(8.)
            .flex_wrap()
            .child(text(count).font(type_::LABEL).color(muted()))
            .child(model_action_button(
                s,
                "tts-api-fetch",
                label,
                (f.configured || f.provider == "api-openrouter") && !fetching,
                |st| request(st, true),
            )),
    );
    if rows.is_empty() {
        return list;
    }
    list = list.child(
        el().w_full()
            .h(34.)
            .px(10.)
            .radius(8.)
            .fill(panel())
            .border(1., line())
            .center_y()
            .child(
                text_input(&f.search, type_::BODY)
                    .key("tts-api-search")
                    .label("Search voices")
                    .color(ink())
                    .placeholder("Search voices by name, group or ID", dim())
                    .w_full()
                    .single_line()
                    .on_edit(|st: &mut State| &mut st.api_voice.search),
            ),
    );
    let mut buttons = row().w_full().gap(6.).flex_wrap();
    for v in options.iter().skip(6 * page).take(6) {
        let id = v["id"].as_str().unwrap_or_default().to_string();
        let name = v["name"].as_str().unwrap_or_default();
        let group = v["group"].as_str().unwrap_or_default();
        let chosen = f.voice.text.trim() == id;
        let key = format!("tts-api-pick-{id}");
        let choice = col()
            .w(136.)
            .h(46.)
            .px(9.)
            .radius(8.)
            .center()
            .gap(3.)
            .role("button")
            .label(format!("{name}, {group}"))
            .focusable(true)
            .press_on_return()
            .on_press(move |st: &mut State| {
                st.api_voice.voice = TextEdit::new(&id);
                st.tts_notice.clear();
            })
            .child(
                text(name.to_string())
                    .w_full()
                    .max_lines(1)
                    .truncate()
                    .font(type_::LABEL)
                    .color(if chosen { base() } else { ink() }),
            )
            .child(
                text(if chosen {
                    "Selected".into()
                } else {
                    group.to_string()
                })
                .w_full()
                .font(type_::LABEL)
                .color(if chosen { base() } else { muted() }),
            );
        buttons = buttons.child(controls::tab(s, &key, chosen, choice));
    }
    list = list.child(buttons);
    if pages > 1 {
        let prev = query.clone();
        list = list.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(8.)
                .center_y()
                .child(model_action_button(
                    s,
                    "tts-api-prev",
                    "Previous",
                    page > 0,
                    move |st| {
                        st.api_voice.page = page.saturating_sub(1);
                        st.api_voice.query = prev.clone();
                    },
                ))
                .child(
                    text(format!("{} / {pages}", page + 1))
                        .font(type_::LABEL)
                        .color(muted()),
                )
                .child(model_action_button(
                    s,
                    "tts-api-next",
                    "Next",
                    page + 1 < pages,
                    move |st| {
                        st.api_voice.page = page + 1;
                        st.api_voice.query = query.clone();
                    },
                )),
        );
    }
    list
}

#[cfg(test)]
pub(super) fn draft_matches(s: &State, id: &str) -> bool {
    s.api_voice.voice.text == id
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speech_error_appears_during_call_and_stays_dismissed() {
        let mut s = State::default();
        seed_voice_api(&mut s);
        s.tab = Tab::Call;
        s.joined = true;
        s.tts_view["speechError"] =
            serde_json::json!({"at":42,"message":"Fish Audio · No audio returned."});
        sync(&mut s);
        let mut rt = rune::Runtime::new(s, view, (900., 840.), rune::Env::new(true, 1.));
        rt.frame(0.);
        assert!(rt.presented("tts-api-alert").is_some());
        rt.click("tts-api-dismiss");
        sync(&mut rt.state);
        rt.frame(0.1);
        assert!(rt.state.api_voice.alert.is_empty());
    }
}

pub(super) fn preview(s: &mut State) {
    s.api_voice.catalog = serde_json::json!({"voices":[
        {"id":"demo-studio","name":"Studio","group":"Mine"},
        {"id":"demo-river","name":"River","group":"Public"},
        {"id":"demo-sky","name":"Sky","group":"Public"}
    ]});
}

pub(super) fn editor(s: &State, row_data: &serde_json::Value) -> El {
    let api = &row_data["api"];
    let configured = api["configured"] == true;
    let form = &s.api_voice;
    let name = row_data["label"].as_str().unwrap_or("Speech API");
    let key_status = if configured {
        "API key configured"
    } else {
        "Add a key to use this provider."
    };
    let mut models = row().w_full().flex_wrap().center_y().gap(8.0);
    let choices = api["models"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let pages = choices.len().div_ceil(6).max(1);
    let page = form.model_page.min(pages - 1);
    let mut group = col().w_full().gap(6.);
    if pages > 1 {
        group = group
            .child(
                text(format!("Selected · {}", form.model))
                    .font(type_::LABEL)
                    .color(ink())
                    .w_full()
                    .max_lines(2),
            )
            .child(
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(6.)
                    .center_y()
                    .child(model_action_button(
                        s,
                        "model-prev",
                        "Previous",
                        page > 0,
                        move |st| st.api_voice.model_page = page.saturating_sub(1),
                    ))
                    .child(
                        text(format!("{} / {}", page + 1, pages))
                            .font(type_::LABEL)
                            .color(muted()),
                    )
                    .child(model_action_button(
                        s,
                        "model-next",
                        "Next",
                        page + 1 < pages,
                        move |st| st.api_voice.model_page = page + 1,
                    )),
            );
    }
    for model in choices
        .iter()
        .skip(6 * page)
        .take(6)
        .filter_map(|m| m.as_str())
    {
        let current = model == form.model;
        let choice = model.to_string();
        models = models.child(controls::tab(
            s,
            &format!("tts-api-model-{model}"),
            current,
            el().h(32.0)
                .px(12.0)
                .radius(8.0)
                .center()
                .role("button")
                .label(choice.clone())
                .focusable(true)
                .press_on_return()
                .on_press(move |st: &mut State| {
                    if st.api_voice.provider == "api-openrouter" && st.api_voice.model != choice {
                        st.api_voice.voice = TextEdit::new("");
                        st.api_voice.search = TextEdit::new("");
                        st.api_voice.page = 0;
                    }
                    st.api_voice.model = choice.clone();
                    st.tts_notice.clear();
                })
                .child(
                    text(model.to_string())
                        .font(type_::LABEL)
                        .color(if current { base() } else { ink() }),
                ),
        ));
    }
    let chosen = form.catalog["voices"]
        .as_array()
        .and_then(|voices| {
            voices.iter().find(|v| {
                v["id"] == form.voice.text.trim()
                    && (form.provider != "api-openrouter" || v["model"] == form.model)
            })
        })
        .and_then(|v| v["name"].as_str());
    let field = chosen
        .map(|name| format!("Provider voice ID · {name}"))
        .unwrap_or_else(|| "Provider voice ID".into());
    let ready = configured
        && (form.provider != "api-openrouter" || chosen.is_some())
        && !form.voice.text.trim().is_empty()
        && row_data["id"] == form.provider;
    col().w_full().gap(10.0)
        .child(row().w_full().flex_wrap().center_y().gap(10.0)
            .child(text(key_status).font(type_::LABEL).color(muted()))
            .child(navigation::link(s,"tts-api-keys",Destination::Settings(SettingsSection::ApiKeys))))
        .child(text("Speech model").font(type_::LABEL).color(muted()))
        .child(group.child(models))
        .child(picker(s))
        .child(text(field).font(type_::LABEL).color(muted()).w_full().max_lines(2).truncate())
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
