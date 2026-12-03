// Порт shadertoy-шейдера «NeonWavesGreen»: восемнадцать слоёв тонких
// зелёно-жёлтых синусоидальных линий с глубиной, сдвигом по x и мягким
// зелёным свечением фона.

const NUM_LAYERS: i32 = 18;
const GREEN: vec3<f32> = vec3<f32>(0.1, 1.0, 0.25);
const YELLOW: vec3<f32> = vec3<f32>(1.0, 0.85, 0.05);

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let uv = (frag * 2.0 - res) / res.y;

    let layer_step = 1.0 / f32(NUM_LAYERS);
    let t = wave.misc.x * 0.8;
    var col = vec3<f32>(0.0);

    for (var i: i32 = 0; i < NUM_LAYERS; i = i + 1) {
        let fi = f32(i);

        // Глубина циклически идёт от 0 к 1, поэтому слои повторяются.
        let depth = fract(fi * layer_step + t * 0.08);

        var p = uv * mix(0.4, 2.5, depth);
        p.x = p.x + fi * 0.18;

        let wave_y = sin(p.x * 4.0 + t * 2.0 + fi * 0.8) * 0.25;
        let dist = abs(p.y - wave_y);

        let line = 0.008 / (dist + 0.008) * mix(0.15, 1.0, depth);

        col = col + mix(GREEN, YELLOW, depth) * line;
    }

    col = col + vec3<f32>(0.02, 0.12, 0.03) * exp(-length(uv) * 2.0);
    col = vec3<f32>(1.0) - exp(-col);

    return vec4<f32>(col, 1.0);
}
