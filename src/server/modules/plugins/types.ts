/**
 * Режим DXVK в одном пункте меню: выключено, обычная сборка либо async-сборка.
 * Значение хранится в `settings.json` как `plugins.dxvk`, поэтому два варианта
 * невозможно включить одновременно.
 */
export enum DxvkModes {
  DISABLE = 'disable',
  ENABLE = 'enable',
  ENABLE_ASYNC = 'enable-async',
}

/**
 * Графический API, через который MangoHud рисует оверлей в игре.
 * `VULKAN` — implicit-слой Vulkan (`MANGOHUD=1`), `OPENGL` — preload
 * `libMangoHud_shim.so`, перехватывающий вызовы GL.
 */
export enum FpsModes {
  VULKAN = 'vulkan',
  OPENGL = 'opengl',
}

export enum FsrModes {
  DISABLE = '',
  ULTRA = 'ultra',
  QUALITY = 'quality',
  BALANCED = 'balanced',
  PERFORMANCE = 'performance',
}

export enum BiasModes {
  DISABLE = '',
  ULTRA = '38',
  QUALITY = '58',
  BALANCED = '79',
  PERFORMANCE = '100',
}

export enum FsrSharpening {
  SHARP = '0',
  LEVEL1 = '1',
  DEFAULT = '2',
  LEVEL3 = '3',
  LEVEL4 = '4',
  BLUR = '5',
}

export enum MouseOverrideAcceleration {
  ENABLE = 'enable',
  DISABLE = 'disable',
  FORCE = 'force',
}

/**
 * Варианты фонового шейдера окна. Значения совпадают со стабильными именами
 * `gpui::WaveShader` (`vendor/zed/crates/gpui/src/scene.rs`), поэтому имя
 * передаётся в хост без преобразований. `RANDOM` — случайный выбор на старте.
 */
export enum Backgrounds {
  RANDOM = 'random',
  BREATHE = 'breathe',
  FIVE_HUNDRED = '5_100',
  CHILLY_WAVES_2 = 'chilly_waves_2',
  MENU_EFFECT = 'menu_effect',
  NOISE_SCULPTOR_SHAPE = 'noise_sculptor_shape',
  PLASMA_WAVES = 'plasma_waves',
  SIN_MOVE = 'sin_move',
  SINEBABE = 'sinebabe',
  WAVING_LIGHTS = 'waving_lights',
  GLOW_SINE_WAVES = 'glow_sine_waves',
  COOL_WAVE_FORM = 'cool_wave_form',
  COOL_WAVE_SHADER_2 = 'cool_wave_shader_2',
  COSMIC_STRANDS = 'cosmic_strands',
  LASER_LANDSCAPE = 'laser_landscape',
  NEON_WAVES_GREEN = 'neon_waves_green',
  SIGNAL_FIRST_WAVE = 'signal_first_wave',
  WAVE_DANCE = 'wave_dance',
  LAVA_SINE_AND_COSINE_WAVES = 'lava_sine_and_cosine_waves',
  MAXWELL_145 = 'maxwell_145',
  SOME_SINUS_WAVES = 'some_sinus_waves',
  VISU_737 = 'visu_737',
  WAVES01 = 'waves01',
}

/** Настройки, которые живут только в UI и не участвуют в подготовке prefix. */
export enum SettingsCode {
  BACKGROUND = 'background',
  INFO = 'info',
  AUTO_LAYERS = 'autoLayers',
  MENU_SOUNDS = 'menuSounds',
  PROTEWINE_INPUT = 'protewineInput',
}
