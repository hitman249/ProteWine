// Порт shadertoy-шейдера «Glow sine waves»: десять светящихся
// синусоидальных волн с палитрой IQ, тональной компрессией ACES и
// несимметричной функцией расстояния (знак чередуется через mod(i, 2)).
//
// mod() для целочисленных i заменён на glsl_mod: WGSL `%` округляет к нулю.

const PI: f32 = 3.14159265359;

// Тональная компрессия из https://www.shadertoy.com/view/4ccBRB
fn aces_approx(v_in: vec3<f32>) -> vec3<f32> {
    let v = v_in * 0.6;
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((v * (a * v + b)) / (v * (c * v + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Палитра Inigo Quilez
fn palette_earthy(t: f32) -> vec3<f32> {
    let a = vec3<f32>(0.5, 0.5, 0.5);
    let b = vec3<f32>(0.5, 0.5, 0.5);
    let c = vec3<f32>(1.0, 1.0, 1.0);
    let d = vec3<f32>(0.0, 0.10, 0.20);
    return a + b * cos(6.28318 * (c * t + d));
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let uv = frag / res;

    let time = wave.misc.x * 0.075;
    let amount = 10.0;

    var sum_color = vec3<f32>(0.0);

    for (var i: f32 = 1.0; i <= amount; i = i + 1.0) {
        let n = i / amount;
        let osc = -cos(time * 4.0 * PI - i) * 0.5 + 0.5;

        var edge_yrange = 0.2;
        // Кромка поднимается слева.
        edge_yrange = edge_yrange * smoothstep(0.0, 0.75, uv.x);
        var edge_y = mix(
            0.5 - edge_yrange,
            0.5 + edge_yrange,
            sin(time * PI - i) * 0.5 + 0.5,
        );

        let freq = 5.0 * mix(0.5, 1.0, n);
        var amp = 0.15;
        // Амплитуда поднимается слева.
        amp = amp * smoothstep(0.0, 0.25, uv.x);

        let phase_offset = 1.5 * i;
        let wave_offset = sin(uv.x * PI * freq - time * 16.0 - phase_offset);
        edge_y = edge_y - wave_offset * amp;

        var dist_to_wave = uv.y - edge_y;
        // Знак чередуется у каждой второй волны.
        dist_to_wave = dist_to_wave * sign(glsl_mod(i, 2.0) - 0.5);
        // Похоже на abs, но с разными множителями для двух знаков.
        dist_to_wave = max(-dist_to_wave * 1.0, dist_to_wave * 10.0);

        let blend = mix(1.0, 1.75, osc);
        var weight = 1.0 / (0.001 + pow(dist_to_wave, blend));

        if (glsl_mod(i, 3.0) == 1.0) {
            weight = weight * 1.5;
        }

        var b = -cos(uv.x - n * PI * 2.0 - time) * 0.5 + 0.5;
        b = mix(0.2, 0.7, b);
        let wave_color = palette_earthy(b);

        let brightness = 0.04 / amount;
        sum_color = sum_color + wave_color * weight * brightness;
    }

    sum_color = aces_approx(sum_color);

    return vec4<f32>(sum_color, 1.0);
}
