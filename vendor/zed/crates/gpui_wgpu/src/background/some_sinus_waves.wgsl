// Порт shadertoy-шейдера «some sinus waves»: три прямоугольные полосы
// (зелёная, красная, синяя), профиль которых искажён синусом, а blur растёт
// от левого края к правому через `remap` и четвёртую степень.
//
// `drawBand` исходника использует обратные границы во втором smoothstep —
// перенесено через `glsl_smoothstep`.

const LEFT_BORDER: f32 = -0.89;
const RIGHT_BORDER: f32 = 0.89;

fn draw_band(axis: f32, start: f32, end: f32, blur: f32) -> f32 {
    let step1 = smoothstep(start - blur, start + blur, axis);
    let step2 = glsl_smoothstep(end + blur, end - blur, axis);
    return step1 * step2;
}

fn draw_rect(
    uv: vec2<f32>,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    blur: f32,
) -> f32 {
    let band1 = draw_band(uv.x, left, right, blur);
    let band2 = draw_band(uv.y, top, bottom, blur);
    return band1 * band2;
}

fn remap(value: f32, low1: f32, high1: f32, low2: f32, high2: f32) -> f32 {
    return ((value - low1) / (high1 - low1)) * (high2 - low2) + low2;
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x * 0.6;

    var uv = frag / res;
    uv = uv - vec2<f32>(0.5);
    uv.x = uv.x * (res.x / res.y);

    let x = uv.x;

    // blur = .004 в исходнике сразу перезаписывается через remap.
    var blur = remap(x, LEFT_BORDER, RIGHT_BORDER, 0.005, 0.25);
    blur = pow(blur * 3.0, 4.0);

    var m = sin(t + x * 2.0) / 3.0;
    var y = uv.y - m;
    let mask1 = draw_rect(vec2<f32>(x, y), LEFT_BORDER, RIGHT_BORDER, -0.08, 0.1, blur);
    let color1 = vec3<f32>(0.0, 0.9, 0.0) * mask1;

    m = sin(t / 2.0 + x * 3.0) / 3.0;
    y = uv.y - m;
    let mask2 = draw_rect(vec2<f32>(x, y), LEFT_BORDER, RIGHT_BORDER, -0.3, -0.2, blur);
    let color2 = vec3<f32>(0.9, 0.0, 0.0) * mask2;

    m = sin(t * 1.1 + x * 2.0) / 3.0;
    y = uv.y - m;
    let mask3 = draw_rect(vec2<f32>(x, y), LEFT_BORDER, RIGHT_BORDER, 0.2, 0.3, blur);
    let color3 = vec3<f32>(0.0, 0.0, 0.9) * mask3;

    return vec4<f32>(color1 + color2 + color3, 1.0);
}
