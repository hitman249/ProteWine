import SteamRuntime from './steam-runtime';
import {AbstractModule} from '../abstract-module';
import Utils from '../../helpers/utils';
import type AppFolders from '../app-folders';
import type FileSystem from '../file-system';
import type System from '../system';
import type Command from '../command';
import type Network from '../network';
import type WatchProcess from '../../helpers/watch-process';
import type {Progress} from '../archiver';

/** События установки контейнера: их переносит `SteamRuntimeTask`. */
export enum ContainerEvent {
  RUN = 'container:run',
  LOG = 'container:log',
  PROGRESS = 'container:progress',
  ERROR = 'container:error',
  EXIT = 'container:exit',
}

export default class Container extends AbstractModule {
  private runtime: SteamRuntime;

  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly system: System;
  private readonly command: Command;
  private readonly network: Network;

  constructor(appFolders: AppFolders, fs: FileSystem, system: System, command: Command, network: Network) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.system = system;
    this.command = command;
    this.network = network;
  }

  /**
   * Каталог `wine/` появляется при инициализации приложения позже создания
   * kernel, поэтому runtime разрешается лениво: `init()` только создаёт объект,
   * а `getCmd()`/`isAvailable()` перечитывают `toolmanifest.vdf` и ищут контейнер.
   */
  public async init(): Promise<any> {
    const runtime: SteamRuntime = await this.getRuntime();
    await runtime.init();
  }

  private async getRuntime(): Promise<SteamRuntime> {
    if (!this.runtime) {
      this.runtime = new SteamRuntime(this.appFolders, this.fs, this.system, this.command, this.network);
    }

    return this.runtime;
  }

  public async isAvailable(): Promise<boolean> {
    const runtime: SteamRuntime = await this.getRuntime();
    await runtime.resolve();

    return await runtime.exists();
  }

  /** Нужен ли контейнер активному kernel (Proton с `require_tool_appid`). */
  public async isRequired(): Promise<boolean> {
    const runtime: SteamRuntime = await this.getRuntime();
    return await runtime.isRequired();
  }

  /**
   * Установка контейнера как задание: `RUN`/`PROGRESS`/`EXIT` идут в попап,
   * поэтому скачивание видно так же, как скачивание Wine/Proton. `EXIT`
   * отправляется всегда, в том числе когда runtime не требуется или уже есть.
   */
  public async installRuntime(): Promise<boolean> {
    const runtime: SteamRuntime = await this.getRuntime();

    try {
      await runtime.resolve();

      if (!await runtime.isRequired() || await runtime.exists()) {
        return true;
      }

      const suite: string = String(await runtime.getSuite() ?? 'unknown');
      this.fireEvent(ContainerEvent.RUN, `Install Steam runtime ${suite}.`);

      const installed: boolean = await runtime.install((progress: Progress): void => {
        this.fireEvent(ContainerEvent.PROGRESS, progress);
      });

      if (!installed) {
        this.fireEvent(ContainerEvent.ERROR, `Steam runtime ${suite} installation failed.`);
        return false;
      }

      this.fireEvent(ContainerEvent.LOG, `Steam runtime ${suite} is ready: ${await runtime.getPath() ?? ''}`);
      return true;
    } catch (error: unknown) {
      this.fireEvent(ContainerEvent.ERROR, Utils.formatError(error));
      return false;
    } finally {
      this.fireEvent(ContainerEvent.EXIT);
    }
  }

  public async getCmd(cmd: string): Promise<string> {
    const runtime: SteamRuntime = await this.getRuntime();

    if (!await runtime.isRequired()) {
      return cmd;
    }

    return await runtime.getCmd(cmd);
  }

  public async run(cmd: string = ''): Promise<WatchProcess> {
    return this.command.watch(cmd);
  }
}
