// Порт shadertoy-шейдера «Cool wave shader 2»: пятнадцать синусоидальных
// линий с радиальной дисторсией от положения мыши и накоплением в цвет
// экранных координат.
//
// Отличия от исходника:
// - униформы фона не содержат `iMouse`, поэтому указатель считается
//   нейтральным (центр экрана, `mouse = (0, 0)` в uv-координатах);
// - расстояние до центра ограничено снизу, иначе `radialDistort = inf`
//   умножается на нулевую `m` и даёт NaN;
// - антиалиасинг линий считается через `fwidth` той же производной по
//   экранному кваду 2x2, что и в GLSL.

const ITER: f32 = 15.0;
const A: f32 = 2.0;

// Профиль линии: `smoothstep(1.0, 0.0, ...)` исходника разворачивает
// границы, поэтому используется `glsl_smoothstep`.
fn plot(st: vec2<f32>, y_in: f32) -> f32 {
    let y = y_in - st.y;
    return glsl_smoothstep(1.0, 0.0, (abs(y) / fwidth(y)) / A);
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    let smallest_ratio = 1.0 / min(res.x, res.y);
    let uv = (2.0 * frag - res) * smallest_ratio;

    // Мышь в униформах фона отсутствует: центр экрана — нейтральное
    // положение указателя.
    let mouse = vec2<f32>(0.0);
    let dist = max(length(uv - mouse), 0.0001);
    let radial_distort = 0.5 / dist;

    var m = 0.0;
    for (var i: f32 = 1.0; i < ITER + 1.0; i = i + 1.0) {
        let wset = 0.5 * (sin(uv.x * i + t) + i) / (max(i * radial_distort, i) + 5.0)
            + i / ITER - 1.1;
        m = m + clamp(plot(uv, wset), 0.0, 1.0);
    }

    return m * vec4<f32>(frag.x / res.x, (uv.y + 1.0) / 2.0, 0.0, m)
        + vec4<f32>(0.0, 0.0, m * radial_distort, 0.0) * smoothstep(0.0, 1.0, m);
}
