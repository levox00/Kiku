// The control point sits on the perpendicular bisector, so the distance
// along the chord is exactly the quadratic Bezier's parameter.
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let a = vec2<f32>(rune_param(0), rune_param(1));
    let delta = vec2<f32>(rune_param(2), rune_param(3));
    let len = max(1.0, length(delta));
    let axis = delta / len;
    let p = in.uv * u_rune.size - a;
    let u = clamp(dot(p, axis) / len, 0.0, 1.0);
    let perp = dot(p, vec2<f32>(-axis.y, axis.x));
    let d = abs(perp - 2.0 * u * (1.0 - u) * rune_param(8));
    let phase = fract(u_rune.time * rune_param(9) + rune_param(10));
    let distance = (u - phase) * len;
    let falloff = exp(-0.0022 * distance * distance);
    let gleam = exp(-0.3 * d * d) * falloff;
    let glow = exp(-0.023 * d * d) * falloff;
    let fade = smoothstep(0.06, 0.24, min(u, 1.0 - u));
    let tint = vec3<f32>(rune_param(4), rune_param(5), rune_param(6));
    let alpha = min(1.0, (0.90 * gleam + 0.23 * glow) * fade * rune_param(7));
    return vec4<f32>(mix(tint, vec3<f32>(1.0), 0.32 * gleam) * alpha, alpha);
}
