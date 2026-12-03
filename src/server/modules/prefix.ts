import _ from 'lodash';
import {AbstractModule} from './abstract-module';
import {KernelOperation, SessionType} from './kernels/abstract-kernel';
import type Command from './command';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import type Tasks from './tasks';
import type Kernels from './kernels';
import type {Kernel} from './kernels';
import type WatchProcess from '../helpers/watch-process';
import type {Progress} from './archiver';
import type Layers from './layers';
import type {EnvType} from './kernels/environment';
import WineAddons, {WINE_ADDONS_DISABLED_ENV} from './wine-addons';
import Utils from '../helpers/utils';
import {BusModule, PrefixEvent} from './tasks/types.ts';

/** Скачивание addon'ов — вводная часть шага «Creating prefix», не отдельный шаг. */
const ADDONS_PROGRESS_CEILING: number = 8;

export default class Prefix extends AbstractModule {
  private readonly command: Command;
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly kernels: Kernels;
  private readonly tasks: Tasks;
  private readonly layers: Layers;
  private readonly wineAddons: WineAddons;

  private processed: boolean = false;
  private itemsComplete: number = 0;
  private itemsCount: number = 8;
  private lastProgress: Progress;
  private registry: string[] = [];

  constructor(
    appFolders: AppFolders,
    command: Command,
    fs: FileSystem,
    kernels: Kernels,
    tasks: Tasks,
    layers: Layers,
    wineAddons: WineAddons,
  ) {
    super();

    this.command = command;
    this.appFolders = appFolders;
    this.fs = fs;
    this.kernels = kernels;
    this.tasks = tasks;
    this.layers = layers;
    this.wineAddons = wineAddons;
  }

  public async init(): Promise<any> {

  }

  public setProcessed(value: boolean): void {
    this.processed = value;
  }

  private sendProgress(name: string, progress: number, success: boolean = false): void {
    this.lastProgress = {
      success,
      progress,
      totalBytes: 0,
      transferredBytes: 0,
      totalBytesFormatted: '',
      transferredBytesFormatted: '',
      itemsComplete: ++this.itemsComplete,
      itemsCount: this.itemsCount,
      path: '',
      name,
      event: 'prefix',
    } as Progress;

    this.sendLastProgress();
  }

  public sendLastProgress(): void {
    if (this.lastProgress) {
      this.tasks.sendProgress(this.lastProgress);
    }
  }

  /**
   * Стартовая инициализация завершена (prefix либо создан, либо уже готов).
   * Попап закрывает `PrefixEvent.CREATED`; для готового prefix событие нужно
   * отправить явно, иначе стартовый попап остался бы открытым после
   * скачивания Steam runtime.
   */
  public sendReady(): void {
    this.processed = false;

    this.tasks.sendBus({
      event: PrefixEvent.CREATED,
      module: BusModule.PREFIX,
      value: undefined,
    });
  }

  /** Сбой до создания prefix: причина уходит в журнал попапа. */
  public sendFailed(message: string): void {
    this.processed = false;

    this.tasks.sendBus({
      event: PrefixEvent.FAILED,
      module: BusModule.PREFIX,
      value: message,
    });
  }

  public async create(): Promise<void> {
    this.processed = true;
    this.itemsComplete = 0;
    this.lastProgress = undefined;
    this.registry = [];

    this.tasks.sendBus({
      event: PrefixEvent.CREATING,
      module: BusModule.PREFIX,
      value: undefined,
    });

    try {
      this.sendProgress('Creating prefix', 10);

      /**
       * Wine ставит Mono/Gecko через appwiz.cpl при регистрации mscoree/mshtml.
       * Если MSI нет локально, appwiz показывает модальное окно и ждёт
       * пользователя — инициализация prefix зависает. Поэтому addon'ы
       * скачиваются в кэш Wine заранее и устанавливаются без окна. Если
       * подготовить их не удалось, регистрация mscoree/mshtml отключается:
       * лучше prefix без .NET/Gecko, чем вечное окно.
       */
      const addonsReady: boolean = await this.wineAddons.prepare(
        (progress: Progress): void => this.sendDownloadProgress(progress),
      );

      if (!addonsReady) {
        this.tasks.sendBus({
          event: PrefixEvent.WARNING,
          module: BusModule.PREFIX,
          value: 'Wine addons unavailable: Mono/Gecko support is disabled for this prefix.',
        });
      }

      await this.createPrefix(addonsReady ? {} : WINE_ADDONS_DISABLED_ENV);

      this.sendProgress('Creating metadata', 30);
      const kernel: Kernel = this.kernels.getKernel();
      await kernel.setMetadata('kernel', await kernel.version());
      await kernel.setMetadata('arch', 'win64');

      this.sendProgress('Sandbox configuration', 40);

      /**
       * Sandbox disable
       */
      const timestamp: string = `${await kernel.getPrefixDir()}/.update-timestamp`;
      const sandboxConfigured: boolean = (await this.fs.exists(timestamp))
        && 'disable' === (await this.fs.fileGetContents(timestamp));

      if (!sandboxConfigured) {
        await this.fs.filePutContents(timestamp, 'disable');

        for await (const device of await this.fs.glob(`${await kernel.getDosDevicesDir()}/*`)) {
          const name: string = this.fs.basename(device);

          if ('c:' !== name && 'z:' !== name) {
            await this.fs.rm(device);
          }
        }

        for await (const path of await this.fs.glob(`${await kernel.getDriveCDir()}/users/${await kernel.getUserName()}/*`)) {
          if (await this.fs.isSymbolicLink(path)) {
            await this.fs.rm(path);
            await this.fs.mkdir(path);
          }
        }
      }

      this.registry.push(
        "[-HKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Desktop\\Namespace\\{9D20AAE8-0625-44B0-9CA7-71889C2254D9}]\n"
      );

      this.sendProgress('Folders configuration', 60);

      /**
       * Create folders symlink
       */
      await this.updateFolders();

      /**
       * Install layers
       */
      this.sendProgress('Install layers', 70);

      await this.layers.install();

      this.sendProgress('Registry', 80);

      this.registry.push(...await this.layers.getRegistry());

      this.sendProgress('Install plugins', 85);

      const process: WatchProcess = await this.tasks.installPlugins(this.registry);
      await process.wait();

      this.sendProgress('', 100, true);

      this.sendReady();
    } catch (error: unknown) {
      const message: string = Utils.formatError(error);
      console.error('[ProteWine] prefix creation failed:', error);

      this.sendFailed(message);

      throw error;
    }
  }

  /**
   * Prefix считается готовым только если существует wine-prefix активного
   * kernel. У Wine это `<prefix>`, у Proton — `<prefix>/pfx`: Proton всегда
   * создаёт pfx внутри STEAM_COMPAT_DATA_PATH. Проверка одного `<prefix>`
   * принимала бы старый Wine-prefix за готовый Proton-prefix, и тогда
   * `kernel.getGamesDir()` указывал бы на несуществующий путь.
   */
  public async isExist(): Promise<boolean> {
    const kernel: Kernel = this.kernels.getKernel();
    return await this.fs.exists(await kernel.getPrefixDir());
  }

  public isProcessed(): boolean {
    return this.processed;
  }

  public async refresh(): Promise<void> {
    await this.deletePrefix();
    await this.create();
  }

  /**
   * Дешёвое восстановление симлинков переносимого дерева внутри уже готового
   * prefix. Нужно при старте, если ссылки на `data/*` повреждены: например,
   * prefix создан до установки Proton, или относительная ссылка оборвалась.
   * Полный `create()` для этого не нужен.
   */
  public async repairFolders(): Promise<void> {
    if (!await this.isExist()) {
      return;
    }

    await this.updateFolders();
  }

  /**
   * Прогресс скачивания MSI виден в попапе и переживает переоткрытие.
   * Процент масштабируется в начало шага prefix (0..8%), чтобы полоса не
   * показывала 100% до фактического создания prefix и не прыгала назад.
   */
  private sendDownloadProgress(progress: Progress): void {
    const scaled: Progress = {
      ...progress,
      progress: Math.min(ADDONS_PROGRESS_CEILING, (progress.progress * ADDONS_PROGRESS_CEILING) / 100),
      itemsComplete: this.itemsComplete,
      itemsCount: this.itemsCount,
      event: 'prefix',
    } as Progress;

    this.lastProgress = scaled;
    this.tasks.sendProgress(scaled);
  }

  private async createPrefix(env: EnvType = {}): Promise<WatchProcess> {
    const process: WatchProcess = await this.tasks.kernel('', KernelOperation.CREATE_PREFIX, SessionType.RUN, env);
    await process.wait();

    return process;
  }

  private async deletePrefix(): Promise<void> {
    return this.kernels.getKernel().deletePrefix();
  }

  private async updateFolders(): Promise<void> {
    const kernel: Kernel = this.kernels.getKernel();

    const gamesDir: string = await this.appFolders.getGamesDir();
    const logsDir: string = await this.appFolders.getLogsDir();
    const cacheDir: string = await this.appFolders.getCacheDir();
    const prefixGamesDir: string = await kernel.getGamesDir();
    const prefixLogsDir: string = await kernel.getLogsDir();
    const prefixCacheDir: string = await kernel.getCacheDir();

    /**
     * Готовность проверяем по `isDirectory`, а не по `exists`: висячий симлинк
     * формально существует, но содержимого за ним нет. Иначе повреждённые
     * ссылки считались бы рабочими и игры были бы невидимы в Wine.
     */
    const foldersReady: boolean = await this.fs.isDirectory(await kernel.getPrefixDir())
      && await this.fs.isDirectory(prefixGamesDir)
      && await this.fs.isDirectory(prefixLogsDir)
      && await this.fs.isDirectory(prefixCacheDir);

    if (foldersReady) {
      return;
    }

    await this.fs.lnOfRoot(gamesDir, prefixGamesDir);
    await this.fs.lnOfRoot(logsDir, prefixLogsDir);
    await this.fs.lnOfRoot(cacheDir, prefixCacheDir);

    const savesDir: string = await this.appFolders.getSavesDir();
    const driveC: string = await kernel.getDriveCDir();
    const user: string = await kernel.getUserName();
    const userDir: string = `${driveC}/users/${user}`;

    if (await this.fs.exists(savesDir)) {
      await this.fs.rm(userDir);
    } else {
      await this.fs.mv(userDir, savesDir);
    }

    await this.fs.lnOfRoot(savesDir, userDir);

    for await (const path of await this.fs.glob(`${savesDir}/**`)) {
      if ((await this.fs.isSymbolicLink(path)) && (await this.fs.isDirectory(path))) {
        const link: string = await this.fs.readSymbolicLink(path);

        if (link && (_.startsWith(link, '/') || _.startsWith(link, '~/'))) {
          await this.fs.rm(path);
          await this.fs.mkdir(path);
        }
      }
    }
  }
}