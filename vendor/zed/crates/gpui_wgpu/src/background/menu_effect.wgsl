// Порт shadertoy-шейдера «Menu effect» (https://www.shadertoy.com/view/XdGfRR):
// raymarch по синусоидально-шумовой поверхности, звёздная пыль и мягкий
// вертикальный градиент.
//
// Исходник берёт шум из `iChannel0`; здесь включена ветка `DAVE_HOSKINS`
// (процедурный `hash12`), чтобы фону не требовалась текстура шума —
// рендерер передаёт только uniform-буфер.

const THRESHOLD: f32 = 0.99;
const MIN_DIST: f32 = 0.13;
const MAX_DIST: f32 = 40.0;
const MAX_DRAWS: i32 = 40;

// https://www.shadertoy.com/view/XdGfRR
fn hash12(p: vec2<f32>) -> f32 {
    let q = vec2<u32>(vec2<i32>(p)) * vec2<u32>(1597334673u, 3812015801u);
    let n = (q.x ^ q.y) * 1597334673u;
    return f32(n) * 2.328306437080797e-10;
}

// Другой value-noise для волн: та же кубическая интерполяция, что в
// исходнике (ветка DAVE_HOSKINS), вместо выборки из `iChannel0`.
fn value2d(p: vec2<f32>) -> f32 {
    let pg = floor(p);
    let pc_raw = p - pg;
    let k = vec2<f32>(0.0, 1.0);
    let pc = pc_raw * pc_raw * pc_raw * (vec2<f32>(3.0) - 2.0 * pc_raw);

    return mix(
        mix(hash12(pg + k.xx), hash12(pg + k.yx), pc.x),
        mix(hash12(pg + k.xy), hash12(pg + k.yy), pc.x),
        pc.y,
    );
}

// Основано на звёздном поле xaot88: https://www.shadertoy.com/view/Md2SR3
fn get_stars_rough(p: vec2<f32>) -> f32 {
    var s = smoothstep(THRESHOLD, 1.0, hash12(p));
    if (s >= THRESHOLD) {
        s = pow((s - THRESHOLD) / (1.0 - THRESHOLD), 10.0);
    }
    return s;
}

// Вместо линейной интерполяции исходника — кубическая Эрмита.
fn get_stars(p: vec2<f32>, a: f32, t: f32) -> f32 {
    let pg = floor(p);
    let pc_raw = p - pg;
    let k = vec2<f32>(0.0, 1.0);
    let pc = pc_raw * pc_raw * pc_raw * (vec2<f32>(3.0) - 2.0 * pc_raw);

    let s = mix(
        mix(get_stars_rough(pg + k.xx), get_stars_rough(pg + k.yx), pc.x),
        mix(get_stars_rough(pg + k.xy), get_stars_rough(pg + k.yy), pc.x),
        pc.y,
    );

    return smoothstep(a, a + t, s)
        * pow(value2d(p * 0.1 + wave.misc.x) * 0.5 + 0.5, 8.3);
}

// Звёздная пыль на трёх масштабах: чем меньше шаг сетки, тем дальше слой.
fn get_dust(p: vec2<f32>, size: vec2<f32>, f: f32, res: vec2<f32>) -> f32 {
    // Соотношение сторон, чтобы звёзды не растягивались.
    let ar = vec2<f32>(res.x / res.y, 1.0);
    let pp = p * size * ar;

    return pow(0.64 + 0.46 * cos(p.x * 6.28), 1.7) * f * (
        get_stars(0.1 * pp + vec2<f32>(wave.misc.x * 20.0, wave.misc.x * -10.1), 0.11, 0.71) * 4.0
        + get_stars(0.2 * pp + vec2<f32>(wave.misc.x * 30.0, wave.misc.x * -10.1), 0.1, 0.31) * 5.0
        + get_stars(0.32 * pp + vec2<f32>(wave.misc.x * 40.0, wave.misc.x * -10.1), 0.1, 0.91) * 2.0
    );
}

fn sdf(p_in: vec3<f32>) -> f32 {
    let p = p_in * 2.0;
    let t = wave.misc.x;
    let o = 4.2 * sin(0.05 * p.x + t * 0.25)
        + (0.04 * p.z)
        * sin(p.x * 0.11 + t)
        * 2.0 * sin(p.z * 0.2 + t)
        + value2d(vec2<f32>(0.03, 0.4) * p.xz + vec2<f32>(t * 0.5, 0.0));
    return abs(dot(p, normalize(vec3<f32>(0.0, 1.0, 0.05))) + 2.5 + o * 0.5);
}

// Метод из https://kev.town/raymarching/media/enhanced_sphere_tracing.pdf.
// Возвращает (альфа волны, сила свечения) — цвет добавляется в fs_wave.
fn raymarch(o: vec3<f32>, d: vec3<f32>, omega_in: f32) -> vec2<f32> {
    var t = 0.0;
    var a = 0.0;
    var g = MAX_DIST;
    var dt = 0.0;
    var sl = 0.0;
    let emin = 0.03;
    var ed = emin;
    var dr: i32 = 0;
    var hit = false;
    var omega = omega_in;

    for (var i: i32 = 0; i < 100; i = i + 1) {
        let p = o + d * t;

        let ndt = sdf(p);
        if (abs(dt) + abs(ndt) < sl) {
            sl = sl - omega * sl;
            omega = 1.0;
        } else {
            sl = ndt * omega;
        }

        dt = ndt;
        t = t + sl;

        // Свечение
        if (t > 10.0) {
            g = min(g, abs(dt));
        } else {
            g = MAX_DIST;
        }

        t = t + dt;
        if (t >= MAX_DIST) {
            break;
        }

        if (dt < MIN_DIST) {
            if (dr > MAX_DRAWS) {
                break;
            }
            dr = dr + 1;

            let f = smoothstep(0.09, 0.11, (p.z * 0.9) / 100.0);
            if (!hit) {
                a = 0.01;
                hit = true;
            }
            ed = 2.0 * max(emin, abs(ndt));
            a = a + 0.0135 * f;
            t = t + ed;
        }
    }

    g = g / 3.0;
    return vec2<f32>(a, max(1.0 - g, 0.0));
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let uv = frag / res;

    let o = vec3<f32>(0.0);
    let d = vec3<f32>((frag - 0.5 * res) / res.y, 1.0);
    let mg = raymarch(o, d, 1.8);
    let m = mg.x;

    var c = mix(
        mix(vec3<f32>(0.15, 0.51, 0.95), vec3<f32>(0.15, 0.51, 0.95), uv.x),
        mix(vec3<f32>(0.15, 0.41, 0.95), vec3<f32>(0.15, 0.41, 0.95), uv.x),
        uv.y,
    );
    // Смешиваем цвет с белым по альфе волны.
    c = mix(c, vec3<f32>(1.0), m);

    // Пыль (в исходнике опциональна, здесь включена).
    c = c + get_dust(uv, vec2<f32>(2000.0), mg.y, res) * 0.3;

    return vec4<f32>(c, 1.0);
}
