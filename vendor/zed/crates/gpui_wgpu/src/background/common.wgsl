// Общая часть всех фоновых шейдеров ProteWine.
//
// Каждый вариант фона — это `common.wgsl` + файл с `fs_wave`. Uniform'ы,
// клип и полноэкранный треугольник живут здесь, поэтому портированные
// shadertoy-шейдеры не дублируют транспорт.
//
// Один fullscreen-треугольник, никаких текстур и storage-буферов, поэтому
// вариант одинаково работает на Vulkan и на OpenGL ES 3 (downlevel-профиль
// wgpu). Время приходит из uniform-буфера: кадр не требует новых пикселей.

struct Globals {
    viewport_size: vec2<f32>,
    premultiplied_alpha: u32,
    pad: u32,
};

struct Bounds {
    origin: vec2<f32>,
    size: vec2<f32>,
};

struct WaveParams {
    bounds: Bounds,
    content_mask: Bounds,
    base_top: vec4<f32>,
    base_bottom: vec4<f32>,
    crest: vec4<f32>,
    glow: vec4<f32>,
    // elapsed, paused, seed, intensity
    misc: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var<uniform> wave: WaveParams;

fn to_device_position(position: vec2<f32>) -> vec4<f32> {
    let device = position / globals.viewport_size * vec2<f32>(2.0, -2.0)
        + vec2<f32>(-1.0, 1.0);
    return vec4<f32>(device, 0.0, 1.0);
}

fn distance_from_clip_rect_impl(position: vec2<f32>, clip: Bounds) -> vec4<f32> {
    let tl = position - clip.origin;
    let br = clip.origin + clip.size - position;
    return vec4<f32>(tl.x, tl.y, br.x, br.y);
}

fn distance_from_clip_rect(unit_vertex: vec2<f32>, bounds: Bounds, clip: Bounds) -> vec4<f32> {
    return distance_from_clip_rect_impl(
        unit_vertex * bounds.size + bounds.origin,
        clip,
    );
}

struct WaveVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) clip_distances: vec4<f32>,
};

@vertex
fn vs_wave(@builtin(vertex_index) vertex_id: u32) -> WaveVarying {
    // Полоса треугольников: (0,0), (1,0), (0,1), (1,1).
    let unit = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));

    var out: WaveVarying;
    out.position = to_device_position(unit * wave.bounds.size + wave.bounds.origin);
    out.uv = unit;
    out.clip_distances = distance_from_clip_rect(unit, wave.bounds, wave.content_mask);
    return out;
}

// Координата пикселя внутри поверхности и её размер в физических пикселях —
// те же величины, что Shadertoy отдаёт в `gl_FragCoord` и `iResolution`.
// В кэше программного растеризатора origin = 0 и size = размер текстуры.
fn frag_coord(input: WaveVarying) -> vec2<f32> {
    return input.position.xy - wave.bounds.origin;
}

fn resolution() -> vec2<f32> {
    return wave.bounds.size;
}

// GLSL `mod()` — остаток с округлением вниз. WGSL `%` округляет к нулю,
// поэтому для отрицательных аргументов результат отличается.
fn glsl_mod(x: f32, y: f32) -> f32 {
    return x - y * floor(x / y);
}

// smoothstep с любой парой границ, включая обратную (edge0 > edge1).
// GLSL.std.450 объявляет такой вызов неопределённым, а исходные шейдеры
// используют его для инвертированных кромок (мягкая граница полосы,
// кромка круга, `SS(l,s)` в Sin move).
fn glsl_smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}
