import {AbstractModule} from './abstract-module';
import Utils from '../helpers/utils';
import type System from './system';
import type {CpuInfo, Ram} from './system';
import type Driver from './driver';
import type {VulkanInfo} from './driver';
import type Kernels from './kernels';
import type {RunnerInfo} from './kernels';
import type Plugins from './plugins';

export type SystemInfoType = {
  cpu: CpuInfo,
  ram: {totalMB: number, freeMB: number, usedPercent: number},
  gpu: {name: string, vramBytes: number, driver: string, driverVersion: string},
  vulkan: string,
  opengl: string,
  /** Версия установленного DXVK или '' — карточка не показывает пункт без него. */
  dxvk: string,
  vkd3d: string,
  runner: RunnerInfo,
};

/**
 * Снимок данных для карточки `Settings → Info`. Один вызов собирает всё
 * параллельно и переживает отказ отдельного источника: если, например,
 * `glxinfo` не установлен, карточка всё равно покажет остальные поля.
 *
 * Данные не кешируются на уровне модуля: подмодули (`System`, `Driver`,
 * `Plugins`) кешируют свои команды сами, а RAM и версия Vulkan читаются
 * заново только по явному запросу UI.
 */
export default class SystemInfo extends AbstractModule {
  private readonly system: System;
  private readonly driver: Driver;
  private readonly kernels: Kernels;
  private readonly plugins: Plugins;

  constructor(system: System, driver: Driver, kernels: Kernels, plugins: Plugins) {
    super();

    this.system = system;
    this.driver = driver;
    this.kernels = kernels;
    this.plugins = plugins;
  }

  public async init(): Promise<any> {
  }

  public async get(): Promise<SystemInfoType> {
    const [cpu, ram, vulkan, opengl, dxvk, vkd3d, runner, vram]: [
      CpuInfo,
      Ram | undefined,
      VulkanInfo,
      string,
      string,
      string,
      RunnerInfo,
      number,
    ] = await Promise.all([
      this.safe('cpu', this.system.getCpuInfo(), {name: '', cores: 0, threads: 0, frequencyMHz: 0}),
      this.safe('ram', this.system.getRam(), undefined),
      this.safe('vulkan', this.driver.getVulkanInfo(), {version: '', device: '', driver: '', driverVersion: ''}),
      this.safe('opengl', this.driver.getOpenGLVersion(), ''),
      this.safe('dxvk', this.getDxvkVersion(), ''),
      this.safe('vkd3d', this.getVkd3dVersion(), ''),
      this.safe('runner', this.kernels.getRunnerInfo(), {name: '', version: ''}),
      this.safe('vram', this.driver.getVram(), 0),
    ]);

    // `free` может отсутствовать: тогда объём памяти неизвестен, а не нулевой.
    const ramInfo: SystemInfoType['ram'] = {
      totalMB: ram?.full || 0,
      freeMB: ram?.free || 0,
      usedPercent: ram?.percent || 0,
    };

    return {
      cpu,
      ram: ramInfo,
      gpu: {
        name: vulkan.device,
        vramBytes: vram,
        driver: vulkan.driver,
        driverVersion: vulkan.driverVersion,
      },
      vulkan: vulkan.version,
      opengl,
      dxvk,
      vkd3d,
      runner,
    };
  }

  /**
   * Отказ одного источника не должен лишать карточку остальных полей, поэтому
   * каждая ветка приходит со своим значением по умолчанию и пишет причину в лог.
   */
  private async safe<T>(label: string, action: Promise<T>, fallback: T): Promise<T> {
    try {
      return await action;
    } catch (error: unknown) {
      console.error(`[ProteWine] system info "${label}" failed:`, error);
      return fallback;
    }
  }

  private async getDxvkVersion(): Promise<string> {
    const dxvk = this.plugins.getDxvk();

    if (!await dxvk.isInstalled()) {
      return '';
    }

    return this.normalizeVersion((await dxvk.getVersion()) || '');
  }

  private async getVkd3dVersion(): Promise<string> {
    const vkd3d = this.plugins.getVkd3dProton();

    if (!await vkd3d.isInstalled()) {
      return '';
    }

    return this.normalizeVersion((await vkd3d.getVersion()) || '');
  }

  /** Метка VKD3D — `v2.14.0`, метка DXVK уже без `v`; обе приводим к числу. */
  private normalizeVersion(version: string): string {
    const trimmed: string = version.trim();

    if (!trimmed) {
      return '';
    }

    return Utils.findVersion(trimmed) || trimmed;
  }
}
