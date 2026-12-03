// Порт shadertoy-шейдера «Plasma Waves»: шестнадцать групп плазменных линий,
// каждая со своей шириной/смещением, плюс бегущие круги и нелинейная
// турбулентность координат. Отладочная сетка из исходника не включена
// (строка `debug grid` там закомментирована).

const OVERALL_SPEED: f32 = 0.05;
const GRID_SMOOTH_WIDTH: f32 = 0.015;
const AXIS_WIDTH: f32 = 0.05;
const MAJOR_LINE_WIDTH: f32 = 0.025;
const MINOR_LINE_WIDTH: f32 = 0.0125;
const MAJOR_LINE_FREQUENCY: f32 = 5.0;
const MINOR_LINE_FREQUENCY: f32 = 1.0;
const SCALE: f32 = 5.0;
const LINE_COLOR: vec4<f32> = vec4<f32>(0.25, 0.5, 1.0, 1.0);
const MIN_LINE_WIDTH: f32 = 0.02;
const MAX_LINE_WIDTH: f32 = 0.5;
const LINE_SPEED: f32 = 1.0 * OVERALL_SPEED;
const LINE_AMPLITUDE: f32 = 1.0;
const LINE_FREQUENCY: f32 = 0.2;
const WARP_SPEED: f32 = 0.2 * OVERALL_SPEED;
const WARP_FREQUENCY: f32 = 0.5;
const WARP_AMPLITUDE: f32 = 1.0;
const OFFSET_FREQUENCY: f32 = 0.5;
const OFFSET_SPEED: f32 = 1.33 * OVERALL_SPEED;
const MIN_OFFSET_SPREAD: f32 = 0.6;
const MAX_OFFSET_SPREAD: f32 = 2.0;
const LINES_PER_GROUP: i32 = 16;

fn draw_circle(pos: vec2<f32>, radius: f32, coord: vec2<f32>) -> f32 {
    // Обратные границы: 1 внутри круга, 0 снаружи.
    return glsl_smoothstep(radius + GRID_SMOOTH_WIDTH, radius, length(coord - pos));
}

fn draw_smooth_line(pos: f32, half_width: f32, coord: f32) -> f32 {
    return glsl_smoothstep(half_width, 0.0, abs(pos - coord));
}

fn draw_crisp_line(pos: f32, half_width: f32, coord: f32) -> f32 {
    return glsl_smoothstep(half_width + GRID_SMOOTH_WIDTH, half_width, abs(pos - coord));
}

fn draw_periodic_line(freq: f32, width: f32, coord: f32) -> f32 {
    return draw_crisp_line(freq / 2.0, width, abs(glsl_mod(coord, freq) - freq / 2.0));
}

// Не шум, а сумма трёх косинусов — дешёвая «фурье-турбулентность».
fn random(t: f32) -> f32 {
    return (cos(t) + cos(t * 1.3 + 1.3) + cos(t * 1.4 + 1.4)) / 3.0;
}

fn get_plasma_y(x: f32, horizontal_fade: f32, offset: f32, time: f32) -> f32 {
    return random(x * LINE_FREQUENCY + time * LINE_SPEED) * horizontal_fade * LINE_AMPLITUDE + offset;
}

@fragment
fn fs_wave(input: WaveVarying) -> @location(0) vec4<f32> {
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let frag = frag_coord(input);
    let res = resolution();
    let time = wave.misc.x;

    let uv = frag / res;
    var space = (frag - res / 2.0) / res.x * 2.0 * SCALE;

    let horizontal_fade = 1.0 - (cos(uv.x * 6.28) * 0.5 + 0.5);
    let vertical_fade = 1.0 - (cos(uv.y * 6.28) * 0.5 + 0.5);

    // Нелинейные преобразования (ветер/турбулентность).
    space.y = space.y
        + random(space.x * WARP_FREQUENCY + time * WARP_SPEED)
        * WARP_AMPLITUDE * (0.5 + horizontal_fade);
    space.x = space.x
        + random(space.y * WARP_FREQUENCY + time * WARP_SPEED + 2.0)
        * WARP_AMPLITUDE * horizontal_fade;

    let bg0 = LINE_COLOR * 0.5;
    let bg1 = LINE_COLOR - vec4<f32>(0.2, 0.2, 0.7, 1.0);

    var lines = vec4<f32>(0.0);

    for (var l: i32 = 0; l < LINES_PER_GROUP; l = l + 1) {
        let normalized_line_index = f32(l) / f32(LINES_PER_GROUP);
        let offset_time = time * OFFSET_SPEED;
        let offset_position = f32(l) + space.x * OFFSET_FREQUENCY;
        let rand = random(offset_position + offset_time) * 0.5 + 0.5;
        let half_width = mix(MIN_LINE_WIDTH, MAX_LINE_WIDTH, rand * horizontal_fade) / 2.0;
        let offset = random(offset_position + offset_time * (1.0 + normalized_line_index))
            * mix(MIN_OFFSET_SPREAD, MAX_OFFSET_SPREAD, horizontal_fade);
        let line_position = get_plasma_y(space.x, horizontal_fade, offset, time);
        var line = draw_smooth_line(line_position, half_width, space.y) / 2.0
            + draw_crisp_line(line_position, half_width * 0.15, space.y);

        let circle_x = glsl_mod(f32(l) + time * LINE_SPEED, 25.0) - 12.0;
        let circle_position = vec2<f32>(circle_x, get_plasma_y(circle_x, horizontal_fade, offset, time));
        let circle = draw_circle(circle_position, 0.01, space) * 4.0;

        line = line + circle;
        lines = lines + line * LINE_COLOR * rand;
    }

    var color = mix(bg0, bg1, uv.x);
    color = color * vertical_fade;
    color.a = 1.0;
    color = color + lines;

    return color;
}
