import {AbstractModule} from '../abstract-module';
import type Command from '../command';
import type Kernels from '../kernels';
import type FileSystem from '../file-system';
import type WatchProcess from '../../helpers/watch-process';
import type {Progress} from '../archiver';
import type {EnvType} from '../kernels/environment';
import {KernelOperation, SessionType} from '../kernels/abstract-kernel';
import {App} from '../../app';
import KernelTask from './kernel-task';
import ArchiverTask from './archiver-task';
import WatchProcessTask from './watch-process-task';
import {TaskEvent} from './types.ts';
import Utils from '../../helpers/utils.ts';
import {TaskType, BusModule, LayersEvent, BodyBus, type TaskRunEvent, type TaskLogEvent, type TaskErrorEvent, type TaskProgressEvent, type TaskExitEvent} from './types.ts';
import CallbackTask from './callback-task';
import FileSystemTask from './fs-task';
import RepositoriesTask from './repositories-task';
import SteamRuntimeTask from './steam-runtime-task';
import PluginsTask from './plugins-task';
import UpdatesTask from './updates-task';
import LayersTask from './layers-task';
import type Layers from '../layers';
import type {LayerSaveOptions} from '../layers';

/**
 * Признаки запуска ядра. `autoLayer` помечает пользовательский запуск
 * Windows-программы (установщик, winetricks, winecfg, gamepad): при включённой
 * настройке Auto Layers такой запуск оборачивается парой снапшотов.
 */
export type KernelRunOptions = {
  autoLayer?: boolean,
  /** Заголовок будущего автослоя (для Winetricks — имя устанавливаемого пакета). */
  layerTitle?: string,
};

export default class Tasks extends AbstractModule {
  private readonly command: Command;
  private readonly kernels: Kernels;
  private readonly fs: FileSystem;
  private readonly app: App;

  /**
   * Цепочки автослоёв выполняются строго одна за другой: второй установщик
   * не должен перетереть `snapshot/before` первого, пока тот собирает слой.
   */
  private autoLayersQueue: Promise<unknown> = Promise.resolve();

  private current: KernelTask | ArchiverTask | WatchProcessTask | CallbackTask | FileSystemTask | RepositoriesTask | SteamRuntimeTask | PluginsTask | UpdatesTask | LayersTask;

  constructor(command: Command, kernels: Kernels, fs: FileSystem, app: App) {
    super();

    this.command = command;
    this.kernels = kernels;
    this.fs = fs;
    this.app = app;

    this.onRun = this.onRun.bind(this);
    this.onLog = this.onLog.bind(this);
    this.onError = this.onError.bind(this);
    this.onProgress = this.onProgress.bind(this);
    this.onExit = this.onExit.bind(this);
  }

  public async init(): Promise<any> {
  }

  private getTask(): WatchProcess {
    return this.current?.getTask();
  }

  public getType(): TaskType {
    return this.current?.getType();
  }

  public isFinish(): boolean {
    return Boolean(this.current?.isFinish());
  }

  private unbindEvents(): void {
    if (!this.current) {
      return;
    }

    this.current.off(TaskEvent.RUN, this.onRun);
    this.current.off(TaskEvent.LOG, this.onLog);
    this.current.off(TaskEvent.ERROR, this.onError);
    this.current.off(TaskEvent.PROGRESS, this.onProgress);
    this.current.off(TaskEvent.EXIT, this.onExit);
  }

  private bindEvents(): void {
    this.unbindEvents();

    if (!this.current) {
      return;
    }

    this.current.on(TaskEvent.RUN, this.onRun);
    this.current.on(TaskEvent.LOG, this.onLog);
    this.current.on(TaskEvent.ERROR, this.onError);
    this.current.on(TaskEvent.PROGRESS, this.onProgress);
    this.current.on(TaskEvent.EXIT, this.onExit);
  }

  public sendBus(body: BodyBus): void {
    this.fireEvent(TaskEvent.BUS, Object.assign({}, body, {date: Utils.getFormattedDate()}));
  }

  public sendProgress(progress: Progress): void {
    this.fireEvent(TaskEvent.PROGRESS, {
      progress,
      type: this.getType(),
      date: Utils.getFormattedDate(),
    } as TaskProgressEvent);
  }

  private onRun(event: TaskEvent.RUN, cmd: string): void {
    this.fireEvent(TaskEvent.RUN, {
      cmd,
      type: this.getType(),
      date: Utils.getFormattedDate(),
    } as TaskRunEvent);
  }

  private onLog(event: TaskEvent.LOG, line: string): void {
    this.fireEvent(TaskEvent.LOG, {
      line,
      type: this.getType(),
      date: Utils.getFormattedDate(),
    } as TaskLogEvent);
  }

  private onError(event: TaskEvent.ERROR, error: string): void {
    this.fireEvent(TaskEvent.ERROR, {
      error,
      type: this.getType(),
      date: Utils.getFormattedDate(),
    } as TaskErrorEvent);
  }

  private onProgress(event: TaskEvent.PROGRESS, progress: Progress): void {
    this.fireEvent(TaskEvent.PROGRESS, {
      progress,
      type: this.getType(),
      date: Utils.getFormattedDate(),
    } as TaskProgressEvent);
  }

  private onExit(): void {
    this.fireEvent(TaskEvent.EXIT, {
      type: this.getType(),
      date: Utils.getFormattedDate(),
    } as TaskExitEvent);
  }

  private before(): void {
    this.kill();
    this.unbindEvents();
  }

  private after(): void {
    this.bindEvents();
  }

  public kill(): void {
    if (this.current) {
      const task: WatchProcess = this.current.getTask();

      if (task && !task.isFinish()) {
        task.kill();
      }
    }
  }

  public async wait(): Promise<void> {
    if (this.isFinish()) {
      return;
    }

    if (this.current) {
      const task: WatchProcess = this.current.getTask();

      if (task) {
        return task.wait();
      }
    }
  }

  public async kernel(
    cmd: string,
    operation: KernelOperation,
    session: SessionType = SessionType.RUN,
    env: EnvType = {},
    options: KernelRunOptions = {},
  ): Promise<WatchProcess> {
    if (!options.autoLayer) {
      return await this.runKernel(cmd, operation, session, env);
    }

    return await this.enqueueAutoLayer((): Promise<WatchProcess> => {
      return this.runKernelWithAutoLayer(cmd, operation, session, env, options);
    });
  }

  /**
   * Очередь автослоёв даже после ошибки: отклонённая цепочка не блокирует
   * следующий запуск. Одна очередь на установщики и установку плагинов, потому
   * что оба вида работ снимают и собирают одни и те же `snapshot`-каталоги.
   */
  private async enqueueAutoLayer(execute: () => Promise<WatchProcess>): Promise<WatchProcess> {
    const result: Promise<WatchProcess> = this.autoLayersQueue.then(execute, execute);

    this.autoLayersQueue = result.then((): void => undefined, (): void => undefined);

    return await result;
  }

  private async runKernel(
    cmd: string,
    operation: KernelOperation,
    session: SessionType,
    env: EnvType,
  ): Promise<WatchProcess> {
    const task: KernelTask = await this.startKernelTask();
    return await task.run(cmd, operation, session, env);
  }

  /**
   * Цепочка автослоя: снапшот `before` → запуск Windows-программы → снапшот
   * `after` → сохранение слоя только при обнаруженных изменениях.
   *
   * Сбой снапшота не отменяет запрошенный запуск: без слоя установщик всё
   * равно выполняется. Ручная сессия Layers уже активна — автослой пропускается,
   * чтобы не перетереть её `before` и не создать второй временный слой.
   */
  private async runKernelWithAutoLayer(
    cmd: string,
    operation: KernelOperation,
    session: SessionType,
    env: EnvType,
    options: KernelRunOptions = {},
  ): Promise<WatchProcess> {
    const settings = this.app.getSettings();
    const layers = this.app.getLayers();
    const kernel = this.kernels.getKernel();

    if (!settings.isAutoLayers() || !await this.fs.exists(await kernel.getPrefixDir())) {
      return await this.runKernel(cmd, operation, session, env);
    }

    if (await layers.isProcessed()) {
      console.warn('[ProteWine] Auto Layers skipped: a layer session is already active.');
      return await this.runKernel(cmd, operation, session, env);
    }

    const beforeTask: LayersTask = await this.startLayerTask();
    const beforeProcess: WatchProcess = await beforeTask.create();

    await beforeProcess.wait();

    if (beforeTask.getError()) {
      console.warn('[ProteWine] Auto Layers skipped: the before snapshot failed.');
      await this.cancelAutoLayerSession(layers);
      return await this.runKernel(cmd, operation, session, env);
    }

    const kernelTask: KernelTask = await this.startKernelTask();
    let process: WatchProcess;

    try {
      process = await kernelTask.run(cmd, operation, session, env);
    } catch (error: unknown) {
      // Процесс не создался: временный слой и снапшоты не должны остаться.
      await this.cancelAutoLayerSession(layers);
      throw error;
    }

    await process.wait();

    /**
     * Пока установщик работал, другое задание могло вытеснить его через
     * `Tasks.before()`. Завершать чужую сессию нельзя: `startLayerTask()` убил
     * бы активное задание, а слой собрался бы из чужого состояния prefix.
     */
    if (this.current !== kernelTask) {
      await this.cancelAutoLayerSession(layers);
      return process;
    }

    // Один запуск Winetricks ставит один пакет, поэтому имя пакета и есть
    // заголовок будущего слоя (например, `dinput`). Явный `layerTitle`
    // приоритетнее, команда — запасной источник для Winetricks.
    const layerTitle: string = (options.layerTitle ?? (KernelOperation.WINETRICKS === operation ? cmd : '')).trim();
    const layerOptions: LayerSaveOptions = layerTitle ? {dropEmpty: true, title: layerTitle} : {dropEmpty: true};
    const afterTask: LayersTask = await this.startLayerTask();
    const afterProcess: WatchProcess = await afterTask.makeLayer(layerOptions);

    await afterProcess.wait();

    if (afterTask.getError()) {
      // Незавершённая сборка слоя не должна оставить временный слой в Layers.
      await this.cancelAutoLayerSession(layers);
    } else {
      // Список Layers изменился: меню сбрасывает кэш `LAYERS_LIST` и
      // пересчитывает счётчик, иначе новый слой не виден до перезагрузки.
      this.sendBus({module: BusModule.LAYERS, event: LayersEvent.CHANGED, value: undefined});
    }

    return process;
  }

  /** Очистка незавершённой автосессии не должна маскировать исходную ошибку. */
  private async cancelAutoLayerSession(layers: Layers): Promise<void> {
    try {
      await layers.cancel();
    } catch (error: unknown) {
      console.error('[ProteWine] auto layer cleanup failed:', error);
    }
  }

  private async startKernelTask(): Promise<KernelTask> {
    this.before();

    const task: KernelTask = new KernelTask(this.command, this.kernels, this.fs, this.app);
    this.current = task;

    this.after();

    return task;
  }

  private async startPluginsTask(): Promise<PluginsTask> {
    this.before();

    const task: PluginsTask = new PluginsTask(this.command, this.kernels, this.fs, this.app);
    this.current = task;

    this.after();

    return task;
  }

  private async startLayerTask(): Promise<LayersTask> {
    this.before();

    const task: LayersTask = new LayersTask(this.command, this.kernels, this.fs, this.app);
    this.current = task;

    this.after();

    return task;
  }

  public async unpack(src: string, dest: string = ''): Promise<WatchProcess> {
    this.before();
    this.current = new ArchiverTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.unpack(src, dest);
  }

  public async watch(callback: () => WatchProcess | Promise<WatchProcess>): Promise<WatchProcess> {
    this.before();
    this.current = new WatchProcessTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.run(callback);
  }

  public async callback(callback: (task: CallbackTask) => Promise<void>): Promise<WatchProcess> {
    this.before();
    this.current = new CallbackTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.run(callback);
  }

  public async cp(src: string, dest: string): Promise<void> {
    this.before();
    this.current = new FileSystemTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.cp(src, dest);
  }

  public async mv(src: string, dest: string): Promise<void> {
    this.before();
    this.current = new FileSystemTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.mv(src, dest);
  }

  public async ln(src: string, dest: string): Promise<void> {
    this.before();
    this.current = new FileSystemTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.ln(src, dest);
  }

  public async installRunner(url: string): Promise<WatchProcess> {
    this.before();
    this.current = new RepositoriesTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.install(url);
  }

  /**
   * Скачивание Steam Linux Runtime до главного меню: задание отдельного типа,
   * чтобы прогресс-бар и журнал работали так же, как у Wine/Proton.
   */
  public async installSteamRuntime(): Promise<WatchProcess> {
    this.before();
    this.current = new SteamRuntimeTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.install();
  }

  /**
   * `codes` — список плагинов для принудительной переустановки из Updates;
   * пустой список — обычная установка всех требуемых модулей. Каждый плагин
   * режется на слой внутри `Plugins.install` (`installModuleWithLayer`),
   * поэтому внешний агрегатный снапшот здесь не создаётся. Очередь нужна
   * только чтобы установка не пересеклась с идущей цепочкой установщика.
   */
  public async installPlugins(registry: string[] = [], codes: string[] = []): Promise<WatchProcess> {
    return await this.enqueueAutoLayer((): Promise<WatchProcess> => {
      return this.runPlugins(registry, codes);
    });
  }

  private async runPlugins(registry: string[], codes: string[]): Promise<WatchProcess> {
    const task: PluginsTask = await this.startPluginsTask();
    return await task.install(registry, codes);
  }

  public async updateSelf(): Promise<WatchProcess> {
    this.before();
    this.current = new UpdatesTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.updateSelf();
  }

  public async layerBefore(): Promise<WatchProcess> {
    const task: LayersTask = await this.startLayerTask();
    return await task.create();
  }

  public async layerAfter(options: LayerSaveOptions = {}): Promise<WatchProcess> {
    const task: LayersTask = await this.startLayerTask();
    return await task.makeLayer(options);
  }
}