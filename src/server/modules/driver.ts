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

  public async getVulkanVersion(): Promise<string> {
    if (undefined !== this.vulkan) {
      return this.vulkan;
    }

    let version: string = await this.command.exec("(ldconfig -v | grep libvulkan | grep -s -Po '\\.so\\.\\K([0-9]+\\.)*[0-9]+' | sed '/^1./!d' ) 2>/dev/null | sed '$ d'");

    if (!version) {
      this.vulkan = '';
      return this.vulkan;
    }

    this.vulkan = version;

    return this.vulkan;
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
   * `vulkaninfo --summary` даёт версию Vulkan, имя устройства и версию
   * драйвера одной командой. Без него собираем те же поля по старым
   * источникам: загрузчик из `ldconfig`, имя из `glxinfo`/`lspci`, драйвер из
   * `getVersion()`.
   */
  public async getVulkanInfo(): Promise<VulkanInfo> {
    if (undefined !== this.vulkanInfo) {
      return this.vulkanInfo;
    }

    const summary: string = await this.command.exec('vulkaninfo --summary 2>/dev/null');
    const info: VulkanInfo = {version: '', device: '', driver: '', driverVersion: ''};

    let instanceVersion: string = '';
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
        case 'apiVersion':
          if (!info.version) {
            info.version = value;
          }
          break;
        case 'deviceName':
          info.device = value;
          break;
        case 'driverName':
          info.driver = value;
          break;
        case 'driverInfo':
          info.driverVersion = value;
          break;
      }
    }

    if (instanceVersion) {
      info.version = instanceVersion;
    }

    if (!info.version) {
      info.version = await this.getVulkanVersion();
    }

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