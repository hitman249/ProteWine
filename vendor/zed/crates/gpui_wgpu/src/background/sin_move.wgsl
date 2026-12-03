// Порт shadertoy-шейдера «Sin move»: тридцать синусоидальных линий со
// сдвигом по y, чёрный фон (16,21,25)/255 и радужное перекрытие.
//
// Исходник разворачивает границы smoothstep (`SF, -SF`) ради мягкой
// кромки линии; здесь это делает `glsl_smoothstep`, потому что
// GLSL.std.450 объявляет обратные границы неопределёнными.

const BLACK_COL: vec3<f32> = vec3<f32>(16.0, 21.0, 25.0) / 255.0;

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let uv = (frag - res * 0.5) / res.y;

    let sf = 1.0 / min(res.x, res.y);
    let t = wave.misc.x * 0.2;

    var m = 0.0;
    for (var i: f32 = 0.0; i < 30.0; i = i + 1.0) {
        let sv = sin(uv.x * 10.0 + cos(t + i * 0.4)) * 0.1;
        let y = uv.y + i * 0.025 - 0.15;
        m = m + (glsl_smoothstep(sf, -sf, y - sv)
            - glsl_smoothstep(sf, -sf, y + 0.001 * (0.0 + i * 0.5) - sv) * 0.975)
            * (0.75 + i * 0.01);
    }

    let rainbow = vec3<f32>(0.5) + 0.5 * cos(wave.misc.x + uv.xyx + vec3<f32>(0.0, 2.0, 4.0));
    let col = mix(BLACK_COL, rainbow, m);

    return vec4<f32>(col, 1.0);
}
