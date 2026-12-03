// Порт shadertoy-шейдера «Cool wave form»: одна сканирующая линия с
// горизонтальным растяжением uv.x вдвое и тремя синусоидами, наложенными на
// профиль. Цвет — чистый cyan (0, 1, 1).
//
// Исходник вызывает `smoothstep(0.01, 0.005, ...)` с обратными границами,
// чтобы оставить тонкую яркую линию; GLSL.std.450 такой вызов не определяет,
// поэтому здесь используется `glsl_smoothstep`.

const CYAN: vec3<f32> = vec3<f32>(0.0, 1.0, 1.0);

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    var uv = frag / res;
    // Растяжение по x даёт эффект сканера.
    uv.x = uv.x * 2.0;

    let time_offset = t * 2.0;
    let waveform = sin(uv.x * 15.0 + time_offset) * 0.2
        + sin(uv.x * 7.0 + time_offset * 0.5) * 0.1
        + sin(uv.x * 3.0 + time_offset * 0.8) * 0.05;

    let dy = abs(uv.y - 0.5 - waveform);
    let line = glsl_smoothstep(0.01, 0.005, dy);
    let glow = exp(-10.0 * dy);

    return vec4<f32>(CYAN * (line + glow), 1.0);
}
