// Порт shadertoy-шейдера «Cosmic Strands» (Noztol): семь слоёв twisted
// синусоидальных волокон с пульсацией яркости, радужным цветом и мягким
// фиолетовым фоном.
//
// Исходник вращает координаты строкой `uv *= rot` (вектор-строка умножается
// на матрицу). В WGSL умножение вектора на матрицу не определено, поэтому
// используется транспонированное вращение: `rotate(angle) * uv` с матрицей
// `mat2x2(cos, sin, -sin, cos)` — она даёт то же преобразование.

const ANGLE: f32 = 0.5;
const BACKGROUND: vec3<f32> = vec3<f32>(0.02, 0.0, 0.05);

fn rotate(r: f32) -> mat2x2<f32> {
    return mat2x2<f32>(cos(r), sin(r), -sin(r), cos(r));
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let full_time = wave.misc.x;
    let t = full_time * 0.2;

    var uv = (frag * 2.0 - res) / res.y;
    uv = uv * 1.5;

    var final_color = vec3<f32>(0.0);

    for (var i: f32 = 0.0; i < 7.0; i = i + 1.0) {
        // Скручивание пространства на каждом слое.
        uv = rotate(ANGLE) * uv;
        uv.y = uv.y + sin(uv.x * (1.5 + i * 0.2) + t * (1.2 + i * 0.5)) * 0.35;
        uv.x = uv.x + cos(uv.y * (1.2 + i * 0.3) - t * (0.8 + i * 0.4)) * 0.35;

        let glow = 0.015 / (abs(uv.y) + 0.01);

        let pulse = smoothstep(0.1, 0.9, sin(t * 6.0 + i * 2.14) * 0.5 + 0.5);
        let color = vec3<f32>(0.5)
            + 0.5 * cos(full_time * 0.3 + uv.xyx * 2.0 + vec3<f32>(0.0, 2.0, 4.0) + i * 0.8);

        final_color = final_color + glow * pulse * color;
    }

    final_color = final_color + BACKGROUND * length(uv);
    final_color = final_color / (vec3<f32>(1.0) + final_color);
    final_color = pow(final_color, vec3<f32>(0.7));

    return vec4<f32>(final_color, 1.0);
}
