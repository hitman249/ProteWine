// Базовый фон приложения: несколько медленно дышащих полупрозрачных волн
// с градиентным свечением у гребней.
//
// Палитра приходит из uniform'а (`base_top`/`base_bottom`/`crest`/`glow`),
// поэтому вариант не содержит констант цвета и используется как фон
// по умолчанию рядом с портированными shadertoy-шейдерами.

// Параметры одной волны. Все они независимы: каждая полоса дышит своим
// темпом, поэтому общая картина не повторяется.
struct WaveLayer {
    center: f32,
    amplitude: f32,
    thickness: f32,
    alpha: f32,
    phase: f32,
    rate: f32,
    frequency: f32,
};

// Профиль волны. Три медленные фазы считаются один раз и переиспользуются:
// форма, толщина и сила свечения меняются независимо, но без лишних
// тригонометрических вызовов на пиксель.
fn wave_profile(x: f32, t: f32, layer: WaveLayer) -> vec4<f32> {
    let phase = layer.phase + wave.misc.z;
    let drift = t * layer.rate;
    let tau = 6.283185;

    let breathe = sin(t * layer.rate * 0.41 + phase * 2.3);
    let amplitude = layer.amplitude * (0.72 + 0.28 * breathe);
    let broad = sin(x * tau * layer.frequency + drift + phase);

    let crest = layer.center
        + amplitude * broad
        + amplitude * 0.44
            * sin(x * tau * layer.frequency * 2.17 - drift * 0.63 + phase * 1.9);

    // Толщина полосы колышется вместе с широкой гармоникой, но в другом
    // масштабе — полоса не выглядит просто сдвинутой.
    let thickness = layer.thickness * (0.82 + 0.18 * broad);
    // x — гребень, y — толщина, z — «дыхание» интенсивности, w — широкая
    // гармоника для мерцания свечения.
    return vec4<f32>(crest, thickness, breathe, broad);
}

// Вклад одной волны: заливка полосы между гребнем и нижней границей плюс
// свечение у гребня. Возвращает premultiplied-цвет заливки и её альфу;
// свечение аддитивно, как ореол вокруг линии.
fn wave_layer(uv: vec2<f32>, t: f32, layer: WaveLayer) -> vec4<f32> {
    let profile = wave_profile(uv.x, t, layer);
    let crest = profile.x;
    let thickness = profile.y;
    let breathe = profile.z;
    let lower = crest + thickness;

    // Мягкая граница полосы: фиксированная ширина в uv-единицах выглядит
    // одинаково на любом разрешении и не требует производных.
    let aa = 0.0016;
    let inside = smoothstep(crest - aa, crest + aa, uv.y)
        * (1.0 - smoothstep(lower - aa, lower + aa, uv.y));
    let depth = clamp((uv.y - crest) / max(thickness, 0.0001), 0.0, 1.0);

    // Интенсивность каждой полосы живёт своим темпом: breathe уже посчитан.
    let intensity = wave.misc.w * layer.alpha * (0.68 + 0.32 * breathe);
    let fill = inside * intensity * (1.0 - 0.62 * depth);

    // Свечение гребня: узкая яркая линия и широкий мягкий ореол.
    let dy = abs(uv.y - crest);
    let line = 1.0 / (1.0 + dy * 220.0);
    let halo = 1.0 / (1.0 + dy * dy * 60.0);
    let shimmer = 0.55 + 0.45 * profile.w;
    let bloom = wave.misc.w * (line * 0.22 + halo * 0.10)
        * shimmer * layer.alpha;

    return vec4<f32>(
        wave.crest.rgb * fill + wave.glow.rgb * wave.glow.a * bloom,
        fill,
    );
}

// Базовый фон эталона плоский (`#3586ff`): градиент верх/низ и центральный
// bloom убраны, чтобы цвет вне волн совпадал с оригиналом пиксель в пиксель.
// Волны и их свечение остаются единственным источником объёма.
fn base_color(uv: vec2<f32>) -> vec3<f32> {
    return mix(
        wave.base_top.rgb,
        wave.base_bottom.rgb,
        smoothstep(0.0, 1.0, uv.y),
    );
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let t = wave.misc.x;
    var rgb = base_color(input.uv);

    // Волны идут от верхней к нижней; перекрытия дают более плотные полосы,
    // как у эталонных SVG-фонов.
    let upper = wave_layer(input.uv, t, WaveLayer(0.53, 0.060, 0.30, 0.20, 0.0, 0.13, 1.00));
    rgb = rgb * (1.0 - upper.a) + upper.rgb;
    let middle = wave_layer(input.uv, t, WaveLayer(0.40, 0.045, 0.22, 0.16, 2.1, 0.09, 1.30));
    rgb = rgb * (1.0 - middle.a) + middle.rgb;
    let lower = wave_layer(input.uv, t, WaveLayer(0.68, 0.040, 0.20, 0.14, 4.4, 0.11, 0.80));
    rgb = rgb * (1.0 - lower.a) + lower.rgb;
    let top = wave_layer(input.uv, t, WaveLayer(0.27, 0.032, 0.13, 0.09, 5.7, 0.07, 1.70));
    rgb = rgb * (1.0 - top.a) + top.rgb;

    // Дизеринг на полшага 8-битного кванта убирает полосы на плавном
    // градиенте; он стабилен в экранных координатах и не «шумит» при движении.
    let noise = fract(
        sin(dot(input.uv * wave.bounds.size, vec2<f32>(12.9898, 78.233)))
            * 43758.5453,
    );
    rgb += vec3<f32>(noise - 0.5) / 255.0;

    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
