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
import {TaskType, BodyBus, type TaskRunEvent, type TaskLogEvent, type TaskErrorEvent, type TaskProgressEvent, type TaskExitEvent} from './types.ts';
import CallbackTask from './callback-task';
import FileSystemTask from './fs-task';
import RepositoriesTask from './repositories-task';
import SteamRuntimeTask from './steam-runtime-task';
import PluginsTask from './plugins-task';
import UpdatesTask from './updates-task';
import LayersTask from './layers-task';

export default class Tasks extends AbstractModule {
  private readonly command: Command;
  private readonly kernels: Kernels;
  private readonly fs: FileSystem;
  private readonly app: App;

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
  ): Promise<WatchProcess> {
    this.before();
    this.current = new KernelTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.run(cmd, operation, session, env);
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
   * `codes` — список плагинов для принудительной переустановки из Updates.
   * Пустой список — обычная установка всех требуемых модулей.
   */
  public async installPlugins(registry: string[] = [], codes: string[] = []): Promise<WatchProcess> {
    this.before();
    this.current = new PluginsTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.install(registry, codes);
  }

  public async updateSelf(): Promise<WatchProcess> {
    this.before();
    this.current = new UpdatesTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.updateSelf();
  }

  public async layerBefore(): Promise<WatchProcess> {
    this.before();
    this.current = new LayersTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.create();
  }

  public async layerAfter(): Promise<WatchProcess> {
    this.before();
    this.current = new LayersTask(this.command, this.kernels, this.fs, this.app);
    this.after();

    return this.current.makeLayer();
  }
}