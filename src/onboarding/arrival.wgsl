// How setup ends (`arrival.rs`), after `art.wgsl` and `wave.wgsl` and drawn with their functions: the
// shore opens to the whole window, its dots gather into the words, and a wave carries both out into
// the app.
//
// Four shaders share this file. Everything is laid out in the window's points, so the wave is at
// the same place in each of them.

// Past its edges the picture is turned over, just inside the last rows, where the canvas shows.
fn mirrored(uv: vec2<f32>) -> vec2<f32> {
    let first = vec2<f32>(0.004);
    let last = 1.0 - first;
    return last - abs(last - (first + abs(uv - first)));
}

// Half a dot's width, in pixels: larger the more of the painting is there.
fn dot_size(level: f32, threshold: f32, half: f32) -> f32 {
    return clamp(round(half * (0.2 + 1.15 * smoothstep(0.02, 0.62, level) + 0.5 * (level - threshold))), 1.0, half);
}

// ── The shore, over the whole window ──
//
//  0..3 the picture's own clock (`art.wgsl`, 0..3)
//  4 open    how far the painting has drawn back from the middle, 0..1
//  5 settle  how far it has moved to where New chat's card keeps it, 0..1
//  6 front   the wave: 0 not yet, 1 gone from the window
//  7 clock   seconds, for the dots' slow drift
//  8..10 ground colour (linear)   11 side
// 12 focus  13 pitch  14 dark  15 shape
// 16..19 the card's left, top, width and height   20, 21 the middle

@fragment
fn fs_shore(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let aside = rune_param(0u);
    let there = rune_param(2u);
    let open = rune_param(4u);
    let settle = rune_param(5u);
    let front = rune_param(6u);
    let side = rune_param(11u);
    let shape = rune_param(15u);
    let card = vec4<f32>(rune_param(16u), rune_param(17u), rune_param(18u), rune_param(19u));
    let middle = vec2<f32>(rune_param(20u), rune_param(21u));
    let size = max(u_rune.size, vec2<f32>(1.0));
    let pt = in.uv * size;
    if (there <= 0.0) { return vec4<f32>(0.0); }

    let scale = max(u_rune.scale, 1.0);
    let cell = max(round(rune_param(13u) * scale), 2.0);
    let px = pt * scale;
    let id = floor(px / cell);
    let mid = (id + 0.5) * cell / scale;

    // This covers every pixel of the window, so what no longer shows, or not yet, isn't worked out.
    let at = wave(front, middle, size);
    var lead = 0.0;
    if (front > 0.0) {
        lead = ahead(mid, at, middle);
        if (lead < -EDGE) { return vec4<f32>(0.0); }
    }

    // The dots keep their places. The picture moves under them: from beside the setup card to the
    // whole window, then on to where New chat's own background has it.
    let across = side / size.x;
    let kept = 0.5 + (rune_param(12u) - 0.5) * max(1.0, shape * size.y / size.x);
    let over = vec2<f32>(clamp(kept - across * 0.5, 0.0, max(1.0 - across, 0.0)) * aside, 0.0);
    let whole_size = max(size, vec2<f32>(size.y * shape, size.x / shape));
    let card_size = max(max(card.zw, vec2<f32>(card.w * shape, card.z / shape)), vec2<f32>(1.0));
    let on_card = 0.5 + (mid - card.xy - card.zw * 0.5) / card_size * whole_size / size;
    let there_uv = mix(mid / size + over, on_card, settle);

    // First the painting, whole. Then it draws back from the middle, where the words come.
    var cleared = 1.0;
    if (open < 1.0) {
        let furthest = length(size * vec2<f32>(0.5, 0.53) / vec2<f32>(min(340.0, size.x * 0.46), 168.0));
        let e = length((mid - middle) / vec2<f32>(min(340.0, size.x * 0.46), 168.0));
        cleared = open * (furthest + 2.0) - e;
        if (cleared > -0.4 && cleared < 1.75) { cleared = cleared - (vnoise(mid / 76.0 + 1.9) - 0.5) * 0.7; }
        cleared = smoothstep(0.0, 1.35, cleared);
    }
    var field = 1.5;
    if (cleared > 0.0) { field = mix(field, whole(mid, size), cleared); }
    if (aside > 0.0) { field = mix(field, beside(mid, size, side, rune_param(1u)), smoothstep(0.0, 1.0, aside)); }
    if (there < 1.0) {
        let turn = vnoise(mid / 160.0 + 21.3) * 0.5 + (1.0 - mid.y / size.y) * 0.5;
        field = field * smoothstep(turn * 0.6, turn * 0.6 + 0.4, there);
    }
    // The wave: ahead of it the painting surfaces, whole, and behind it the dots go. The card's own
    // cover them where it is.
    var swell = 0.0;
    var left = 1.0;
    if (front > 0.0) {
        swell = exp(-pow(max(lead, 0.0) / SWELL, 2.0)) * strength(at);
        let off = abs(mid - card.xy - card.zw * 0.5) - card.zw * 0.5;
        left = select(1.0, smoothstep(-EDGE, 0.0, lead), max(off.x, off.y) > -0.5 * cell / scale);
    }

    // Most of the window is bare or whole whatever light the dot has, so that is read, and the
    // noise worked out, only for the dots between: this runs for every pixel of every frame.
    let threshold = bayer8(id) * 0.94 + 0.03;
    let d = abs(px - (id + 0.5) * cell);
    let from_mid = max(d.x, d.y);
    let half = cell * 0.5;
    // It breathes at rest: scattered dots come and go in slow patches.
    let loose = 0.7 * cleared * smoothstep(1.3, 0.6, field);
    let most_field = (field * (1.0 + 0.5 * loose) + swell * 1.5) * left;
    let highest = most_field * 1.65 + most_field * most_field * 0.4;
    if (highest < 0.499 && from_mid > dot_size(highest + 0.001, threshold, half)) { return vec4<f32>(0.0); }
    if (highest < min(threshold, 0.5) - 0.001) { return vec4<f32>(0.0); }
    if (loose > 0.0) {
        field = field * (1.0 + loose * (vnoise(mid / 130.0 + vec2<f32>(rune_param(7u) * 0.22, -rune_param(7u) * 0.13)) - 0.5));
    }
    field = (field + swell * 1.5) * left;

    // New chat's card is smaller than the window, and there is no more picture past its edge. What
    // stands in for it there is the picture turned over, never whole enough to be made out.
    var most = 1.0;
    let past = max(-there_uv, there_uv - 1.0);
    if (settle > 0.0 && max(past.x, past.y) > -0.1) {
        let beyond = past + (vnoise(mid / 44.0 + 13.7) - 0.5) * 0.08;
        most = 1.0 - 0.58 * settle * max(smoothstep(-0.06, 0.04, beyond.x), smoothstep(-0.01, 0.08, beyond.y));
    }
    let dark = rune_param(14u) > 0.5;
    let near = mirrored(there_uv + (pt - mid) / size);
    let glow = select(1.0, 1.0 + 0.2 * swell, dark);
    if (most >= 1.0 && field * 0.5 + field * field * 0.4 >= 1.0) {
        return rune_from_srgb(vec4<f32>(rune_sample_srgb(near).rgb * glow, 1.0));
    }
    let uv = mirrored(there_uv);
    let step_uv = cell * 0.25 / scale / size;
    let tone = (rune_sample_srgb(uv + step_uv).rgb + rune_sample_srgb(uv - step_uv).rgb
        + rune_sample_srgb(uv + vec2<f32>(step_uv.x, -step_uv.y)).rgb + rune_sample_srgb(uv + vec2<f32>(-step_uv.x, step_uv.y)).rgb) * 0.25;
    let ground = rune_linear_to_srgb(vec3<f32>(rune_param(8u), rune_param(9u), rune_param(10u)));
    let form = clamp(abs(luma(tone) - luma(ground)) * 1.7, 0.0, 1.0);
    let level = clamp(field * (0.5 + 1.15 * form) + field * field * 0.4, 0.0, most);
    let gap = floor(half * clamp((threshold - level) * 3.0, 0.0, 1.0) + 0.5);
    var shown = false;
    if (level > threshold) {
        shown = from_mid <= dot_size(level, threshold, half);
    } else {
        shown = level > 0.5 && from_mid > gap;
    }
    if (!shown) { return vec4<f32>(0.0); }
    let solid = smoothstep(0.55, 0.95, level);
    let lit = select(1.0, 1.28 + 0.22 * swell, dark);
    let rgb = mix(tone * lit, rune_sample_srgb(near).rgb * glow, solid);
    return rune_from_srgb(vec4<f32>(rgb, 1.0));
}

// ── The chat card, dot by dot behind the wave ──
//
// A background that is shaded draws its own (`backdrop_arriving.wgsl`).
//
//  0..3 open, settle, front, clock
//  4..7 the card's left and top, the window's width and height
//  8, 9 the middle   10 pitch   11 dark
// 12..14 the card's colour (linear)

@fragment
fn fs_card(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let cell = max(round(rune_param(10u) * max(u_rune.scale, 1.0)), 2.0);
    let there = passed(in.uv * u_rune.size * max(u_rune.scale, 1.0), cell, vec2<f32>(rune_param(4u), rune_param(5u)),
        rune_param(2u), vec2<f32>(rune_param(8u), rune_param(9u)), vec2<f32>(rune_param(6u), rune_param(7u)));
    if (there.x <= 0.0) { return vec4<f32>(0.0); }
    let c = rune_sample(in.uv);
    if (there.y < 0.004) { return c; }
    let card = rune_linear_to_srgb(vec3<f32>(rune_param(12u), rune_param(13u), rune_param(14u)));
    let s = rune_to_srgb(c);
    return rune_from_srgb(vec4<f32>(still_lit(s.rgb, card, there.y, rune_param(11u) > 0.5), s.a));
}

// ── The words, out of dots and back into them ──
//
//  0 line   how far "Welcome to" has come together, 0..1   1 mark   and the wordmark
//  2 leave  how far they have let go again, from the middle out   3 gone  1 once the wordmark is
//    on its way to its own place
//  4, 5 the middle, from the box's corner   6 half the mark's width   7 unused
//  8 pitch   9 where the mark starts, from the box's top   10, 11 unused
// 12, 13 the line's left and right   14, 15 the mark's

fn scatter(id: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(hash12(id + 17.3), hash12(id * 1.7 + 91.7)) * 2.0 - 1.0;
}

@fragment
fn fs_words(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let middle = vec2<f32>(rune_param(4u), rune_param(5u));
    let size = u_rune.size;
    let scale = max(u_rune.scale, 1.0);
    let cell = max(round(rune_param(8u) * scale), 2.0);
    let pt = in.uv * size;
    let px = pt * scale;
    let id = floor(px / cell);
    let mid = (id + 0.5) * cell / scale;
    let split = rune_param(9u);

    let mark = pt.y > split;
    if (mark && rune_param(3u) > 0.5) { return vec4<f32>(0.0); }
    let ends = select(vec2<f32>(rune_param(12u), rune_param(13u)), vec2<f32>(rune_param(14u), rune_param(15u)), mark);
    let loose = scatter(id);
    // From left to right: a letter starts while the one before it is still coming, and each dot a
    // little before or after its neighbours, so no column of them ever changes at once.
    let u = clamp((mid.x - ends.x) / max(ends.y - ends.x, 1.0) + loose.y * 0.09, 0.0, 1.0);
    let come = clamp(select(rune_param(0u), rune_param(1u), mark) * 1.7 - u * 0.7, 0.0, 1.0);
    if (come <= 0.0) { return vec4<f32>(0.0); }

    // They let go just ahead of the wave, so none is ever read against it.
    let off = mid - middle;
    let leave = smoothstep(0.0, 1.0, rune_param(2u) * 1.8 - min(length(off) / rune_param(6u), 1.0) * 0.8);
    if (leave >= 1.0) { return vec4<f32>(0.0); }
    if (come >= 1.0 && leave <= 0.0) { return rune_sample(in.uv); }
    let outward = off / max(length(off), 1.0);

    // Where this dot reads the letters: far off in its own direction at first, then its own place.
    let away = 1.0 - come;
    var source = mid;
    if (away > 0.0) {
        let drift = vec2<f32>(vnoise(mid / 26.0 + 3.1), vnoise(mid / 26.0 + 47.0)) - 0.5;
        source = source + (loose * 46.0 + drift * vec2<f32>(120.0, 90.0)) * away * away;
    }
    source = source - outward * 70.0 * leave + loose * 34.0 * leave;
    // Each line reads only its own letters.
    let own = select((source.y < split), (source.y > split), mark);
    let ink = select(vec4<f32>(0.0), rune_sample(source / size), own);

    let d = abs(px - (id + 0.5) * cell);
    let half = cell * 0.5;
    let dot = clamp(round(half * mix(0.3, 1.0, smoothstep(0.25, 0.85, come) * (1.0 - leave))), 1.0, half);
    let dots = select(vec4<f32>(0.0), ink, max(d.x, d.y) <= dot) * smoothstep(0.0, 0.35, come) * (1.0 - smoothstep(0.35, 1.0, leave));
    let crisp = smoothstep(0.62, 1.0, come) * (1.0 - smoothstep(0.0, 0.3, leave));
    return mix(dots, rune_sample(in.uv), crisp);
}

// ── New chat's heading, a word at a time ──
//
//  0..7 how far each word has come   8..15 where each ends

// The room over and under the lines, and how far one line's words are counted from the next's.
const RISE: f32 = 16.0;
const LINE_W: f32 = 4096.0;

@fragment
fn fs_line(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let pt = in.uv * u_rune.size;
    let lines = floor(rune_param(15u) / LINE_W) + 1.0;
    let line = line_at(pt.y, lines);
    let c = word_on(pt, line, lines);
    if (line < 1.0) { return c; }
    // A word on its way up is still over the line under it.
    return c + word_on(pt, line - 1.0, lines);
}

fn line_at(y: f32, lines: f32) -> f32 {
    return clamp(floor((y - RISE) / (u_rune.size.y - 2.0 * RISE) * lines), 0.0, lines - 1.0);
}

fn word_on(pt: vec2<f32>, line: f32, lines: f32) -> vec4<f32> {
    let size = u_rune.size;
    let x = pt.x + line * LINE_W;
    var word = 0u;
    while (word < 7u && x >= rune_param(8u + word)) { word = word + 1u; }
    let come = rune_param(word);
    let source = vec2<f32>(pt.x, pt.y - 14.0 * (1.0 - come));
    if (come <= 0.0 || line_at(source.y, lines) != line) { return vec4<f32>(0.0); }
    if (come >= 1.0) { return rune_sample(pt / size); }
    // A little out of focus until it lands.
    let soft = 3.6 * (1.0 - come) * (1.0 - come);
    var c = rune_sample(source / size) * 2.0;
    for (var k = 0u; k < 8u; k = k + 1u) {
        let turn = f32(k) * 0.7853982;
        c = c + rune_sample((source + vec2<f32>(cos(turn), sin(turn)) * soft) / size);
        c = c + rune_sample((source + vec2<f32>(cos(turn + 0.39), sin(turn + 0.39)) * soft * 0.5) / size);
    }
    return c / 18.0 * come;
}
