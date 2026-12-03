// Порт shadertoy-шейдера «lava sine and cosine waves»: три прямоугольные
// полосы, профиль которых сдвигается синусом/косинусом, с blur, растущим от
// центра, и жёстким усилением по краям экрана.
//
// Отличия от исходника:
// - неиспользуемая `Circle()` не переносится;
// - `Band()` использует обратные границы во втором smoothstep — перенесено
//   через `glsl_smoothstep`;
// - деление на `length(uv.x)` (это `abs(uv.x)`) ограничено снизу: на нечётной
//   ширине окна есть пиксель ровно в `uv.x == 0`, и `0 * inf` даёт NaN.

struct Rectangle {
    x1: f32,
    x2: f32,
    x3: f32,
    x4: f32,
};

fn band(axis: f32, x1: f32, x2: f32, blur: f32) -> f32 {
    let band1 = smoothstep(x1 - blur, x1 + blur, axis);
    let band2 = glsl_smoothstep(x2 + blur, x2 - blur, axis);
    return band1 * band2;
}

fn rect_mask(uv: vec2<f32>, rect: Rectangle, blur: f32) -> f32 {
    let band1 = band(uv.x, rect.x1, rect.x2, blur);
    let band2 = band(uv.y, rect.x3, rect.x4, blur);
    return band1 * band2;
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x * 0.5;

    var uv = frag / res;
    uv = uv - vec2<f32>(0.5);
    uv.y = uv.y * (res.y / res.x);

    var col = vec3<f32>(0.0);
    let blur = length(uv) / 20.0;

    let x = uv.x;
    var y = uv.y + sin(t * 2.0 + x * 7.0) / 10.0;
    col = col + vec3<f32>(rect_mask(
        vec2<f32>(x, y),
        Rectangle(-0.5, 0.5, -0.01, 0.01),
        blur,
    ));

    y = uv.y + cos(t * 2.0 + x * 7.0 + cos(1.2 * t)) / 10.0;
    col = col + vec3<f32>(rect_mask(
        vec2<f32>(x, y),
        Rectangle(-0.5, 0.5, -0.01, 0.01),
        blur,
    ));

    y = uv.y + sin(t * 3.0 + x * 5.0) / 10.0;
    col = col + vec3<f32>(rect_mask(
        vec2<f32>(x, y),
        Rectangle(-0.5, 0.5, -0.01, 0.01),
        blur,
    ));

    // Исходник умножает цвет на vec3(1/|x|, 1, |y|) дважды.
    let edge_gain = vec3<f32>(1.0 / max(abs(uv.x), 0.0001), 1.0, abs(uv.y));
    col = col * edge_gain;
    col = col * edge_gain;

    return vec4<f32>(col, 1.0);
}
