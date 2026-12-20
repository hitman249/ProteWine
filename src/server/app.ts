import type {AbstractModule} from './modules/abstract-module';
import type WatchProcess from './helpers/watch-process';
import Utils from './helpers/utils';
import AppFolders from './modules/app-folders';
import Command from './modules/command';
import Driver from './modules/driver';
import FileSystem from './modules/file-system';
import GlobalCache from './modules/global-cache';
import Monitor from './modules/monitor';
import Network from './modules/network';
import System from './modules/system';
import Update from './modules/update';
import Kernels from './modules/kernels';
import Settings from './modules/settings';
import Mount from './modules/mount';
import LinkInfo from './modules/link-info';
import Tasks from './modules/tasks';
import Games from './modules/games';
import Iso from './modules/iso';
import Prefix from './modules/prefix';
import Gallery from './modules/gallery';
import WineTricks from './modules/winetricks';
import Environment from './modules/kernels/environment';
import Repositories, {type ItemType} from './modules/repositories';
import Plugins from './modules/plugins';
import Icon from './modules/icon';
import Config from './modules/games/config';
import Steam from './modules/steam';
import NativeKeyboard from './modules/native-keyboard';
import Replaces from './modules/replaces';
import Snapshot from './modules/snapshot';
import RegistryEditor from './modules/registry';
import Layers from './modules/layers';
import WineAddons from './modules/wine-addons';
import SystemInfo from './modules/system-info';
import Proxy from './modules/proxy';
import Gamepads from './modules/gamepads';
import MangoHud from './modules/mangohud';
import type {Resolution} from './modules/monitor';

export interface AppHost {
  isHeadless(): boolean;
  minimize(): void;
  activate(): void;
  quit(): Promise<void>;
  getWindowSize(): Resolution;
}

const DEFAULT_HOST: AppHost = {
  isHeadless: (): boolean => false,
  minimize: (): void => undefined,
  activate: (): void => undefined,
  quit: async (): Promise<void> => undefined,
  getWindowSize: (): Resolution => ({width: 1280, height: 720}),
};

export class App {
  private readonly initOrder: AbstractModule[];

  private host: AppHost = DEFAULT_HOST;
  /** Стартовая работа (runner, Steam runtime, prefix) до главного меню. */
  private startupPromise: Promise<void> | undefined;
  private readonly COMMAND: Command;
  private readonly APP_FOLDERS: AppFolders;
  private readonly FILE_SYSTEM: FileSystem;
  private readonly NETWORK: Network;
  private readonly UPDATE: Update;
  private readonly CACHE: GlobalCache;
  private readonly SYSTEM: System;
  private readonly DRIVER: Driver;
  private readonly MONITOR: Monitor;
  private readonly KERNELS: Kernels;
  private readonly SETTINGS: Settings;
  private readonly PROXY: Proxy;
  private readonly LINK_INFO: LinkInfo;
  private readonly TASKS: Tasks;
  private readonly GAMES: Games;
  private readonly PREFIX: Prefix;
  private readonly GALLERY: Gallery;
  private readonly WINETRICKS: WineTricks;
  private readonly REPOSITORIES: Repositories;
  private readonly PLUGINS: Plugins;
  private readonly SYSTEM_INFO: SystemInfo;
  private readonly NATIVE_KEYBOARD: NativeKeyboard;
  private readonly GAMEPADS: Gamepads;
  private readonly MANGO_HUD: MangoHud;
  private readonly REPLACES: Replaces;
  private readonly SNAPSHOT: Snapshot;
  private readonly LAYERS: Layers;
  private readonly REGISTRY_EDITOR: RegistryEditor;
  private readonly WINE_ADDONS: WineAddons;
  private MOUNT_WINE: Mount;
  private MOUNT_DATA: Mount;


  constructor() {
    this.COMMAND = new Command();
    this.NETWORK = new Network();
    this.APP_FOLDERS = new AppFolders();
    this.FILE_SYSTEM = new FileSystem(this.APP_FOLDERS);
    this.GALLERY = new Gallery(this.APP_FOLDERS, this.FILE_SYSTEM, this.NETWORK);
    this.CACHE = new GlobalCache(this.APP_FOLDERS);
    this.SYSTEM = new System(this.APP_FOLDERS, this.CACHE, this);
    this.DRIVER = new Driver(this.COMMAND, this.SYSTEM, this.FILE_SYSTEM);
    this.UPDATE = new Update(this.APP_FOLDERS, this.FILE_SYSTEM, this.NETWORK, this.COMMAND, this);
    this.MONITOR = new Monitor(this.APP_FOLDERS, this.COMMAND, this.SYSTEM, this.FILE_SYSTEM);
    this.NATIVE_KEYBOARD = new NativeKeyboard(this.COMMAND, this.MONITOR);
    this.KERNELS = new Kernels(this.SYSTEM, this);
    this.SETTINGS = new Settings(this.APP_FOLDERS, this.COMMAND, this.FILE_SYSTEM, this.SYSTEM);
    /** Прокси стартует после загрузки настроек: порт и включение берутся из `settings.json`. */
    this.PROXY = new Proxy(this.APP_FOLDERS, this.SETTINGS);
    this.NETWORK.setProxy(this.PROXY);
    this.GAMEPADS = new Gamepads(this.APP_FOLDERS, this.FILE_SYSTEM, this.NETWORK);
    this.MANGO_HUD = new MangoHud(this.APP_FOLDERS, this.FILE_SYSTEM, this.NETWORK, this.SETTINGS);
    this.WINE_ADDONS = new WineAddons(this.APP_FOLDERS, this.FILE_SYSTEM, this.NETWORK, this.SETTINGS, this.KERNELS);
    this.LINK_INFO = new LinkInfo(this.APP_FOLDERS, this.COMMAND, this.FILE_SYSTEM, this.KERNELS);
    this.TASKS = new Tasks(this.COMMAND, this.KERNELS, this.FILE_SYSTEM, this);
    this.GAMES = new Games(this.APP_FOLDERS, this.FILE_SYSTEM, this.SETTINGS, this.NETWORK, this.TASKS, this.MONITOR, this);
    this.REGISTRY_EDITOR = new RegistryEditor(this.APP_FOLDERS, this.FILE_SYSTEM, this.KERNELS, this);
    this.WINETRICKS = new WineTricks(this.APP_FOLDERS, this.FILE_SYSTEM, this.UPDATE, this.NETWORK);
    this.REPOSITORIES = new Repositories(this.APP_FOLDERS, this.FILE_SYSTEM, this.NETWORK, this.SYSTEM, this.TASKS, this.KERNELS, this);
    this.PLUGINS = new Plugins(this.APP_FOLDERS, this.FILE_SYSTEM, this.NETWORK, this.SYSTEM, this.TASKS, this.KERNELS, this, this.SETTINGS);
    this.SYSTEM_INFO = new SystemInfo(this.SYSTEM, this.DRIVER, this.KERNELS, this.PLUGINS, this.PROXY);
    this.REPLACES = new Replaces(this.APP_FOLDERS, this.SYSTEM, this.FILE_SYSTEM, this.MONITOR, this.KERNELS);
    this.SNAPSHOT = new Snapshot(this.APP_FOLDERS, this.FILE_SYSTEM, this.KERNELS, this.REPLACES);
    this.LAYERS = new Layers(this.APP_FOLDERS, this.FILE_SYSTEM, this.KERNELS, this.SNAPSHOT, this.COMMAND, this.SYSTEM, this.REPLACES);
    this.PREFIX = new Prefix(this.APP_FOLDERS, this.COMMAND, this.FILE_SYSTEM, this.KERNELS, this.TASKS, this.LAYERS, this.WINE_ADDONS);

    this.initOrder = [
      this.COMMAND,
      this.NETWORK,
      this.APP_FOLDERS,
      this.FILE_SYSTEM,
      this.CACHE,
      this.SYSTEM,
      this.DRIVER,
      this.MONITOR,
      this.KERNELS,
      this.SETTINGS,
      this.PROXY,
      this.GAMEPADS,
      this.MANGO_HUD,
      this.WINE_ADDONS,
      this.LINK_INFO,
      this.TASKS,
      this.GAMES,
      this.REGISTRY_EDITOR,
      this.PREFIX,
      this.GALLERY,
      this.WINETRICKS,
      this.REPOSITORIES,
      this.PLUGINS,
      this.SYSTEM_INFO,
      this.NATIVE_KEYBOARD,
      this.REPLACES,
      this.SNAPSHOT,
      this.LAYERS,
    ];
  }

  public async init(): Promise<any> {
    this.MOUNT_WINE = new Mount(this.APP_FOLDERS, this.COMMAND, this.FILE_SYSTEM, this.UPDATE, this.SYSTEM, await this.APP_FOLDERS.getWineDir());
    this.MOUNT_DATA = new Mount(this.APP_FOLDERS, this.COMMAND, this.FILE_SYSTEM, this.UPDATE, this.SYSTEM, await this.APP_FOLDERS.getGamesDir());

    this.initOrder.push(this.MOUNT_WINE);
    this.initOrder.push(this.MOUNT_DATA);

    for await (const module of this.initOrder) {
      await module.init();
    }

    await this.APP_FOLDERS.create();
    await this.MOUNT_WINE.mount();
    await this.MOUNT_DATA.mount();

    /**
     * `wine/` может быть squashfs-образом: до `MOUNT_WINE.mount()` каталога нет,
     * и kernel выбрал бы Wine даже при установленном Proton. После монтирования
     * kernel переинициализируется и видит настоящий `proton`.
     */
    await this.KERNELS.init();

    /**
     * Стартовая работа запускается до `UPDATE` и до отрисовки меню: клиент
     * открывает попап по `Prefix.isProcessed()`, а прогресс скачивания
     * Steam runtime приходит событиями задания (`Tasks.installSteamRuntime`).
     */
    this.startupPromise = this.startup();

    await this.UPDATE.init();
    await this.UPDATE.downloadBar();
    await this.UPDATE.downloadLinkInfo();
  }

  /** `--game` ждёт старт, иначе запуск игры отбирал бы задание у prefix. */
  public async waitStartup(): Promise<void> {
    await this.startupPromise;
  }

  /**
   * Порядок старта: Steam runtime (steamrt4) -> runner -> prefix. Runtime не
   * зависит от установленного Wine: он обязан быть до установки раннера,
   * потому что `Repositories.setWineVersion()` запускает `wine --version`
   * внутри контейнера. `Tasks` держит одно текущее задание: параллельный
   * запуск игры или prefix убил бы показ прогресса скачивания.
   */
  private async startup(): Promise<void> {
    try {
      if (!await this.ensureSteamRuntime()) {
        this.PREFIX.sendFailed('Steam runtime installation failed.');
        return;
      }

      await this.installRunnerIfMissing();
      await this.preparePrefix();
    } catch (error: unknown) {
      const message: string = Utils.formatError(error);
      console.error('[ProteWine] startup initialization failed:', error);
      this.PREFIX.sendFailed(message);
    }
  }

  /**
   * Автоустановка Wine при пустом `wine/`. Стартовая последовательность
   * (runtime → runner → prefix) держит один слот `Tasks`, поэтому прогресс
   * каждого шага виден в одном попапе.
   */
  private async installRunnerIfMissing(): Promise<void> {
    if (await this.KERNELS.getKernel().existDir()) {
      return;
    }

    this.PREFIX.setProcessed(true);

    const dirs: ItemType[] = await this.REPOSITORIES.getKron4ek().getList();

    for await (const dir of dirs) {
      const items: ItemType[] = dir.items || [];

      if (0 === items.length || !items[0].url) {
        continue;
      }

      const process: WatchProcess = await this.TASKS.installRunner(items[0].url);
      await process.wait();
      await this.KERNELS.init();
      break;
    }

    if (!await this.KERNELS.getKernel().existDir()) {
      throw new Error('Wine distribution is not installed.');
    }
  }

  /**
   * Скачивание Steam runtime видимыми событиями задания. `false` означает,
   * что контейнер обязателен, но установить его не удалось: без runtime
   * нельзя ни проверить версию нового runner'а, ни создать prefix, и попап
   * должен показать причину.
   */
  private async ensureSteamRuntime(): Promise<boolean> {
    const container = this.KERNELS.getKernel().getContainer();

    if (await container.isAvailable()) {
      return true;
    }

    this.PREFIX.setProcessed(true);

    const process: WatchProcess = await this.TASKS.installSteamRuntime();
    await process.wait();

    return await container.isAvailable();
  }

  /**
   * Полный `create()` нужен, когда wine-prefix активного kernel отсутствует:
   * у Proton это `<prefix>/pfx`, у Wine — `<prefix>`. Если prefix готов,
   * достаточно восстановить симлинки на `data/*`: они могли оборваться при
   * смене runner'а и тогда игры в Wine невидимы.
   */
  private async preparePrefix(): Promise<void> {
    if (!await this.PREFIX.isExist()) {
      this.PREFIX.setProcessed(true);
      await this.PREFIX.create().catch((error: unknown): void => {
        console.error('[ProteWine] prefix creation failed:', error);
      });

      return;
    }

    await this.PREFIX.repairFolders().catch((error: unknown): void => {
      console.error('[ProteWine] prefix folders repair failed:', error);
    });

    if (this.PREFIX.isProcessed()) {
      this.PREFIX.sendReady();
    }
  }

  public async createIso(path: string): Promise<Iso> {
    const iso: Iso = new Iso(this.APP_FOLDERS, this.COMMAND, this.FILE_SYSTEM, this.UPDATE, this.SYSTEM, this.KERNELS, this.TASKS, path);
    await iso.init();

    return iso;
  }

  public async createEnv(): Promise<Environment> {
    const env: Environment = new Environment(this.APP_FOLDERS, this.COMMAND, this.DRIVER);
    await env.init();

    return env;
  }

  public async createIcon(config: Config): Promise<Icon> {
    const icon: Icon = new Icon(config, this.APP_FOLDERS, this.FILE_SYSTEM, this.SYSTEM, this.COMMAND);
    await icon.init();

    return icon;
  }

  public async createSteamIcon(config: Config): Promise<Steam> {
    const steam: Steam = new Steam(config, this.APP_FOLDERS, this.FILE_SYSTEM, this.SYSTEM);
    await steam.init();

    return steam;
  }

  public getCommand(): Command {
    return this.COMMAND;
  }

  public getAppFolders(): AppFolders {
    return this.APP_FOLDERS;
  }

  public getFileSystem(): FileSystem {
    return this.FILE_SYSTEM;
  }

  public getCache(): GlobalCache {
    return this.CACHE;
  }

  public getSystem(): System {
    return this.SYSTEM;
  }

  public getDriver(): Driver {
    return this.DRIVER;
  }

  public getMonitor(): Monitor {
    return this.MONITOR;
  }

  public getNetwork(): Network {
    return this.NETWORK;
  }

  public getUpdate(): Update {
    return this.UPDATE;
  }

  public getKernels(): Kernels {
    return this.KERNELS;
  }

  public getSettings(): Settings {
    return this.SETTINGS;
  }

  public getLinkInfo(): LinkInfo {
    return this.LINK_INFO;
  }

  public getTasks(): Tasks {
    return this.TASKS;
  }

  public getGames(): Games {
    return this.GAMES;
  }

  public getPrefix(): Prefix {
    return this.PREFIX;
  }

  public getGallery(): Gallery {
    return this.GALLERY;
  }

  public getProxy(): Proxy {
    return this.PROXY;
  }

  public getGamepads(): Gamepads {
    return this.GAMEPADS;
  }

  public getMangoHud(): MangoHud {
    return this.MANGO_HUD;
  }

  public getWineTricks(): WineTricks {
    return this.WINETRICKS;
  }

  public getRepositories(): Repositories {
    return this.REPOSITORIES;
  }

  public getPlugins(): Plugins {
    return this.PLUGINS;
  }

  public getSystemInfo(): SystemInfo {
    return this.SYSTEM_INFO;
  }

  public getWineAddons(): WineAddons {
    return this.WINE_ADDONS;
  }

  public getNativeKeyboard(): NativeKeyboard {
    return this.NATIVE_KEYBOARD;
  }

  public getReplaces(): Replaces {
    return this.REPLACES;
  }

  public getSnapshot(): Snapshot {
    return this.SNAPSHOT;
  }

  public getRegistryEditor(): RegistryEditor {
    return this.REGISTRY_EDITOR;
  }

  public getLayers(): Layers {
    return this.LAYERS;
  }

  public getHost(): AppHost {
    return this.host;
  }

  public setHost(host: AppHost): void {
    this.host = host;
    this.MONITOR.setDisplayProvider(() => this.host.getWindowSize());
  }

  public getMountWine(): Mount {
    return this.MOUNT_WINE;
  }

  public getMountData(): Mount {
    return this.MOUNT_DATA;
  }
}

declare global {
  // eslint-disable-next-line no-var
  var $app: App;
}

globalThis.$app = new App();

export default globalThis.$app;