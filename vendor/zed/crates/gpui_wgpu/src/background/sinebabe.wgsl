// Порт shadertoy-шейдера «Sinebabe»: двадцать синусоидально-косинусных
// линий, накопленных в цвет с растущей интенсивностью.

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();

    let min_intensity = 1.5;
    let max_intensity = 2.5;
    let combined_intensity = 20000.0;
    let wave_zoom = 1.3;
    let wave_stretch = 0.2;
    let t = wave.misc.x * 0.4;
    let start_time = 12444.0 + t;

    let uv = (frag * 2.0 - res) / res.y;
    var uv0 = wave_zoom * uv;

    var final_col = vec3<f32>(0.0);

    for (var i: f32 = 2.0; i < 22.0; i = i + 1.0) {
        uv0.y = uv0.y + wave_stretch * (
            sin(uv0.x - ((start_time * sin(i)) - 0.36))
            + cos(uv0.y - ((start_time * cos(i)) + 0.53))
        );

        let line_intensity = min_intensity
            + (max_intensity * abs(glsl_mod(uv.x + start_time, 2.0) - 1.0));
        let glow_width = abs(line_intensity / (combined_intensity * uv0.y));

        final_col = final_col + vec3<f32>(
            glow_width * (i + sin(start_time)),
            glow_width * (1.0 - sin(start_time)),
            glow_width * (6.0 - cos(start_time)),
        );
    }

    return vec4<f32>(final_col, 1.0);
}
