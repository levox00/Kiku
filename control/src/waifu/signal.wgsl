// Five rounded audio bars. The surrounding surface stays completely clear.
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let p = (in.uv - 0.5) * 22.0;
    let i = clamp(round(p.x / 4.4), -2.0, 2.0);
    let voice = rune_param(3);
    let wave = 0.5 + 0.5 * sin(u_rune.time * 9.0 + i * 1.6);
    let h = (1.0 - abs(i) * 0.28) * (3.4 + voice * (1.8 + 4.5 * wave));
    let d = length(vec2<f32>(p.x - i * 4.4, max(0.0, abs(p.y) - h)));
    let tint = vec3<f32>(rune_param(0),rune_param(1),rune_param(2));
    return rune_from_srgb(vec4<f32>(tint, 1.0 - smoothstep(0.8, 1.8, d)));
}
