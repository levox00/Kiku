// A soft travelling reflection across the active navigation item.
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let v = in.uv.x + 0.13 * in.uv.y;
    let wave = 0.5 + 0.5 * cos(v * 4.6 - u_rune.time * 1.15);
    let alpha = 0.04 + 0.14 * in.uv.y + 0.12 * wave * wave;
    return vec4<f32>(vec3<f32>(0.0), alpha);
}
