// Порт shadertoy-шейдера «5-100»: двадцать синусоидальных линий в
// повёрнутых координатах. Исходник рисует сумму `vec3(wave_width * uv.x,
// wave_width * 0.4, wave_width * 0.8)` без нормализации — значения больше
// единицы обрезает unorm-таргет, как у Shadertoy.

const PI: f32 = 3.14159265358979323846;

fn rotate_2d(st_in: vec2<f32>, angle: f32) -> vec2<f32> {
    var st = st_in - vec2<f32>(0.5);
    st = mat2x2<f32>(cos(angle), -sin(angle), sin(angle), cos(angle)) * st;
    return st + vec2<f32>(0.5);
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    var uv = frag / res;
    var wave_color = vec3<f32>(0.0);

    uv = rotate_2d(uv, PI * 0.1 * t);

    var wave_width = 0.01;
    uv = 2.0 * uv;

    for (var i: f32 = 0.0; i < 20.0; i = i + 1.0) {
        uv.y = uv.y + 0.04 * sin(uv.x + i / 20.0 + t);
        wave_width = abs(1.0 / (250.0 * uv.y));
        wave_color = wave_color
            + vec3<f32>(wave_width * uv.x, wave_width * 0.4, wave_width * 0.8);
    }

    return vec4<f32>(wave_color, 1.0);
}
