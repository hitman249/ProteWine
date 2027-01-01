import _ from 'lodash';
import type System from '../system';
import type FileSystem from '../file-system';
import type Command from '../command';
import type GlobalCache from '../global-cache';
import type AppFolders from '../app-folders';
import WatchProcess, {WatchProcessEvent} from '../../helpers/watch-process';
import EventListener from '../../helpers/event-listener';
import Container from '../container';
import Memory from '../../helpers/memory';
import Utils from '../../helpers/utils';
import type {App} from '../../app';
import type {EnvType} from './environment';

export enum KernelEvent {
  LOG = 'log',
  RUN = 'run',
  EXIT = 'exit',
  ERROR = 'error',
}

export enum KernelOperation {
  RUN = 'run',
  INSTALL = 'install',
  WINETRICKS = 'winetricks',
  CREATE_PREFIX = 'create-prefix',
  LIBRARY = 'regsvr32',
}

export enum FileType {
  EXE = 'exe',
  MSI = 'msi',
  BAT = 'bat',
  CMD = 'cmd',
}

export enum SessionType {
  PROTON = '',
  RUN = 'run',
  RUN_IN_PREFIX = 'runinprefix',
}

export type PathsType = {
  dosDevices: string,
  driveC: string,
  system32: string,
  system64: string,
  logs: string,
  dxvk: string,
  metadata: string,
  cache: string,
  iso: string,
  install: string,
  games: string,
}

/**
 * Дополнительные параметры `getCmd()`. `pluginLaunchFileHost` нужен Steam-скрипту:
 * у каждого ярлыка свой UTF-16 файл с командой, иначе общий файл перезаписал бы
 * аргументы соседних игр.
 */
export type KernelGetCmdOptions = {
  pluginLaunchFileHost?: string,
}

export default abstract class AbstractKernel extends EventListener {
  private readonly memory: Memory = new Memory();
  protected declare kernelVersion: string;

  protected path: string;
  protected system: System;
  protected fs: FileSystem;
  protected command: Command;
  protected cache: GlobalCache;
  protected appFolders: AppFolders;
  protected app: App;
  protected process: WatchProcess;
  protected container: Container;

  protected abstract innerPrefix: string;

  protected paths: PathsType = {
    dosDevices: '/dosdevices',
    driveC: '/drive_c',
    system64: '/drive_c/windows/system32',
    system32: '/drive_c/windows/syswow64',
    logs: '/drive_c/logs',
    dxvk: '/drive_c/dxvk.conf',
    metadata: '/drive_c/metadata',
    cache: '/drive_c/cache',
    iso: '/drive_c/cache/iso',
    install: '/drive_c/cache/install',
    games: '/drive_c/Games',
  };

  constructor(path: string, system: System, app: App) {
    super();

    this.memory
      .setContext(this)
      .declareVariables(
        'kernelVersion',
      );

    this.path = path;
    this.system = system;
    this.fs = system.fs;
    this.command = system.command;
    this.cache = system.cache;
    this.appFolders = system.appFolders;
    this.app = app;

    this.container = new Container(this.appFolders, this.fs, this.system, this.command, this.app.getNetwork());
  }

  public async init(): Promise<any> {
    return this.container.init();
  }

  public getContainer(): Container {
    return this.container;
  }

  protected async commandHandler(cmd: string): Promise<WatchProcess> {
    this.fireEvent(KernelEvent.RUN, cmd);

    this.process = await this.command.watch(cmd);

    this.process.on(WatchProcessEvent.STDERR, (event: WatchProcessEvent.STDERR, line: string) => {
      this.fireEvent(KernelEvent.LOG, line);
    });

    this.process.on(WatchProcessEvent.STDOUT, (event: WatchProcessEvent.STDOUT, line: string) => {
      this.fireEvent(KernelEvent.LOG, line);
    });

    this.process.wait().finally(() => {
      this.fireEvent(KernelEvent.EXIT);
    });

    return this.process;
  }

  /**
   * Переход в Work Dir игры перед командой запуска. `Config.getWorkDir()`
   * возвращает выбранный пользователем каталог, а без него — каталог exe.
   */
  protected async workDirPrefix(session: SessionType): Promise<string> {
    if (SessionType.RUN !== session) {
      return '';
    }

    const config = this.app.getGames().getRunningGame();

    if (!config) {
      return '';
    }

    const workDir: string | undefined = await config.getWorkDir();
    return workDir ? `cd "${workDir}" && ` : '';
  }

  protected envToCmd(cmd: string, env: {[field: string]: string | number} = {}): string {
    const lines: string[] = Object.keys(env).map((field: string): string => `${field}="${env[field]}"`);

    if (lines.length > 0) {
      return `env ${lines.join(' ')} ${cmd}`;
    }

    return cmd;
  }

  public getLauncherByFileType(type?: FileType): string {
    if (!type) {
      return '';
    }

    switch (type) {
      // EXE запускается напрямую: `proton run game.exe` и `wine game.exe`
      // сами ждут окончания процесса, а `start.exe` — консольное приложение,
      // и в Proton создаёт видимое чёрное консольное окно (`conhost.exe` при
      // отсутствии терминала у ProteWine).
      case FileType.EXE:
        return '';
      case FileType.BAT:
      case FileType.CMD:
        return 'cmd /c';
      case FileType.MSI:
        return 'msiexec /i';
      default:
        return '';
    }
  }

  public getLaunchMethod(cmd: string): string {
    let type: FileType;

    const lowerCmd: string = String(cmd).toLowerCase();

    if (lowerCmd.indexOf('.exe') !== -1) {
      type = FileType.EXE;
    } else if (lowerCmd.indexOf('.bat') !== -1) {
      type = FileType.BAT;
    } else if (lowerCmd.indexOf('.cmd') !== -1) {
      type = FileType.CMD;
    } else if (lowerCmd.indexOf('.msi') !== -1) {
      type = FileType.MSI;
    }

    return this.getLauncherByFileType(type);
  }

  public abstract createPrefix(env?: EnvType): Promise<WatchProcess>;

  public async deletePrefix(): Promise<void> {
    const prefixDir: string = await this.appFolders.getPrefixDir();

    if (await this.fs.exists(prefixDir)) {
      await this.fs.rm(prefixDir);
    }
  }

  public abstract kill(): Promise<void>;

  public abstract findWineDir(): Promise<string>;

  /**
   * Остановить wineserver prefix'а перед прямой записью ветвей реестра.
   *
   * Живой сервер держит реестр в памяти и при выходе перезаписывает файлы.
   * `wineserver -k` завершает клиентов; сервер сохраняет ветви на выходе,
   * после чего `system.reg`/`user.reg`/`userdef.reg` актуальны.
   */
  public async stopWineserver(): Promise<void> {
    const wineDir: string = await this.findWineDir();
    const wineserver: string = `${wineDir}/bin/wineserver`;

    if (!await this.fs.exists(wineserver)) {
      return;
    }

    const prefix: string = await this.getPrefixDir();
    const process = await core.process.spawn(wineserver, ['-k'], {
      env: {WINEPREFIX: prefix, WINESERVER: wineserver},
    });

    await process.wait();
  }

  public abstract regsvr32(filename: string): Promise<WatchProcess>;

  public abstract version(): Promise<string>;

  public abstract run(cmd: string): Promise<WatchProcess>;

  public abstract getUserName(): Promise<string>;

  /**
   * Путь запуска `dgVoodooCpl.exe`, если файл лежит в prefix: в C:\,
   * `windows/system32` или `windows/syswow64`, в `ProgramData/dgVoodoo2`
   * (установка плагина) либо в самом каталоге prefix. Возвращает готовую
   * Windows-команду для Wine/Proton; `undefined` — файла нет.
   */
  public async findDgVoodooCpl(): Promise<string | undefined> {
    const prefixDir: string = await this.getPrefixDir();
    const driveC: string = await this.getDriveCDir();
    const system64: string = await this.getSystem64Dir();
    const system32: string = await this.getSystem32Dir();
    const candidates: Array<{host: string, command: string}> = [
      {host: `${system64}/dgVoodooCpl.exe`, command: '"C:\\windows\\system32\\dgVoodooCpl.exe"'},
      {host: `${system32}/dgVoodooCpl.exe`, command: '"C:\\windows\\syswow64\\dgVoodooCpl.exe"'},
      {host: `${driveC}/dgVoodooCpl.exe`, command: '"C:\\dgVoodooCpl.exe"'},
      {
        host: `${driveC}/ProgramData/dgVoodoo2/dgVoodooCpl.exe`,
        command: '"C:\\ProgramData\\dgVoodoo2\\dgVoodooCpl.exe"',
      },
    ];

    // Если пользователь положил exe прямо в каталог prefix (не в drive_c),
    // запускаем его через Z:, который в Wine указывает на корень контейнера.
    if (_.startsWith(prefixDir, '/')) {
      candidates.push({
        host: `${prefixDir}/dgVoodooCpl.exe`,
        command: `"Z:${prefixDir.replace(/\//g, '\\')}\\dgVoodooCpl.exe"`,
      });
    }

    for (const candidate of candidates) {
      if (await this.fs.isFile(candidate.host)) {
        return candidate.command;
      }
    }

    return undefined;
  }

  public async hasDgVoodooCpl(): Promise<boolean> {
    return undefined !== await this.findDgVoodooCpl();
  }

  public async getPrefixDir(): Promise<string> {
    const prefixDir: string = await this.appFolders.getPrefixDir();
    return `${prefixDir}${this.innerPrefix}`;
  }

  public async getDosDevicesDir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.dosDevices}`;
  }

  public async getDriveCDir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.driveC}`;
  }

  public async getGamesDir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.games}`;
  }

  public async getSystem32Dir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.system32}`;
  }

  public async getSystem64Dir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.system64}`;
  }

  public async getCacheDir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.cache}`;
  }

  public async getIsoDir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.iso}`;
  }

  public async getInstallDir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.install}`;
  }

  public async getMetadataDir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.metadata}`;
  }

  public async getLogsDir(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.logs}`;
  }

  public async getDxvkFile(): Promise<string> {
    return `${await this.getPrefixDir()}${this.paths.dxvk}`;
  }

  public async setMetadata(field: string, value: string | boolean | number): Promise<void> {
    const path: string = await this.getMetadataDir();

    if (!await this.fs.exists(path)) {
      await this.fs.mkdir(path);
    }

    await this.fs.filePutContents(`${path}/${field}`, Utils.jsonEncode(value));
  }

  public async getMetadata(field: string): Promise<string | boolean | number | undefined> {
    const path: string = `${await this.getMetadataDir()}/${field}`;

    if (await this.fs.exists(path)) {
      return Utils.jsonDecode(await this.fs.fileGetContents(path));
    }
  }

  public async existDir(): Promise<boolean> {
    return await this.fs.exists(await this.appFolders.getWineDir());
  }
}