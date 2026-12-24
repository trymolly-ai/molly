// Molly's chat background, live: the prepared picture (its texture is the element's own
// subtree) shaded each frame for motion, the pointer and the finish. Everything that costs is
// done once on the CPU (`backdrop.rs::prepare`); this only moves and tints what's there.
//
// Params (rune_param index):
//  0 time (s, driven by Molly's clock, frozen under Reduce motion)
//  1 motion kind   0 none, 1 mist (banks crossing), 2 flow (warp), 3 breathe
//  2 motion amount 0..1
//  3,4 pointer (element uv, <0 when away)
//  5 pointer kind  0 none, 1 spotlight, 2 reveal, 3 lens (magnify), 4 parallax
//  6 pointer amount 0..1 (eased in and out by Molly)
//  7 pointer radius (pt)
//  8 grain amount 0..0.2
//  9 tint mix 0..1
// 10..12 tint shadow rgb (linear)   13..15 tint highlight rgb (linear)
// 16 vignette 0..1
// 17 how far through its life the last ripple is (0..1; <0 none)   18,19 ripple centre (uv)   20 unused
// 21 dark (1) or light (0)
// 22..24 card colour (linear)   25 edge veil (0..1): drawn here, over the picture, so Reveal
//    can open it under the pointer. The reading column's wash is a separate layer above.
// 26 the column's half-width plus feather (share of the card)
// 27 dots: 0 none, 1 clear behind the reading column, 2 clear behind a new chat's heading and
//    box, 3 a small preview (nothing kept clear)   28 the dots' pitch (pt)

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

// How thick the mist is at `pt`, 0 (clear) to 1. Banks lie long and low, roll as they go, and
// cross the picture on a wind from the left; wisps inside them move at their own pace.
fn mist(pt: vec2<f32>, t: f32) -> f32 {
    var bank = vec2<f32>(pt.x / 430.0 - t * 0.045, pt.y / 135.0);
    bank.y = bank.y + 0.4 * sin(bank.x * 1.8 + t * 0.06);
    let wisp = vec2<f32>(bank.x * 2.3 + t * 0.025, bank.y * 2.8 + 4.1);
    return smoothstep(0.36, 0.76, vnoise(bank) * 0.7 + vnoise(wisp) * 0.3);
}

// The water where a pebble went in `away` points off, `through` its life (0..1): the slope of
// its surface, about -1 to 1. The front slows as it spreads, the way a ring on a pond does; a few
// crests follow it, drawing further apart, and the pond behind them is already still.
fn pond(away: f32, through: f32, size: vec2<f32>) -> f32 {
    let front = 0.55 * max(size.x, size.y) * sqrt(through);
    let behind = (front - away) / mix(20.0, 64.0, through);
    let train = smoothstep(0.0, 0.5, behind) * (1.0 - smoothstep(1.4, 3.0, behind));
    return sin(behind * 6.2832) * train * (1.0 - smoothstep(0.3, 1.0, through));
}

// An ordered 8x8 dither threshold (0..1) for a cell.
fn bayer2(a: vec2<f32>) -> f32 {
    let f = floor(a);
    return fract(f.x / 2.0 + f.y * f.y * 0.75);
}
fn bayer8(a: vec2<f32>) -> f32 {
    return (bayer2(0.25 * a) * 0.25 + bayer2(0.5 * a)) * 0.25 + bayer2(a);
}

// How much of the picture is there at `pt`, 0 (bare card) to 1 (whole), before its own shapes
// are counted. `kind` is param 27; `column` is param 26.
fn dots_field(pt: vec2<f32>, size: vec2<f32>, kind: f32, column: f32) -> f32 {
    let uv = pt / size;
    if (kind > 2.5) {
        // A preview: bare at the top left, whole at the bottom right.
        return smoothstep(0.15, 1.25, uv.x * 0.75 + uv.y * 0.75);
    }
    if (kind < 1.5) {
        // A chat: the reading column is bare, and the picture gathers toward the sides.
        return smoothstep(column * 0.72, column * 0.72 + 0.34, abs(uv.x - 0.5));
    }
    // A new chat: bare behind its heading and box, gathering toward the edges, most at the
    // bottom right where both of Molly's shores have their weight, least at the top left.
    let centre = vec2<f32>(size.x * 0.5, size.y * 0.27 + 128.0);
    let reach = vec2<f32>(min(400.0, size.x * 0.56), 156.0);
    let e = length((pt - centre) / reach);
    // Slow noise bends the edge, more the further out it is, so it never reads as an oval.
    // The foreground along the bottom stays whole.
    let ground = smoothstep(0.68, 0.94, uv.y);
    var away = max(smoothstep(0.95, 3.0, e), ground);
    // The noise can't reach further than this, nor bend what's whole already.
    if (e > 1.0 && e < 3.7 && ground < 1.0) {
        let bend = (vnoise(pt / 190.0 + 3.7) - 0.5) * 0.9 + (vnoise(pt / 71.0) - 0.5) * 0.4;
        away = max(smoothstep(0.95, 3.0, e + bend * smoothstep(1.0, 1.9, e) * (1.0 - ground)), ground);
    }
    let lean = smoothstep(0.0, 1.25, uv.x * 0.72 + uv.y * 0.82);
    return away * mix(0.2, 1.4, lean);
}

// Half a dot's width, in pixels: larger the more of the picture is there.
fn dot_size(level: f32, threshold: f32, half: f32) -> f32 {
    return clamp(round(half * (0.2 + 1.15 * smoothstep(0.02, 0.62, level) + 0.5 * (level - threshold))), 1.0, half);
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    return rune_from_srgb(shaded(in));
}

fn shaded(in: RuneShaderIn) -> vec4<f32> {
    let t = rune_param(0u);
    let motion = rune_param(1u);
    let motion_amt = rune_param(2u);
    let ptr = vec2<f32>(rune_param(3u), rune_param(4u));
    let ptr_kind = rune_param(5u);
    let ptr_amt = rune_param(6u);
    let radius_pt = max(rune_param(7u), 1.0);
    let grain = rune_param(8u);
    let tint_mix = rune_param(9u);
    let shadow = rune_linear_to_srgb(vec3<f32>(rune_param(10u), rune_param(11u), rune_param(12u)));
    let light = rune_linear_to_srgb(vec3<f32>(rune_param(13u), rune_param(14u), rune_param(15u)));
    let vignette = rune_param(16u);
    let ripple_t = rune_param(17u);
    let ripple_c = vec2<f32>(rune_param(18u), rune_param(19u));
    let dark = rune_param(21u) > 0.5;
    let card = rune_linear_to_srgb(vec3<f32>(rune_param(22u), rune_param(23u), rune_param(24u)));
    let edge_veil = rune_param(25u);

    let size = max(u_rune.size, vec2<f32>(1.0));
    let aspect = vec2<f32>(size.x / size.y, 1.0);
    var uv = in.uv;
    let pt = uv * size;
    let near = ptr.x >= 0.0;
    let d_ptr = length((uv - ptr) * size);
    let fall = select(0.0, ptr_amt * smoothstep(radius_pt, 0.0, d_ptr), near);

    // ── Where to read the picture ──
    // Flow: a slow warp, like the picture under moving water.
    if (motion > 1.5 && motion < 2.5) {
        let q = uv * aspect * 2.2;
        let w = vec2<f32>(vnoise(q + vec2<f32>(t * 0.05, 0.0)), vnoise(q + vec2<f32>(0.0, t * 0.04) + 7.3)) - 0.5;
        uv = uv + w * 0.012 * motion_amt;
    }
    // Lens: the picture swells a little under the pointer.
    if (ptr_kind > 2.5 && ptr_kind < 3.5) {
        uv = uv + (ptr - uv) * 0.12 * fall;
    }
    // Parallax: the whole picture leans away from the pointer, 10pt at most (its edges are
    // cropped by the card, and the picture is drawn 3% larger than the card for the room).
    if (ptr_kind > 3.5) {
        let lean = select(vec2<f32>(0.0), (ptr - vec2<f32>(0.5)) * -10.0 / size * ptr_amt, near);
        uv = (uv - 0.5) / 1.03 + 0.5 + lean;
    }
    // Ripples from the last click: the picture is seen through water, bent by its slope.
    var slope = 0.0;
    if (ripple_t >= 0.0) {
        let outward = (in.uv - ripple_c) * size;
        let away = length(outward);
        slope = pond(away, ripple_t, size);
        uv = uv + outward / max(away, 1.0) * slope * 5.0 / size;
    }
    let fog = select(0.0, mist(pt, t) * motion_amt, motion > 0.5 && motion < 1.5);

    var c = rune_sample_srgb(clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)));
    var rgb = c.rgb;

    // ── Dots ──
    // The picture on a grid of dots: each cell's dot grows with how much of the picture is
    // there (`dots_field`) and how far its own light is from the card's, so shapes hold on
    // longest as it thins out. Drawn in whole device pixels, so dots stay crisp at any size.
    let dots = rune_param(27u);
    var shown = 1.0;
    if (dots > 0.5) {
        let scale = max(u_rune.scale, 1.0);
        let cell = max(round(rune_param(28u) * scale), 2.0);
        let px = pt * scale;
        let id = floor(px / cell);
        let mid = (id + 0.5) * cell / scale;
        let field = dots_field(mid, size, dots, rune_param(26u));
        let threshold = bayer8(id) * 0.94 + 0.03;
        let d = abs(px - (id + 0.5) * cell);
        let from_mid = max(d.x, d.y);
        let half = cell * 0.5;
        let gathers = ptr_kind > 0.5 && ptr_kind < 2.5 && near;
        // Most of the card is bare or whole whatever light a dot has, so that is read only for the
        // dots between: this runs for every pixel.
        var highest = field * 1.65 + field * field * 0.4;
        if (gathers) { highest = highest + 0.4 * ptr_amt; }
        let bare = highest < min(threshold, 0.5) - 0.001 || (highest < 0.499 && from_mid > dot_size(highest + 0.001, threshold, half));
        if (bare) {
            shown = 0.0;
        } else if (fog > 0.0 || slope != 0.0 || field * 0.5 + field * field * 0.4 < 1.0) {
            let here = clamp(mid / size + (uv - in.uv), vec2<f32>(0.0), vec2<f32>(1.0));
            let step = cell * 0.25 / scale / size;
            let tone = (rune_sample_srgb(here + step).rgb + rune_sample_srgb(here - step).rgb
                + rune_sample_srgb(here + vec2<f32>(step.x, -step.y)).rgb + rune_sample_srgb(here + vec2<f32>(-step.x, step.y)).rgb) * 0.25;
            let form = clamp(abs(luma(tone) - luma(card)) * 1.7, 0.0, 1.0);
            var here_amt = field * (0.5 + 1.15 * form) + field * field * 0.4;
            // Dots shrink away in the mist, and in the troughs of a ripple.
            here_amt = here_amt * (1.0 - 0.45 * fog) * (1.0 - 0.6 * max(-slope, 0.0));
            // The pointer's light gathers dots around it, where the picture is at all.
            if (gathers) {
                here_amt = here_amt + 0.4 * ptr_amt * smoothstep(radius_pt, 0.0, length(mid - ptr * size)) * smoothstep(0.0, 0.25, field);
            }
            let level = clamp(here_amt, 0.0, 1.0);
            // While it's sparse, a cell past its threshold holds a dot that grows with the picture
            // until neighbours touch. Once it's dense, the cells still missing are gaps that close.
            let gap = floor(half * clamp((threshold - level) * 3.0, 0.0, 1.0) + 0.5);
            if (level > threshold) {
                shown = select(0.0, 1.0, from_mid <= dot_size(level, threshold, half));
            } else {
                shown = select(0.0, 1.0, level > 0.5 && from_mid > gap);
            }
            // Scattered light reads dimmer than a field of it, so in dark themes dots are lit a little.
            let whole = smoothstep(0.55, 0.95, level);
            let lit = select(1.0, 1.28, dark && dots > 1.5);
            rgb = mix(tone * lit, rgb, whole);
        }
    }

    // ── Motion on the picture's own light ──
    // Mist and water only ever take the picture toward the card, so neither can cost the text on
    // it any contrast.
    rgb = mix(rgb, card, max(0.55 * fog, 0.4 * max(-slope, 0.0)));
    if (motion > 2.5) {
        // Breathe: the whole picture rises and falls in light over 12 s (well below 0.2 Hz).
        let k = 1.0 + sin(t * 0.52) * 0.12 * motion_amt;
        rgb = select(1.0 - (1.0 - rgb) * k, rgb * k, dark);
    }

    // ── The finish ──
    if (tint_mix > 0.0) {
        let l = clamp(luma(rgb), 0.0, 1.0);
        rgb = mix(rgb, mix(shadow, light, smoothstep(0.0, 1.0, l)), tint_mix);
    }
    if (vignette > 0.0) {
        let v = length((in.uv - 0.5) * vec2<f32>(1.0, size.y / size.x) * 1.6);
        let paper = select(vec3<f32>(1.0), vec3<f32>(0.0), dark);
        rgb = mix(rgb, paper, smoothstep(0.35, 1.05, v) * vignette);
    }

    // ── The pointer ──
    if (ptr_kind > 0.5 && ptr_kind < 1.5) {
        // Spotlight: light pools under the pointer; in a light theme
        // it pools as depth instead.
        rgb = select(mix(rgb, rgb * 0.82, fall), rgb + (1.0 - rgb) * 0.32 * fall, dark);
    }
    // The edge veil, in the card's colour. Reveal opens it under the pointer, as if you'd wiped
    // the glass, down to a third of itself; the column's wash above still holds the text's floor.
    // The opening never reaches the reading column or its feather (param 26 is the column's
    // half-width plus feather, as a share of the card): text there keeps its measured floor.
    var veil_here = edge_veil;
    if (ptr_kind > 1.5 && ptr_kind < 2.5) {
        let outside = smoothstep(rune_param(26u), rune_param(26u) + 0.06, abs(in.uv.x - 0.5));
        veil_here = edge_veil * (1.0 - 0.66 * fall * outside);
    }
    rgb = mix(card, rgb, (1.0 - veil_here) * shown);

    // Grain last, so it sits on everything, and moves only with time (still under Reduce motion).
    if (grain > 0.0) {
        let g = hash12(floor(pt * u_rune.scale) + floor(t * 12.0) * 17.0) - 0.5;
        rgb = rgb + g * grain;
    }

    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), c.a);
}
