/**
 * Метки шаблонов значений совпадают со строковыми значениями
 * `ValueTemplate` сервера и `ValueLabels` клиента; импорт только типом не
 * создаёт цикл модулей между настройками и системой плагинов.
 */
export type FpsTemplate = 'boolean'
  | 'fpsPreset' | 'fpsPosition' | 'fpsRoundCorners' | 'fpsFontSize'
  | 'fpsFontScale' | 'fpsBackgroundAlpha' | 'fpsTextAlpha' | 'fpsLimit'
  | 'fpsSamplingPeriod';

/**
 * Описание одной настройки MangoHud для раздела `Prefix → FPS Settings`.
 *
 * `id` — идентификатор пункта меню, `key` — ключ в `settings.json` внутри
 * объекта `fps`, `option` — имя параметра в конфигурационном файле MangoHud.
 * `emit` задаёт правило записи в `MangoHud.conf`:
 * - `always`  — значение пишется всегда (числа, перечисления, позиция);
 * - `truthy`  — параметр выключен по умолчанию, пишется только когда включён;
 * - `falsy`   — параметр включён по умолчанию, пишется как `=0` при отключении;
 * - `nonempty` — строковое значение пишется только если оно не пустое.
 *
 * Правила `truthy`/`falsy` сохраняют работу пресетов MangoHud: неизменённые
 * пользователем параметры не попадают в файл и не перебивают выбранный пресет.
 */
export type FpsSettingEmit = 'always' | 'truthy' | 'falsy' | 'nonempty';

export type FpsSettingValue = string | boolean | number;

export type FpsSettingDefinition = {
  id: string,
  key: string,
  option: string,
  title: string,
  description: string,
  template: FpsTemplate,
  defaultValue: FpsSettingValue,
  choices?: FpsSettingValue[],
  emit: FpsSettingEmit,
};

/** Идентификатор пункта Test — первого пункта раздела `Prefix → FPS Settings`. */
export const FPS_TEST_ID: string = 'fps-test';
export const FPS_TEST_TITLE: string = 'Test';
export const FPS_TEST_DESCRIPTION: string = 'Preview the monitoring appearance';

/**
 * Полный список настроек MangoHud, вынесенных в меню. Описания взяты из
 * `data/MangoHud.conf` и README апстрима и намеренно написаны по-английски.
 */
export const FPS_SETTINGS: FpsSettingDefinition[] = [
  {
    id: 'fps-preset', key: 'preset', option: 'preset',
    title: 'Preset', description: 'Predefined HUD layout preset',
    template: 'fpsPreset', defaultValue: -1,
    choices: [-1, 1, 2, 3, 4], emit: 'always',
  },
  {
    id: 'fps-position', key: 'position', option: 'position',
    title: 'Position', description: 'HUD position on the screen',
    template: 'fpsPosition', defaultValue: 'top-right',
    choices: ['top-left', 'top-center', 'top-right', 'middle-left', 'middle-right', 'bottom-left', 'bottom-center', 'bottom-right'],
    emit: 'always',
  },
  {
    id: 'fps-horizontal', key: 'horizontal', option: 'horizontal',
    title: 'Horizontal layout', description: 'Display the HUD in a horizontal layout',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-legacy-layout', key: 'legacy_layout', option: 'legacy_layout',
    title: 'Legacy layout', description: 'Use the legacy HUD layout',
    template: 'boolean', defaultValue: true, emit: 'falsy',
  },
  {
    id: 'fps-hud-compact', key: 'hud_compact', option: 'hud_compact',
    title: 'Compact HUD', description: 'Display a compact version of the monitoring overlay',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-hud-no-margin', key: 'hud_no_margin', option: 'hud_no_margin',
    title: 'No margin', description: 'Remove margins around the monitoring overlay',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-round-corners', key: 'round_corners', option: 'round_corners',
    title: 'Round corners', description: 'Corner roundness of the HUD background in pixels',
    template: 'fpsRoundCorners', defaultValue: 0,
    choices: [0, 4, 8, 12, 16], emit: 'always',
  },
  {
    id: 'fps-font-size', key: 'font_size', option: 'font_size',
    title: 'Font size', description: 'Size of the overlay text in pixels',
    template: 'fpsFontSize', defaultValue: 24,
    choices: [16, 18, 20, 24, 28, 32], emit: 'always',
  },
  {
    id: 'fps-font-scale', key: 'font_scale', option: 'font_scale',
    title: 'Font scale', description: 'Scale factor for the overlay text',
    template: 'fpsFontScale', defaultValue: 1,
    choices: [0.75, 1, 1.25, 1.5], emit: 'always',
  },
  {
    id: 'fps-background-alpha', key: 'background_alpha', option: 'background_alpha',
    title: 'Background opacity', description: 'Opacity of the monitoring background (0.0-1.0)',
    template: 'fpsBackgroundAlpha', defaultValue: 0.5,
    choices: [0.2, 0.35, 0.5, 0.65, 0.8], emit: 'always',
  },
  {
    id: 'fps-alpha', key: 'alpha', option: 'alpha',
    title: 'Text opacity', description: 'Opacity of all overlay text and the frametime graph',
    template: 'fpsTextAlpha', defaultValue: 1,
    choices: [0.6, 0.75, 0.85, 1], emit: 'always',
  },
  {
    id: 'fps-text-outline', key: 'text_outline', option: 'text_outline',
    title: 'Text outline', description: 'Draw a contrasting outline around the overlay text',
    template: 'boolean', defaultValue: true, emit: 'falsy',
  },
  {
    id: 'fps-fps', key: 'fps', option: 'fps',
    title: 'FPS counter', description: 'Show current frames per second',
    template: 'boolean', defaultValue: true, emit: 'falsy',
  },
  {
    id: 'fps-frametime', key: 'frametime', option: 'frametime',
    title: 'Frame time', description: 'Show frame time in milliseconds',
    template: 'boolean', defaultValue: true, emit: 'falsy',
  },
  {
    id: 'fps-frame-timing', key: 'frame_timing', option: 'frame_timing',
    title: 'Frametime graph', description: 'Display the frametime line graph',
    template: 'boolean', defaultValue: true, emit: 'falsy',
  },
  {
    id: 'fps-frame-timing-detailed', key: 'frame_timing_detailed', option: 'frame_timing_detailed',
    title: 'Detailed frametime graph', description: 'Display a detailed frametime line graph',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-histogram', key: 'histogram', option: 'histogram',
    title: 'Frame time histogram', description: 'Show a histogram of frame times',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-frame-count', key: 'frame_count', option: 'frame_count',
    title: 'Frame count', description: 'Display the number of rendered frames',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-fps-limit', key: 'fps_limit', option: 'fps_limit',
    title: 'FPS limit', description: 'Limit the application frame rate (0 = unlimited)',
    template: 'fpsLimit', defaultValue: 0,
    choices: [0, 30, 60, 90, 120, 144, 165, 240], emit: 'always',
  },
  {
    id: 'fps-sampling-period', key: 'fps_sampling_period', option: 'fps_sampling_period',
    title: 'FPS sampling period', description: 'Time window in milliseconds used to average FPS',
    template: 'fpsSamplingPeriod', defaultValue: 500,
    choices: [250, 500, 1000], emit: 'always',
  },
  {
    id: 'fps-throttling-status', key: 'throttling_status', option: 'throttling_status',
    title: 'Throttling status', description: 'Show GPU throttling status based on power, current and temperature',
    template: 'boolean', defaultValue: true, emit: 'falsy',
  },
  {
    id: 'fps-throttling-status-graph', key: 'throttling_status_graph', option: 'throttling_status_graph',
    title: 'Throttling on graph', description: 'Display throttling status on the frametime graph',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-gpu-stats', key: 'gpu_stats', option: 'gpu_stats',
    title: 'GPU stats', description: 'Show GPU load and memory usage',
    template: 'boolean', defaultValue: true, emit: 'falsy',
  },
  {
    id: 'fps-gpu-temp', key: 'gpu_temp', option: 'gpu_temp',
    title: 'GPU temperature', description: 'Show GPU temperature',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-gpu-core-clock', key: 'gpu_core_clock', option: 'gpu_core_clock',
    title: 'GPU core clock', description: 'Show GPU core clock frequency',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-gpu-mem-clock', key: 'gpu_mem_clock', option: 'gpu_mem_clock',
    title: 'GPU memory clock', description: 'Show GPU memory clock frequency',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-gpu-power', key: 'gpu_power', option: 'gpu_power',
    title: 'GPU power', description: 'Show GPU power consumption in watts',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-gpu-fan', key: 'gpu_fan', option: 'gpu_fan',
    title: 'GPU fan speed', description: 'Show GPU fan speed (RPM on AMD, percent on NVIDIA)',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-gpu-voltage', key: 'gpu_voltage', option: 'gpu_voltage',
    title: 'GPU voltage', description: 'Show GPU voltage (AMD only)',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-gpu-name', key: 'gpu_name', option: 'gpu_name',
    title: 'GPU name', description: 'Show the name of the GPU',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-cpu-stats', key: 'cpu_stats', option: 'cpu_stats',
    title: 'CPU stats', description: 'Show CPU load statistics',
    template: 'boolean', defaultValue: true, emit: 'falsy',
  },
  {
    id: 'fps-cpu-temp', key: 'cpu_temp', option: 'cpu_temp',
    title: 'CPU temperature', description: 'Show CPU temperature',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-cpu-power', key: 'cpu_power', option: 'cpu_power',
    title: 'CPU power', description: 'Show CPU power consumption in watts',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-cpu-mhz', key: 'cpu_mhz', option: 'cpu_mhz',
    title: 'CPU frequency', description: 'Show current CPU clock frequency',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-core-load', key: 'core_load', option: 'core_load',
    title: 'Per-core CPU load', description: 'Show CPU load and frequency for each core',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-core-bars', key: 'core_bars', option: 'core_bars',
    title: 'Per-core CPU bars', description: 'Show per-core CPU load as bars',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-ram', key: 'ram', option: 'ram',
    title: 'RAM usage', description: 'Show system RAM usage',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-vram', key: 'vram', option: 'vram',
    title: 'VRAM usage', description: 'Show system VRAM usage',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-swap', key: 'swap', option: 'swap',
    title: 'Swap usage', description: 'Show swap usage',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-io-read', key: 'io_read', option: 'io_read',
    title: 'I/O read', description: 'Show application read I/O in bytes per second',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-io-write', key: 'io_write', option: 'io_write',
    title: 'I/O write', description: 'Show application write I/O in bytes per second',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-procmem', key: 'procmem', option: 'procmem',
    title: 'Process memory', description: 'Show per-process memory usage',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-battery', key: 'battery', option: 'battery',
    title: 'Battery', description: 'Show battery information',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-network', key: 'network', option: 'network',
    title: 'Network', description: 'Show network interface throughput',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-time', key: 'time', option: 'time',
    title: 'System time', description: 'Display the current system time',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-version', key: 'version', option: 'version',
    title: 'MangoHud version', description: 'Display the current MangoHud version',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-arch', key: 'arch', option: 'arch',
    title: 'Architecture', description: 'Show whether the application is 32-bit or 64-bit',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-engine-version', key: 'engine_version', option: 'engine_version',
    title: 'Direct3D version', description: 'Show the engine or Direct3D version',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-vulkan-driver', key: 'vulkan_driver', option: 'vulkan_driver',
    title: 'Vulkan driver', description: 'Show the Vulkan driver in use',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-wine', key: 'wine', option: 'wine',
    title: 'Wine version', description: 'Show the current Wine or Proton version',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-winesync', key: 'winesync', option: 'winesync',
    title: 'Wine sync method', description: 'Show the Wine sync method in use',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-present-mode', key: 'present_mode', option: 'present_mode',
    title: 'Present mode', description: 'Show the current Vulkan present mode or VSync status',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-display-server', key: 'display_server', option: 'display_server',
    title: 'Display server', description: 'Show the current display session (X11 or Wayland)',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-resolution', key: 'resolution', option: 'resolution',
    title: 'Resolution', description: 'Show the current screen resolution',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-gamemode', key: 'gamemode', option: 'gamemode',
    title: 'GameMode', description: 'Show whether GameMode is running',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-vkbasalt', key: 'vkbasalt', option: 'vkbasalt',
    title: 'vkBasalt', description: 'Show whether vkBasalt is running',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-show-fps-limit', key: 'show_fps_limit', option: 'show_fps_limit',
    title: 'Show FPS limit', description: 'Show the current FPS limit',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-no-display', key: 'no_display', option: 'no_display',
    title: 'Hide HUD by default', description: 'Hide the monitoring HUD until it is toggled with the keybind',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-temp-fahrenheit', key: 'temp_fahrenheit', option: 'temp_fahrenheit',
    title: 'Fahrenheit', description: 'Display temperatures in Fahrenheit',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
  {
    id: 'fps-flip-efficiency', key: 'flip_efficiency', option: 'flip_efficiency',
    title: 'Efficiency', description: 'Display efficiency in joules per frame',
    template: 'boolean', defaultValue: false, emit: 'truthy',
  },
];

export const FPS_SETTINGS_BY_ID: Map<string, FpsSettingDefinition> = new Map(
  FPS_SETTINGS.map((definition: FpsSettingDefinition): [string, FpsSettingDefinition] => [definition.id, definition]),
);

export const DEFAULT_FPS_SETTINGS: {[key: string]: FpsSettingValue} = Object.fromEntries(
  FPS_SETTINGS.map((definition: FpsSettingDefinition): [string, FpsSettingValue] => [definition.key, definition.defaultValue]),
);

/** Допустимое значение настройки: совпадение по значению или строковому виду. */
export function coerceFpsSetting(definition: FpsSettingDefinition, raw: unknown): FpsSettingValue {
  if ('boolean' === typeof definition.defaultValue) {
    if ('boolean' === typeof raw) {
      return raw;
    }

    if ('number' === typeof raw && (0 === raw || 1 === raw)) {
      return 1 === raw;
    }

    if ('string' === typeof raw) {
      const text: string = raw.trim().toLowerCase();

      if ('true' === text || '1' === text) {
        return true;
      }
      if ('false' === text || '0' === text) {
        return false;
      }
    }

    return definition.defaultValue;
  }

  if ('number' === typeof definition.defaultValue) {
    const numeric: boolean = 'number' === typeof raw
      || ('string' === typeof raw && '' !== raw.trim());
    const parsed: number = numeric ? Number(raw) : Number.NaN;
    const candidate: FpsSettingValue = Number.isFinite(parsed) ? parsed : definition.defaultValue;

    if (definition.choices && !definition.choices.includes(candidate)) {
      return definition.defaultValue;
    }

    return candidate;
  }

  if ('string' !== typeof raw || '' === raw) {
    return definition.defaultValue;
  }

  if (definition.choices && !definition.choices.includes(raw)) {
    return definition.defaultValue;
  }

  return raw;
}
