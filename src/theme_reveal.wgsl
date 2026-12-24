// The window as it was, with a hole in it: everything within `front` of the control that chose the
// theme is gone, and the new theme shows through. The hole is the control's own rounded rect grown
// outwards by the same amount on every side, so its corners stay concentric with the control's.
//
// Params: 0..3 the control's left, top, right, bottom (shares of the window)
//         4 its corner radius (share of the window's width)
//         5 front: 0 the control itself, 1 the window's furthest corner

fn outside(from_centre: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let q = abs(from_centre) - half + r;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = u_rune.pixel_size;
    let lo = vec2<f32>(rune_param(0u), rune_param(1u)) * size;
    let hi = vec2<f32>(rune_param(2u), rune_param(3u)) * size;
    let centre = (lo + hi) * 0.5;
    let half = (hi - lo) * 0.5;
    let r = min(rune_param(4u) * size.x, min(half.x, half.y));
    let furthest = outside(max(centre, size - centre), half, r) + 1.0;
    let kept = clamp(outside(in.uv * size - centre, half, r) - furthest * rune_param(5u) + 0.5, 0.0, 1.0);
    return rune_sample(in.uv) * kept;
}
