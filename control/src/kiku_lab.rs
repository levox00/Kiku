//! Optional personal research builds. Only an interactive, local Studio can start a preview.
mod references;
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
    calls: bool,
    shared: Vec<String>,
    ready: bool,
    budget: bool,
    presets: Vec<(String, String)>,
    imports: bool,
    family: String,
    format: String,
    weights: u64,
    own: Option<u64>,
    stats: Value,
    budgets: Value,
}
fn short(v: &Value, fallback: &str) -> String {
    v.as_str()
        .filter(|s| {
            !s.trim().is_empty() && s.chars().count() <= 36 && !s.chars().any(char::is_control)
        })
        .unwrap_or(fallback)
        .into()
}
fn presets(row: &Value) -> Vec<(String, String)> {
    if row["kind"] != "voice" || row["reference"] == false {
        return vec![];
    }
    if row.get("presets").is_none() {
        return vec![
            ("1".into(), "Voice 1".into()),
            ("2".into(), "Voice 2".into()),
        ];
    }
    let mut list = Vec::new();
    if let Some(items) = row["presets"].as_array() {
        for p in items.iter().take(12) {
            let id = short(&p["id"], "");
            let label = short(&p["name"], "");
            if !id.is_empty()
                && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                && !label.is_empty()
                && !list.iter().any(|(i, l)| i == &id || l == &label)
            {
                list.push((id, label))
            }
        }
    }
    list
}
impl Entry {
    fn supports(&self, id: &str) -> bool {
        self.presets.iter().any(|(k, _)| k == id)
    }
    fn preset_name(&self, id: &str) -> &str {
        self.presets
            .iter()
            .find(|(k, _)| k == id)
            .or_else(|| self.presets.first())
            .map_or("", |(_, name)| name.as_str())
    }
    fn group(&self) -> &str {
        if self.ready { &self.family } else { "Archive" }
    }
    fn measurements(&self, budget: &str) -> &Value {
        let matching = &self.budgets[budget];
        if self.budget && matching.is_object() {
            matching
        } else {
            &self.stats
        }
    }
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
            shared: ["dialog","brain"].into_iter().filter(|role| row["calls"]==true &&
                row["sharedRoles"].as_array().is_some_and(|roles| roles.iter().any(|r| r==role)))
                .map(str::to_string).collect(),
            calls: kind == "voice" && row["calls"] == true,
            budget: row["budget"] != false,
            imports: kind == "voice"
                && runner
                && row["ready"] == true
                && row["customReference"] == true
                && row["reference"] != false
                && !presets(row).is_empty(),
            presets: presets(row),
            family: short(
                &row["family"],
                if kind == "voice" {
                    "Voice"
                } else {
                    "Conversation"
                },
            ),
            format: short(
                &row["format"],
                if kind == "voice" {
                    "Voice"
                } else {
                    "Conversation"
                },
            ),
            weights: row["weightBytes"].as_u64().unwrap_or_default(),
            own: row["ownBytes"].as_u64(),
            stats: row["stats"].clone(),
            budgets: row["budgets"].clone(),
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
    pub(super) open: bool,
    selected: String,
    mode: String,
    prompt: TextEdit,
    query: TextEdit,
    strength: String,
    voice: String,
    budget: String,
    picks: std::collections::BTreeMap<String, (String, String)>,
    editing: bool,
    pub(super) voices: bool,
    filter: String,
    saved: Value,
    failed: bool,
    result: String,
    context: Value,
    audio: String,
    job: Option<JoinHandle<Result<Value, String>>>,
    recording: Option<references::Draft>,
    confirm_remove: bool,
    ref_job: Option<&'static str>,
    ref_notice: String,
    use_after_save: bool,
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
            picks: Default::default(),
            editing: false,
            voices: false,
            filter: String::new(),
            saved: Value::Null,
            failed: false,
            result: String::new(),
            context: Value::Null,
            audio: String::new(),
            job: None,
            recording: None,
            confirm_remove: false,
            ref_job: None,
            ref_notice: String::new(),
            use_after_save: false,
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
        if !dir.join("call.py").is_file() {
            for entry in &mut lab.items {
                entry.calls = false;
            }
        }
        references::refresh(&mut lab.items, &dir);
        let Some(first) = lab.items.first() else {
            return lab;
        };
        let path = dir.join("preferences.json");
        let prefs = read(&path);
        lab.failed = path.exists() && !prefs.as_ref().is_ok_and(|p| p["version"] == 1);
        let prefs = prefs.unwrap_or(Value::Null);
        lab.open = prefs["open"] == true;
        lab.voices = prefs["voices"] == true && lab.has_presets();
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
        for e in &lab.items {
            let old = &prefs["profiles"][&e.id];
            let voice = old[0]
                .as_str()
                .filter(|v| e.supports(v))
                .unwrap_or(&lab.voice);
            let budget = old[1]
                .as_str()
                .filter(|v| matches!(*v, "4" | "6" | "8"))
                .unwrap_or(&lab.budget);
            if e.voice && e.ready {
                let key = if e.supports(voice) {
                    voice
                } else {
                    e.presets.first().map_or("1", |(id, _)| id)
                };
                lab.picks.insert(e.id.clone(), (key.into(), budget.into()));
            }
        }
        lab.restore_profile();
        lab.saved = lab.preferences();
        lab.dir = Some(dir);
        lab
    }
    pub(super) fn installed(&self) -> bool {
        !self.items.is_empty()
    }
    pub(super) fn has_presets(&self) -> bool {
        self.items.iter().any(in_voice_library)
    }
    pub(super) fn show_tab(&mut self, voices: bool, lab: bool) {
        if voices {
            self.voices = lab && self.has_presets()
        } else {
            self.open = lab && self.installed()
        }
        self.editing = false;
        if self.job.is_none() {
            self.recording = None;
            self.confirm_remove = false;
        }
        self.save_changes();
    }
    fn restore_profile(&mut self) {
        if let Some((voice, budget)) = self.picks.get(&self.selected) {
            self.voice.clone_from(voice);
            self.budget.clone_from(budget);
        } else if let Some(e) = self.chosen() {
            self.voice = e
                .presets
                .first()
                .map_or_else(|| "1".into(), |(id, _)| id.clone());
            self.budget = "6".into();
        }
    }
    fn edit(&mut self, id: &str) {
        if self.job.is_some() || !self.items.iter().any(|e| e.id == id) {
            return;
        }
        if self.selected != id {
            self.recording = None;
            self.confirm_remove = false;
            self.ref_notice.clear();
            self.selected = id.to_owned();
            self.restore_profile();
            self.clear();
            self.query = TextEdit::new("");
        }
        self.editing = true;
        self.save_changes();
    }
    fn preferences(&self) -> Value {
        json!({"version":1,"open":self.open,"voices":self.voices,"model":self.selected,"prompt":self.prompt.text,
            "profiles":self.picks,"mode":self.mode,"strength":self.strength,"voice":self.voice,"budget":self.budget})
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
            && self.saved["voices"] == self.voices
            && self.saved["model"] == self.selected
            && self.saved["prompt"] == self.prompt.text
            && self.saved["mode"] == self.mode
            && self.saved["strength"] == self.strength
            && self.saved["voice"] == self.voice
            && self.saved["budget"] == self.budget
        {
            return false;
        }
        if self.chosen().is_some_and(|e| e.ready && e.voice) {
            self.picks.insert(
                self.selected.clone(),
                (self.voice.clone(), self.budget.clone()),
            );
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
            || self.recording.is_some()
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
        if !e.presets.is_empty() && !e.supports(&self.voice) {
            return None;
        }
        let mut data = self.preferences();
        data.as_object_mut()?.remove("profiles");
        if e.presets.is_empty() {
            data["voice"] = json!("1")
        }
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
        let result = l
            .job
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err(FAIL.into()));
        if let Some(op) = l.ref_job.take() {
            let apply = std::mem::take(&mut l.use_after_save);
            references::finish(l, op, result);
            if l.recording.is_none() && matches!(op, "import-reference" | "edit-reference") {
                if apply {
                    if let Some(data) = call_selection(l) {
                        update_tts(s, data);
                    }
                } else if op == "edit-reference" {
                    refresh_tts(s);
                    refresh_models(s);
                }
            }
            return true;
        }
        match result {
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
            .child(text(label.to_owned()).font(type_::LABEL).color(base()));
    }
    model_action_button(s, key, label, s.lab.job.is_none(), action)
}
fn options(
    s: &State,
    key: &'static str,
    caption: &str,
    selected: &str,
    pairs: &[(&str, &str)],
) -> El {
    let mut group = row()
        .w_full()
        .gap(6.)
        .flex_wrap()
        .center()
        .child(text(caption.to_owned()).font(type_::LABEL).color(muted()));
    for &(id, label) in pairs {
        let id = id.to_owned();
        group = group.child(option(
            s,
            &format!("lab-{key}-{id}"),
            label,
            id == selected,
            move |st| {
                let l = &mut st.lab;
                match key {
                    "mode" => l.mode = id.clone(),
                    "voice" => {
                        if l.recording.is_some() {return;}
                        l.voice = id.clone();
                        l.confirm_remove = false;
                        l.ref_notice.clear();
                    }
                    "budget" => l.budget = id.clone(),
                    _ => l.strength = id.clone(),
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
fn number(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && *x > 0. && *x < 1e8)
}
fn memory(v: &Value) -> String {
    match (number(&v[0]), number(&v[1])) {
        (Some(a), Some(b)) if b >= a => {
            let (lo, hi) = (format!("{a:.2}"), format!("{b:.2}"));
            if lo == hi {
                format!("{lo} GiB")
            } else {
                format!("{lo}–{hi} GiB")
            }
        }
        _ => "—".into(),
    }
}
fn disk(bytes: u64) -> String {
    if bytes == 0 {
        "—".into()
    } else if bytes < 10_000_000 {
        format!("{:.2} MB", bytes as f64 / 1e6)
    } else {
        format!("{:.2} GB", bytes as f64 / 1e9)
    }
}
fn time(v: &Value) -> String {
    number(v).map_or_else(
        || "—".into(),
        |x| {
            if x >= 1000. {
                format!("{:.2} s", x / 1000.)
            } else {
                format!("{x:.0} ms")
            }
        },
    )
}
fn line_item(key: &'static str, value: String) -> El {
    row()
        .w_full()
        .gap(4.)
        .center_y()
        .child(text(key).font(type_::LABEL).color(muted()))
        .child(el().grow(1.).min_w(0.))
        .child(
            text(value)
                .font(rune::TextStyle::new(12., 590.))
                .color(ink())
                .min_w(0.)
                .max_lines(1)
                .truncate(),
        )
}
fn stats(e: &Entry, v: &Value) -> El {
    let mut list = col()
        .w_full()
        .gap(5.)
        .child(line_item(
            "Package",
            match e.own {
                Some(0) => "Shared".into(),
                Some(n) if n <= e.weights => disk(n),
                _ => disk(e.weights),
            },
        ))
        .child(line_item("With base", disk(e.weights)))
        .child(line_item("VRAM", memory(&v["vram"])))
        .child(line_item("RAM", memory(&v["ram"])))
        .child(el().w_full().h(1.).fill(line()))
        .child(line_item("TTFT", time(&v["ttft"])));
    if e.voice {
        list = list
            .child(line_item("First audio", time(&v["pcm"])))
            .child(line_item(
                "RTF",
                number(&v["rtf"]).map_or_else(|| "—".into(), |x| format!("{x:.2}")),
            ))
    } else if let Some(reads) = number(&v["reads"]) {
        list = list.child(line_item(
            "Logical reads",
            format!("{:.2} GiB", reads / 1024.),
        ))
    }
    list
}
fn origin(v: &Value) -> String {
    let count = v["count"].as_u64().unwrap_or_default();
    if count == 0 {
        return "No benchmark yet".into();
    }
    let device = short(&v["device"], "Local");
    let method = if v["estimated"] == false {
        "Measured"
    } else {
        "Estimate"
    };
    format!("{method} · {device} · n={count}")
}
fn tile(s: &State, e: &Entry) -> El {
    let l = &s.lab;
    let fixed = e.id == "kiku-echo-studio" && e.ready && e.presets.is_empty();
    let selected = if fixed {
        s.tts_view["model"] == "drama-3"
    } else if e.calls {
        s.tts_view["model"] == "kiku-lab" && s.tts_view["lab"]["model"] == e.id
    } else {
        false // Opening a preview does not assign a model to a call.
    };
    let accent = if selected { s.tint.accent() } else { muted() };
    let id = e.id.clone();
    let mut header = row()
        .w_full()
        .gap(7.)
        .center_y()
        .child(
            icon(
                if e.voice {
                    &ICON_VOICE
                } else {
                    Field::Conversation.glyph("")
                },
                17.,
            )
            .color(accent),
        )
        .child(
            text(e.name.clone())
                .font(rune::TextStyle::new(14., 630.))
                .color(ink())
                .grow(1.)
                .min_w(0.)
                .max_lines(2)
                .truncate(),
        );
    if selected {
        header = header.child(model_selection::marker(s, "lab", &id, &e.name));
    }
    let tag = if !e.ready {
        "Archived".into()
    } else if !e.presets.is_empty() {
        let v = l.picks.get(&id).map_or("1", |(v, _)| v.as_str());
        e.preset_name(v).to_owned()
    } else if e.voice {
        "Fixed voice".into()
    } else {
        "Conversation".into()
    };
    let title = if !e.ready {
        "Details"
    } else if !e.presets.is_empty() {
        "Voice presets"
    } else if e.voice {
        "Preview voice"
    } else {
        "Preview chat"
    };
    let mut body = col()
        .w_full()
        .padding(13.)
        .gap(9.)
        .radius(11.)
        .fill(panel())
        .border(1., line())
        .child(header)
        .child(
            text(format!("{}  /  {tag}", e.format))
                .font(type_::LABEL)
                .color(muted())
                .w_full()
                .max_lines(2),
        );
    let active = s.tts_view["model"]=="kiku-lab" && s.tts_view["lab"]["model"]==e.id;
    let roles=|role:&str| if active {
        s.tts_view["sharedLabRoles"].as_array().is_some_and(|list|list.iter().any(|r|r==role))
    } else {e.shared.iter().any(|r|r==role)};
    let label=if !e.voice {"Conversation only"} else {match (roles("dialog"),roles("brain")){
        (true,true)=>"Voice + Conversation + Brain",
        (true,false)=>"Voice + Conversation",
        (false,true)=>"Voice + Brain",
        _=>"Voice only · Separate Conversation model",
    }};
    let routing=&s.tts_view["labRouting"];
    let caption=if active && routing["dialog"]=="pending" {
        "Conversation · Check on load".to_owned()
    } else if active && routing["dialog"]=="fallback" {
        "Conversation · Dedicated fallback".to_owned()
    } else if active && routing["dialog"]=="external" {
        "Conversation · External endpoint".to_owned()
    } else if !active && e.voice && !e.shared.is_empty() {
        format!("Check on load · {label}")
    } else { format!("Backbone · {label}") };
    body=body.child(note(caption));
    if e.ready || e.stats.is_object() {
        body = body.child(stats(e, &e.stats)).child(note(origin(&e.stats)))
    } else {
        body = body
            .child(line_item("Weights", disk(e.weights)))
            .child(note(e.detail.clone()))
    }
    let mut actions = row().w_full().gap(6.).flex_wrap().center_y();
    if fixed {
        let available = s.tts_view["models"].as_array().is_some_and(|rows|
            rows.iter().any(|r| r["id"] == "drama-3" && r["available"] == true));
        actions = actions.child(model_action_button(
            s, "lab-use-studio", if selected {"Active"} else {"Use"},
            !selected && available && l.job.is_none() && s.tts_save.is_none(),
            |st| update_tts(st, json!({"action":"model","id":"drama-3"})),
        ));
    } else if e.calls && e.ready {
        let target = id.clone();
        let same = selected && l.picks.get(&id).is_some_and(|(voice,budget)|
            s.tts_view["lab"]["voice"] == *voice &&
            (!e.budget || s.tts_view["lab"]["budget"] == *budget));
        actions = actions.child(model_action_button(
            s, &format!("lab-use-{id}"), if same {"Active"} else {"Use"},
            !same && l.job.is_none() && !l.failed && s.tts_save.is_none() && l.recording.is_none(),
            move |st| {
                st.lab.edit(&target);
                st.lab.editing = false;
                if let Some(data) = call_selection(&st.lab) {
                    update_tts(st, data);
                }
            },
        ));
    }
    body = body.child(actions.child(model_action_button(
        s, &format!("lab-select-{id}"), title, l.job.is_none(), move |st| st.lab.edit(&id),
    )));
    model_selection::outline(s, body, selected, 11.)
}
// Each build has one home. Keep text experiments and the archive separate
// from voice models with editable presets.
fn in_voice_library(e: &Entry) -> bool {
    e.voice && e.ready && (!e.presets.is_empty() || e.id == "kiku-echo-studio")
}
fn groups(l: &Lab, voices: bool) -> Vec<(&str, usize)> {
    let mut groups = Vec::new();
    for e in l
        .items
        .iter()
        .filter(|e| in_voice_library(e)==voices)
    {
        let name = e.group();
        if let Some((_, count)) = groups.iter_mut().find(|(k, _)| *k == name) {
            *count += 1
        } else {
            groups.push((name, 1usize))
        }
    }
    groups.sort_by_key(|(name, _)| match *name {
        "Echo" => 0,
        "Wave" => 1,
        "Archive" => 3,
        _ => 2,
    });
    groups
}
fn gallery(s: &State, columns: usize, voices: bool) -> El {
    let l = &s.lab;
    let groups = groups(l, voices);
    let active = groups
        .iter()
        .find(|(name, _)| *name == l.filter)
        .or_else(|| groups.first())
        .map_or("", |(name, _)| *name);
    let mut tabs = row().w_full().gap(7.).center_y().flex_wrap();
    for (name, count) in groups {
        let group = name.to_owned();
        tabs = tabs.child(option(
            s,
            &format!("lab-filter-{name}"),
            &format!("{name}  {count}"),
            active == name,
            move |st| st.lab.filter.clone_from(&group),
        ));
    }
    let entries: Vec<_> = l
        .items
        .iter()
        .filter(|e| {
            e.group() == active && in_voice_library(e)==voices
        })
        .collect();
    let cols = columns.clamp(1, 3).min(entries.len().max(1));
    let mut grid = row().w_full().items_start().gap(10.);
    for i in 0..cols {
        let mut stack = col().min_w(0.).grow(1.).gap(10.);
        for e in entries.iter().skip(i).step_by(cols) {
            stack = stack.child(tile(s, e))
        }
        grid = grid.child(stack);
    }
    let mut area = col().w_full().gap(12.).child(tabs);
    if active == "Archive" {
        area = area.child(note("These builds are available for inspection only."))
    } else {
        area = area.child(note(
            "Shared weights count once on disk. VRAM and RAM show the range across runs.",
        ))
    }
    area.child(grid).child(note("Times are medians after loading. TTFT measures the first text or audio token. First audio measures the first PCM block. RTF below 1 means faster than real time. Estimates use related runs."))
}
fn call_selection(l: &Lab) -> Option<Value> {
    let entry = l.chosen()?;
    if !entry.ready || !entry.calls || !entry.supports(&l.voice) || l.failed
        || l.recording.is_some() || l.job.is_some() {
        return None;
    }
    Some(json!({"action":"lab","acknowledged":true,"model":entry.id,"voice":l.voice,
        "budget":if entry.budget {l.budget.as_str()} else {"6"}}))
}

fn active_reference(s: &State) -> bool {
    s.tts_view["model"] == "kiku-lab" && s.tts_view["lab"]["voice"] == s.lab.voice
}

fn panel_body(s: &State) -> El {
    let l = &s.lab;
    let mut body = col().w_full().gap(10.).key(if l.recording.is_some() {
        "lab-importing"
    } else {
        "lab-preview"
    });
    let Some(e) = l.chosen() else {
        return body.child(warn("Saved model unavailable. Choose a local build."));
    };
    body = body
        .child(
            text(e.name.clone())
                .font(rune::TextStyle::new(18., 640.))
                .color(ink())
                .w_full()
                .max_lines(2),
        )
        .child(note(e.detail.clone()));
    if !e.ready {
        return body.child(warn(
            "This archived build has no compatible preview worker.",
        ));
    }
    if l.job.is_some() {
        return body.child(note(match l.ref_job {
            Some("import-reference") => "Saving reference audio locally… Keep Studio open. This may take a minute.",
            Some("edit-reference") => "Saving reference changes…",
            Some("preview-clip") => "Playing the selected clip…",
            Some("play-reference") => "Playing the saved reference…",
            Some(_) => "Updating saved references…",
            None => "Running locally… Cold starts can take a minute. Keep Studio open.",
        }));
    }
    if e.voice {
        if l.recording.is_none() && !e.presets.is_empty() {
            let entries: Vec<_> = e
                .presets
                .iter()
                .filter(|(id, _)| !e.imports || !references::custom(id))
                .map(|(id, label)| (id.as_str(), label.as_str()))
                .collect();
            body = body.child(options(s, "voice", "Voice presets", &l.voice, &entries));
        }
        if e.imports {
            body = body.child(references::editor(s, e));
            if l.recording.is_some() {
                if s.joined {
                    body = body.child(note("Leave the call to save this reference."))
                }
                return body;
            }
        }
        if e.budget {
            body = body.child(options(
                s,
                "budget",
                "GPU budget",
                &l.budget,
                &[("4", "4 GiB"), ("6", "6 GiB"), ("8", "8 GiB")],
            ))
        }
        if e.calls {
            let selection = call_selection(l);
            let active = active_reference(s) && s.tts_view["lab"]["model"] == e.id
                && (!e.budget || s.tts_view["lab"]["budget"] == l.budget);
            body = body.child(warn("Experimental · May be slow, use substantial GPU memory or stop speaking. Applies to Discord and microphone Cascade calls."))
                .child(row().w_full().child(model_action_button(
                    s, "lab-use-in-calls", if active {"Active"} else {"Use"},
                    !active && selection.is_some() && s.tts_save.is_none(),
                    |st| {
                        if let Some(data) = call_selection(&st.lab) {
                            update_tts(st, data);
                        }
                    },
                )));
            if !s.tts_notice.is_empty() {
                body = body.child(note(s.tts_notice.clone()));
            }
            if active {
                body = body.child(note("Switch back by choosing another voice under Live voices."));
                if let Some(issue) = s.tts_view["configurationIssue"].as_str().filter(|v| !v.is_empty()) {
                    body = body.child(warn(issue));
                }
            }
        }
        body = body.child(note(
            "The local runner may keep your text and sample. Settings are saved for this model.",
        ));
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
    let data = e.measurements(&l.budget);
    let sample = if e.budget && e.budgets[&l.budget].is_object() {
        format!("{} GiB budget", l.budget)
    } else if e.budget {
        "All budgets".into()
    } else {
        "Profile".into()
    };
    let mut resources = col()
        .w_full()
        .padding(12.)
        .gap(8.)
        .radius(9.)
        .fill(panel())
        .child(note(format!("{sample} · {}", origin(data))))
        .child(stats(e, data));
    if let Some(own) = e.own.filter(|own| *own < e.weights) {
        resources = resources.child(note(if own == 0 {
            "Uses shared weights. No additional checkpoint.".into()
        } else {
            format!(
                "{} in this package. The total includes shared weights.",
                disk(own)
            )
        }));
    }
    body.child(resources.child(note("VRAM shows peak memory reserved by the worker. RAM shows sampled process memory. Other apps use additional memory. Logical reads can include cached data.")))
}
fn link_target<'a>(s: &'a State, voice: &str) -> Option<&'a Entry> {
    s.lab.items.iter().find(|e| {
        e.ready
            && e.voice
            && !e.presets.is_empty()
            && match voice {
                "drama-3" => e.id == "echo",
                "s2-pro" => e.id == "kiku-wave-pro",
                "kiku-lab" => s.tts_view["lab"]["model"] == e.id,
                _ => false,
            }
    })
}
pub(super) fn link(s: &State, voice: &str, from_models: bool) -> Option<El> {
    let e = link_target(s, voice)?;
    let id = e.id.clone();
    let group = e.group().to_owned();
    let label = if voice == "drama-3" {
        "Tiny lab presets"
    } else {
        "Lab presets"
    };
    Some(model_action_button(
        s,
        &format!("lab-link-{from_models}-{voice}"),
        label,
        s.lab.job.is_none(),
        move |st| {
            st.lab.filter.clone_from(&group);
            Destination::Voices(true).visit(st);
            st.lab.edit(&id);
        },
    ))
}

// Inspect compatible builds without selecting a voice or assuming a probe passed.
pub(super) fn shared_options(s:&State,role:&str) -> Option<El> {
    let mut choices=row().w_full().flex_wrap().gap(7.);
    let mut found=false;
    for entry in s.lab.items.iter().filter(|e|in_voice_library(e) && e.calls && e.shared.iter().any(|r|r==role)) {
        let id=entry.id.clone();
        let group=entry.group().to_owned();
        found=true;
        choices=choices.child(model_action_button(s,&format!("inspect-shared-{id}"),&entry.name,s.lab.job.is_none(),move |st|{
            st.lab.filter.clone_from(&group);
            Destination::Voices(true).visit(st);
            st.lab.edit(&id);
        }));
    }
    found.then(||col().w_full().gap(8.)
        .child(note("These Lab voices can share this task after a successful check on load. Open a voice to inspect it."))
        .child(choices))
}

fn lab_view(s: &State, columns: usize, voices: bool) -> El {
    let l = &s.lab;
    let editing = l.editing
        && l.chosen()
            .is_some_and(|e| in_voice_library(e)==voices);
    let mut body=col().w_full().gap(12.)
        .child(el().w_full().padding(10.).radius(8.).fill(oklcha(0.60,0.18,26.,0.12)).border(1.,oklcha(0.74,0.17,25.,0.5))
            .child(warn(if voices { "Experimental · Not optimized yet. Use selects the voice for Discord and microphone Cascade calls." } else { "Experimental · Text builds and archived models. Open Voices for call presets." })));
    if let Some(active) = s.tts_view["models"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == s.tts_view["model"]))
    {
        body = body.child(note(format!(
            "Live voice · {}",
            active["label"].as_str().unwrap_or("Unknown")
        )));
    }
    if s.tts_view["model"] == "kiku-lab" {
        body = body.child(voice_roles::note(s));
    }
    if !editing && !s.tts_notice.is_empty() {
        body = body.child(note(s.tts_notice.clone()));
    }
    if l.failed {
        body = body.child(warn(
            "Settings unavailable. Check preferences.json and folder access, then reopen Studio.",
        ))
    }
    if editing {
        body = body
            .child(row().w_full().child(model_action_button(
                s,
                "lab-back",
                if voices { "Back to voices" } else { "Back to models" },
                l.job.is_none(),
                |st| {
                    st.lab.editing = false;
                    st.lab.recording = None;
                    st.lab.confirm_remove = false;
                },
            )))
            .child(panel_body(s));
    } else {
        body = body.child(gallery(s, columns, voices));
    }
    body
}

pub(super) fn voices(s: &State, columns: usize) -> El {
    let mut page = col().w_full().gap(18.).child(page_title(
        Tab::Voices,
        "Choose a local voice or speech API and manage voice presets.",
    ));
    page = model_tasks::with_warnings(s, page);
    if s.lab.has_presets() {
        let mut tabs = row().w_full().gap(8.).flex_wrap().center_y();
        for (key, name, show) in [
            ("lab-live-voices", "Live voices", false),
            ("lab-voice-presets", "Lab voices", true),
        ] {
            tabs = tabs.child(option(s, key, name, s.lab.voices == show, move |st| {
                Destination::Voices(show).visit(st);
            }))
        }
        page = page.child(tabs);
        if s.lab.voices {
            return page.child(card(
                s,
                "Kiku Lab  /  Voice presets",
                lab_view(s, columns, true),
            ));
        }
    }
    if s.tts_view["model"]=="kiku-lab" && !s.tts_choose &&
        (s.tts_edit_model.is_empty() || s.tts_edit_model=="kiku-lab") {
        page=page.child(note("A Lab voice is selected. Choose a local voice or an API here to switch."));
    }
    page.child(tts_card(s))
}

pub(super) fn page_key(s: &State) -> String {
    if s.tab == Tab::Models {
        return format!("models-{}-{}", Destination::page(s,s.tab).label(), s.lab.open && s.lab.editing);
    }
    let open = s.tab == Tab::Voices && s.lab.voices;
    if open {
        format!("page-{}-lab-{}", s.tab.label(), s.lab.editing)
    } else {
        format!("page-{}", s.tab.label())
    }
}
pub(super) fn models(s: &State, columns: usize) -> El {
    use model_tasks::Task;
    let mut page = col().w_full().gap(16.).child(page_title(
        Tab::Models,
        if s.model_task == Some(Task::Overview) && !s.conversation.open {
            "Choose a task to see its models and change how Kiku handles it."
        } else { "" },
    ));
    let mut tab = row().w_full().center_y().gap(8.).flex_wrap();
    let builds=s.lab.items.iter().any(|e|!in_voice_library(e));
    let current=Destination::page(s,Tab::Models);
    for (key, dest) in [
        ("models-by-task", Destination::ModelTask(Task::Overview)),
        ("lab-library", Destination::Models(false)),
        ("conversation-tab", Destination::ApiModels(s.model_task.filter(|task| matches!(task,Task::Conversation|Task::Brain|Task::Tools)))),
        ("lab-open", Destination::Models(true)),
    ] {
        if dest == Destination::Models(true) && !builds {continue;}
        tab = tab.child(option(s, key, dest.label(), current == dest, move |st| dest.visit(st)));
    }
    tab=tab.child(el().grow(1.0));
    if current==Destination::ModelTask(Task::Overview) {
        tab=tab.child(navigation::link(s,"library-loaded-models",Destination::Tests(TestCenterView::LoadedModels)));
    } else if s.model_task.is_none() && !s.conversation.open {
        tab=tab.child(model_tasks::voice_links(s));
    }
    page=model_tasks::with_warnings(s,page.child(tab));
    if s.conversation.open {return page.child(conversation::panel_view(s));}
    if builds && s.lab.open {
        return page.child(card(s,"Kiku Lab  /  Models and archive",lab_view(s,columns,false)));
    }
    if let Some(task) = s.model_task {
        return page.child(model_tasks::body(s,task,columns));
    }
    page.child(recommendations_section(s))
        .child(models_card(s, columns))
}
pub(super) fn preview(s: &mut State, voice: bool) {
    s.tab = Tab::Voices;
    s.lab = Lab::default();
    s.lab.voices = true;
    s.lab.open = true;
    s.lab.editing = voice;
    let presets = json!([{"id":"1","name":"Warm · EN"},{"id":"2","name":"Warm · DE"},{"id":"3","name":"Lively · EN"},{"id":"4","name":"Male · EN"},{"id":"5","name":"Male · DE"},{"id":"6","name":"Bass · EN"}]);
    let mut rows = vec![];
    for (id, name, format, size, lo, hi, ram, ttft, pcm, rtf, count) in [
        (
            "echo",
            "Kiku Echo Tiny",
            "Mixed precision",
            47.87,
            3.60,
            7.72,
            [7.36, 11.59],
            287.,
            332.,
            0.885,
            116,
        ),
        (
            "small",
            "Kiku Echo Small",
            "NVFP4",
            49.63,
            3.60,
            7.72,
            [8.98, 13.06],
            302.,
            346.,
            0.883,
            102,
        ),
        (
            "kiku-echo-studio",
            "Kiku Echo Studio",
            "FP8 + BF16",
            41.47,
            5.84,
            5.84,
            [10.18, 10.18],
            975.,
            1078.,
            2.346,
            1,
        ),
    ] {
        rows.push(json!({"id":id,"name":name,"family":"Echo","kind":"voice","format":format,"detail":format!("{format} · 40 layers · Built with Fish Audio"),"ready":true,"reference":id!="kiku-echo-studio","budget":id!="kiku-echo-studio","presets":presets,"weightBytes":(size*1e9) as u64,
            "stats":{"count":count,"device":"RTX 5070","estimated":id=="kiku-echo-studio","ttft":ttft,"pcm":pcm,"rtf":rtf,"vram":[lo,hi],"ram":ram}}));
    }
    rows.push(json!({"id":"wave","name":"Kiku Wave Fast","family":"Wave","kind":"voice","ready":true,"presets":presets,"budget":false}));
    for (id, name) in [("muse", "Kiku Muse"), ("context", "Kiku Muse Context")] {
        rows.push(json!({"id":id,"name":name,"family":"Muse","kind":"conversation","detail":"Conversation adapter · Built with Fish Audio","ready":true}));
    }
    rows.push(json!({"id":"early","name":"Kiku Muse v4","kind":"conversation","ready":false}));
    for item in &mut rows {
        if item["id"] == "echo" {
            item["ownBytes"] = json!(6394466720u64);
            item["budgets"] = json!({"6":{"device":"RTX 5070","estimated":false,"count":35,"vram":[5.32,5.88],"ram":[9.06,11.59],"ttft":294.,"pcm":334.,"rtf":0.918}});
        } else if item["id"] == "small" {
            item["ownBytes"] = json!(8157584960u64)
        }
    }
    for item in &mut rows {
        if matches!(item["id"].as_str(), Some("echo" | "small" | "wave")) {
            item["customReference"] = json!(true);
        }
    }
    s.lab.items = catalog(&json!({"models":rows}), true);
    for entry in &mut s.lab.items {
        entry.calls = entry.voice && !entry.presets.is_empty();
    }
    s.tts_view = json!({"model":"amy","models":[{"id":"amy","label":"Amy"},{"id":"drama-3","label":"Kiku Echo Studio","available":true}]});
    if voice {
        s.tab = Tab::Voices;
        s.lab.voices = true;
        s.lab.voice = "ref-1234567890abcdef1234567890abcdef".to_owned();
        s.lab.items[0].presets.push((
            "ref-1234567890abcdef1234567890abcdef".into(),
            "Studio sample".into(),
        ));

    }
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
    fn calls_use_the_selected_voice_without_preview_data() {
        let mut s = State::default();
        preview(&mut s, true);
        s.joined = true;
        s.lab.query.text.clear();
        s.lab.voice = "2".into();
        assert_eq!(call_selection(&s.lab), Some(json!({
            "action":"lab","acknowledged":true,"model":"echo","voice":"2","budget":"6"
        })));
        s.tts_view = json!({"model":"kiku-lab","lab":{"model":"small","voice":"2"}});
        assert!(active_reference(&s));
        s.lab.voice = "unknown".into();
        assert!(call_selection(&s.lab).is_none());
        s.lab.voice = "2".into();
        s.lab.items.iter_mut().for_each(|entry| entry.calls = false);
        assert!(call_selection(&s.lab).is_none());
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
        lab.voices = true;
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
    fn cards_and_preset_controls_fit_at_both_widths() {
        for width in [260., 840.] {
            for voice in [false, true] {
                let mut s = State::default();
                preview(&mut s, voice);
                let mut rt = rune::Runtime::new(
                    s,
                    |s: &State, cx: &mut Cx<State>| {
                        lab_view(s, if cx.window_size().0 > 500. { 3 } else { 1 }, true)
                    },
                    (width, 1800.),
                    rune::Env::new(true, 1.0),
                );
                rt.frame(0.);
                let keys = if voice {
                    vec![
                        "lab-voice-6",
                        "lab-use-in-calls",
                        "lab-edit-ref",
                        "lab-remove-ref",
                        "lab-query",
                        "lab-run",
                        "lab-budget-6",
                        "lab-back",
                    ]
                } else {
                    vec![
                        "lab-filter-Echo",
                        "lab-filter-Wave",
                        "lab-use-echo",
                        "lab-select-echo",
                        "lab-select-small",
                        "lab-select-kiku-echo-studio",
                    ]
                };
                for key in keys {
                    let r = rt.presented(key).unwrap_or_else(|| panic!("{key}")).0;
                    assert!(r[0] >= -0.1 && r[0] + r[2] <= width + 0.1, "{key} {r:?}");
                }
            }
        }
    }
    #[test]
    fn lab_profiles_survive_navigation_and_restart() {
        let dir = directory();

        let doc = json!({"models":(["one","two"].map(|id|json!({"id":id,"name":format!("Kiku {id}"),"kind":"voice","ready":true,"presets":[{"id":"1","name":"Warm"},{"id":"6","name":"Bass"}]})))});
        write(&dir.join("catalog.json"), &doc).unwrap();
        let mut l = Lab::from_dir(dir.clone());
        l.voice = "6".into();
        l.budget = "4".into();
        assert!(l.save_changes());
        l.edit("two");
        assert_eq!(l.voice, "1");
        l.budget = "8".into();
        l.save_changes();
        let mut l = Lab::from_dir(dir.clone());
        l.edit("one");
        assert_eq!((&l.voice[..], &l.budget[..]), ("6", "4"));
        l.query = TextEdit::new("Hello");
        let req = l.request(false).unwrap();
        assert_eq!(req["voice"], "6");
        assert!(req.get("profiles").is_none());
        l.voice = "7".into();
        assert!(l.request(false).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn presets_obey_capabilities_and_estimates_are_explicit() {
        let mut s = State::default();
        preview(&mut s, true);
        assert!(link_target(&s, "drama-3").is_some());
        assert!(link_target(&s, "not-fish").is_none());
        assert_eq!(groups(&s.lab, true), vec![("Echo", 3), ("Wave", 1)]);
        assert!(groups(&s.lab,false).iter().all(|(name,_)| !matches!(*name,"Echo"|"Wave")));
        assert!(groups(&s.lab,false).iter().any(|(name,_)| *name=="Muse"));
        assert!(origin(&s.lab.items[2].stats).starts_with("Estimate"));
        assert_eq!(memory(&json!([3.6, 7.72])), "3.60–7.72 GiB");
        assert_eq!(memory(&json!([8, 3])), "—");
        assert_eq!(disk(3_200_000_000), "3.20 GB");
        assert!(presets(&json!({"kind":"voice","presets":[]})).is_empty());
        assert!(presets(&json!({"kind":"voice","reference":false})).is_empty());
        let echo = s.lab.chosen().unwrap();
        assert_eq!(echo.presets.len(), 7);
        assert_eq!(echo.measurements("6")["count"], 35);
        assert_eq!(echo.measurements("8")["count"], 116);
        assert!(s.lab.voices);
    }
    #[test]
    fn library_links_to_voice_cards_without_repeating_the_voice_catalog() {
        let mut s=State::default();
        preview(&mut s,false);
        seed_test_center(&mut s);
        s.lab.open=false;
        s.lab.voices=false;
        s.tab=Tab::Models;
        s.model_task=None;
        s.animations=false;
        let mut rt=rune::Runtime::new(s,view,(1180.,950.),rune::Env::new(true,1.));
        rt.frame(0.);
        assert!(rt.presented("cascade-demo-tts-0").is_none());
        assert!(rt.presented("cascade-demo-dialog-0").is_some());
        rt.click("lab-open");
        rt.frame(0.5);
        assert!(rt.presented("lab-filter-Muse").is_some());
        assert!(rt.presented("lab-filter-Echo").is_none());
        rt.click("library-lab-voices");
        rt.frame(1.);
        assert!(rt.state.tab==Tab::Voices && rt.state.lab.voices);
        assert!(rt.presented("lab-select-echo").is_some());
        assert!(rt.presented("lab-filter-Muse").is_none());
    }
    #[test]
    fn api_form_and_live_selection_survive_lab_history() {
        let mut s = State::default();
        preview(&mut s, false);
        s.lab.voices = false;
        seed_voice_api(&mut s);
        s.brain_ui.dev = true;
        s.animations = false;
        let mut rt = rune::Runtime::new(s, view, (1180., 950.), rune::Env::new(true, 1.));
        rt.use_clipboard(&rune::clipboard::memory());
        rt.frame(0.);
        for (i, key) in [
            "tts-edit-api-elevenlabs",
            "tts-api-voice",
            "tts-api-keys",
            "api-keys-voices",
            "lab-voice-presets",
            "history-back",
        ]
        .into_iter()
        .enumerate()
        {
            assert!(rt.presented(key).is_some(), "missing {key}");
            rt.click(key);
            if i == 1 {
                rt.paste("example-voice-id")
            }
            rt.frame((i + 1) as f64 * 0.4);
            if i == 4 {
                assert!(rt.state.lab.voices);
                assert!(rt.presented("lab-select-echo").is_some())
            }
        }
        assert!(!rt.state.lab.voices);
        assert!(rt.presented("tts-api-voice").is_some());
        assert_eq!(rt.state.tts_edit_model, "api-elevenlabs");
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("example-voice-id")
        );
        assert_eq!(rt.state.tts_view["model"], "api-fish");
        rt.click("history-forward");
        rt.frame(3.);
        assert!(rt.state.lab.voices);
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
