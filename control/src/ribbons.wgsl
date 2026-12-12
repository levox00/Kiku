// A ruled surface between two waves. Filter the lines in screen space as
// the ribbon twists edge-on, so a moving fold does not flicker at small sizes.
fn silk(y: f32, a: f32, b: f32, count: f32, phase: f32) -> f32 {
    let v = (y - min(a, b)) / max(abs(b - a), 0.001);
    let angle = v * count;
    let footprint = max(fwidth(angle), 0.001);
    let dist = abs(fract(angle + 0.5) - 0.5);
    let strand = 1.0 - smoothstep(0.0, footprint * 0.95, dist);
    let filtered = mix(strand, 0.42, smoothstep(0.28, 0.75, footprint));
    let envelope = 1.0 - smoothstep(0.41, 0.51, abs(v - 0.5));
    let gloss = 0.5 + 0.5 * cos(phase + 3.2 * v);
    return envelope * (0.055 + filtered) * (0.24 + 0.76 * gloss * gloss);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = max(u_rune.size, vec2<f32>(1.0));
    let delta = (in.uv * size - vec2<f32>(rune_param(0), rune_param(1))) / size.y;
    let influence = exp(-dot(delta, delta) * 11.0) * rune_param(2);
    let uv = in.uv - delta * influence * 0.24 * size.y / size;
    let x = uv.x;
    let y = uv.y;
    let t = u_rune.time * rune_param(3) * 0.54;
    let tint = vec3<f32>(rune_param(4), rune_param(5), rune_param(6));
    let phase = x * 12.0 - t;
    var light = 0.0;
    var glow = 0.0;
    if rune_param(7) > 0.5 {
        let a = 0.46 + 0.35 * sin(phase + 0.5 * cos(t)) + 0.075 * cos(17.0 * x + t);
        let b = 0.49 + 0.32 * sin(8.0 * x + 0.74 * t - 0.7);
        let c = 0.54 + 0.29 * sin(phase + 2.4 + sin(0.67 * t));
        let fade = smoothstep(0.26, 0.62, x) * smoothstep(170.0, 340.0, x * size.x);
        light = fade * (silk(y, a, b, 23.0, phase + 1.8) + 0.7 * silk(y, b, c, 18.0, 9.0 * x + t));
        glow = 0.046 + 0.10 * fade * exp(-12.0 * (y - b) * (y - b));
    } else {
        // Keep the centre of the graph clear. The folds gather at opposite corners.
        let a = 0.14 - 0.44 * x + 0.075 * sin(x * 9.0 + t);
        let b = 0.44 - 1.05 * x + 0.09 * sin(x * 7.0 - t);
        let c = 1.11 - 0.30 * x + 0.09 * sin(phase + 1.8);
        let d = 2.0 - 1.32 * x + 0.095 * cos(x * 9.0 + t);
        light = 0.20 * (silk(y, a, b, 28.0, phase - 1.2) + silk(y, c, d, 29.0, phase + 1.3));
        glow = 0.012 + 0.019 * influence + 0.03 * exp(-9.0 * dot(uv - 0.5, uv - 0.5));
    }
    return vec4<f32>(vec3<f32>(0.028) + tint * (glow + light), 1.0);
}
