// The same front crosses adjacent layers in window space. Its crest narrows
// into a hairline while the second, softer wave catches up and fades.
fn click_wave(p: vec2<f32>) -> vec2<f32> {
    if rune_param(15) < 0.5 { return vec2<f32>(0.0); }
    let t = rune_param(14);
    let radius = 196.0 * t * (2.0 - t);
    let d = length(p - vec2<f32>(rune_param(12), rune_param(13))) - radius;
    let fade = (1.0 - t) * (1.0 - t);
    let crest = exp(-0.15 * d * d);
    let second = exp(-0.028 * (d + 14.0) * (d + 14.0));
    let swell = exp(-0.0025 * d * d);
    return vec2<f32>(0.18 * crest + 0.06 * second + 0.055 * swell, d * swell) * fade;
}
