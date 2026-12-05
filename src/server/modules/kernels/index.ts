import {AbstractModule} from '../abstract-module';
import type AbstractKernel from './abstract-kernel';
import Proton from './proton';
import Wine from './wine';
import System from '../system';
import type FileSystem from '../file-system';
import type Command from '../command';
import type GlobalCache from '../global-cache';
import type AppFolders from '../app-folders';
import type {App} from '../../app';

export type Kernel = Proton | Wine;

/**
 * Wine/Proton, установленный в `wine/`: `name` — вид раннера, `version` —
 * строка из `wine/runner` (уже содержит вид, если его записал репозиторий,
 * например `Proton GE-Proton11-13`).
 */
export type RunnerInfo = {name: string, version: string};

export default class Kernels extends AbstractModule {
  protected system: System;
  protected fs: FileSystem;
  protected command: Command;
  protected cache: GlobalCache;
  protected appFolders: AppFolders;
  protected app: App;

  private kernel: AbstractKernel;

  constructor(system: System, app: App) {
    super();

    this.system = system;
    this.fs = system.fs;
    this.command = system.command;
    this.cache = system.cache;
    this.appFolders = system.appFolders;
    this.app = app;
  }

  public async init(): Promise<any> {
    const path: string = await this.appFolders.getWineDir();

    if (this.kernel) {
      delete this.kernel;
    }

    if (await this.fs.exists(`${path}/proton`)) {
      this.kernel = new Proton(path, this.system, this.app);
    } else {
      this.kernel = new Wine(path, this.system, this.app);
    }

    await this.kernel.init();
  }

  public getKernel(): Kernel {
    return this.kernel as Kernel;
  }

  public async getRunnerInfo(): Promise<RunnerInfo> {
    const kernel: Kernel = this.getKernel();
    const name: string = (kernel instanceof Proton) ? 'Proton' : 'Wine';
    const version: string = ((await kernel.version()) || '').trim();

    // У `wine/runner` вид раннера обычно уже в строке версии; префикс нужен
    // только если пришла голая версия (`9.0`).
    const hasName: boolean = /^(proton|wine)\b/i.test(version);

    return {name, version: (!version || hasName) ? version : `${name} ${version}`};
  }
}