// Порт shadertoy-шейдера «Signal - First Wave» (Vincent Hiribarren,
// CC-BY-NC-SA-4.0): сигнал из восьми гармоник с lacunarity и случайными
// фазами/амплитудами, сглаженный bloom и палитра IQ.
//
// Исходник читает `SIGNAL_FREQ_BASE = 0.0` и `SIGNAL_LACUNARITY = 1.0`;
// частота гармоники равна номеру. Производная сигнала считается конечной
// разностью с шагом 0.01, как в исходнике.

const SIGNAL_SIZE_PIXEL: f32 = 10.0;
const SIGNAL_SPEED_X: f32 = 0.2;
const SIGNAL_BLOOM_STRENGTH: f32 = 0.008;
const SIGNAL_COLOR_SPREAD: f32 = 0.1;

const SIGNAL_FREQ_BASE: f32 = 0.0;
const SIGNAL_LACUNARITY: f32 = 1.0;
const SIGNAL_HARMONICS: i32 = 8;

const SIGNAL_PALETTE_LUMINOSITY: vec3<f32> = vec3<f32>(0.5, 0.5, 0.5);
const SIGNAL_PALETTE_CONTRAST: vec3<f32> = vec3<f32>(0.5, 0.5, 0.5);
const SIGNAL_PALETTE_FREQUENCE: vec3<f32> = vec3<f32>(1.0, 1.0, 1.0);
const SIGNAL_PALETTE_PHASE: vec3<f32> = vec3<f32>(0.0, 0.33, 0.67);

const PI: f32 = 3.14;

fn iq_color_palette(t: f32, a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, d: vec3<f32>) -> vec3<f32> {
    return a + b * cos(6.28318 * (c * t + d));
}

fn signal_color(unit_val: f32) -> vec3<f32> {
    return iq_color_palette(
        unit_val,
        SIGNAL_PALETTE_LUMINOSITY,
        SIGNAL_PALETTE_CONTRAST,
        SIGNAL_PALETTE_FREQUENCE,
        SIGNAL_PALETTE_PHASE,
    );
}

fn signal_shift_x(uv_x: f32, t: f32) -> f32 {
    return uv_x + SIGNAL_SPEED_X * t;
}

fn random(n: f32) -> f32 {
    return fract(sin(n) * 43758.5453123);
}

fn noisy_signal(t_in: f32, t: f32) -> f32 {
    var signal = 0.0;
    var total_amp = 0.0;

    for (var i: i32 = 1; i <= SIGNAL_HARMONICS; i = i + 1) {
        let freq = SIGNAL_FREQ_BASE + SIGNAL_LACUNARITY * f32(i);
        let phase = random(freq) * 2.0 * PI;
        let base_amp = random(freq + 0.5);
        let time_mod = 0.5 + 0.5 * sin(t * 0.5 + freq);
        let amp = base_amp * time_mod;

        signal = signal + amp * sin(freq * t_in + phase);
        total_amp = total_amp + amp;
    }

    return 0.9 * signal / total_amp;
}

fn noisy_signal_derivative(x: f32, t: f32) -> f32 {
    const H: f32 = 0.01;
    return (noisy_signal(x + H, t) - noisy_signal(x - H, t)) / (2.0 * H);
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let t = wave.misc.x;

    let uv_norm = frag / res;
    let uv = 2.0 * (uv_norm - vec2<f32>(0.5)) * vec2<f32>(res.x / res.y, 1.0);

    let pixel_size = 1.0 / res.y;
    let shifted_x = signal_shift_x(uv.x, t);

    // Расстояние до сигнала с поправкой на наклон кривой (IQ distance).
    var signal_distance = abs(noisy_signal(shifted_x, t) - uv.y);
    let slope = noisy_signal_derivative(shifted_x, t);
    signal_distance = signal_distance / sqrt(1.0 + slope * slope);

    let signal_coeff = SIGNAL_BLOOM_STRENGTH
        / max(
            0.0001,
            signal_distance - SIGNAL_SIZE_PIXEL * pixel_size + SIGNAL_BLOOM_STRENGTH,
        );

    let col = signal_coeff * signal_color(SIGNAL_COLOR_SPREAD * signal_shift_x(uv.x, t));

    return vec4<f32>(col, 1.0);
}
