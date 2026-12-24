// New chat's background and the card's own colour under it, while the end of setup brings them in
// (`onboarding/arrival.rs`), after `backdrop.wgsl` and `onboarding/wave.wgsl`: what the wave hasn't
// reached isn't worked out at all.
//
// Params after the background's own:
// 29..32 the shore's (`arrival.wgsl`), of which 31 is the wave
// 33..36 the card's left and top, the window's width and height   37, 38 the middle

@fragment
fn fs_arriving(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let scale = max(u_rune.scale, 1.0);
    let there = passed(in.uv * u_rune.size * scale, max(round(rune_param(28u) * scale), 2.0), vec2<f32>(rune_param(33u), rune_param(34u)),
        rune_param(31u), vec2<f32>(rune_param(37u), rune_param(38u)), vec2<f32>(rune_param(35u), rune_param(36u)));
    if (there.x <= 0.0) { return vec4<f32>(0.0); }
    let card = rune_linear_to_srgb(vec3<f32>(rune_param(22u), rune_param(23u), rune_param(24u)));
    let c = shaded(in);
    return rune_from_srgb(vec4<f32>(still_lit(mix(card, c.rgb, c.a), card, there.y, rune_param(21u) > 0.5), 1.0));
}
