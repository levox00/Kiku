//! A suggestion belongs to a single draft. Only Save writes the edited traits.
use super::*;
use serde_json::{Value, json};

const LIMIT: usize = 350; // UTF-16 units, matching store.js
type Reply = Result<Value, String>;

const CARD_FIELDS: &[(&str, &str)] = &[
    ("description", "Description"), ("name", "Character name"), ("traits", "Character traits"),
    ("speakingStyle", "Speaking style"), ("humor", "Humor"), ("expression", "Expression"),
    ("behavior", "Behavior"), ("interests", "Interests"), ("dislikes", "Dislikes"),
    ("relationship", "Relationship"), ("situation", "Situation"), ("otherName", "Other name"),
    ("gender", "Voice gender (female or male)"), ("backchannel", "Backchannels (low, mid or high)"),
    ("language", "Card language code"),
];

#[derive(Default)]
pub(super) struct Character {
    pub(super) revision: String,
    saved: Value,
    edits: Vec<TextEdit>,
    linked: bool,
    inherited: bool,
    expanded: bool,
}

impl Character {
    fn changes(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.edits.iter().zip(CARD_FIELDS).filter_map(|(edit, &(key, _))| {
            (edit.text != self.saved[key].as_str().unwrap_or_default())
                .then_some((key, edit.text.as_str()))
        })
    }
}

#[derive(Default)]
pub(super) struct Rewrite {
    source: String,
    job: Option<std::thread::JoinHandle<Reply>>,
    result: Option<Result<(String, String), String>>,
}

impl PersonalityForm {
    pub(super) fn sync_character(&mut self, data: &Value) {
        let revision = data["revision"].as_str().unwrap_or_default();
        if self.profile.revision == revision { return; }
        self.rewrite = Rewrite::default();
        self.notice.clear();
        let saved = data["character"].clone();
        let edits = CARD_FIELDS.iter().map(|&(key, _)| {
            TextEdit::new(saved[key].as_str().unwrap_or_default())
        }).collect();
        self.profile = Character {
            revision: revision.to_owned(), saved, edits,
            linked: data["linked"] == true, inherited: data["inherited"] == true,
            expanded: self.profile.expanded,
        };
    }

    fn prompt(&self) -> &str {
        debug_assert_eq!(self.fields[0].0, "traits");
        &self.fields[0].1.text
    }

    fn changed_fields(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.fields.iter().filter_map(|(key, edit)| {
            (edit.text != self.saved_fields[*key].as_str().unwrap_or_default())
                .then_some((*key, edit.text.as_str()))
        })
    }

    pub(super) fn changed(&self) -> bool {
        self.dirty || self.changed_fields().next().is_some() || self.profile.changes().next().is_some()
    }

    pub(super) fn patch(&self) -> Value {
        // A prompt edit alone must not rewrite mood or reset adaptive learning.
        let mut body = json!({"stable": {}});
        if !self.profile.revision.is_empty() {
            body["revision"] = json!(self.profile.revision);
        }
        for (key, value) in self.profile.changes() {
            body["character"][key] = json!(value);
        }
        for (key, value) in self.changed_fields() {
            body["stable"][key] = json!(value);
        }
        if self.dirty {
            body["mode"] = json!(self.mode);
            if !self.mood_label.is_empty() {
                body["mood"] = json!({
                    "label": self.mood_label, "note": self.mood_note,
                    "energy": self.mood_energy, "warmth": self.mood_warmth,
                });
            }
        }
        body
    }

    fn receive(&mut self, response: Reply) {
        if self.rewrite.source != self.prompt() {
            self.rewrite = Rewrite::default();
            return;
        }
        self.rewrite.result = Some(response.and_then(|v| {
            if v["ok"] != true {
                return Err(v["error"]
                    .as_str()
                    .unwrap_or("Could not improve this prompt. Try again.")
                    .to_owned());
            }
            let proposed = v["text"].as_str().unwrap_or_default().trim();
            if proposed.is_empty() || proposed.encode_utf16().count() > LIMIT {
                return Err("The model returned an unusable prompt. Try again.".into());
            }
            if proposed == self.prompt().trim() {
                return Err("The model suggested no changes.".into());
            }
            Ok((
                proposed.to_owned(),
                v["model"].as_str().unwrap_or("Conversation model").to_owned(),
            ))
        }));
    }
}

fn selection(s: &State) -> Option<(&str, &str)> {
    let model = &s.conversation.persona_model;
    if !s.models_valid || model["missing"] == true {
        return None;
    }
    Some((model["key"].as_str()?, model["label"].as_str()?))
}

fn improve(s: &mut State) {
    let Some((key, _)) = selection(s) else { return };
    let key = key.to_owned();
    let form = &mut s.personality;
    let source = form.prompt().to_owned();
    if s.brain_ui.dev
        || form.rewrite.job.is_some()
        || source.trim().is_empty()
        || source.encode_utf16().count() > LIMIT
    {
        return;
    }
    let input = source.clone();
    form.rewrite = Rewrite {
        source,
        job: Some(std::thread::spawn(move || bridge::improve_persona(&input, &key))),
        result: None,
    };
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let form = &mut s.personality;
    let Some(job) = &form.rewrite.job else {
        return false;
    };
    if !job.is_finished() {
        tx.wake_after(std::time::Duration::from_millis(150));
        return false;
    }
    let reply = form
        .rewrite
        .job
        .take()
        .unwrap()
        .join()
        .unwrap_or_else(|_| Err("The conversation model stopped responding. Try again.".into()));
    form.receive(reply);
    true
}

fn accept(s: &mut State) {
    let form = &mut s.personality;
    if form.prompt() == form.rewrite.source
        && let Some(Ok((text, _))) = form.rewrite.result.take()
    {
        form.fields[0].1.replace_text_recorded(text);
        form.rewrite = Rewrite::default();
    }
}

fn warning(message: &str) -> El {
    text(message.to_owned())
        .font(type_::LABEL)
        .color(oklch(0.78, 0.15, 30.))
        .w_full()
        .wrap_anywhere()
        .role("alert")
}

pub(super) fn save_row(s: &State, key: &str) -> El {
    let form = &s.personality;
    let mut bar = row().w_full().center().gap(10.).flex_wrap();
    let dirty = form.changed();
    let notice = if dirty {
        "Unsaved changes"
    } else if !form.notice.is_empty() {
        &form.notice
    } else if form.loaded {
        "Up to date"
    } else {
        "Not loaded"
    };
    bar = bar
        .child(text(notice.to_owned()).font(type_::LABEL).color(muted()))
        .child(el().grow(1.));
    if dirty && form.prompt().encode_utf16().count() <= LIMIT {
        bar = bar.child(accent_button(
            s,
            el().key(key)
                .h(30.)
                .px(14.)
                .radius(8.)
                .center()
                .role("button")
                .label("Save personality")
                .focusable(true)
                .press_on_return()
                .on_press(save_personality)
                .child(text("Save personality").font(type_::LABEL).color(base())),
            false,
            key,
        ));
    }
    if dirty && key == "save-persona" {
        bar = bar.child(model_action_button(s, "persona-reload", "Discard edits", !s.brain_ui.dev, |st| {
            match bridge::get_private("/api/personality") {
                Ok(v) => {
                    st.personality.profile = Character::default();
                    st.personality.rewrite = Rewrite::default();
                    load_personality(&mut st.personality, &v);
                }
                Err(e) => st.personality.error = e,
            }
        }));
    }
    if form.error.is_empty() {
        bar
    } else {
        col()
            .gap(8.)
            .w_full()
            .child(warning(&form.error))
            .child(bar)
    }
}

pub(super) fn editor(s: &State) -> El {
    let form = &s.personality;
    let rewrite = &form.rewrite;
    let count = form.prompt().encode_utf16().count();
    let busy = rewrite.job.is_some();
    let target = &s.conversation.persona_model;
    let selected = selection(s);
    let hint = if !s.models_valid {
        "Connect Studio to see the selected conversation model."
    } else if selected.is_none() {
        "Choose an available model in Models → Conversation to improve this prompt."
    } else if target["external"] == true {
        "Improving sends the draft and editing instructions to this provider. Charges may apply."
    } else {
        "Suggestions use the selected conversation model on this computer."
    };
    let mut body = col().w_full().gap(10.)
        .child(text("Describe how Kiku should act and speak.")
            .font(type_::BODY).color(muted()).w_full().wrap_anywhere())
        .child(el().w_full().h(84.).padding(10.).radius(8.).fill(panel()).border(1.,line())
            .child(text_input(&form.fields[0].1, type_::BODY).key("trait-traits").label("Persona prompt")
                .placeholder("Be warm and playful. Keep answers short and give me time to think.", dim())
                .color(ink()).w_full().h_full().wrap_anywhere()
                .on_edit(|st: &mut State| &mut st.personality.fields[0].1)))
        .child(row().w_full().center().gap(8.)
            .child(model_action_button(s,"persona-improve",if busy {"Improving…"} else {"Improve prompt"},
                selected.is_some() && !busy && count <= LIMIT && !form.prompt().trim().is_empty(), improve))
            .child(text(if s.models_valid { target["label"].as_str().unwrap_or("No model selected") } else { "Offline" }.to_owned())
                .key("persona-model").font(type_::LABEL).color(ink()).grow(1.).min_w(0.).wrap_anywhere())
            .child(text(format!("{count} / {LIMIT}")).font(type_::LABEL).color(muted())))
        .child(text(hint).font(type_::LABEL).color(muted()).w_full().wrap_anywhere());
    if count > LIMIT {
        body = body.child(
            warning("Shorten the prompt to 350 characters before saving.")
                .key("persona-length-warning"),
        );
    } else if rewrite.source == form.prompt()
        && let Some(result) = &rewrite.result
    {
        body = match result {
            Err(error) => body.child(warning(error).key("persona-warning")),
            Ok((proposed, model)) => body.child(
                col()
                    .key("persona-result")
                    .w_full()
                    .gap(9.)
                    .padding(12.)
                    .radius(9.)
                    .fill(panel())
                    .border(1., line())
                    .child(
                        text(format!("Suggestion · {model}"))
                            .font(type_::LABEL)
                            .color(muted())
                            .w_full()
                            .wrap_anywhere(),
                    )
                    .child(
                        text(proposed.clone())
                            .key("persona-suggestion")
                            .font(type_::BODY)
                            .color(ink())
                            .w_full()
                            .wrap_anywhere(),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(8.)
                            .flex_wrap()
                            .child(model_action_button(
                                s,
                                "persona-accept",
                                "Use suggestion",
                                true,
                                accept,
                            ))
                            .child(model_action_button(
                                s,
                                "persona-discard",
                                "Discard",
                                true,
                                |st| st.personality.rewrite = Rewrite::default(),
                            )),
                    ),
            ),
        };
    }
    let profile = &form.profile;
    let name = profile.saved["name"].as_str().unwrap_or("New character");
    let status = if profile.linked {
        format!("Discord · {name} · Synced with /character and /personality for the target user.")
    } else if form.loaded {
        format!("Local · {name} · Set a Discord server and target user to sync.")
    } else { "Connect Studio to load the active character.".to_owned() };
    let header = text(status).key("persona-profile-help").font(type_::LABEL)
        .color(ink()).w_full().wrap_anywhere();
    if profile.inherited {
        body = body.child(text("Using the previous default prompt. Save an edit to override it for this profile.")
            .font(type_::LABEL).color(muted()).w_full().wrap_anywhere());
    }
    for (i, (edit, &(key, label))) in profile.edits.iter().zip(CARD_FIELDS).enumerate() {
        if i > 0 && !profile.expanded { break; }
        let title = if i == 0 { format!("Description · {} / 650", edit.text.encode_utf16().count()) }
            else { label.to_owned() };
        body = body.child(text(title).font(type_::LABEL).color(muted()).w_full().wrap_anywhere())
            .child(el().w_full().h(if i == 0 { 98. } else { 60. }).padding(10.).radius(8.)
                .fill(panel()).border(1.,line())
                .child(text_input(edit, type_::BODY).key(format!("character-{key}")).label(label)
                    .color(ink()).w_full().h_full().wrap_anywhere()
                    .on_edit(move |st: &mut State| &mut st.personality.profile.edits[i])));
    }
    if !profile.edits.is_empty() {
        body = body.child(row().child(model_action_button(s,"character-fields",
            if profile.expanded { "Hide character fields" } else { "More character fields" },
            true, |st| st.personality.profile.expanded = !st.personality.profile.expanded)));
    }
    card(s, "PERSONA PROMPT", col().w_full().gap(10.).child(header).child(body).child(save_row(s, "save-persona")))
}

pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Personality;
    s.models_valid = true;
    s.conversation.persona_model = json!({"key":"local:demo","label":"Qwen3.5 4B"});
    let form = &mut s.personality;
    form.loaded = true;
    form.sync_character(&json!({"revision":"preview","linked":true,"character":{
        "name":"Kiku","description":"A curious music fan who likes swapping song recommendations."
    }}));
    form.fields[0].1 =
        TextEdit::new("friendly, a little sarcastic, short replies, don't interrupt me");
    form.rewrite.source = form.prompt().to_owned();
    form.receive(Ok(json!({"ok":true,"model":"Qwen3.5 4B","text":"Keep your replies short and friendly, with a touch of dry humor. Let me finish speaking before you respond."})));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synced_card_keeps_discord_fields_out_of_the_prompt_and_guards_the_save() {
        let mut s = State::default();
        let v = json!({"revision":"one","linked":true,"stable":{"traits":"Friendly"},
            "character":{"description":"Old bio","name":"Demo"}});
        load_personality(&mut s.personality,&v);
        assert!(!s.personality.changed());
        assert_eq!(s.personality.prompt(),"Friendly");
        s.personality.profile.edits[0].replace_text_recorded("Updated");
        assert_eq!(s.personality.patch(),json!({"revision":"one","stable":{},"character":{"description":"Updated"}}));
        load_personality(&mut s.personality,&json!({"revision":"two","character":{"description":"From Discord"}}));
        assert_eq!(s.personality.profile.edits[0].text,"From Discord");
        assert!(!s.personality.changed());
    }

    #[test]
    fn editor_follows_active_provider_and_never_uses_a_stale_or_missing_model() {
        let mut s = State::default();
        preview(&mut s);
        let label = format!("9Router · demo/{}", "long-model-name".repeat(10));
        s.conversation.persona_model = json!({"key":"api:9router:demo","label":label,"external":true});
        assert_eq!(selection(&s), Some(("api:9router:demo", label.as_str())));
        let mut rt = rune::Runtime::new(s, view, (420., 1050.), rune::Env::new(true, 1.));
        rt.frame(0.);
        for key in ["persona-model", "persona-improve", "persona-profile-help"] {
            let [x, _, w, _] = rt.presented(key).expect(key).0;
            assert!(x >= 0. && w > 0. && x + w <= 421., "{key} at {x} + {w}");
        }
        rt.update(|st, _| st.models_valid = false);
        assert!(selection(&rt.state).is_none());
        rt.update(|st, _| {
            st.models_valid = true;
            st.conversation.persona_model = json!({"key":"local:test","label":"Test","missing":true});
        });
        assert!(selection(&rt.state).is_none());
    }

    #[test]
    fn simple_edits_only_patch_changed_fields_and_keep_undo() {
        let mut s = State::default();
        let view = json!({"mode":"hybrid","stable":{"expression":"Candid"},"mood":null});
        load_personality(&mut s.personality, &view);
        assert!(!s.personality.changed());
        s.personality.fields[0].1.insert("dry humor");
        assert!(s.personality.changed());
        assert_eq!(
            s.personality.patch(),
            json!({"stable":{"traits":"dry humor"}})
        );
        s.personality.rewrite.source = "dry humor".into();
        s.personality
            .receive(Ok(json!({"ok":true,"text":"Use dry humor."})));
        assert_eq!(s.personality.prompt(), "dry humor");
        accept(&mut s);
        assert_eq!(s.personality.prompt(), "Use dry humor.");
        s.personality.fields[0].1.undo();
        assert_eq!(s.personality.prompt(), "dry humor");
        s.personality.fields[1].1.insert(" and warm");
        assert_eq!(
            s.personality.patch()["stable"]["expression"],
            "Candid and warm"
        );
        load_personality(&mut s.personality, &view);
        assert!(!s.personality.changed());
        set_personality_mode(&mut s, "manual");
        assert!(s.personality.patch().get("mood").is_none());
    }

    #[test]
    fn stale_replies_and_invalid_model_output_never_replace_a_newer_draft() {
        let mut s = State::default();
        let form = &mut s.personality;
        form.fields[0].1.insert("Lighthearted");
        form.rewrite.source = "Older draft".into();
        form.receive(Ok(json!({"ok":true,"text":"Do not show this."})));
        assert!(form.rewrite.result.is_none());
        form.rewrite.source = form.prompt().to_owned();
        for reply in [
            json!({"ok":true,"text":" "}),
            json!({"ok":true,"text":"🎨".repeat(176)}),
            json!({"ok":false,"error":"Download a Conversation model first."}),
        ] {
            form.receive(Ok(reply));
            assert!(matches!(form.rewrite.result, Some(Err(_))));
        }
        form.receive(Ok(json!({"ok":true,"text":"Stay cheerful."})));
        form.fields[0].1.insert(" and terse");
        accept(&mut s);
        assert_eq!(s.personality.prompt(), "Lighthearted and terse");
    }

    #[test]
    fn preview_actions_fit_and_missing_model_is_visible_at_both_widths() {
        for width in [460., 1180.] {
            let mut s = State::default();
            preview(&mut s);
            s.animations = false;
            let original = s.personality.prompt().to_owned();
            let mut rt = rune::Runtime::new(s, view, (width, 980.), rune::Env::new(true, 1.));
            rt.use_clipboard(&rune::clipboard::memory());
            rt.frame(0.);
            for key in [
                "trait-traits",
                "persona-improve",
                "persona-model",
                "persona-suggestion",
                "persona-discard",
                "persona-accept",
                "save-persona",
            ] {
                let [x, _, w, _] = rt.presented(key).expect(key).0;
                assert!(
                    x >= 0. && w > 0. && x + w <= width + 1.,
                    "{key} outside {width} at {x} + {w}"
                );
            }
            rt.click("persona-discard");
            rt.frame(0.1);
            assert!(rt.state.personality.rewrite.result.is_none());
            rt.frame(0.15);
            assert!(rt.presented("persona-suggestion").is_none());
            assert_eq!(rt.state.personality.prompt(), original);
            rt.update(|st,_| {
                st.personality.rewrite.source = original;
                st.personality.receive(Ok(json!({"ok":false,"code":"no-model","error":"Download a Conversation model first."})));
            });
            rt.frame(0.2);
            assert!(rt.presented("persona-warning").is_some());
            rt.click("trait-traits");
            rt.paste("More humor.");
            rt.frame(0.3);
            rt.frame(0.35);
            assert!(rt.state.personality.prompt().contains("More humor."));
            assert!(rt.presented("persona-warning").is_none());
            rt.update(|st, _| {
                st.personality.rewrite.source = st.personality.prompt().to_owned();
                st.personality
                    .receive(Ok(json!({"ok":true,"text":"Be playful."})));
            });
            rt.frame(0.4);
            rt.click("persona-accept");
            rt.frame(0.5);
            assert_eq!(rt.state.personality.prompt(), "Be playful.");
            assert!(rt.presented("save-persona").is_some());
        }
    }
}
