use super::*;
mod sample;

// Credentials stay with the host. This form only edits a model and a public
// provider voice ID. Switching providers always restores that provider's form.
pub(super) struct VoiceForm {
    provider: String,
    model: String,
    voice: TextEdit,
    search: TextEdit,
    model_page: usize,
    model_search: TextEdit,
    model_query: String,
    order: ModelOrder,
    free_only: bool,
    sample: Option<sample::Sample>,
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
            model_search: TextEdit::new(""),
            model_query: String::new(),
            order: ModelOrder::Name,
            free_only: false,
            sample: None,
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
            self.sample = None;
            self.free_only = false;
            self.attempted = false;
            self.configured = api["configured"] == true;
            self.revision = api["revision"].clone();
            self.catalog = Value::Null;
            self.search = TextEdit::new("");
            self.page = 0;
        }
        self.provider = provider.to_string();
        self.model = api["model"].as_str().unwrap_or_default().into();
        self.model_search = TextEdit::new("");
        self.model_query.clear();
        self.model_page = model_options(self, api)
            .iter()
            .position(|&id| id == self.model)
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
    if provider == "api-openrouter" { st.api_voice.attempted = false; }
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
    if let Some(sample) = &s.api_voice.sample {
        if s.joined || s.tab != Tab::Voices || s.tts_choose {
            s.api_voice.sample = None;
            return true;
        }
        if sample.finished() {
            if let Err(message) = s.api_voice.sample.take().unwrap().finish() {
                s.api_voice.alert = message;
            }
            return true;
        }
        tx.wake_after(std::time::Duration::from_millis(80));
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
                    if s.api_voice.provider == "api-openrouter" && s.api_voice.catalog.is_null() {
                        s.api_voice.catalog = data;
                        s.api_voice.model_page = model_options(&s.api_voice, &Value::Null)
                            .iter()
                            .position(|&id| id == s.api_voice.model)
                            .unwrap_or(0)
                            / 6;
                    } else {
                        s.api_voice.catalog = data;
                    }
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
        request(s, f.provider == "api-openrouter");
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
    if f.provider == "api-openrouter" {
        list = list.child(text(count).font(type_::LABEL).color(muted()));
    } else {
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
                    f.configured && !fetching,
                    |st| request(st, true),
                )),
        );
    }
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
        let preview = v["preview"] == true;
        let sample_id = id.clone();
        let playing = f.sample.as_ref().is_some_and(|p| p.id == id);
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
        let select = controls::tab(s, &key, chosen, choice);
        if preview {
            let play = model_action_button(s, &format!("tts-preview-{sample_id}"),
                if playing { "Stop" } else { "Preview" }, !s.joined && !fetching, move |st| {
                    let f = &mut st.api_voice;
                    f.sample = None;
                    if !playing && !st.brain_ui.dev && !st.joined {
                        f.alert.clear();
                        f.sample = Some(sample::Sample::start(f.provider.clone(), sample_id.clone()));
                    }
                });
            buttons = buttons.child(col().w(136.).gap(4.).child(select).child(play));
        } else {
            buttons = buttons.child(select);
        }
    }
    list = list.child(buttons);
    if options.iter().any(|v| v["preview"] == true) {
        let detail = if s.joined { "Leave the call to preview voices." }
            else { "Preview plays up to 8 seconds of an existing sample on this device." };
        list = list.child(text(detail).font(type_::LABEL).color(muted()).w_full().max_lines(4));
    }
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
    fn router_orders_unknown_last_and_keeps_draft_until_a_model_is_picked() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            col().w_full().child(tts_card(s))
        }
        for width in [340., 900.] {
            let mut s = State::default();
            preview_router(&mut s);
            s.animations = false;
            let f = &mut s.api_voice;
            f.catalog["prices"]["demo/river"]["minute"] = serde_json::json!(0);
            let low = model_options(f, &Value::Null);
            assert_eq!(low[0], "demo/river");
            assert_eq!(low.last(), Some(&"demo/north"));
            let mut rt = rune::Runtime::new(s, scene, (width, 1600.), rune::Env::new(true, 1.));
            rt.frame(0.);
            for key in [
                "tts-api-fetch",
                "tts-sort-low",
                "tts-sort-high",
                "tts-sort-name",
                "tts-model-search",
                "tts-api-model-demo/sky",
                "tts-api-use",
            ] {
                let [x, _, w, _] = rt.presented(key).expect(key).0;
                assert!(x >= 0. && x + w <= width + 1., "{key} outside {width}");
            }
            rt.click("tts-sort-high");
            rt.frame(0.1);
            let f = &rt.state.api_voice;
            let high = model_options(f, &Value::Null);
            assert_eq!(high[0], "demo/glow");
            assert_eq!(high.last(), Some(&"demo/north"));
            assert_eq!(f.model, "demo/sky");
            assert_eq!(f.voice.text, "Dawn");
            rt.click("tts-api-model-demo/glow");
            rt.frame(0.2);
            let f = &mut rt.state.api_voice;
            assert_eq!(f.model, "demo/glow");
            assert!(f.voice.text.is_empty());
            f.model_search = TextEdit::new("SKY");
            assert_eq!(model_options(f, &Value::Null), vec!["demo/sky"]);
            assert_eq!(rt.state.tts_view["model"], "api-fish");
        }
    }

    #[test]
    fn free_filter_and_sample_controls_preserve_the_active_voice() {
        fn scene(s: &State, _: &mut Cx<State>) -> El {
            col().w_full().child(tts_card(s))
        }
        for width in [340., 900.] {
            let mut s = State::default();
            seed_voice_api(&mut s);
            s.animations = false;
            let mut rt = rune::Runtime::new(s, scene, (width, 1750.), rune::Env::new(true, 1.));
            rt.frame(0.);
            let [x, _, w, _] = rt.presented("tts-preview-demo-river").unwrap().0;
            assert!(x>=0. && x+w<=width+1.);
            assert!(rt.presented("tts-preview-demo-sky").is_none());
            rt.click("tts-preview-demo-river");
            rt.frame(0.1);
            assert!(draft_matches(&rt.state, "demo-studio"));
            rt.update(|st,_| {
                preview_router(st);
                let free = "fish-audio/s3-pro:free";
                st.api_voice.catalog["models"].as_array_mut().unwrap().push(free.into());
                st.api_voice.catalog["prices"][free] = serde_json::json!({"unit":"free","minute":0});
                st.api_voice.catalog["defaults"] = serde_json::json!([free]);
            });
            rt.frame(0.2);
            rt.click("tts-only-free");
            rt.frame(0.3);
            assert_eq!(model_options(&rt.state.api_voice,&Value::Null),vec!["fish-audio/s3-pro:free"]);
            rt.click("tts-api-model-fish-audio/s3-pro:free");
            rt.frame(0.4);
            assert_eq!(rt.state.api_voice.model,"fish-audio/s3-pro:free");
            assert!(rt.state.api_voice.voice.text.is_empty());
            assert!(rt.presented("tts-api-voice").is_some());
            assert_eq!(rt.state.tts_view["model"],"api-fish");
        }
    }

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
        {"id":"demo-studio","name":"Studio","group":"Mine","preview":true},
        {"id":"demo-river","name":"River","group":"Public","preview":true},
        {"id":"demo-sky","name":"Sky","group":"Public"}
    ]});
}

#[derive(Clone, Copy, PartialEq)]
enum ModelOrder {
    Name,
    Lowest,
    Highest,
}

fn minute(price: &Value) -> Option<f64> {
    price["minute"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.)
}

fn price_labels(price: &Value) -> (String, String) {
    let Some(cost) = minute(price) else {
        return ("Price unavailable".into(), "—".into());
    };
    let per_million = |key: &str| format!("${:.2}", price[key].as_f64().unwrap_or_default() * 1e6);
    let rate = match price["unit"].as_str() {
        Some("characters") => format!("{} / 1M characters", per_million("input")),
        Some("tokens") => format!(
            "{} in · {} out / 1M tokens",
            per_million("input"),
            per_million("output")
        ),
        Some("seconds") => format!(
            "${:.4} / second",
            price["output"].as_f64().unwrap_or_default()
        ),
        Some("bytes") => format!("{} / 1M UTF-8 bytes", per_million("input")),
        Some("free") => "Free".into(),
        _ => "Price unavailable".into(),
    };
    let estimate = if cost == 0. {
        "$0".into()
    } else if cost < 0.00001 {
        "< $0.00001".into()
    } else {
        format!("${cost:.5}")
    };
    (rate, estimate)
}

fn model_options<'a>(f: &'a VoiceForm, api: &'a Value) -> Vec<&'a str> {
    let router = f.provider == "api-openrouter";
    let query = f.model_search.text.trim().to_ascii_lowercase();
    let mut options: Vec<_> = f.catalog["models"]
        .as_array()
        .filter(|_| router)
        .or_else(|| api["models"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|m| !router || !f.free_only || f.catalog["prices"][*m]["unit"]=="free")
        .filter(|m| !router || query.is_empty() || m.to_ascii_lowercase().contains(&query))
        .collect();
    if router {
        let prices = &f.catalog["prices"];
        options.sort_by(|&a, &b| {
            use std::cmp::Ordering::*;
            if f.order == ModelOrder::Name {
                return a.cmp(b);
            }
            match (minute(&prices[a]), minute(&prices[b])) {
                (Some(x), Some(y)) => {
                    if f.order == ModelOrder::Lowest {
                        x.total_cmp(&y)
                    } else {
                        y.total_cmp(&x)
                    }
                }
                (Some(_), None) => Less,
                (None, Some(_)) => Greater,
                (None, None) => Equal,
            }
            .then_with(|| a.cmp(b))
        });
    }
    options
}

fn router_filters(s: &State, count: usize) -> El {
    let f = &s.api_voice;
    let fetching = f.fetch.is_some();
    let mut sort = row().w_full().flex_wrap().center_y().gap(6.);
    for (key, label, order) in [
        ("tts-sort-name", "Name", ModelOrder::Name),
        ("tts-sort-low", "Lowest cost", ModelOrder::Lowest),
        ("tts-sort-high", "Highest cost", ModelOrder::Highest),
    ] {
        let selected = order == f.order;
        sort = sort.child(controls::tab(
            s,
            key,
            selected,
            el().h(28.)
                .px(10.)
                .radius(7.)
                .center()
                .role("button")
                .label(label)
                .focusable(true)
                .press_on_return()
                .on_press(move |st: &mut State| {
                    st.api_voice.order = order;
                    st.api_voice.model_page = 0;
                })
                .child(
                    text(label)
                        .font(type_::LABEL)
                        .color(if selected { base() } else { ink() }),
                ),
        ));
    }
    sort = sort.child(controls::tab(s, "tts-only-free", f.free_only,
        el().h(28.).px(10.).radius(7.).center().role("button").label("Free only")
            .focusable(true).press_on_return().on_press(|st:&mut State| {
                st.api_voice.free_only = !st.api_voice.free_only;
                st.api_voice.model_page = 0;
            }).child(text("Free only").font(type_::LABEL).color(if f.free_only {base()} else {ink()}))));
    let status = if f.catalog["pricesStale"] == true || f.catalog["error"].is_string() {
        "Saved prices · Refresh unavailable"
    } else {
        "Estimated USD per minute"
    };
    col().w_full().gap(8.)
        .child(row().w_full().center_y().flex_wrap().gap(8.)
            .child(text(format!("{count} speech models")).font(type_::BODY).color(ink()))
            .child(el().grow(1.).min_w(0.))
            .child(model_action_button(s,"tts-api-fetch",if fetching{"Fetching…"}else{"Fetch models"}, !fetching,|st|request(st,true))))
        .child(el().w_full().h(34.).px(10.).radius(8.).fill(panel()).border(1.,line()).center_y()
            .child(text_input(&f.model_search,type_::BODY).key("tts-model-search").label("Search speech models")
            .placeholder("Search by model or provider",dim()).color(ink()).w_full().single_line()
            .on_edit(|st:&mut State|&mut st.api_voice.model_search)))
        .child(sort)
        .child(text(format!("{status} · 900 characters or bytes, 225 input and 1,500 output tokens or 60 seconds. Actual cost varies."))
          .font(type_::LABEL).color(muted()).w_full().max_lines(6))
}

pub(super) fn preview_router(s: &mut State) {
    seed_voice_api(s);
    edit(s, "api-openrouter");
    s.api_voice.order = ModelOrder::Lowest;
    s.api_voice.catalog = serde_json::json!({
        "models":["demo/alto","demo/river","demo/sky","demo/cedar","demo/luna","demo/glow","demo/north"],
        "prices":{
            "demo/alto":{"unit":"tokens","input":0.0000005,"output":0.00001,"minute":0.0151125},
            "demo/river":{"unit":"characters","input":0.000002,"minute":0.0018},
            "demo/sky":{"unit":"characters","input":0.000004,"minute":0.0036},
            "demo/cedar":{"unit":"characters","input":0.000012,"minute":0.0108},
            "demo/luna":{"unit":"characters","input":0.00002,"minute":0.018},
            "demo/glow":{"unit":"seconds","output":0.0025,"minute":0.15}
        },
        "voices":[{"id":"Dawn","name":"Dawn","model":"demo/sky","group":"demo"},
                  {"id":"Dusk","name":"Dusk","model":"demo/sky","group":"demo"}]
    });
    s.api_voice.model = "demo/sky".into();
    s.api_voice.voice = TextEdit::new("Dawn");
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
    let router = form.provider == "api-openrouter";
    let mut models = if router {
        col().w_full().gap(4.)
    } else {
        row().w_full().flex_wrap().center_y().gap(8.)
    };
    let choices = model_options(form, api);
    let pages = choices.len().div_ceil(6).max(1);
    let page = if form.model_query != form.model_search.text {
        0
    } else {
        form.model_page.min(pages - 1)
    };
    let mut group = col().w_full().gap(6.);
    if router {
        group = group.child(router_filters(s, choices.len()));
        if choices.is_empty() {
            group = group.child(text("No matching models").font(type_::LABEL).color(muted()));
        }
        group = group.child(
            text(format!("Selected · {}", form.model))
                .font(type_::LABEL)
                .color(ink())
                .w_full()
                .max_lines(3),
        );
    } else {
        group = group.child(text("Speech model").font(type_::LABEL).color(muted()));
    }
    if pages > 1 {
        group = group.child(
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
                    move |st| {
                        st.api_voice.model_query = st.api_voice.model_search.text.clone();
                        st.api_voice.model_page = page.saturating_sub(1)
                    },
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
                    move |st| {
                        st.api_voice.model_query = st.api_voice.model_search.text.clone();
                        st.api_voice.model_page = page + 1
                    },
                )),
        );
    }
    for &model in choices.iter().skip(6 * page).take(6) {
        let current = model == form.model;
        let choice = model.to_owned();
        let fg = if current { base() } else { ink() };
        let mut button = if router {
            row().w_full().h(46.).gap(6.).center_y()
        } else {
            el().h(32.).center()
        };
        let mut label = choice.clone();
        if router {
            let (rate, estimate) = if let Some(reason) = form.catalog["unavailable"][model].as_str() {
                (reason.to_owned(), "—".into())
            } else { price_labels(&form.catalog["prices"][model]) };
            label = format!("{model}, {rate}, {estimate} estimated per minute");
            button = button
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(2.)
                        .child(
                            text(choice.clone())
                                .font(type_::LABEL)
                                .w_full()
                                .max_lines(1)
                                .truncate()
                                .color(fg),
                        )
                        .child(
                            text(rate)
                                .font(type_::LABEL)
                                .w_full()
                                .max_lines(1)
                                .truncate()
                                .color(if current { base() } else { muted() }),
                        ),
                )
                .child(text(estimate).font(type_::BODY).color(fg));
        } else {
            button = button.child(text(choice.clone()).font(type_::LABEL).color(fg));
        }
        models = models.child(controls::tab(
            s,
            &format!("tts-api-model-{model}"),
            current,
            button
                .px(10.)
                .radius(8.)
                .role("button")
                .label(label)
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
                }),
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
    let blocked = form.catalog["unavailable"][&form.model].as_str();
    let default_voice = router && form.catalog["defaults"].as_array()
        .is_some_and(|ids| ids.iter().any(|id| id == &form.model));
    let fish_id = default_voice && form.model.starts_with("fish-audio/");
    let field = if fish_id {
        "Fish Audio voice ID · Optional".to_string()
    } else {
        chosen.map(|name| format!("Provider voice ID · {name}")).unwrap_or_else(|| "Provider voice ID".into())
    };
    let id = form.voice.text.trim();
    let valid = if default_voice {
        id.is_empty() || (fish_id && id.len()==32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    } else {
        (!router || chosen.is_some()) && !id.is_empty()
    };
    let ready = configured && blocked.is_none() && valid && row_data["id"] == form.provider;
    let mut body = col().w_full().gap(10.0)
        .child(row().w_full().flex_wrap().center_y().gap(10.0)
            .child(text(key_status).font(type_::LABEL).color(muted()))
            .child(navigation::link(s,"tts-api-keys",Destination::Settings(SettingsSection::ApiKeys))))
        .child(group.child(models));
    if let Some(reason) = blocked {
        body = body.child(text(reason.to_owned()).font(type_::LABEL).color(muted()).w_full().max_lines(3));
    } else {
        if default_voice {
            let note = if fish_id { "Leave blank for the provider default, or enter a 32-character Fish Audio voice ID." }
                else { "Provider default · This model has no named voice presets." };
            body = body.child(text(note).font(type_::LABEL).color(muted()).w_full().max_lines(4));
        } else {
            body = body.child(picker(s));
        }
        if !default_voice || fish_id {
            body = body.child(text(field).font(type_::LABEL).color(muted()).w_full().max_lines(2).truncate())
                .child(el().w_full().h(34.0).px(10.0).radius(8.0).fill(panel()).border(1.0,line()).center_y()
                    .child(text_input(&form.voice,type_::BODY).key("tts-api-voice").label("Provider voice ID").color(ink())
                        .w_full().single_line().on_edit(|st: &mut State| &mut st.api_voice.voice)));
        }
    }
    body
        .child(text(format!("{name} receives spoken reply text from Cascade calls and voice tests. Replies may include memories. Charges may apply."))
            .key("tts-api-notice").font(type_::LABEL).color(muted()).w_full().max_lines(8))
        .child(model_action_button(s,"tts-api-use","Use API voice",ready, |st: &mut State| {
            if st.brain_ui.dev { return; }
            update_tts(st,serde_json::json!({"action":"api","id":st.api_voice.provider,
                "model":st.api_voice.model,"voice":st.api_voice.voice.text.trim()}));
        }).self_start())
}
