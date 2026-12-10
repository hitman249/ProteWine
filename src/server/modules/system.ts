import type AppFolders from './app-folders';
import type {App} from '../app';
import Command from './command';
import FileSystem from './file-system';
import Utils from '../helpers/utils';
import Memory from '../helpers/memory';
import GlobalCache from './global-cache';
import {AbstractModule} from './abstract-module';

/** Сводка по процессору: модель, физические ядра, потоки и текущая частота. */
export type CpuInfo = {
  name: string,
  cores: number,
  threads: number,
  frequencyMHz: number,
};

/** Производитель CPU из `vendor_id` в `/proc/cpuinfo`. */
export enum CpuVendor {
  INTEL = 'intel',
  AMD = 'amd',
  OTHER = 'other',
}

/**
 * Наборы инструкций x86_64, которые влияют на выбор сборки DXVK:
 * `sse2` — базовая цель `-march=x86-64`, `sse42` — `-march=x86-64-v2`.
 */
export type CpuFeatures = {
  vendor: CpuVendor,
  sse2: boolean,
  sse42: boolean,
};

type CpuFreq = {id: string, name: string, freq: string, mode: string};
export type Ram = {busy: number, free: number, percent: number, full: number};
type MidiPorts = {[port: string]: string};

export default class System extends AbstractModule {
  private readonly memory: Memory = new Memory();
  private declare userName: string;
  private declare root: boolean;
  private declare home: string;
  private declare desktopPath: string;
  private declare glibc: string;
  private declare cpu: string;
  private declare cpuInfo: CpuInfo;
  private declare cpuFeatures: CpuFeatures;
  /** Разобранный один раз `/proc/cpuinfo`: `getCpuInfo()` и `getCpuFreq()` читают один файл. */
  private declare cpuInfoText: string;
  private declare hostname: string;
  private declare linux: string;
  private declare futex: boolean;
  private declare arch: number;
  private declare distr: string;
  private declare mesa: string;
  private declare xrandr: string;
  private declare xorg: string;
  private declare cyrillic: boolean;
  private declare ulimitHard: number;
  private declare ulimitSoft: number;
  private declare vmMaxMapCount: number;
  private declare tar: boolean;
  private declare xz: boolean;
  private declare isLocked: boolean;
  private declare commands: {[cmd: string]: boolean};

  public readonly appFolders: AppFolders;
  public readonly cache: GlobalCache;
  public readonly command: Command;
  public readonly fs: FileSystem;
  public readonly app: App;

  private static shutdownFunctions: Function[];

  constructor(appFolders: AppFolders, cache: GlobalCache, app: App) {
    super();

    this.memory
      .setContext(this)
      .declareVariables(
        'userName',
        'root',
        'home',
        'desktopPath',
        'glibc',
        'cpu',
        'cpuInfo',
        'cpuFeatures',
        'cpuInfoText',
        'hostname',
        'linux',
        'futex',
        'arch',
        'distr',
        'mesa',
        'xrandr',
        'xorg',
        'cyrillic',
        'ulimitHard',
        'ulimitSoft',
        'vmMaxMapCount',
        'tar',
        'xz',
        'isLocked',
        'commands',
      );

    this.appFolders = appFolders;
    this.cache = cache;
    this.app = app;
    this.command = new Command();
    this.fs = new FileSystem(appFolders);
  }

  public async init(): Promise<any> {
    if (undefined === System.shutdownFunctions) {
      this.createHandlerShutdownFunctions();
    }
  }

  /**
   * Полный путь к команде: PATH рабочего стола, затем собственный `<root>/bin`.
   *
   * Утилиты (wrestool, icotool, unzip, lnkinfo) приложение носит рядом с собой
   * и кладёт в `<root>/bin`, но этот каталог не попадает в PATH хоста. Без
   * второго шага `existsCommand('wrestool')` возвращал false, извлечение иконки
   * из exe молча пропускалось, и ярлык игры не создавался.
   */
  public async resolveCommand(command: string): Promise<string | undefined> {
    if (command.includes('/')) {
      return ((await this.fs.exists(command)) && (await this.fs.isFile(command)))
        ? command
        : undefined;
    }

    const systemPath: string = await this.command.exec(`command -v "${command}"`);

    if (systemPath) {
      return systemPath;
    }

    const bundled: string = `${await this.appFolders.getBinDir()}/${command}`;

    if ((await this.fs.exists(bundled)) && (await this.fs.isFile(bundled))) {
      return bundled;
    }

    return undefined;
  }

  public async existsCommand(command: string): Promise<boolean> {
    if (undefined === this.commands) {
      this.commands = {};
    }

    if (undefined === this.commands[command]) {
      this.commands[command] = undefined !== await this.resolveCommand(command);
    }

    return this.commands[command];
  }

  public async getHardDriveNames(): Promise<string[]> {
    const key: string = 'system.drives';

    if (await this.cache.has(key)) {
      return await this.cache.get(key);
    }

    const result: string[] = [];
    const stdout: string = await this.command.exec('ls -1 /dev/disk/by-id/ata-* | grep -v \'\\-part\'');

    stdout
      .split('\n')
      .forEach((path: string) => result.push(this.fs.basename(path).replace(/^(ata-)/gi, '')));

    return await this.cache.set(key, result);
  }

  public async getUserName(): Promise<string> {
    if (undefined !== this.userName) {
      return this.userName;
    }

    this.userName = await this.command.exec('id -u -n');

    return this.userName;
  }

  public async isRoot(): Promise<boolean> {
    if (undefined !== this.root) {
      return this.root;
    }

    this.root = parseInt(await this.command.exec('id -u'), 10) === 0;

    return this.root;
  }

  public async getHomeDir(): Promise<string> {
    if (undefined !== this.home) {
      return this.home;
    }

    this.home = await this.command.exec('eval echo "~$USER"');

    return this.home;
  }

  public async getDesktopDir(): Promise<string> {
    if (undefined !== this.desktopPath) {
      return this.desktopPath;
    }

    this.desktopPath = (await this.existsCommand('xdg-user-dir'))
      ? (await this.command.exec('xdg-user-dir DESKTOP'))
      : '';

    return this.desktopPath;
  }

  public async getDesktopSession(): Promise<string> {
    return core.env.get('DESKTOP_SESSION');
  }

  public async getHostname(): Promise<string> {
    if (undefined !== this.hostname) {
      return this.hostname;
    }

    this.hostname = (await this.command.exec('uname -a')).split(' ')[1].trim();

    return this.hostname;
  }

  public async getGlibcVersion(): Promise<string> {
    if (undefined === this.glibc) {
      const isGetConf: boolean = (await this.existsCommand('getconf'));

      if (isGetConf) {
        let version: string = (await this.command.exec('getconf GNU_LIBC_VERSION'))
          .split('\n')
          .map((s: string) => s.trim())[0];

        version = Utils.findVersion(version);

        if (version) {
          this.glibc = version;
        }
      }

      if (!this.glibc) {
        let version: string = (await this.command.exec('ldd --version'))
          .split('\n')
          .map((s: string) => s.trim())[0];

        version = Utils.findVersion(version);

        if (version) {
          this.glibc = version;
        }
      }
    }

    return this.glibc;
  }

  /**
   * `/proc/cpuinfo` читается один раз и кешируется: модель, число потоков,
   * физических ядер (сумма `cpu cores` по всем `physical id`) и максимальная
   * текущая частота (`cpu MHz`). На ARM поля `cpu cores`/`physical id` могут
   * отсутствовать — тогда ядрами считаются потоки.
   */
  private async getCpuInfoText(): Promise<string> {
    if (undefined !== this.cpuInfoText) {
      return this.cpuInfoText;
    }

    this.cpuInfoText = await this.command.exec('cat /proc/cpuinfo');

    return this.cpuInfoText;
  }

  public async getCpuInfo(): Promise<CpuInfo> {
    if (undefined !== this.cpuInfo) {
      return this.cpuInfo;
    }

    const lines: string[] = (await this.getCpuInfoText()).split('\n');
    const coresBySocket: {[socket: string]: number} = {};

    let socket: string = '0';
    let name: string = '';
    let threads: number = 0;
    let frequencyMHz: number = 0;

    for (const line of lines) {
      const separator: number = line.indexOf(':');

      if (-1 === separator) {
        continue;
      }

      const field: string = line.slice(0, separator).trim();
      const value: string = line.slice(separator + 1).trim();

      switch (field) {
        case 'model name':
          if (!name) {
            name = value;
          }
          break;
        case 'processor':
          threads += 1;
          socket = '0';
          break;
        case 'physical id':
          socket = value;
          break;
        case 'cpu cores':
          coresBySocket[socket] = Utils.toInt(value);
          break;
        case 'cpu MHz': {
          const mhz: number = Number(value);

          if (Number.isFinite(mhz) && mhz > frequencyMHz) {
            frequencyMHz = mhz;
          }
          break;
        }
      }
    }

    const cores: number = Object.values(coresBySocket)
      .reduce((sum: number, value: number): number => sum + value, 0);

    this.cpuInfo = {
      name,
      cores: cores > 0 ? cores : threads,
      threads,
      frequencyMHz,
    };
    this.cpu = name;

    return this.cpuInfo;
  }

  public async getCPU(): Promise<string> {
    return (await this.getCpuInfo()).name;
  }

  /**
   * Наборы инструкций и производитель CPU читаются из того же
   * `/proc/cpuinfo`: поля `vendor_id` (`GenuineIntel`/`AuthenticAMD`) и
   * `flags` (`sse2`, `sse4_2`, ...). На arm64 поля `vendor_id`/`flags` нет —
   * наборы остаются пустыми, а производитель `other`.
   */
  public async getCpuFeatures(): Promise<CpuFeatures> {
    if (undefined !== this.cpuFeatures) {
      return this.cpuFeatures;
    }

    const flags: Set<string> = new Set();
    let vendor: CpuVendor = CpuVendor.OTHER;

    for (const line of (await this.getCpuInfoText()).split('\n')) {
      const separator: number = line.indexOf(':');

      if (-1 === separator) {
        continue;
      }

      const field: string = line.slice(0, separator).trim();
      const value: string = line.slice(separator + 1).trim();

      switch (field) {
        case 'vendor_id':
          if (/genuineintel/i.test(value)) {
            vendor = CpuVendor.INTEL;
          } else if (/authenticamd/i.test(value)) {
            vendor = CpuVendor.AMD;
          }
          break;
        case 'flags':
          for (const flag of value.split(/\s+/)) {
            if (flag) {
              flags.add(flag);
            }
          }
          break;
      }
    }

    this.cpuFeatures = {
      vendor,
      sse2: flags.has('sse2'),
      sse42: flags.has('sse4_2'),
    };

    return this.cpuFeatures;
  }

  public async getLinuxVersion(): Promise<string> {
    if (undefined !== this.linux) {
      return this.linux;
    }

    this.linux = await this.command.exec('uname -mrs');

    return this.linux;
  }

  public async isFutex(): Promise<boolean> {
    if (undefined !== this.futex) {
      return this.futex;
    }

    this.futex = Boolean(await this.command.exec('cat /proc/kallsyms | grep futex_wait_multiple'));

    return this.futex;
  }

  /**
   * Активность NTSync: модуль ядра публикует устройство `/dev/ntsync`, пока он
   * загружен. Именно этот файл показывает `ls -l /dev/ntsync`; настройка
   * плагина (`kernel.ntsync`) лишь просит Wine использовать ускоренную
   * синхронизацию и без устройства ничего не даёт.
   *
   * Состояние не кешируется: модуль можно загрузить или выгрузить на ходу,
   * и карточка при пересборке должна видеть текущее устройство.
   */
  public async isNtsync(): Promise<boolean> {
    return Boolean(await this.command.exec('ls -l /dev/ntsync 2>/dev/null'));
  }

  public async getDistrName(): Promise<string> {
    if (undefined !== this.distr) {
      return this.distr;
    }

    let name: string = '';
    let version: string = '';

    (await this.command.exec('cat /etc/*-release'))
      .split('\n')
      .forEach((line: string) => {
        const [field, value]: string[] = line.split('=').map((s: string) => s.trim());

        if ('' === name && 'DISTRIB_ID' === field) {
          name = value;
        } else if ('' === name && 'NAME' === field) {
          name = value;
        } else if ('' === version && 'DISTRIB_RELEASE' === field) {
          version = value;
        } else if ('' === version && 'VERSION' === field) {
          version = value;
        }
      });

    this.distr = `${name} ${version}`;

    return this.distr;
  }

  public async getMesaVersion(): Promise<string> {
    if (undefined !== this.mesa) {
      return this.mesa;
    }

    let version: string = '';

    (await this.command.exec('glxinfo | grep "Mesa"'))
      .split('\n')
      .map((s: string) => s.trim())
      .forEach((line: string) => {
        if (line.includes('OpenGL version string')) {
          const mesa: string[] = line.split('Mesa').map((s: string) => s.trim());
          version = Utils.findVersion(mesa[mesa.length - 1]);
        }
      });

    this.mesa = version;

    return this.mesa;
  }

  public async getXrandrVersion(): Promise<string> {
    if (undefined !== this.xrandr) {
      return this.xrandr;
    }

    this.xrandr = Utils.findVersion(await this.command.exec('xrandr --version | grep \'xrandr\''));

    return this.xrandr;
  }

  public async getUlimitHard(): Promise<number> {
    if (undefined !== this.ulimitHard) {
      return this.ulimitHard;
    }

    this.ulimitHard = parseInt(await this.command.exec('ulimit -Hn'), 10);

    return this.ulimitHard;
  }

  public async getUlimitSoft(): Promise<number> {
    if (undefined !== this.ulimitSoft) {
      return this.ulimitSoft;
    }

    this.ulimitSoft = parseInt(await this.command.exec('ulimit -Sn'), 10);

    return this.ulimitSoft;
  }

  public async isCyrillic(): Promise<boolean> {
    if (undefined !== this.cyrillic) {
      return this.cyrillic;
    }

    this.cyrillic = Boolean(await this.command.exec('locale | grep LANG=ru'));

    return this.cyrillic;
  }

  public async isTar(): Promise<boolean> {
    if (undefined !== this.tar) {
      return this.tar;
    }

    this.tar = Boolean(await this.existsCommand('tar'));

    return this.tar;
  }

  public async isXz(): Promise<boolean> {
    if (undefined !== this.xz) {
      return this.xz;
    }

    this.xz = (await this.isTar()) && Boolean(await this.existsCommand('xz'));

    return this.xz;
  }

  public async isAppImageLauncher(): Promise<boolean> {
    return await this.existsCommand('AppImageLauncher');
  }

  public async isGameMode(): Promise<boolean> {
    return await this.existsCommand('gamemoderun');
  }

  public async getArch(): Promise<number> {
    if (undefined !== this.arch) {
      return this.arch;
    }

    if (await this.existsCommand('arch')) {
      if ('x86_64' === (await this.command.exec('arch'))) {
        this.arch = 64;
      } else {
        this.arch = 32;
      }

      return this.arch;
    }

    if (await this.existsCommand('getconf')) {
      if ('64' === await this.command.exec('getconf LONG_BIT')) {
        this.arch = 64;
      } else {
        this.arch = 32;
      }
    }

    return this.arch;
  }

  public async getXorgVersion(): Promise<string> {
    if (undefined !== this.xorg) {
      return this.xorg;
    }

    if (await this.existsCommand('xdpyinfo')) {
      this.xorg = Utils.findVersion(await this.command.exec('xdpyinfo | grep -i "X.Org version"'));

      if (this.xorg) {
        return this.xorg;
      }
    }

    const path: string = '/var/log/Xorg.0.log';

    if (await this.fs.exists(path)) {
      this.xorg = Utils.findVersion(await this.command.exec(`cat "${path}" | grep "X.Org X Server"`));
    }

    return this.xorg;
  }

  public async getVmMaxMapCount(): Promise<number> {
    if (undefined !== this.vmMaxMapCount) {
      return this.vmMaxMapCount;
    }

    if (await this.existsCommand('sysctl')) {
      const value: string = (await this.command.exec('sysctl vm.max_map_count')).split('=')[1].trim();
      this.vmMaxMapCount = parseInt(value, 10);
    }

    return this.vmMaxMapCount;
  }

  public async getCpuFreq(): Promise<CpuFreq[]> {
    const cpus: string[] = (await this.getCpuInfoText())
      .split('\n')
      .map((s: string) => s.trim());

    const result: CpuFreq[] = [];

    let id: string = undefined;
    let name: string = undefined;

    for await (const line of cpus) {
      if (!line) {
        continue;
      }

      const [field, value]: string[] = line.split(':').map((s: string) => s.trim());

      if ('processor' === field) {
        id = value;
        continue;
      }

      if ('model name' === field) {
        name = value;
        continue;
      }

      if ('cpu MHz' === field) {
        const cpuPath: string = `/sys/devices/system/cpu/cpu${id}/cpufreq/scaling_governor`;

        result.push({
          id,
          name,
          freq: value,
          mode: (await this.fs.exists(cpuPath)) ? (await this.command.exec(`cat "${cpuPath}"`)) : '',
        });
      }
    }

    return result;
  }

  public async lock(): Promise<boolean> {
    if (undefined !== this.isLocked) {
      return this.isLocked;
    }

    const filepath: string = await this.appFolders.getRunPidFile();

    if (await this.fs.exists(filepath)) {
      const pid: string = (await this.fs.fileGetContents(filepath)).trim();
      if (pid && (await this.command.exec(`ps -p ${pid} -o comm=`))) {
        this.isLocked = false;
      }
    }

    await this.fs.filePutContents(filepath, String(core.os.getPid()));

    this.isLocked = true;

    return this.isLocked;
  }

  public async getRam(): Promise<Ram | undefined> {
    if (!await this.existsCommand('free')) {
      return undefined;
    }

    const [full, busy]: number[] = (await this.command.exec('free -m'))
      .split('\n')[1]
      .split(' ')
      .filter((s: string) => !s.includes(':') && s)
      .map((i: string) => parseInt(i));

    return {full, busy, free: full - busy, percent: busy > 0 ? (busy / full * 100) : 0};
  }

  public async isPulse(): Promise<boolean> {
    return (await this.existsCommand('pipewire-pulse')) || (await this.existsCommand('pulseaudio'));
  }

  public async getMidiPorts(): Promise<MidiPorts> {
    const result: MidiPorts = {
      '128:0': 'Default',
    };

    if (!await this.existsCommand('aconnect')) {
      return result;
    }

    const midiPorts: MidiPorts = {};

    (await this.command.exec('aconnect -l | grep -e "^client"'))
      .split('\n')
      .forEach((line: string) => {
        const matches: RegExpMatchArray = line.match(/client\s([0-9]+):\s'([^']+)'/);

        if (!matches || !matches[1] || '0' === matches[1]) {
          return;
        }

        midiPorts[`${matches[1]}:0`] = matches[2];
      });

    return midiPorts;
  }

  private createHandlerShutdownFunctions(): void {
    System.shutdownFunctions = [];
  }

  public registerShutdownFunction(fn: Function): void {
    System.shutdownFunctions.push(fn);
  }

  /**
   * @return {Promise<void>}
   */
  public async closeApp(): Promise<void> {
    await this.app.getKernels().getKernel()?.kill();
    await Promise.all(System.shutdownFunctions.map(fn => fn()));
  }
}