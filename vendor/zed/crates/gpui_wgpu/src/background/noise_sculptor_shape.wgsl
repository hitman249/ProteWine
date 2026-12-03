// Порт shadertoy-шейдера «Noise sculptor shape»: десять слоёв синусоидальных
// профилей с гармониками 1/3/5/7, накопленных в `cbuff` и окрашенных в
// (0.2, 0.2, 0.57). Исходник считает `Q=5000.0`, но не использует его —
// константа не переносится.

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let uv = frag / res;

    let r = 0.2;
    let g = 0.2;
    let b = 0.57;

    let time = wave.misc.x * 4.0;
    let ot1 = 5.0;
    let ot3 = 2.0;
    let ot5 = 0.1;
    let ot7 = 0.01;
    let ot9 = 0.025;

    var cbuff = vec4<f32>(0.0);
    for (var i: f32 = 0.0; i < 10.0; i = i + 1.0) {
        let ip = i - 2.0;

        var nd = 1.0 / 4.0 * ot1 * sin(uv.x * 2.0 * 3.14 + ip * 0.4 + time * 0.05) / 2.0;
        nd = nd + 1.0 / 4.0 * ot3 * sin(3.0 * uv.x * 2.0 * 3.14 + ip * 0.4) / 2.0;
        nd = nd + 1.0 / 4.0 * ot5 * sin(5.0 * uv.x * 2.0 * 3.14 + ip * 0.4) / 2.0;
        nd = nd + 1.0 / 4.0 * ot7 * sin(7.0 * uv.x * 2.0 * 3.14 + ip * 0.4) / 2.0;

        nd = nd / 5.0;
        nd = nd + 0.5;

        let amnt_raw = 1.0 / abs(nd - uv.y) * 0.01;
        let amnt = smoothstep(0.01, 0.5 + 10.0 * uv.y, amnt_raw) * 5.5;
        let alpha = (10.0 - i) / 5.0;

        cbuff = cbuff + vec4<f32>(
            amnt * alpha * 0.3,
            amnt * 0.3 * alpha,
            amnt * uv.y * alpha,
            0.0,
        );
    }

    return vec4<f32>(cbuff.x * r, cbuff.y * g, cbuff.z * b, 1.0);
}
