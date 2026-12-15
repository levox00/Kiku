//! What the current setup uses for each job. Opening a task only changes
//! the view. The catalog, API editor and voice editor still own selection.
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
            Tools => "Uses Conversation to interpret requests",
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

// Never infer support for tools, shared roles or a cloud provider from a
// model's name. Discord tools reuse the text conversation route and require
// usable structured output. Their permissions are set separately per server.
fn selection(s: &State, task: Task) -> (String, String) {
    if !s.models_valid || s.offline {
        return ("Status unavailable".into(), "Refresh Studio".into());
    }
    if task == Tools && s.model_routing["audioDialog"] == true {
        return ("Text model required".into(), "Audio input only".into());
    }
    if matches!(task, Conversation | Tools) && s.conversation.status["locked"] == true {
        return (
            "Configured endpoint".into(),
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
    let name = if shared {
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
            } else {
                body=body.child(note("Choose a local model below or open Conversation API for hosted replies. Both can receive relevant memories. Brain builder manages how those memories are created."));
            }
            if !s.conversation.status["active"].is_null() {
                body = body.child(note(
                    "To switch back, open Conversation API and choose Use local models.",
                ));
            }
            links = links.child(navigation::link(
                s,
                "tasks-tools",
                Destination::ModelTask(Tools),
            ));
        }
        Voice => {
            body=body.child(note("Open Live voices to choose local speech or a speech API. A speech API reads replies aloud. Conversation API controls who writes them."));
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
            body=body.child(note("The builder extracts memories from permitted conversations. Optional embeddings help find them by meaning. Selecting a Conversation API leaves this choice unchanged."));
            if s.model_routing["externalBrain"] == true {
                body=body.child(note("Change the external Brain endpoint in the environment settings to use a local builder."));
            }
            links = links.child(navigation::link(
                s,
                "tasks-graph",
                Destination::Page(Tab::Brain),
            ));
        }
        Tools => {
            body=body.child(note("Discord tools use the Conversation text model. The model must return a valid structured answer. A selected model alone does not grant permission to act."))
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
        || task == Brain && s.model_routing["externalBrain"] == true;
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
