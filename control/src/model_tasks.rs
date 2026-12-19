//! Opening a task only changes the view. Conversation also controls whether
//! the selected model helps plan Discord actions or build memories.
use super::*;
use rune::TextStyle;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Task {
    Overview,
    Recognition,
    Conversation,
    Voice,
    Brain,
    Tools,
}
use Task::*;

impl Task {
    pub(super) fn label(self) -> &'static str {
        match self {
            Overview => "By task",
            Recognition => "Speech recognition",
            Conversation => "Conversation",
            Voice => "Voice",
            Brain => "Brain builder",
            Tools => "Discord tools",
        }
    }

    pub(super) fn icon(self) -> &'static Icon {
        match self {
            Overview => &ICON_MODELS,
            Recognition => Field::Recognition.glyph(""),
            Conversation => Field::Conversation.glyph(""),
            Voice => Field::Voice.glyph(""),
            Brain => &ICON_BRAIN,
            Tools => &integrations::ACTIONS,
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Overview => "",
            Recognition => "Turns speech into text",
            Conversation => "Writes replies with available memories",
            Voice => "Reads replies aloud",
            Brain => "Organizes memories for future replies",
            Tools => "Plans actions allowed on each server",
        }
    }

    pub(super) fn includes(self, rank: usize) -> bool {
        matches!(
            (self, rank),
            (Recognition, 0) | (Conversation, 1) | (Voice, 3) | (Brain, 2 | 4)
        )
    }
}

pub(super) fn parakeet(id: &str) -> bool {
    matches!(
        id,
        "asr-parakeet-ultra" | "asr-parakeet-rnnt-1.1b" | "asr-multitalker-parakeet"
    )
}

// The host resolves provider permissions and verified voice roles. An enabled
// switch can always be turned off even if the model has since disappeared.
fn route_issue<'a>(s: &'a State, role: &str) -> Option<&'a str> {
    let r = &s.model_routing;
    if r["audioDialog"] == true {
        return Some("Choose a text model in Conversation.");
    }
    if role == "brain" {
        if r["brainManaged"] != true {
            return Some("Start Brain through Studio to share this model.");
        }
        if let Some(reason) = r["brainIssue"].as_str().filter(|v| !v.is_empty()) {
            return Some(reason);
        }
    }
    if let Some(reason) = r["issue"].as_str().filter(|v| !v.is_empty()) {
        return Some(reason);
    }
    if r["target"]["missing"] == true || !r["target"]["key"].is_string() {
        return Some("Select an available Conversation model.");
    }
    None
}

pub(super) fn selection(s: &State, task: Task) -> (String, String) {
    if !s.models_valid || s.offline {
        return ("Status unavailable".into(), "Refresh Studio".into());
    }
    let r = &s.model_routing;
    if matches!(task, Brain | Tools) {
        let role = if task == Brain { "brain" } else { "tools" };
        let pick = &r["dedicated"][role];
        if r[role] == true
            && let Some(label) = pick["label"].as_str()
        {
            let status = if pick["issue"].as_str().is_some_and(|v| !v.is_empty()) {
                "Setup required".to_owned()
            } else if pick["external"] == true {
                format!(
                    "API · Thinking {}",
                    pick["thinking"].as_str().unwrap_or("auto")
                )
            } else if pick["loaded"] == true {
                "Local · Loaded on CPU".into()
            } else {
                "Local · Loads on demand".into()
            };
            return (label.into(), status);
        }
    }
    if task == Tools && r["tools"] == false {
        return ("Off".into(), "Manual commands available".into());
    }
    if task == Tools && r["audioDialog"] == true {
        return ("Text model required".into(), "Audio input only".into());
    }
    if (task == Tools && r["tools"] == true) || (task == Brain && r["brain"] == true) {
        let role = if task == Tools { "tools" } else { "brain" };
        let (name, status) = selection(s, Conversation);
        return if route_issue(s, role).is_some() {
            (name, "Conversation · Setup required".into())
        } else {
            (name, format!("Conversation · {status}"))
        };
    }
    if matches!(task, Conversation | Tools) && s.conversation.status["locked"] == true {
        return (
            r["target"]["label"]
                .as_str()
                .unwrap_or("Configured endpoint")
                .into(),
            "Managed outside Studio".into(),
        );
    }
    if task == Brain && s.model_routing["externalBrain"] == true {
        return (
            "Configured endpoint".into(),
            "Managed outside Studio".into(),
        );
    }
    let target = if task == Tools { Conversation } else { task };
    let mut active = s.models.iter().filter(|m| {
        m.component && m.active && target.includes(role_rank(&m.role)) && role_rank(&m.role) != 4
    });
    let Some(m) = active.next() else {
        return ("Choose a model".into(), "No selection reported".into());
    };
    if active.next().is_some()
        || (m.id.starts_with("lab-shared-") && !voice_roles::shared(s, &m.role))
    {
        return ("Checking selection".into(), "Refresh Studio".into());
    }
    let shared = matches!(target, Conversation | Brain) && voice_roles::shared(s, &m.role);
    let api = m.id == "conversation-api" || m.id.starts_with("tts-api-");
    let source = if shared {
        "Shared with Voice"
    } else if api {
        "API"
    } else if m.id == "tts-kiku-lab" {
        "Lab voice"
    } else {
        "Local"
    };
    let name = if target == Conversation
        && let Some(label) = r["target"]["label"].as_str()
    {
        label.into()
    } else if shared {
        voice_roles::lab(s).unwrap().label.clone()
    } else {
        m.label.clone()
    };
    let status = if !m.configuration_issue.is_empty() {
        "Setup required"
    } else if !m.installed {
        if api {
            "Setup required"
        } else {
            "Files missing"
        }
    } else if m.runtime_ready == Some(false) {
        "Runtime missing"
    } else if task == Tools {
        "Check server settings"
    } else if m.loaded {
        "Loaded"
    } else {
        "Selected"
    };
    (name, format!("{source} · {status}"))
}

// Resolve the effective assignment. A saved local model can be cold, and
// embeddings are never a substitute for an extraction model.
fn warning(s: &State, task: Task) -> Option<&'static str> {
    let r = &s.model_routing;
    if s.offline || !s.models_valid || !r["tools"].is_boolean() || !r["brain"].is_boolean() {
        return None;
    }
    let role = if task == Brain { "brain" } else { "tools" };
    if r[role] == true && r["dedicated"][role].is_object() {
        return r["dedicated"][role]["issue"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(|_| "Check selected model or API key.");
    }
    let shared = task == Tools || r["brain"] == true;
    if task == Tools && r["audioDialog"] == true {
        return Some("A text model is required.");
    }
    if task == Tools && r["tools"] == false {
        return Some("No model assigned. Planning is off.");
    }
    if task == Brain && !shared && r["externalBrain"] == true {
        return None;
    }
    if shared {
        if !r["target"]["key"].is_string() {
            return Some("No Conversation model selected.");
        }
        if route_issue(s, if task == Brain { "brain" } else { "tools" }).is_some() {
            return Some("Check the Conversation model setup.");
        }
        if s.conversation.status["locked"] == true {
            return None;
        }
    }
    let rank = if shared { 1 } else { 2 };
    let mut selected = s
        .models
        .iter()
        .filter(|m| m.component && m.active && role_rank(&m.role) == rank);
    let Some(m) = selected.next() else {
        return Some(if shared {
            "No Conversation model selected."
        } else {
            "No model selected. Choose a builder."
        });
    };
    if selected.next().is_some()
        || (m.id.starts_with("lab-shared-") && !voice_roles::shared(s, &m.role))
    {
        return Some("Check the active model.");
    }
    if !m.configuration_issue.is_empty() || !m.installed || m.runtime_ready == Some(false) {
        return Some("Check model files and setup.");
    }
    None
}

pub(super) fn needs_setup(s: &State) -> bool {
    warning(s, Brain).is_some() || warning(s, Tools).is_some()
}

pub(super) fn with_warnings(s: &State, mut page: El) -> El {
    let tools_only = matches!(
        s.tab,
        Tab::Actions | Tab::Events | Tab::Chat | Tab::Autonomy
    );
    if !tools_only
        && !matches!(
            s.tab,
            Tab::Models | Tab::Brain | Tab::Overview | Tab::Call | Tab::Voices | Tab::TestCenter
        )
    {
        return page;
    }
    let mut warnings = col().w_full().gap(4.);
    let mut any = false;
    for task in [Brain, Tools] {
        if tools_only && task == Brain {
            continue;
        }
        let Some(reason) = warning(s, task) else {
            continue;
        };
        any = true;
        let target = task;
        let message = format!("{} · {reason}", task.label());
        let key = format!("assignment-warning-{task:?}");
        let button = row()
            .w_full()
            .center_y()
            .gap(8.)
            .px(10.)
            .py(8.)
            .radius(8.)
            .fill(raised())
            .border(1., rim())
            .role("button")
            .label(format!("{message} Open {}", target.label()))
            .focusable(true)
            .press_on_return()
            .on_press(move |st: &mut State| Destination::ModelTask(target).visit(st))
            .child(
                el().size(17., 17.)
                    .radius(9.)
                    .center()
                    .fill(ink())
                    .child(text("!").font(type_::LABEL).color(base())),
            )
            .child(
                text(message)
                    .font(type_::LABEL)
                    .color(ink())
                    .min_w(0.)
                    .grow(1.)
                    .wrap_anywhere(),
            )
            .child(icon(&navigation::ARROW, 15.).color(muted()));
        warnings = warnings.child(controls::button(s, &key, button));
    }
    if any {
        page = page.child(warnings.role("alert").key("task-warnings"));
    }
    page
}

fn line_text(label: &str, font: TextStyle, color: rune::Color) -> El {
    text(label.to_owned())
        .help(label.to_owned())
        .font(font)
        .color(color)
        .w_full()
        .max_lines(1)
        .truncate()
}

fn task_row(s: &State, task: Task, narrow: bool) -> El {
    let (name, state) = selection(s, task);
    let label = task.label();
    let mut left =
        col()
            .min_w(0.)
            .grow(1.)
            .gap(4.)
            .child(line_text(label, TextStyle::new(14., 610.), ink()));
    let detail = if narrow {
        left = left
            .child(line_text(&name, type_::LABEL, muted()))
            .child(line_text(&state, type_::LABEL, muted()));
        el().size(0., 0.)
    } else {
        left = left.child(line_text(task.hint(), type_::LABEL, muted()));
        col()
            .min_w(0.)
            .grow(1.)
            .gap(4.)
            .child(line_text(&name, type_::BODY, ink()))
            .child(line_text(&state, type_::LABEL, muted()))
    };
    let button = row()
        .w_full()
        .h(if narrow { 84. } else { 70. })
        .center_y()
        .gap(12.)
        .px(12.)
        .radius(8.)
        .role("button")
        .label(format!("Open {label}"))
        .description(format!("{} · {name} · {state}", task.hint()))
        .focusable(true)
        .press_on_return()
        .on_press(move |st: &mut State| Destination::ModelTask(task).visit(st))
        .child(
            el().size(34., 34.)
                .radius(9.)
                .center()
                .fill(raised())
                .child(icon(task.icon(), 19.).color(s.tint.accent())),
        )
        .child(left)
        .child(detail)
        .child(icon(&navigation::ARROW, 16.).color(muted()));
    controls::button(s, &format!("model-task-{task:?}"), button).press_scale(0.995)
}

fn note(message: &str) -> El {
    text(message.to_owned())
        .font(type_::BODY)
        .color(muted())
        .w_full()
        .wrap_anywhere()
}

fn routing(s: &State, save: fn(&mut State, &'static str, bool, &serde_json::Value)) -> El {
    let r = &s.model_routing;
    let mut group = col().w_full().gap(10.).child(
        text("Also use this model for")
            .font(TextStyle::new(14., 610.))
            .color(ink()),
    );
    if s.offline || !s.models_valid {
        if !s.conversation.route_error.is_empty() {
            group = group.child(note(&s.conversation.route_error).role("alert"));
        }
        return group.child(note(
            "Model status unavailable. Reconnect and refresh Studio.",
        ));
    }
    if !r["tools"].is_boolean() || !r["brain"].is_boolean() {
        return group.child(note("Update and restart Studio to change these settings."));
    }
    let external = r["target"]["external"] == true;
    let warning = if external {
        "Discord tools send request text to this provider. Brain builder sends permitted transcripts, including queued ones, and recent transcript context. Charges may apply."
    } else {
        ""
    };
    if external {
        group = group.child(note(warning).key("route-disclosure"));
    }
    if s.joined {
        group = group.child(note("Leave the call to change these settings."));
    }
    for (task, role, hint) in [
        (Tools, "tools", "Plan actions within server permissions."),
        (
            Brain,
            "brain",
            "Build memories from permitted conversations.",
        ),
    ] {
        let dedicated = r["dedicated"][role]["label"].as_str();
        let on = r[role] == true && dedicated.is_none();
        let issue = route_issue(s, role);
        let enabled = !s.joined && !s.conversation.busy() && (on || issue.is_none());
        let state = if s.conversation.saving_route == Some(role) {
            "Saving…"
        } else if on {
            "On"
        } else {
            "Off"
        };
        let detail =
            dedicated.map(|name| format!("Separate model · {name}. Turning this on replaces it."));
        let caption = detail.as_deref().unwrap_or_else(|| issue.unwrap_or(hint));
        let key = r["target"]["key"].clone();
        let toggle = switch(
            s,
            &format!("route-{role}"),
            on,
            &format!("Use Conversation for {}", task.label()),
            move |st| {
                if enabled {
                    save(st, role, !on, &key);
                }
            },
        )
        .press_on_return()
        .aria_disabled(!enabled)
        .focusable(enabled)
        .description(format!("{caption} {warning}"));
        let toggle = if enabled {
            toggle
        } else {
            toggle.cursor(rune::Cursor::NotAllowed).opacity(0.55)
        };
        group = group.child(
            row()
                .w_full()
                .gap(10.)
                .center_y()
                .child(icon(task.icon(), 17.).color(s.tint.accent()))
                .child(
                    col()
                        .min_w(0.)
                        .grow(1.)
                        .gap(3.)
                        .child(text(task.label()).font(type_::BODY).color(ink()))
                        .child(
                            text(caption.to_owned())
                                .font(type_::LABEL)
                                .color(muted())
                                .w_full()
                                .wrap_anywhere(),
                        ),
                )
                .child(text(state).font(type_::LABEL).color(ink()))
                .child(toggle),
        );
    }
    if !s.conversation.route_error.is_empty() {
        group = group.child(note(&s.conversation.route_error).role("alert"));
    }
    if let Some(message) = r["warning"].as_str().filter(|v| !v.is_empty()) {
        group = group.child(note(message).role("alert").key("route-warning"));
    }
    group
}

pub(super) fn voice_links(s: &State) -> El {
    let mut links = row().center_y().gap(8.).flex_wrap().child(navigation::link(
        s,
        "library-voices",
        Destination::Voices(false),
    ));
    if s.lab.has_presets() {
        links = links.child(navigation::link(
            s,
            "library-lab-voices",
            Destination::Voices(true),
        ));
    }
    links
}

fn overview(s: &State, narrow: bool) -> El {
    let mut stack = col().w_full().gap(14.);
    if s.uses_duplex() {
        let title = if s.models_valid && !s.offline {
            s.models
                .iter()
                .find(|m| !m.component && m.active)
                .map(|m| m.label.as_str())
                .unwrap_or("Choose a speech-to-speech model")
        } else {
            "Status unavailable"
        };
        stack=stack.child(card(s,"SPEECH TO SPEECH",col().w_full().gap(8.)
            .child(line_text(title,type_::BODY,ink()))
            .child(note("One model listens and speaks. Switch off Semi-full-duplex in Overview to use the three separate call stages."))
            .child(row().w_full().gap(8.).flex_wrap()
                .child(navigation::link(s,"task-duplex-library",Destination::Models(false)))
                .child(navigation::link(s,"task-duplex-overview",Destination::Page(Tab::Overview))))));
    }
    let mut stages = col().w_full().gap(7.);
    for task in [Recognition, Conversation, Voice] {
        stages = stages.child(task_row(s, task, narrow));
    }
    if voice_roles::lab(s).is_some() {
        stages = stages.child(voice_roles::note(s));
    }
    let mut other = col().w_full().gap(7.);
    for task in [Brain, Tools] {
        other = other.child(task_row(s, task, narrow));
    }
    stack
        .child(
            card(
                s,
                if s.uses_duplex() {
                    "CASCADE SETTINGS"
                } else {
                    "CALL MODELS"
                },
                stages,
            )
            .key("model-library-card"),
        )
        .child(card(s, "MEMORY & ACTIONS", other))
        .child(recommendations_section(s))
}

fn assignment(s: &State, task: Task) -> El {
    let role = if task == Brain { "brain" } else { "tools" };
    let r = &s.model_routing;
    let dedicated = &r["dedicated"][role];
    let shared = r[role] == true && !dedicated.is_object();
    let allowed = s.models_valid
        && !s.offline
        && !s.joined
        && !s.conversation.busy()
        && r[role].is_boolean()
        && (task == Tools || r["brainManaged"] == true);
    let issue = route_issue(s, role);
    let key = r["target"]["key"].clone();
    let stop_key = key.clone();
    let mut group = col().w_full().gap(8.);
    if s.joined {
        group = group.child(note("Leave the call to change assignments."));
    }
    if let Some(reason) = dedicated["issue"].as_str().filter(|v| !v.is_empty()) {
        group = group.child(note(reason).role("alert"));
    }
    if let Some(label) = r["target"]["label"].as_str() {
        group = group.child(note(&format!("Conversation · {label}")));
    }
    if r["target"]["external"] == true && !shared {
        group=group.child(note(if task==Brain {"Using Conversation sends permitted transcripts and recent context, including queued work, to that provider. Charges may apply."}
        else {"Using Conversation sends eligible Discord requests and conversation excerpts to that provider. Charges may apply."}));
    }
    let buttons = row()
        .w_full()
        .gap(8.)
        .flex_wrap()
        .child(model_action_button(
            s,
            "task-choose",
            "Choose model",
            allowed,
            move |st| Destination::ApiModels(Some(task)).visit(st),
        ))
        .child(model_action_button(
            s,
            "task-share",
            if shared {
                "Using Conversation"
            } else {
                "Use Conversation"
            },
            allowed && !shared && issue.is_none(),
            move |st| conversation::set_route(st, role, true, &key),
        ))
        .child(model_action_button(
            s,
            "task-reset",
            if task == Brain {
                "Local builder"
            } else {
                "Turn off"
            },
            allowed && r[role] == true,
            move |st| conversation::set_route(st, role, false, &stop_key),
        ));
    group = group.child(buttons);
    if let Some(reason) = issue {
        group = group.child(note(reason));
    }
    if s.conversation.saving_route == Some(role) {
        group = group.child(note("Saving…"));
    }
    if !s.conversation.route_error.is_empty() {
        group = group.child(note(&s.conversation.route_error).role("alert"));
    }
    if task == Brain
        && let Some(reason) = r["warning"].as_str().filter(|v| !v.is_empty())
    {
        group = group.child(note(reason).role("alert"));
    }
    group
}

pub(super) fn body(s: &State, task: Task, columns: usize) -> El {
    if task == Overview {
        return overview(s, columns == 1);
    }
    let (name, status) = selection(s, task);
    let heading = row()
        .w_full()
        .center_y()
        .gap(9.)
        .child(icon(task.icon(), 19.).color(s.tint.accent()))
        .child(
            text(task.label())
                .font(TextStyle::new(16., 620.))
                .color(ink()),
        );
    let mut body = col().w_full().gap(10.).child(heading).child(
        text(format!("{name}  ·  {status}"))
            .font(type_::LABEL)
            .color(ink())
            .w_full()
            .wrap_anywhere(),
    );
    let mut links = row().w_full().gap(7.).flex_wrap();
    match task {
        Recognition => {
            body=body.child(note("Choose a recognizer for the language you speak. Discord uses a separate stream for each allowed microphone. Check the speaker and language limits before selecting a model."));
            links = links.child(navigation::link(
                s,
                "tasks-voice-settings",
                Destination::Settings(SettingsSection::Voice),
            ));
        }
        Conversation => {
            if s.conversation.status["locked"] == true {
                body=body.child(note("An external endpoint handles replies. Change the environment settings to choose a model in Studio."));
            } else if !s.conversation.status["active"].is_null() {
                body = body.child(note(
                    "Choose Use local replies to return to the local conversation model.",
                ));
            } else {
                body = body.child(note(
                    "Choose a local model below or open API models for 9Router, OpenRouter or OpenCode.",
                ));
            }
            if !s.conversation.status["active"].is_null() && s.conversation.status["locked"] != true
            {
                body = body.child(
                    model_action_button(
                        s,
                        "conversation-local",
                        "Use local replies",
                        !s.joined && !s.conversation.busy(),
                        conversation::local_replies,
                    )
                    .self_start(),
                );
            }
            if !s.conversation.error.is_empty() && !s.conversation.open {
                body = body.child(note(&s.conversation.error).role("alert"));
            }
            body = body
                .child(navigation::link(
                    s,
                    "task-api-open",
                    Destination::ApiModels(Some(Conversation)),
                ))
                .child(routing(s, conversation::set_route));
            links = links
                .child(navigation::link(
                    s,
                    "tasks-tools",
                    Destination::ModelTask(Tools),
                ))
                .child(navigation::link(
                    s,
                    "tasks-builder",
                    Destination::ModelTask(Brain),
                ));
        }
        Voice => {
            body=body.child(note("Open Live voices to choose local speech or a speech API. A speech API reads replies aloud. Choose the reply model under Conversation."));
            if s.lab.has_presets() {
                body=body.child(note("Some Lab voices can also write replies or build memories. A role becomes shared after the loaded voice passes its check."));
            }
            if voice_roles::lab(s).is_some() {
                body = body.child(voice_roles::note(s));
            }
            links = links.child(voice_links(s));
            if let Some(rows) = s.tts_view["models"].as_array() {
                let mut sources = row()
                    .w_full()
                    .flex_wrap()
                    .gap(8.)
                    .child(model_action_button(
                        s,
                        "tasks-local-voice",
                        "Choose local voice",
                        true,
                        |st| {
                            Destination::Voices(false).visit(st);
                            st.tts_choose = true;
                        },
                    ));
                for item in rows.iter().filter(|r| r["api"].is_object()) {
                    let Some(id) = item["id"].as_str().map(str::to_owned) else {
                        continue;
                    };
                    let label = item["label"].as_str().unwrap_or("Speech API");
                    sources = sources.child(model_action_button(
                        s,
                        &format!("tasks-speech-{id}"),
                        label,
                        true,
                        move |st| {
                            Destination::Voices(false).visit(st);
                            speech_api::edit(st, &id);
                        },
                    ));
                }
                body = body.child(sources);
            }
        }
        Brain => {
            body=body.child(note("Choose 9Router, OpenRouter, OpenCode or an installed text model. Local builder returns to the Brain models below. Embeddings help find memories."))
                .child(assignment(s,task));
            if s.model_routing["externalBrain"] == true {
                body=body.child(note("Change the external Brain endpoint in the environment settings to use a local builder."));
            }
            links = links.child(navigation::link(
                s,
                "tasks-dialog",
                Destination::ModelTask(Conversation),
            ));
            links = links.child(navigation::link(
                s,
                "tasks-graph",
                Destination::Page(Tab::Brain),
            ));
        }
        Tools => {
            body=body.child(note("Choose 9Router, OpenRouter, OpenCode or an installed text model. Turning off planning keeps chat and manual commands available."))
                .child(assignment(s,task))
                .child(note("Choose allowed actions in AI Actions. For suggestions during calls, check Events and participant consent, then start with Preview only under Autonomy."));
            links = links
                .child(navigation::link(
                    s,
                    "tasks-dialog",
                    Destination::ModelTask(Conversation),
                ))
                .child(navigation::link(
                    s,
                    "tasks-actions",
                    Destination::Page(Tab::Actions),
                ))
                .child(navigation::link(
                    s,
                    "tasks-events",
                    Destination::Page(Tab::Events),
                ))
                .child(navigation::link(
                    s,
                    "tasks-autonomy",
                    Destination::Page(Tab::Autonomy),
                ));
        }
        Overview => unreachable!(),
    }
    let external = task == Conversation
        && (s.conversation.status["locked"] == true || !s.conversation.status["active"].is_null())
        || task == Brain
            && (s.model_routing["externalBrain"] == true || s.model_routing["brain"] == true);
    if matches!(task, Conversation | Brain) && !external && s.lab.has_presets() {
        let role = if task == Conversation {
            "dialog"
        } else {
            "brain"
        };
        if voice_roles::shared(s, role) {
            body = body.child(note(
                "Your Lab voice handles this task. Change the voice to return to a separate model.",
            ));
            links = links.child(voice_links(s));
        } else if let Some(options) = kiku_lab::shared_options(s, role) {
            body = body.child(options);
        }
    }
    let mut page = col()
        .w_full()
        .gap(16.)
        .child(card_frame(s, task.label()).child(body.child(links)));
    if matches!(task, Recognition | Conversation | Brain) {
        page = page.child(models_card(s, columns));
    }
    page
}

pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Models;
    s.models.push(ModelRow {
        id: "brain-qwen35-2b-q6".into(),
        label: "Qwen3.5 2B · Q6_K".into(),
        role: "brain".into(),
        active: true,
        installed: true,
        component: true,
        ..Default::default()
    });
}
pub(super) fn preview_picker(s: &mut State) {
    preview(s);
    s.model_task = Some(Brain);
    s.model_routing = serde_json::json!({"tools":true,"brain":true,"brainManaged":true,
        "target":{"key":"local:demo","label":"Qwen3.5 4B"}});
    conversation::preview_picker(s);
}
pub(super) fn preview_missing(s: &mut State) {
    preview(s);
    s.models.retain(|m| role_rank(&m.role) != 2);
    s.model_routing = serde_json::json!({"tools":false,"brain":false,"brainManaged":true,
        "target":{"key":"local:demo","label":"Qwen3.5 4B"}});
}

pub(super) fn preview_shared(s: &mut State) {
    voice_roles::preview(s);
    s.tab = Tab::Models;
    s.tint = tint::Tint::parse("#81DFCE").unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn independent_assignments_report_their_own_model_and_warnings() {
        let mut s = State::default();
        preview_missing(&mut s);
        s.model_routing["tools"] = true.into();
        s.model_routing["brain"] = true.into();
        s.model_routing["issue"] = "No conversation model".into();
        s.model_routing["dedicated"] = json!({"tools":{"label":"Local test","external":false,"loaded":true},
            "brain":{"label":"9Router · test","external":true,"thinking":"off"}});
        assert_eq!(selection(&s, Tools).0, "Local test");
        assert_eq!(selection(&s, Brain).0, "9Router · test");
        assert!(!needs_setup(&s));
        s.model_routing["dedicated"]["brain"]["issue"] = "Key missing".into();
        assert!(warning(&s, Brain).is_some());
        assert_eq!(warning(&s, Tools), None);
    }

    #[test]
    fn task_picker_can_be_opened_and_cancelled_without_changing_assignments() {
        for (task, role) in [(Brain, "brain"), (Tools, "tools")] {
            for width in [460., 1180.] {
                let mut s = State::default();
                preview_missing(&mut s);
                s.brain_ui.dev = true;
                s.animations = false;
                s.model_task = Some(task);
                let before = s.model_routing.clone();
                let mut rt = rune::Runtime::new(s, view, (width, 1100.), rune::Env::new(true, 1.));
                rt.frame(0.);
                rt.frame(0.2);
                for key in ["task-choose", "task-share", "task-reset"] {
                    let [x, _, w, _] = rt.presented(key).expect(key).0;
                    assert!(x >= 0. && x + w <= width + 1.);
                }
                rt.click("task-choose");
                rt.frame(0.4);
                rt.frame(0.6);
                assert_eq!(rt.state.conversation.role, Some(role));
                for key in [
                    "conversation-9router",
                    "conversation-openrouter",
                    "conversation-opencode",
                    "conversation-local",
                    "task-cancel",
                ] {
                    let [x, _, w, _] = rt.presented(key).expect(key).0;
                    assert!(x >= 0. && x + w <= width + 1.);
                }
                rt.click("task-cancel");
                rt.frame(0.9);
                assert_eq!(rt.state.conversation.role, None);
                assert_eq!(rt.state.model_routing, before);
            }
        }
    }

    #[test]
    fn assignment_checks_resolve_independent_and_shared_routes() {
        let mut s = State::default();
        preview_missing(&mut s);
        assert!(warning(&s, Brain).is_some());
        assert!(warning(&s, Tools).is_some());
        s.models.push(ModelRow {
            role: "embedding".into(),
            active: true,
            component: true,
            installed: true,
            ..Default::default()
        });
        assert!(warning(&s, Brain).is_some());
        s.model_routing["brain"] = true.into();
        assert_eq!(warning(&s, Brain), None);
        s.model_routing["tools"] = true.into();
        assert!(!needs_setup(&s));
        s.model_routing["issue"] = "Missing key".into();
        assert!(warning(&s, Brain).is_some() && warning(&s, Tools).is_some());
        s.model_routing["brain"] = false.into();
        s.models.push(ModelRow {
            role: "brain".into(),
            active: true,
            component: true,
            installed: true,
            ..Default::default()
        });
        assert_eq!(warning(&s, Brain), None);
        assert!(warning(&s, Tools).is_some());
        s.models.last_mut().unwrap().runtime_ready = Some(false);
        assert!(warning(&s, Brain).is_some());
        s.model_routing["externalBrain"] = true.into();
        assert_eq!(warning(&s, Brain), None);
        s.offline = true;
        assert!(!needs_setup(&s));
    }

    #[test]
    fn assignment_warnings_link_to_the_right_task_from_each_workflow() {
        for size in [(420., 850.), (1200., 900.)] {
            for tab in [
                Tab::Overview,
                Tab::Models,
                Tab::Brain,
                Tab::Call,
                Tab::Voices,
                Tab::TestCenter,
                Tab::Chat,
                Tab::Actions,
                Tab::Autonomy,
                Tab::Events,
            ] {
                let mut s = State::default();
                preview_missing(&mut s);
                s.tab = tab;
                s.animations = false;
                if size.0 > 800. {
                    s.tint = tint::Tint::parse("#81DFCE").unwrap();
                }
                let mut rt = rune::Runtime::new(s, view, size, rune::Env::new(true, 1.));
                rt.frame(0.);
                rt.frame(0.5);
                assert!(
                    rt.presented("model-warning-marker").is_some(),
                    "{}",
                    tab.label()
                );
                let [x, _, w, _] = rt
                    .presented("assignment-warning-Tools")
                    .unwrap_or_else(|| panic!("missing tools alert on {}", tab.label()))
                    .0;
                assert!(x >= 0. && w > 0. && x + w <= size.0 + 1., "{}", tab.label());
                if matches!(tab, Tab::Actions | Tab::Autonomy | Tab::Events | Tab::Chat) {
                    assert!(rt.presented("assignment-warning-Brain").is_none());
                } else {
                    assert!(
                        rt.presented("assignment-warning-Brain").is_some(),
                        "{}",
                        tab.label()
                    );
                }
                if tab == Tab::Models || tab == Tab::Brain {
                    let brain = tab == Tab::Brain;
                    rt.click(if brain {
                        "assignment-warning-Brain"
                    } else {
                        "assignment-warning-Tools"
                    });
                    rt.frame(1.);
                    assert_eq!(rt.state.model_task, Some(if brain { Brain } else { Tools }));
                    assert_eq!(rt.state.model_routing["brain"], false);
                    assert_eq!(rt.state.model_routing["tools"], false);
                }
            }
        }
    }

    fn hosted() -> State {
        let mut s = State::default();
        preview(&mut s);
        s.model_task = Some(Conversation);
        let dialog = s
            .models
            .iter_mut()
            .find(|m| m.role == "dialog" && m.active)
            .unwrap();
        dialog.id = "conversation-api".into();
        dialog.loaded = false;
        s.conversation.status = json!({"active":{"provider":"openrouter","model":"Example"}});
        s.model_routing = json!({"target":{"key":"api:openrouter:Example",
            "label":"OpenRouter · Example","external":true},
            "tools":false,"brain":false,"brainManaged":true});
        s.animations = false;
        s
    }

    #[test]
    fn routes_are_independent_and_only_change_when_available() {
        fn panel(s: &State, _: &mut Cx<State>) -> El {
            routing(s, |s, role, enabled, key| {
                assert_eq!(key, "api:openrouter:Example");
                s.model_routing[role] = enabled.into();
            })
        }
        let mut rt = rune::Runtime::new(hosted(), panel, (420., 760.), rune::Env::new(true, 1.));
        rt.frame(0.);
        let separate = selection(&rt.state, Brain);
        assert_eq!(selection(&rt.state, Tools).0, "Off");
        rt.click("route-tools");
        rt.frame(0.2);
        assert_eq!(selection(&rt.state, Tools).0, "OpenRouter · Example");
        assert_eq!(selection(&rt.state, Brain), separate);
        rt.update(|_, tx| tx.focus("route-brain", true));
        rt.frame(0.3);
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(0.4);
        assert_eq!(selection(&rt.state, Brain).0, "OpenRouter · Example");
        rt.update(|s, _| s.model_routing["brainIssue"] = "Unavailable".into());
        rt.frame(0.5);
        assert!(selection(&rt.state, Brain).1.contains("Setup required"));
        rt.click("route-brain");
        rt.frame(0.6);
        rt.click("route-brain");
        rt.frame(0.7);
        assert_eq!(selection(&rt.state, Brain), separate);
        assert_eq!(selection(&rt.state, Tools).0, "OpenRouter · Example");
        rt.update(|s, _| s.joined = true);
        rt.frame(0.8);
        rt.click("route-tools");
        assert_eq!(rt.state.model_routing["tools"], true);
    }

    #[test]
    fn disclosure_precedes_switches_in_both_window_sizes() {
        for size in [(420., 760.), (1200., 900.)] {
            let mut s = hosted();
            s.model_routing["warning"] =
                "Brain builder unavailable. Check your API settings.".into();
            if size.0 > 500. {
                s.tint = tint::Tint::parse("#81DFCE").unwrap();
            }
            let mut rt = rune::Runtime::new(s, view, size, rune::Env::new(true, 1.));
            rt.frame(0.);
            let mut bottom = 0.;
            for key in [
                "route-disclosure",
                "route-tools",
                "route-brain",
                "route-warning",
            ] {
                let [x, y, w, h] = rt.presented(key).unwrap().0;
                assert!(
                    x >= 0. && w > 0. && x + w <= size.0 + 1. && y >= bottom && h > 0.,
                    "{key} {x} {y} {w} {h} after {bottom}"
                );
                bottom = y + h;
            }
        }
    }

    #[test]
    fn tools_follow_the_text_route_and_brain_is_independent() {
        let mut s = State::default();
        preview(&mut s);
        let brain = selection(&s, Brain);
        assert!(brain.0.contains("2B"));
        let m = s
            .models
            .iter_mut()
            .find(|m| m.role == "dialog" && m.active)
            .unwrap();
        m.id = "conversation-api".into();
        m.label = "OpenRouter · Example".into();
        m.loaded = false;
        s.conversation.status = json!({"active":{"provider":"openrouter","model":"Example"}});
        assert_eq!(selection(&s, Conversation).1, "API · Selected");
        assert_eq!(selection(&s, Tools).0, selection(&s, Conversation).0);
        assert_eq!(selection(&s, Brain), brain);
        s.models
            .iter_mut()
            .find(|m| m.id == "conversation-api")
            .unwrap()
            .configuration_issue = "missing key".into();
        assert_eq!(selection(&s, Tools).1, "API · Setup required");
        s.model_routing = json!({"externalBrain":true,"audioDialog":true});
        s.conversation.status = json!({"locked":true});
        assert_eq!(selection(&s, Brain).0, "Configured endpoint");
        assert_eq!(selection(&s, Tools).0, "Text model required");
        s.offline = true;
        assert_eq!(selection(&s, Voice).0, "Status unavailable");
    }

    #[test]
    fn only_a_verified_voice_can_share_a_role() {
        let mut s = State::default();
        preview_shared(&mut s);
        assert_eq!(selection(&s, Conversation).0, selection(&s, Voice).0);
        assert_eq!(selection(&s, Conversation).1, "Shared with Voice · Loaded");
        assert_ne!(selection(&s, Brain).0, selection(&s, Voice).0);
        s.models
            .iter_mut()
            .find(|m| m.role == "tts")
            .unwrap()
            .loaded = false;
        assert_eq!(selection(&s, Conversation).0, "Checking selection");
        assert!(!selection(&s, Tools).1.contains("Shared"));
    }

    #[test]
    fn keyboard_and_history_open_the_right_catalog_without_changing_models() {
        for size in [(420., 760.), (1200., 900.)] {
            let mut s = State::default();
            preview(&mut s);
            s.animations = false;
            let mut rt = rune::Runtime::new(s, view, size, rune::Env::new(true, 1.));
            rt.frame(0.);
            let mut y = 0.;
            for task in [Recognition, Conversation, Voice, Brain, Tools] {
                let key = format!("model-task-{task:?}");
                let [x, top, w, h] = rt.presented(&key).unwrap().0;
                assert!(
                    x >= 0. && top >= y && x + w <= size.0 + 1.,
                    "{key} {x} {top} {w}"
                );
                y = top + h;
            }
            rt.update(|_, tx| tx.focus("model-task-Conversation", true));
            rt.frame(0.1);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: Default::default(),
            });
            rt.frame(0.2);
            rt.frame(0.9);
            assert_eq!(rt.state.model_task, Some(Conversation));
            assert!(rt.presented("cascade-demo-dialog-0").is_some());
            assert!(rt.presented("cascade-demo-asr-0").is_none());
            assert!(rt.presented("cascade-brain-qwen35-2b-q6").is_none());
            rt.click("tasks-tools");
            rt.frame(1.0);
            rt.frame(1.6);
            assert_eq!(rt.state.model_task, Some(Tools));
            assert!(rt.presented("tasks-autonomy").is_some());
            let mut back = rune::KeyEvent {
                key: rune::Key::Left,
                mods: Default::default(),
            };
            back.mods.alt = true;
            rt.key(back);
            rt.frame(2.0);
            rt.frame(2.7);
            assert_eq!(rt.state.model_task, Some(Conversation));
            assert_eq!(selection(&rt.state, Conversation).0, "Qwen3.5 4B");
        }
    }

    #[test]
    fn inspecting_a_speech_provider_preserves_the_active_voice() {
        let mut s = State::default();
        seed_voice_api(&mut s);
        s.tab = Tab::Models;
        s.model_task = Some(Voice);
        s.animations = false;
        let mut rt = rune::Runtime::new(s, view, (1140., 900.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.click("tasks-speech-api-openrouter");
        rt.frame(0.4);
        assert!(rt.state.tab == Tab::Voices);
        assert_eq!(rt.state.tts_edit_model, "api-openrouter");
        assert_eq!(rt.state.tts_view["model"], "api-fish");
    }
}
