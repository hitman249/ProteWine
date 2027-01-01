import _ from 'lodash';
import {AbstractModule} from '../abstract-module';
import type AppFolders from '../app-folders';
import type FileSystem from '../file-system';
import type Settings from '../settings';
import type Network from '../network';
import type Monitor from '../monitor';
import type Tasks from '../tasks';
import type WatchProcess from '../../helpers/watch-process';
import type {ImageType} from '../gallery';
import Config, {type ConfigType} from './config';
import Resizer from '../../helpers/resizer';
import {KernelEvent, KernelOperation} from '../kernels/abstract-kernel';
import Utils from '../../helpers/utils';
import GameLaunchLog, {GameLaunchMode} from './launch-log';
import Time from '../../helpers/time';
import type {App} from '../../app';
import type Icon from '../icon';
import type Steam from '../steam';
import Timer from '../../helpers/timer';

export enum GamesEvent {
  RUN = 'run',
  EXIT = 'exit',
}

/** Содержимое `.env` игры и путь к нему для редактора `Edit env`. */
export type GameEnv = {
  path: string,
  value: string,
};

/** Через сколько повторять проверку появления окна игры. Wine открывает окно
 * за первые сотни миллисекунд; опрос не должен ждать фиксированные 30 s. */
const GAME_WINDOW_POLL_DELAY: number = 250;
/** Fallback для платформ без доступного X11 (нативная Wayland-игра). */
const GAME_HIDE_WINDOW_DELAY: number = 30000;

export default class Games extends AbstractModule {
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly settings: Settings;
  private readonly network: Network;
  private readonly tasks: Tasks;
  private readonly monitor: Monitor;
  private readonly app: App;

  private configs: Config[];
  private runningGame: {config: Config, process: WatchProcess};
  /**
   * Текущий запуск идёт в режиме `Play & FPS`: `Plugins.getEnv()` добавляет
   * окружение MangoHud, а `Games.runById()` перед стартом ставит оверлей.
   */
  private fpsRun: boolean = false;
  /** `kill()` до того, как `tasks.kernel()` вернул процесс. */
  private launchCanceled: boolean = false;
  private windowWatchTimer: ReturnType<typeof setTimeout> | undefined;
  /** Старые значения WineBus\map снимаются один раз за сессию перед игрой. */
  private gamepadRegistryCleaned: boolean = false;
  /** Журнал текущего запуска: нужен `kill()` для отметки отмены. */
  private activeLaunchLog: GameLaunchLog | undefined;
  /** Снятие слушателей ядра для активного журнала запуска. */
  private releaseKernelLaunchLog: (() => void) | undefined;

  constructor(appFolders: AppFolders, fs: FileSystem, settings: Settings, network: Network, tasks: Tasks, monitor: Monitor, app: App) {
    super();
    this.appFolders = appFolders;
    this.fs = fs;
    this.settings = settings;
    this.network = network;
    this.tasks = tasks;
    this.monitor = monitor;
    this.app = app;
  }

  public async init(): Promise<any> {
    await this.load();
  }

  public async load(): Promise<void> {
    if (undefined !== this.configs) {
      return;
    }

    const files: string[] = await this.fs.glob(await this.appFolders.getConfigsGamesDir() + '/*/link.json');
    const configs: Config[] = [];

    for await (const file of files) {
      const config: Config = new Config(file, this.appFolders, this.fs, this.settings, this.app);
      await config.init();
      configs.push(config);
    }

    this.configs = _.sortBy(
      configs,
      'sort',
    );
  }

  /**
   * Свернуть ProteWine, как только игра открыла своё окно.
   *
   * Иначе окно ProteWine иногда остаётся активным и перехватывает Esc у игры.
   * Окно ищется через X11/XWayland по `_NET_WM_PID` дерева процессов игры.
   */
  private watchForGameWindow(
    pid: number,
    executable: string,
    baseline: number[],
    onFound: () => void,
    logLine: (line: string) => void,
  ): void {
    this.stopWindowWatch();
    const watching: string = `watching game window: pid=${pid} exe=${executable} baseline=${baseline.length}`;
    console.log('[ProteWine]', watching);
    logLine(`[ProteWine] ${watching}`);

    const poll = async (): Promise<void> => {
      if (!this.runningGame || this.runningGame.process?.getPID() !== pid) {
        this.stopWindowWatch();
        return;
      }

      try {
        const windows = await core.window.forProcessTree(pid, executable, baseline);

        if (windows.length > 0) {
          const title: string = windows[0].title || windows[0].class || `0x${windows[0].id.toString(16)}`;
          console.log(
            '[ProteWine] game window appeared:',
            title,
            `${windows[0].width}x${windows[0].height}`,
          );
          logLine(`[ProteWine] game window appeared: ${title} ${windows[0].width}x${windows[0].height}`);
          onFound();
          return;
        }
      } catch (error: unknown) {
        // Нет DISPLAY/XWayland — окно не найти; ниже сработает fallback-таймер.
        console.error('[ProteWine] game window watch failed:', Utils.formatError(error));
        logLine(`[ProteWine] game window watch failed: ${Utils.formatError(error)}`);
      }

      this.windowWatchTimer = setTimeout(poll, GAME_WINDOW_POLL_DELAY);
    };

    this.windowWatchTimer = setTimeout(poll, GAME_WINDOW_POLL_DELAY);
  }

  private stopWindowWatch(): void {
    if (undefined !== this.windowWatchTimer) {
      clearTimeout(this.windowWatchTimer);
      this.windowWatchTimer = undefined;
    }
  }

  private async restoreMonitor(context: string, logLine?: (line: string) => void): Promise<void> {
    try {
      await this.monitor.restore();
    } catch (error: unknown) {
      const message: string = Utils.formatError(error);
      console.error(`[ProteWine] ${context}:`, message);
      logLine?.(`[ProteWine] ${context}: ${message}`);
    }
  }

  /**
   * Baseline окон до запуска. Окно игры получает новый X11 id; сравнение с
   * baseline ловит его даже в PID namespace контейнера, где `_NET_WM_PID`
   * не совпадает с host PID, а `WM_CLASS` может быть от launcher'а.
   */
  private async captureWindowBaseline(logLine?: (line: string) => void): Promise<number[]> {
    try {
      const windows = await core.window.list();
      return windows.map((window): number => window.id);
    } catch (error: unknown) {
      // Без DISPLAY baseline пуст: останутся совпадения по PID/class и
      // fallback-таймер скрытия окна.
      const message: string = Utils.formatError(error);
      console.error('[ProteWine] window baseline failed:', message);
      logLine?.(`[ProteWine] window baseline failed: ${message}`);
      return [];
    }
  }

  /** Отмена запуска до появления процесса: снять таймеры, вернуть монитор. */
  private async cancelLaunch(
    timer: Timer,
    hideWindowTimer: ReturnType<typeof setTimeout> | undefined,
    closeLog: (summary?: string) => Promise<void>,
    logLine?: (line: string) => void,
  ): Promise<boolean> {
    timer.stop();
    this.runningGame = undefined;
    this.fpsRun = false;
    this.launchCanceled = false;

    if (undefined !== hideWindowTimer) {
      clearTimeout(hideWindowTimer);
    }

    await this.restoreMonitor('monitor restore failed', logLine);
    await closeLog('Launch canceled.');

    return false;
  }

  /**
   * Убить wine-сессию prefix'а через `wineserver -k`.
   *
   * Дерево PID не всегда видно: pressure-vessel может запускать wine в
   * отдельном PID namespace, а wineserver может быть создан ещё на этапе
   * создания prefix и не быть потомком шелла игры. `wineserver -k`
   * останавливает все клиенты этого prefix'а независимо от дерева.
   */
  private async stopWineSession(logLine?: (line: string) => void): Promise<void> {
    try {
      const kernel = this.app.getKernels().getKernel();
      const prefix: string = await kernel.getPrefixDir();
      const wineDir: string = await kernel.findWineDir();
      const wineserver: string = `${wineDir}/bin/wineserver`;

      if (!await this.fs.exists(wineserver)) {
        return;
      }

      const process = await core.process.spawn(wineserver, ['-k'], {
        env: {WINEPREFIX: prefix, WINESERVER: wineserver},
      });

      await process.wait();
      console.log('[ProteWine] wineserver -k:', prefix);
      logLine?.(`[ProteWine] wineserver -k: ${prefix}`);
    } catch (error: unknown) {
      const message: string = Utils.formatError(error);
      console.error('[ProteWine] wineserver kill failed:', message);
      logLine?.(`[ProteWine] wineserver kill failed: ${message}`);
    }
  }

  private resolveLaunchMode(operation: KernelOperation, fps: boolean): GameLaunchMode {
    if (KernelOperation.INSTALL === operation) {
      return GameLaunchMode.DEBUG;
    }

    return fps ? GameLaunchMode.PLAY_FPS : GameLaunchMode.PLAY;
  }

  /**
   * Журнал запуска в `data/logs`: файл по имени игры, перезаписывается
   * каждым новым запуском. Ошибка создания журнала не должна мешать самой
   * игре стартовать.
   */
  private async createLaunchLog(
    config: Config,
    operation: KernelOperation,
    fps: boolean,
  ): Promise<GameLaunchLog | undefined> {
    try {
      const logsDir: string = await this.appFolders.getLogsDir();

      return await GameLaunchLog.create(this.fs, logsDir, {
        mode: this.resolveLaunchMode(operation, fps),
        title: config.title || 'game',
        executable: config.getGamePath() || '',
        arguments: config.getArguments(),
        command: config.getCmd(),
      });
    } catch (error: unknown) {
      console.error('[ProteWine] launch log creation failed:', Utils.formatError(error));
      return undefined;
    }
  }

  /**
   * Подписка на события ядра на время запуска: команда, весь stdout/stderr,
   * ошибки и завершение процесса. Возвращает функцию отписки.
   */
  private captureKernelLaunchLog(log: GameLaunchLog | undefined): () => void {
    this.releaseKernelLaunchLog?.();
    this.releaseKernelLaunchLog = undefined;

    if (!log) {
      return (): void => undefined;
    }

    const kernel = this.app.getKernels().getKernel();

    const onRun = (event: KernelEvent.RUN, cmd: string): void => {
      log.append(`[ProteWine] Executed command: ${cmd}`);
    };
    const onLog = (event: KernelEvent.LOG, line: string): void => {
      log.append(line);
    };
    const onError = (event: KernelEvent.ERROR, error: string): void => {
      log.append(`[ProteWine] Kernel error: ${error}`);
    };
    const onExit = (): void => {
      log.append('[ProteWine] Kernel process exited.');
    };

    kernel.on(KernelEvent.RUN, onRun);
    kernel.on(KernelEvent.LOG, onLog);
    kernel.on(KernelEvent.ERROR, onError);
    kernel.on(KernelEvent.EXIT, onExit);

    const release = (): void => {
      kernel.off(KernelEvent.RUN, onRun);
      kernel.off(KernelEvent.LOG, onLog);
      kernel.off(KernelEvent.ERROR, onError);
      kernel.off(KernelEvent.EXIT, onExit);

      if (this.releaseKernelLaunchLog === release) {
        this.releaseKernelLaunchLog = undefined;
      }
    };

    this.releaseKernelLaunchLog = release;

    return release;
  }

  /**
   * Запуск игры. `fps` включает `Play & FPS`: перед стартом ставится
   * MangoHud, а `Plugins.getEnv()` добавляет его окружение согласно FPS Mode
   * из настроек игры.
   */
  public async runById(
    id: string | number,
    operation: KernelOperation = KernelOperation.RUN,
    fps: boolean = false,
    keepWindow: boolean = false,
  ): Promise<boolean> {
    const config: Config = await this.getById(id);

    if (!config) {
      return false;
    }

    // В прежней версии раскладки писались в WineBus\map, что валит
    // sdl_bus_load_mappings в Wine 10-12 (page fault + таймауты service).
    // Снимаем оставшиеся значения до запуска игры, до установки runningGame:
    // иначе Plugins.writeRegistryFile решает, что игра уже запущена, и
    // пропускает применение registry.
    if (!this.gamepadRegistryCleaned) {
      try {
        await this.app.getPlugins().applyExtraRegistry(
          await this.app.getGamepads().getRegistry(),
        );
        this.gamepadRegistryCleaned = true;
      } catch (error: unknown) {
        console.warn('[ProteWine] legacy gamepad map cleanup failed:', Utils.formatError(error));
      }
    }

    this.fpsRun = fps;
    this.fireEvent(GamesEvent.RUN);

    const headless: boolean = this.app.getHost().isHeadless();
    // Play & Stream оставляет окно ProteWine видимым для панели Host.
    // Debug-запуск (KernelOperation.INSTALL) тоже сворачивает окно.
    const watchWindow: boolean = !headless && !keepWindow;
    let hideWindowTimer: ReturnType<typeof setTimeout> | undefined;
    let visibleWindow: boolean = !headless;

    // `runningGame` выставляется до `monitor.save()`: иначе Esc сразу после
    // открытия попапа не найдёт запуск и игра всё равно стартует.
    this.launchCanceled = false;
    this.runningGame = {config, process: undefined};

    // Журнал создаётся уже после runningGame: Esc во время записи заголовка
    // должен попасть в отменённый запуск, а не потеряться до его установки.
    const launchLog: GameLaunchLog | undefined = await this.createLaunchLog(config, operation, fps);
    this.activeLaunchLog = launchLog;

    let releaseKernelLog: (() => void) | undefined;
    let closePromise: Promise<void> | undefined;

    const logLine = (line: string): void => {
      launchLog?.append(line);
    };

    const closeLog = async (summary?: string): Promise<void> => {
      if (!closePromise) {
        releaseKernelLog?.();
        releaseKernelLog = undefined;

        if (this.activeLaunchLog === launchLog) {
          this.activeLaunchLog = undefined;
        }

        closePromise = launchLog ? launchLog.close(summary) : Promise.resolve();
      }

      await closePromise;
    };

    if (watchWindow) {
      hideWindowTimer = setTimeout(() => {
        visibleWindow = false;
        this.app.getHost().minimize();
      }, GAME_HIDE_WINDOW_DELAY);
    }

    try {
      if (fps) {
        // Автоустановка последней версии MangoHud идёт через Network с
        // поддержкой прокси; без установленного оверлея игра не стартует.
        logLine('[ProteWine] Preparing MangoHud overlay.');
        await this.app.getMangoHud().ensureInstalled();
      }

      await this.monitor.save();
      this.app.getPlugins().setConfig(config);
      logLine('[ProteWine] Launch preparation complete.');
    } catch (error: unknown) {
      // Подготовка запуска сорвалась до появления процесса: снимаем
      // runningGame, иначе UI навсегда считает игру запущенной.
      const message: string = Utils.formatError(error);
      logLine(`[ProteWine] Launch preparation failed: ${message}`);
      this.runningGame = undefined;
      this.fpsRun = false;

      if (undefined !== hideWindowTimer) {
        clearTimeout(hideWindowTimer);
      }

      await this.restoreMonitor('monitor restore failed', logLine);
      await closeLog();

      throw error;
    }

    const timer: Timer = new Timer();
    timer.setCallback(config.appendTime);
    timer.start();

    if (this.launchCanceled) {
      return await this.cancelLaunch(timer, hideWindowTimer, closeLog, logLine);
    }

    const windowBaseline: number[] = watchWindow ? await this.captureWindowBaseline(logLine) : [];

    // Baseline — тоже асинхронная операция: Esc мог прийти, пока её читали.
    if (this.launchCanceled) {
      return await this.cancelLaunch(timer, hideWindowTimer, closeLog, logLine);
    }

    // winedevice.exe наследует окружение wineserver при старте: если сервер
    // уже был запущен без SDL_GAMECONTROLLERCONFIG_FILE, новый env не дойдёт
    // до WineBus SDL. Перед игрой с активными раскладками поднимаем сервер
    // заново, чтобы кастомные раскладки загрузились.
    if (this.app.getGamepads().hasActiveMappings()) {
      logLine('[ProteWine] Restarting wineserver for gamepad mappings.');

      try {
        await this.app.getKernels().getKernel().stopWineserver();
      } catch (error: unknown) {
        console.warn('[ProteWine] gamepad wineserver restart failed:', Utils.formatError(error));
        logLine(`[ProteWine] gamepad wineserver restart failed: ${Utils.formatError(error)}`);
      }
    }

    if (this.launchCanceled) {
      return await this.cancelLaunch(timer, hideWindowTimer, closeLog, logLine);
    }

    let process: WatchProcess;

    releaseKernelLog = this.captureKernelLaunchLog(launchLog);

    try {
      process = await this.tasks.kernel(config.getCmd(), operation);
    } catch (error: unknown) {
      // Запуск сорвался до появления процесса: нельзя оставлять runningGame,
      // иначе UI навсегда считает игру запущенной, а таймер продолжает
      // накручивать время. Таймер скрытия окна тоже снимаем.
      logLine(`[ProteWine] Kernel launch failed: ${Utils.formatError(error)}`);
      timer.stop();
      this.runningGame = undefined;
      this.fpsRun = false;

      if (undefined !== hideWindowTimer) {
        clearTimeout(hideWindowTimer);
      }

      await this.restoreMonitor('monitor restore failed', logLine);
      await closeLog();

      throw error;
    }

    if (this.launchCanceled) {
      logLine('[ProteWine] Launch canceled after process start.');
      await this.stopWineSession(logLine);
      await process.kill();
      return await this.cancelLaunch(timer, hideWindowTimer, closeLog, logLine);
    }

    this.runningGame.process = process;

    if (watchWindow) {
      const executable: string = this.fs.basename(config.getGamePath());

      this.watchForGameWindow(process.getPID(), executable, windowBaseline, (): void => {
        if (!visibleWindow) {
          return;
        }

        visibleWindow = false;

        if (undefined !== hideWindowTimer) {
          clearTimeout(hideWindowTimer);
          hideWindowTimer = undefined;
        }

        this.app.getHost().minimize();
      }, logLine);
    }

    process.wait().then(async () => {
      this.stopWindowWatch();
      timer.stop();
      this.runningGame = undefined;
      this.fpsRun = false;

      const exitCode: number | null = process.getExitCode();
      logLine(`[ProteWine] Process exited with code ${exitCode ?? 'unknown'}.`);

      // `EXIT` обязателен даже при сбое восстановления монитора: иначе попап
      // остаётся открытым, а окно не возвращается из minimize.
      await this.restoreMonitor('monitor restore failed', logLine);
      await closeLog('[ProteWine] Launch finished.');

      this.fireEvent(GamesEvent.EXIT);

      if (!headless) {
        if (undefined !== hideWindowTimer) {
          clearTimeout(hideWindowTimer);
        }

        if (!visibleWindow) {
          this.app.getHost().activate();
          visibleWindow = true;
        }
      }
    });

    return true;
  }

  public async debugById(id: string | number): Promise<boolean> {
    return await this.runById(id, KernelOperation.INSTALL);
  }

  /**
   * Следующая игра должна заново применить WineBus-строки геймпадов. Нужен
   * после переключения ProteWine Input: если в этот момент запущена игра,
   * `applyExtraRegistry` пропускает запись реестра, и одноразовый флаг
   * `gamepadRegistryCleaned` иначе не дал бы применить новые строки.
   */
  public resetGamepadRegistry(): void {
    this.gamepadRegistryCleaned = false;
  }

  /** Перегенерировать steam.sh с актуальным env геймпадов после смены mapping. */
  public async updateSteamScripts(): Promise<void> {
    for (const config of this.configs || []) {
      try {
        await config.updateSteam();
      } catch (error: unknown) {
        console.warn('[ProteWine] steam script update failed:', Utils.formatError(error));
      }
    }
  }

  public getRunningGame(): Config | undefined {
    return this.runningGame?.config;
  }

  /** PID текущего запущенного процесса игры (для захвата окна Play & Stream). */
  public getRunningPid(): number | undefined {
    return this.runningGame?.process?.getPID();
  }

  /** Идёт ли текущий запуск в режиме `Play & FPS`. */
  public isFpsRun(): boolean {
    return this.fpsRun;
  }

  public async kill(): Promise<void> {
    const runningGame: {config: Config, process: WatchProcess} | undefined = this.runningGame;

    this.runningGame = undefined;
    this.fpsRun = false;
    this.stopWindowWatch();

    if (!runningGame) {
      return;
    }

    const activeLog: GameLaunchLog | undefined = this.activeLaunchLog;

    if (runningGame.process) {
      // Сначала `wineserver -k` (prefix), затем дерево shell → bwrap →
      // pv-adverb. `killTree` убивает всё дерево wine/proton: группы процессов
      // `pv-adverb` и игры живут в отдельных сессиях и не входят в группу шелла.
      activeLog?.append('[ProteWine] Kill requested.');
      await this.stopWineSession((line: string): void => activeLog?.append(line));
      await runningGame.process.kill();
      return;
    }

    activeLog?.append('[ProteWine] Launch canceled before process start.');
    // Процесс ещё не создан: `runById` увидит флаг и не оставит игру работать.
    this.launchCanceled = true;
  }

  public async create(data: ConfigType['game']): Promise<void> {
    const createAt: number = new Date().getTime();
    const configsGamesDir: string = await this.appFolders.getConfigsGamesDir();
    let fileName: string = `${configsGamesDir}/${data.name}/link.json`;

    if (await this.fs.exists(fileName)) {
      fileName = `${configsGamesDir}/${data.name}-${createAt}/link.json`;
    }

    const config: Config = new Config(fileName, this.appFolders, this.fs, this.settings, this.app);
    await config.init();

    config.set('createAt', createAt);
    config.set('game.sort', 500);
    config.set('game.name', data.name);
    config.set('game.arguments', data.arguments);
    await config.setPath(data.path);
    await config.setWorkDir(data.workDir || '');

    await config.save();

    this.configs = undefined;
    await this.load();
  }

  public async getList(): Promise<ConfigType[]> {
    const result: ConfigType[] = [];

    for await (const config of this.configs) {
      const clone: ConfigType = _.cloneDeep(await config.getConfig());

      const icon: Icon = await this.app.createIcon(config);
      clone.menuIcons = await icon.findIcons(true);
      clone.desktopIcons = await icon.findIcons(false);

      const steam: Steam = await this.app.createSteamIcon(config);
      clone.steamIcons = await steam.exist();

      result.push(clone);
    }

    return result;
  }

  public async getById(id: string | number): Promise<Config> {
    id = String(id);
    return this.configs.find((item: Config): boolean => id === item.id);
  }

  public async removeById(id: string | number): Promise<void> {
    const config: Config = await this.getById(id);

    if (config) {
      await config.remove();
    }

    this.configs = undefined;
    await this.load();
  }

  public async updateExeById(id: string | number, path: string): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    await config.setPath(path);
    await config.save();

    this.configs = undefined;
    await this.load();
  }

  public async updateWorkDirById(id: string | number, path: string): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    await config.setWorkDir(path);
    await config.save();

    this.configs = undefined;
    await this.load();
  }

  public async updateArgumentsById(id: string | number, cmd: string): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    await config.setArguments(cmd);
    await config.save();

    this.configs = undefined;
    await this.load();
  }

  public async getEnvById(id: string | number): Promise<GameEnv> {
    const config: Config = await this.getById(id);

    if (!config) {
      return {path: '', value: ''};
    }

    return {path: config.getEnvPath(), value: await config.getEnvText()};
  }

  public async updateEnvById(id: string | number, text: string): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    await config.setEnvText(text);
  }

  public async updateTitleById(id: string | number, cmd: string): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    await config.setTitle(cmd);
    await config.save();

    this.configs = undefined;
    await this.load();
  }

  public async getInfoById(id: string | number): Promise<ConfigType> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    await config.loadSize();

    const clone: ConfigType = _.cloneDeep(await config.getConfig());

    clone.sizeFormatted = Utils.convertBytes(clone.size || 0);
    clone.game.timeFormatted = Time.secondPrint(clone.game.time || 0);

    return clone;
  }

  public async updateImage(image: ImageType, id: string, type: 'poster' | 'icon'): Promise<void> {
    if (!image || !image.url || !type) {
      return;
    }

    const url: string = image.thumb || image.url;
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    /**
     * Постер пишется под новым именем с версией: GPUI кэширует ассеты по
     * пути, и перезапись `poster.png` не обновляла картинку в списке. Иконка
     * остаётся `icon.png`: на этот путь ссылаются `.desktop` и Steam-ярлык.
     */
    const dest: string = 'poster' === type
      ? await config.createPosterPath()
      : `${config.getFolder()}/icon.png`;
    let cache: string;

    if ('file' === image.type) {
      if (!await this.fs.exists(url)) {
        return;
      }

      cache = `${await this.appFolders.getCacheDir()}/${this.fs.basename(url)}`;

      if (await this.fs.exists(cache)) {
        await this.fs.rm(cache);
      }

      await this.fs.cp(url, cache);

      // Выбранный вручную файл тоже может не быть картинкой: без проверки
      // `Resizer.resize()` упал бы уже после удаления старой картинки.
      if (!await Resizer.create(this.fs, cache, cache).isValid()) {
        await this.fs.rm(cache);
        return;
      }
    } else {
      cache = await this.app.getGallery().getLocalPathByUrl(url.split('?')[0]);

      // Галерея уже проверила кэш и перекачала битый файл; пустой путь
      // означает, что скачивание или декодирование не удалось.
      if (!cache) {
        return;
      }
    }

    if ('poster' === type) {
      // `dest` передаётся исключением: очистка не должна удалить только что
      // выделенный версионный путь, даже если выполнится после записи.
      await config.removePoster(dest);
    } else {
      await config.removeIcon();
    }

    await Resizer.create(this.fs, cache, dest).resize(400);
  }

  public async updateConfig(id: string, path: string, value: string | boolean | number): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    config.set(path, value);

    await config.save();
  }

  public async createIconById(id: string, menuOrDesktop: boolean = false): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    const icon: Icon = await this.app.createIcon(config);
    await icon.create(menuOrDesktop);
  }

  public async removeIconsById(id: string, menuOrDesktop: boolean = false): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    const icon: Icon = await this.app.createIcon(config);
    await icon.remove(menuOrDesktop);
  }

  public async createSteamIconById(id: string): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    const steam: Steam = await this.app.createSteamIcon(config);
    await steam.create();
  }

  public async removeSteamIconById(id: string): Promise<void> {
    const config: Config = await this.getById(id);

    if (!config) {
      return;
    }

    const steam: Steam = await this.app.createSteamIcon(config);
    await steam.remove();
  }
}