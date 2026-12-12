// Modulate the existing accent, retaining rounded edges and the control's alpha.
// Only the active navigation item opts into the animation clock.
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let source = rune_sample(in.uv);
    let v = in.uv.x + 0.13 * in.uv.y;
    let wave = 0.5 + 0.5 * cos(v * 4.6 - u_rune.time * 1.15);
    let shade = 0.04 + 0.14 * in.uv.y + 0.12 * wave * wave;
    return vec4<f32>(source.rgb * (1.0 - shade), source.a);
}
