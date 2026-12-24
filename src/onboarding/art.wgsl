// The shore behind the first run, on the dots a new chat's background is drawn with. The picture
// is the element's own subtree; this chooses which dots of it show. Bare cells are left clear, so
// the window's own ground (glass or not) is what lies between them.
//
// Params (rune_param index):
//  0 aside    0 the whole window, 1 only beside the card
//  1 filled   how far the picture has come up beside the card, 0..1
//  2 there    how much of it has arrived since the window opened, 0..1
//  3 opening  1 while it is headed for the whole window, else 0
//  4..6 ground colour (linear)
//  7 side     where the card's left edge rests (pt)
//  8 focus    what stays in the middle beside the card (share of the picture's width)
//  9 pitch    the dots' (pt)
// 10 dark     1 or 0
// 11 shape    the picture's width over its height

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash12(i);
    let b = hash12(i + vec2<f32>(1.0, 0.0));
    let c = hash12(i + vec2<f32>(0.0, 1.0));
    let d = hash12(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn bayer2(a: vec2<f32>) -> f32 {
    let f = floor(a);
    return fract(f.x / 2.0 + f.y * f.y * 0.75);
}
fn bayer8(a: vec2<f32>) -> f32 {
    return (bayer2(0.25 * a) * 0.25 + bayer2(0.5 * a)) * 0.25 + bayer2(a);
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The whole window: bare behind the words in the middle, gathering toward the edges.
fn whole(pt: vec2<f32>, size: vec2<f32>) -> f32 {
    let uv = pt / size;
    let e = length((pt - size * vec2<f32>(0.5, 0.47)) / vec2<f32>(min(340.0, size.x * 0.46), 168.0));
    let ground = smoothstep(0.72, 0.96, uv.y);
    var away = max(smoothstep(0.9, 2.6, e), ground);
    // The noise can't reach further than this, nor bend what's whole already.
    if (e > 1.0 && e < 3.3 && ground < 1.0) {
        let bend = (vnoise(pt / 190.0 + 3.7) - 0.5) * 0.9 + (vnoise(pt / 71.0) - 0.5) * 0.4;
        away = max(smoothstep(0.9, 2.6, e + bend * smoothstep(1.0, 1.9, e) * (1.0 - ground)), ground);
    }
    return away * mix(0.45, 1.4, smoothstep(0.0, 1.25, uv.x * 0.5 + uv.y * 0.95));
}

// Beside the card: up from the bottom as setup goes on, thinning out at both ends so the
// wordmark's line and the name stay on bare ground.
fn beside(pt: vec2<f32>, size: vec2<f32>, side: f32, filled: f32) -> f32 {
    let y = pt.y / size.y;
    let bend = (vnoise(pt / 120.0 + 9.1) - 0.5) * 0.30 + (vnoise(pt / 47.0) - 0.5) * 0.14;
    let top = 0.64 - 0.70 * filled;
    var up = smoothstep(top, top + 0.42, y + bend * (1.0 - smoothstep(0.75, 1.0, y)));
    // The last step shows all of it.
    up = mix(up, 1.0, smoothstep(0.75, 1.0, filled));
    let foot = 1.0 - smoothstep(size.y - 132.0, size.y - 48.0, pt.y + bend * 90.0);
    let head = smoothstep(56.0, 150.0, pt.y + bend * 90.0);
    return up * 1.35 * foot * head;
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let aside = rune_param(0u);
    let there = rune_param(2u);
    let side = rune_param(7u);
    let size = max(u_rune.size, vec2<f32>(1.0));
    let pt = in.uv * size;
    // Nothing is drawn where the card covers it. It leads the card a little while that moves.
    let edge = mix(mix(size.x, side, aside) + 48.0 * (1.0 - aside), size.x, rune_param(3u));
    if (pt.x > edge || there <= 0.0) {
        return vec4<f32>(0.0);
    }
    let dark = rune_param(10u) > 0.5;
    let ground = rune_linear_to_srgb(vec3<f32>(rune_param(4u), rune_param(5u), rune_param(6u)));

    let scale = max(u_rune.scale, 1.0);
    let cell = max(round(rune_param(9u) * scale), 2.0);
    let px = pt * scale;
    let id = floor(px / cell);
    let mid = (id + 0.5) * cell / scale;
    // The dots keep their places and the picture moves under them.
    let across = side / size.x;
    let middle = 0.5 + (rune_param(8u) - 0.5) * max(1.0, rune_param(11u) * size.y / size.x);
    let over = vec2<f32>(clamp(middle - across * 0.5, 0.0, max(1.0 - across, 0.0)) * aside, 0.0);
    // Past the picture's own side, only for the moment the card takes to cover it, its last column.
    let past = max(mid.x / size.x + over.x - 0.998, 0.0);
    let at = mid / size + over - vec2<f32>(past, 0.0);
    let reach = cell * 0.25 / scale / size;
    let tone = (rune_sample_srgb(at + reach).rgb + rune_sample_srgb(at - reach).rgb
        + rune_sample_srgb(at + vec2<f32>(reach.x, -reach.y)).rgb + rune_sample_srgb(at + vec2<f32>(-reach.x, reach.y)).rgb) * 0.25;

    var field = mix(whole(mid, size), beside(mid, size, side, rune_param(1u)), smoothstep(0.0, 1.0, aside));
    // It arrives in slow patches, the bottom first.
    let turn = vnoise(mid / 160.0 + 21.3) * 0.5 + (1.0 - mid.y / size.y) * 0.5;
    field = field * smoothstep(turn * 0.6, turn * 0.6 + 0.4, there);

    let form = clamp(abs(luma(tone) - luma(ground)) * 1.7, 0.0, 1.0);
    let level = clamp(field * (0.5 + 1.15 * form) + field * field * 0.4, 0.0, 1.0);
    let threshold = bayer8(id) * 0.94 + 0.03;
    let d = abs(px - (id + 0.5) * cell);
    let from_mid = max(d.x, d.y);
    let half = cell * 0.5;
    let dot = clamp(round(half * (0.2 + 1.15 * smoothstep(0.02, 0.62, level) + 0.5 * (level - threshold))), 1.0, half);
    let gap = floor(half * clamp((threshold - level) * 3.0, 0.0, 1.0) + 0.5);
    var shown = false;
    if (level > threshold) {
        shown = from_mid <= dot;
    } else {
        shown = level > 0.5 && from_mid > gap;
    }
    if (!shown) {
        return vec4<f32>(0.0);
    }
    let solid = smoothstep(0.55, 0.95, level);
    let rgb = mix(tone * select(1.0, 1.28, dark), rune_sample_srgb(in.uv + over - vec2<f32>(past, 0.0)).rgb, solid);
    return rune_from_srgb(vec4<f32>(rgb, 1.0));
}
