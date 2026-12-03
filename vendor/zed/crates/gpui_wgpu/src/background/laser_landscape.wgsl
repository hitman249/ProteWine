// Порт shadertoy-шейдера «Laser Landscape»: raymarch-камера над тремя
// сетчатыми лазерными плоскостями, пульсирующее ядро, энергетические шары,
// частицы, туманность, радиальный blur и CRT-постобработка.
//
// Отличия от исходника:
// - `normalize(uv)` в радиальном blur заменён на нулевой вектор при
//   `length(uv) == 0`: иначе normalize нуля даёт NaN, и `radialBlur = 0`
//   умножает его на ноль, отравляя центральный пиксель;
// - `vec3(p.xyx)` записан как `vec3(p.x, p.y, p.x)`.

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((p3.x + p3.y) * p3.z);
}

fn hash13(p3_in: vec3<f32>) -> f32 {
    var p3 = fract(p3_in * 0.1031);
    p3 = p3 + dot(p3, p3.zyx + vec3<f32>(31.32));
    return fract((p3.x + p3.y) * p3.z);
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 = p3 + dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((p3.xx + p3.yz) * p3.zy);
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    let uv = (frag * 2.0 - res) / res.y;

    // Камера медленно облетает сцену вокруг начала координат.
    let ro = vec3<f32>(
        sin(t * 0.15) * 3.5,
        1.5 + sin(t * 0.1) * 0.3,
        cos(t * 0.15) * 3.5,
    );
    let look_at = vec3<f32>(0.0);
    let forward = normalize(look_at - ro);
    let right = normalize(cross(forward, vec3<f32>(0.0, 1.0, 0.0)));
    let up = normalize(cross(right, forward));

    // Временной AA: дрожание выборки по экранному кваду.
    let jitter = hash22(frag + vec2<f32>(t)) - vec2<f32>(0.5);
    let sample_uv = uv + jitter / res;

    let rd = normalize(sample_uv.x * right + sample_uv.y * up + forward * 1.5);
    var col = vec3<f32>(0.02, 0.01, 0.05);

    // Пульсирующее энергетическое ядро в центре сцены.
    let core_pulse = sin(t * 3.0) * 0.5 + 0.5;
    let core_pos = vec3<f32>(0.0);
    let to_core = normalize(core_pos - ro);
    var core_glow = max(0.0, dot(rd, to_core));
    core_glow = pow(core_glow, 8.0) * (0.3 + core_pulse * 0.2);
    col = col + vec3<f32>(0.8, 0.3, 1.0) * core_glow;

    // Многослойная туманность.
    let nebula1 = sin(rd.y * 12.0 + t * 0.25) * 0.5 + 0.5;
    let nebula2 = cos(rd.x * 8.0 - t * 0.15) * 0.3 + 0.7;
    let nebula3 = sin(dot(rd.xz, vec2<f32>(0.707, 0.707)) * 5.0 + t * 0.1) * 0.4 + 0.6;

    let nebula_color1 = vec3<f32>(0.1, 0.05, 0.2) * nebula1 * 0.1;
    let nebula_color2 = vec3<f32>(0.08, 0.02, 0.15) * nebula2 * 0.08;
    let nebula_color3 = mix(
        vec3<f32>(0.12, 0.08, 0.25),
        vec3<f32>(0.15, 0.02, 0.3),
        sin(t * 0.2) * 0.5 + 0.5,
    ) * nebula3 * 0.05;
    col = col + nebula_color1 + nebula_color2 + nebula_color3;

    // Сканирующий лазерный луч.
    let scan_angle = t * 2.0;
    let scan_dir = vec2<f32>(sin(scan_angle), cos(scan_angle));
    var scan_beam = max(0.0, dot(normalize(rd.xz), scan_dir));
    scan_beam = pow(scan_beam, 32.0) * (0.4 + sin(t * 8.0) * 0.3);
    col = col + vec3<f32>(0.0, 0.8, 1.0) * scan_beam * 0.3;

    // Три лазерные плоскости с анимированной сеткой.
    for (var k: i32 = 0; k < 3; k = k + 1) {
        let plane_y = f32(k - 1) * 1.2 - 0.8;
        let plane_t = (plane_y - ro.y) / rd.y;

        if (plane_t > 0.001) {
            var pos = ro + rd * plane_t;
            let dist = length(pos.xz);

            // Сетка смещается шумом из синусов.
            let noise_input = pos.xz * 0.8 + vec2<f32>(t * 0.3 + f32(k));
            let pos_shift = vec2<f32>(
                sin(noise_input.x * 2.0) * sin(noise_input.y * 2.0) * 0.4,
            );
            // WGSL не разрешает присваивание многосоставному swizzle —
            // переписываем x и z по отдельности.
            let shifted_xz = pos.xz + pos_shift;
            pos.x = shifted_xz.x;
            pos.z = shifted_xz.y;

            let grid_pos = pos.xz * 1.8;
            let grid = abs(fract(grid_pos) - vec2<f32>(0.5));
            let dist_to_edge = min(grid.x, grid.y);

            let blur = mix(0.008, 0.04, smoothstep(1.5, 10.0, dist));
            let lasers = 1.0 - smoothstep(0.0, blur, dist_to_edge);

            var laser_color = vec3<f32>(0.0);
            if (k == 0) {
                laser_color = vec3<f32>(1.0, 0.15, 0.1);
            } else if (k == 1) {
                laser_color = vec3<f32>(0.1, 1.0, 0.2);
            } else {
                laser_color = vec3<f32>(0.2, 0.4, 1.0);
            }

            let pulse = sin(t * 4.0 + f32(k) * 2.094) * 0.3 + 0.7;
            laser_color = laser_color * pulse;

            let fade = exp(-dist * 0.25);
            let detail = mix(1.0, 0.6, smoothstep(3.0, 15.0, dist));

            var glow = 0.0;
            if (dist_to_edge < 0.15) {
                glow = 0.02 / (dist_to_edge * 8.0 + 0.01) * detail;
                // Обратные границы: свечение гаснет к краю ячейки.
                glow = glow * glsl_smoothstep(0.15, 0.05, dist_to_edge);
            }

            // Электрические дуги между узлами сетки.
            let arc_noise = hash13(vec3<f32>(pos.xz * 5.0, t));
            if (arc_noise > 0.98 && dist < 8.0) {
                let arc_pos = fract(pos.xz * 3.0);
                let arc = glsl_smoothstep(0.3, 0.0, length(arc_pos - vec2<f32>(0.5)));
                col = col + laser_color * arc * 2.0 * fade;
            }

            let emission = pow(lasers, 0.7) * fade * 0.5;

            col = col + laser_color * (lasers * fade * detail);
            col = col + laser_color * (glow * fade);
            col = col + laser_color * (emission * 0.3);
        }
    }

    // Энергетические шары, плавающие вокруг сцены.
    for (var i: i32 = 0; i < 4; i = i + 1) {
        let orb_time = t * 0.5 + f32(i) * 1.57;
        let orb_pos = vec3<f32>(
            sin(orb_time + f32(i)) * 2.0,
            cos(orb_time * 0.7) * 1.5,
            cos(orb_time + f32(i)) * 2.0,
        );

        let to_orb = orb_pos - ro;
        let orb_dist = length(to_orb);
        let orb_dir = normalize(to_orb);

        var orb_glow = max(0.0, dot(rd, orb_dir));
        orb_glow = pow(orb_glow, 16.0) * 2.0 / (1.0 + orb_dist * 0.5) * 0.6;

        var orb_color = vec3<f32>(0.0);
        if (i == 0) {
            orb_color = vec3<f32>(1.0, 0.3, 0.1);
        } else if (i == 1) {
            orb_color = vec3<f32>(0.1, 1.0, 0.3);
        } else if (i == 2) {
            orb_color = vec3<f32>(0.3, 0.1, 1.0);
        } else {
            orb_color = vec3<f32>(1.0, 0.8, 0.2);
        }

        col = col + orb_color * orb_glow;
    }

    // Частицы на стабильной целочисленной сетке в двенадцати слоях глубины.
    for (var i: i32 = 0; i < 12; i = i + 1) {
        let depth = 3.0 + f32(i) * 3.0;
        let particle_pos = ro + rd * depth;

        let grid_pos = floor(particle_pos * 8.0);
        let particle = hash13(grid_pos + vec3<f32>(f32(i) * 100.0));

        if (particle > 0.99) {
            let size = mix(0.001, 0.006, hash13(grid_pos * 1.37));
            let local_pos = fract(particle_pos * 8.0) - vec3<f32>(0.5);
            let dist_to_center = length(local_pos);

            var particle_glow = glsl_smoothstep(size, 0.0, dist_to_center);
            particle_glow = particle_glow * pow(particle, 6.0) * 0.6;

            let particle_color = mix(
                vec3<f32>(0.7, 0.8, 1.0),
                vec3<f32>(1.0, 0.9, 0.5),
                hash13(grid_pos),
            );

            col = col + particle_color * particle_glow;
        }
    }

    // Радиальный blur: исходник сэмплирует окрестность упрощённо, только
    // фон и туманность.
    let radial_blur = length(uv) * 0.1;
    var blur_dir = vec2<f32>(0.0);
    if (length(uv) > 0.0001) {
        blur_dir = normalize(uv) * radial_blur * sin(t * 0.5) * 0.3;
    }

    var blur_color = vec3<f32>(0.0);
    for (var i: i32 = -1; i <= 1; i = i + 1) {
        let sample_pos = uv + blur_dir * (f32(i) * 0.3);
        blur_color = blur_color + vec3<f32>(0.02, 0.01, 0.05) * 0.1;

        let blur_nebula = sin(sample_pos.y * 12.0 + t * 0.25) * 0.5 + 0.5;
        blur_color = blur_color + vec3<f32>(0.1, 0.05, 0.2) * blur_nebula * 0.05;
    }
    blur_color = blur_color / vec3<f32>(3.0);
    col = mix(col, blur_color, radial_blur * 0.3);

    // Постобработка: виньетка, RGB-shift, грейдинг, сатурация, мерцание,
    // зерно, CRT-сканлайны и тональная компрессия.
    var vignette = 1.0 - smoothstep(0.3, 1.2, length(uv));
    vignette = mix(0.6, 1.0, vignette);
    col = col * vignette;

    let shift_amount = sin(t * 2.0) * 0.003 + 0.001;
    col = vec3<f32>(
        col.r * (1.0 + shift_amount * 2.0),
        col.g,
        col.b * (1.0 - shift_amount * 2.0),
    );
    col = clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));

    col = pow(col, vec3<f32>(0.85));
    col = col * 0.6 + 0.4 * col * col;
    col = col + vec3<f32>(1.0, 0.8, 0.5) * col.r * 0.1;

    col = (col - vec3<f32>(0.5)) * 1.2 + vec3<f32>(0.5);
    let luminance = vec3<f32>(0.299, 0.587, 0.114);
    let luma = dot(col, luminance);
    col = mix(vec3<f32>(luma), col, 1.3);

    let flicker = 0.95 + hash12(frag * 0.1 + vec2<f32>(t * 10.0)) * 0.1;
    col = col * flicker;

    let grain = hash12(frag + vec2<f32>(t)) - 0.5;
    col = col + vec3<f32>(grain * 0.015 * (1.0 - vignette));

    let scanlines = sin(frag.y * 3.14159 * 2.0) * 0.1 + 0.9;
    col = col * scanlines;

    col = col / (vec3<f32>(1.0) + col);

    return vec4<f32>(col, 1.0);
}
