//! Аппаратный анимированный фон окна ProteWine.
//!
//! Фон больше не растеризуется на CPU и не приходит из SVG: сцена получает
//! одну процедурную поверхность, которую `gpui_wgpu` рисует WGSL-шейдером
//! (Vulkan или OpenGL ES). Кадры лишь обновляют uniform с временем, поэтому
//! стоимость кадра — один draw call на полноэкранный треугольник.
//!
//! Кадры фона запрашивает нативный тикер `GpuixView` через
//! `Window::request_present_cached_frame`: он представляет уже собранную
//! сцену без полного обхода retained-tree и Svelte-мутаций. Фон замирает,
//! когда окно не в фокусе, когда включён `reduce_motion` и на программном
//! растеризаторе (`llvmpipe`/`lavapipe`): тогда шейдер получает `paused` и
//! не продвигает свою фазу, а кадры из-за фона больше не запрашиваются.
//!
//! Приложение передаёт сохранённый вариант из `settings.json` (по умолчанию
//! Breathe) через `WindowOptions.background`; только явный выбор Random
//! оставляет вариант пустым, и тогда выбирается случайный из
//! `WaveShader::BACKGROUNDS` (без служебного FpsTest). Активный вариант хранится в
//! `AtomicU8` (а не в `OnceLock`), поэтому его можно переключить в рантайме —
//! настройка Background применяет выбранный фон сразу, не пересоздавая окно.

use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{canvas, rgb, Hsla, IntoElement, Styled, WaveBackground, WaveShader};

/// Значение «вариант ещё не выбран». Первый кадр (или явный вызов
/// `set_background_shader`) фиксирует вариант до конца жизни процесса.
const UNSET: u8 = u8::MAX;

static BACKGROUND_SHADER: AtomicU8 = AtomicU8::new(UNSET);

fn shader_by_index(index: u8) -> WaveShader {
    WaveShader::ALL
        .get(index as usize)
        .copied()
        .unwrap_or(WaveShader::Breathe)
}

/// Вариант фона из `PROTEWINE_BACKGROUND`; пустое или неизвестное имя даёт
/// случайный выбор. Переменная остаётся отладочным механизмом для скриншотов
/// и систем с поломанным Vulkan-драйвером.
fn background_from_env() -> WaveShader {
    match std::env::var("PROTEWINE_BACKGROUND") {
        Ok(name) if !name.trim().is_empty() => match WaveShader::from_name(&name) {
            Some(shader) => shader,
            None => {
                log::warn!(
                    "unknown PROTEWINE_BACKGROUND={name:?}; choosing a random background shader"
                );
                random_background_shader()
            }
        },
        _ => random_background_shader(),
    }
}

/// Активный вариант. Первый вызов выбирает его из переменной окружения или
/// случайно и фиксирует в `AtomicU8`; последующие вызовы только читают.
pub(crate) fn background_shader() -> WaveShader {
    let index: u8 = BACKGROUND_SHADER.load(Ordering::Acquire);

    if UNSET != index {
        return shader_by_index(index);
    }

    let shader: WaveShader = background_from_env();

    match BACKGROUND_SHADER.compare_exchange(
        UNSET,
        shader.index() as u8,
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        Ok(_) => {
            log::info!("background shader: {}", shader.name());
            shader
        }
        Err(index) => shader_by_index(index),
    }
}

/// Переключить активный вариант во время работы окна.
///
/// Имя нормализуется так же, как `PROTEWINE_BACKGROUND` (`5-100`,
/// `chilly waves 2`, `CHILLY_WAVES_2`). Специальное имя `random` выбирает
/// новый случайный вариант прямо сейчас — это нужно предпросмотру настройки.
/// Возвращает выбранный шейдер или ошибку для неизвестного имени.
pub(crate) fn set_background_shader(name: &str) -> Result<WaveShader, String> {
    let normalized: String = name.trim().to_ascii_lowercase();

    let shader: WaveShader = if "random" == normalized {
        random_background_shader()
    } else {
        WaveShader::from_name(name)
            .ok_or_else(|| format!("unknown background shader {name:?}"))?
    };

    BACKGROUND_SHADER.store(shader.index() as u8, Ordering::Release);
    log::info!("background shader: {}", shader.name());

    Ok(shader)
}

/// Стабильное имя активного варианта; используется для восстановления фона
/// после отмены предпросмотра в настройках.
pub(crate) fn background_shader_name() -> &'static str {
    background_shader().name()
}

/// Служебный шейдер окна FPS Test анимируется даже на программном
/// растеризаторе и игнорирует reduce-motion: это отдельное окно предпросмотра
/// мониторинга, где вращение кубов — часть демонстрируемой сцены.
pub(crate) fn animates_on_software() -> bool {
    WaveShader::FpsTest == background_shader()
}

/// Случайный вариант без внешних крейтов: `RandomState` получает ключи от OS
/// при создании, поэтому выбор разный у каждого процесса. Служебный FpsTest в
/// пользовательский случайный выбор не входит.
fn random_background_shader() -> WaveShader {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher as _, Hasher as _};

    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(0);
    let index: usize = (hasher.finish() as usize) % WaveShader::BACKGROUNDS.len();
    WaveShader::BACKGROUNDS[index]
}

/// Параметры фона. Для `Breathe` палитра повторяет эталон: плоский синий
/// фон `#3586ff` с белыми полупрозрачными волнами (верх и низ один и тот же
/// цвет, объём дают только волны). Портированные shadertoy-варианты
/// игнорируют цвета палитры и рисуют свои константы; время им нужно из
/// `misc.x`.
fn background_params(paused: bool) -> WaveBackground {
    let mut glow: Hsla = Hsla::from(rgb(0xcfe9ff));
    glow.a = 0.55;

    WaveBackground {
        shader: background_shader(),
        base_top: Hsla::from(rgb(0x3586ff)),
        base_bottom: Hsla::from(rgb(0x3586ff)),
        crest: Hsla::from(rgb(0xffffff)),
        glow,
        seed: 0.37,
        intensity: 1.0,
        paused,
    }
}

/// Полноэкранная процедурная поверхность под всем деревом элементов.
///
/// `paused` замораживает фазу (нет фокуса, reduce-motion, программный GPU).
/// Когда фон анимируется на аппаратном GPU, `GpuixView` запускает нативный
/// тикер, который повторно представляет уже готовую сцену.
pub(crate) fn wave_background(paused: bool) -> impl IntoElement {
    let params: WaveBackground = background_params(paused);

    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| window.paint_wave_background(bounds, params),
    )
    .absolute()
    .size_full()
}
