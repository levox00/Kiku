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
    let delta = in.uv * size - vec2<f32>(rune_param(0), rune_param(1));
    let trail = vec2<f32>(rune_param(8), rune_param(9));
    let speed = length(trail) / 110.0;
    let banner = rune_param(7) > 0.5;
    let radius = select(clamp(size.y * 0.34, 134.0, 260.0), 122.0, banner);
    let influence = exp(-dot(delta, delta) / (radius * radius)) * rune_param(2);
    // Pull both folds toward the light. The travelling crease relaxes after a stop.
    let wave = click_wave(in.uv * size);
    let grab = vec2<f32>(rune_param(10), rune_param(11));
    let stretch = select(0.0, exp(-delta.x * delta.x / 55000.0), banner);
    let pull = (delta * 0.41 - trail * 0.26) * influence - grab * stretch
        + vec2<f32>(0.36, 0.62) * wave.y;
    let x = in.uv.x + pull.x / size.x;
    // Keep the fabric anchored at both edges even on a short banner.
    // Compress large pulls gradually so that the lines never hit a hard cap.
    let dy = pull.y / size.y;
    let anchor = 4.0 * in.uv.y * (1.0 - in.uv.y);
    let y = in.uv.y + select(dy, 0.235 * tanh(dy / 0.235) * anchor, banner);
    let uv = vec2<f32>(x, y);
    let t = u_rune.time * rune_param(3) * 0.54;
    let tint = vec3<f32>(rune_param(4), rune_param(5), rune_param(6));
    let phase = x * 12.0 - t;
    var light = 0.0;
    var glow = 0.0;
    if banner {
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
        glow = 0.012 + 0.03 * exp(-9.0 * dot(uv - 0.5, uv - 0.5));
    }
    // A soft wake stretches along the latest movement. Fine curved lines stay
    // in the background, including in the space between the two corner folds.
    let dir = trail / max(length(trail), 1.0);
    let p = delta + trail * 0.55;
    let along = dot(p, dir);
    let across = dot(p, vec2<f32>(-dir.y, dir.x));
    let arc = across + along * along * 0.0019;
    let wake = exp(-along * along / 16600.0 - arc * arc / 2400.0) * speed * rune_param(2);
    let filaments = pow(0.5 + 0.5 * cos(arc * 0.64 + 0.018 * along), 4.0);
    light *= 1.0 + influence * select(0.95, 0.36, banner);
    glow += influence * (0.047 + 0.038 * influence) + wake * (0.035 + 0.066 * filaments);
    glow += wave.x;
    // Roll the brightest strands off gently where two folds cross.
    let peak = max(light + glow - 0.62, 0.0);
    light -= influence * peak * peak / (0.28 + peak);
    return vec4<f32>(vec3<f32>(0.028) + tint * (glow + light), 1.0);
}
