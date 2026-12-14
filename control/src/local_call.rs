//! Personal conversations share the call lease, but never a Discord voice transport.
use super::*;
use std::thread::JoinHandle;

const PREFS: &str = "data/companion-studio/local-voice.json";
type Devices = Vec<(String, String)>;

impl State {
    pub(super) fn uses_duplex(&self) -> bool {
        self.duplex && !self.local.selected
    }
}

pub(super) struct Local {
    pub selected: bool,
    pub active: bool,
    pub ready: bool,
    pub remembered: bool,
    pub inputs: Devices,
    pub device: String,
    pub outputs: Devices,
    pub output: String,
    output_level: f32,
    audio_status: String,
    scan: Option<JoinHandle<(Devices, Devices)>>,
    scanned: bool,
    level: f32,
}

impl Default for Local {
    fn default() -> Self {
        Self {
            selected: false,
            active: false,
            ready: false,
            remembered: false,
            inputs: vec![],
            device: "default".into(),
            outputs: vec![],
            output: "default".into(),
            output_level: 0.,
            audio_status: String::new(),
            scan: None,
            scanned: false,
            level: 0.,
        }
    }
}

impl Local {
    pub fn load(&mut self) {
        if let Some(v) = std::fs::read(PREFS)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        {
            self.remembered = v["skipSetup"] == true;
            self.output = v["output"].as_str().unwrap_or("default").into();
            self.device = v["device"].as_str().unwrap_or("default").into();
        }
    }

    pub fn save(&self) {
        if cfg!(test) {
            return;
        }
        let data = serde_json::json!({"device": self.device, "output": self.output, "skipSetup":self.remembered});
        let _ = std::fs::create_dir_all("data/companion-studio")
            .and_then(|_| std::fs::write(PREFS, data.to_string()));
    }

    pub fn observe(&mut self, call: &serde_json::Value) {
        self.active = call["local"] == true && call["inCall"] == true;
        if call["inCall"] == true {
            self.selected = self.active;
        }
        self.ready = self.active && call["ready"] == true;
        self.output_level = call["outputLevel"]
            .as_f64()
            .unwrap_or_default()
            .clamp(0., 1.) as f32;
        self.audio_status = call["audioStatus"].as_str().unwrap_or_default().into();
        self.level = call["level"].as_f64().unwrap_or_default().clamp(0., 1.) as f32;
    }

    fn refresh(&mut self) {
        if self.scan.is_none() {
            self.scanned = true;
            self.scan = Some(std::thread::spawn(|| {
                (local_audio::inputs(), local_audio::outputs())
            }));
        }
    }

    fn has_device(&self) -> bool {
        self.inputs.iter().any(|(id, _)| id == &self.device)
            && self.outputs.iter().any(|(id, _)| id == &self.output)
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.brain_ui.dev {
        return false;
    }
    if s.local.selected && !s.local.scanned {
        s.local.refresh();
    }
    if let Some(scan) = &s.local.scan {
        if scan.is_finished() {
            (s.local.inputs, s.local.outputs) =
                s.local.scan.take().unwrap().join().unwrap_or_default();
            return true;
        }
        tx.wake_after(std::time::Duration::from_millis(100));
    }
    false
}

pub(super) fn select(s: &mut State, device: &str) {
    if !s.joined && s.local.inputs.iter().any(|(id, _)| id == device) {
        s.local.device = device.into();
        if !s.brain_ui.dev {
            s.local.save();
        }
    }
}

pub(super) fn select_output(s: &mut State, id: &str) {
    if !s.joined && s.local.outputs.iter().any(|(d, _)| d == id) {
        s.local.output = id.into();
        if !s.brain_ui.dev {
            s.local.save();
        }
    }
}

fn switch(s: &mut State, local: bool) {
    if s.joined || s.local.active || s.local.selected == local {
        return;
    }
    s.dropdown = None;
    if !local && !s.brain_ui.dev {
        if !s.discord.has_token && (s.offline || s.discord.local_only) {
            discord_bot::open(s);
            return;
        }
        if s.discord.local_only {
            discord_bot::reconnect(s);
            return;
        }
    }
    s.local.selected = local;
    s.notices.clear();
}

pub(super) fn start(s: &mut State) {
    if s.joined || !s.local.selected || s.brain_ui.dev {
        return;
    }
    if s.offline {
        discord_bot::start_local(s);
        return;
    }
    if !s.local.has_device() || s.local.scan.is_some() {
        Destination::Page(Tab::Call).visit(s);
        s.notices =
            vec!["Choose an available microphone and playback device before starting.".into()];
        return;
    }
    let body = serde_json::json!({"device":s.local.device, "output":s.local.output, "pid":std::process::id()});
    match bridge::post("/api/call/local", &body) {
        Ok(v) => {
            apply_call(s, &v["call"]);
            s.joined = s.local.active;
            s.join_grace = 0;
            s.notices.clear();
        }
        Err(e) => s.notices = vec![e],
    }
}

pub(super) fn switcher(s: &State) -> El {
    let mut bar = row().w_full().gap(8.).flex_wrap().center_y();
    for (local, key, label, glyph) in [
        (true, "mode-local", "Local microphone", &ICON_MIC),
        (false, "mode-discord", "Discord", &navigation::SERVERS),
    ] {
        let selected = local == s.local.selected;
        let color = if selected {
            base()
        } else if s.joined {
            dim()
        } else {
            ink()
        };
        let mut btn = row()
            .key(key)
            .h(34.)
            .px(13.)
            .gap(8.)
            .radius(9.)
            .center()
            .role("button")
            .label(if selected {
                format!("{label}, selected")
            } else {
                label.into()
            })
            .child(icon(glyph, 16.).color(color))
            .child(text(label).font(type_::LABEL).color(color));
        if !s.joined {
            btn = btn
                .focusable(true)
                .on_press(move |st: &mut State| switch(st, local));
        }
        bar = bar.child(if selected {
            accent_button(s, btn, false, key)
        } else {
            controls::button(s, key, btn)
        });
    }
    if s.joined {
        bar = bar.child(
            text("Leave the call to switch modes.")
                .font(type_::LABEL)
                .color(muted()),
        );
    }
    bar
}

pub(super) fn page(s: &State, mut page: El) -> El {
    let mut header = row()
        .w_full()
        .gap(8.)
        .center_y()
        .child(icon(&ICON_MIC, 16.).color(s.tint.accent()))
        .child(
            text(if s.local.ready {
                "Microphone live"
            } else if s.local.active {
                "Starting…"
            } else {
                "Microphone off"
            })
            .font(type_::BODY)
            .color(ink()),
        )
        .child(el().grow(1.));
    if !s.joined {
        header = header.child(controls::button(
            s,
            "refresh-inputs",
            row()
                .role("button")
                .label("Refresh microphones")
                .focusable(true)
                .h(30.)
                .gap(7.)
                .px(10.)
                .radius(8.)
                .center()
                .on_press(|st: &mut State| {
                    if !st.brain_ui.dev && !st.joined {
                        st.local.refresh()
                    }
                })
                .child(icon(&controls::REFRESH, 14.).color(ink()))
                .child(
                    text(if s.local.scan.is_some() {
                        "Scanning…"
                    } else {
                        "Refresh"
                    })
                    .font(type_::LABEL)
                    .color(ink()),
                ),
        ));
    }
    let mut audio = col()
        .w_full()
        .gap(12.)
        .child(header)
        .child(dropdown::select(s, dropdown::Field::Microphone))
        .child(dropdown::select(s, dropdown::Field::Playback));
    if s.local.ready {
        for (label, level) in [
            ("Input level", s.local.level),
            ("Output level", s.local.output_level),
        ] {
            let mut meter = row()
                .w_full()
                .gap(4.)
                .center_y()
                .child(text(label).font(type_::LABEL).color(muted()));
            for i in 0..24 {
                meter = meter.child(el().grow(1.).h(7.).radius(3.).fill(
                    if (i as f32) < 24. * level.sqrt() {
                        s.tint.accent()
                    } else {
                        rim()
                    },
                ));
            }
            audio = audio.child(meter);
        }
        audio = audio.child(
            text(s.local.audio_status.clone())
                .font(type_::BODY)
                .color(ink())
                .w_full()
                .max_lines(4),
        );
    } else if s.local.scan.is_none() && !s.local.has_device() {
        audio = audio.child(
            text("Check both devices. Connect your microphone and speakers, then refresh.")
                .font(type_::BODY)
                .color(ink())
                .w_full()
                .max_lines(3),
        );
    }
    audio = audio.child(
        text("Choose both devices before starting. Use headphones to prevent echo.")
            .font(type_::BODY)
            .color(muted())
            .w_full()
            .max_lines(4),
    );
    page = page.child(card(s, "AUDIO", audio));
    if !s.notices.is_empty() {
        page = page.child(notices_card(s));
    }
    page.child(card(s,"ONE-ON-ONE",col().w_full().gap(8.)
        .child(text("Only you and Kiku. No Discord channel is joined and Discord actions are off for this conversation.").font(type_::BODY).color(ink()).w_full().max_lines(5))
        .child(text("Start conversation opens the microphone. Leave call closes it. Your Cascade model, provider and memory settings still apply.").font(type_::BODY).color(muted()).w_full().max_lines(6))))
}

pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Call;
    s.joined = false;
    s.local.selected = true;
    s.local.outputs = vec![("default".into(), "System default · Headphones".into())];
    s.local.inputs = vec![
        ("default".into(), "System default · USB microphone".into()),
        ("wasapi:demo".into(), "Headset microphone".into()),
    ];
}
