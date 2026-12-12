// A curved reflection over the control's own paint. Rune supplies straight
// sRGB here. Keep the source alpha and protect the text and icon contrast.
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let src = rune_sample_srgb(in.uv);
    let uv = in.uv;
    let size = max(u_rune.size, vec2<f32>(1.0));
    let p = uv * size;
    let point = vec2<f32>(rune_param(0), rune_param(1));
    let accent = vec3<f32>(rune_param(4), rune_param(5), rune_param(6));
    let radius = min(rune_param(7), 0.5 * min(size.x, size.y));
    let surface = rune_param(3);
    let light = surface == 1.0;
    let menu = surface == 2.0;

    // Bevels stay a point wide from small step buttons to a full popup.
    let q = abs(p - 0.5 * size) - 0.5 * size + radius;
    let d = radius - length(max(q, vec2<f32>(0.0))) - min(max(q.x, q.y), 0.0);
    let bevel = exp(-2.2 * abs(d - 1.1));
    let upper = 1.0 - smoothstep(0.0, 0.7, uv.y);
    let delta = p - point;
    let reach = exp(-dot(delta,delta) / select(1800.0, 5800.0, menu)) * rune_param(2);
    let brush = sin(p.y * 2.15 + p.x * 0.09 + sin(p.x * 0.39));
    let travel = sin(u_rune.time * 0.74) * rune_param(8);
    let u = (p.x + 0.46 * p.y) / max(size.x, 70.0);
    let sweep = u - 0.68 - travel * 0.22 - 0.09 * cos(uv.y * 3.9 + u * 4.0);
    let reflection = exp(-sweep * sweep * 38.0);
    let strand = 0.5 + 0.5 * cos(112.0 * sweep) * (1.0 - smoothstep(0.012, 0.025, fwidth(sweep)));
    let arcs = exp(-abs(sweep) * 7.0) * strand * strand;
    let ripple = click_wave(p).x;
    let shine = reach * (0.095 + 0.38 * bevel) + ripple * 0.72;
    let grain = brush * 0.005;
    var rgb = src.rgb;
    if light {
        let shade = 0.035 + 0.135 * uv.y + 0.035 * sin(7.0*u + travel);
        rgb *= 1.0 + grain - shade + reflection * 0.095 + arcs * 0.045
            + 0.13 * upper * bevel + shine;
    } else {
        let cool = mix(vec3<f32>(1.0), accent, 0.56);
        let shadow = 1.0 - smoothstep(0.27, 0.65, max(rgb.r,max(rgb.g,rgb.b)));
        let satin = 0.049 * upper + 0.051 * reflection + 0.025 * arcs + grain;
        let edge = (0.05 + upper * 0.18) * bevel;
        rgb += cool * shadow * (edge + satin * select(1.0, 0.38, menu) + shine);
        // A bank of fine curves runs through open lists and bends towards the pointer.
        if menu {
            let bend = 0.14 * cos(uv.y * 3.6 + travel) + 0.035 * reach;
            let arc = uv.x + 0.42 * uv.y - 0.72 + bend;
            let rib = pow(0.5 + 0.5 * cos(arc * min(size.x, 560.0) * 1.08), 5.0);
            let veil = exp(-arc * arc * 16.0) * (0.4 + 0.6 * upper);
            rgb += accent * veil * (0.023 + 0.062 * rib);
        }
    }
    return rune_from_srgb(vec4<f32>(mix(src.rgb, rgb, rune_param(9)), src.a));
}
