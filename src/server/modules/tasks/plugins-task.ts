import AbstractTask from './abstract-task';
import type WatchProcess from '../../helpers/watch-process';
import type Command from '../command';
import type Kernels from '../kernels';
import type FileSystem from '../file-system';
import type {App} from '../../app';
import {TaskEvent} from './types.ts';
import {TaskType} from './types';
import type {Progress} from '../archiver';
import Plugins from '../plugins';
import Utils from '../../helpers/utils';

export default class PluginsTask extends AbstractTask {
  protected type: TaskType = TaskType.PLUGINS;
  private finish: boolean = false;
  private plugins: Plugins;

  constructor(command: Command, kernels: Kernels, fs: FileSystem, app: App) {
    super(command, kernels, fs, app);

    this.onRun = this.onRun.bind(this);
    this.onLog = this.onLog.bind(this);
    this.onProgress = this.onProgress.bind(this);
    this.onError = this.onError.bind(this);
    this.onExit = this.onExit.bind(this);
  }

  /** `codes` — принудительная переустановка выбранных плагинов из Updates. */
  public async install(registry: string[] = [], codes: string[] = []): Promise<WatchProcess> {
    this.unbindEvents();
    this.plugins = this.app.getPlugins();
    this.bindEvents();

    this.finish = false;

    let resolve: (text: string) => void;
    let reject: (error: Error) => void;

    const promise: Promise<void> = new Promise(
      (success: () => void, fail: (error: Error) => void): void => {
        resolve = success;
        reject = fail;
      },
    );

    const task: WatchProcess = {
      resolve,
      reject,
      isFinish: (): boolean => this.finish,
      wait: (): Promise<void> => promise,
      kill: (): void => undefined,
    } as unknown as WatchProcess;

    this.task = task;

    this.plugins.install(registry, codes)
      .then((): void => {
        this.unbindEvents();
        this.finish = true;
        task.resolve('');
      })
      .catch((error: unknown): void => {
        // Раньше rejection терялся: `.then` без обработчика ошибки оставлял
        // finish=false, и `task.wait()` ждал вечно — prefix «висел» на 85%.
        this.unbindEvents();
        this.finish = true;

        const message: string = Utils.formatError(error);

        this.fireEvent(TaskEvent.ERROR, message);
        this.fireEvent(TaskEvent.EXIT);
        reject(new Error(message));
      });

    return task;
  }

  private unbindEvents(): void {
    if (!this.plugins) {
      return;
    }

    this.plugins.off(TaskEvent.RUN, this.onRun);
    this.plugins.off(TaskEvent.LOG, this.onLog);
    this.plugins.off(TaskEvent.PROGRESS, this.onProgress);
    this.plugins.off(TaskEvent.ERROR, this.onError);
    this.plugins.off(TaskEvent.EXIT, this.onExit);
  }

  private bindEvents(): void {
    this.unbindEvents();

    if (!this.plugins) {
      return;
    }

    this.plugins.on(TaskEvent.RUN, this.onRun);
    this.plugins.on(TaskEvent.LOG, this.onLog);
    this.plugins.on(TaskEvent.PROGRESS, this.onProgress);
    this.plugins.on(TaskEvent.ERROR, this.onError);
    this.plugins.on(TaskEvent.EXIT, this.onExit);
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
}