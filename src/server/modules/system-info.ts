import {AbstractModule} from './abstract-module';
import Utils from '../helpers/utils';
import type System from './system';
import type {CpuInfo, Ram} from './system';
import type Driver from './driver';
import type {VulkanInfo} from './driver';
import type Kernels from './kernels';
import type {RunnerInfo} from './kernels';
import type Plugins from './plugins';
import type Proxy from './proxy';
import type {ProxyStatus} from './proxy';

export type SystemInfoType = {
  cpu: CpuInfo,
  ram: {totalMB: number, freeMB: number, usedPercent: number},
  gpu: {name: string, vramBytes: number, driver: string, driverVersion: string},
  vulkan: string,
  opengl: string,
  /** Активен ли NTSync: устройство `/dev/ntsync` существует. */
  ntsync: boolean,
  /** Версии установленных графических компонентов; '' — пункт не показывается. */
  dxvk: string,
  d7vk: string,
  gxvk: string,
  vkd3d: string,
  runner: RunnerInfo,
  /** Состояние прокси-подсистемы: активирована ли и сколько upstream'ов живо. */
  proxy: ProxyStatus,
};

/** Общий контракт плагина, у которого карточка читает версию. */
type VersionedPlugin = {
  isInstalled(): Promise<boolean>,
  getVersion(): Promise<string>,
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
  private readonly proxy: Proxy;

  constructor(system: System, driver: Driver, kernels: Kernels, plugins: Plugins, proxy: Proxy) {
    super();

    this.system = system;
    this.driver = driver;
    this.kernels = kernels;
    this.plugins = plugins;
    this.proxy = proxy;
  }

  public async init(): Promise<any> {
  }

  public async get(): Promise<SystemInfoType> {
    const plugins: Plugins = this.plugins;
    const [cpu, ram, vulkan, opengl, ntsync, dxvk, d7vk, gxvk, vkd3d, runner, vram, proxy]: [
      CpuInfo,
      Ram | undefined,
      VulkanInfo,
      string,
      boolean,
      string,
      string,
      string,
      string,
      RunnerInfo,
      number,
      ProxyStatus,
    ] = await Promise.all([
      this.safe('cpu', this.system.getCpuInfo(), {name: '', cores: 0, threads: 0, frequencyMHz: 0}),
      this.safe('ram', this.system.getRam(), undefined),
      this.safe('vulkan', this.driver.getVulkanInfo(), {version: '', device: '', driver: '', driverVersion: ''}),
      this.safe('opengl', this.driver.getOpenGLVersion(), ''),
      this.safe('ntsync', this.system.isNtsync(), false),
      this.safe('dxvk', this.getPluginVersion(plugins.getDxvk()), ''),
      this.safe('d7vk', this.getPluginVersion(plugins.getD7vk()), ''),
      this.safe('gxvk', this.getPluginVersion(plugins.getGxvk()), ''),
      this.safe('vkd3d', this.getPluginVersion(plugins.getVkd3dProton()), ''),
      this.safe('runner', this.kernels.getRunnerInfo(), {name: '', version: ''}),
      this.safe('vram', this.driver.getVram(), 0),
      this.safe('proxy', this.proxy.getStatus(), {
        running: false,
        address: null,
        port: 0,
        upstreams: 0,
        external: false,
        directDomains: 0,
        blockedDomains: 0,
        discovery: 'disabled',
        batches: 0,
        probes: 0,
        added: 0,
        currentProtocol: null,
      }),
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
      ntsync,
      dxvk,
      d7vk,
      gxvk,
      vkd3d,
      runner,
      proxy,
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

  /** Неустановленный плагин не попадает в карточку: пустая строка — маркер. */
  private async getPluginVersion(plugin: VersionedPlugin): Promise<string> {
    if (!await plugin.isInstalled()) {
      return '';
    }

    return this.normalizeVersion((await plugin.getVersion()) || '');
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
