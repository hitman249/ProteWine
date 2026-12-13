import AbstractTask from './abstract-task';
import WatchProcess from '../../helpers/watch-process';
import Utils from '../../helpers/utils';
import type Command from '../command';
import type Kernels from '../kernels';
import type FileSystem from '../file-system';
import type {App} from '../../app';
import {TaskEvent} from './types.ts';
import {TaskType} from './types';
import type {Progress} from '../archiver';
import type Layers from '../layers';
import type {LayerSaveOptions} from '../layers';

export default class LayersTask extends AbstractTask {
  protected type: TaskType = TaskType.LAYERS;
  private layers: Layers;
  private error: string | undefined;

  constructor(command: Command, kernels: Kernels, fs: FileSystem, app: App) {
    super(command, kernels, fs, app);

    this.onRun = this.onRun.bind(this);
    this.onLog = this.onLog.bind(this);
    this.onProgress = this.onProgress.bind(this);
    this.onError = this.onError.bind(this);
  }

  /** Ошибка последней операции (`undefined`, если снапшот/слой создан успешно). */
  public getError(): string | undefined {
    return this.error;
  }

  public async create(): Promise<WatchProcess> {
    return await this.run((): Promise<void> => this.layers.create());
  }

  public async makeLayer(options: LayerSaveOptions = {}): Promise<WatchProcess> {
    return await this.run((): Promise<void> => this.layers.makeLayer(options));
  }

  /**
   * Одна операция Layers как задание. `WatchProcess.fromPromise` связывает
   * задание с настоящим результатом: раньше `layers.create()` запускался без
   * `catch`/`await`, и сбой снапшота оставлял `wait()` висящим навсегда.
   * `EXIT` теперь выпускает задание, а не сам модуль Layers, поэтому ошибка
   * и успех завершают процесс ровно один раз.
   */
  private async run(action: () => Promise<void>): Promise<WatchProcess> {
    this.unbindEvents();
    this.layers = this.app.getLayers();
    this.bindEvents();

    this.error = undefined;

    const promise: Promise<void> = action()
      .catch((error: unknown): void => {
        this.error = Utils.formatError(error);
        console.error('[ProteWine] layer operation failed:', error);
        this.fireEvent(TaskEvent.ERROR, this.error);
      })
      .finally((): void => {
        this.fireEvent(TaskEvent.EXIT);
        this.unbindEvents();
      });

    this.task = WatchProcess.fromPromise(promise);

    return this.task;
  }

  private unbindEvents(): void {
    if (!this.layers) {
      return;
    }

    this.layers.off(TaskEvent.RUN, this.onRun);
    this.layers.off(TaskEvent.LOG, this.onLog);
    this.layers.off(TaskEvent.PROGRESS, this.onProgress);
    this.layers.off(TaskEvent.ERROR, this.onError);
  }

  private bindEvents(): void {
    this.unbindEvents();

    if (!this.layers) {
      return;
    }

    this.layers.on(TaskEvent.RUN, this.onRun);
    this.layers.on(TaskEvent.LOG, this.onLog);
    this.layers.on(TaskEvent.PROGRESS, this.onProgress);
    this.layers.on(TaskEvent.ERROR, this.onError);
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

}
