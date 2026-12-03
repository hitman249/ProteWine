// Порт shadertoy-шейдера «Waving Lights»: три цветных источника света
// (фиолетовый, синий, голубой) с fbm-искажением координат и двойной
// копией лучей (по и против искажения).
//
// Исходник отдаёт альфу как сумму `strength / distance`; на Shadertoy её
// игнорируют, а здесь поверхность рисуется поверх прозрачного таргета с
// alpha-blending, поэтому альфа фиксируется в 1 — иначе фон темнел бы
// в местах с малой альфой.

fn hash(x_in: vec2<f32>) -> vec2<f32> {
    // Замена хеша из исходника на более качественный вариант.
    let k = vec2<f32>(0.3183099, 0.3678794);
    let x = x_in * k + k.yx;
    return vec2<f32>(-1.0) + 2.0 * fract(16.0 * k * fract(x.x * x.y * (x.x + x.y)));
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);

    let u = f * f * (vec2<f32>(3.0) - 2.0 * f);

    return mix(
        mix(
            dot(hash(i + vec2<f32>(0.0, 0.0)), f - vec2<f32>(0.0, 0.0)),
            dot(hash(i + vec2<f32>(1.0, 0.0)), f - vec2<f32>(1.0, 0.0)),
            u.x,
        ),
        mix(
            dot(hash(i + vec2<f32>(0.0, 1.0)), f - vec2<f32>(0.0, 1.0)),
            dot(hash(i + vec2<f32>(1.0, 1.0)), f - vec2<f32>(1.0, 1.0)),
            u.x,
        ),
        u.y,
    );
}

fn fbm(uv_in: vec2<f32>) -> f32 {
    var uv = uv_in * 2.0;
    let m = mat2x2<f32>(1.6, 1.2, -1.2, 1.6);

    var f = 0.0;
    f = 0.5 * noise(uv); uv = m * uv;
    f = f + 0.25 * noise(uv); uv = m * uv;
    f = f + 0.125 * noise(uv); uv = m * uv;
    f = f + 0.0625 * noise(uv); uv = m * uv;

    return abs(f + 0.5);
}

fn light(p: vec2<f32>, center: vec2<f32>, strength: f32, color: vec4<f32>) -> vec4<f32> {
    return strength * color / length(p - center);
}

fn move_light(n: i32) -> vec2<f32> {
    let h = hash(vec2<f32>(f32(n))).x;

    return vec2<f32>(
        cos(wave.misc.x / 10.0 - h) * 0.7,
        sin(wave.misc.x / 20.0 + h) * 0.2,
    );
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    let p = (2.0 * frag - res) / res.y;

    var dist = vec2<f32>(fbm(p), fbm(vec2<f32>(1.0) - p)) * 0.4;
    dist.y = dist.y - fbm(0.3 * vec2<f32>(p.x, p.y - t * 0.7)) * 0.8;

    var lights = vec4<f32>(0.0);

    lights = lights + light(
        move_light(0) + p + dist,
        vec2<f32>(0.0),
        abs(sin(0.1 * t + 13.45)) * 0.11,
        vec4<f32>(0.4, 0.2, 0.7, 1.0),
    );
    lights = lights + light(
        move_light(1) + p + dist,
        vec2<f32>(0.3),
        abs(sin(0.1 * t)) * 0.1,
        vec4<f32>(0.1, 0.2, 0.8, 1.0),
    );
    lights = lights + light(
        move_light(2) + p + dist,
        vec2<f32>(-0.4, 0.1),
        0.09 * abs(cos(0.15 * t)),
        vec4<f32>(0.4, 0.6, 0.8, 1.0),
    );

    lights = lights + light(
        move_light(0) + p - dist * 0.2,
        vec2<f32>(0.0),
        abs(sin(0.1 * t + 13.45)) * 0.11,
        vec4<f32>(0.4, 0.2, 0.7, 1.0),
    );
    lights = lights + light(
        move_light(1) + p + dist * 0.2,
        vec2<f32>(0.3),
        abs(sin(0.1 * t - 1.0)) * 0.1,
        vec4<f32>(0.1, 0.2, 0.8, 1.0),
    );
    lights = lights + light(
        move_light(2) + p - dist * 0.2,
        vec2<f32>(-0.4, 0.1),
        0.07 * abs(cos(0.15 * t + 2.0)),
        vec4<f32>(0.4, 0.6, 0.8, 1.0),
    );

    lights.a = 1.0;
    return lights;
}
