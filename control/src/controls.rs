//! Shared paint and motion for Kiku controls. The button keeps its own
//! label, hit target and activation handler, even without shader support.
use super::*;
use rune::{Color, ElementShader, ShaderSpec};

#[derive(Clone, Copy)]
pub(super) enum Finish {
    Graphite,
    Accent,
    Menu,
}

pub(super) fn finish(
    s: &State,
    key: &str,
    surface: Finish,
    radius: f32,
    idle: bool,
) -> ElementShader {
    shader(s, mouse::local(s, key), surface, radius, idle, 1.0)
}

fn shader(
    s: &State,
    spot: mouse::Spot,
    surface: Finish,
    radius: f32,
    idle: bool,
    weight: f32,
) -> ElementShader {
    let [r, g, b] = s.tint.shader_rgb();
    let mode = match surface {
        Finish::Graphite => 0.0,
        Finish::Accent => 1.0,
        Finish::Menu => 2.0,
    };
    // Only the active navigation item and the open popup use a clock.
    ElementShader::new(ShaderSpec::new(concat!(
        include_str!("ripple.wgsl"),
        "\n",
        include_str!("control.wgsl")
    )))
    .uniform_vec4([spot.xy[0], spot.xy[1], spot.strength, mode])
    .uniform_vec4([r, g, b, radius])
    .uniform_vec4([if idle { 1.0 } else { 0.0 }, weight, 0.0, 0.0])
    .uniform_vec4(spot.ripple)
    .clock(idle)
}

pub(crate) fn pressable(e: El) -> El {
    e.cursor(rune::Cursor::Pointer)
        .motion(motion::SNAPPY)
        .hover_motion(
            Curve::tween(0.13, Easing::EASE_OUT),
            Curve::tween(0.24, Easing::EASE_OUT),
        )
        .press_motion(Curve::tween(0.07, Easing::EASE_OUT), motion::SNAPPY)
        .hover(ink().alpha(0.055))
        .hover_border(ink().alpha(0.32))
        .press(ink().alpha(0.105))
        .press_border(ink().alpha(0.48))
        .press_scale(0.973)
        .press_offset(0.0, 0.7)
}

// Named buttons can also follow the pointer using the last presented bounds.
pub(super) fn button(s: &State, key: &str, e: El) -> El {
    let accent = s.tint.accent();
    pressable(e.key(key))
        .fill(oklch(0.222, 0.0, 0.0))
        .border(1.0, rim())
        .hover_border(accent.alpha(0.46))
        .press_border(accent.alpha(0.70))
        .focus_ring(1.5, 2.0, accent)
        .shader(finish(s, key, Finish::Graphite, 8.0, false))
}

pub(super) fn accent_button(s: &State, e: El, idle: bool, key: &str) -> El {
    let tint = s.tint.accent();
    pressable(e)
        .fill(tint)
        .border(1.0, ink().alpha(0.28))
        .hover(Color::WHITE.alpha(0.12))
        .press(base().alpha(0.14))
        .focus_ring(1.5, 2.0, tint)
        .shader(finish(s, key, Finish::Accent, 9.0, idle))
}

pub(super) fn tab(s: &State, key: &str, active: bool, e: El) -> El {
    if active {
        accent_button(s, e.key(key), false, key)
    } else {
        button(s, key, e).fill(panel())
    }
}

// Dense grids and toolbars share the panel's texture. Give only nearby
// keys an extra shader pass, blending it into their static bevel.
pub(super) fn compact(s: &State, key: &str, active: bool, e: El) -> El {
    let tint = s.tint.accent();
    let (a, b, finish) = if active {
        (tint, tint.mix(base(), 0.20), Finish::Accent)
    } else {
        (raised(), panel(), Finish::Graphite)
    };
    let control = pressable(e.key(key))
        .gradient(a, b)
        .border_gradient(1.0, rim(), line())
        .hover_border(tint.alpha(0.5))
        .focus_ring(1.5, 2.0, tint);
    let spot = mouse::local(s, key);
    if spot.strength > 0.0
        && let Some([_, _, w, h]) = rune::memo::window_layout(key)
    {
        let amount = spot.proximity([w * 0.5, h * 0.5], [w * 0.5 + 70.0, h * 0.5 + 48.0]);
        if amount > 0.003 {
            return control.shader(shader(s, spot, finish, 7.0, false, amount));
        }
    }
    control
}

pub(super) fn popover(motion: bool) -> Transition {
    if motion {
        Transition::opacity()
            .combined(Transition::scale(0.965))
            .combined(Transition::offset(0.0, -5.0))
    } else {
        Transition::none()
    }
}

pub(super) static CHEVRON: Icon = Icon {
    name: "select-chevron",
    view: 16.0,
    body: r#"<path d="M3 6l5 5 5-5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub(super) static CHECK: Icon = Icon {
    name: "select-check",
    view: 16.0,
    body: r#"<path d="M2.5 8l3.6 3.5L13.5 4" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8"/>"#,
};
pub(super) static REFRESH: Icon = Icon {
    name: "refresh-status",
    view: 16.0,
    body: r#"<path d="M13.5 6A5.7 5.7 0 1 0 13 11M13.5 2.5V6H10" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub(super) static CPU: Icon = Icon {
    name: "cpu-die",
    view: 16.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.15" stroke-linecap="round"><rect x="3" y="3" width="10" height="10" rx="2"/><rect x="5.6" y="5.6" width="4.8" height="4.8" rx=".7"/><path d="M6 1v2m4-2v2M6 13v2m4-2v2M1 6h2M1 10h2M13 6h2M13 10h2"/></g>"#,
};
pub(super) static GPU: Icon = Icon {
    name: "gpu-card",
    view: 16.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.15"><rect x="1.3" y="3.3" width="13.4" height="8.6" rx="1.5"/><circle cx="10.6" cy="7.6" r="2.1"/><path d="M3.3 6.4h3m-3 2.4h3M4 13.8h7"/></g>"#,
};
pub(super) static AUTO: Icon = Icon {
    name: "auto-spark",
    view: 16.0,
    body: r#"<path d="M6.5 2.5C7 6.8 8 8 12 8.5c-4 .5-5 1.5-5.5 5.5C6 10 5 9 1 8.5c4-.5 5-1.7 5.5-6ZM12.3 1v4.4m-2.2-2.2h4.4" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round" stroke-linecap="round"/>"#,
};
