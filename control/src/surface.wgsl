// The light moves slowly over fixed grain. Keep text and controls in a
// separate layer so contrast and glyph edges are independent of the shader.
fn grain(p: vec2<f32>) -> f32 {
    return fract(52.982 * fract(dot(floor(p), vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = max(u_rune.size, vec2<f32>(1.0));
    let tint = vec3<f32>(rune_param(0), rune_param(1), rune_param(2));
    let radius = rune_param(3);
    let side = rune_param(4);
    let uv = in.uv;
    let p = uv * size;
    let delta = p - vec2<f32>(rune_param(5), rune_param(6));
    let trail = vec2<f32>(rune_param(8), rune_param(9));
    let reach = exp(-dot(delta, delta) / 24800.0) * rune_param(7);
    let bend = (delta.y + 0.38 * delta.x - trail.y) * reach;
    let x = select(uv.x, 1.0 - uv.x, side < 0.0) + bend * 0.0016;
    let t = u_rune.time * 0.28;
    let drift = 0.055 * sin(t) + 0.024 * sin(1.7 * t);
    var light = 0.0;
    if abs(side) > 0.5 {
        // Curved reflections run along the outside edge of each sidebar.
        let y = uv.y + drift;
        let edge = x + 0.42 * sin(y * 6.0 + 1.35) + 0.24 * y;
        let falloff = exp(-2.2 * x);
        let glint = exp(-5.0 * abs(edge - 0.28));
        let filaments = 0.5 + 0.5 * cos(edge * 61.0);
        let sheen = 0.5 + 0.5 * cos(7.5 * y - 2.8 * x + 0.5);
        light = 0.013 + 0.045 * sheen + 0.055 * falloff
            + glint * (0.057 + 0.042 * filaments) * (0.32 + 0.68 * falloff);
    } else {
        // Soft diagonal highlights scale with the panel, including shallow toolbars.
        let v = x + 0.12 * uv.y + 0.035 * sin(uv.y * 3.2);
        let reflection = exp(-7.0 * abs(v - 0.84));
        let brush = 0.5 + 0.5 * cos(0.75 * p.y + 0.06 * p.x);
        light = 0.012 + 0.043 * (1.0 - uv.y) + 0.020 * (1.0 - x)
            + reflection * (0.055 + 0.014 * brush);
    }
    // Leave the native hairline and rounded corners visible.
    let q = abs(p - 0.5 * size) - 0.5 * size + radius;
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    // A grazing reflection traces only the nearest stretch of the panel rim.
    let rim = exp(-0.49 * abs(d + 2.0));
    let shine = exp(-dot(delta, delta) / 4600.0);
    light += reach * (0.046 + 0.06 * shine + 0.34 * rim);
    light += click_wave(p).x * (0.52 + 0.95 * rim);
    let base = 0.036 + grain(in.pos.xy) * 0.019;
    let color = vec3<f32>(base) + tint * light;
    let alpha = 1.0 - smoothstep(-1.6, -0.6, d);
    return vec4<f32>(color * alpha, alpha);
}
