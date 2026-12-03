import AbstractTask from './abstract-task';
import type WatchProcess from '../../helpers/watch-process';
import type Command from '../command';
import type Kernels from '../kernels';
import type FileSystem from '../file-system';
import type {App} from '../../app';
import {TaskEvent} from './types.ts';
import {TaskType} from './types';
import type {Progress} from '../archiver';
import type Update from '../update';

export default class UpdatesTask extends AbstractTask {
  protected type: TaskType = TaskType.UPDATES;
  private finish: boolean = false;
  private update: Update;

  constructor(command: Command, kernels: Kernels, fs: FileSystem, app: App) {
    super(command, kernels, fs, app);

    this.onRun = this.onRun.bind(this);
    this.onLog = this.onLog.bind(this);
    this.onProgress = this.onProgress.bind(this);
    this.onError = this.onError.bind(this);
    this.onExit = this.onExit.bind(this);
  }

  public async updateSelf(): Promise<WatchProcess> {
    this.unbindEvents();
    this.update = this.app.getUpdate();
    this.bindEvents();

    this.update.updateSelf().then(() => {
      this.onExit();
      this.unbindEvents();
    });

    let resolve: (text: string) => void;

    const promise: Promise<void> = new Promise((success: () => void) => (resolve = success));

    this.task = {
      resolve,
      isFinish: (): boolean => this.finish,
      wait: (): Promise<void> => promise,
      kill: (): void => undefined,
    } as unknown as WatchProcess;

    return this.task;
  }

  private unbindEvents(): void {
    if (!this.update) {
      return;
    }

    this.update.off(TaskEvent.RUN, this.onRun);
    this.update.off(TaskEvent.LOG, this.onLog);
    this.update.off(TaskEvent.PROGRESS, this.onProgress);
    this.update.off(TaskEvent.ERROR, this.onError);
    this.update.off(TaskEvent.EXIT, this.onExit);
  }

  private bindEvents(): void {
    this.unbindEvents();

    if (!this.update) {
      return;
    }

    this.update.on(TaskEvent.RUN, this.onRun);
    this.update.on(TaskEvent.LOG, this.onLog);
    this.update.on(TaskEvent.PROGRESS, this.onProgress);
    this.update.on(TaskEvent.ERROR, this.onError);
    this.update.on(TaskEvent.EXIT, this.onExit);
  }

  private onRun(event: TaskEvent.RUN, cmd: string): void {
    this.finish = false;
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
    this.finish = true;
    this.task.resolve('');
    this.fireEvent(TaskEvent.EXIT);
  }
}