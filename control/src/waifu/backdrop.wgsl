// Fine satin folds behind the avatar. Filter the thread spacing in screen
// space so a narrow pane or a fold turning edge-on does not produce moiré.
fn fold(y: f32, a: f32, b: f32, phase: f32) -> f32 {
    let v = (y - min(a, b)) / max(abs(b - a), 0.001);
    let threads = v * 24.0;
    let footprint = max(fwidth(threads), 0.001);
    let d = abs(fract(threads + 0.5) - 0.5);
    let line = 1.0 - smoothstep(0.0, footprint, d);
    let weave = mix(line, 0.35, smoothstep(0.25, 0.7, footprint));
    let edge = 1.0 - smoothstep(0.37, 0.52, abs(v - 0.5));
    let shine = 0.5 + 0.5 * cos(phase + 3.2 * v);
    return edge * (0.18 + weave) * (0.28 + 0.72 * shine * shine);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = max(u_rune.size, vec2<f32>(1.0));
    let px = in.uv * size;
    let t = u_rune.time * rune_param(7) * 0.23;
    let tint = vec3<f32>(rune_param(4), rune_param(5), rune_param(6));
    let delta = px - vec2<f32>(rune_param(0), rune_param(1));
    let trail = vec2<f32>(rune_param(8), rune_param(9));
    let reach = exp(-dot(delta, delta) / 38000.0) * rune_param(2);
    let wave = click_wave(px);

    // Keep the spotlight centred on the model. Only the fabric follows the mouse.
    let p = (px - size * vec2<f32>(0.5, 0.41)) / size.y;
    let halo = exp(-5.4 * p.x * p.x - 3.3 * p.y * p.y);
    let bend = (0.19 * delta - 0.14 * trail) * reach;
    let uv = (px + bend + vec2<f32>(0.0, wave.y * 0.55)) / size;
    let x = uv.x;
    let sweep = 0.51 - 0.27 * (x - 0.5);
    let a = sweep + 0.16 * sin(7.7 * x - 0.36 * sin(t) + 1.2);
    let b = sweep + 0.22 * sin(6.6 * x + 0.48 * cos(t) - 0.65);
    let c = sweep + 0.14 * sin(9.2 * x + 0.51 * sin(0.7 * t) + 0.2);
    let silk = fold(uv.y, a, b, x * 10.0 - t) + 0.54 * fold(uv.y, b, c, x * 14.0 + t);
    let sides = smoothstep(0.06, 0.35, abs(x - 0.5)) * smoothstep(240.0, 670.0, size.x);

    // The full model's baseline sits 92 points above the bottom controls.
    let floor_y = (px.y - size.y + 92.0) / size.y;
    let pool = exp(-8.0 * p.x * p.x - 115.0 * floor_y * floor_y);
    let shadow = exp(-56.0 * p.x * p.x - 2700.0 * floor_y * floor_y);
    let grain = fract(52.982 * fract(dot(floor(in.pos.xy), vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    let light = 0.038 + 0.018 * grain + 0.024 * (1.0 - in.uv.y);
    let glow = (0.19 + 0.012 * sin(t)) * halo + 0.11 * pool - 0.115 * shadow;
    let sheen = silk * sides * (0.17 + 0.09 * reach) + 0.050 * reach + 0.56 * wave.x;
    let color = vec3<f32>(light) + mix(vec3<f32>(1.0), tint, 0.72) * glow + tint * sheen;
    return rune_from_srgb(vec4<f32>(color, 1.0));
}
