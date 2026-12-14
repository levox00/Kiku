//! Optional personal research builds. Only an interactive, local Studio can start a preview.
use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::JoinHandle,
};

struct Entry {
    id: String,
    name: String,
    detail: String,
    voice: bool,
    ready: bool,
    budget: bool,
    reference: bool,
}
fn catalog(doc: &Value, runner: bool) -> Vec<Entry> {
    let mut entries = Vec::new();
    let Some(rows) = doc["models"].as_array() else {
        return entries;
    };
    for row in rows.iter().take(32) {
        let (Some(id), Some(label), Some(kind)) = (
            row["id"].as_str(),
            row["name"].as_str(),
            row["kind"].as_str(),
        ) else {
            continue;
        };
        if !matches!(kind, "voice" | "conversation")
            || id.is_empty()
            || id.len() > 64
            || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || !label.starts_with("Kiku ")
            || label.chars().count() > 40
            || label.chars().any(char::is_control)
            || entries
                .iter()
                .any(|e: &Entry| e.id == id || e.name == label)
        {
            continue;
        }
        entries.push(Entry {
            id: id.to_owned(),
            name: label.to_owned(),
            voice: kind == "voice",
            budget: row["budget"] != false,
            reference: row["reference"] != false,
            ready: runner && row["ready"] == true,
            detail: row["detail"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(220)
                .collect(),
        });
    }
    entries
}
fn read(path: &Path) -> Result<Value, ()> {
    if fs::metadata(path).map_err(|_| ())?.len() > 65536 {
        return Err(());
    }
    serde_json::from_slice(&fs::read(path).map_err(|_| ())?).map_err(|_| ())
}
fn write(path: &Path, data: &Value) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = fs::File::create(&tmp)?;
    out.write_all(data.to_string().as_bytes())?;
    out.sync_all()?;
    drop(out);
    fs::rename(tmp, path)
}

pub(super) struct Lab {
    dir: Option<PathBuf>,
    items: Vec<Entry>,
    open: bool,
    selected: String,
    mode: String,
    prompt: TextEdit,
    query: TextEdit,
    strength: String,
    voice: String,
    budget: String,
    saved: Value,
    failed: bool,
    result: String,
    context: Value,
    audio: String,
    job: Option<JoinHandle<Result<Value, String>>>,
}
impl Default for Lab {
    fn default() -> Self {
        Self {
            dir: None,
            items: vec![],
            open: false,
            selected: String::new(),
            mode: "manual".into(),
            prompt: TextEdit::new(""),
            query: TextEdit::new(""),
            strength: "1".into(),
            voice: "1".into(),
            budget: "6".into(),
            saved: Value::Null,
            failed: false,
            result: String::new(),
            context: Value::Null,
            audio: String::new(),
            job: None,
        }
    }
}
pub(super) fn load() -> Lab {
    if !discord_bot::interactive() {
        return Lab::default();
    }
    let Some(dir) = std::env::var_os("LOCALAPPDATA") else {
        return Lab::default();
    };
    Lab::from_dir(PathBuf::from(dir).join("Kiku/Lab"))
}
impl Lab {
    fn from_dir(dir: PathBuf) -> Self {
        let mut lab = Lab::default();
        let Ok(doc) = read(&dir.join("catalog.json")) else {
            return lab;
        };
        lab.items = catalog(&doc, dir.join("preview.ps1").is_file());
        let Some(first) = lab.items.first() else {
            return lab;
        };
        let path = dir.join("preferences.json");
        let prefs = read(&path);
        lab.failed = path.exists() && !prefs.as_ref().is_ok_and(|p| p["version"] == 1);
        let prefs = prefs.unwrap_or(Value::Null);
        lab.open = prefs["open"] == true;
        lab.selected = prefs["model"].as_str().unwrap_or(&first.id).into();
        lab.prompt = TextEdit::new(prefs["prompt"].as_str().unwrap_or(""));
        for (field, key, valid) in [
            (&mut lab.mode, "mode", &["manual", "adaptive", "hybrid"][..]),
            (&mut lab.strength, "strength", &["0", "0.3", "1"][..]),
            (&mut lab.voice, "voice", &["1", "2"][..]),
            (&mut lab.budget, "budget", &["4", "6", "8"][..]),
        ] {
            if let Some(value) = prefs[key].as_str().filter(|v| valid.contains(v)) {
                *field = value.into()
            }
        }
        lab.saved = lab.preferences();
        lab.dir = Some(dir);
        lab
    }
    fn preferences(&self) -> Value {
        json!({"version":1,"open":self.open,"model":self.selected,"prompt":self.prompt.text,
            "mode":self.mode,"strength":self.strength,"voice":self.voice,"budget":self.budget})
    }
    fn clear(&mut self) {
        self.result.clear();
        self.audio.clear();
        self.context = Value::Null;
    }
    pub(super) fn save_changes(&mut self) -> bool {
        if self.dir.is_none() || self.failed {
            return false;
        }
        if self.saved["open"] == self.open
            && self.saved["model"] == self.selected
            && self.saved["prompt"] == self.prompt.text
            && self.saved["mode"] == self.mode
            && self.saved["strength"] == self.strength
            && self.saved["voice"] == self.voice
            && self.saved["budget"] == self.budget
        {
            return false;
        }
        let current = self.preferences();
        for key in ["model", "mode", "prompt", "strength", "voice", "budget"] {
            if self.saved[key] != current[key] {
                self.clear();
                break;
            }
        }
        let file = self.dir.as_ref().unwrap().join("preferences.json");
        if write(&file, &current).is_ok() {
            self.saved = current
        } else {
            self.failed = true
        }
        true
    }
    fn chosen(&self) -> Option<&Entry> {
        self.items.iter().find(|e| e.id == self.selected)
    }
    fn request(&self, play: bool) -> Option<Value> {
        let e = self.chosen()?;
        let q = self.query.text.trim();
        if !e.ready
            || self.job.is_some()
            || self.failed
            || (play && (!e.voice || self.audio.is_empty()))
        {
            return None;
        }
        if !play
            && (q.is_empty()
                || q.chars().any(char::is_control)
                || q.chars().count() > if e.voice { 200 } else { 320 })
        {
            return None;
        }
        let mut data = self.preferences();
        if e.voice || self.mode == "adaptive" {
            data["prompt"] = json!("")
        }
        if data["prompt"].as_str()?.chars().count() > 280 {
            return None;
        }
        data["text"] = json!(if play { "" } else { q });
        data["context"] = self.context.clone();
        data["play"] = json!(if play { &self.audio } else { "" });
        Some(data)
    }
}
const FAIL: &str =
    "Preview stopped. Check local files, close any active calls and free GPU memory.";
fn run(dir: &Path, data: Value) -> Result<Value, String> {
    let exe = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or(FAIL)?
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.current_dir(dir).env_clear();
    for key in [
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "LOCALAPPDATA",
        "APPDATA",
        "PATH",
        "PATHEXT",
        "PSMODULEPATH",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMDATA",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "SYSTEMDRIVE",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "USERNAME",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    let mut child = cmd
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(dir.join("preview.ps1"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAIL)?;
    let sent = child
        .stdin
        .take()
        .ok_or(FAIL)?
        .write_all(data.to_string().as_bytes());
    let output = child.wait_with_output().map_err(|_| FAIL)?;
    if sent.is_err() || !output.status.success() || output.stdout.len() > 65536 {
        return Err(FAIL.into());
    }
    let result: Value = serde_json::from_slice(&output.stdout).map_err(|_| FAIL)?;
    if result["message"].as_str().is_none() {
        return Err(FAIL.into());
    }
    Ok(result)
}
fn launch(s: &mut State, play: bool) {
    if s.brain_ui.dev || s.joined || !discord_bot::interactive() {
        return;
    }
    let lab = &mut s.lab;
    lab.save_changes();
    let (Some(dir), Some(data)) = (lab.dir.clone(), lab.request(play)) else {
        return;
    };
    lab.result.clear();
    if !play {
        lab.audio.clear()
    }
    lab.job = Some(std::thread::spawn(move || run(&dir, data)));
}
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let l = &mut s.lab;
    let changed = l.save_changes();
    if let Some(job) = &l.job {
        if !job.is_finished() {
            tx.wake_after(std::time::Duration::from_millis(150));
            return changed;
        }
        match l
            .job
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err(FAIL.into()))
        {
            Ok(v) => {
                l.result = v["message"].as_str().unwrap_or(FAIL).to_string();
                if let Some(audio) = v["audio"].as_str() {
                    l.audio = audio.into()
                }
                if !v["context"].is_null() {
                    l.context = v["context"].clone()
                }
            }
            Err(e) => l.result = e,
        }
        return true;
    }
    changed
}

fn note(msg: impl Into<String>) -> El {
    text(msg.into())
        .font(type_::LABEL)
        .color(muted())
        .w_full()
        .max_lines(6)
}
fn warn(msg: &str) -> El {
    text(msg.to_owned())
        .font(type_::LABEL)
        .color(oklch(0.76, 0.17, 25.))
        .w_full()
        .max_lines(4)
}
fn option(
    s: &State,
    key: &str,
    label: &str,
    selected: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    if selected {
        return el()
            .h(28.)
            .px(10.)
            .center()
            .radius(7.)
            .key(key)
            .fill(ink())
            .child(text(format!("✓ {label}")).font(type_::LABEL).color(base()));
    }
    model_action_button(s, key, label, s.lab.job.is_none(), action)
}
fn options(
    s: &State,
    key: &'static str,
    caption: &str,
    selected: &str,
    pairs: &[(&'static str, &str)],
) -> El {
    let mut group = row()
        .w_full()
        .gap(6.)
        .flex_wrap()
        .center()
        .child(text(caption.to_owned()).font(type_::LABEL).color(muted()));
    for &(id, label) in pairs {
        group = group.child(option(
            s,
            &format!("lab-{key}-{id}"),
            label,
            id == selected,
            move |st| {
                let l = &mut st.lab;
                match key {
                    "mode" => l.mode = id.into(),
                    "voice" => l.voice = id.into(),
                    "budget" => l.budget = id.into(),
                    _ => l.strength = id.into(),
                }
                l.save_changes();
            },
        ))
    }
    group
}
fn field(value: &TextEdit, key: &str, title: &str, prompt: bool) -> El {
    col().w_full().gap(4.).child(note(title)).child(
        el().w_full()
            .h(40.)
            .padding(8.)
            .radius(8.)
            .fill(base())
            .border(1., line())
            .child(
                text_input(value, type_::BODY)
                    .single_line()
                    .key(key)
                    .label(title.to_owned())
                    .color(ink())
                    .w_full()
                    .on_edit(move |st: &mut State| {
                        if prompt {
                            &mut st.lab.prompt
                        } else {
                            &mut st.lab.query
                        }
                    }),
            ),
    )
}
fn panel_body(s: &State) -> El {
    let l = &s.lab;
    let busy = l.job.is_some();
    let mut body=col().w_full().gap(12.)
        .child(el().w_full().padding(10.).radius(8.).fill(oklcha(0.60,0.18,26.,0.12)).border(1.,oklcha(0.74,0.17,25.,0.5))
            .child(warn("Warning · Experimental models · Not optimized yet. Quality, speed and memory use may vary.")));
    if l.failed {
        body = body.child(warn(
            "Settings unavailable. Check preferences.json and folder access, then reopen Studio.",
        ))
    }
    for voice in [false, true] {
        let kind = if voice {
            Field::Voice
        } else {
            Field::Conversation
        };
        let mut group = row()
            .w_full()
            .center()
            .flex_wrap()
            .gap(6.)
            .child(icon(kind.glyph(""), 16.).color(muted()))
            .child(text(kind.label()).font(type_::LABEL).color(muted()));
        for e in l.items.iter().filter(|e| e.voice == voice) {
            let id = e.id.clone();
            group = group.child(option(
                s,
                &format!("lab-select-{id}"),
                &e.name,
                l.selected == id,
                move |st| {
                    if st.lab.job.is_none() {
                        st.lab.selected = id.clone();
                        st.lab.query = TextEdit::new("");
                        st.lab.save_changes();
                    }
                },
            ));
        }
        if l.items.iter().any(|e| e.voice == voice) {
            body = body.child(group)
        }
    }
    let Some(e) = l.chosen() else {
        return body.child(warn("Saved model unavailable. Select another local build."));
    };
    body = body.child(note(format!(
        "{} · {} · {}",
        e.name,
        if e.ready {
            "Local preview"
        } else {
            "Incomplete"
        },
        e.detail
    )));
    if !e.ready {
        return body.child(warn(
            "Preview unavailable. This build still needs local files or a compatible worker.",
        ));
    }
    if busy {
        return body.child(note(
            "Running locally… Cold starts can take a minute. Keep Studio open.",
        ));
    }
    if e.voice {
        if e.reference {
            body = body.child(options(s, "voice", "Reference", &l.voice, &[("1", "Voice 1"), ("2", "Voice 2")]));
        }
        if e.budget {
            body = body.child(options(s, "budget", "GPU budget", &l.budget, &[("4", "4 GiB"), ("6", "6 GiB"), ("8", "8 GiB")]));
        }
        body = body.child(note("Short samples only. The worker keeps the sample and input in the local lab. Memory estimates exclude other apps."));
    } else {
        body = body
            .child(options(
                s,
                "mode",
                "Personality",
                &l.mode,
                &[
                    ("manual", "Manual"),
                    ("adaptive", "Adaptive"),
                    ("hybrid", "Hybrid"),
                ],
            ))
            .child(options(
                s,
                "strength",
                "Adapter strength",
                &l.strength,
                &[("0", "Off"), ("0.3", "30%"), ("1", "100%")],
            ));
        if l.mode != "adaptive" {
            body = body.child(field(
                &l.prompt,
                "lab-prompt",
                "Persona prompt · optional, up to 280 characters",
                true,
            ))
        }
        if l.mode != "manual" {
            body = body.child(note(if l.mode == "adaptive" {
                "Mirrors recent phrasing and remembers style requests during this session."
            } else {
                "Combines your prompt with session style requests."
            }))
        }
    }
    body = body.child(field(
        &l.query,
        "lab-query",
        if e.voice {
            "Preview text · one short sentence"
        } else {
            "Message · local conversation only"
        },
        false,
    ));
    let mut actions = row()
        .w_full()
        .gap(8.)
        .flex_wrap()
        .center()
        .child(model_action_button(
            s,
            "lab-run",
            if e.voice {
                "Generate sample"
            } else {
                "Send message"
            },
            !s.joined && l.request(false).is_some(),
            |st| launch(st, false),
        ));
    if e.voice && !l.audio.is_empty() {
        actions = actions.child(model_action_button(
            s,
            "lab-play",
            "Play sample",
            !s.joined,
            |st| launch(st, true),
        ))
    }
    actions = actions.child(model_action_button(
        s,
        "lab-clear",
        "Clear session",
        true,
        |st| {
            st.lab.clear();
            st.lab.query = TextEdit::new("")
        },
    ));
    body = body.child(actions);
    if s.joined {
        body = body.child(note("Leave the call to preview local experiments."))
    } else if !l.query.text.trim().is_empty() && l.request(false).is_none() && !l.failed {
        body = body.child(warn("Use a shorter, single-line message or prompt."))
    }
    if !l.result.is_empty() {
        body = body.child(
            text(l.result.clone())
                .font(type_::BODY)
                .color(ink())
                .w_full()
                .max_lines(14),
        )
    }
    body.child(note(
        "Settings save on this PC. Live calls and Brain keep their existing models.",
    ))
}
pub(super) fn models(s: &State, columns: usize) -> El {
    let mut page = col().w_full().gap(18.).child(page_title(
        Tab::Models,
        "Browse, download and select models for each part of the voice pipeline.",
    ));
    if !s.lab.items.is_empty() {
        let mut tab = row().w_full().center().gap(8.).flex_wrap();
        for (key, title, show) in [
            ("lab-library", "Library", false),
            ("lab-open", "Kiku Lab", true),
        ] {
            tab = tab.child(option(s, key, title, s.lab.open == show, move |st| {
                st.lab.open = show;
                st.lab.save_changes();
            }));
        }
        if !s.lab.open {
            tab = tab.child(
                text("Not optimized yet")
                    .font(type_::LABEL)
                    .color(oklch(0.76, 0.17, 25.)),
            )
        }
        page = page.child(tab);
        if s.lab.open {
            return page.child(card(s, "Kiku Lab  /  Local previews", panel_body(s)));
        }
    }
    page.child(recommendations_section(s))
        .child(models_card(s, columns))
}
pub(super) fn preview(s: &mut State, voice: bool) {
    s.tab = Tab::Models;
    s.lab = Lab::default();
    s.lab.open = true;
    s.lab.items = catalog(
        &json!({"models":[
            {"id":"muse","name":"Kiku Muse","kind":"conversation","detail":"Conversation adapter · Built with Fish Audio","ready":true},
            {"id":"context","name":"Kiku Muse Context","kind":"conversation","detail":"Follow-up training","ready":true},
            {"id":"echo","name":"Kiku Echo Tiny","kind":"voice","detail":"40 layers · Built with Fish Audio","ready":true},
            {"id":"small","name":"Kiku Echo Small","kind":"voice","detail":"40 layers","ready":true}
        ]}),
        true,
    );
    s.lab.selected = if voice { "echo" } else { "muse" }.into();
    s.lab.query = TextEdit::new(if voice {
        "Welcome back."
    } else {
        "How does a rainbow form?"
    });
    s.lab.prompt = TextEdit::new("Explain ideas with simple examples.");
}

#[cfg(test)]
mod tests {
    use super::*;
    fn directory() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kiku-lab-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        write(
            &path.join("catalog.json"),
            &json!({"models":[
                {"id":"a","name":"Kiku First","kind":"conversation","ready":true},
                {"id":"b","name":"Kiku Second","kind":"voice","ready":true},
                {"id":"c","name":"Kiku Early","kind":"voice","ready":false},
                {"id":"c","name":"Kiku Repeat","kind":"conversation","ready":true},
                {"id":"d","name":"Unbranded","kind":"conversation","ready":true},
                {"id":"../x","name":"Kiku Unsafe","kind":"voice","ready":true}
            ]}),
        )
        .unwrap();
        fs::write(path.join("preview.ps1"), "").unwrap();
        path
    }
    #[test]
    fn restart_restores_lab_choices_without_messages_or_live_settings() {
        let dir = directory();
        let mut lab = Lab::from_dir(dir.clone());
        assert_eq!(lab.items.len(), 3);
        assert!(lab.job.is_none());
        lab.selected = "b".into();
        lab.mode = "hybrid".into();
        lab.budget = "4".into();
        lab.strength = "0.3".into();
        lab.voice = "2".into();
        lab.open = true;
        lab.prompt = TextEdit::new("Kurze Sätze, bitte.");
        lab.query = TextEdit::new("Never persist this message");
        lab.context = json!({"history":[["private","answer"]]});
        lab.result = "private answer".into();
        assert!(lab.save_changes());
        assert!(!lab.save_changes());
        let again = Lab::from_dir(dir.clone());
        assert_eq!(again.preferences(), lab.preferences());
        assert!(
            again.query.text.is_empty()
                && again.context.is_null()
                && again.result.is_empty()
                && again.job.is_none()
        );
        assert!(
            !fs::read_to_string(dir.join("preferences.json"))
                .unwrap()
                .contains("private")
        );
        assert_eq!(lab.request(false).unwrap()["prompt"], "");
        lab.selected = "a".into();
        assert!(lab.save_changes());
        assert_eq!(lab.request(false).unwrap()["prompt"], "Kurze Sätze, bitte.");
        lab.mode = "adaptive".into();
        assert_eq!(lab.request(false).unwrap()["prompt"], "");
        lab.selected = "c".into();
        assert!(lab.request(false).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn unavailable_runner_or_broken_preferences_never_activate_a_replacement() {
        let dir = directory();
        fs::remove_file(dir.join("preview.ps1")).unwrap();
        let lab = Lab::from_dir(dir.clone());
        assert!(lab.items.iter().all(|e| !e.ready));
        let path = dir.join("preferences.json");
        write(&path, &json!({"version":1,"model":"removed"})).unwrap();
        let other = Lab::from_dir(dir.clone());
        assert!(other.chosen().is_none());
        fs::write(&path, "broken").unwrap();
        let mut other = Lab::from_dir(dir.clone());
        other.open = true;
        assert!(other.failed && !other.save_changes());
        assert_eq!(fs::read_to_string(path).unwrap(), "broken");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn previews_are_separate_and_reachable_at_both_widths() {
        for width in [340., 840.] {
            for voice in [false, true] {
                let mut s = State::default();
                preview(&mut s, voice);
                let mut rt = rune::Runtime::new(
                    s,
                    |s: &State, _: &mut Cx<State>| panel_body(s),
                    (width, 1200.),
                    rune::Env::new(true, 1.0),
                );
                rt.frame(0.);
                for key in [
                    "lab-select-muse",
                    "lab-select-echo",
                    "lab-query",
                    "lab-run",
                    "lab-clear",
                ] {
                    let r = rt.presented(key).unwrap().0;
                    assert!(r[0] >= -0.1 && r[0] + r[2] <= width + 0.1, "{key} {r:?}");
                }
                assert_eq!(rt.presented("lab-prompt").is_some(), !voice);
                assert_eq!(rt.presented("lab-budget-6").is_some(), voice);
            }
        }
    }
    #[cfg(windows)]
    #[test]
    fn fixed_runner_receives_only_json_input_and_preserves_unicode() {
        let dir = directory();
        fs::write(
            dir.join("preview.ps1"),
            r#"[Console]::InputEncoding=[Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$data=[Console]::In.ReadToEnd()|ConvertFrom-Json
[Console]::WriteLine((@{message=$data.text}|ConvertTo-Json -Compress))"#,
        )
        .unwrap();
        let msg = "Grüße \" & $env:USERNAME";
        assert_eq!(run(&dir, json!({"text":msg})).unwrap()["message"], msg);
        fs::remove_dir_all(dir).unwrap();
    }
}
