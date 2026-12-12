//! Kiku Waifu runs as a child of Studio. The viewer owns its model, optional
//! window and camera. The embedded view uses only its transparent preview.
use super::waifu_service::{Mode, Worker};
use super::*;
use rune::{Pixels, TextStyle};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) mod call_view;

pub(super) static MARK: Icon = Icon {
    name: "waifu-mark",
    view: 24.0,
    body: r#"<path d="M21.14 6.72C22.06 8.32 22.53 10.13 22.2 11.39C21.86 12.65 20.69 13.32 18.85 13.32C17.01 13.32 14.52 12.67 12 12C9.48 11.33 6.99 10.68 5.15 10.68C3.31 10.68 2.14 11.35 1.8 12.61C1.47 13.87 1.94 15.68 2.86 17.27C3.78 18.87 5.11 20.19 6.37 20.52C7.63 20.86 8.8 20.19 9.72 18.59C10.64 17 11.33 14.52 12 12C12.67 9.48 13.36 7 14.28 5.41C15.2 3.81 16.37 3.14 17.63 3.48C18.89 3.81 20.22 5.13 21.14 6.72Z" stroke="currentColor" fill="none" stroke-width="1.8" stroke-linecap="round"/>"#,
};
pub(super) static CAMERA: Icon = Icon {
    name: "waifu-camera",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round"><rect x="2" y="5" rx="3" width="13.5" height="14"/><path d="M15.5 10 22 6v12l-6.5-4Z"/></g>"#,
};

static WINDOW: Icon = Icon {
    name: "waifu-window",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M10 5H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5M10 14 21 3m-7 0h7v7"/></g>"#,
};

const PREFS: &str = "data/companion-studio/waifu.json";

#[derive(Default)]
pub(super) struct Companion {
    viewer: Option<PathBuf>,
    model: Option<PathBuf>,
    manual: bool,
    close_up: bool,
    call: call_view::Preview,
    worker: Option<Worker>,
    stopping: bool,
    switching_window: bool,
    status: Value,
    image: Option<Pixels>,
    error: String,
}

fn valid_file(path: &Path, viewer: bool) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let raw = path.to_string_lossy();
    path.is_absolute()
        && !raw.starts_with(r"\\")
        && !raw.starts_with("//")
        && if viewer {
            name == "viewer.py"
        } else {
            name.ends_with(".model3.json")
        }
}

impl Companion {
    pub fn load(&mut self) {
        let data = std::fs::read(PREFS)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_default();
        self.viewer = data["viewer"]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| valid_file(p, true));
        self.model = data["model"]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| valid_file(p, false));
        self.manual = data["manual"] == true;
        self.call.auto = data["autoCallView"] != false;
    }
    fn save(&mut self) {
        let data = json!({"viewer":self.viewer,"model":self.model,"manual":self.manual,
                          "autoCallView":self.call.auto});
        if std::fs::create_dir_all("data/companion-studio")
            .and_then(|_| std::fs::write(PREFS, data.to_string()))
            .is_err()
        {
            self.error = "Could not save your local viewer preferences.".into();
        }
    }
    pub fn linked(&self) -> bool {
        self.viewer.is_some()
    }
    pub fn running(&self) -> bool {
        self.worker.is_some() && self.status.is_object() && !self.stopping
    }
    pub fn camera(&self) -> bool {
        self.status["camera"] == true
    }
    // Cropping only the embedded texture keeps the full camera and viewer framing intact.
    fn portrait(&self, pixels: &Pixels, side: f32) -> El {
        let scale = if self.close_up { 2.35 } else { 1.0 };
        let size = side * scale;
        let y = if self.close_up { -0.065 * side } else { 0.0 };
        el().size(side, side).clip_rounded(12.0).child(
            el().absolute((side - size) * 0.5, y)
                .size(size, size)
                .pixels(pixels),
        )
    }
    pub fn miniature(&self) -> Option<El> {
        self.image
            .as_ref()
            .map(|pixels| self.portrait(pixels, 134.0))
    }
    fn model_name(&self) -> String {
        let name = self
            .model
            .as_ref()
            .and_then(|p| p.file_name())
            .unwrap_or_default()
            .to_string_lossy();
        name.get(..name.len().saturating_sub(".model3.json".len()))
            .unwrap_or_default()
            .to_owned()
    }
    fn begin(&mut self, mode: Mode) {
        if self.worker.is_some() {
            return;
        }
        let (Some(viewer), Some(model)) = (&self.viewer, &self.model) else {
            return;
        };
        self.error.clear();
        self.worker = Some(Worker::start(viewer.clone(), model.clone(), mode));
    }
    fn act(&self, action: &'static str) {
        if let Some(worker) = &self.worker {
            worker.action(action);
        }
    }
    fn stop(&mut self) {
        if let Some(worker) = &self.worker {
            self.stopping = true;
            worker.stop();
        }
    }
    pub fn close(&mut self) {
        self.worker.take();
    }
}

fn mode(s: &State) -> Mode {
    let stage = s.tab == Tab::Waifu && s.waifu.call.requested() && s.joined && !s.offline;
    Mode {
        preview: matches!(s.tab, Tab::Waifu | Tab::Overview | Tab::Call),
        detail: stage || (s.tab == Tab::Waifu && s.waifu.close_up),
        drive: !s.waifu.manual && !s.offline && !s.brain_ui.dev,
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let next = mode(s);
    let p = &mut s.waifu;
    let Some(worker) = p.worker.as_mut() else {
        return false;
    };
    worker.set_mode(next);
    if let Some(result) = worker.finished() {
        p.worker = None;
        p.image = None;
        p.call.reset_frame();
        p.status = Value::Null;
        p.stopping = false;
        p.switching_window = false;
        if let Err(message) = result {
            p.error = message;
        }
        return true;
    }
    tx.wake_after(std::time::Duration::from_millis(if next.preview {
        20
    } else {
        180
    }));
    let Some(update) = worker.take() else {
        return false;
    };
    let mut changed = p.status != update.state;
    if p.switching_window && update.state["windowAck"] != p.status["windowAck"] {
        p.switching_window = false;
        changed = true;
    }
    p.status = update.state;
    if let Some((side, rgba)) = update.pixels {
        p.call.measure(side, &rgba);
        p.image
            .get_or_insert_with(Pixels::new)
            .set(side, side, rgba);
        changed = true;
    } else if !next.preview {
        p.image = None;
    }
    changed
}

fn picker(s: &mut State, tx: &mut Tx, viewer: bool) {
    if s.brain_ui.dev || s.waifu.worker.is_some() {
        return;
    }
    let (title, filter, extension) = if viewer {
        ("Link a trusted Kiku Waifu installation", "viewer.py", "py")
    } else {
        ("Select a Live2D model", "Live2D model3.json", "json")
    };
    let options = rune::FileDialogOptions {
        title: title.into(),
        ..Default::default()
    }
    .filter(filter, &[extension])
    .add_to_recent(false);
    tx.open_file(options, move |st: &mut State, result, _| {
        let p = &mut st.waifu;
        if p.worker.is_some() {
            return;
        }
        match result {
            Ok(Some(path)) if valid_file(&path, viewer) => {
                p.error.clear();
                if viewer {
                    p.viewer = Some(path);
                } else {
                    p.close_up = false;
                    p.model = Some(path);
                }
                p.save();
            }
            Ok(Some(_)) => {
                p.error = if viewer {
                    "Select viewer.py from your trusted Kiku Waifu installation."
                } else {
                    "Choose a local .model3.json export."
                }
                .into()
            }
            Ok(None) => (),
            Err(_) => p.error = "Unable to open the file picker.".into(),
        }
    });
}

fn button(
    s: &State,
    key: &'static str,
    label: &'static str,
    glyph: Option<&'static Icon>,
    primary: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let fg = if primary { base() } else { ink() };
    let mut body = row()
        .key(key)
        .h(34.0)
        .px(12.0)
        .gap(8.0)
        .radius(9.0)
        .center()
        .role("button")
        .label(label)
        .focusable(true)
        .on_press_tx(action)
        .child(text(label).font(TextStyle::new(13.0, 600.0)).color(fg));
    if let Some(symbol) = glyph {
        body = body.child(icon(symbol, 15.0).color(fg));
    }
    if primary {
        accent_button(s, body, false, key)
    } else {
        controls::button(s, key, body)
    }
}

fn artwork(s: &State, motion: bool) -> El {
    let spot = if motion {
        mouse::local(s, "waifu-silk")
    } else {
        mouse::Spot::default()
    };
    let [r, g, b] = s.tint.shader_rgb();
    let shader = rune::ElementShader::new(rune::ShaderSpec::new(include_str!("waifu.wgsl")))
        .uniform_vec4([
            spot.xy[0],
            spot.xy[1],
            spot.strength,
            if motion { 1.0 } else { 0.0 },
        ])
        .uniform_vec4([r, g, b, if s.waifu.running() { 1.0 } else { 0.0 }])
        .uniform_vec4(spot.ripple)
        .clock(motion);
    el().key("waifu-silk")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .shader(shader)
}

fn banner(s: &State, width: f32, motion: bool) -> El {
    let p = &s.waifu;
    let active = p.running();
    let busy = p.worker.is_some();
    let small = width < 820.0;
    let padding = if width < 700.0 { 17.0 } else { 26.0 };
    let (state, title, description) = if p.stopping {
        (
            "Stopping",
            p.model_name(),
            "Releasing the viewer and camera…",
        )
    } else if active {
        let status = if p.status["visible"] == true {
            "Studio + window"
        } else {
            "Embedded"
        };
        let detail = if p.status["testing"] == true {
            "Testing mouth movement, nod and smile."
        } else if p.status["visible"] == true {
            "Both views share one model and camera."
        } else {
            "The model stays active when you switch pages."
        };
        (status, p.model_name(), detail)
    } else if busy {
        (
            "Starting",
            p.model_name(),
            "Preparing the local viewer. The first run may take a moment.",
        )
    } else if !p.linked() {
        (
            "Not linked",
            "Set up your avatar".into(),
            "Choose viewer.py from your trusted Kiku Waifu installation.",
        )
    } else if p.model.is_none() {
        (
            "Viewer linked",
            "Choose an avatar".into(),
            "Select a local Live2D export ending in .model3.json.",
        )
    } else {
        (
            "Ready",
            p.model_name(),
            "Start the model inside Studio. You can open a window later.",
        )
    };
    let mut actions = row().w_full().gap(9.0).center_y().flex_wrap();
    if active {
        let showing = p.status["visible"] == true;
        actions = actions.child(button(
            s,
            "waifu-window",
            if p.switching_window {
                if showing { "Hiding…" } else { "Opening…" }
            } else if showing {
                "Hide window"
            } else {
                "Open window"
            },
            Some(&WINDOW),
            true,
            move |st, _| {
                if !st.waifu.switching_window {
                    st.waifu.switching_window = true;
                    st.waifu.act(if showing { "hide" } else { "show" });
                }
            },
        ));
    }
    if busy {
        if !p.stopping {
            actions = actions.child(button(
                s,
                "waifu-stop",
                if active { "Stop service" } else { "Cancel" },
                None,
                false,
                |st, _| st.waifu.stop(),
            ));
        }
    } else if !p.linked() {
        actions = actions.child(button(
            s,
            "waifu-link",
            "Link viewer",
            Some(&navigation::ARROW),
            true,
            |st, tx| picker(st, tx, true),
        ));
    } else {
        if p.model.is_some() {
            actions = actions.child(button(
                s,
                "waifu-start",
                "Start service",
                Some(&navigation::ARROW),
                true,
                |st, _| {
                    let options = mode(st);
                    if !st.brain_ui.dev {
                        st.waifu.begin(options);
                    }
                },
            ));
        }
        let first = p.model.is_none();
        actions = actions.child(button(
            s,
            "waifu-model",
            if first {
                "Choose model"
            } else {
                "Change model"
            },
            None,
            first,
            |st, tx| picker(st, tx, false),
        ));
    }
    let copy = col()
        .key("waifu-intro")
        .min_w(0.0)
        .gap(18.0)
        .padding(padding)
        .child(
            row()
                .w_full()
                .center_y()
                .flex_wrap()
                .gap(10.0)
                .child(dashboard::badge(state, active))
                .child(text("Local session").font(type_::LABEL).color(muted())),
        )
        .child(
            col()
                .w_full()
                .gap(6.0)
                .child(
                    text(title)
                        .font(TextStyle::new(if small { 24.0 } else { 30.0 }, 640.0))
                        .color(ink())
                        .w_full()
                        .max_lines(1)
                        .truncate(),
                )
                .child(
                    text(description)
                        .font(TextStyle::new(14.0, 430.0))
                        .color(muted())
                        .w_full()
                        .max_lines(4),
                ),
        )
        .child(actions);
    let visual = if let Some(pixels) = &p.image {
        let side = if small {
            (width - 112.0).clamp(175.0, 296.0)
        } else {
            (width * 0.282).clamp(260.0, 380.0)
        };
        let frame = p
            .portrait(pixels, side)
            .key("waifu-preview")
            .label("Live avatar preview");
        if small {
            col()
                .w_full()
                .child(copy.w_full())
                .child(row().w_full().center().child(frame))
        } else {
            row()
                .w_full()
                .center_y()
                .child(copy.grow(1.0))
                .child(row().w(side + 34.0).center().child(frame))
        }
    } else {
        let sidebar = if width < 670.0 {
            60.0
        } else if width < 860.0 {
            172.0
        } else {
            208.0
        };
        let space = width - sidebar - if width < 670.0 { 32.0 } else { 52.0 };
        if space > 510.0 {
            copy.w((space * 0.64).min(620.0))
        } else {
            copy.w_full()
        }
    };
    el().w_full()
        .radius(16.0)
        .clip_rounded(16.0)
        .fill(panel())
        .border(1.0, rim())
        .child(artwork(s, motion))
        .child(visual.key(if p.image.is_some() {
            "waifu-stage"
        } else {
            "waifu-setup"
        }))
}

fn heading(symbol: &'static Icon, name: &'static str) -> El {
    row()
        .grow(1.0)
        .min_w(0.0)
        .h(22.0)
        .center_y()
        .gap(9.0)
        .child(icon(symbol, 18.0).color(ink()))
        .child(text(name).font(TextStyle::new(15.0, 620.0)).color(ink()))
}

fn drive_card(s: &State) -> El {
    let p = &s.waifu;
    let status = if p.manual {
        "Manual"
    } else if !p.running() {
        "Waiting for model"
    } else if p.status["tracking"] != true {
        "No compatible mapping"
    } else if p.status["connected"] != true {
        "Bot offline"
    } else if p.status["speaking"] == true {
        "Speaking"
    } else if p.status["inCall"] == true {
        "Listening"
    } else {
        "Ready for a call"
    };
    let head = row()
        .w_full()
        .center_y()
        .gap(6.0)
        .child(heading(&ICON_BRAIN, "AI control"))
        .child(switch(
            s,
            "waifu-ai",
            !p.manual,
            "Let Kiku drive the avatar",
            |st| {
                st.waifu.manual = !st.waifu.manual;
                if !st.brain_ui.dev {
                    st.waifu.save();
                }
            },
        ));
    let mut body = card_frame(s, "waifu-drive")
        .gap(12.0)
        .child(head)
        .child(el().w_full().h(1.0).fill(line()))
        .child(metric("Kiku", status.into()));
    if p.running() {
        let label = if p.status["tracking"] != true {
            "No supported inputs"
        } else if p.status["mouth"] != true {
            "No mouth input"
        } else {
            "Mouth mapped"
        };
        body = body.child(metric("Tracking", label.into()));
        if p.status["tracking"] == true {
            body = body.child(row().w_full().child(button(
                s,
                "waifu-test",
                "Test movement",
                None,
                false,
                |st, _| st.waifu.act("test"),
            )));
        }
    } else {
        body = body.child(
            text("Kiku can move the mouth with speech and choose gestures during a call.")
                .font(type_::BODY)
                .color(muted())
                .w_full()
                .max_lines(4),
        );
    }
    body
}

fn camera_card(s: &State) -> El {
    let p = &s.waifu;
    let supported = p.running() && p.status["cameraAvailable"] == true;
    let mut head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(heading(&CAMERA, "Virtual camera"));
    if supported {
        head = head.child(switch(
            s,
            "waifu-camera",
            p.camera(),
            "Output to OBS Virtual Camera",
            |st| {
                st.waifu.act(if st.waifu.camera() {
                    "camera-off"
                } else {
                    "camera-on"
                });
            },
        ));
    }
    let desc = if p.camera() {
        "Select OBS Virtual Camera in Discord to share this avatar."
    } else if supported {
        "Only the model and its background go to OBS Virtual Camera."
    } else if p.running() {
        "This viewer has no camera controls."
    } else {
        "Start the service to use OBS Virtual Camera. Output starts off."
    };
    let mut body = card_frame(s, "waifu-camera-card")
        .gap(12.0)
        .child(head)
        .child(el().w_full().h(1.0).fill(line()))
        .child(metric(
            "Local output",
            if p.camera() {
                "On"
            } else if p.running() && !supported {
                "Unavailable"
            } else {
                "Off"
            }
            .into(),
        ));
    if supported {
        body = body.child(metric(
            "Video format",
            format!(
                "{} × {}  ·  {} fps",
                p.status["width"], p.status["height"], p.status["fps"]
            ),
        ));
    }
    body.child(
        text(desc)
            .font(type_::BODY)
            .color(muted())
            .w_full()
            .max_lines(4),
    )
}

pub(super) fn page(s: &State, width: f32, reduced: bool) -> El {
    let p = &s.waifu;
    let mut header = row().w_full().gap(8.0).center_y().flex_wrap().child(
        col()
            .grow(1.0)
            .min_w(173.0)
            .child(page_title(Tab::Waifu, "")),
    );
    if p.worker.is_none() && p.linked() {
        header = header.child(button(
            s,
            "waifu-relink",
            "Change viewer",
            None,
            false,
            |st, tx| picker(st, tx, true),
        ));
    } else if p.running() {
        if p.camera() {
            header = header.child(dashboard::badge("Camera on", true));
        }
        if let Some(open) = call_view::launcher(s) {
            header = header.child(open);
        }
        header = header.child(button(
            s,
            "waifu-zoom",
            if p.close_up { "Full view" } else { "Close-up" },
            None,
            false,
            |st, _| st.waifu.close_up = !st.waifu.close_up,
        ));
    }
    let mut body =
        col()
            .w_full()
            .gap(16.0)
            .child(header)
            .child(banner(s, width, s.animations && !reduced));
    let notice = if !p.error.is_empty() {
        &p.error
    } else {
        p.status["notice"].as_str().unwrap_or("")
    };
    if !notice.is_empty() {
        body = body.child(
            text(notice.to_owned())
                .font(type_::BODY)
                .color(ink())
                .w_full()
                .max_lines(4),
        );
    }
    let panels = if width >= 956.0 {
        row()
            .w_full()
            .gap(16.0)
            .child(col().grow(1.0).min_w(0.0).child(drive_card(s)))
            .child(col().grow(1.0).min_w(0.0).child(camera_card(s)))
    } else {
        col()
            .w_full()
            .gap(14.0)
            .child(drive_card(s))
            .child(camera_card(s))
    };
    body.child(call_view::preference(s)).child(panels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewer_and_model_selection_are_distinct() {
        let root = std::env::current_dir().unwrap();
        assert!(valid_file(&root.join("viewer.py"), true));
        assert!(valid_file(&root.join("Aster.model3.json"), false));
        assert!(!valid_file(&root.join("viewer.py"), false));
        assert!(!valid_file(&root.join("Aster.model3.json"), true));
        assert!(!valid_file(&root.join("other.py"), true));
        assert!(!valid_file(Path::new("other.model3.json"), false));
        assert!(!valid_file(
            Path::new("//host/share/model.model3.json"),
            false
        ));
    }
    #[test]
    fn navigation_alone_never_starts_an_avatar() {
        let mut s = State::default();
        s.waifu.viewer = Some("viewer.py".into());
        s.waifu.model = Some("one.model3.json".into());
        Destination::Page(Tab::Waifu).visit(&mut s);
        assert_eq!(s.waifu.model_name(), "one");
        assert!(s.waifu.worker.is_none());
        assert!(!s.waifu.camera());
        assert!(mode(&s).preview);
        s.offline = true;
        assert!(!mode(&s).drive);
        s.offline = false;
        s.waifu.manual = true;
        assert!(!mode(&s).drive);
        Destination::Page(Tab::Settings).visit(&mut s);
        assert!(!mode(&s).preview);
    }
}
