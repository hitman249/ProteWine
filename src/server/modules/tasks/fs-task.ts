import AbstractTask from './abstract-task';
import type WatchProcess from '../../helpers/watch-process';
import type Command from '../command';
import type Kernels from '../kernels';
import type FileSystem from '../file-system';
import type {Progress} from '../archiver';
import {TaskEvent} from './types.ts';
import {TaskType} from './types';
import type {App} from '../../app';

export default class FileSystemTask extends AbstractTask {
  protected type: TaskType = TaskType.FILE_SYSTEM;
  private finish: boolean = false;

  constructor(command: Command, kernels: Kernels, fs: FileSystem, app: App) {
    super(command, kernels, fs, app);
  }

  private async handler(src: string, dest: string, op: 'cp' | 'mv'): Promise<void> {
    const operation: any = op === 'cp' ? this.fs.cp.bind(this.fs) : this.fs.mv.bind(this.fs);
    const title: string = op === 'cp' ? 'Copy' : 'Move';

    if (!await this.checkDest(src, dest, title)) {
      return;
    }

    if (this.task) {
      if (!this.task.isFinish()) {
        this.task.kill();
      }
    }

    this.finish = false;

    let resolve: (text: string) => void;

    const promise: Promise<void> = new Promise((success: () => void) => (resolve = success));

    this.task = {
      resolve,
      isFinish: (): boolean => this.finish,
      wait: (): Promise<void> => promise,
      kill: (): void => undefined,
    } as unknown as WatchProcess;

    this.fireEvent(TaskEvent.RUN, `${title} "${src}" to "${dest}".`);

    let lastSrc: string;

    operation(src, dest, undefined, (progress: Progress) => {
      if (lastSrc !== progress.path) {
        lastSrc = progress.path;

        if (lastSrc) {
          this.fireEvent(TaskEvent.LOG, `${title} "${lastSrc}".`);
        }
      }

      this.fireEvent(TaskEvent.PROGRESS, progress);
    })
      .then(
        () => {
          this.finish = true;
          this.fireEvent(TaskEvent.EXIT);
        },
        (err: string) => {
          this.finish = true;
          this.fireEvent(TaskEvent.ERROR, err);
          this.fireEvent(TaskEvent.EXIT);
        },
      );
  }

  public async checkDest(src: string, dest: string, title: string): Promise<boolean> {
    if (await this.fs.exists(dest)) {
      this.fireEvent(TaskEvent.RUN, `${title} "${src}" to "${dest}".`);
      this.fireEvent(TaskEvent.LOG, `The folder already exists: "${dest}".`);
      this.fireEvent(TaskEvent.EXIT);

      return false;
    }

    return true;
  }

  public async cp(src: string, dest: string): Promise<void> {
    return this.handler(src, dest, 'cp');
  }

  public async mv(src: string, dest: string): Promise<void> {
    return this.handler(src, dest, 'mv');
  }

  public async ln(src: string, dest: string): Promise<void> {
    this.fireEvent(TaskEvent.RUN, `Create symlink "${src}" to "${dest}".`);

    if (await this.fs.exists(dest)) {
      this.fireEvent(TaskEvent.LOG, `The folder already exists: "${dest}".`);
      this.fireEvent(TaskEvent.EXIT);

      return;
    }

    await this.fs.ln(src, dest);

    if (await this.fs.exists(dest)) {
      this.fireEvent(TaskEvent.LOG, `Created symlink: "${dest}".`);
    } else {
      this.fireEvent(TaskEvent.LOG, `Error creating symlink: "${dest}".`);
    }

    this.fireEvent(TaskEvent.EXIT);
  }
}