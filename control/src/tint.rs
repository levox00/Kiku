//! Local interface tint. The picker and the canvas both use sRGB uniforms.
use crate::{State, dim, ink, line, muted, panel, pressable, raised};
use rune::{Color, Drag, El, Phase, TextEdit, Tx, col, el, row, text, text_input, tok::type_};
use std::path::PathBuf;

const WHITE: &str = "#FFFFFF";
const PRESETS: [&str; 7] = [
    WHITE, "#81DFCE", "#89BBFF", "#BCA4FF", "#F5A3CC", "#FF9D82", "#F2C97C",
];

pub struct Tint {
    hsv: [f32; 3],
    input: TextEdit,
    error: &'static str,
    // Hover changes only paint. The edited text, picker and saved value stay intact.
    preview: Option<&'static str>,
}

impl Default for Tint {
    fn default() -> Self {
        Self::parse(WHITE).unwrap()
    }
}

fn preference(name: &str) -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Kiku").join(name))
}

fn write_preference(name: &str, value: &str) -> Option<()> {
    let path = preference(name)?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    std::fs::write(path, value).ok()
}

impl Tint {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if digits.len() != 6 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let rgb = u32::from_str_radix(digits, 16).ok()?;
        let [r, g, b] = [16, 8, 0].map(|shift| ((rgb >> shift) & 255u32) as f32 / 255.0);
        let v = r.max(g).max(b);
        let d = v - r.min(g).min(b);
        let h = if d == 0.0 {
            0.0
        } else if v == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if v == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        Some(Self {
            hsv: [h / 6.0, if v > 0.0 { d / v } else { 0.0 }, v],
            input: TextEdit::new(&format!("#{rgb:06X}")),
            error: "",
            preview: None,
        })
    }

    pub fn load() -> Self {
        preference("tint.txt")
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|value| Self::parse(&value))
            .unwrap_or_default()
    }

    fn rgb(&self) -> [f32; 3] {
        let [h, s, v] = self.hsv;
        [0.0, 4.0, 2.0].map(|k| {
            let wave = ((h * 6.0 + k) % 6.0 - 3.0).abs();
            v * (1.0 - s * (2.0 - wave).clamp(0.0, 1.0))
        })
    }

    fn color(&self) -> Color {
        if let Some(hex) = self.preview {
            return rune::color::hex(hex).unwrap();
        }
        let [r, g, b] = self.rgb().map(rune::color::srgb_decode);
        Color { r, g, b, a: 1.0 }
    }

    // Keep dark tints legible on graphite, preserving the exact swatch and hex.
    pub fn accent(&self) -> Color {
        let color = self.color();
        let luma = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
        color.mix(
            Color::WHITE,
            ((0.32 - luma) / (1.0 - luma).max(0.01)).max(0.0),
        )
    }

    pub fn monochrome(&self) -> bool {
        self.preview.map_or(self.hsv[1] == 0.0, |hex| hex == WHITE)
    }

    pub fn clear_preview(&mut self) {
        self.preview = None;
    }

    pub fn shader_rgb(&self) -> [f32; 3] {
        let c = self.accent();
        [c.r, c.g, c.b].map(rune::color::srgb_encode)
    }

    fn hex(&self) -> String {
        // Round directly in sRGB to avoid a second gamma conversion at byte boundaries.
        let [r, g, b] = self.rgb().map(|channel| (channel * 255.0).round() as u8);
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

pub fn load_motion() -> bool {
    preference("motion.txt")
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_none_or(|value| value.trim() != "off")
}

pub fn toggle_motion(st: &mut State) {
    st.animations = !st.animations;
    st.light = crate::mouse::Light::default();
    if st.brain_ui.dev {
        return;
    }
    let value = if st.animations { "on" } else { "off" };
    st.motion_save_failed = write_preference("motion.txt", value).is_none();
}

fn save(st: &mut State) {
    if st.brain_ui.dev {
        return;
    }
    let saved = write_preference("tint.txt", &st.tint.hex());
    st.tint.error = if saved.is_none() {
        "Could not save this tint."
    } else {
        ""
    };
}

fn choose(st: &mut State, value: &str) {
    if let Some(tint) = Tint::parse(value) {
        st.tint = tint;
        save(st);
    } else {
        st.tint.error = "Enter six hex digits.";
    }
}

// Hue strip and saturation/value field share a pixel-aligned selection ring.
const PICKER: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let strip = rune_param(3) > 0.5;
    let size = max(u_rune.size, vec2<f32>(1.0));
    let span = max(size - 18.0, vec2<f32>(1.0));
    let p = in.uv * size;
    let uv = clamp((p - 9.0) / span, vec2<f32>(0.0), vec2<f32>(1.0));
    let h = select(rune_param(0), uv.x, strip);
    let wave = abs(fract(h + vec3<f32>(0.0, 0.6666667, 0.3333333)) * 6.0 - 3.0);
    let hue = clamp(wave - 1.0, vec3<f32>(0.0), vec3<f32>(1.0));
    let rgb = select(mix(vec3<f32>(1.0), hue, uv.x) * (1.0 - uv.y), hue, strip);
    let pos = select(vec2<f32>(rune_param(1), 1.0 - rune_param(2)), vec2<f32>(rune_param(0), 0.5), strip);
    let d = abs(length(p - (pos * span + 9.0)) - 6.0);
    let edge = rgb * smoothstep(0.7, 2.6, d);
    return vec4<f32>(mix(vec3<f32>(1.0), edge, smoothstep(0.65, 1.55, d)), 1.0);
}
"#;

fn field(tint: &Tint, strip: bool) -> El {
    let [h, s, v] = tint.hsv;
    let shader = rune::ElementShader::new(rune::ShaderSpec::new(PICKER)).uniform_vec4([
        h,
        s,
        v,
        if strip { 1.0 } else { 0.0 },
    ]);
    el().key(if strip { "tint-hue" } else { "tint-field" })
        .label(if strip {
            "Hue"
        } else {
            "Saturation and brightness"
        })
        .w_full()
        .h(if strip { 22.0 } else { 160.0 })
        .clip_rounded(9.0)
        .on_drag(move |st: &mut State, d: &mut Drag, _: &mut Tx| {
            st.tint.clear_preview();
            let unit =
                |coord: f32, size: f32| ((coord - 9.0) / (size - 18.0).max(1.0)).clamp(0.0, 1.0);
            if strip {
                st.tint.hsv[0] = unit(d.x, d.w);
            } else {
                st.tint.hsv[1] = unit(d.x, d.w);
                st.tint.hsv[2] = 1.0 - unit(d.y, d.h);
            }
            st.tint.input = TextEdit::new(&st.tint.hex());
            st.tint.error = "";
            if d.phase == Phase::Up {
                save(st);
            }
        })
        .child(el().w_full().h_full().shader(shader))
}

pub fn picker(s: &State) -> El {
    let tint = &s.tint;
    let current = tint.hex();
    let mut presets = row().w_full().gap(7.0).flex_wrap();
    for hex in PRESETS {
        let selected = current == hex;
        let previewing = tint.preview == Some(hex);
        presets = presets.child(pressable(
            el().key(format!("tint-{hex}"))
                .role("button")
                .label(hex)
                .size(29.0, 29.0)
                .center()
                .radius(15.0)
                .border(1.5, if selected { ink() } else { Color::TRANSPARENT })
                .cursor(rune::Cursor::Pointer)
                .on_hover_change(move |st: &mut State, inside, _| {
                    if inside {
                        st.tint.preview = Some(hex);
                    } else if st.tint.preview == Some(hex) {
                        st.tint.clear_preview();
                    }
                })
                .on_press(move |st: &mut State| choose(st, hex))
                .child(
                    el().size(21.0, 21.0)
                        .scale(if previewing && !selected { 1.16 } else { 1.0 })
                        .radius(11.0)
                        .fill(rune::color::hex(hex).unwrap()),
                ),
        ));
    }
    let controls = col()
        .min_w(250.0)
        .grow(1.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(
                    el().size(36.0, 36.0)
                        .radius(10.0)
                        .fill(tint.color())
                        .border(1.0, line()),
                )
                .child(
                    col()
                        .gap(2.0)
                        .child(text("Interface tint").font(type_::TITLE).color(ink()))
                        .child(
                            text(
                                if let Some(hex) = tint.preview.filter(|&hex| hex != current) {
                                    format!("Preview {hex} · Click to apply")
                                } else {
                                    "Hover to preview · Click to apply".into()
                                },
                            )
                            .font(type_::LABEL)
                            .color(muted()),
                        ),
                ),
        )
        .child(presets)
        .child(
            row()
                .center_y()
                .gap(7.0)
                .child(
                    el().w(104.0)
                        .h(32.0)
                        .px(9.0)
                        .center_y()
                        .radius(7.0)
                        .fill(panel())
                        .border(1.0, line())
                        .child(
                            text_input(&tint.input, type_::BODY)
                                .key("tint-hex")
                                .label("Hex color")
                                .color(ink())
                                .w_full()
                                .single_line()
                                .on_edit(|st: &mut State| &mut st.tint.input)
                                .on_submit(|st: &mut State, _| {
                                    choose(st, &st.tint.input.text.clone())
                                }),
                        ),
                )
                .child(crate::accent_button(
                    s,
                    el().key("tint-apply")
                        .h(32.0)
                        .px(13.0)
                        .radius(7.0)
                        .center()
                        .on_press(|st: &mut State| choose(st, &st.tint.input.text.clone()))
                        .child(text("Apply").font(type_::LABEL).color(panel())),
                    false,
                    "tint-apply",
                ))
                .child(crate::controls::button(
                    s,
                    "tint-reset",
                    el().h(32.0)
                        .px(12.0)
                        .radius(7.0)
                        .center()
                        .fill(raised())
                        .on_press(|st: &mut State| choose(st, WHITE))
                        .child(text("Reset").font(type_::LABEL).color(ink())),
                )),
        )
        .child(
            text(if tint.error.is_empty() {
                "Dark tints are lightened for contrast."
            } else {
                tint.error
            })
            .font(type_::LABEL)
            .color(if tint.error.is_empty() { dim() } else { ink() })
            .w_full(),
        );
    row()
        .w_full()
        .gap(24.0)
        .flex_wrap()
        .center_y()
        .child(
            col()
                .min_w(235.0)
                .grow(1.5)
                .gap(12.0)
                .child(field(tint, false))
                .child(field(tint, true)),
        )
        .child(controls)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hovering_previews_color_without_modifying_picker_or_preference() {
        fn scene(s: &State, _: &mut rune::Cx<State>) -> El {
            col().size(800.0, 400.0).child(picker(s))
        }
        let mut state = State::default();
        state.brain_ui.dev = true;
        let mut rt = rune::Runtime::new(state, scene, (800.0, 400.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        let [x, y, w, h] = rt.presented("tint-#F5A3CC").unwrap().0;
        let (x, y) = (x + w * 0.5, y + h * 0.5);
        let initial = rt.state.tint.shader_rgb();
        rt.pointer_move(x, y);
        rt.frame(0.1);
        assert_ne!(rt.state.tint.shader_rgb(), initial);
        assert!(!rt.state.tint.monochrome());
        assert_eq!(rt.state.tint.hex(), WHITE);
        assert_eq!(rt.state.tint.input.text, WHITE);
        rt.pointer_leave();
        rt.frame(0.2);
        assert_eq!(rt.state.tint.shader_rgb(), initial);
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.pointer_leave();
        rt.frame(0.3);
        assert_eq!(rt.state.tint.hex(), "#F5A3CC");
        assert!(rt.state.tint.preview.is_none());
    }

    #[test]
    fn picker_tracks_pointer_and_presets_without_writing_demo_settings() {
        fn scene(s: &State, _: &mut rune::Cx<State>) -> El {
            col().size(800.0, 400.0).child(picker(s))
        }
        let mut state = State::default();
        state.brain_ui.dev = true;
        let mut rt = rune::Runtime::new(state, scene, (800.0, 400.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        for (i, key) in ["tint-hue", "tint-field", "tint-#BCA4FF", "tint-reset"]
            .iter()
            .enumerate()
        {
            let rect = rt.presented(key).unwrap().0;
            let x = rect[0] + rect[2] * 0.5;
            let y = rect[1] + rect[3] * 0.5;
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.1 * (i + 1) as f64);
            match i {
                0 => assert!((rt.state.tint.hsv[0] - 0.5).abs() < 0.01),
                1 => {
                    // The layout can place the pointer at a fractional pixel.
                    for (actual, expected) in rt.state.tint.rgb().into_iter().zip([0.25, 0.5, 0.5])
                    {
                        assert!((actual - expected).abs() <= 1.0 / 255.0);
                    }
                    assert_eq!(rt.state.tint.input.text, rt.state.tint.hex());
                }
                2 => assert_eq!(rt.state.tint.hex(), "#BCA4FF"),
                _ => assert_eq!(rt.state.tint.hex(), WHITE),
            }
        }
        choose(&mut rt.state, "oops");
        assert!(!rt.state.tint.error.is_empty());
        assert_eq!(rt.state.tint.hex(), WHITE);
    }

    #[test]
    fn hex_round_trips_and_invalid_values_are_rejected() {
        let midpoint = Tint {
            hsv: [0.5, 0.5, 0.5],
            ..Tint::default()
        };
        assert_eq!(midpoint.hex(), "#408080");
        for hex in PRESETS.into_iter().chain([
            "#000000", "#FFFFFF", "#123456", "#FF0000", "#00FF00", "#0000FF",
        ]) {
            assert_eq!(Tint::parse(hex).unwrap().hex(), hex);
        }
        for bad in ["12", "##123456", "red", "#0é000", "#12345678", "xx0000"] {
            assert!(Tint::parse(bad).is_none());
        }
        assert!(Tint::parse("000000").unwrap().accent().r > 0.3);
    }
}
