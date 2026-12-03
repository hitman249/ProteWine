// Порт shadertoy-шейдера «Chilly waves 2» (вдохновлён pinterest-кадром):
// пять слоёв округлённых точек-«волн» с разным zoom, восемь тонких линий
// и вертикальный градиент GREEN → BLUE. Всё считается в координатах
// `gl_FragCoord`/`iResolution` исходника.

const BLACK: vec3<f32> = vec3<f32>(0.0);
const TURQUOISE: vec3<f32> = vec3<f32>(3.0, 229.0, 243.0) / 255.0;
const BLUE: vec3<f32> = vec3<f32>(35.0, 125.0, 195.0) / 255.0;
const GREEN: vec3<f32> = vec3<f32>(0.0, 79.0, 83.0) / 255.0;
const PI: f32 = 3.14159265358979323846;

fn rotate(r: f32) -> mat2x2<f32> {
    return mat2x2<f32>(cos(r), sin(r), -sin(r), cos(r));
}

// https://www.shadertoy.com/view/4djSRW
fn hash21(p: f32) -> vec2<f32> {
    var p3 = fract(vec3<f32>(p) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 = p3 + dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((p3.xx + p3.yz) * p3.zy);
}

fn hash32(p: vec2<f32>) -> vec3<f32> {
    var p3 = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 = p3 + dot(p3, p3.yxz + vec3<f32>(33.33));
    return fract((p3.xxy + p3.yzz) * p3.zyx);
}

// Слой точек: `zoom` задаёт масштаб, хеш решает, попал ли пиксель в шар.
fn layer(zoom: f32, t: f32, frag: vec2<f32>, res: vec2<f32>) -> vec3<f32> {
    let h21 = hash21(zoom);
    var uv = zoom * (2.0 * frag - res) / res.y;
    uv.x = uv.x - t - h21.x * 999.0;

    let s = vec2<f32>(2.0);
    var id = round(uv / s);
    let h32 = hash32(id);

    if (h32.x >= 0.7) {
        let phase = h32.yz * 100.0 + vec2<f32>(t) + h21 * 100.0;
        let tv = uv + vec2<f32>(cos(phase.x), sin(phase.y)) * 0.5;
        id = round(tv / s);
        let p = tv - s * id;

        let presence = sin(id.x + t * 2.0) * 0.5 + 0.5;

        let r = 0.4 + h21.y * 0.2 - 0.1;
        let r2 = r * (smoothstep(0.2, 10.0 + sin(t * 0.2) * 8.0, zoom * 0.5) * 0.6 + 0.2);
        // Исходник передаёт smoothstep обратные границы (r2 < r), чтобы
        // получить заливку внутри шара. GLSL.std.450 такой вызов не определяет.
        let m = glsl_smoothstep(r, r2, length(p));

        var col = vec3<f32>(0.0);
        if (h32.y < 0.2) {
            col = TURQUOISE;
        } else if (h32.y < 0.7) {
            col = BLUE;
        } else {
            col = GREEN;
        }

        return col * m * presence;
    }

    return vec3<f32>(0.0);
}

fn line(offset: f32, t: f32, frag: vec2<f32>, res: vec2<f32>) -> f32 {
    var uv = (2.0 * frag - res) / res.y;
    // GLSL `uv *= rotate(-PI*0.2)` умножает вектор-строку на матрицу, то есть
    // даёт транспонированное вращение; в WGSL `mat * vec` — столбец, поэтому
    // угол меняет знак.
    uv = rotate(PI * 0.2) * uv;
    uv.y = uv.y + sin(uv.x * 2.0 + t * 0.05) * 0.1;
    uv.y = uv.y + sin((uv.x * 0.5 + offset) * 0.9 + t * 0.1) * 0.3;

    // Обратные границы дают 1 на линии и 0 вдали от неё.
    let profile = glsl_smoothstep(0.01, 0.0, abs(uv.y));
    return 0.02 / (abs(uv.y) + 5.0 * smoothstep(0.0, 30.0, abs(uv.x)));
}

fn background_color(t: f32, frag: vec2<f32>, res: vec2<f32>) -> vec3<f32> {
    let tt = t * 0.5;
    var col = vec3<f32>(0.0);
    var uv = (2.0 * frag - res) / res.y;

    uv = rotate(-PI * 0.25) * uv;

    uv.y = uv.y * 0.5;
    col = col + mix(GREEN, BLACK, sin(uv.y + tt) * 0.5 + 0.5);
    col = col + mix(BLUE * 0.5, BLACK, sin(uv.y + tt + PI) * 0.5 + 0.5);

    return col * 0.5;
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;
    let rel_x = frag.x / res.x;
    let fade_in = max(smoothstep(-0.5, 0.5, rel_x), 0.1);
    // Кромка справа гаснет к краю: границы smoothstep идут от 1.5 к 0.5.
    let fade_out = max(glsl_smoothstep(1.5, 0.5, rel_x), 0.1);

    let base_color = background_color(t, frag, res);
    var col = base_color;

    var zoom = 2.0;
    for (var i: i32 = 0; i < 5; i = i + 1) {
        col = col + layer(zoom, t, frag, res);
        zoom = zoom * 2.0;
    }

    for (var i: i32 = 0; i < 8; i = i + 1) {
        col = col + line(PI * (2.0 / 8.0) * f32(i), t, frag, res) * base_color;
    }

    col = col * fade_in * fade_out;

    return vec4<f32>(col, 1.0);
}
