// Порт shadertoy-шейдера «maxwell 145»: три синусоидальные волны, каждая
// модулирована лоренцианом по x, а расстояние до гребня сжато вторым
// лоренцианом Q = 100. Цвет линии — (1, 2, длина uv), поэтому зелёный
// канал выходит за 1 и обрезается unorm-таргетом, как на Shadertoy.
//
// `lorenzian(x, Q)` переопределяет Q как `1/(Q*Q)` до вычисления — это
// сохранено.

fn lorenzian(x: f32, q_in: f32) -> f32 {
    let q = 1.0 / (q_in * q_in);
    return q / (q + x * x);
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    var uv = frag / res * 2.0 - vec2<f32>(1.0);
    uv.x = uv.x * (res.x / res.y);

    let gd = length(uv);
    let col = vec3<f32>(1.0, 2.0, gd);

    var fin_col = vec3<f32>(0.0);

    for (var i: f32 = 0.0; i < 3.0; i = i + 1.0) {
        let speed = 3.0 - i;
        let amp = lorenzian(uv.x, 1.0);
        let freq = 4.0;

        var d = amp * sin((uv.x + t * 0.2 * speed) * freq) - uv.y;
        d = lorenzian(d, 100.0);

        fin_col = fin_col + d * col;
    }

    return vec4<f32>(fin_col, 1.0);
}
