// Сцена окна FPS Test: физически правдоподобные стеклянные кубы в невесомости
// над неоновой сеткой. Референс — `/tmp/neon.png`: тёмный фон, голубоватое
// прозрачное стекло с яркими бликами и отражением на глядящем полу.
//
// Стекло рассчитывается трассировкой лучей: преломление (IOR 1.5), Френель
// (Schlick, F0 = 4%), поглощение по Бугеру—Ламберту—Бэру, внутренние
// отражения/полное внутреннее отражение, отражения студийных софтбоксов и
// сетки в гранях. Кубы по-прежнему светятся изнутри мягким объёмным ядром.
// Геометрия аналитическая (луч-плоскость пола, луч-OBB), без raymarch; 4× SSAA.
// Время приходит из `wave.misc.x` — кубы плавно вращаются и парят.

const GRID_CELL: f32 = 0.86;
const GRID_MAJOR: f32 = 3.44;
const FOCAL: f32 = 2.0;
const CUBE_COUNT: i32 = 5;
const IOR_GLASS: f32 = 1.5;
// Поглощение стекла по RGB на единицу пути (синий пропускается лучше).
const GLASS_ABSORB: vec3<f32> = vec3<f32>(0.36, 0.22, 0.06);

struct HitInfo {
    t0: f32,
    t1: f32,
    ok: f32,
    n0: vec3<f32>,
    n1: vec3<f32>,
    p0: vec3<f32>,
    p1: vec3<f32>,
};

struct InsideExit {
    t: f32,
    n: vec3<f32>,
    ok: f32,
};

struct SceneHit {
    ok: f32,
    t: f32,
    index: i32,
};

struct CubeSpec {
    center: vec3<f32>,
    half: f32,
    axis: vec3<f32>,
    speed: f32,
    phase: f32,
};

fn camera_origin() -> vec3<f32> {
    return vec3<f32>(0.0, 1.10, -5.6);
}

// Матрица поворота вокруг произвольной оси (формула Родрига, world-from-local).
fn rot_axis(axis_in: vec3<f32>, angle: f32) -> mat3x3<f32> {
    let axis = normalize(axis_in);
    let s = sin(angle);
    let c = cos(angle);
    let t = 1.0 - c;
    let x = axis.x;
    let y = axis.y;
    let z = axis.z;

    return mat3x3<f32>(
        vec3<f32>(t * x * x + c, t * x * y + s * z, t * x * z - s * y),
        vec3<f32>(t * x * y - s * z, t * y * y + c, t * y * z + s * x),
        vec3<f32>(t * x * z + s * y, t * y * z - s * x, t * z * z + c),
    );
}

// Лёгкое парение: кубы медленно покачиваются, изображая невесомость.
fn float_center(base: vec3<f32>, t: f32, phase: f32, amp: f32) -> vec3<f32> {
    let bob = vec3<f32>(
        sin(t * 0.23 + phase * 1.7),
        sin(t * 0.37 + phase),
        cos(t * 0.19 + phase * 2.1),
    );

    return base + bob * amp;
}

// Пять кубов сцены: те же позиции/оси, что в исходной композиции.
// Передние крупные кубы (3 и 4) подняты так, чтобы при любом угле поворота
// их нижняя вершина оставалась выше пола с запасом (максимальная вертикальная
// полу-ширина повёрнутого куба — half*sqrt(3), плюс амплитуда парения).
fn cube_spec(i: i32) -> CubeSpec {
    if (i == 0) {
        return CubeSpec(vec3<f32>(0.55, 0.78, 6.9), 0.30, vec3<f32>(-0.5, 0.8, 0.3), -0.38, 1.7);
    }
    if (i == 1) {
        return CubeSpec(vec3<f32>(-1.02, 2.48, 5.2), 0.62, vec3<f32>(0.35, 1.0, 0.25), 0.31, 0.4);
    }
    if (i == 2) {
        return CubeSpec(vec3<f32>(3.02, 3.12, 1.4), 0.48, vec3<f32>(0.7, -0.2, 0.6), -0.44, 2.8);
    }
    if (i == 3) {
        return CubeSpec(vec3<f32>(1.78, 1.56, 3.6), 0.82, vec3<f32>(-0.6, 0.5, 0.8), 0.27, 4.1);
    }
    return CubeSpec(vec3<f32>(-2.02, 1.88, 0.9), 1.00, vec3<f32>(0.25, 0.9, -0.35), 0.22, 5.4);
}

// Пересечение луча с кубом в локальных координатах (OBB через slab-метод).
fn cube_intersect(lro: vec3<f32>, lrd: vec3<f32>, half: f32) -> HitInfo {
    var h: HitInfo;
    h.t0 = 0.0;
    h.t1 = -1.0;
    h.ok = 0.0;
    h.n0 = vec3<f32>(0.0);
    h.n1 = vec3<f32>(0.0);
    h.p0 = vec3<f32>(0.0);
    h.p1 = vec3<f32>(0.0);

    let safe = select(lrd, vec3<f32>(1e-6), abs(lrd) < vec3<f32>(1e-6));
    let inv = 1.0 / safe;
    let ta = (vec3<f32>(-half) - lro) * inv;
    let tb = (vec3<f32>(half) - lro) * inv;
    let tmin3 = min(ta, tb);
    let tmax3 = max(ta, tb);
    let t_enter = max(max(tmin3.x, tmin3.y), tmin3.z);
    let t_exit = min(min(tmax3.x, tmax3.y), tmax3.z);

    if (t_exit <= max(t_enter, 0.0) || t_exit < 0.0) {
        return h;
    }

    var n0 = vec3<f32>(0.0);
    if (tmin3.x >= tmin3.y && tmin3.x >= tmin3.z) {
        n0 = vec3<f32>(select(1.0, -1.0, lrd.x > 0.0), 0.0, 0.0);
    } else if (tmin3.y >= tmin3.z) {
        n0 = vec3<f32>(0.0, select(1.0, -1.0, lrd.y > 0.0), 0.0);
    } else {
        n0 = vec3<f32>(0.0, 0.0, select(1.0, -1.0, lrd.z > 0.0));
    }

    var n1 = vec3<f32>(0.0);
    if (tmax3.x <= tmax3.y && tmax3.x <= tmax3.z) {
        n1 = vec3<f32>(select(1.0, -1.0, lrd.x > 0.0), 0.0, 0.0);
    } else if (tmax3.y <= tmax3.z) {
        n1 = vec3<f32>(0.0, select(1.0, -1.0, lrd.y > 0.0), 0.0);
    } else {
        n1 = vec3<f32>(0.0, 0.0, select(1.0, -1.0, lrd.z > 0.0));
    }

    h.t0 = max(t_enter, 0.0);
    h.t1 = t_exit;
    h.ok = 1.0;
    h.n0 = n0;
    h.n1 = n1;
    h.p0 = lro + lrd * h.t0;
    h.p1 = lro + lrd * h.t1;

    return h;
}

// Выход луча изнутри куба: ближайшая дальняя грань и её внешняя нормаль.
fn cube_exit_local(lo: vec3<f32>, ld: vec3<f32>, half: f32) -> InsideExit {
    var e: InsideExit;
    e.t = 0.0;
    e.n = vec3<f32>(0.0);
    e.ok = 0.0;

    let safe = select(ld, vec3<f32>(1e-6), abs(ld) < vec3<f32>(1e-6));
    let inv = 1.0 / safe;
    let ta = (vec3<f32>(-half) - lo) * inv;
    let tb = (vec3<f32>(half) - lo) * inv;
    let tmax3 = max(ta, tb);
    let t_exit = min(min(tmax3.x, tmax3.y), tmax3.z);

    if (t_exit <= 0.0) {
        return e;
    }

    var n = vec3<f32>(0.0);
    if (tmax3.x <= tmax3.y && tmax3.x <= tmax3.z) {
        n = vec3<f32>(select(-1.0, 1.0, ld.x > 0.0), 0.0, 0.0);
    } else if (tmax3.y <= tmax3.z) {
        n = vec3<f32>(0.0, select(-1.0, 1.0, ld.y > 0.0), 0.0);
    } else {
        n = vec3<f32>(0.0, 0.0, select(-1.0, 1.0, ld.z > 0.0));
    }

    e.t = t_exit;
    e.n = n;
    e.ok = 1.0;
    return e;
}

// Ближайший куб на луче (entry-расстояние); используется трассировщиком.
fn nearest_cube(ro: vec3<f32>, rd: vec3<f32>, t: f32) -> SceneHit {
    var best: SceneHit;
    best.ok = 0.0;
    best.t = 1e9;
    best.index = -1;

    for (var i: i32 = 0; i < CUBE_COUNT; i += 1) {
        let spec = cube_spec(i);
        let center = float_center(spec.center, t, spec.phase, spec.half * 0.075);
        let rot = rot_axis(spec.axis, spec.speed * t + spec.phase * 1.9);
        let inv = transpose(rot);
        let h = cube_intersect(inv * (ro - center), inv * rd, spec.half);

        if (h.ok > 0.5 && h.t0 > 0.0 && h.t0 < best.t) {
            best.ok = 1.0;
            best.t = h.t0;
            best.index = i;
        }
    }

    return best;
}

// Мягкая прямоугольная световая панель в направлении `dir_in`: отражение
// студийного софтбокса/неоновой полосы на стекле. Размеры заданы в тангенсной
// проекции (радианах от центра панели).
fn soft_panel(
    dir_in: vec3<f32>,
    center_in: vec3<f32>,
    half_w: f32,
    half_h: f32,
    soft: f32,
) -> f32 {
    let c = normalize(center_in);
    let dc = dot(dir_in, c);

    if (dc <= 0.02) {
        return 0.0;
    }

    // Ортонормированный базис плоскости панели; у Y-полюса берём ось X.
    let axis = select(
        vec3<f32>(0.0, 1.0, 0.0),
        vec3<f32>(1.0, 0.0, 0.0),
        abs(c.y) > 0.92,
    );
    let right = normalize(cross(axis, c));
    let up = cross(c, right);
    let tangent = dir_in / dc - c;
    let u = abs(dot(tangent, right));
    let v = abs(dot(tangent, up));
    let edge = clamp(soft, 0.01, 0.95);
    let sx = 1.0 - smoothstep(half_w * (1.0 - edge), half_w, u);
    let sy = 1.0 - smoothstep(half_h * (1.0 - edge), half_h, v);

    return sx * sy * smoothstep(0.02, 0.18, dc);
}

// Студийное окружение, видимое только в отражениях (источники за камерой):
// большой софтбокс-«окно» позади камеры, верхний ключевой свет, циановая и
// фиолетовая неоновые полосы по бокам, тёплый акцент и задний заполняющий
// свет. Панели неподвижны в мире — при вращении кубов блики скользят по граням.
fn studio_env(dir_in: vec3<f32>) -> vec3<f32> {
    let d = normalize(dir_in);
    let sky = clamp(d.y * 0.5 + 0.5, 0.0, 1.0);
    var c = mix(
        vec3<f32>(0.022, 0.035, 0.080),
        vec3<f32>(0.060, 0.100, 0.220),
        sky * sky,
    );

    // Синевато-фиолетовая дымка у горизонта и отсвет неонового пола снизу.
    c += vec3<f32>(0.22, 0.42, 0.95) * exp(-abs(d.y) * 4.5);
    c += vec3<f32>(0.08, 0.18, 0.50) * pow(max(-d.y, 0.0), 0.8);

    // Мягкое широкое заполнение, чтобы ячейки между панелями не были чёрными.
    let rear_halo = soft_panel(d, vec3<f32>(-0.02, 0.02, -1.0), 0.90, 0.60, 0.90);
    c += vec3<f32>(0.45, 0.62, 1.0) * rear_halo * 1.3;

    // Дискретные софтбоксы/неоновые панели с чёткими краями: их отражения
    // скользят по граням и переливаются при вращении кубов.
    let rear_r = soft_panel(d, vec3<f32>(0.22, 0.02, -0.97), 0.22, 0.13, 0.30);
    c += vec3<f32>(0.92, 0.97, 1.0) * rear_r * 10.0;
    let rear_l = soft_panel(d, vec3<f32>(-0.36, 0.10, -0.92), 0.20, 0.30, 0.40);
    c += vec3<f32>(0.65, 0.90, 1.0) * rear_l * 8.0;
    let rear_far_r = soft_panel(d, vec3<f32>(0.62, 0.12, -0.78), 0.16, 0.34, 0.40);
    c += vec3<f32>(0.75, 0.40, 1.0) * rear_far_r * 8.0;
    let far_l = soft_panel(d, vec3<f32>(-0.75, 0.10, -0.62), 0.10, 0.42, 0.35);
    c += vec3<f32>(0.32, 0.88, 1.0) * far_l * 10.0;

    let key = soft_panel(d, vec3<f32>(-0.20, 0.70, -0.69), 0.42, 0.28, 0.35);
    c += vec3<f32>(1.0, 1.0, 1.0) * key * 10.0;
    let top_blue = soft_panel(d, vec3<f32>(0.38, 0.70, -0.60), 0.25, 0.14, 0.40);
    c += vec3<f32>(0.55, 0.82, 1.0) * top_blue * 8.0;

    let front_l = soft_panel(d, vec3<f32>(-0.45, 0.28, 0.85), 0.32, 0.28, 0.45);
    c += vec3<f32>(0.55, 0.85, 1.0) * front_l * 5.0;
    let front_r = soft_panel(d, vec3<f32>(0.42, 0.25, 0.87), 0.32, 0.28, 0.45);
    c += vec3<f32>(0.82, 0.92, 1.0) * front_r * 5.0;
    let left_upper = soft_panel(d, vec3<f32>(-0.80, 0.40, 0.45), 0.32, 0.28, 0.50);
    c += vec3<f32>(0.55, 0.82, 1.0) * left_upper * 6.0;
    let warm = soft_panel(d, vec3<f32>(0.45, 0.45, -0.77), 0.10, 0.07, 0.40);
    c += vec3<f32>(1.0, 0.86, 0.68) * warm * 7.0;

    return c;
}

// Линия сетки в мировых координатах. Вместо производных (нельзя в
// неоднородном ветвлении WGSL) размер пикселя на полу считается аналитически:
// мировой след луча растёт как tf * pixel_angle / |rd.y|. Когда клетка мельче
// следа, линия гаснет, а не заливает пол сплошным цветом.
fn grid_line(p: vec3<f32>, cell: f32, min_width: f32, footprint: f32) -> f32 {
    let g = p.xz / cell;
    let f = fract(g);
    let d = min(f, vec2<f32>(1.0) - f) * cell;
    let edge = max(footprint * 1.25, min_width);
    let aa = 1.0 - smoothstep(0.0, edge, min(d.x, d.y));
    let visibility = clamp(min_width * 1.6 / edge, 0.0, 1.0);
    return aa * visibility;
}

fn grid_glow(p: vec3<f32>, cell: f32, footprint: f32) -> f32 {
    let g = p.xz / cell;
    let f = fract(g);
    let d = min(f, vec2<f32>(1.0) - f) * cell;
    let n = min(d.x, d.y);
    let visibility = clamp(0.06 / max(footprint, 1e-4), 0.0, 1.0);
    return (exp(-n * 11.0) + 0.35 * exp(-n * 4.0)) * visibility * visibility;
}

fn floor_color(p: vec3<f32>, tf: f32, rd: vec3<f32>, res: vec2<f32>) -> vec3<f32> {
    let dist = length(p - camera_origin());
    let fade = exp(-dist * 0.088) * (1.0 - smoothstep(32.0, 64.0, dist));
    let footprint = tf * (2.0 / (FOCAL * res.y)) / max(-rd.y, 0.02);

    let line_minor = grid_line(p, GRID_CELL, 0.010, footprint);
    let line_major = grid_line(p, GRID_MAJOR, 0.015, footprint);
    let glow_minor = grid_glow(p, GRID_CELL, footprint);

    let grid_col = vec3<f32>(0.20, 0.46, 1.22) * line_minor
        + vec3<f32>(0.40, 0.68, 1.45) * line_major
        + vec3<f32>(0.04, 0.11, 0.46) * glow_minor * 0.40;
    let floor_base = vec3<f32>(0.003, 0.005, 0.018) * (0.55 + 0.45 * fade);

    return floor_base + grid_col * (0.35 + 0.65 * fade);
}

fn sky_color(rd: vec3<f32>) -> vec3<f32> {
    // Почти чёрное небо с едва заметной синевой у самого горизонта.
    let haze = exp(-abs(rd.y) * 18.0);
    return vec3<f32>(0.002, 0.004, 0.012) + vec3<f32>(0.012, 0.028, 0.090) * haze;
}

// Отражённый луч от стекла: видит пол с неоновой сеткой, если направлен вниз,
// либо студийные панели/горизонт, если направлен вверх.
fn reflection_env(origin: vec3<f32>, dir_in: vec3<f32>, res: vec2<f32>) -> vec3<f32> {
    let d = normalize(dir_in);

    if (d.y < -1e-4) {
        let tf = -origin.y / d.y;

        if (tf > 0.0) {
            let p = origin + d * tf;
            // Глянцевый пол: на скользящих углах он зеркалит студию (Френель),
            // на крутых — приглушает; плюс собственное свечение неоновой сетки.
            let bounced = studio_env(reflect(d, vec3<f32>(0.0, 1.0, 0.0)));
            let cos_floor = clamp(-d.y, 0.0, 1.0);
            let floor_fresnel = 0.08 + 0.72 * pow(1.0 - cos_floor, 4.0);
            return floor_color(p, tf, d, res) + bounced * floor_fresnel;
        }
    }

    return studio_env(d);
}

fn fresnel_glass(cos_theta: f32) -> f32 {
    let c = clamp(cos_theta, 0.0, 1.0);
    return 0.04 + 0.96 * pow(1.0 - c, 5.0);
}

// Мягкая фотографическая компрессия ярких отражений: блики сохраняют
// градиент и цвет вместо плоской белой заливки (аналог highlight roll-off).
fn compress_reflection(x: vec3<f32>) -> vec3<f32> {
    return x / (1.0 + 0.75 * x);
}

// Трассировка сцены: стеклянные кубы (преломление, отражения, поглощение,
// внутренние переотражения), пол с сеткой и его отражение, тёмное небо.
fn trace_scene(ro_in: vec3<f32>, rd_in: vec3<f32>, res: vec2<f32>, t: f32) -> vec3<f32> {
    var radiance = vec3<f32>(0.0);
    var throughput = vec3<f32>(1.0);
    var origin = ro_in;
    var dir = rd_in;
    var floor_reflection_allowed = true;

    for (var step: i32 = 0; step < 6; step += 1) {
        let hit = nearest_cube(origin, dir, t);
        var t_floor: f32 = -1.0;

        if (dir.y < -1e-4) {
            let tf = -origin.y / dir.y;

            if (tf > 0.0) {
                t_floor = tf;
            }
        }

        let floor_first: bool = t_floor > 0.0 && (hit.ok < 0.5 || t_floor < hit.t);

        if (floor_first) {
            let p = origin + dir * t_floor;
            radiance += throughput * floor_color(p, t_floor, dir, res);

            if (floor_reflection_allowed) {
                floor_reflection_allowed = false;
                let n_floor = vec3<f32>(0.0, 1.0, 0.0);
                let rrd = reflect(dir, n_floor);
                let rro = p + n_floor * 0.002;
                let depth = clamp(-dir.y, 0.0, 1.0);
                let refl_strength = 0.10 + 0.35 * pow(1.0 - depth, 3.0);
                throughput *= refl_strength;
                origin = rro;
                dir = rrd;
                continue;
            }

            break;
        }

        if (hit.ok < 0.5) {
            radiance += throughput * sky_color(dir);
            break;
        }

        // Попадание в стеклянный куб.
        let spec = cube_spec(hit.index);
        let center = float_center(spec.center, t, spec.phase, spec.half * 0.075);
        let rot = rot_axis(spec.axis, spec.speed * t + spec.phase * 1.9);
        let inv = transpose(rot);
        let lro = inv * (origin - center);
        let lrd = inv * dir;
        let entry = cube_intersect(lro, lrd, spec.half);

        if (entry.ok < 0.5) {
            radiance += throughput * sky_color(dir);
            break;
        }

        let p0 = origin + dir * entry.t0;
        let n0 = rot * entry.n0;
        let pre = throughput;

        let cos_i = clamp(-dot(dir, n0), 0.0, 1.0);
        let f0 = fresnel_glass(cos_i);

        // Зеркальное отражение от передней грани.
        let rr = reflect(dir, n0);
        radiance += pre * compress_reflection(f0 * reflection_env(p0, rr, res));

        // Преломление внутрь стекла.
        let ti = refract(dir, n0, 1.0 / IOR_GLASS);

        var in_pos = p0;
        var in_dir = ti;
        var trans = vec3<f32>(1.0);
        var path_len: f32 = 0.0;
        var exit_ok = false;
        var exit_pos = vec3<f32>(0.0);
        var exit_dir = vec3<f32>(0.0);
        var exit_norm = vec3<f32>(0.0);
        var exit_fresnel: f32 = 0.0;
        var exit_internal_dir = vec3<f32>(0.0);

        // Внутренний путь: преломление на выходе либо полное внутреннее отражение.
        for (var bounce: i32 = 0; bounce < 4; bounce += 1) {
            let lo = inv * (in_pos - center);
            let ld = inv * in_dir;
            let ex = cube_exit_local(lo, ld, spec.half);

            if (ex.ok < 0.5) {
                break;
            }

            let p_b = in_pos + in_dir * ex.t;
            let n_b = rot * ex.n;
            path_len += ex.t;
            trans *= exp(-GLASS_ABSORB * ex.t);

            let cos_e = clamp(dot(in_dir, n_b), 0.0, 1.0);
            let f_e = fresnel_glass(cos_e);
            let k = 1.0 - IOR_GLASS * IOR_GLASS * (1.0 - cos_e * cos_e);

            if (k > 0.0) {
                exit_pos = p_b;
                exit_dir = refract(in_dir, -n_b, IOR_GLASS);
                exit_norm = n_b;
                exit_fresnel = f_e;
                exit_internal_dir = reflect(in_dir, n_b);
                exit_ok = true;
                break;
            }

            // Полное внутреннее отражение: остаёмся внутри стекла.
            in_pos = p_b;
            in_dir = reflect(in_dir, n_b);
        }

        let visible = (1.0 - f0) * trans;

        // Мягкое внутреннее свечение (объёмное ядро изнутри стекла).
        let local_entry = entry.p0;
        let local_dir = inv * ti;
        let dir_len2 = max(dot(local_dir, local_dir), 1e-6);
        let closest_t = clamp(-dot(local_entry, local_dir) / dir_len2, 0.0, max(path_len, 0.0));
        let closest = local_entry + local_dir * closest_t;
        let core = exp(-dot(closest, closest) / (spec.half * spec.half * 0.30));
        let inside_amount = 1.0 - exp(-path_len * 0.90);
        let pulse = 0.94 + 0.06 * sin(t * 1.35 + spec.phase * 3.0);
        let glow = (
            vec3<f32>(0.16, 0.30, 1.0) * (0.025 + 0.24 * core)
            + vec3<f32>(0.24, 0.16, 0.90) * (0.015 + 0.05 * core)
            + vec3<f32>(0.03, 0.06, 0.16)
        ) * inside_amount * pulse;
        radiance += pre * visible * glow;

        if (exit_ok) {
            // Приближение внутреннего отражения от выходной грани.
            radiance += pre * visible * compress_reflection(
                exit_fresnel * reflection_env(exit_pos, exit_internal_dir, res) * 0.30,
            );
            throughput = pre * visible * (1.0 - exit_fresnel);
            origin = exit_pos + exit_dir * 0.002;
            dir = exit_dir;
            floor_reflection_allowed = false;
            continue;
        }

        // Замкнутый полным внутренним отражением луч: добавляем мягкий блик.
        radiance += pre * trans * vec3<f32>(0.05, 0.10, 0.30);
        break;
    }

    return radiance;
}

// Луч камеры через точку `uv` (0..1) экрана. Камера с небольшим подъёмом вверх:
// горизонт оказывается ниже центра, как в референсе, а кубы парят над нижней
// частью кадра.
fn camera_ray(ro: vec3<f32>, uv: vec2<f32>, aspect: f32) -> vec3<f32> {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let aim = vec3<f32>(0.0, 2.05, 1.6);
    let fwd = normalize(aim - ro);
    let right = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), fwd));
    let up = cross(fwd, right);
    return normalize(fwd * FOCAL + right * ndc.x * aspect + up * ndc.y);
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let t = wave.misc.x;
    let res = resolution();
    let aspect = res.x / max(res.y, 1.0);
    let ro = camera_origin();
    let uv = frag_coord(input) / res;
    let texel = vec2<f32>(1.0 / res.x, 1.0 / res.y);

    // 4× SSAA (rotated grid): четыре луча на пиксель со сдвигами ±0.375/±0.125 px
    // сглаживают силуэты/рёбра стекла и горизонт сетки; дизеринг — после усреднения.
    let uv0 = uv + texel * vec2<f32>(-0.375, -0.125);
    let uv1 = uv + texel * vec2<f32>(0.125, -0.375);
    let uv2 = uv + texel * vec2<f32>(0.375, 0.125);
    let uv3 = uv + texel * vec2<f32>(-0.125, 0.375);

    let col = (
        trace_scene(ro, camera_ray(ro, uv0, aspect), res, t)
        + trace_scene(ro, camera_ray(ro, uv1, aspect), res, t)
        + trace_scene(ro, camera_ray(ro, uv2, aspect), res, t)
        + trace_scene(ro, camera_ray(ro, uv3, aspect), res, t)
    ) * 0.25;

    let noise = fract(sin(dot(frag_coord(input), vec2<f32>(12.9898, 78.233))) * 43758.5453);
    let dithered = col + vec3<f32>(noise - 0.5) / 255.0;

    return vec4<f32>(clamp(dithered, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
