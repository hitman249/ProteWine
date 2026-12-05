import _ from 'lodash';
import version_compare from 'locutus/php/info/version_compare';
import Command from './command';
import System from './system';
import FileSystem from './file-system';
import Utils from '../helpers/utils';
import Memory from '../helpers/memory';
import {AbstractModule} from './abstract-module';

export type GPU = {vendor: string, driver: string, version: string, mesa?: string, info?: string};

/**
 * Сводка Vulkan: версия загрузчика/драйвера и описание первого устройства.
 * `driver` — имя драйвера (`llvmpipe`, `radv`, `NVIDIA`), `driverVersion` —
 * версия из `driverInfo` (`Mesa 26.0.8`, `550.78`).
 */
export type VulkanInfo = {
  version: string,
  device: string,
  driver: string,
  driverVersion: string,
};

/** Поля `vulkaninfo --summary` внутри блока `GPU0:`. */
enum VulkaninfoField {
  API_VERSION = 'apiVersion',
  DEVICE_NAME = 'deviceName',
  DRIVER_NAME = 'driverName',
  DRIVER_INFO = 'driverInfo',
}

/**
 * Семейство ICD по имени библиотеки и манифеста: нужно, чтобы выбрать версию
 * основного GPU, а не lavapipe или проброшенного GPU виртуальной машины.
 */
export enum VulkanIcdVendor {
  NVIDIA = 'nvidia',
  AMD = 'amd',
  INTEL = 'intel',
  ARM = 'arm',
  /** lavapipe: программный рендер без видеокарты. */
  SOFTWARE = 'software',
  /** virtio/venus и gfxstream: GPU хоста, проброшенный в виртуальную машину. */
  VIRTUAL = 'virtual',
  UNKNOWN = 'unknown',
}

/** Один ICD-манифест Vulkan: кто его реализует и до какой версии API. */
export type VulkanIcd = {
  vendor: VulkanIcdVendor,
  apiVersion: string,
};

/** Формат `icd.d/*.json`: `api_version` и `library_path` живут в секции `ICD`. */
type VulkanIcdManifest = {
  ICD?: {api_version?: string, library_path?: string},
  api_version?: string,
  library_path?: string,
};

const VULKAN_ICD_DEFAULT_DATA_DIRS = '/usr/local/share:/usr/share';

/** Порядок важен: программный и проброшенный ICD проверяются раньше вендоров. */
const VULKAN_ICD_VENDOR_RULES: {vendor: VulkanIcdVendor, pattern: RegExp}[] = [
  {vendor: VulkanIcdVendor.SOFTWARE, pattern: /(^|[^a-z0-9])(lvp|lavapipe|llvmpipe)([^a-z0-9]|$)/},
  {vendor: VulkanIcdVendor.VIRTUAL, pattern: /(^|[^a-z0-9])(virtio|venus|gfxstream)([^a-z0-9]|$)/},
  {vendor: VulkanIcdVendor.NVIDIA, pattern: /nvidia|nouveau|nv_icd|nvoglv/},
  {vendor: VulkanIcdVendor.AMD, pattern: /radeon|amdvlk|amdgpu|amd_icd|libvulkan_amd/},
  {vendor: VulkanIcdVendor.INTEL, pattern: /intel|hasvk/},
  {vendor: VulkanIcdVendor.ARM, pattern: /asahi|panfrost|v3dv|mali|kirin/},
];

export default class Driver extends AbstractModule {
  private memory: Memory = new Memory();
  private declare nvidia: GPU | false;
  private declare amd: GPU | false;
  private declare intel: GPU | false;
  private declare name: string;
  private declare opengl: string;
  private declare vulkan: string;
  private declare vulkanInfo: VulkanInfo;
  private declare vram: number;

  private readonly command: Command;
  private readonly system: System;
  private readonly fs: FileSystem;

  constructor(command: Command, system: System, fs: FileSystem) {
    super();

    this.command = command;
    this.system = system;
    this.fs = fs;

    this.memory
      .setContext(this)
      .declareVariables(
        'nvidia',
        'amd',
        'intel',
        'name',
        'opengl',
        'vulkan',
        'vulkanInfo',
        'vram',
      );
  }

  public async init(): Promise<any> {
  }

  public async getNvidia(): Promise<GPU | false> {
    if (undefined !== this.nvidia) {
      return this.nvidia;
    }

    const procPath: string = '/proc/driver/nvidia/version';

    if (await this.fs.exists(procPath)) {
      const version: string = Utils.findVersion(await this.command.exec(`cat "${procPath}" | grep -i "nvidia"`));

      if (version) {
        this.nvidia = {
          vendor: 'nvidia',
          driver: 'nvidia',
          version,
        };

        return this.nvidia;
      }
    }

    if (await this.command.exec('command -v nvidia-smi')) {
      const version: string = Utils.findVersion(await this.command.exec('nvidia-smi --query-gpu=driver_version --format=csv,noheader'));

      if (version) {
        this.nvidia = {
          vendor: 'nvidia',
          driver: 'nvidia',
          version,
        };

        return this.nvidia;
      }
    }

    if (await this.command.exec('command -v modinfo')) {
      const version: string = Utils.findVersion(await this.command.exec('modinfo nvidia | grep -E "^version:"'));

      if (version) {
        this.nvidia = {
          vendor: 'nvidia',
          driver: 'nvidia',
          version,
        };

        return this.nvidia;
      }
    }

    if (await this.command.exec('lsmod | grep nouveau')) {
      this.nvidia = {
        vendor: 'nvidia',
        driver: 'nouveau',
        version: '',
      };

      return this.nvidia;
    }

    this.nvidia = false;

    return this.nvidia;
  }

  public async getAmd(): Promise<GPU | false> {
    if (undefined !== this.amd) {
      return this.amd;
    }

    if (await this.command.exec('lsmod | grep radeon')) {
      this.amd = {
        vendor: 'amd',
        driver: 'radeon',
        version: '',
        mesa: await this.system.getMesaVersion(),
      };

      return this.amd;
    }

    const amdgpupro: string = await this.command.exec('modinfo amdgpu | grep -E "^version:"');
    let version: string | string[] = (await this.command.exec('glxinfo | grep "OpenGL" | grep "Compatibility Profile"'))
      .split('\n')[0]
      .split('Compatibility Profile')
      .map((s: string) => s.trim());

    if (version.length > 1) {
      version = Utils.findVersion(version[1]);
    } else {
      version = amdgpupro.split(':').map((s: string) => s.trim());

      if (version.length > 1) {
        version = version[1];
      } else {
        version = undefined;
      }
    }

    if (version && amdgpupro) {
      this.amd = {
        vendor: 'amd',
        driver: 'amdgpu-pro',
        version: version as string,
        mesa: '',
      };

      return this.amd;
    }

    if (await this.command.exec('lsmod | grep amdgpu')) {
      this.amd = {
        vendor: 'amd',
        driver: 'amdgpu',
        version: '',
        mesa: await this.system.getMesaVersion(),
      };

      return this.amd;
    }

    this.amd = false;

    return this.amd;
  }

  public async getIntel(): Promise<GPU | false> {
    if (undefined !== this.intel) {
      return this.intel;
    }

    if (await this.command.exec('glxinfo | grep "Intel"')) {
      this.intel = {
        vendor: 'intel',
        driver: 'intel',
        version: '',
        mesa: await this.system.getMesaVersion(),
      };

      return this.intel;
    }

    this.intel = false;

    return this.intel;
  }

  public async getVersion(): Promise<GPU | false> {
    let driver: GPU | false = await this.getNvidia();

    if (driver) {
      return driver;
    }

    driver = await this.getAmd();

    if (driver) {
      return driver;
    }

    driver = await this.getIntel();

    return driver;
  }

  public async getName(): Promise<string> {
    if (undefined !== this.name) {
      return this.name;
    }

    (await this.command.exec('glxinfo'))
      .split('\n')
      .forEach((line: string) => {
        if (!this.name && line.includes('Device')) {
          this.name = _.last(line.split(':').map((s: string) => s.trim()));
        }
      });

    if (!this.name) {
      this.name = await this.command.exec('lspci | grep VGA | cut -d ":" -f3');
    }

    return this.name;
  }

  /**
   * Версия OpenGL из `glxinfo`; на Wayland без X11 GLX пробуем `eglinfo`,
   * где та же строка `OpenGL core profile version` печатается для EGL. У
   * старых драйверов core profile может отсутствовать — тогда берём строку
   * `OpenGL version string:` (совместимость), чтобы поле не пустело.
   */
  public async getOpenGLVersion(): Promise<string> {
    if (undefined !== this.opengl) {
      return this.opengl;
    }

    const glxCore: string = await this.command.exec('glxinfo 2>/dev/null | grep "OpenGL core profile version string:" | head -n1');
    const glxCompat: string = glxCore
      ? ''
      : await this.command.exec('glxinfo 2>/dev/null | grep "OpenGL version string:" | head -n1');
    const egl: string = (glxCore || glxCompat)
      ? ''
      : await this.command.exec('eglinfo 2>/dev/null | grep -m1 -E "OpenGL (core profile )?version"');

    this.opengl = this.parseOpenGLVersion(glxCore || glxCompat || egl);

    return this.opengl;
  }

  /** Первая строка ответа имеет вид `... version: 4.5 (Core Profile) Mesa ...`. */
  private parseOpenGLVersion(output: string): string {
    const line: string = output.split('\n').map((s: string) => s.trim())[0] || '';
    const separator: number = line.indexOf(':');

    if (-1 === separator) {
      return '';
    }

    const value: string = line.slice(separator + 1).trim();

    if (!value) {
      return '';
    }

    return Utils.findVersion(value.split(' ')[0]) || '';
  }

  /**
   * Версия Vulkan — из ICD-манифестов драйверов (`icd.d/*.json`), без внешних
   * утилит вроде `vulkaninfo`: `api_version` в манифесте — версия API, которую
   * реализует драйвер. Версия loader'а берётся из имени
   * `libvulkan.so.1.<версия>` и ограничивает сверху: instanceVersion не может
   * быть выше loader'а. Если манифестов нет, остаётся версия loader'а.
   */
  public async getVulkanVersion(): Promise<string> {
    if (undefined !== this.vulkan) {
      return this.vulkan;
    }

    const icds: VulkanIcd[] = await this.findVulkanIcds();
    const loaderVersion: string = await this.getVulkanLoaderVersion();

    this.vulkan = await this.selectVulkanVersion(icds, loaderVersion);

    return this.vulkan;
  }

  /**
   * Манифесты ICD по правилам Vulkan Loader: `VK_DRIVER_FILES` (или устаревший
   * `VK_ICD_FILENAMES`) заменяет стандартный поиск, `VK_ADD_DRIVER_FILES`
   * добавляет свои пути перед ним. Записи env — это файлы манифестов или
   * каталоги с ними.
   */
  private async findVulkanIcdManifests(): Promise<string[]> {
    const driverFiles: string = core.env.get('VK_DRIVER_FILES') || core.env.get('VK_ICD_FILENAMES') || '';

    if (driverFiles) {
      return await this.expandVulkanManifestSources(driverFiles);
    }

    const additional: string = core.env.get('VK_ADD_DRIVER_FILES') || '';
    const extra: string[] = additional ? await this.expandVulkanManifestSources(additional) : [];

    return _.uniq([...extra, ...(await this.findStandardVulkanManifests())]);
  }

  /** Запись env — каталог (`*.json` внутри) или готовый файл манифеста. */
  private async expandVulkanManifestSources(value: string): Promise<string[]> {
    const manifests: string[][] = await Promise.all(
      value
        .split(/[;:]/)
        .map((path: string): string => path.trim())
        .filter((path: string): boolean => '' !== path)
        .map(async (path: string): Promise<string[]> =>
          await this.fs.isDirectory(path) ? await this.fs.glob(`${_.trimEnd(path, '/')}/*.json`) : [path]
        )
    );

    return _.uniq(manifests.flat());
  }

  /**
   * Стандартный поиск Linux по таблице Loader'а: `$XDG_CONFIG_HOME`
   * (`~/.config`), `$XDG_CONFIG_DIRS` (`/etc/xdg`), `/etc`, `/usr/local/etc`,
   * `$XDG_DATA_HOME` (`~/.local/share`), `$XDG_DATA_DIRS`
   * (`/usr/local/share:/usr/share`). Относительные и пустые записи XDG loader
   * игнорирует — здесь так же.
   */
  private async findStandardVulkanManifests(): Promise<string[]> {
    const lists: string[][] = await Promise.all(
      this.getVulkanIcdDirs().map((dir: string): Promise<string[]> => this.fs.glob(`${dir}/*.json`))
    );

    return _.uniq(lists.flat());
  }

  private getVulkanIcdDirs(): string[] {
    const home: string | undefined = core.env.get('HOME');
    const bases: string[] = [
      core.env.get('XDG_CONFIG_HOME') || (home ? `${home}/.config` : ''),
      core.env.get('XDG_CONFIG_DIRS') || '/etc/xdg',
      '/etc',
      '/usr/local/etc',
      core.env.get('XDG_DATA_HOME') || (home ? `${home}/.local/share` : ''),
      core.env.get('XDG_DATA_DIRS') || VULKAN_ICD_DEFAULT_DATA_DIRS,
    ];

    return _.uniq(
      bases
        .flatMap((value: string): string[] => this.splitVulkanDirs(value))
        .map((base: string): string => `${base}/vulkan/icd.d`)
    );
  }

  /** Список каталогов из env с разделителем `:`; только абсолютные пути. */
  private splitVulkanDirs(value: string): string[] {
    return value
      .split(':')
      .map((dir: string): string => _.trimEnd(dir, '/'))
      .filter((dir: string): boolean => dir.startsWith('/'));
  }

  private async findVulkanIcds(): Promise<VulkanIcd[]> {
    const icds: VulkanIcd[] = [];

    for (const manifest of await this.findVulkanIcdManifests()) {
      const icd: VulkanIcd | undefined = await this.readVulkanIcd(manifest);

      if (icd) {
        icds.push(icd);
      }
    }

    return icds;
  }

  /**
   * Нечитаемый или битый манифест не должен ломать карточку: причина уходит в
   * лог, а манифест пропускается.
   */
  private async readVulkanIcd(manifest: string): Promise<VulkanIcd | undefined> {
    let text: string;

    try {
      text = await this.fs.fileGetContents(manifest);
    } catch (error: unknown) {
      console.error(`[ProteWine] vulkan ICD "${manifest}" is unreadable:`, error);
      return undefined;
    }

    let data: VulkanIcdManifest;

    try {
      data = JSON.parse(text) as VulkanIcdManifest;
    } catch (error: unknown) {
      console.error(`[ProteWine] vulkan ICD "${manifest}" is malformed:`, error);
      return undefined;
    }

    const apiVersion: string = Utils.findVersion(String(data?.ICD?.api_version ?? data?.api_version ?? '')) || '';

    if (!apiVersion) {
      return undefined;
    }

    const library: string = String(data?.ICD?.library_path ?? data?.library_path ?? this.fs.basename(manifest));

    return {vendor: this.getVulkanIcdVendor(library, manifest), apiVersion};
  }

  private getVulkanIcdVendor(library: string, manifest: string): VulkanIcdVendor {
    const name: string = `${library} ${this.fs.basename(manifest)}`.toLowerCase();

    for (const rule of VULKAN_ICD_VENDOR_RULES) {
      if (rule.pattern.test(name)) {
        return rule.vendor;
      }
    }

    return VulkanIcdVendor.UNKNOWN;
  }

  /**
   * Версия loader'а из имени `libvulkan.so.1.<версия>` (Debian ставит этот
   * транзитный симлинк, остальные дистрибутивы используют тот же шаблон).
   * `''` — версия неизвестна, и тогда она ничего не ограничивает.
   */
  private async getVulkanLoaderVersion(): Promise<string> {
    const patterns: string[] = [
      '/usr/lib/libvulkan.so.1',
      '/usr/lib64/libvulkan.so.1',
      '/usr/lib/*/libvulkan.so.1',
      '/usr/local/lib/libvulkan.so.1',
      '/usr/local/lib/*/libvulkan.so.1',
    ];

    const lists: string[][] = await Promise.all(
      patterns.map((pattern: string): Promise<string[]> => this.fs.glob(pattern))
    );

    for (const path of _.uniq(lists.flat())) {
      const target: string | undefined = await this.fs.readSymbolicLink(path);
      const version: string = Utils.findVersion(target || this.fs.basename(path)) || '';

      if (version) {
        return version;
      }
    }

    return '';
  }

  /**
   * Версия основного GPU: сначала ICD его семейства (`getVersion()`), затем
   * любой аппаратный ICD, затем любой вообще — на VM без видеокарты остаётся
   * только lavapipe, и приложение рендерит через него.
   */
  private selectVulkanIcds(icds: VulkanIcd[], vendor: string): VulkanIcd[] {
    if (vendor) {
      const matching: VulkanIcd[] = icds.filter((icd: VulkanIcd): boolean => icd.vendor === vendor);

      if (matching.length > 0) {
        return matching;
      }
    }

    const hardware: VulkanIcd[] = icds.filter(
      (icd: VulkanIcd): boolean => VulkanIcdVendor.SOFTWARE !== icd.vendor && VulkanIcdVendor.VIRTUAL !== icd.vendor
    );

    return hardware.length > 0 ? hardware : icds;
  }

  /**
   * Максимум по выбранным ICD, но не выше loader'а. Если ICD не найдены,
   * остаётся версия loader'а — единственный оставшийся факт о Vulkan.
   */
  private async selectVulkanVersion(icds: VulkanIcd[], loaderVersion: string): Promise<string> {
    const gpu: GPU | false = await this.getVersion();
    const candidates: VulkanIcd[] = this.selectVulkanIcds(icds, gpu ? gpu.vendor : '');

    let version: string = '';

    for (const icd of candidates) {
      if ('' === version || (version_compare(icd.apiVersion, version) as number) > 0) {
        version = icd.apiVersion;
      }
    }

    if (version && loaderVersion && (version_compare(version, loaderVersion) as number) > 0) {
      return loaderVersion;
    }

    return version || loaderVersion;
  }

  /**
   * Объём VRAM в байтах. Источники по точности: `nvidia-smi` (дискретные
   * NVIDIA), `mem_info_vram_total` в sysfs (amdgpu), затем крупнейший
   * memory-регион видеокарты из `lspci -v`. Регионы меньше 128 MB — это BAR
   * виртуальных GPU (virtio, llvmpipe), а не память видеокарты, поэтому они
   * отбрасываются. В sysfs берётся максимум по всем `card*`: на машине с
   * APU и дискретной AMD картой первый `card0` может быть интегрированным.
   * `0` означает «объём неизвестен».
   */
  public async getVram(): Promise<number> {
    if (undefined !== this.vram) {
      return this.vram;
    }

    const smiMb: number = Utils.toInt((await this.command.exec(
      'nvidia-smi --query-gpu=memory.total --format=csv,noheader,nounits 2>/dev/null | head -n1'
    )).trim());

    if (smiMb > 0) {
      this.vram = smiMb * 1024 * 1024;
      return this.vram;
    }

    const sysPaths: string[] = (await this.command.exec(
      'ls -1 /sys/class/drm/card*/device/mem_info_vram_total 2>/dev/null'
    )).split('\n').map((s: string) => s.trim()).filter((path: string): boolean => Boolean(path));

    let sysVram: number = 0;

    for (const sysPath of sysPaths) {
      const bytes: number = Utils.toInt((await this.fs.fileGetContents(sysPath)).trim());

      if (bytes > sysVram) {
        sysVram = bytes;
      }
    }

    if (sysVram > 0) {
      this.vram = sysVram;
      return this.vram;
    }

    this.vram = await this.parseVramFromLspci();

    return this.vram;
  }

  private async parseVramFromLspci(): Promise<number> {
    const lspci: string = await this.command.exec('lspci -v 2>/dev/null');
    const units: {[unit: string]: number} = {K: 1024, M: 1024 ** 2, G: 1024 ** 3, T: 1024 ** 4};

    let vram: number = 0;

    for (const block of lspci.split('\n\n')) {
      const header: string = block.split('\n')[0] || '';

      if (!/VGA compatible controller|3D controller|Display controller/.test(header)) {
        continue;
      }

      for (const line of block.split('\n')) {
        const match: RegExpMatchArray = line.match(/\[size=([0-9]+)([KMGT])\]/);

        if (!match) {
          continue;
        }

        const bytes: number = Utils.toInt(match[1]) * (units[match[2]] || 0);

        if (bytes >= 128 * 1024 ** 2 && bytes > vram) {
          vram = bytes;
        }
      }
    }

    return vram;
  }

  /**
   * Версия Vulkan не зависит от того, установлен ли `vulkaninfo`: она берётся
   * из ICD-манифестов (`getVulkanVersion()`). Сам `vulkaninfo --summary`, если
   * он есть, остаётся источником имени устройства и версии драйвера. Без него
   * те же поля собираются по старым источникам: имя из `glxinfo`/`lspci`,
   * драйвер из `getVersion()`.
   */
  public async getVulkanInfo(): Promise<VulkanInfo> {
    if (undefined !== this.vulkanInfo) {
      return this.vulkanInfo;
    }

    const summary: string = await this.command.exec('vulkaninfo --summary 2>/dev/null');
    const info: VulkanInfo = {version: '', device: '', driver: '', driverVersion: ''};

    let instanceVersion: string = '';
    let deviceVersion: string = '';
    let firstGpu: boolean = false;

    for (const rawLine of summary.split('\n')) {
      const line: string = rawLine.trim();
      const gpu: RegExpMatchArray = line.match(/^GPU([0-9]+):$/);

      if (/^Vulkan Instance Version:/.test(line)) {
        instanceVersion = (line.slice(line.indexOf(':') + 1) || '').trim();
        continue;
      }

      if (gpu) {
        if ('0' === gpu[1]) {
          firstGpu = true;
          continue;
        }

        if (firstGpu) {
          break;
        }

        continue;
      }

      if (!firstGpu) {
        continue;
      }

      const separator: number = line.indexOf('=');

      if (-1 === separator) {
        continue;
      }

      const field: string = line.slice(0, separator).trim();
      const value: string = line.slice(separator + 1).trim();

      switch (field) {
        case VulkaninfoField.API_VERSION:
          if (!deviceVersion) {
            deviceVersion = value;
          }
          break;
        case VulkaninfoField.DEVICE_NAME:
          info.device = value;
          break;
        case VulkaninfoField.DRIVER_NAME:
          info.driver = value;
          break;
        case VulkaninfoField.DRIVER_INFO:
          info.driverVersion = value;
          break;
      }
    }

    // ICD-манифесты — основной источник версии; вывод `vulkaninfo` нужен, только
    // если драйвер не оставил манифестов в каталогах loader'а.
    info.version = (await this.getVulkanVersion()) || deviceVersion || instanceVersion;

    if (!info.device) {
      info.device = await this.getName();
    }

    if (!info.driver) {
      const gpu: GPU | false = await this.getVersion();

      if (gpu) {
        info.driver = gpu.driver;
        info.driverVersion = gpu.version || gpu.mesa || '';
      }
    }

    this.vulkanInfo = info;

    return this.vulkanInfo;
  }
}