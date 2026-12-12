// Graphite satin. The strands follow y² = x² (1 − x²) with a 30° tilt.
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let size = max(u_rune.size,vec2<f32>(1.0));
    let px = size * uv;
    let t = u_rune.time * rune_param(3);
    let active_session = rune_param(7);
    let tint = vec3<f32>(rune_param(4),rune_param(5),rune_param(6));
    let ink = mix(vec3<f32>(0.995,0.99,0.98),tint,0.68);
    let cursor = vec2<f32>(rune_param(0),rune_param(1));
    let reach = rune_param(2)*exp(-dot(px-cursor,px-cursor)/28000.0);
    let center = vec2<f32>(size.x*mix(0.777,0.80,active_session),size.y*0.50);
    let pull = (cursor-center)*exp(-dot(cursor-center,cursor-center)/62000.0)*rune_param(2);
    let unit = min(size.x*0.165,size.y*0.413);
    let p = (px-center-0.09*pull)/unit;
    let opacity = smoothstep(410.0,720.0,size.x);
    let contrast = 0.072+0.928*opacity;
    let u = (px.x-center.x)/size.y;
    let a = uv.y-0.48+0.115*sin(u*2.7+t*0.21)+u*0.14;
    let silk = exp(-10.0*a*a);
    let shine = exp(-6.0*(a+0.4)*(a+0.4));
    let haze = exp(-0.74*dot(p,p));
    let grain = fract(52.982 * fract(dot(floor(px),vec2<f32>(0.06711056,0.00583715))))-0.5;
    var glow = 0.0;
    var mist = 0.0;
    if abs(p.x)<2.2 && active_session<0.5 {
        let q = vec2<f32>(0.8660254*p.x-0.5*p.y,0.5*p.x+0.8660254*p.y);
        let phase = t*(0.78+0.37*active_session);
        for (var i=0;i<17;i=i+1){
            let h = f32(i)/8.0-1.0;
            let x = q.x/(1.0+h*0.076);
            let xy = x*x;
            let wave = 0.32*cos(3.2*x-phase*0.64+0.65*h);
            let y = (q.y-h*(0.065+0.05*sin(5.2*x-phase+0.48*h)))/(1.0+h*(0.102+0.25*wave));
            let f = y*y-xy*(1.0-xy);
            let grad = max(length(vec2<f32>(4.0*xy*x-2.0*x,2.0*y)),0.028);
            let d = abs(f)*unit/grad;
            let intensity = 0.5+0.5*cos(x*4.5-phase*1.35+h*2.3+2.55*y);
            let beam = (0.28+0.7*intensity*intensity)*(1.12-0.62*abs(h));
            glow += (exp(-2.2*d*d)+0.13*exp(-0.37*d))*beam;
            mist += exp(-d*0.08)*beam;
        }
    }
    let body = clamp(glow*0.57,0.0,1.0)*contrast;
    var light = 0.055+0.053*(1.0-uv.y)+0.019*grain;
    light += (silk*0.055+shine*0.068)*smoothstep(0.0,0.85,uv.x);
    light += 0.062*reach+mix(0.115*contrast,0.27,active_session)*haze;
    let strand = 0.020*(0.5+0.5*cos(149.0*a))*smoothstep(0.10,0.72,uv.x)*exp(-2.7*a*a);
    var rgb = vec3<f32>(light)+ink*(body+0.022*mist*contrast+strand+0.038*silk*uv.x);
    if rune_param(11)>0.5 {
        let age = rune_param(10);
        let d = length(px-vec2<f32>(rune_param(8),rune_param(9)))-196.0*age*(2.0-age);
        rgb += ink*0.14*exp(-0.048*d*d)*(1.0-age);
    }
    return rune_from_srgb(vec4<f32>(min(rgb,vec3<f32>(1.0)),1.0));
}
