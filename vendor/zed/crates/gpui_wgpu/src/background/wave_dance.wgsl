// Порт shadertoy-шейдера «WaveDance»: координаты поворачиваются на
// `iTime * 5` градусов, затем параболический профиль и синусоидальная
// модуляция дают сине-голубые полосы.
//
// GLSL `radians(iTime * 5.0)` заменён явным переводом градусов в радианы:
// в WGSL нет builtin'а `radians`. Матрица вращения стоит слева, поэтому
// аргументы конструктора копируются из GLSL один-в-один.

const PI: f32 = 3.14159265358979323846;
const DEGREES_TO_RADIANS: f32 = PI / 180.0;

fn rot(a: f32) -> mat2x2<f32> {
    return mat2x2<f32>(cos(a), -sin(a), sin(a), cos(a));
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    var uv = frag / res;
    uv = uv * 2.0 - vec2<f32>(1.0);
    uv.x = uv.x * (res.x / res.y);
    uv.x = uv.x * 0.8;

    var color = vec3<f32>(0.2, 0.5, 1.0);

    let rotated_uv = rot(t * 5.0 * DEGREES_TO_RADIANS) * uv;

    var y_pos = -pow(rotated_uv.x, 2.0) / 0.9 - rotated_uv.y;
    y_pos = y_pos + sin(-rotated_uv.x * 3.0 + t * 0.5) / 2.0 * 1.1;
    y_pos = sin(y_pos * 7.0 + t);

    color = color * (vec3<f32>(1.0) - vec3<f32>(abs(y_pos) * 12.0));

    return vec4<f32>(color, 1.0);
}
