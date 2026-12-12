//! A temporary presentation of Studio's existing viewer. Navigation, Discord,
//! the optional detached window and camera output have independent lifetimes.
use super::*;
use rune::{Key, KeyEvent};

static FRAME: Icon = Icon {
    name: "avatar-frame",
    view: 24.0,
    body: r#"<path d="M3 9V5a2 2 0 0 1 2-2h4m6 0h4a2 2 0 0 1 2 2v4m0 6v4a2 2 0 0 1-2 2h-4m-6 0H5a2 2 0 0 1-2-2v-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};
static BACK: Icon = Icon {
    name: "back-to-studio",
    view: 24.0,
    body: r#"<path d="M20 12H4m7-7-7 7 7 7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"/>"#,
};

pub(super) struct Preview {
    pub auto: bool,
    session: Option<u64>,
    dismissed: bool,
    open: bool,
    full: bool,
    bounds: Option<Bounds>,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            auto: true,
            session: None,
            dismissed: false,
            open: false,
            full: false,
            bounds: None,
        }
    }
}

// Lock framing to the first non-empty frame. Idle movement and gestures must
// never make the viewport pulse or pan as the visible silhouette changes.
#[derive(Clone, Copy)]
struct Bounds {
    center: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Preview {
    pub fn reset_frame(&mut self) {
        self.bounds = None;
    }

    pub fn measure(&mut self, side: u32, rgba: &[u8]) {
        if self.bounds.is_some() || side == 0 {
            return;
        }
        let n = side as usize;
        let (mut left, mut top, mut right, mut bottom) = (n, n, 0, 0);
        for (y, line) in rgba.chunks_exact(n * 4).enumerate() {
            let visible = |p: &[u8]| p[3] > 16;
            if let Some(first) = line.chunks_exact(4).position(visible) {
                left = left.min(first);
                right = right.max(line.chunks_exact(4).rposition(visible).unwrap() + 1);
                top = top.min(y);
                bottom = y + 1;
            }
        }
        if right > left && bottom > top {
            let d = side as f32;
            self.bounds = Some(Bounds {
                center: (left + right) as f32 / (2.0 * d),
                top: top as f32 / d,
                width: (right - left) as f32 / d,
                height: (bottom - top) as f32 / d,
            });
        }
    }

    pub fn requested(&self) -> bool {
        self.session.is_some() && (self.open || (self.auto && !self.dismissed))
    }

    fn framing(&self, width: f32, height: f32) -> (f32, f32, f32) {
        let b = self.bounds.unwrap_or(Bounds {
            center: 0.5,
            top: 0.0,
            width: 1.0,
            height: 1.0,
        });
        let top = if width < 680.0 { 62.0 } else { height * 0.045 };
        let available = (height - top - if self.full { 92.0 } else { 0.0 }).max(24.0);
        let target = if self.full {
            available
        } else {
            available * 1.72
        };
        let side = (target / b.height)
            .min(width * 0.96 / b.width)
            .min(height * 3.0);
        (side, width * 0.5 - b.center * side, top - b.top * side)
    }
}

impl Companion {
    pub(crate) fn observe_call(&mut self, call: &Value, pending: bool) {
        // inCall is also true during setup and for a voice sample. Older bots
        // have a start timestamp and conversation state but no ready flag.
        let ready = !pending
            && call["inCall"] == true
            && call["state"] != "Preview"
            && call["ready"].as_bool().unwrap_or_else(|| {
                call["startedAt"].is_u64() && call["conversation"] != "Connecting"
            });
        let session = ready.then(|| call["startedAt"].as_u64().unwrap_or(0));
        if self.call.session != session {
            self.call.session = session;
            self.call.dismissed = false;
        }
    }

    pub(crate) fn in_preview(&self) -> bool {
        self.call.open
    }
}

fn available(s: &State) -> bool {
    s.joined
        && !s.offline
        && s.waifu.call.session.is_some()
        && !s.waifu.stopping
        && s.waifu.image.is_some()
        && s.waifu.call.bounds.is_some()
}

fn set_open(s: &mut State, tx: &mut Tx, open: bool) -> bool {
    if open == s.waifu.call.open {
        return false;
    }
    s.waifu.call.open = open;
    s.tint.clear_preview();
    s.light = mouse::Light::default();
    s.dropdown = None;
    s.model_group_info = None;
    tx.set_window_transparent(open);
    if open {
        tx.focus("preview-studio", false);
    }
    tx.wake_after(std::time::Duration::from_millis(16));
    true
}

pub(crate) fn sync(s: &mut State, tx: &mut Tx) -> bool {
    let open = available(s) && s.waifu.call.requested();
    set_open(s, tx, open)
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    s.waifu.call.dismissed = true;
    set_open(s, tx, false);
}

pub(crate) fn launcher(s: &State) -> Option<El> {
    available(s).then(|| {
        button(
            s,
            "waifu-call-view",
            "Call view",
            Some(&FRAME),
            false,
            |st, tx| {
                if available(st) {
                    st.waifu.call.dismissed = false;
                    set_open(st, tx, true);
                }
            },
        )
    })
}

pub(crate) fn preference(s: &State) -> El {
    card_frame(s, "waifu-call-setting").child(
        row().w_full().gap(14.0).center_y()
            .child(icon(&FRAME, 19.0).color(s.tint.accent()))
            .child(col().grow(1.0).min_w(0.0).gap(4.0)
                .child(text("Auto call view").font(TextStyle::new(15.0, 620.0)).color(ink()))
                .child(text("When Kiku joins a call with an active avatar, show it on a transparent background. Esc returns to Studio.")
                    .font(type_::BODY).color(muted()).w_full()))
            .child(switch(s, "waifu-auto-call", s.waifu.call.auto, "Auto call view", |st| {
                st.waifu.call.auto = !st.waifu.call.auto;
                if !st.brain_ui.dev { st.waifu.save(); }
            }))
    )
}

fn glass(s: &State, key: &'static str, radius: f32, motion: bool) -> El {
    row()
        .key(key)
        .center_y()
        .radius(radius)
        .fill(panel().alpha(0.92))
        .border_gradient(1.0, ink().alpha(0.28), rim())
        .shadow(6.0, 18.0, base().alpha(0.36))
        .shader(controls::finish(
            s,
            key,
            controls::Finish::Graphite,
            radius,
            motion,
        ))
}

fn indicator(s: &State, compact: bool, motion: bool) -> El {
    let p = &s.waifu;
    let speaking = !p.manual && p.status["speaking"] == true;
    let label = if speaking { "Speaking" } else { "In call" };
    let [r, g, b] = s.tint.shader_rgb();
    let pulse = rune::ElementShader::new(rune::ShaderSpec::new(include_str!("signal.wgsl")))
        .uniform_vec4([r, g, b, if speaking { 1.0 } else { 0.0 }])
        .clock(motion && speaking);
    let mut tag = glass(s, "preview-status", 21.0, motion)
        .h(42.0)
        .px(15.0)
        .gap(10.0)
        .window_drag()
        .child(el().size(22.0, 22.0).shader(pulse))
        .child(text(label).font(TextStyle::new(13.0, 610.0)).color(ink()));
    if !compact && s.call_started_at != 0 {
        tag = tag
            .child(el().size(1.0, 13.0).fill(rim()))
            .child(text(call_duration(s)).font(type_::LABEL).color(muted()));
    }
    if p.camera() {
        tag = tag.child(icon(&CAMERA, 16.0).color(ink()).label("Camera on"));
    }
    tag
}

fn action(
    s: &State,
    key: &'static str,
    glyph: &'static Icon,
    label: &'static str,
    compact: bool,
    handler: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let back = key == "preview-studio";
    let color = if back { base() } else { ink() };
    let mut item = row()
        .key(key)
        .h(40.0)
        .px(if compact { 14.0 } else { 16.0 })
        .gap(8.0)
        .radius(20.0)
        .center()
        .label(label)
        .role("button")
        .focusable(true)
        .on_press_tx(handler)
        .child(icon(glyph, 18.0).color(color));
    if !compact {
        item = item.child(text(label).font(TextStyle::new(13.0, 600.0)).color(color));
    }
    if back {
        item = item.fill(ink());
        if !compact {
            item = item.child(
                el().px(4.0)
                    .h(18.0)
                    .center()
                    .radius(4.0)
                    .border(1.0, base().alpha(0.23))
                    .child(text("Esc").font(TextStyle::new(11.0, 550.0)).color(base())),
            );
        }
    }
    pressable(item).focus_ring(1.5, 1.5, s.tint.accent())
}

fn dock(s: &State, compact: bool, motion: bool) -> El {
    let label = if s.waifu.call.full {
        "Close-up"
    } else {
        "Full view"
    };
    glass(s, "preview-dock", 28.0, motion)
        .padding(7.0)
        .gap(4.0)
        .child(action(
            s,
            "preview-studio",
            &BACK,
            "Studio",
            compact,
            dismiss,
        ))
        .child(action(
            s,
            "preview-zoom",
            &FRAME,
            label,
            compact,
            |st, _| {
                st.waifu.call.full = !st.waifu.call.full;
            },
        ))
        .child(el().size(1.0, 17.0).fill(rim()))
        .child(action(
            s,
            "preview-leave",
            &navigation::HANG_UP,
            "Leave call",
            compact,
            |st, tx| {
                if !st.brain_ui.dev && st.joined {
                    leave_call(st);
                }
                if !st.joined {
                    st.waifu.call.session = None;
                }
                // Studio also shows the error if Discord refused to disconnect.
                dismiss(st, tx);
            },
        ))
}

pub(crate) fn view(s: &State, (width, height): (f32, f32), reduced: bool) -> El {
    let (side, x, y) = s.waifu.call.framing(width, height);
    let mut root = el()
        .key("call-preview")
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .fill(rune::Color::TRANSPARENT)
        .transition(if reduced {
            Transition::none()
        } else {
            Transition::opacity()
        })
        .transition_motion(
            Curve::tween(0.26, Easing::EASE_OUT),
            Curve::tween(0.14, Easing::EASE_IN),
        )
        .on_key_preview(|st: &mut State, event: &KeyEvent, tx: &mut Tx| {
            if event.key != Key::Escape {
                return false;
            }
            if !tx.key_repeat() {
                dismiss(st, tx);
            }
            true
        });
    if let Some(frame) = &s.waifu.image {
        root = root.child(
            el().key("preview-avatar")
                .absolute(x, y)
                .size(side, side)
                .frame_motion(Curve::tween(0.30, Easing::EASE_OUT))
                .label("Live avatar")
                .window_drag()
                .pixels(frame)
                .transition(if reduced {
                    Transition::none()
                } else {
                    Transition::scale(0.91)
                })
                .transition_motion(
                    Curve::tween(0.36, Easing::EASE_OUT),
                    Curve::tween(0.16, Easing::EASE_IN),
                ),
        );
    }
    let inset = if width < 500.0 { 10.0 } else { 20.0 };
    root.child(indicator(s, width < 380.0, !reduced).absolute(inset, inset))
        .child(
            row()
                .w_full()
                .absolute(0.0, (height - 56.0 - inset).max(0.0))
                .center()
                .child(
                    dock(s, width < 430.0, !reduced)
                        .transition(page_transition(reduced))
                        .transition_motion(
                            Curve::tween(0.34, Easing::EASE_OUT),
                            Curve::tween(0.12, Easing::EASE_IN),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Runtime;

    fn ready(s: &mut State, id: u64) {
        s.joined = true;
        s.waifu
            .observe_call(&json!({"inCall":true,"ready":true,"startedAt":id}), false);
    }

    fn sample() -> State {
        let mut s = State::default();
        s.brain_ui.dev = true;
        s.tab = Tab::Call;
        s.animations = false;
        ready(&mut s, 42);
        let mut pixels = vec![0u8; 8 * 8 * 4];
        for y in 1..7 {
            for x in 3..5 {
                pixels[(8 * y + x) * 4 + 3] = 255;
            }
        }
        s.waifu.call.measure(8, &pixels);
        s.waifu
            .image
            .get_or_insert_with(Pixels::new)
            .set(8, 8, pixels);
        s
    }

    fn runtime(s: State, size: (f32, f32)) -> Runtime<State> {
        let mut rt = Runtime::new(s, crate::view, size, rune::Env::new(true, 1.0));
        rt.set_transparent(true);
        rt.update(|st, tx| {
            sync(st, tx);
        });
        rt.frame(0.0);
        rt.frame(0.5);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str, time: f64) {
        let [x, y, w, h] = rt
            .presented(key)
            .unwrap_or_else(|| panic!("missing {key}"))
            .0;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(time);
        rt.frame(time + 0.4);
    }

    #[test]
    fn the_view_waits_for_a_connected_call_and_visible_pixels() {
        let mut s = State::default();
        ready(&mut s, 1);
        assert!(!available(&s));
        assert!(s.waifu.call.requested());
        assert!(s.waifu.worker.is_none());
        s.tab = Tab::Settings;
        assert!(mode(&s).preview && mode(&s).detail);
        let mut s = sample();
        for (call, pending) in [
            (json!({"inCall":false}), false),
            (json!({"inCall":true,"ready":false,"startedAt":1}), false),
            (json!({"inCall":true,"ready":true,"startedAt":1}), true),
            (
                json!({"inCall":true,"state":"Preview","startedAt":1}),
                false,
            ),
            (
                json!({"inCall":true,"conversation":"Connecting","startedAt":1}),
                false,
            ),
        ] {
            s.waifu.observe_call(&call, pending);
            assert!(!available(&s));
        }
        s.waifu
            .observe_call(&json!({"inCall":true,"startedAt":9}), false);
        assert!(available(&s));
        s.waifu.call.reset_frame();
        s.waifu.call.measure(8, &[0; 256]);
        assert!(!available(&s));
    }

    #[test]
    fn escape_dismisses_one_call_and_manual_open_does_not_change_the_setting() {
        let mut rt = runtime(sample(), (1100.0, 750.0));
        assert!(rt.state.waifu.in_preview());
        assert_eq!(rt.clear_color(), [0.0; 4]);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        });
        rt.frame(0.6);
        rt.update(|st, tx| {
            ready(st, 42);
            sync(st, tx);
        });
        rt.frame(1.0);
        assert!(rt.state.joined && rt.state.tab == Tab::Call);
        assert!(!rt.state.waifu.in_preview());
        assert!(rt.state.waifu.call.auto);
        rt.update(|st, tx| {
            ready(st, 43);
            sync(st, tx);
        });
        rt.frame(1.5);
        assert!(rt.state.waifu.in_preview());
        click(&mut rt, "preview-studio", 2.0);
        assert!(!rt.state.waifu.in_preview());
        let mut s = sample();
        s.waifu.call.auto = false;
        let mut rt = runtime(s, (1100.0, 750.0));
        assert!(!rt.state.waifu.in_preview());
        click(&mut rt, "waifu-call-view", 1.0);
        assert!(rt.state.waifu.in_preview());
        assert!(!rt.state.waifu.call.auto);
        assert!(!rt.state.waifu.camera());
    }

    #[test]
    fn losing_the_viewer_or_the_call_returns_to_the_previous_page() {
        for cause in 0..4 {
            let mut s = sample();
            s.tab = Tab::Settings;
            s.settings_section = SettingsSection::Voice;
            let mut rt = runtime(s, (1060.0, 720.0));
            assert!(rt.state.waifu.in_preview());
            rt.update(|s, tx| {
                match cause {
                    0 => s.joined = false,
                    1 => s.waifu.image = None,
                    2 => s.offline = true,
                    _ => s.waifu.stopping = true,
                }
                assert!(sync(s, tx));
            });
            rt.frame(1.0);
            assert!(!rt.state.waifu.in_preview());
            assert!(
                rt.state.tab == Tab::Settings
                    && rt.state.settings_section == SettingsSection::Voice
            );
        }
    }

    #[test]
    fn the_avatar_owns_the_view_and_dock_actions_stay_inside_small_windows() {
        for size in [
            (320.0, 420.0),
            (430.0, 690.0),
            (680.0, 500.0),
            (1280.0, 780.0),
        ] {
            let mut rt = runtime(sample(), size);
            assert!(rt.presented("status-leave").is_none());
            assert!(rt.presented("page-Call").is_none());
            for key in [
                "preview-status",
                "preview-dock",
                "preview-studio",
                "preview-zoom",
                "preview-leave",
            ] {
                let [x, y, w, h] = rt.presented(key).expect(key).0;
                assert!(
                    x >= 0.0 && y >= 0.0 && x + w <= size.0 + 1.0 && y + h <= size.1 + 1.0,
                    "{key} outside {size:?}"
                );
            }
            let before = rt.state.waifu.call.framing(size.0, size.1);
            rt.state.waifu.call.measure(8, &[255; 256]);
            assert_eq!(before, rt.state.waifu.call.framing(size.0, size.1));
            click(&mut rt, "preview-zoom", 1.0);
            assert!(rt.state.waifu.call.full);
            assert!(rt.state.waifu.call.framing(size.0, size.1).0 < before.0);
            assert!(!rt.state.waifu.close_up);
        }
    }
}
