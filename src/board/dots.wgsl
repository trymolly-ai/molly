// The board's dots. They keep to the board as it pans and zooms, and every other one fades away
// as the page zooms out, so they never crowd.
//
// Params (rune_param index):
//  0,1 how far the page has panned (pt, live)   2,3 where the board's middle is before that (pt)
//  4 the space between dots (pt)   5 how much of every other dot shows 0..1
//  6..9 their colour (linear, alpha last)

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let pan = vec2<f32>(rune_param(0u), rune_param(1u));
    let zero = vec2<f32>(rune_param(2u), rune_param(3u));
    let space = rune_param(4u);
    let at = in.uv * u_rune.size - zero - pan;
    let dot = round(at / space);
    let far = length(at - dot * space);
    let soft = 0.5 / max(u_rune.scale, 1.0);
    let shape = 1.0 - smoothstep(0.75 - soft, 0.75 + soft, far);
    let odd = any(fract(dot * 0.5) != vec2<f32>(0.0, 0.0));
    let shown = shape * select(1.0, rune_param(5u), odd) * rune_param(9u);
    return vec4<f32>(vec3<f32>(rune_param(6u), rune_param(7u), rune_param(8u)) * shown, shown);
}
