// Порт shadertoy-шейдера «waves01»: двадцать синусоидальных линий,
// накопленных в `vec3(width * uv.x, width * 0.4, width * uv.y * 0.8)` после
// поворота координат на `PI * 0.1 * iTime * 0.5`.
//
// Матрица вращения в исходнике стоит слева; WGSL-конструктор column-major,
// поэтому аргументы копируются один-в-один и `mat * vec` совпадает с GLSL.

const PI: f32 = 3.1415926535;

fn rot2d(st: vec2<f32>, angle: f32) -> vec2<f32> {
    return mat2x2<f32>(cos(angle), -sin(angle), sin(angle), cos(angle)) * st;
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

    uv = rot2d(uv, PI * 0.1 * t * 0.5);

    var width = 0.01;
    uv = uv * 2.0;

    var color = vec3<f32>(0.0);

    for (var i: f32 = 0.0; i < 20.0; i = i + 1.0) {
        uv.y = uv.y + 0.04 * sin(uv.x + i / 20.0 + t);
        width = abs(1.0 / (250.0 * uv.y));
        color = color + vec3<f32>(width * uv.x, width * 0.4, width * uv.y * 0.8);
    }

    return vec4<f32>(color, 1.0);
}
