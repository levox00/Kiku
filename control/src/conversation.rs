mod latency;
use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Form {
    pub open: bool,
    tasks: [bool; 3],
    applying: bool,
    latency: latency::Tests,
    pub role: Option<&'static str>,
    pub assigned: Value,
    labels: Value,
    pub status: Value,
    pub persona_model: Value,
    pub saving_route: Option<&'static str>,
    pub route_error: String,
    builder_blocked: bool,
    shared: bool,
    provider: String,
    models: Vec<String>,
    search: TextEdit,
    selected: String,
    thinking: String,
    options: Value,
    shown: usize,
    free: bool,
    pub error: String,
    job: Option<std::thread::JoinHandle<Result<Value, String>>>,
}
const ROLES: [&str; 3] = ["dialog", "brain", "tools"];
const API_PROVIDERS: [(&str, &str); 3] = [
    ("9router", "9Router"),
    ("openrouter", "OpenRouter"),
    ("opencode", "OpenCode"),
];
impl Form {
    pub(super) fn builder_idle(&mut self) {
        if std::mem::take(&mut self.builder_blocked) {
            for msg in [&mut self.error, &mut self.route_error] {
                if msg.contains("Brain is checking saved transcripts") {
                    *msg = "Brain check finished. Apply your model selection again.".into();
                }
            }
        }
    }
    fn targets(&self) -> Vec<&'static str> {
        ROLES
            .into_iter()
            .zip(self.tasks)
            .filter_map(|(role, on)| on.then_some(role))
            .collect()
    }
    fn saving(&self) -> bool {
        self.applying || self.saving_route.is_some()
    }

    pub fn busy(&self) -> bool {
        self.job.is_some() || self.latency.running()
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
            Some(role) if !self.shared => &self.assigned[role],
            _ => &self.status["active"],
        }
    }
    fn changed(&self) -> bool {
        let active = self.active();
        // Applying the same model to a shared task can make it independent.
        self.shared
            || active["model"] != self.selected
            || active["provider"] != self.provider()
            || active["thinking"].as_str().unwrap_or("auto") != self.thinking
    }
    fn request(&self, action: &str) -> Value {
        if action == "use" {
            return json!({"action":"apply","tasks":self.targets(),"provider":self.provider(),"model":self.selected,"thinking":self.thinking});
        }
        json!({"action":action,"role":self.role,"provider":self.provider()})
    }
    fn receive(&mut self, reply: Result<Value, String>) -> bool {
        if let Ok(v) = &reply
            && let Some(available) = v["openCodeAvailable"].as_bool()
        {
            self.status["openCodeAvailable"] = available.into();
        }
        let value = match reply {
            Ok(v) if v["ok"] == true => v,
            Ok(v) => {
                self.error = v["error"]
                    .as_str()
                    .unwrap_or("Could not complete the model request.")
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
            self.status["active"] = value["active"].clone();
            self.status["locked"] = value["locked"].clone();
            let current = self.active()["model"].as_str().unwrap_or("");
            let selected = self
                .models
                .iter()
                .find(|id| id.as_str() == current && self.active()["provider"] == self.provider())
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

pub(super) fn close(s: &mut State) {
    let f = &mut s.conversation;
    f.latency.leave();
    f.open = false;
    if !f.saving() {
        f.job = None;
    }
    f.role = None;
    f.shared = false;
    f.models.clear();
    f.error.clear();
    f.route_error.clear();
}
pub(super) fn open(s: &mut State, origin: Option<model_tasks::Task>) {
    use model_tasks::Task::*;
    if s.conversation.open && s.model_task == origin {
        return;
    }
    if s.conversation.saving() {
        return;
    }
    close(s);
    s.model_task = origin;
    let f = &mut s.conversation;
    f.open = true;
    f.role = match origin {
        Some(Brain) => Some("brain"),
        Some(Tools) => Some("tools"),
        _ => None,
    };
    f.tasks = [
        origin == Some(Conversation) && f.status["locked"] != true,
        origin == Some(Brain) && s.model_routing["brainManaged"] == true,
        origin == Some(Tools),
    ];
    f.assigned = s.model_routing["dedicated"].clone();
    f.shared = f
        .role
        .is_some_and(|role| s.model_routing[role] == true && !f.assigned[role].is_object());
    let provider = f.active()["provider"]
        .as_str()
        .filter(|p| *p != "local")
        .unwrap_or("9router")
        .to_owned();
    fetch(s, &provider);
}
pub(super) fn local_replies(s: &mut State) {
    start(s, "local");
}
fn start(s: &mut State, action: &str) {
    if s.brain_ui.dev || s.conversation.job.is_some() {
        return;
    }
    let f = &mut s.conversation;
    let body = f.request(action);
    f.applying = matches!(action, "use" | "local");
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
    if f.saving() || (f.job.is_some() && f.provider() == provider) {
        return;
    }
    // A slow catalog request must not block switching providers or overwrite
    // the new catalog when it finishes. Writes cannot be detached here.
    f.job = None;
    f.latency.leave();
    if provider == "local" {
        f.tasks[0] = false;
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
    let Some(job) = &f.job else {
        return latency::poll(s, tx);
    };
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
    f.builder_blocked = reply.as_ref().is_ok_and(|v| v["brainBuilding"] == true);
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
    } else {
        let applying = std::mem::take(&mut f.applying);
        let saved = f.receive(reply);
        if applying {
            if saved {
                f.route_error.clear();
                s.test_choices.remove("dialog");
                if s.tab == Tab::Models {
                    navigation::leave_picker(s);
                } else {
                    close(s);
                }
            }
            refresh_models(s);
            refresh_resident(s);
        }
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

fn targets_view(s: &State) -> El {
    use model_tasks::Task::*;
    let f = &s.conversation;
    let local = f.provider() == "local";
    let mut list = col().w_full().gap(6.);
    for (i, task) in [Conversation, Brain, Tools].into_iter().enumerate() {
        let reason = match task {
            Conversation if local => Some("Select local replies under Conversation"),
            Conversation if f.status["locked"] == true => Some("Managed by environment settings"),
            Brain if s.model_routing["brainManaged"] != true => {
                Some("Start Brain through Studio to choose a builder")
            }
            _ => None,
        };
        let enabled = reason.is_none() && !f.saving();
        let checked = f.tasks[i];
        let model = reason
            .map(str::to_owned)
            .unwrap_or_else(|| model_tasks::selection(s, task).0);
        let toggle = switch(
            s,
            &format!("apply-{}", ROLES[i]),
            checked,
            &format!("Apply selected model to {}", task.label()),
            move |st| {
                if enabled && !st.conversation.saving() {
                    st.conversation.tasks[i] = !st.conversation.tasks[i];
                }
            },
        )
        .press_on_return()
        .aria_disabled(!enabled)
        .focusable(enabled)
        .description(format!("Current model · {model}"));
        let details = col()
            .min_w(0.)
            .grow(1.)
            .gap(2.)
            .child(text(task.label()).font(type_::BODY).color(ink()))
            .child(
                text(model.clone())
                    .help(model)
                    .font(type_::LABEL)
                    .color(muted())
                    .w_full()
                    .max_lines(1)
                    .truncate(),
            );
        list = list.child(
            row()
                .w_full()
                .center_y()
                .gap(10.)
                .px(10.)
                .py(7.)
                .radius(8.)
                .fill(if checked { raised() } else { panel() })
                .child(icon(task.icon(), 17.).color(if checked {
                    s.tint.accent()
                } else {
                    muted()
                }))
                .child(details)
                .child(
                    text(if checked { "Apply" } else { "Keep" })
                        .font(type_::LABEL)
                        .color(if checked { ink() } else { muted() }),
                )
                .child(if enabled {
                    toggle
                } else {
                    toggle.opacity(0.45)
                }),
        );
    }
    list
}

pub(super) fn panel_view(s: &State) -> El {
    let f = &s.conversation;
    let busy = f.busy();
    let local = f.provider() == "local";
    let targets = f.targets();
    let allowed = !targets.is_empty()
        && (!f.tasks[0] || (!local && f.status["locked"] != true))
        && (!f.tasks[1] || s.model_routing["brainManaged"] == true);
    let mut body = col()
        .w_full()
        .gap(10.)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.)
                .flex_wrap()
                .child(text("Apply model to").font(type_::BODY).color(ink()))
                .child(el().grow(1.))
                .child(model_action_button(
                    s,
                    "task-cancel",
                    "Cancel",
                    !f.saving(),
                    navigation::leave_picker,
                )),
        )
        .child(targets_view(s));
    if s.joined {
        body = body.child(note("Leave the call to save changes.", muted()));
    }
    if s.offline || !s.models_valid {
        body = body.child(note("Reconnect to Studio to save assignments.", muted()));
    }
    if !local {
        let mut data = Vec::new();
        if f.tasks[0] {
            data.push("conversation text, names and relevant memories");
        }
        if f.tasks[1] {
            data.push("permitted transcripts, including queued work and recent context");
        }
        if f.tasks[2] {
            data.push("eligible Discord requests and conversation excerpts");
        }
        body = body.child(note(
            if data.is_empty() {
                "Select one or more tasks. Other tasks keep their current models.".into()
            } else {
                format!(
                    "The provider receives {}. Charges may apply.",
                    data.join(", ")
                )
            },
            muted(),
        ));
    }
    let mut providers = row().w_full().center_y().gap(8.).flex_wrap();
    for (id, label) in API_PROVIDERS
        .into_iter()
        .chain(f.role.is_some().then_some(("local", "Installed")))
    {
        let label = if id == "opencode" && f.status["openCodeAvailable"] == true {
            "OpenCode · Detected"
        } else {
            label
        };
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
                .aria_disabled(f.saving())
                .focusable(!f.saving())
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
    let hint = match f.provider() {
        "local" => "Installed text models run in a separate CPU process on first use and need additional RAM. Install more models from Library.",
        "opencode" if f.status["openCodeAvailable"] == false && !busy => {
            "OpenCode not detected. Install OpenCode, OpenCode Dev or OpenCode Rune, then select Fetch models."
        }
        "opencode" => "Uses the providers connected in your OpenCode installation. Search by model or provider.",
        "openrouter" => "Add your OpenRouter key in Settings → API keys.",
        _ => "Run 9Router on localhost:20128. Search by model or connected provider, such as cl/ for Cline.",
    };
    body = body.child(providers).child(note(hint, muted()));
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
        let mut matches: Vec<_> = f.models.iter().filter(|id| f.matches(id)).collect();
        let report = f.latency.report(f.provider());
        if !f.latency.running()
            && let Some(result) = report
        {
            result.sort(&mut matches);
        }
        let visible = matches.iter().any(|id| **id == f.selected);
        let changed = targets.len() != 1
            || targets.first().copied() != Some(f.role.unwrap_or("dialog"))
            || f.changed();
        let action = match targets.as_slice() {
            [] => "Select tasks",
            ["dialog"] => "Apply to Conversation",
            ["brain"] => "Apply to Brain",
            ["tools"] => "Apply to Discord tools",
            [_, _] => "Apply to 2 tasks",
            _ => "Apply to all 3 tasks",
        };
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
                    if f.applying {
                        "Saving…"
                    } else if visible && !changed {
                        "Already assigned"
                    } else {
                        action
                    },
                    !busy
                        && visible
                        && allowed
                        && changed
                        && !s.joined
                        && s.models_valid
                        && !s.offline,
                    |st| start(st, "use"),
                )),
        );
        if !local {
            body = body.child(latency::panel_view(s, matches.len()));
        }
        if visible {
            body = body.child(note(
                format!(
                    "Selected  ·  {}",
                    f.labels[&f.selected].as_str().unwrap_or(&f.selected)
                ),
                ink(),
            ));
            if !local {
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
            let mut name = f.labels[&id].as_str().unwrap_or(&id).to_owned();
            if let Some(timing) = report.and_then(|r| r.label(&id)) {
                name.push_str("  ·  ");
                name.push_str(&timing);
            }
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
        if local {
            "INSTALLED MODELS"
        } else {
            "API MODELS"
        },
        body,
    )
}
pub(super) fn preview_picker(s: &mut State) {
    let sample = "standard/opencode/nemotron-3.5-super-vl-free";
    let f = &mut s.conversation;
    f.open = true;
    f.tasks = [false, true, false];
    f.role = Some("brain");
    f.provider = "opencode".into();
    f.receive(Ok(json!({"ok":true,"openCodeAvailable":true,
        "models":[sample,"standard/opencode/nemotron-3.5-lightning-free","rune/nvidia/nemotron-3-ultra-550b-a55b"],
        "thinking":{(sample):{"off":true,"on":"medium","levels":["minimal","low","medium","high","xhigh"],"saved":"medium"}}})));
    f.choose(sample.into());
    f.thinking = "medium".into();
}
pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Models;
    s.conversation.open = true;
    s.model_task = Some(model_tasks::Task::Conversation);
    s.conversation.tasks = [true, false, true];
    s.model_routing = json!({"brain":false,"tools":true,"brainManaged":true,"target":{"key":"local:demo","label":"Qwen3.5 4B"}});
    let sample = "tokenrouter/deepseek/deepseek-v4.1-flash-1017-free";
    s.conversation.receive(Ok(json!({
        "ok":true,"models":[sample,"oc/deepseek-v4.1-flash-free","nvidia/deepseek-ai/deepseek-v4.1-flash","cl/deepseek/deepseek-v4-pro"],
        "thinking":{
            (sample):{"off":true,"on":"medium","levels":["low","medium","high","xhigh","max"],"saved":"low"},
            "oc/deepseek-v4.1-flash-free":{"off":false,"on":"low","levels":["low","high","max"],"saved":"auto"}
        }
    })));
    s.conversation.choose(sample.into());
    s.conversation.latency.preview(
        "9router",
        json!([
            {"model":sample,"firstMs":315,"totalMs":426},
            {"model":"oc/deepseek-v4.1-flash-free","firstMs":380,"totalMs":564},
            {"model":"nvidia/deepseek-ai/deepseek-v4.1-flash","error":"HTTP 429"},
            {"model":"cl/deepseek/deepseek-v4-pro","firstMs":690,"totalMs":903}
        ]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_model_warning_expires_without_claiming_a_save() {
        let mut f = Form::default();
        f.builder_blocked = true;
        f.error =
            "Brain is checking saved transcripts in the background. Model change not applied."
                .into();
        f.route_error = "Other problem".into();
        f.builder_idle();
        assert_eq!(
            f.error,
            "Brain check finished. Apply your model selection again."
        );
        assert_eq!(f.route_error, "Other problem");
    }
    #[test]
    fn api_tab_respects_the_origin_task_and_applies_only_explicit_targets() {
        use model_tasks::Task::*;
        for width in [455., 1200.] {
            for (origin, expected) in [
                (Brain, vec!["brain"]),
                (Tools, vec!["tools"]),
                (Conversation, vec!["dialog"]),
                (Overview, vec![]),
            ] {
                let mut s = State::default();
                model_tasks::preview_missing(&mut s);
                s.brain_ui.dev = true;
                s.animations = false;
                s.model_task = Some(origin);
                let before = s.model_routing.clone();
                let mut rt = rune::Runtime::new(s, view, (width, 1200.), rune::Env::new(true, 1.));
                rt.frame(0.);
                rt.frame(0.2);
                rt.click("conversation-tab");
                rt.frame(0.4);
                assert!(rt.state.conversation.open);
                assert_eq!(rt.state.conversation.targets(), expected);
                rt.click("conversation-opencode");
                rt.frame(0.5);
                assert_eq!(rt.state.conversation.provider(), "opencode");
                rt.update(|st, _| {
                    st.conversation.receive(Ok(json!({
                        "ok":true,"openCodeAvailable":true,"models":["test/new","test/other"]
                    })));
                });
                rt.frame(0.6);
                rt.frame(0.8);
                assert!(rt.state.conversation.selected.is_empty());
                rt.click("conversation-row-0");
                rt.frame(1.);
                assert_eq!(
                    rt.state.conversation.request("use")["tasks"],
                    json!(expected)
                );
                assert_eq!(rt.state.conversation.request("use")["model"], "test/new");
                assert_eq!(rt.state.conversation.request("use")["provider"], "opencode");
                for key in [
                    "conversation-opencode",
                    "apply-dialog",
                    "apply-brain",
                    "apply-tools",
                    "conversation-use",
                ] {
                    let [x, _, w, _] = rt.presented(key).expect(key).0;
                    assert!(x >= 0. && x + w <= width + 1., "{key} {x} {w}");
                }
                if origin == Brain {
                    rt.click("apply-tools");
                    rt.frame(1.2);
                    assert_eq!(rt.state.conversation.targets(), ["brain", "tools"]);
                    rt.click("apply-dialog");
                    rt.frame(1.4);
                    assert_eq!(rt.state.conversation.targets(), ROLES);
                    rt.click("conversation-row-1");
                    rt.frame(1.6);
                    assert_eq!(rt.state.conversation.request("use")["tasks"], json!(ROLES));
                    rt.click("apply-brain");
                    rt.frame(1.8);
                    assert_eq!(rt.state.conversation.targets(), ["dialog", "tools"]);
                }
                rt.click("task-cancel");
                rt.frame(2.);
                assert!(!rt.state.conversation.open);
                assert_eq!(rt.state.model_task, Some(origin));
                assert_eq!(rt.state.model_routing, before);
            }
        }
    }

    #[test]
    fn opencode_fetch_failure_preserves_routing_and_allows_retry() {
        let mut s = State::default();
        model_tasks::preview_missing(&mut s);
        s.brain_ui.dev = true;
        s.conversation.status = json!({
            "active":{"provider":"9router","model":"chat"},"openCodeAvailable":true
        });
        s.model_routing["tools"] = true.into();
        s.model_routing["dedicated"] = json!({
            "tools":{"provider":"opencode","model":"demo/chat","thinking":"low"}
        });
        open(&mut s, Some(model_tasks::Task::Tools));
        let f = &mut s.conversation;
        assert_eq!(
            f.request("fetch"),
            json!({"action":"fetch","role":"tools","provider":"opencode"})
        );
        assert!(!f.receive(Ok(json!({
            "ok":false,"error":"OpenCode not found","openCodeAvailable":false
        }))));
        assert_eq!(f.status["openCodeAvailable"], false);
        assert_eq!(f.status["active"]["model"], "chat");
        assert_eq!(f.error, "OpenCode not found");
        assert!(f.models.is_empty());
        assert!(!f.receive(Ok(json!({
            "ok":true,"openCodeAvailable":true,"models":["demo/chat"],
            "active":{"provider":"9router","model":"chat"},
            "thinking":{"demo/chat":{"off":true,"on":"low","levels":["low","high"]}}
        }))));
        assert!(f.error.is_empty());
        assert_eq!(f.status["openCodeAvailable"], true);
        assert_eq!(f.selected, "demo/chat");
        assert_eq!(f.thinking, "low");
        assert!(!f.changed());
        assert_eq!(f.request("use")["tasks"], json!(["tools"]));
    }

    #[test]
    fn shared_opencode_model_opens_with_current_strength_and_can_be_split() {
        for width in [455., 1200.] {
            let mut s = State::default();
            model_tasks::preview_missing(&mut s);
            s.brain_ui.dev = true;
            s.animations = false;
            s.model_routing["brain"] = true.into();
            let active = json!({"provider":"opencode","model":"demo/chat","thinking":"high"});
            s.conversation.status = json!({"active":active,"openCodeAvailable":true});
            open(&mut s, Some(model_tasks::Task::Brain));
            assert_eq!(s.conversation.provider(), "opencode");
            s.conversation.receive(Ok(json!({
                "ok":true,"active":active,"models":["demo/chat"],
                "thinking":{"demo/chat":{"off":true,"on":"low","levels":["low","high"]}}
            })));
            assert_eq!(s.conversation.status["openCodeAvailable"], true);
            assert_eq!(s.conversation.selected, "demo/chat");
            assert_eq!(s.conversation.thinking, "high");
            let mut rt = rune::Runtime::new(s, view, (width, 1550.), rune::Env::new(true, 1.));
            rt.frame(0.);
            rt.frame(0.2);
            for key in ["conversation-opencode", "latency-start", "thinking-off", "thinking-high"] {
                let [x, _, w, _] = rt.presented(key).expect(key).0;
                assert!(x >= 0. && w > 0. && x + w <= width + 1., "{key} {x} {w}");
            }
            rt.click("thinking-off");
            rt.frame(0.4);
            assert_eq!(rt.state.conversation.thinking, "off");
            rt.click("thinking-on");
            rt.frame(0.6);
            assert_eq!(
                rt.state.conversation.request("use"),
                json!({"action":"apply","provider":"opencode","model":"demo/chat",
                    "tasks":["brain"],"thinking":"low"})
            );
            assert_eq!(rt.state.conversation.status["active"], active);
        }
    }

    #[test]
    fn task_drafts_bind_role_and_thinking_without_replacing_conversation() {
        for role in ["brain", "tools"] {
            let mut f = Form::default();
            f.role = Some(role);
            f.tasks = [false, role == "brain", role == "tools"];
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
                json!({"action":"apply","tasks":[role],"provider":"9router","model":"other","thinking":"auto"})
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
