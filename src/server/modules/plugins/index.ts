import {AbstractModule} from '../abstract-module';
import AbstractPlugin, {PluginType} from './abstract-plugin';
import type AppFolders from '../app-folders';
import type FileSystem from '../file-system';
import type Network from '../network';
import type System from '../system';
import type Tasks from '../tasks';
import type {App} from '../../app';
import type Kernels from '../kernels';
import type {Kernel} from '../kernels';
import type Settings from '../settings';
import type Layers from '../layers';
import type {EnvType} from '../kernels/environment';
import Utils from '../../helpers/utils';
import Dxvk from './dxvk';
import Vkd3dProton from './vkd3d-proton';
import D7vk from './d7vk';
import D7vkMode from './d7vk-mode';
import Gxvk from './gxvk';
import GxvkMode from './gxvk-mode';
import Isskin from './isskin';
import MediaFoundation from './media-foundation';
import CncDdraw from './chc-ddraw';
import WineDllOverrides from '../kernels/wine-dll-overrides';
import WindowsVersion from './windows-version';
import Sound from './sound';
import NoCrashDialog from './no-crash-dialog';
import Focus from './focus';
import MouseWarpOverride from './mouse-warp-override';
import {BusModule, LayersEvent, TaskEvent} from '../tasks/types.ts';
import type {Progress} from '../archiver';
import EventListener from '../../helpers/event-listener';
import D3d8 from './d3d8';
import D3d9 from './d3d9';
import D3d10 from './d3d10';
import D3d11 from './d3d11';
import D3d12 from './d3d12';
import Esync from './esync';
import Fsync from './fsync';
import Gecko from './gecko';
import Mono from './mono';
import Gstreamer from './gstreamer';
import Nvapi from './nvapi';
import NvapiMode from './nvapi-mode';
import OptiScaler from './optiscaler';
import DgVoodoo2 from './dgvoodoo2';
import Xinput from './xinput';
import FsrMode from './fsr-mode';
import FsrStrength from './fsr-strength';
import FpsMode from './fps-mode';
import type Config from '../games/config';
import BiasMode from './bias-mode';
import Window from './window';
import Ntsync from './ntsync';
import Background from './background';
import Info from './info';
import AutoLayers from './auto-layers';
import MenuSounds from './menu-sounds';
import ProtewineInput from './protewine-input';
import type {CoreRegistryApplyReport} from '../../../types/core';

export default class Plugins extends AbstractModule {
  private readonly DXVK: Dxvk;
  private readonly VKD3D_PROTON: Vkd3dProton;
  private readonly D7VK: D7vk;
  private readonly D7VK_MODE: D7vkMode;
  private readonly GXVK: Gxvk;
  private readonly GXVK_MODE: GxvkMode;
  private readonly ISSKIN: Isskin;
  private readonly MEDIA_FOUNDATION: MediaFoundation;
  private readonly CNC_DDRAW: CncDdraw;
  private readonly WINDOWS_VERSION: WindowsVersion;
  private readonly SOUND: Sound;
  private readonly NO_CRASH_DIALOG: NoCrashDialog;
  private readonly FOCUS: Focus;
  private readonly MOUSE_WARP_OVERRIDE: MouseWarpOverride;
  private readonly WINDOW: Window;
  private readonly D3D8: D3d8;
  private readonly D3D9: D3d9;
  private readonly D3D10: D3d10;
  private readonly D3D11: D3d11;
  private readonly D3D12: D3d12;
  private readonly NTSYNC: Ntsync;
  private readonly ESYNC: Esync;
  private readonly FSYNC: Fsync;
  private readonly GECKO: Gecko;
  private readonly MONO: Mono;
  private readonly GSTREAMER: Gstreamer;
  private readonly NVAPI: Nvapi;
  private readonly NVAPI_MODE: NvapiMode;
  private readonly OPTISCALER: OptiScaler;
  private readonly DGVOODOO2: DgVoodoo2;
  private readonly XINPUT: Xinput;
  private readonly FSR_MODE: FsrMode;
  private readonly FSR_STRENGTH: FsrStrength;
  private readonly FPS_MODE: FpsMode;
  private readonly BIAS_MODE: BiasMode;
  private readonly BACKGROUND: Background;
  private readonly INFO: Info;
  private readonly AUTO_LAYERS: AutoLayers;
  private readonly MENU_SOUNDS: MenuSounds;
  private readonly PROTEWINE_INPUT: ProtewineInput;

  private readonly modules: AbstractPlugin[] = [];

  public readonly appFolders: AppFolders;
  public readonly fs: FileSystem;
  public readonly network: Network;
  public readonly system: System;
  public readonly tasks: Tasks;
  public readonly kernels: Kernels;
  public readonly app: App;
  public readonly settings: Settings;
  public wineDllOverrides: WineDllOverrides;
  public config: Config;

  constructor(appFolders: AppFolders, fs: FileSystem, network: Network, system: System, tasks: Tasks, kernels: Kernels, app: App, settings: Settings) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.network = network;
    this.system = system;
    this.tasks = tasks;
    this.kernels = kernels;
    this.app = app;
    this.settings = settings;

    this.DXVK = new Dxvk(this);
    this.VKD3D_PROTON = new Vkd3dProton(this);
    this.D7VK = new D7vk(this);
    this.D7VK_MODE = new D7vkMode(this);
    this.GXVK = new Gxvk(this);
    this.GXVK_MODE = new GxvkMode(this);
    this.ISSKIN = new Isskin(this);
    this.MEDIA_FOUNDATION = new MediaFoundation(this);
    this.CNC_DDRAW = new CncDdraw(this);
    this.WINDOWS_VERSION = new WindowsVersion(this);
    this.SOUND = new Sound(this);
    this.NO_CRASH_DIALOG = new NoCrashDialog(this);
    this.FOCUS = new Focus(this);
    this.MOUSE_WARP_OVERRIDE = new MouseWarpOverride(this);
    this.WINDOW = new Window(this);
    this.D3D8 = new D3d8(this);
    this.D3D9 = new D3d9(this);
    this.D3D10 = new D3d10(this);
    this.D3D11 = new D3d11(this);
    this.D3D12 = new D3d12(this);
    this.NTSYNC = new Ntsync(this);
    this.ESYNC = new Esync(this);
    this.FSYNC = new Fsync(this);
    this.GECKO = new Gecko(this);
    this.MONO = new Mono(this);
    this.GSTREAMER = new Gstreamer(this);
    this.NVAPI = new Nvapi(this);
    this.NVAPI_MODE = new NvapiMode(this);
    this.OPTISCALER = new OptiScaler(this);
    this.DGVOODOO2 = new DgVoodoo2(this);
    this.XINPUT = new Xinput(this);
    this.FSR_MODE = new FsrMode(this);
    this.FSR_STRENGTH = new FsrStrength(this);
    this.FPS_MODE = new FpsMode(this);
    this.BIAS_MODE = new BiasMode(this);
    this.BACKGROUND = new Background(this);
    this.INFO = new Info(this);
    this.AUTO_LAYERS = new AutoLayers(this);
    this.MENU_SOUNDS = new MenuSounds(this);
    this.PROTEWINE_INPUT = new ProtewineInput(this);

    this.modules.push(
      // plugin
      this.DXVK,
      this.VKD3D_PROTON,
      this.D7VK,
      this.GXVK,
      this.ISSKIN,
      this.MEDIA_FOUNDATION,
      this.CNC_DDRAW,
      this.NVAPI,
      this.OPTISCALER,
      this.DGVOODOO2,
      this.XINPUT,

      // settings
      this.BACKGROUND,
      this.INFO,
      this.AUTO_LAYERS,
      this.MENU_SOUNDS,
      this.PROTEWINE_INPUT,
      this.WINDOWS_VERSION,
      this.SOUND,
      this.NO_CRASH_DIALOG,
      this.FOCUS,
      this.MOUSE_WARP_OVERRIDE,
      this.MONO,
      this.GECKO,
      this.GSTREAMER,

      // config
      this.WINDOW,
      this.FPS_MODE,
      this.FSR_MODE,
      this.FSR_STRENGTH,
      this.BIAS_MODE,
      this.NTSYNC,
      this.ESYNC,
      this.FSYNC,
      this.NVAPI_MODE,
      this.D3D12,
      this.D3D11,
      this.D3D10,
      this.D3D9,
      this.D3D8,
      this.D7VK_MODE,
      this.GXVK_MODE,
    );

    this.onRun = this.onRun.bind(this);
    this.onLog = this.onLog.bind(this);
    this.onProgress = this.onProgress.bind(this);
    this.onError = this.onError.bind(this);
    this.onExit = this.onExit.bind(this);
  }

  public async init(): Promise<void> {
    for await (const module of this.modules) {
      await module.init();
    }
  }

  public async clear(): Promise<void> {
    for await (const module of this.modules) {
      await module.clear();
    }
  }

  /**
   * `codes` непустой — обновление из `Updates`: ставим только выбранные
   * плагины и принудительно, даже если их версия уже записана в метаданных.
   * Раньше обновление удаляло метаданные до установки, поэтому сбой сети
   * оставлял пустую строку в `metadata/plugins.dxvk` без версии и без DLL.
   * Теперь метаданные пишутся установщиком только после успешного
   * копирования; при ошибке остаётся прежняя версия.
   *
   * Пустой `codes` — обычная установка prefix: все включённые модули,
   * у которых `isRequired()` истинно.
   */
  public async install(registry: string[] = [], codes: string[] = []): Promise<void> {
    const winetricksLog: string = `${await this.kernels.getKernel().getPrefixDir()}/winetricks.log`;

    if (await this.fs.exists(winetricksLog)) {
      await this.fs.rm(winetricksLog);
    }

    const modules: AbstractPlugin[] = 0 === codes.length
      ? this.modules
      : this.modules.filter((module: AbstractPlugin): boolean => codes.includes(module.getCode()));

    for await (const module of modules) {
      await module.clear();
      // Флаг ставится на каждый проход, а не накапливается между установками.
      module.setForceInstall(0 < codes.length);

      if (await module.isInstallRequired()) {
        this.bindEvents(module);

        if ('plugin' === module.getType()) {
          module.logConfigure();
        }

        await this.installModuleWithLayer(module);

        this.unbindEvents(module);
      } else {
        await module.syncState();
      }
    }

    await this.applyRegistry(registry);
  }

  /**
   * Установка одного плагина внутри отдельного слоя. Имя слоя известно заранее:
   * `getLayerTitle()` даёт `<имя> <версия>` для DXVK/VKD3D/D7VK/GXVK и просто
   * имя для winetricks-компонентов без сохранённой версии.
   *
   * Сбой снапшота не отменяет установку плагина: слой пропускается, а сам
   * плагин ставится. Сбой самой установки отменяет незавершённую сессию.
   */
  private async installModuleWithLayer(module: AbstractPlugin): Promise<void> {
    const layers: Layers = this.app.getLayers();
    // Слои режутся для плагинов (`DXVK`, `D7VK`, `GXVK`, winetricks-плагины).
    // Настройки (`Windows version`, `Sound`, `Mono` и т. п.) устанавливаются
    // без слоя: их registry-изменения применяются после цикла и не дают файлов.
    const autoLayer: boolean = 'plugin' === module.getType() && await this.canAutoLayer();

    if (autoLayer) {
      this.bindEvents(layers);
    }

    let sessionStarted: boolean = false;

    if (autoLayer) {
      try {
        await layers.create();
        sessionStarted = true;
      } catch (error: unknown) {
        console.warn(`[ProteWine] Auto layer for "${module.getName()}" skipped:`, error);
        this.onLog(TaskEvent.LOG, `Auto layer for "${module.getName()}" skipped: ${Utils.formatError(error)}`);
        await this.cancelAutoLayer(layers);
      }
    }

    try {
      await module.install();
    } catch (error: unknown) {
      if (sessionStarted) {
        await this.cancelAutoLayer(layers);
      }

      if (autoLayer) {
        this.unbindEvents(layers);
      }

      throw error;
    }

    if (sessionStarted) {
      let created: boolean = false;
      let title: string = module.getName();

      try {
        title = await module.getLayerTitle();
      } catch (error: unknown) {
        // Версия могла не прочитаться из метаданных: слой всё равно нужен,
        // поэтому имя плагина остаётся запасным заголовком.
        console.warn(`[ProteWine] Plugin layer title for "${module.getName()}" failed:`, error);
      }

      try {
        await layers.makeLayer({dropEmpty: true, title});
        created = true;
      } catch (error: unknown) {
        console.warn(`[ProteWine] Auto layer for "${module.getName()}" failed:`, error);
        this.onLog(TaskEvent.LOG, `Auto layer for "${module.getName()}" failed: ${Utils.formatError(error)}`);
        await this.cancelAutoLayer(layers);
      }

      if (created) {
        // Меню сбрасывает кэш `LAYERS_LIST` и пересчитывает счётчик сразу после
        // каждого плагинного слоя, не дожидаясь конца всей установки.
        this.tasks.sendBus({module: BusModule.LAYERS, event: LayersEvent.CHANGED, value: undefined});
      }
    }

    if (autoLayer) {
      this.unbindEvents(layers);
    }
  }

  /**
   * Автослой возможен только при включённой настройке, существующем prefix и
   * отсутствии незавершённой ручной сессии Layers.
   */
  private async canAutoLayer(): Promise<boolean> {
    if (!this.settings.isAutoLayers()) {
      return false;
    }

    const prefixDir: string = await this.kernels.getKernel().getPrefixDir();

    if (!await this.fs.exists(prefixDir)) {
      return false;
    }

    return !await this.app.getLayers().isProcessed();
  }

  /** Очистка незавершённой автосессии не должна маскировать исходную ошибку. */
  private async cancelAutoLayer(layers: Layers): Promise<void> {
    try {
      await layers.cancel();
    } catch (error: unknown) {
      console.error('[ProteWine] plugin auto layer cleanup failed:', error);
    }
  }

  public async applyRegistry(registry: string[] = []): Promise<void> {
    for await (const module of this.modules) {
      await module.clear();

      const lines: string[] = await module.getRegistry();

      if (lines && lines.length > 0) {
        this.bindEvents(module);
        module.logRegistry();
        registry.push(...lines);
        this.unbindEvents(module);
      }
    }

    // Пользовательские SDL-раскладки WineBus (переназначение кнопок геймпада)
    // идут после плагинов: значения WineBus не должны теряться при выключенном
    // XInput-плагине.
    const gamepadRegistry: string[] = await this.app.getGamepads().getRegistry();

    if (gamepadRegistry.length > 0) {
      registry.push(...gamepadRegistry);
    }

    await this.writeRegistryFile(registry);
  }

  /**
   * Применить только дополнительные строки реестра (переназначение кнопок
   * геймпада) без повторного обхода плагинов и сброса их кэшей.
   */
  public async applyExtraRegistry(extra: string[]): Promise<void> {
    if (0 === extra.length) {
      return;
    }

    await this.writeRegistryFile(extra);
  }

  private async writeRegistryFile(registry: string[]): Promise<void> {
    if (registry.length === 0) {
      return;
    }

    const kernel: Kernel = this.kernels.getKernel();
    const path: string = `${await kernel.getDriveCDir()}/registry.reg`;

    if (await this.fs.exists(path)) {
      await this.fs.rm(path);
    }

    await this.fs.filePutContents(path, await Utils.encode(['Windows Registry Editor Version 5.00\n', ...registry].join('\n'), 'utf-16'));

    /**
     * Реестр применяется в Rust прямо в `system.reg`/`user.reg`/`userdef.reg`
     * без запуска Wine. Пока жив wineserver, он держит реестр в памяти, а при
     * выходе перезаписывает ветви; поэтому сервер останавливается и импорт
     * повторяется. `regedit /S` больше не используется.
     */
    const prefixDir: string = await kernel.getPrefixDir();
    const runningGame = this.app.getGames().getRunningGame();

    if (runningGame) {
      console.warn('[ProteWine] registry apply skipped: game is running');
      return;
    }

    let report: CoreRegistryApplyReport = await core.registry.apply({
      prefixDir,
      files: [path],
    });

    if (!report.applied && report.wineserverPid !== null) {
      await kernel.stopWineserver();

      report = await core.registry.apply({
        prefixDir,
        files: [path],
      });
    }

    if (0 < report.problems.length) {
      console.warn('[ProteWine] registry apply:', report.problems.join('\n'));
    }

    if (!report.applied) {
      throw new Error(`Registry apply failed: ${report.problems.join('; ') || 'unknown error'}`);
    }
  }

  public async getEnv(): Promise<EnvType> {
    this.wineDllOverrides = new WineDllOverrides();

    let result: EnvType = {};

    for await (const module of this.modules) {
      await module.clear();

      if (await module.isInstalled()) {
        await module.setDllOverrides();
        const env: EnvType = await module.getEnv();

        if (env) {
          result = Object.assign(result, env);
        }
      }
    }

    const env: EnvType = await this.wineDllOverrides.getEnv();

    if (env) {
      result = Object.assign(result, env);
    }

    if (this.app.getGames().isFpsRun()) {
      // `Play & FPS`: MangoHud подключается к Vulkan-слою или OpenGL-preload
      // согласно FPS Mode из настроек игры.
      result = Object.assign(result, await this.app.getMangoHud().getGameEnv(this.config));
    }

    // SDL-раскладки переназначенных геймпадов передаются файлом, а не через
    // падающий WineBus\map (см. Gamepads.getEnv).
    result = Object.assign(result, await this.app.getGamepads().getEnv());

    return result;
  }

  public setConfig(config: Config): void {
    this.config = config;
  }

  public async getList(id?: string): Promise<PluginType[]> {
    if (id) {
      this.setConfig(await this.app.getGames().getById(id));
    } else {
      this.setConfig(undefined);
    }

    const result: PluginType[] = [];

    for await (const module of this.modules) {
      result.push(await module.toObject());
    }

    return result;
  }

  private unbindEvents(events: EventListener): void {
    if (!events) {
      return;
    }

    events.off(TaskEvent.RUN, this.onRun);
    events.off(TaskEvent.LOG, this.onLog);
    events.off(TaskEvent.PROGRESS, this.onProgress);
    events.off(TaskEvent.ERROR, this.onError);
    events.off(TaskEvent.EXIT, this.onExit);
  }

  private bindEvents(events: EventListener): void {
    this.unbindEvents(events);

    if (!events) {
      return;
    }

    events.on(TaskEvent.RUN, this.onRun);
    events.on(TaskEvent.LOG, this.onLog);
    events.on(TaskEvent.PROGRESS, this.onProgress);
    events.on(TaskEvent.ERROR, this.onError);
    events.on(TaskEvent.EXIT, this.onExit);
  }

  private onRun(event: TaskEvent.RUN, cmd: string): void {
    this.fireEvent(TaskEvent.RUN, cmd);
  }

  private onLog(event: TaskEvent.LOG, line: string): void {
    this.fireEvent(TaskEvent.LOG, line);
  }

  private onProgress(event: TaskEvent.PROGRESS, progress: Progress): void {
    this.fireEvent(TaskEvent.PROGRESS, progress);
  }

  private onError(event: TaskEvent.ERROR, error: string): void {
    this.fireEvent(TaskEvent.ERROR, error);
  }

  private onExit(): void {
    this.fireEvent(TaskEvent.EXIT);
  }

  public getDxvk(): Dxvk {
    return this.DXVK;
  }

  public getVkd3dProton(): Vkd3dProton {
    return this.VKD3D_PROTON;
  }

  public getD7vk(): D7vk {
    return this.D7VK;
  }

  public getGxvk(): Gxvk {
    return this.GXVK;
  }
}