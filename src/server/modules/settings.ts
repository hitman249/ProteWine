import _ from 'lodash';
import Utils from '../helpers/utils';
import {AbstractModule} from './abstract-module';
import type AppFolders from './app-folders';
import type Command from './command';
import type FileSystem from './file-system';
import type System from './system';
import {Backgrounds, DxvkModes} from './plugins/types';
import {DEFAULT_FPS_SETTINGS, FPS_SETTINGS, coerceFpsSetting, type FpsSettingValue} from './fps-settings';

/** Громкость звуковых эффектов интерфейса по умолчанию, проценты. */
export const DEFAULT_SOUND_VOLUME: number = 50;

export type SettingsType = {
  windowsVersion: 'winxp' | 'win7' | 'win10'| 'win11',
  background: Backgrounds,
  /**
   * Информация о системе в правом верхнем углу окна. Ключ живёт только в UI
   * и в подготовке prefix не участвует.
   */
  info: boolean,
  /**
   * Автоматическое создание слоя вокруг каждого запуска Windows-программы и
   * внутренней установки плагинов. Включено по умолчанию.
   */
  autoLayers: boolean,
  /**
   * Звуковые эффекты при навигации по меню (Enter/OK и перемещение по
   * пунктам). Включено по умолчанию; громкость относится только к
   * собственному потоку приложения.
   */
  menuSounds: boolean,
  /**
   * Применять раскладку геймпадов (SDL-маппинг) в играх Wine/Proton.
   * Выключение убирает ремаппинг в игре, не затрагивая управление геймпадом
   * в ProteWine. Включено по умолчанию.
   */
  protewineInput: boolean,
  /** Громкость звуковых эффектов приложения в процентах (0..100). */
  soundVolume: number,
  /**
   * Настройки мониторинга FPS (MangoHud) из раздела `Prefix → FPS Settings`.
   * Ключи — `FPS_SETTINGS.key`, запись идёт через `MangoHud.setSettingValue`.
   */
  fps: {[key: string]: FpsSettingValue},
  /**
   * Ключи настроек MangoHud, явно выбранные пользователем. Для таких ключей
   * конфиг пишет даже значение по умолчанию, чтобы настройка перебивала
   * выбранный Preset (он задаёт значения только для не затронутых опций).
   */
  fpsOverrides: string[],
  /**
   * Автопоиск прокси при провайдерских блокировках. Локальный SOCKS5
   * поднимается на `proxy.port`. Выключение оставляет только прямой путь.
   */
  proxy: {
    enabled: boolean,
    port: number,
  },
  plugins: {
    /**
     * Режим DXVK: выключено, обычная сборка или async-сборка. Один ключ
     * заменил пару `dxvk`/`dxvkAsync`, чтобы UI не мог включить обе версии.
     */
    dxvk: DxvkModes,
    d7vk: boolean,
    gxvk: boolean,
    vkd3dProton: boolean,
    isskin: boolean,
    d8vk: boolean,
    d3d8to9: boolean,
    mf: boolean,
    cncDdraw: boolean,
    dgVoodoo2: boolean,
    nvapi: boolean,
    optiscaler: boolean,
    xinput: boolean,
    mono: boolean,
    gecko: boolean,
    gstreamer: boolean,
  },
  libs: {
    mangohud: boolean,
  },
  fixes: {
    pulse: boolean,
    focus: boolean,
    noCrashDialog: boolean,
    mouseWarpOverride: 'enable' | 'disable' | 'force',
  },
};

export default class Settings extends AbstractModule {
  private readonly path: string = '/data/configs/settings.json';
  private config: SettingsType;

  private readonly appFolders: AppFolders;
  private readonly command: Command;
  private readonly fs: FileSystem;
  private readonly system: System;

  constructor(appFolders: AppFolders, command: Command, fs: FileSystem, system: System) {
    super();

    this.appFolders = appFolders;
    this.command = command;
    this.fs = fs;
    this.system = system;
  }

  public async init(): Promise<any> {
    await this.load();
  }

  public isInfo(): boolean {
    return this.get('info', true) as boolean;
  }

  /**
   * Автослои: перед запуском exe/msi/bat/cmd снимается снапшот prefix,
   * после запуска — второй, и слой сохраняется только при обнаружении отличий.
   */
  public isAutoLayers(): boolean {
    return this.get('autoLayers', true) as boolean;
  }

  public isMenuSounds(): boolean {
    return this.get('menuSounds', true) as boolean;
  }

  /** Ремаппинг геймпадов в играх Wine/Proton (меню ProteWine не зависит). */
  public isProtewineInput(): boolean {
    return this.get('protewineInput', true) as boolean;
  }

  /** Громкость звуков интерфейса 0..100%; битое значение равно 50. */
  public getSoundVolume(): number {
    const value: unknown = _.get(this.config, 'soundVolume', DEFAULT_SOUND_VOLUME);
    const volume: number = Number(value);

    if (!Number.isFinite(volume)) {
      return DEFAULT_SOUND_VOLUME;
    }

    return Math.min(100, Math.max(0, Math.round(volume)));
  }

  /** Прокси-подсистема: по умолчанию включена. */
  public isProxyEnabled(): boolean {
    return this.get('proxy.enabled', true) as boolean;
  }

  public getProxyPort(): number {
    const value: unknown = _.get(this.config, 'proxy.port', 11088);
    const port: number = Number(value);
    return Number.isInteger(port) && port > 0 && port <= 65535 ? port : 11088;
  }

  private async load(): Promise<void> {
    const path: string = await this.getPath();

    if (await this.fs.exists(path)) {
      this.config = Utils.jsonDecode(await this.fs.fileGetContents(path));
    }

    if (!this.config) {
      this.config = this.getDefaultConfig();
    }

    this.migrateDxvkMode();
    this.migrateFpsSettings();
  }

  /**
   * Старые `settings.json` не содержат объекта `fps`: дополняем его
   * значениями по умолчанию и отбрасываем неизвестные/битые ключи. После
   * миграции меню видит полный набор настроек MangoHud.
   */
  private migrateFpsSettings(): void {
    const current: unknown = this.config?.fps;
    const source: {[key: string]: unknown} = 'object' === typeof current && current !== null
      ? current as {[key: string]: unknown}
      : {};
    const next: {[key: string]: FpsSettingValue} = Object.assign({}, DEFAULT_FPS_SETTINGS);

    for (const definition of FPS_SETTINGS) {
      if (Object.prototype.hasOwnProperty.call(source, definition.key)) {
        next[definition.key] = coerceFpsSetting(definition, source[definition.key]);
      }
    }

    this.config.fps = next;

    const known_keys: Set<string> = new Set(
      FPS_SETTINGS.map((definition): string => definition.key),
    );
    const overrides_source: unknown = (this.config as {fpsOverrides?: unknown}).fpsOverrides;
    const overrides: string[] = Array.isArray(overrides_source)
      ? Array.from(new Set(overrides_source.filter(
        (key: unknown): key is string => 'string' === typeof key && known_keys.has(key),
      )))
      : [];

    this.config.fpsOverrides = overrides;
  }

  /**
   * Старые `settings.json` хранили пару `plugins.dxvk`/`plugins.dxvkAsync`.
   * Теперь режим один: boolean превращается в `DxvkModes`, а отдельный ключ
   * async удаляется, чтобы он не расходился с режимом после переключения.
   */
  private migrateDxvkMode(): void {
    const plugins: Record<string, unknown> | undefined =
      this.config?.plugins as Record<string, unknown> | undefined;

    if (!plugins) {
      return;
    }

    const dxvk: unknown = plugins.dxvk;
    const legacyAsync: unknown = plugins.dxvkAsync;

    if ('boolean' === typeof dxvk) {
      plugins.dxvk = dxvk
        ? (true === legacyAsync ? DxvkModes.ENABLE_ASYNC : DxvkModes.ENABLE)
        : DxvkModes.DISABLE;
    } else if (!Object.values(DxvkModes).includes(dxvk as DxvkModes)) {
      // Конфиг мог не иметь `plugins.dxvk` (тогда старое поведение считало
      // DXVK включённым), но содержать отдельно включённый async.
      plugins.dxvk = true === legacyAsync
        ? DxvkModes.ENABLE_ASYNC
        : DxvkModes.ENABLE;
    }

    _.unset(this.config, 'plugins.dxvkAsync');
  }

  public async save(): Promise<void> {
    const path: string = await this.getPath();

    if (!this.config) {
      await this.load();
    }

    if (await this.fs.exists(path)) {
      await this.fs.rm(path);
    }

    return this.fs.filePutContents(path, Utils.jsonEncode(this.config));
  }

  private async getPath(): Promise<string> {
    return (await this.appFolders.getRootDir()) + this.path;
  }

  public getWindowsVersion(): string {
    return this.get('windowsVersion', 'win10') as string;
  }

  /**
   * Активный вариант фона окна. По умолчанию — Breathe. Старое имя или
   * битое значение из settings.json не должно ломать запуск: неизвестный
   * вариант тоже равен Breathe. Явно сохранённый RANDOM остаётся случайным
   * выбором на каждый запуск.
   */
  public getBackground(): Backgrounds {
    const value: string | boolean = this.get('background', Backgrounds.BREATHE);
    const known: string[] = Object.values(Backgrounds);

    return known.includes(value as string) ? value as Backgrounds : Backgrounds.BREATHE;
  }

  public isPulse(): boolean {
    return this.get('fixes.pulse', true) as boolean;
  }

  public isFocus(): boolean {
    return this.get('fixes.focus', false) as boolean;
  }

  public isNoCrashDialog(): boolean {
    return this.get('fixes.noCrashDialog', false) as boolean;
  }

  /**
   * Режим DXVK для пункта меню: Enable, Enable & Async или Disable. Если
   * значение пришло из старого API булевым, оно разбирается вместе с legacy
   * ключом `plugins.dxvkAsync` без записи в конфиг.
   */
  public getDxvkMode(): DxvkModes {
    const value: string | boolean = this.get('plugins.dxvk', DxvkModes.ENABLE);

    if ('boolean' === typeof value) {
      const legacyAsync: boolean = Boolean(this.get('plugins.dxvkAsync', false));

      return value
        ? (legacyAsync ? DxvkModes.ENABLE_ASYNC : DxvkModes.ENABLE)
        : DxvkModes.DISABLE;
    }

    return Object.values(DxvkModes).includes(value as DxvkModes)
      ? value as DxvkModes
      : DxvkModes.ENABLE;
  }

  public isDxvk(): boolean {
    return DxvkModes.DISABLE !== this.getDxvkMode();
  }

  /**
   * Async-сборки DXVK (SAO/GPLALL) вместо обычного DXVK/Sarek. Значение
   * выводится из режима `plugins.dxvk`; собственного ключа больше нет.
   */
  public isDxvkAsync(): boolean {
    return DxvkModes.ENABLE_ASYNC === this.getDxvkMode();
  }

  public isD7vk(): boolean {
    return this.get('plugins.d7vk', false) as boolean;
  }

  public isGxvk(): boolean {
    return this.get('plugins.gxvk', false) as boolean;
  }

  public isIsskin(): boolean {
    return this.get('plugins.isskin', true) as boolean;
  }

  public isCncDdraw(): boolean {
    return this.get('plugins.cncDdraw', true) as boolean;
  }

  public isVkd3dProton(): boolean {
    return this.get('plugins.vkd3dProton', true) as boolean;
  }

  public isMediaFoundation(): boolean {
    return this.get('plugins.mf', false) as boolean;
  }

  public isMono(): boolean {
    return this.get('plugins.mono', true) as boolean;
  }

  public isGstreamer(): boolean {
    return this.get('plugins.gstreamer', true) as boolean;
  }

  public isGecko(): boolean {
    return this.get('plugins.gecko', true) as boolean;
  }

  /** Глобальный плагин DXVK-NVAPI (Prefix → Plugins → NVAPI). */
  public isNvapiPlugin(): boolean {
    return this.get('plugins.nvapi', false) as boolean;
  }

  /** Глобальный плагин OptiScaler (Prefix → Plugins → OptiScaler). */
  public isOptiScaler(): boolean {
    return this.get('plugins.optiscaler', false) as boolean;
  }

  /** Глобальный плагин dgVoodoo2 (Prefix → Plugins → dgVoodoo2). */
  public isDgVoodoo2(): boolean {
    return this.get('plugins.dgVoodoo2', false) as boolean;
  }

  /** Глобальный плагин XInput (Prefix → Plugins → XInput). */
  public isXinputPlugin(): boolean {
    return this.get('plugins.xinput', false) as boolean;
  }

  public getMouseWarpOverride(): SettingsType['fixes']['mouseWarpOverride'] {
    return this.get('fixes.mouseWarpOverride', 'enable') as any;
  }

  public getDefaultConfig(): SettingsType {
    return {
      windowsVersion: 'win10',  // Windows version (win11, win10, win7, winxp, win2k),
      background: Backgrounds.BREATHE, // Breathe по умолчанию; Random — явный выбор
      info: true,              // Блок информации о системе в правом верхнем углу
      autoLayers: true,        // Автоматические слои вокруг запусков Windows-программ и плагинов
      menuSounds: true,        // Звуковые эффекты при навигации по меню
      protewineInput: true,    // Ремаппинг геймпадов в играх (управление в меню остаётся)
      soundVolume: DEFAULT_SOUND_VOLUME, // Громкость эффектов приложения, проценты
      fps: Object.assign({}, DEFAULT_FPS_SETTINGS), // Настройки мониторинга MangoHud
      fpsOverrides: [], // Явно выбранные пользователем настройки MangoHud (перебивают Preset)
      proxy: {
        enabled: true,         // Автопоиск прокси при блокировках и локальный SOCKS5
        port: 11088,           // ALL_PROXY=socks5h://127.0.0.1:11088
      },
      plugins: {
        dxvk: DxvkModes.ENABLE, // Enable, Enable & Async (SAO/GPLALL) или Disable
        d7vk: false,
        gxvk: false,
        vkd3dProton: true,
        isskin: true,
        d8vk: false,
        d3d8to9: false,
        mf: false,
        cncDdraw: false,
        dgVoodoo2: false,
        nvapi: false,
        optiscaler: false,
        xinput: false,
        mono: true,
        gecko: true,
        gstreamer: true,
      },
      libs: {
        mangohud: false,
      },
      fixes: {
        pulse: true,
        focus: false,          // Fix focus
        noCrashDialog: false,  // No crash dialog
        mouseWarpOverride: 'enable',
      },
    };
  }

  public toConfig(): SettingsType {
    return this.config;
  }

  public async set(path: string, value: string | boolean | number): Promise<void> {
    _.set(this.config, path, value);
    await this.save();
  }

  /**
   * Записать выбор настройки MangoHud и пометить ключ как явное переопределение
   * Preset: значение попадёт в конфиг даже при равенстве defaultValue.
   */
  public async setFpsSetting(key: string, value: FpsSettingValue): Promise<void> {
    _.set(this.config, `fps.${key}`, value);

    const overrides: string[] = Array.isArray(this.config.fpsOverrides)
      ? this.config.fpsOverrides.slice()
      : [];

    if (!overrides.includes(key)) {
      overrides.push(key);
    }

    this.config.fpsOverrides = overrides;
    await this.save();
  }

  public get(path: string, defaultValue: string | boolean | undefined): string | boolean {
    return _.get(this.config, path, defaultValue);
  }
}