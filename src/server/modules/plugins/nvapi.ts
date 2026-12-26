import type {Progress} from '../archiver';
import type {EnvType} from '../kernels/environment';
import type {Kernel} from '../kernels';
import GitHubDllPlugin, {DLL_OVERRIDES_SECTION, type PluginRelease} from './github-dll-plugin';
import type {PluginType} from './abstract-plugin';
import WineDllOverrides, {DllOverrides} from '../kernels/wine-dll-overrides';
import {TaskEvent} from '../tasks/types.ts';
import {
  getProtonRestoreManifestHost,
  removeProtonRestoreManifest,
  writeProtonRestoreManifest,
  type ProtonRestoreEntry,
} from '../kernels/proton-plugin-launcher';

type NvapiTarget = {
  /** Установленный файл в system32/syswow64. */
  host: string,
  /** Имя файла в prefix-only резервной копии. */
  payloadName: string,
  /** Windows-путь, куда VBS-обёртка Proton вернёт файл перед игрой. */
  destinationWin: string,
};

/**
 * Релиз DXVK-NVAPI разбит по разрядности (`x32/`, `x64/`) и дополнительно
 * содержит Vulkan implicit-слой Reflex (`layer/*.so` + `*.json`). Обычная
 * раскладка `GitHubDllPlugin` копирует DLL в system32/syswow64, а слой
 * кладётся в переносимый `<root>/bin/dxvk-nvapi/layer`, который окружение
 * добавляет в VK_IMPLICIT_LAYER_PATH.
 */
export default class Nvapi extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.nvapi';
  protected readonly name: string = 'NVAPI';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Alternative NVAPI implementation on top of DXVK and VKD3D-Proton (DLSS, Reflex, PhysX; NVIDIA and other GPUs)';
  protected readonly repository: string = 'jp7677/dxvk-nvapi';
  protected readonly cacheDirName: string = 'nvapi';
  protected readonly libraries: string[] = ['nvapi', 'nvapi64', 'nvofapi64'];

  protected isEnabled(): boolean {
    return this.settings.isNvapiPlugin();
  }

  private async getDriveC(): Promise<string> {
    const kernel: Kernel = this.kernels.getKernel();
    return await kernel.getDriveCDir();
  }

  private async getTargets(): Promise<NvapiTarget[]> {
    const kernel: Kernel = this.kernels.getKernel();
    const system64: string = await kernel.getSystem64Dir();
    const system32: string = await kernel.getSystem32Dir();
    const hasWow64: boolean = await this.fs.isDirectory(system32);

    if (hasWow64) {
      return [
        {
          host: `${system64}/nvapi64.dll`,
          payloadName: 'nvapi64.dll',
          destinationWin: 'C:\\windows\\system32\\nvapi64.dll',
        },
        {
          host: `${system64}/nvofapi64.dll`,
          payloadName: 'nvofapi64.dll',
          destinationWin: 'C:\\windows\\system32\\nvofapi64.dll',
        },
        {
          host: `${system32}/nvapi.dll`,
          payloadName: 'nvapi.dll',
          destinationWin: 'C:\\windows\\syswow64\\nvapi.dll',
        },
      ];
    }

    return [{
      host: `${system64}/nvapi.dll`,
      payloadName: 'nvapi.dll',
      destinationWin: 'C:\\windows\\system32\\nvapi.dll',
    }];
  }

  private async getPayloadDir(): Promise<string> {
    return `${await this.getDriveC()}/ProgramData/ProteWine/nvapi`;
  }

  private async copyLayer(tmpDir: string): Promise<void> {
    const layerSource: string = `${tmpDir}/layer`;
    const layerDest: string = await this.appFolders.getDxvkNvapiImplicitLayerDir();

    if (!await this.fs.isDirectory(layerSource)) {
      return;
    }

    if (await this.fs.exists(layerDest)) {
      await this.fs.rm(layerDest);
    }

    await this.fs.mkdir(layerDest);

    for await (const path of await this.fs.glob(`${layerSource}/*`)) {
      const name: string = this.fs.basename(path);
      const dest: string = `${layerDest}/${name}`;

      await this.fs.cp(path, dest, {overwrite: true, follow: true}, (progress: Progress): void => {
        this.fireEvent(TaskEvent.PROGRESS, progress);
      });
    }
  }

  protected async afterDllCopy(tmpDir: string, release: PluginRelease): Promise<void> {
    await this.copyLayer(tmpDir);

    // Proton setup_prefix перезаписывает DXVK-NVAPI своими DLL (а без NVIDIA
    // драйвера даже удаляет их). Сохраняем копии в prefix и список для
    // VBS-обёртки, которая возвращает их после setup_prefix перед игрой.
    const driveC: string = await this.getDriveC();
    const payloadDir: string = await this.getPayloadDir();
    const entries: ProtonRestoreEntry[] = [];

    await this.fs.mkdir(payloadDir);

    for (const target of await this.getTargets()) {
      if (!await this.fs.isFile(target.host)) {
        throw new Error(`NVAPI: installed file is missing: ${target.host}`);
      }

      const payload: string = `${payloadDir}/${target.payloadName}`;
      await this.copyWithProgress(target.host, payload);
      entries.push({
        source: `C:\\ProgramData\\ProteWine\\nvapi\\${target.payloadName}`,
        destination: target.destinationWin,
      });
    }

    await writeProtonRestoreManifest(this.fs, driveC, 'nvapi', entries);
  }

  private async copyWithProgress(src: string, dest: string): Promise<void> {
    await this.fs.cp(src, dest, {overwrite: true, follow: true}, (progress: Progress): void => {
      this.fireEvent(TaskEvent.PROGRESS, progress);
    });
  }

  private async areInstalledFilesPresent(): Promise<boolean> {
    const driveC: string = await this.getDriveC();
    const payloadDir: string = await this.getPayloadDir();

    if (!await this.fs.isFile(getProtonRestoreManifestHost(driveC, 'nvapi'))) {
      return false;
    }

    for (const target of await this.getTargets()) {
      if (!await this.fs.isFile(target.host) || !await this.fs.isFile(`${payloadDir}/${target.payloadName}`)) {
        return false;
      }
    }

    const layerDir: string = await this.appFolders.getDxvkNvapiImplicitLayerDir();
    const manifests: string[] = await this.fs.glob(`${layerDir}/*.json`);
    const libraries: string[] = await this.fs.glob(`${layerDir}/*.so`);

    return 0 < manifests.length && 0 < libraries.length;
  }

  public async syncState(): Promise<void> {
    if (this.isEnabled()) {
      return;
    }

    const driveC: string = await this.getDriveC();
    await removeProtonRestoreManifest(this.fs, driveC, 'nvapi');
    await this.fs.rm(await this.getPayloadDir());
  }

  public async isInstalled(): Promise<boolean> {
    return this.isEnabled() && Boolean(await this.getVersion());
  }

  public async isRequired(): Promise<boolean> {
    if (!this.isEnabled()) {
      return false;
    }

    if (!await this.getVersion()) {
      return true;
    }

    return !(await this.areInstalledFilesPresent());
  }

  public async getEnv(): Promise<EnvType> {
    const env: EnvType = Object.assign({}, await super.getEnv());
    const gpu = await this.app.getDriver().getVersion();

    // DXVK-NVAPI разрешено запускать не только на NVIDIA; без этого флага
    // библиотека отказывается инициализироваться на AMD/Intel.
    env.DXVK_ENABLE_NVAPI = '1';
    env.DXVK_NVAPI_ALLOW_OTHER_DRIVERS = '1';

    // Vulkan Reflex-слой имеет смысл только на NVIDIA; на AMD он остаётся
    // отключённым (манифест требует DXVK_NVAPI_VKREFLEX=1).
    if (gpu && 'nvidia' === gpu.vendor) {
      env.DXVK_NVAPI_VKREFLEX = '1';
    }

    return env;
  }

  public async getRegistry(): Promise<string[]> {
    if (!await this.getVersion()) {
      return [];
    }

    const override: DllOverrides = this.isEnabled()
      ? DllOverrides.NATIVE_BUILT_IN
      : DllOverrides.BUILT_IN;
    const value: string = WineDllOverrides.toRegistryValue(override);

    return [
      DLL_OVERRIDES_SECTION,
      ...this.libraries.map((library: string): string => `"${library}"="${value}"`),
    ];
  }
}
