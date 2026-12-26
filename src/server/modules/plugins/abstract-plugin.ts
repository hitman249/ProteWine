import {AbstractModule} from '../abstract-module';
import type Plugins from './index';
import type FileSystem from '../file-system';
import type System from '../system';
import type {App} from '../../app';
import type AppFolders from '../app-folders';
import type Kernels from '../kernels';
import type Network from '../network';
import type Tasks from '../tasks';
import type Settings from '../settings';
import {TaskEvent} from '../tasks/types.ts';
import type {Progress} from '../archiver';
import type EventListener from '../../helpers/event-listener';
import type {EnvType} from '../kernels/environment';
import WineDllOverrides from '../kernels/wine-dll-overrides';
import {KernelEvent} from '../kernels/abstract-kernel';
import type Config from '../games/config';

export enum ValueTemplate {
  BOOLEAN = 'boolean',
  DXVK_MODE = 'dxvkMode',
  WINVER = 'winver',
  FSR_MODE = 'fsrMode',
  FSR_STRENGTH = 'fsrStrength',
  BIAS_MODE = 'biasMode',
  MOUSE_OVERRIDE_ACCELERATION = 'mouseOverrideAcceleration',
  BACKGROUND = 'background',
  FPS_MODE = 'fpsMode',
  FPS_POSITION = 'fpsPosition',
  FPS_PRESET = 'fpsPreset',
  FPS_LIMIT = 'fpsLimit',
  FPS_FONT_SIZE = 'fpsFontSize',
  FPS_FONT_SCALE = 'fpsFontScale',
  FPS_ROUND_CORNERS = 'fpsRoundCorners',
  FPS_BACKGROUND_ALPHA = 'fpsBackgroundAlpha',
  FPS_TEXT_ALPHA = 'fpsTextAlpha',
  FPS_SAMPLING_PERIOD = 'fpsSamplingPeriod',
}

export type PluginType = {
  code: string,
  name: string,
  type: 'plugin' | 'settings' | 'config',
  description: string,
  value: string | boolean,
  template: ValueTemplate,
};

export default abstract class AbstractPlugin extends AbstractModule {
  protected abstract readonly code: string;
  protected abstract readonly name: string;
  protected abstract readonly type: PluginType['type'];
  protected abstract readonly description: string;
  protected abstract readonly template: ValueTemplate;

  protected readonly plugins: Plugins;

  protected events: EventListener;

  /**
   * Принудительная переустановка для пункта Updates. Обычная установка
   * пропускает уже установленный плагин (`isRequired()` = false), поэтому
   * обновление ставит флаг на один проход `Plugins.install()`.
   */
  private forced: boolean = false;

  constructor(plugins: Plugins) {
    super();

    this.plugins = plugins;

    this.onRun = this.onRun.bind(this);
    this.onLog = this.onLog.bind(this);
    this.onProgress = this.onProgress.bind(this);
    this.onError = this.onError.bind(this);
    this.onExit = this.onExit.bind(this);
  }

  public abstract install(): Promise<void>;

  public abstract clear(): Promise<void>;

  public abstract isRequired(): Promise<boolean>;

  public abstract isInstalled(): Promise<boolean>;

  public abstract toObject(): Promise<PluginType>;

  public abstract getEnv(): Promise<EnvType>;

  public abstract setDllOverrides(): Promise<void>;

  public abstract getRegistry(): Promise<string[]>;

  /**
   * Привести состояние плагина к настройке после пропуска установки. Нужен
   * плагинам, которые перекрывают системные DLL: при выключении они
   * возвращают исходные файлы, а при повторном включении устанавливаются
   * заново. Для обычных плагинов это no-op.
   */
  public async syncState(): Promise<void> {
    return;
  }

  public getType(): PluginType['type'] {
    return this.type;
  }

  /** Код метаданных (`plugins.dxvk`, `plugins.vkd3dProton`, ...). */
  public getCode(): string {
    return this.code;
  }

  /** Имя плагина для пункта меню и названия автослоя. */
  public getName(): string {
    return this.name;
  }

  /**
   * Версия установленного плагина для названия автослоя. Плагины без версии
   * (winetricks-компоненты) возвращают пустую строку, и слой называется по имени.
   */
  public async getLayerVersion(): Promise<string> {
    return '';
  }

  /**
   * Заголовок слоя: `<имя> <версия>` для версионируемых плагинов и только имя
   * для компонентов, у которых версия не сохраняется в метаданных.
   */
  public async getLayerTitle(): Promise<string> {
    const raw: unknown = await this.getLayerVersion();
    const version: string = String(raw ?? '').trim();

    return version ? `${this.name} ${version}` : this.name;
  }

  public setForceInstall(value: boolean): void {
    this.forced = value;
  }

  /**
   * Нужна ли установка с учётом принудительной переустановки. Установщики
   * плагинов, которые обновляются из `Updates`, проверяют этот метод:
   * `isRequired()` сам по себе не знает про принудительную переустановку.
   */
  public async isInstallRequired(): Promise<boolean> {
    return this.forced || await this.isRequired();
  }

  public get wineDllOverrides(): WineDllOverrides {
    return this.plugins.wineDllOverrides;
  }

  public get fs(): FileSystem {
    return this.plugins.fs;
  }

  public get system(): System {
    return this.plugins.system;
  }

  public get app(): App {
    return this.plugins.app;
  }

  public get appFolders(): AppFolders {
    return this.plugins.appFolders;
  }

  public get kernels(): Kernels {
    return this.plugins.kernels;
  }

  public get network(): Network {
    return this.plugins.network;
  }

  public get tasks(): Tasks {
    return this.plugins.tasks;
  }

  public get settings(): Settings {
    return this.plugins.settings;
  }

  public get config(): Config | undefined {
    return this.plugins.config;
  }

  protected unbindEvents(): void {
    if (!this.events) {
      return;
    }

    this.events.off(KernelEvent.RUN, this.onRun);
    this.events.off(KernelEvent.LOG, this.onLog);
    // this.events.off(KernelEvent.PROGRESS, this.onProgress);
    this.events.off(KernelEvent.ERROR, this.onError);
    this.events.off(KernelEvent.EXIT, this.onExit);
  }

  protected bindEvents(): void {
    this.unbindEvents();

    if (!this.events) {
      return;
    }

    this.events.on(KernelEvent.RUN, this.onRun);
    this.events.on(KernelEvent.LOG, this.onLog);
    // this.events.on(KernelEvent.PROGRESS, this.onProgress);
    this.events.on(KernelEvent.ERROR, this.onError);
    this.events.on(KernelEvent.EXIT, this.onExit);
  }

  protected onRun(event: KernelEvent.RUN, cmd: string): void {
    this.fireEvent(TaskEvent.RUN, cmd);
  }

  protected onLog(event: KernelEvent.LOG, line: string): void {
    this.fireEvent(TaskEvent.LOG, line);
  }

  public logConfigure(): void {
    this.onLog(KernelEvent.LOG, `Configure "${this.name}".`);
  }

  public logRegistry(): void {
    this.onLog(KernelEvent.LOG, `Registration "${this.name}".`);
  }

  protected onProgress(event: TaskEvent.PROGRESS, progress: Progress): void {
    this.fireEvent(TaskEvent.PROGRESS, progress);
  }

  protected onError(event: KernelEvent.ERROR, error: string): void {
    this.fireEvent(TaskEvent.ERROR, error);
  }

  protected onExit(): void {
    this.fireEvent(TaskEvent.EXIT);
  }

  protected async getMetadata(field: string): Promise<string | boolean | number | undefined> {
    return await this.kernels.getKernel().getMetadata(field);
  }

  protected async setMetadata(field: string, value: string | boolean | number): Promise<void> {
    return await this.kernels.getKernel().setMetadata(field, value);
  }

  public async removeMetadata(): Promise<this> {
    await this.setMetadata(this.code, '');
    return this;
  }
}