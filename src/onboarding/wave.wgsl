// The wave setup ends with (`arrival.rs`): where it is, and what it leaves of a card behind it.
// Drawn with by the end of setup (`arrival.wgsl`) and by New chat's background, while that comes in
// (`backdrop.rs`), so it needs `vnoise` and `bayer8` from the file it follows.

// How far ahead of the wave the painting surfaces, and how far behind it the last dots go.
const SWELL: f32 = 96.0;
const EDGE: f32 = 64.0;
// How long the light it leaves on the dots takes to go, as a distance behind it.
const TRAIL: f32 = 120.0;

// The wave is wider than tall, as the words it leaves from are.
fn reach(pt: vec2<f32>, middle: vec2<f32>) -> f32 {
    return length((pt - middle) * vec2<f32>(0.82, 1.0));
}

// Where the wave is, in points from the middle. At 1 its trail has left the window too.
fn wave(front: f32, middle: vec2<f32>, window: vec2<f32>) -> f32 {
    let furthest = reach(max(middle, window - middle), vec2<f32>(0.0));
    return front * (furthest + 3.0 * TRAIL);
}

// How far `pt` still is ahead of the wave: below 0 it has passed. Slow noise keeps it from ever
// reading as an oval, and is left out where the wave is too far off for it to show.
fn ahead(pt: vec2<f32>, at: f32, middle: vec2<f32>) -> f32 {
    let even = reach(pt, middle) - at;
    if (abs(even) > 2.5 * SWELL + 72.0) { return even; }
    let bend = (vnoise(pt / 110.0 + 5.1) - 0.5) * 0.75 + (vnoise(pt / 38.0 + 2.3) - 0.5) * 0.35;
    return even + bend * min(at * 0.4, 72.0);
}

// It leaves the words quietly and is whole once it's clear of them.
fn strength(at: f32) -> f32 {
    return smoothstep(20.0, 170.0, at);
}

// A card behind the wave, dot by dot, for the pixel `px` of it: whether it's there yet (1 or 0), and
// how lit its dot still is. `place` is the card's corner in the window.
fn passed(px: vec2<f32>, cell: f32, place: vec2<f32>, front: f32, middle: vec2<f32>, window: vec2<f32>) -> vec2<f32> {
    if (front <= 0.0) { return vec2<f32>(0.0); }
    let id = floor(px / cell);
    let mid = (id + 0.5) * cell / max(u_rune.scale, 1.0) + place;
    let at = wave(front, middle, window);
    let behind = -ahead(mid, at, middle);
    let here = clamp(behind / EDGE, 0.0, 1.0);
    if (here <= 0.0) { return vec2<f32>(0.0); }
    if (here < 1.0) {
        let d = abs(px - (id + 0.5) * cell);
        let half = cell * 0.5;
        if (max(d.x, d.y) > round(half * clamp(here * 1.9 - bayer8(id) * 0.9, 0.0, 1.0))) { return vec2<f32>(0.0); }
    }
    return vec2<f32>(1.0, exp(-pow(behind / TRAIL, 2.0)) * strength(at));
}

// The dots it has just passed are still lit: bright on a dark card, washed out on a light one.
fn still_lit(rgb: vec3<f32>, card: vec3<f32>, light: f32, dark: bool) -> vec3<f32> {
    return clamp(card + (rgb - card) * (1.0 + select(-0.35, 0.8, dark) * light), vec3<f32>(0.0), vec3<f32>(1.0));
}
