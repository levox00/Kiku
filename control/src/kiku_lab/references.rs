//! User recordings live in the optional runner's per-user bank.
//! Studio keeps only opaque selections in preferences, never source paths or transcripts.
use super::*;

pub(super) struct Draft {
    path: String,
    existing: Option<String>,
    start: TextEdit,
    name: TextEdit,
    words: TextEdit,
}
impl Draft {
    fn new(path: String) -> Self {
        Self {
            path,
            existing: None,
            start: TextEdit::new("0"),
            name: TextEdit::new(""),
            words: TextEdit::new(""),
        }
    }
    fn from_bank(dir: &Path, id: &str) -> Option<Self> {
        if !custom(id) { return None; }
        let doc = read(&dir.join("references").join(id).join("metadata.json")).ok()?;
        if doc["id"] != id {return None;}
        Some(Self {
            path: String::new(),
            existing: Some(id.to_owned()),
            start: TextEdit::new("0"),
            name: TextEdit::new(doc["name"].as_str()?),
            words: TextEdit::new(doc["transcript"].as_str()?),
        })
    }
    fn offset(&self) -> Option<f64> {
        self.start.text.trim().replace(',',".").parse::<f64>().ok()
            .filter(|value| (0.0..=86400.0).contains(value))
    }
    fn valid(&self) -> bool {
        let name = self.name.text.trim();
        let words = self.words.text.trim();
        self.offset().is_some() && !name.is_empty()
            && !words.is_empty()
            && name.chars().count() <= 22
            && words.chars().count() <= 240
            && !words.contains("<|")
            && !words.contains("|>")
            && !words.chars().any(char::is_control)
            && !name.chars().any(char::is_control)
    }
}
pub(super) fn custom(id: &str) -> bool {
    id.strip_prefix("ref-").is_some_and(|tail| {
        tail.len() == 32
            && tail
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn entries(dir: &Path) -> Vec<(String, String)> {
    let Ok(files) = fs::read_dir(dir.join("references")) else {
        return vec![];
    };
    let mut list = Vec::new();
    for file in files.flatten() {
        let Some(id) = file.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !custom(&id) || !file.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(meta) = read(&file.path().join("metadata.json")) else {
            continue;
        };
        let name = short(&meta["name"], "");
        if meta["id"] == id && !name.is_empty() && name.chars().count() <= 22 {
            list.push((id, name));
        }
    }
    list.sort_by(|a, b| a.1.cmp(&b.1));
    list.truncate(24);
    list
}
pub(super) fn refresh(items: &mut [Entry], dir: &Path) {
    if !items.iter().any(|e| e.imports) {
        return;
    }
    let refs = entries(dir);
    for e in items.iter_mut().filter(|e| e.imports) {
        e.presets.retain(|(id, _)| !custom(id));
        e.presets.extend(refs.iter().cloned());
    }
}

fn action(l: &Lab, op: &str) -> Option<Value> {
    let e = l.chosen()?;
    if l.failed || l.job.is_some() || !e.imports || !e.ready {
        return None;
    }
    let mut data = json!({"version":1,"model":e.id,"action":op});
    match op {
        "preview-clip" => {
            let d = l.recording.as_ref().filter(|d| d.existing.is_none())?;
            data["path"] = json!(d.path);
            data["clipStart"] = json!(d.offset()?);
        }
        "import-reference" | "edit-reference" => {
            let d = l.recording.as_ref().filter(|d| d.valid())?;
            match (&d.existing, op) {
                (Some(id), "edit-reference") if custom(id) && id == &l.voice && e.supports(id) => {
                    data["voice"] = json!(id);
                }
                (None, "import-reference") => {
                    data["path"] = json!(d.path);
                    data["clipStart"] = json!(d.offset()?);
                }
                _ => return None,
            }
            data["name"] = json!(d.name.text.trim());
            data["transcript"] = json!(d.words.text.trim());
        }
        "play-reference" | "remove-reference"
            if custom(&l.voice)
                && e.supports(&l.voice)
                && (op != "remove-reference" || l.confirm_remove) =>
        {
            data["voice"] = json!(l.voice)
        }
        _ => return None,
    }
    Some(data)
}
fn save(s: &mut State, apply: bool) {
    if s.tts_save.is_some() {return;}
    let edit = s.lab.recording.as_ref().is_some_and(|d| d.existing.is_some());
    start(s, if edit {"edit-reference"} else {"import-reference"});
    if s.lab.ref_job.is_some() { s.lab.use_after_save = apply; }
}

fn start(s: &mut State, op: &'static str) {
    if s.joined || s.brain_ui.dev || !discord_bot::interactive() {
        return;
    }
    if op == "remove-reference" && (active_reference(s) || s.tts_save.is_some() || !s.tts_view["model"].is_string()) {
        return;
    }
    let l = &mut s.lab;
    let (Some(dir), Some(req)) = (l.dir.clone(), action(l, op)) else {
        return;
    };
    l.confirm_remove = false;
    l.ref_notice.clear();
    l.ref_job = Some(op);
    l.job = Some(std::thread::spawn(move || run(&dir, req)));
}
pub(super) fn finish(l: &mut Lab, op: &str, reply: Result<Value, String>) {
    let Ok(data) = reply else {
        l.ref_notice = "Reference action failed. Check the recording and local runner.".into();
        return;
    };
    l.ref_notice = short_msg(&data);
    if matches!(op, "play-reference" | "preview-clip") {
        return;
    }
    let Some(dir) = l.dir.clone() else { return };
    refresh(&mut l.items, &dir);
    if matches!(op, "import-reference" | "edit-reference") {
        if let Some(id) = data["reference"].as_str() {
            if !custom(id) || !l.chosen().is_some_and(|e| e.supports(id)) {
                l.ref_notice = "Could not find the saved reference. Check the local runner.".into();
                return;
            }
            if op == "edit-reference" && id != l.voice {
                l.ref_notice = "The saved recording changed. Reopen the editor.".into();
                return;
            }
            l.voice = id.into();
            l.clear();
            l.recording = None;
            l.save_changes();
        }
    } else if op == "remove-reference" && data["removed"] == l.voice && custom(&l.voice) {
        if l.chosen().is_some_and(|e| e.supports(&l.voice)) {
            l.ref_notice = "The reference is still available.".into();
            return;
        }
        for e in &l.items {
            if let Some((id, _)) = l.picks.get_mut(&e.id) {
                if *id == l.voice {
                    *id = e
                        .presets
                        .first()
                        .map_or_else(|| "1".into(), |(id, _)| id.clone());
                }
            }
        }
        l.restore_profile();
        l.save_changes();
    }
}
fn short_msg(data: &Value) -> String {
    data["message"]
        .as_str()
        .unwrap_or("Check the local runner.")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}
fn input(d: &Draft, part: &'static str) -> El {
    let (field, key, label) = if part == "start" {
        (&d.start,"lab-clip-start","Start at · seconds")
    } else if part == "words" {
        (
            &d.words,
            "lab-words",
            "Exact words in the clip · up to 240 characters",
        )
    } else {
        (&d.name, "lab-name", "Voice name · up to 22 characters")
    };
    col().w_full().gap(4.).child(note(label)).child(
        el().w_full()
            .h(36.)
            .padding(8.)
            .radius(8.)
            .fill(base())
            .border(1., line())
            .child(
                text_input(field, type_::BODY)
                    .single_line()
                    .key(key)
                    .label(label.to_owned())
                    .color(ink())
                    .w_full()
                    .on_edit(move |st: &mut State| {
                        let d = st.lab.recording.as_mut().expect("active reference form");
                        match part {"words" => &mut d.words, "start" => &mut d.start, _ => &mut d.name}
                    }),
            ),
    )
}
pub(super) fn editor(s: &State, e: &Entry) -> El {
    let l = &s.lab;
    let mut block = col()
        .key("lab-ref-editor")
        .w_full()
        .gap(8.)
        .padding(10.)
        .radius(8.)
        .fill(panel());
    if let Some(d) = &l.recording {
        let edit = d.existing.is_some();
        let title = if edit {
            "Edit saved reference".to_owned()
        } else {
            format!("Reference audio · {}", model_filename(&d.path).unwrap_or_default())
        };
        let ok = d.valid() && !s.joined && !l.failed && s.tts_save.is_none();
        let mut actions = row().w_full().gap(6.).flex_wrap();
        if e.calls {
            actions = actions.child(model_action_button(s,"lab-save-use-ref","Save & use",ok,|st|save(st,true)));
        }
        actions = actions.child(model_action_button(s,"lab-save-ref",if edit {"Save changes"} else {"Save reference"},ok,|st|save(st,false)))
            .child(model_action_button(s,"lab-cancel-ref","Cancel",true,|st|{st.lab.recording=None;st.lab.ref_notice.clear()}));
        block = block.child(note(title)).child(input(d,"name"));
        if !edit {
            block = block.child(input(d,"start"))
                .child(note("Kiku takes up to 10 seconds from this point. Preview the clip and enter only the words you hear."))
                .child(row().w_full().child(model_action_button(s,"lab-clip-preview","Preview clip",d.offset().is_some() && !s.joined,|st|start(st,"preview-clip"))));
        }
        block = block.child(input(d,"words"))
            .child(note(if edit {
                "Changes apply to this recording across all compatible Lab voices."
            } else {
                "Save keeps a local copy. Save & use also selects this model and recording for Cascade calls."
            }));
        if !d.valid() {
            block = block.child(note("Enter a name and a single line of spoken words within the limits above."));
        }
        block = block.child(actions);
    } else {
        let list: Vec<_> = e
            .presets
            .iter()
            .filter(|(id, _)| custom(id))
            .map(|(id, name)| (id.as_str(), name.as_str()))
            .collect();
        if list.is_empty() {
            block = block.child(note("Saved references · No recordings yet"));
        } else {
            block = block.child(options(s, "voice", "Saved references", &l.voice, &list))
        }
        let selected = custom(&l.voice);
        if selected && active_reference(s) {
            block = block.child(note("Active in calls. Switch voices before deleting this recording."));
        }
        if selected && l.confirm_remove {
            block = block
                .child(warn(
                    "Remove this voice from all Lab models? Your original file stays in place.",
                ))
                .child(
                    row()
                        .w_full()
                        .gap(6.)
                        .flex_wrap()
                        .child(model_action_button(s, "lab-keep-ref", "Keep", true, |st| {
                            st.lab.confirm_remove = false
                        }))
                        .child(model_action_button(
                            s,
                            "lab-confirm-ref",
                            "Remove reference",
                            !s.joined,
                            |st| start(st, "remove-reference"),
                        )),
                );
        } else {
            let target = e.id.clone();
            let mut buttons =
                row()
                    .w_full()
                    .gap(6.)
                    .center_y()
                    .flex_wrap()
                    .child(audio_file_button(
                        s,
                        "lab-add-reference",
                        "Add reference audio",
                        !s.joined && !l.failed,
                        move |st, result| {
                            let lab = &mut st.lab;
                            if lab.selected != target || lab.job.is_some() || st.joined {
                                return;
                            }
                            lab.ref_notice.clear();
                            match result {
                                Ok(path) => lab.recording = Some(Draft::new(path)),
                                Err(_) => lab.ref_notice = "Could not open the file picker.".into(),
                            }
                        },
                    ));
            if selected {
                buttons = buttons
                    .child(model_action_button(
                        s,
                        "lab-play-ref",
                        "Play reference",
                        !s.joined,
                        |st| start(st, "play-reference"),
                    ))
                    .child(model_action_button(
                        s,
                        "lab-edit-ref",
                        "Edit",
                        !s.joined && !l.failed && s.tts_save.is_none(),
                        |st| {
                            let l = &mut st.lab;
                            l.ref_notice.clear();
                            l.recording = l.dir.as_deref().and_then(|dir|Draft::from_bank(dir,&l.voice));
                            if l.recording.is_none() {
                                l.ref_notice="Unable to open the saved recording.".into();
                            }
                        },
                    ))
                    .child(model_action_button(
                        s,
                        "lab-remove-ref",
                        if active_reference(s) {"In use"} else {"Delete"},
                        !s.joined && !active_reference(s) && s.tts_save.is_none() && s.tts_view["model"].is_string(),
                        |st| st.lab.confirm_remove = true,
                    ));
            }
            block = block.child(buttons).child(note(
                "Choose local audio up to 20 MB. Pick 2–10 seconds of speech from a longer file.",
            ));
        }
    }
    if !l.ref_notice.is_empty() {
        block = block.child(note(l.ref_notice.clone()))
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "ref-0123456789abcdef0123456789abcdef";
    #[test]
    fn imports_are_opt_in_and_the_runner_gets_only_required_fields() {
        let dir = std::env::temp_dir().join(format!(
            "kiku-refs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("preview.ps1"), "").unwrap();
        write(
            &dir.join("catalog.json"),
            &json!({"models":[
                {"id":"a","kind":"voice","name":"Kiku A","ready":true,"customReference":true},
                {"id":"b","kind":"voice","name":"Kiku B","ready":true,"customReference":true},
                {"id":"c","kind":"voice","name":"Kiku C","ready":true},
                {"id":"d","kind":"conversation","name":"Kiku D","ready":true,"customReference":true}
            ]}),
        )
        .unwrap();
        let mut l = Lab::from_dir(dir.clone());
        l.prompt = TextEdit::new("Private prompt");
        l.query = TextEdit::new("Private message");
        let mut draft = Draft::new(r"C:\demo\Stimme.音声.ogg".into());
        draft.name = TextEdit::new("Test");
        draft.words = TextEdit::new("<|bad|>");
        assert!(!draft.valid());
        draft.words = TextEdit::new("Guten Morgen");
        draft.start = TextEdit::new("1,5");
        assert_eq!(draft.offset(), Some(1.5));
        l.recording = Some(draft);
        let req = action(&l, "import-reference").unwrap();
        assert_eq!(req["transcript"], "Guten Morgen");
        assert_eq!(req["clipStart"], 1.5);
        let sample = action(&l,"preview-clip").unwrap();
        assert_eq!(sample["clipStart"],1.5);
        assert!(sample.get("transcript").is_none());
        assert!(!req.to_string().contains("Private"));
        assert!(action(&l, "remove-reference").is_none());
        finish(&mut l, "import-reference", Ok(json!({"message":"Failed"})));
        assert!(l.recording.is_some());
        let root = dir.join("references").join(ID);
        fs::create_dir_all(&root).unwrap();
        write(&root.join("metadata.json"), &json!({"name":"Test","id":ID,"transcript":"Guten Morgen"})).unwrap();
        finish(
            &mut l,
            "import-reference",
            Ok(json!({"message":"Saved","reference":ID})),
        );
        assert!(l.recording.is_none());
        assert_eq!(l.request(false).unwrap()["voice"], ID);
        let mut edit = Draft::from_bank(&dir, ID).unwrap();
        assert_eq!(edit.words.text, "Guten Morgen");
        edit.name = TextEdit::new("Updated");
        edit.words = TextEdit::new("Corrected text");
        l.recording = Some(edit);
        let update = action(&l,"edit-reference").unwrap();
        assert_eq!(update["voice"],ID);
        assert!(update.get("path").is_none());
        assert_eq!(update["transcript"],"Corrected text");
        assert!(action(&l,"import-reference").is_none());
        write(&root.join("metadata.json"), &json!({"name":"Updated","id":ID,"transcript":"Corrected text"})).unwrap();
        finish(&mut l,"edit-reference",Ok(json!({"message":"Saved","reference":ID})));
        assert_eq!(l.chosen().unwrap().preset_name(ID),"Updated");
        assert!(!l.preferences().to_string().contains("Guten Morgen"));
        assert!(!l.preferences().to_string().contains("Stimme"));
        assert!(!l.items[2].supports(ID) && !l.items[3].supports(ID));
        let mut l = Lab::from_dir(dir.clone());
        assert_eq!(l.voice, ID);
        l.edit("b");
        assert_ne!(l.voice, ID);
        assert!(l.chosen().unwrap().supports(ID));
        l.voice = ID.into();
        l.save_changes();
        assert!(action(&l, "remove-reference").is_none());
        l.confirm_remove = true;
        assert_eq!(action(&l, "remove-reference").unwrap()["voice"], ID);
        fs::remove_dir_all(&root).unwrap();
        finish(
            &mut l,
            "remove-reference",
            Ok(json!({"message":"Removed","removed":ID})),
        );
        assert!(!l.preferences().to_string().contains(ID));
        assert!(
            !custom("../clip")
                && !custom("ref-")
                && !custom("ref-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
        );
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn local_file_picker_and_cancel_keep_the_active_voice() {
        for width in [260., 860.] {
            let mut s = State::default();
            preview(&mut s, true);
            let previous = s.lab.voice.clone();
            s.animations = false;
            let mut rt = rune::Runtime::new(
                s,
                |s: &State, _: &mut Cx<State>| panel_body(s),
                (width, 1500.),
                rune::Env::new(true, 1.),
            );
            rt.frame(0.);
            rt.click("lab-add-reference");
            let (_, opts) = rt.file_dialog().unwrap();
            assert!(opts.filters.is_empty() && !opts.add_to_recent);
            rt.resolve_file_dialog(None).unwrap();
            rt.frame(0.1);
            assert!(rt.state.lab.recording.is_none());
            rt.click("lab-add-reference");
            rt.resolve_file_dialog(Some(r"C:\demo\Stimme.音声.mp3".into()))
                .unwrap();
            rt.frame(0.2);
            for id in ["lab-name", "lab-words", "lab-clip-start", "lab-clip-preview", "lab-save-use-ref", "lab-save-ref", "lab-cancel-ref"] {
                let [x, _, w, _] = rt.presented(id).unwrap_or_else(|| panic!("{id}")).0;
                assert!(x >= -0.1 && x + w <= width + 0.1, "{id} {x} {w}");
            }
            assert!(rt.state.lab.request(false).is_none());
            rt.frame(0.9);
            assert!(rt.presented("lab-run").is_none());
            rt.click("lab-cancel-ref");
            rt.frame(1.0);
            assert!(rt.state.lab.recording.is_none());
            assert_eq!(rt.state.lab.voice, previous);
            assert_eq!(rt.state.tts_view["model"], "amy");
        }
    }
}
