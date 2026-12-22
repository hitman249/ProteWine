import Utils from '../helpers/utils';
import {AbstractModule} from './abstract-module';
import FileSystem from './file-system';
import AppFolders from './app-folders';
import System from './system';
import Kernels from './kernels';
import WatchProcess from '../helpers/watch-process';
import Tasks from './tasks';
import {KernelOperation, SessionType} from './kernels/abstract-kernel';

export type IsoData = {
  src: string,
  dest: string,
  basename: string,
};

export enum IsoEvents {
  MOUNT = 'mount',
  UNMOUNT = 'unmount',
  ERROR_UNMOUNT = 'error_unmount',
}

export default class Iso extends AbstractModule {
  private appFolders: AppFolders;
  private fs: FileSystem;
  private system: System;
  private kernels: Kernels;
  private tasks: Tasks;

  private readonly image: string;
  private mounted: boolean = false;
  private folder: string;
  private folderMounted: string;

  constructor(appFolders: AppFolders, fs: FileSystem, system: System, kernels: Kernels, tasks: Tasks, image: string) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.system = system;
    this.kernels = kernels;
    this.tasks = tasks;
    this.image = image;

    this.doUnmount = this.doUnmount.bind(this);
  }

  public async init(): Promise<any> {
    this.folder = (await this.kernels.getKernel().getDosDevicesDir()) + '/d:';
    this.folderMounted = (await this.appFolders.getCacheDir()) + '/iso';
    this.system.registerShutdownFunction(this.shutdown.bind(this));
  }

  /**
   * Быстрый демонтаж образа при выходе из приложения: нативный FUSE-session
   * снимается нативным fuser без fuseiso.
   */
  public async shutdown(): Promise<void> {
    if (await this.fs.exists(this.folder)) {
      await this.fs.rm(this.folder).catch((error: unknown): void => {
        console.error('[ProteWine] iso drive cleanup failed:', Utils.formatError(error));
      });
    }

    await core.iso.unmount(this.folderMounted).catch((error: unknown): void => {
      console.error('[ProteWine] iso shutdown unmount failed:', Utils.formatError(error));
    });

    if (await this.fs.exists(this.folderMounted)) {
      await this.fs.rm(this.folderMounted).catch((error: unknown): void => {
        console.error('[ProteWine] iso shutdown cleanup failed:', Utils.formatError(error));
      });
    }

    this.mounted = false;
  }

  private async doUnmount(): Promise<void> {
    let start: boolean = false;

    if (this.isMounted()) {
      start = true;
    }

    await this.unmount();

    if (start) {
      if (this.isMounted()) {
        this.fireEvent(IsoEvents.ERROR_UNMOUNT, {
          src: this.image,
          dest: this.folderMounted,
          basename: this.fs.basename(this.image),
        });
      } else {
        this.fireEvent(IsoEvents.UNMOUNT, {
          src: this.image,
          dest: this.folderMounted,
          basename: this.fs.basename(this.image),
        });
      }
    }
  }

  public isMounted(): boolean {
    return this.mounted;
  }

  public async mount(): Promise<void> {
    if (!(await this.fs.exists(this.image)) || this.isMounted()) {
      return Promise.resolve();
    }

    await this.unmount();

    if (this.isMounted()) {
      return;
    }

    if ((await this.fs.exists(this.image)) && !(await this.fs.exists(this.folderMounted))) {
      await this.fs.mkdir(this.folderMounted);
    }

    await this.tasks.wait();

    const process: WatchProcess = await this.tasks.kernel(
      'reg add "HKEY_LOCAL_MACHINE\\Software\\Wine\\Drives" /v d: /d cdrom /f',
      KernelOperation.INSTALL,
      SessionType.RUN_IN_PREFIX,
    );

    await process.wait();

    this.mounted = true;

    try {
      await core.iso.mount(this.image, this.folderMounted);
      await this.fs.lnOfRoot(this.folderMounted, this.folder);
    } catch (error: unknown) {
      this.mounted = false;

      await core.iso.unmount(this.folderMounted).catch((unmountError: unknown): void => {
        console.error('[ProteWine] iso rollback unmount failed:', Utils.formatError(unmountError));
      });

      throw error;
    }

    this.fireEvent(IsoEvents.MOUNT, {
      src: this.image,
      dest: this.folderMounted,
      basename: this.fs.basename(this.image),
    });
  }

  public async unmount(): Promise<void> {
    if (await this.fs.exists(this.folder)) {
      await this.fs.rm(this.folder);
    }

    await this.tasks.wait();

    const process: WatchProcess = await this.tasks.kernel(
      'reg delete "HKEY_LOCAL_MACHINE\\Software\\Wine\\Drives" /v d: /f',
      KernelOperation.INSTALL,
      SessionType.RUN_IN_PREFIX,
    );

    await process.wait();

    await core.iso.unmount(this.folderMounted).catch((error: unknown): void => {
      console.error('[ProteWine] iso unmount failed:', Utils.formatError(error));
    });

    if (await this.fs.exists(this.folderMounted)) {
      await this.fs.rm(this.folderMounted).catch((error: unknown): void => {
        console.error('[ProteWine] iso mountpoint cleanup failed:', Utils.formatError(error));
      });
    }

    this.mounted = false;
  }

  public async size(): Promise<number> {
    if (this.isMounted()) {
      return this.fs.size(this.image);
    }

    return this.fs.size(this.folderMounted);
  }

  public getFolder(): string {
    return this.folder;
  }

  public async getFolderInPrefix(): Promise<string> {
    return (await this.kernels.getKernel().getCacheDir()) + '/iso';
  }

  public getFolderMounted(): string {
    return this.folderMounted;
  }

  public getImageFile(): string {
    return this.image;
  }
}
