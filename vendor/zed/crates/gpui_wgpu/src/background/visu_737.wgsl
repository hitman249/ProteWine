// Порт shadertoy-шейдера «visu 737»: три волновые линии с разными частотами
// и фазой, жёлто-оранжево-фиолетовыми цветами и тёмно-синим фоном #02010F.
//
// Отличия от исходника:
// - `texture(iChannel0, ...)` в исходнике только присваивается в `audio` и
//   используется как множитель 1.0; фоновый pipeline не имеет текстур,
//   поэтому `audio = 1.0`;
// - второй вызов `smoothstep(0.3, 0.0, ...)` имеет обратные границы —
//   перенесён через `glsl_smoothstep`;
// - аргумент `sharpen` функции `line()` исходник сразу перезаписывает, здесь
//   ширина линии считается внутри функции.
// Функция названа `wave_line`, чтобы не конфликтовать с униформой `wave`.

fn line(top: f32, bottom: f32, uv: vec2<f32>) -> f32 {
    let sharpen = 0.05 * smoothstep(0.6, 1.0, uv.x)
        + 0.05 * glsl_smoothstep(0.3, 0.0, uv.x);
    return smoothstep(top, top + sharpen, uv.y)
        - smoothstep(bottom, bottom + sharpen, uv.y);
}

fn wave_line(time: f32, uv_in: vec2<f32>, phase: f32) -> f32 {
    let wave_val = sin(time + uv_in.x * phase);
    let blur = 0.01 * glsl_smoothstep(0.5, 0.0, abs(uv_in.x - 0.5));

    var uv = uv_in;
    uv.y = uv.y + phase * blur * wave_val;

    return line(0.495, 0.505, uv);
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    let uv = frag / res;
    // texture(iChannel0, ...) в исходнике отбрасывается: аудиоканал фона
    // отсутствует, множитель остаётся 1.0.
    let audio: f32 = 1.0;

    let l1 = wave_line(t * 3.0, uv, 10.0 + sin(t) * 1.5);
    let l2 = wave_line(t * 4.0, uv, 13.0 + sin(t + 2.0) * 3.0);
    let l3 = wave_line(t * 5.0, uv, 20.0 + sin(t + 3.0) * 3.0);

    let col1 = vec3<f32>(1.0, 0.1, 0.2) * l1;
    let col2 = vec3<f32>(0.8, 0.4, 0.2) * l2;
    let col3 = vec3<f32>(0.3, 0.2, 0.9) * l3;

    let bg = vec3<f32>(2.0 / 255.0, 1.0 / 255.0, 15.0 / 255.0);
    let col = bg + 4.0 * (col1 * audio + col2 * audio + col3 * audio);

    return vec4<f32>(col, 1.0);
}
