use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Form {
    pub open: bool,
    pub role: Option<&'static str>,
    pub assigned: Value,
    labels: Value,
    pub status: Value,
    pub persona_model: Value,
    pub saving_route: Option<&'static str>,
    pub route_error: String,
    provider: String,
    models: Vec<String>,
    search: TextEdit,
    selected: String,
    thinking: String,
    options: Value,
    shown: usize,
    free: bool,
    error: String,
    job: Option<std::thread::JoinHandle<Result<Value, String>>>,
}
impl Form {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn provider(&self) -> &str {
        if self.provider.is_empty() {
            "9router"
        } else {
            &self.provider
        }
    }
    fn matches(&self, id: &str) -> bool {
        let q = self.search.text.trim().to_ascii_lowercase();
        let lower =
            format!("{} {}", id, self.labels[id].as_str().unwrap_or("")).to_ascii_lowercase();
        (!self.free || id.ends_with("-free") || id.ends_with(":free")) && lower.contains(&q)
    }
    fn choose(&mut self, model: String) {
        self.selected = model;
        if self.role.is_some() {
            self.thinking = if self.active()["model"] == self.selected
                && self.active()["provider"] == self.provider()
            {
                self.active()["thinking"].as_str().unwrap_or("auto")
            } else if self.options[&self.selected]["off"] == true {
                "off"
            } else {
                "auto"
            }
            .into();
            return;
        }
        self.thinking = self.options[&self.selected]["saved"]
            .as_str()
            .unwrap_or("auto")
            .to_owned();
    }
    fn active(&self) -> &Value {
        match self.role {
            Some(role) => &self.assigned[role],
            None => &self.status["active"],
        }
    }
    fn changed(&self) -> bool {
        let active = self.active();
        active["model"] != self.selected
            || active["provider"] != self.provider()
            || active["thinking"].as_str().unwrap_or("auto") != self.thinking
    }
    fn request(&self, action: &str) -> Value {
        let action = if action == "use" && self.role.is_some() {
            "assign"
        } else {
            action
        };
        json!({"action":action,"role":self.role,"provider":self.provider(),"model":self.selected,"thinking":self.thinking})
    }
    fn receive(&mut self, reply: Result<Value, String>) -> bool {
        let value = match reply {
            Ok(v) if v["ok"] == true => v,
            Ok(v) => {
                self.error = v["error"]
                    .as_str()
                    .unwrap_or("Could not change conversation.")
                    .to_owned();
                return false;
            }
            Err(e) => {
                self.error = e;
                return false;
            }
        };
        self.error.clear();
        if let Some(list) = value["models"].as_array() {
            self.models = list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            self.labels = value["labels"].clone();
            self.options = value["thinking"].clone();
            self.status = json!({"active":value["active"],"locked":value["locked"]});
            let current = self.active()["model"].as_str().unwrap_or("");
            let selected = self
                .models
                .iter()
                .find(|id| id.as_str() == current && self.active()["provider"] == self.provider())
                .or_else(|| {
                    if self.role.is_none() {
                        self.models.first()
                    } else {
                        None
                    }
                })
                .cloned()
                .unwrap_or_default();
            self.choose(selected);
            self.shown = 8;
            false
        } else {
            if let Some(id) = value["active"]["model"].as_str()
                && value["active"]["provider"] == self.provider()
                && self.options[id].is_object()
            {
                self.options[id]["saved"] = value["active"]["thinking"].clone();
            }
            self.status = value;
            true
        }
    }
}

pub(super) fn edit_task(s: &mut State, role: &'static str) {
    if s.conversation.busy() {
        return;
    }
    s.conversation.role = Some(role);
    s.conversation.assigned = s.model_routing["dedicated"].clone();
    s.conversation.route_error.clear();
    let provider = s.conversation.active()["provider"]
        .as_str()
        .unwrap_or("9router")
        .to_owned();
    fetch(s, &provider);
}

pub(super) fn open(s: &mut State) {
    s.conversation.open = true;
    if s.conversation.busy() {
        return;
    }
    if s.conversation.role.take().is_some() {
        s.conversation.models.clear();
    }
    if s.conversation.models.is_empty() {
        let provider = s.conversation.status["active"]["provider"]
            .as_str()
            .unwrap_or("9router")
            .to_owned();
        fetch(s, &provider);
    }
}
fn start(s: &mut State, action: &str) {
    if s.brain_ui.dev || s.conversation.job.is_some() {
        return;
    }
    let f = &mut s.conversation;
    let body = f.request(action);
    if action == "use" && f.role.is_some() {
        f.saving_route = f.role;
    }
    f.error.clear();
    f.job = Some(std::thread::spawn(move || bridge::conversation(&body)));
}

// Serialize routing changes with provider changes. Send only the key that was
// displayed when the user opted in, never a provider URL or a credential.
pub(super) fn set_route(s: &mut State, role: &'static str, enabled: bool, model_key: &Value) {
    let f = &mut s.conversation;
    if s.brain_ui.dev || f.busy() || s.joined || s.offline || !s.models_valid {
        return;
    }
    let body = json!({"action":"route","role":role,"enabled":enabled,"modelKey":model_key});
    f.route_error.clear();
    f.saving_route = Some(role);
    f.job = Some(std::thread::spawn(move || bridge::conversation(&body)));
}

fn route_result(reply: Result<Value, String>, role: &str) -> Result<Value, String> {
    let v = reply?;
    if v["ok"] == true && v["routing"][role].is_boolean() {
        Ok(v["routing"].clone())
    } else {
        Err(v["error"]
            .as_str()
            .unwrap_or("Could not verify the selection. Refresh Studio and try again.")
            .to_owned())
    }
}
fn fetch(s: &mut State, provider: &str) {
    let f = &mut s.conversation;
    if f.job.is_some() {
        return;
    }
    f.provider = provider.to_owned();
    f.models.clear();
    f.selected.clear();
    f.search = TextEdit::new("");
    f.free = false;
    start(s, "fetch");
}
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let f = &mut s.conversation;
    let Some(job) = &f.job else { return false };
    if !job.is_finished() {
        tx.wake_after(std::time::Duration::from_millis(100));
        return false;
    }
    let reply = f
        .job
        .take()
        .unwrap()
        .join()
        .unwrap_or_else(|_| Err("Conversation request interrupted.".into()));
    if let Some(role) = f.saving_route.take() {
        match route_result(reply, role) {
            Ok(routing) => {
                s.model_routing = routing;
                f.route_error.clear();
                f.role = None;
                f.models.clear();
            }
            Err(message) => {
                let task = if role == "tools" {
                    "Discord tools"
                } else {
                    "Brain builder"
                };
                f.route_error = format!("{task} · {message}");
            }
        }
        // A timeout can follow a successful write, or the model may have
        // changed. Reconcile from the host even when saving failed.
        refresh_models(s);
        refresh_resident(s);
    } else if f.receive(reply) {
        f.route_error.clear();
        s.test_choices.remove("dialog");
        refresh_models(s);
        refresh_resident(s);
    }
    if s.conversation.open && s.conversation.role.is_some() {
        open(s);
    }
    true
}
fn note(body: impl Into<String>, color: rune::Color) -> El {
    text(body.into())
        .font(type_::LABEL)
        .color(color)
        .w_full()
        .wrap_anywhere()
}
fn thinking_label(mode: &str) -> String {
    match mode {
        "auto" => "Auto".into(),
        "on" => "On".into(),
        "off" => "Off".into(),
        "xhigh" => "Extra high".into(),
        _ if mode.starts_with("tokens:") => format!("{} tokens", &mode[7..]),
        _ => {
            let mut label = mode.to_owned();
            if let Some(first) = label.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            label
        }
    }
}

fn thinking_choice(s: &State, mode: &str, value: &str, selected: bool) -> El {
    let label = thinking_label(mode);
    let value = value.to_owned();
    let button = el()
        .h(28.)
        .px(10.)
        .center()
        .radius(7.)
        .role("button")
        .label(format!(
            "Thinking · {label}{}",
            if selected { " · Selected" } else { "" }
        ))
        .focusable(true)
        .press_on_return()
        .on_press(move |st: &mut State| {
            if st.conversation.job.is_none() {
                st.conversation.thinking = value.clone();
            }
        })
        .child(
            text(label)
                .font(type_::LABEL)
                .color(if selected { base() } else { ink() }),
        );
    controls::tab(s, &format!("thinking-{mode}"), selected, button)
}

fn thinking_controls(s: &State) -> El {
    let f = &s.conversation;
    let opt = &f.options[&f.selected];
    let Some(default) = opt["on"].as_str() else {
        return note("Thinking · No controls reported for this model", muted());
    };
    let mode = f.thinking.as_str();
    let enabled = !matches!(mode, "auto" | "off");
    let mut modes = row()
        .key("conversation-thinking-modes")
        .w_full()
        .gap(6.)
        .center_y()
        .flex_wrap()
        .child(text("Thinking").font(type_::LABEL).color(ink()))
        .child(thinking_choice(s, "auto", "auto", mode == "auto"));
    if opt["off"] == true {
        modes = modes.child(thinking_choice(s, "off", "off", mode == "off"));
    }
    modes = modes.child(thinking_choice(
        s,
        "on",
        if enabled { mode } else { default },
        enabled,
    ));
    let mut body = col().w_full().gap(8.).child(modes);
    if enabled
        && let Some(levels) = opt["levels"].as_array()
        && !levels.is_empty()
    {
        let mut choices = row()
            .key("conversation-thinking-strength")
            .w_full()
            .gap(6.)
            .center_y()
            .flex_wrap()
            .child(text("Strength").font(type_::LABEL).color(ink()));
        if default == "on" {
            choices = choices.child(thinking_choice(s, "default", "on", mode == "on"));
        }
        for level in levels.iter().filter_map(Value::as_str) {
            choices = choices.child(thinking_choice(s, level, level, mode == level));
        }
        body = body.child(choices);
    }
    let hint = if opt["off"] != true {
        "This route offers no Off setting. Auto lets the provider decide."
    } else if enabled {
        "More thinking can increase response time and token charges."
    } else {
        "Auto uses the provider default. Off requests a faster reply."
    };
    body.child(note(hint, muted()).key("conversation-thinking-hint"))
}

pub(super) fn panel_view(s: &State) -> El {
    let f = &s.conversation;
    let busy = f.job.is_some();
    let active = f.active();
    let task = match f.role {
        Some("brain") => "Brain builder",
        Some(_) => "Discord tools",
        None => "Conversation",
    };
    let local = f.provider() == "local";
    let locked = f.role.is_none() && f.status["locked"] == true;
    let status = if locked {
        "Managed by environment settings".to_owned()
    } else if let Some(id) = active["model"].as_str() {
        format!(
            "{} · {id} · Thinking {}",
            if active["provider"] == "9router" {
                "9Router"
            } else {
                "OpenRouter"
            },
            thinking_label(active["thinking"].as_str().unwrap_or("auto"))
        )
    } else {
        "Local models".to_owned()
    };
    let mut body = col()
        .w_full()
        .gap(12.)
        .child(note(format!("Active conversation  ·  {status}"), ink()));
    if let Some(role) = f.role {
        body = col().w_full().gap(10.).child(
            row()
                .w_full()
                .center_y()
                .gap(8.)
                .flex_wrap()
                .child(
                    text(format!("Choose a model for {task}"))
                        .font(type_::BODY)
                        .color(ink()),
                )
                .child(el().grow(1.))
                .child(model_action_button(
                    s,
                    "task-cancel",
                    "Cancel",
                    !busy,
                    |st| {
                        st.conversation.role = None;
                        st.conversation.models.clear();
                        st.conversation.route_error.clear();
                    },
                )),
        );
        if !f.route_error.is_empty() {
            body = body.child(note(f.route_error.clone(), oklch(0.8, 0.15, 30.)).role("alert"));
        }
        if s.joined {
            body = body.child(note("Leave the call to save changes.", muted()));
        }
        let current = active["label"]
            .as_str()
            .unwrap_or(if s.model_routing[role] == true {
                "Conversation"
            } else if role == "brain" {
                "Local builder"
            } else {
                "Off"
            });
        body = body.child(note(format!("Current · {current}"), muted()));
    } else if !active.is_null() && !locked {
        body = body.child(
            row()
                .w_full()
                .center_y()
                .gap(8.)
                .flex_wrap()
                .child(model_action_button(
                    s,
                    "conversation-local",
                    "Use local models",
                    !busy,
                    |st| start(st, "local"),
                ))
                .child(navigation::link(
                    s,
                    "api-conversation-task",
                    Destination::ModelTask(model_tasks::Task::Conversation),
                )),
        );
    }
    let mut providers = row().w_full().center_y().gap(8.).flex_wrap();
    for (id, label) in [
        ("9router", "9Router"),
        ("openrouter", "OpenRouter"),
        ("local", "Installed"),
    ] {
        if id == "local" && f.role.is_none() {
            continue;
        }
        let selected = f.provider() == id;
        providers = providers.child(controls::tab(
            s,
            &format!("conversation-{id}"),
            selected,
            el().h(30.)
                .px(10.)
                .center()
                .radius(7.)
                .role("button")
                .label(label)
                .focusable(true)
                .press_on_return()
                .on_press(move |st: &mut State| {
                    if !selected {
                        fetch(st, id)
                    }
                })
                .child(
                    text(label)
                        .font(type_::LABEL)
                        .color(if selected { base() } else { ink() }),
                ),
        ));
    }
    providers = providers.child(el().grow(1.)).child(model_action_button(
        s,
        "conversation-fetch",
        if busy {
            "Working…"
        } else if local {
            "Refresh"
        } else {
            "Fetch models"
        },
        !busy,
        |st| {
            let p = st.conversation.provider().to_owned();
            fetch(st, &p)
        },
    ));
    body=body.child(providers).child(note(if local {
        "Installed text models run in a separate CPU process on first use and need additional RAM. Install more models from Library."
    } else if f.provider()=="9router"{
        "Run 9Router on localhost:20128. Search by model or connected provider, such as cl/ for Cline or oc/ for OpenCode."
    }else{"Add your OpenRouter key in Settings → API keys."},muted()));
    if local && f.models.is_empty() && !busy {
        body = body
            .child(note("No local text models installed.", ink()))
            .child(navigation::link(
                s,
                "task-library",
                Destination::Models(false),
            ));
    }
    if !f.error.is_empty() {
        body = body.child(note(f.error.clone(), oklch(0.8, 0.15, 30.)).role("alert"));
    }
    if !f.models.is_empty() {
        if !local {
            let disclosure = match f.role {
                Some("brain") => {
                    "Saving sends permitted transcripts and recent context, including queued work, to this provider. Charges may apply."
                }
                Some(_) => {
                    "Saving sends eligible Discord requests and conversation excerpts to this provider. Server permissions still apply. Charges may apply."
                }
                None => {
                    "Using an API sends conversation text, names and relevant Brain context to the provider. Charges may apply. Free labels come from model IDs."
                }
            };
            body = body.child(note(disclosure, muted()));
        }
        let matches: Vec<_> = f.models.iter().filter(|id| f.matches(id)).collect();
        let visible = matches.iter().any(|id| **id == f.selected);
        let same = active["model"] == f.selected && active["provider"] == f.provider();
        body = body.child(
            el().w_full()
                .h(36.)
                .padding(8.)
                .radius(7.)
                .fill(panel())
                .border(1., line())
                .child(
                    text_input(&f.search, type_::BODY)
                        .key("conversation-search")
                        .label("Search models")
                        .placeholder("Search by model or provider", dim())
                        .color(ink())
                        .w_full()
                        .on_edit(|st: &mut State| &mut st.conversation.search),
                ),
        );
        body = body.child(
            row()
                .w_full()
                .center_y()
                .gap(8.)
                .flex_wrap()
                .child(if local {
                    el()
                } else {
                    model_action_button(
                        s,
                        "conversation-free",
                        if f.free { "Show all" } else { "Free only" },
                        !busy,
                        |st| st.conversation.free = !st.conversation.free,
                    )
                })
                .child(
                    text(format!("{} / {} models", matches.len(), f.models.len()))
                        .font(type_::LABEL)
                        .color(muted()),
                )
                .child(el().grow(1.))
                .child(model_action_button(
                    s,
                    "conversation-use",
                    if same && visible && f.changed() {
                        "Save thinking"
                    } else if same && visible {
                        "Active model"
                    } else {
                        match f.role {
                            Some("brain") => "Use for Brain",
                            Some(_) => "Use for Discord tools",
                            None => "Use API model",
                        }
                    },
                    !busy
                        && visible
                        && f.changed()
                        && !locked
                        && !s.joined
                        && (f.role.is_none() || (s.models_valid && !s.offline)),
                    |st| start(st, "use"),
                )),
        );
        if visible {
            body = body.child(note(
                format!(
                    "Selected  ·  {}",
                    f.labels[&f.selected].as_str().unwrap_or(&f.selected)
                ),
                ink(),
            ));
            if !locked && !local {
                body = body.child(thinking_controls(s));
            }
        }
        if matches.is_empty() {
            body = body.child(note(
                "No matches. Try a different name or clear the free filter.",
                muted(),
            ));
        }
        for (i, id) in matches.iter().take(f.shown).enumerate() {
            let id = (**id).clone();
            let selected = f.selected == id;
            let name = f.labels[&id].as_str().unwrap_or(&id).to_owned();
            body = body.child(pressable(
                el().w_full()
                    .padding(10.)
                    .radius(8.)
                    .fill(if selected { raised() } else { panel() })
                    .border(1., if selected { ink() } else { line() })
                    .key(format!("conversation-row-{i}"))
                    .role("button")
                    .label(name.clone())
                    .focusable(true)
                    .press_on_return()
                    .on_press(move |st: &mut State| {
                        if st.conversation.job.is_none() && st.conversation.selected != id {
                            st.conversation.choose(id.clone());
                        }
                    })
                    .child(note(name, if selected { ink() } else { muted() })),
            ));
        }
        if matches.len() > f.shown {
            body = body.child(
                model_action_button(s, "conversation-more", "Show more models", !busy, |st| {
                    st.conversation.shown += 16
                })
                .self_start(),
            );
        }
    }
    card(
        s,
        if f.role.is_some() {
            task
        } else {
            "CONVERSATION API"
        },
        body,
    )
}
pub(super) fn preview_picker(s: &mut State) {
    let sample = "oc/nemotron-3.5-super-vl-free";
    let f = &mut s.conversation;
    f.role = Some("brain");
    f.receive(Ok(json!({"ok":true,"models":[sample,"oc/nemotron-3.5-lightning-free","cl/nvidia/nemotron-3-ultra-550b-a55b"],
        "thinking":{(sample):{"off":true,"on":"medium","levels":["low","medium","high"]}}})));
    f.choose(sample.into());
}
pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Models;
    s.conversation.open = true;
    let sample = "tokenrouter/deepseek/deepseek-v4.1-flash-1017-free";
    s.conversation.receive(Ok(json!({
        "ok":true,"models":[sample,"oc/deepseek-v4.1-flash-free","nvidia/deepseek-ai/deepseek-v4.1-flash","cl/deepseek/deepseek-v4-pro"],
        "thinking":{
            (sample):{"off":true,"on":"medium","levels":["low","medium","high","xhigh","max"],"saved":"low"},
            "oc/deepseek-v4.1-flash-free":{"off":false,"on":"low","levels":["low","high","max"],"saved":"auto"}
        }
    })));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn task_drafts_bind_role_and_thinking_without_replacing_conversation() {
        for role in ["brain", "tools"] {
            let mut f = Form::default();
            f.role = Some(role);
            f.assigned = json!({(role):{"model":"test","provider":"9router","thinking":"low"}});
            f.receive(Ok(
                json!({"ok":true,"active":{"model":"chat","provider":"9router"},
                "models":["chat","test","other"],"thinking":{"test":{"off":true,"saved":"off"}}}),
            ));
            assert_eq!(f.selected, "test");
            assert_eq!(f.thinking, "low");
            assert!(!f.changed());
            f.choose("other".into());
            assert!(f.changed());
            assert_eq!(
                f.request("use"),
                json!({"action":"assign","role":role,"provider":"9router","model":"other","thinking":"auto"})
            );
            assert_eq!(f.status["active"]["model"], "chat");
            f.provider = "local".into();
            f.receive(Ok(
                json!({"ok":true,"models":["demo"],"labels":{"demo":"Test name"}}),
            ));
            assert!(f.selected.is_empty());
            f.search = TextEdit::new("NAME");
            assert!(f.matches("demo"));
        }
    }

    #[test]
    fn saving_a_route_requires_a_confirmed_state() {
        let error = route_result(Ok(json!({"ok":false,"error":"Model changed"})), "brain");
        assert_eq!(error.unwrap_err(), "Model changed");
        assert!(route_result(Ok(json!({"ok":true})), "brain").is_err());
        assert!(route_result(Err("Host unavailable".into()), "tools").is_err());
        let routing = json!({"tools":true,"brain":false});
        let reply = Ok(json!({"ok":true,"routing":routing}));
        assert_eq!(route_result(reply, "tools").unwrap(), routing);
    }

    #[test]
    fn search_and_free_filter_preserve_the_active_route() {
        let mut s = State::default();
        preview(&mut s);
        let f = &mut s.conversation;
        f.free = true;
        f.search = TextEdit::new("TOKENrouter");
        assert_eq!(f.models.iter().filter(|id| f.matches(id)).count(), 1);
        assert!(f.status["active"].is_null());
        assert!(!f.receive(Ok(json!({"ok":false,"error":"Unavailable"}))));
        assert_eq!(f.error, "Unavailable");
        assert!(f.receive(Ok(
            json!({"ok":true,"active":{"provider":"9router","model":f.selected}})
        )));
        assert_eq!(f.status["active"]["model"], f.selected);
    }
    #[test]
    fn saving_thinking_does_not_change_the_model_or_activate_a_failed_draft() {
        let mut s = State::default();
        preview(&mut s);
        let f = &mut s.conversation;
        let model = f.selected.clone();
        let reply = |mode: &str| {
            Ok(json!({"ok":true,"active":{"provider":"9router","model":model,"thinking":mode}}))
        };
        assert!(f.receive(reply("low")));
        assert!(!f.changed());
        f.thinking = "high".into();
        assert!(f.changed());
        assert!(!f.receive(Ok(json!({"ok":false,"error":"Busy"}))));
        assert_eq!(f.status["active"]["thinking"], "low");
        assert_eq!(f.request("use")["thinking"], "high");
        assert!(f.receive(reply("high")));
        assert!(!f.changed());
        f.choose(model.clone());
        assert_eq!(f.thinking, "high");
    }

    #[test]
    fn can_select_a_different_route_without_activating_it() {
        for width in [460., 1180.] {
            let mut s = State::default();
            preview(&mut s);
            s.animations = false;
            s.brain_ui.dev = true;
            let mut rt = rune::Runtime::new(s, view, (width, 1100.), rune::Env::new(true, 1.));
            rt.frame(0.);
            for key in [
                "conversation-use",
                "conversation-row-0",
                "conversation-row-1",
                "conversation-fetch",
                "conversation-search",
                "thinking-auto",
                "thinking-off",
                "thinking-on",
                "thinking-low",
                "thinking-max",
            ] {
                let [x, _, w, _] = rt.presented(key).expect(key).0;
                assert!(x >= 0. && x + w <= width + 1., "{key} {x} {w}");
            }
            rt.click("thinking-max");
            rt.frame(0.5);
            rt.frame(0.9);
            assert_eq!(rt.state.conversation.request("use")["thinking"], "max");
            rt.click("thinking-off");
            rt.frame(1.0);
            rt.frame(1.4);
            assert_eq!(rt.state.conversation.request("use")["thinking"], "off");
            assert!(rt.presented("thinking-max").is_none());
            rt.click("conversation-row-1");
            rt.frame(2.0);
            rt.frame(2.4);
            assert_eq!(
                rt.state.conversation.selected,
                "oc/deepseek-v4.1-flash-free"
            );
            assert!(rt.state.conversation.status["active"].is_null());
            assert_eq!(rt.state.conversation.thinking, "auto");
            assert!(rt.presented("thinking-off").is_none());
            rt.click("thinking-on");
            rt.frame(3.0);
            rt.frame(3.4);
            assert_eq!(rt.state.conversation.thinking, "low");
            assert!(rt.presented("thinking-medium").is_none());
        }
    }
}
