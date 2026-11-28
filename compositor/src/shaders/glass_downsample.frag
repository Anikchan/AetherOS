// P3-T05 dual-Kawase downsample pass (GLES 2.0 / GLSL ES 1.00).
//
// Compile contract (verified in smithay 0.7.0, `gles/shaders/mod.rs`): the
// renderer does NOT add a `#version` directive. A source without one is
// compiled as GLSL ES 1.00, which is why this file must never carry a
// `#version` of its own. The renderer replaces the define marker line below
// (the bare token on its own line) with its variant `#define`s, once per
// variant (normal, NO_ALPHA, EXTERNAL) and again for the debug variant.
//
// That substitution is a *replace-all* of the literal marker token. A second
// mention of the token anywhere in the file - even inside a comment - has the
// `#define` line injected there, which ends the comment and dumps the rest of
// it into the program as code (`ShaderCompileError` on every driver: the
// 2026-11-29 softpipe root cause). Keep the marker to exactly one line;
// `glass_shader`'s `define_marker_is_the_only_mention_of_the_token` guards it.
//
// Inputs supplied by the renderer: `tex` (bound to unit 0), `alpha` (the draw
// alpha), `matrix`/`tex_matrix` (vertex stage) and the `v_coords` varying.
// `sample_step` is the per-tap offset in normalised texture coordinates.
//
// Kernel: the 5-tap dual-Kawase "down" filter (Kawase 2015, used by KWin and
// the AetherOS design doc D1 section 4). Each level halves the resolution, so
// the union of the whole chain blurs by roughly `radius_px` from the material.
//_DEFINES_

precision mediump float;

uniform sampler2D tex;
uniform vec2 sample_step;
uniform float alpha;

varying vec2 v_coords;

void main() {
    vec2 h = sample_step;
    float hh = 0.5;

    vec4 sum = texture2D(tex, v_coords) * 4.0;
    sum += texture2D(tex, v_coords - vec2(h.x, 0.0));
    sum += texture2D(tex, v_coords + vec2(h.x, 0.0));
    sum += texture2D(tex, v_coords + vec2(h.x * hh, h.y * hh));
    sum += texture2D(tex, v_coords - vec2(h.x * hh, h.y * hh));

    gl_FragColor = (sum / 8.0) * alpha;
}
