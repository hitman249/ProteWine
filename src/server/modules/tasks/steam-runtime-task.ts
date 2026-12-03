import AbstractTask from './abstract-task';
import type WatchProcess from '../../helpers/watch-process';
import type Command from '../command';
import type Kernels from '../kernels';
import type FileSystem from '../file-system';
import type {App} from '../../app';
import type {Progress} from '../archiver';
import Container, {ContainerEvent} from '../container';
import {TaskEvent} from './types.ts';
import {TaskType} from './types';
import Utils from '../../helpers/utils';

/**
 * Установка Steam Linux Runtime как задание. Прогресс приходит от `Container`
 * (`download` с байтами, затем `extract`) и попадает в `PopupExecuting`
 * тем же путём, что прогресс скачивания Wine/Proton из `RepositoriesTask`.
 */
export default class SteamRuntimeTask extends AbstractTask {
  protected type: TaskType = TaskType.STEAM_RUNTIME;
  private finish: boolean = false;
  private container: Container;

  constructor(command: Command, kernels: Kernels, fs: FileSystem, app: App) {
    super(command, kernels, fs, app);

    this.onRun = this.onRun.bind(this);
    this.onLog = this.onLog.bind(this);
    this.onProgress = this.onProgress.bind(this);
    this.onError = this.onError.bind(this);
    this.onExit = this.onExit.bind(this);
  }

  public async install(): Promise<WatchProcess> {
    this.unbindEvents();
    this.container = this.app.getKernels().getKernel().getContainer();
    this.bindEvents();

    this.finish = false;

    let resolve: (text: string) => void;

    const promise: Promise<void> = new Promise((success: () => void): void => {
      resolve = success;
    });

    this.task = {
      resolve,
      isFinish: (): boolean => this.finish,
      wait: (): Promise<void> => promise,
      kill: (): void => undefined,
    } as unknown as WatchProcess;

    // Скачивание не привязано к процессу, поэтому `kill()` задания — no-op.
    // `installRuntime()` сам отправляет `EXIT` в любом исходе; `.catch` здесь
    // закрывает только непредвиденный сбой между событиями.
    this.container.installRuntime().catch((error: unknown): void => {
      this.fireEvent(TaskEvent.ERROR, Utils.formatError(error));
      this.onExit();
    });

    return this.task;
  }

  private unbindEvents(): void {
    if (!this.container) {
      return;
    }

    this.container.off(ContainerEvent.RUN, this.onRun);
    this.container.off(ContainerEvent.LOG, this.onLog);
    this.container.off(ContainerEvent.PROGRESS, this.onProgress);
    this.container.off(ContainerEvent.ERROR, this.onError);
    this.container.off(ContainerEvent.EXIT, this.onExit);
  }

  private bindEvents(): void {
    this.unbindEvents();

    if (!this.container) {
      return;
    }

    this.container.on(ContainerEvent.RUN, this.onRun);
    this.container.on(ContainerEvent.LOG, this.onLog);
    this.container.on(ContainerEvent.PROGRESS, this.onProgress);
    this.container.on(ContainerEvent.ERROR, this.onError);
    this.container.on(ContainerEvent.EXIT, this.onExit);
  }

  private onRun(event: ContainerEvent.RUN, cmd: string): void {
    this.fireEvent(TaskEvent.RUN, cmd);
  }

  private onLog(event: ContainerEvent.LOG, line: string): void {
    this.fireEvent(TaskEvent.LOG, line);
  }

  private onProgress(event: ContainerEvent.PROGRESS, progress: Progress): void {
    this.fireEvent(TaskEvent.PROGRESS, progress);
  }

  private onError(event: ContainerEvent.ERROR, error: string): void {
    this.fireEvent(TaskEvent.ERROR, error);
  }

  private onExit(): void {
    // `EXIT` может прийти от `Container` и от страховочного `.catch`.
    if (this.finish) {
      return;
    }

    this.finish = true;
    this.task.resolve('');
    this.fireEvent(TaskEvent.EXIT);
  }
}
