import Utils from '../helpers/utils';
import FileSystem from './file-system';
import AppFolders from './app-folders';
import Command from './command';
import Update from './update';
import System from './system';
import {AbstractModule} from './abstract-module';
import type {Progress} from './archiver';

export enum MountEvents {
  MOUNT = 'mount',
  MOUNTED = 'mounted',
  UNMOUNTED = 'unmounted',
}

export default class Mount extends AbstractModule {
  private mounted: boolean = false;
  private readonly folder: string;
  private readonly squashfs: string;
  private readonly appFolders: AppFolders;
  private readonly command: Command;
  private readonly fs: FileSystem;
  private readonly update: Update;
  private readonly system: System;

  constructor(appFolders: AppFolders, command: Command, fs: FileSystem, update: Update, system: System, folder: string) {
    super();

    this.appFolders = appFolders;
    this.command = command;
    this.fs = fs;
    this.update = update;
    this.system = system;
    this.folder = folder;
    this.squashfs = `${this.folder}.squashfs`;
  }

  public async init(): Promise<any> {
    this.system.registerShutdownFunction(this.shutdown.bind(this));
  }

  /**
   * Быстрый демонтаж при выходе из приложения. Обычный `unmount()` повторяет
   * `fusermount` до 9 раз с секундной паузой — на выходе это давало заметную
   * задержку. Lazy-unmount (`-uz`) отцепляет точку сразу, даже если открытые
   * файлы ещё держат ФС, поэтому окно закрывается без ожидания соединений.
   */
  public async shutdown(): Promise<void> {
    if (!this.isMounted()) {
      return;
    }

    const mounted: boolean = await this.fs.exists(this.squashfs) && await this.fs.exists(this.folder);

    if (!mounted) {
      this.mounted = false;
      return;
    }

    await this.command.exec('fusermount -uz ' + Utils.quote(this.folder));
    await this.killProcess(false);

    if (await this.fs.exists(this.folder)) {
      await this.fs.rm(this.folder).catch((error: unknown): void => {
        console.error('[ProteWine] mount shutdown cleanup failed:', Utils.formatError(error));
      });
    }

    this.mounted = false;
  }

  public isMounted(): boolean {
    return this.mounted;
  }

  public async mount(): Promise<void> {
    if (!await this.fs.exists(this.squashfs) || this.isMounted()) {
      return;
    }

    return this.unmount().then(async () => {
      if (this.isMounted()) {
        return;
      }

      if (!await this.fs.exists(this.folder)) {
        await this.fs.mkdir(this.folder);
      }

      this.mounted = true;

      return this.squashFuse((value: Progress) => {
        throw new Error(`Mount progress: ${JSON.stringify(value)}`);
      });
    });
  }

  public async unmount(): Promise<void> {
    if (!(await this.fs.exists(this.squashfs)) || !(await this.fs.exists(this.folder))) {
      return;
    }

    let i: number = 0;

    const iterator = async (): Promise<void> => {
      if (i++ >= 9) {
        if (this.isMounted()) {
          await this.killProcess();

          if (await this.fs.exists(this.folder)) {
            try {
              await this.fs.rm(this.folder);
              this.mounted = false;
            } catch (e) {}
          }
        }

        return;
      }

      if (!this.isMounted() || (this.isMounted() && !(await this.fs.exists(this.folder)))) {
        this.mounted = false;
        return;
      }

      if (await this.fs.exists(this.folder)) {
        await this.command.exec('fusermount -u ' + Utils.quote(this.folder));
        await this.fs.rm(this.folder);
      } else {
        this.mounted = false;
        return;
      }

      return Utils.sleep(1000).then(() => iterator());
    };

    return iterator();
  }

  public async squashFuse(progress: (value: Progress) => void): Promise<void> {
    return this.update.downloadSquashFuse(progress).then(async () => {
      const squashfuse: string = await this.appFolders.getSquashFuseFile();
      const image: string = this.squashfs;
      const dir: string = this.folder;

      await this.command.exec(`"${squashfuse}" "${image}" "${dir}"`);
    });
  }

  public async size(): Promise<number> {
    if (this.isMounted()) {
      return await this.fs.size(this.squashfs);
    }

    return await this.fs.size(this.folder);
  }

  public getFolder(): string {
    return this.folder;
  }

  public getSquashfsFile(): string {
    return this.squashfs;
  }

  public async killProcess(wait: boolean = true): Promise<void> {
    const pids: string[] = (await this.command.exec('pidof squashfuse'))
      .split(' ')
      .map((s: string) => s.trim())
      .filter((pid: string) => /^[0-9]+$/.test(pid));

    for await (const value of Utils.natsort(pids, true)) {
      const pid: number = parseInt(value);
      const cmd: string = await this.command.exec(`ps -p ${pid} -o cmd=`);

      if (cmd.includes(this.getSquashfsFile())) {
        try {
          await core.process.killTree(pid);
        } catch (error) {
          // Процесс мог уже завершиться между pidof и kill.
        }
      }
    }

    if (wait) {
      await Utils.sleep(1000);
    }
  }
}