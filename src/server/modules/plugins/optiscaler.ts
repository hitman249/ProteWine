import Utils from '../../helpers/utils';
import type {Progress} from '../archiver';
import type {Kernel} from '../kernels';
import WineDllOverrides, {DllOverrides} from '../kernels/wine-dll-overrides';
import {TaskEvent} from '../tasks/types.ts';
import GitHubDllPlugin, {DLL_OVERRIDES_SECTION, type PluginRelease} from './github-dll-plugin';
import type {PluginType} from './abstract-plugin';
import {
  getProtonRestoreManifestHost,
  removeProtonRestoreManifest,
  writeProtonRestoreManifest,
  type ProtonRestoreEntry,
} from '../kernels/proton-plugin-launcher';

type OptiScalerState = {
  /** MD5 установленного прокси `system32/dxgi.dll` (копия OptiScaler.dll). */
  proxyMd5: string,
};

/**
 * OptiScaler устанавливается только в prefix, без копирования файлов в игру.
 *
 * Рабочий режим — прокси `dxgi.dll` в `system32` (перекрывает DXVK dxgi,
 * оригинал сохраняется в `ProgramData/OptiScaler/plugins/dxgi.dll`). Все
 * библиотеки апскейлеров лежат в `C:\ProgramData\OptiScaler`, а
 * `OptiScaler.ini` в `system32` задаёт абсолютные `OptiDllPath` и `Plugins\Path`,
 * поэтому OptiScaler не ищет и не создаёт ничего в папке игры. AMD FSR
 * работает через входящие `amd_fidelityfx_*.dll` и `fakenvapi.dll`; NVIDIA
 * DLSS — через стандартные пути OptiScaler.
 */
export default class OptiScaler extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.optiscaler';
  protected readonly name: string = 'OptiScaler';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Upscaling and frame generation in Direct3D 11/12 and Vulkan (AMD FSR, Intel XeSS, NVIDIA DLSS) with prefix-only installation';
  protected readonly repository: string = 'optiscaler/OptiScaler';
  protected readonly cacheDirName: string = 'optiscaler';
  protected readonly libraries: string[] = ['dxgi'];

  private static readonly PAYLOAD_WIN: string = 'C:\\ProgramData\\OptiScaler';
  private static readonly PLUGINS_WIN: string = 'C:\\ProgramData\\OptiScaler\\plugins';
  private static readonly PAYLOAD_FILES: string[] = [
    'OptiScaler.dll',
    'fakenvapi.ini',
    'fakenvapi.dll',
    'amd_fidelityfx_dx12.dll',
    'amd_fidelityfx_framegeneration_dx12.dll',
    'amd_fidelityfx_framegeneration_vk.dll',
    'amd_fidelityfx_upscaler_dx12.dll',
    'amd_fidelityfx_upscaler_vk.dll',
    'amd_fidelityfx_vk.dll',
    'dlssg_to_fsr3_amd_is_better.dll',
    'libxell.dll',
    'libxess.dll',
    'libxess_dx11.dll',
    'libxess_fg.dll',
    'D3D12_Optiscaler/D3D12Core.dll',
  ];

  protected isEnabled(): boolean {
    return this.settings.isOptiScaler();
  }

  private async getDriveC(): Promise<string> {
    const kernel: Kernel = this.kernels.getKernel();
    return await kernel.getDriveCDir();
  }

  /** OptiScaler.dll собирается только под x86-64; в 32-битном prefix его ставить некуда. */
  private async hasWow64(): Promise<boolean> {
    const kernel: Kernel = this.kernels.getKernel();
    return await this.fs.isDirectory(await kernel.getSystem32Dir());
  }

  private async getPayloadDir(): Promise<string> {
    return `${await this.getDriveC()}/ProgramData/OptiScaler`;
  }

  private async getStateDir(): Promise<string> {
    return `${await this.getDriveC()}/ProgramData/ProteWine/optiscaler`;
  }

  private async getStateFile(): Promise<string> {
    return `${await this.getStateDir()}/state.json`;
  }

  private async getBackupDxgi(): Promise<string> {
    return `${await this.getStateDir()}/dxgi.dll`;
  }

  private async readState(): Promise<OptiScalerState | undefined> {
    const stateFile: string = await this.getStateFile();

    if (!await this.fs.exists(stateFile)) {
      return undefined;
    }

    try {
      const raw: unknown = Utils.jsonDecode(await this.fs.fileGetContents(stateFile));

      if (!raw || 'object' !== typeof raw) {
        return undefined;
      }

      const value: Partial<OptiScalerState> = raw as Partial<OptiScalerState>;
      return 'string' === typeof value.proxyMd5 ? {proxyMd5: value.proxyMd5} : undefined;
    } catch (error: unknown) {
      console.warn('[ProteWine] OptiScaler state read failed:', Utils.formatError(error));
      return undefined;
    }
  }

  private async writeState(state: OptiScalerState): Promise<void> {
    const stateFile: string = await this.getStateFile();
    await this.fs.mkdir(this.fs.dirname(stateFile));
    await this.fs.filePutContents(stateFile, Utils.jsonEncode(state));
  }

  private async copyWithProgress(src: string, dest: string): Promise<void> {
    await this.fs.cp(src, dest, {overwrite: true, follow: true}, (progress: Progress): void => {
      this.fireEvent(TaskEvent.PROGRESS, progress);
    });
  }

  private async findArchiveRoot(tmpDir: string): Promise<string> {
    const matches: string[] = await this.fs.glob(`${tmpDir}/**/OptiScaler.dll`);
    const sorted: string[] = matches.sort((left: string, right: string): number => left.length - right.length);

    if (0 === sorted.length) {
      throw new Error('OptiScaler archive has no OptiScaler.dll.');
    }

    return this.fs.dirname(sorted[0]);
  }

  private setIniValue(text: string, section: string, key: string, value: string): string {
    const lines: string[] = text.split(/\r?\n/);
    const escapedKey: string = key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const matcher: RegExp = new RegExp(`^\\s*${escapedKey}\\s*=`, 'i');
    let currentSection: string = '';
    let updated: boolean = false;

    for (let index: number = 0; index < lines.length; index += 1) {
      const trimmed: string = lines[index].trim();
      const sectionMatch: RegExpMatchArray | null = trimmed.match(/^\[([^\]]+)\]$/);

      if (sectionMatch) {
        currentSection = sectionMatch[1].trim();
        continue;
      }

      if (currentSection.toLowerCase() === section.toLowerCase() && matcher.test(trimmed)) {
        lines[index] = `${key}=${value}`;
        updated = true;
      }
    }

    if (!updated) {
      lines.push('', `[${section}]`, `${key}=${value}`);
    }

    return lines.join('\n');
  }

  private async findBuiltinDxgi(): Promise<string | undefined> {
    const wineDir: string = await this.appFolders.getWineDir();
    const explicit: string[] = [
      `${wineDir}/files/lib/wine/dxvk/x86_64-windows/dxgi.dll`,
      `${wineDir}/files/lib/wine/x86_64-windows/dxgi.dll`,
      `${wineDir}/lib/wine/x86_64-windows/dxgi.dll`,
    ];

    for (const path of explicit) {
      if (await this.fs.isFile(path)) {
        return path;
      }
    }

    const matches: string[] = await this.fs.glob(`${wineDir}/**/x86_64-windows/dxgi.dll`);
    return matches[0];
  }

  protected async installRelease(tmpDir: string, release: PluginRelease): Promise<void> {
    if (!await this.hasWow64()) {
      throw new Error('OptiScaler requires a 64-bit prefix (syswow64 directory is missing).');
    }

    const kernel: Kernel = this.kernels.getKernel();
    const system64: string = await kernel.getSystem64Dir();
    const root: string = await this.findArchiveRoot(tmpDir);
    const payloadDir: string = await this.getPayloadDir();
    const payloadPlugins: string = `${payloadDir}/plugins`;
    const stateDir: string = await this.getStateDir();
    const backupDxgi: string = await this.getBackupDxgi();
    const systemDxgi: string = `${system64}/dxgi.dll`;
    const oldState: OptiScalerState | undefined = await this.readState();

    // Сохраняем оригинальный dxgi (DXVK или встроенный Wine). При обновлении
    // текущий dxgi уже является нашим прокси — тогда старую копию не трогаем.
    let currentHash: string | undefined;

    if (await this.fs.isFile(systemDxgi)) {
      currentHash = await this.fs.getMd5File(systemDxgi);
    } else {
      const builtin: string | undefined = await this.findBuiltinDxgi();

      if (!builtin) {
        throw new Error('OptiScaler: original dxgi.dll not found in the prefix.');
      }

      await this.fs.mkdir(system64);
      await this.copyWithProgress(builtin, systemDxgi);
      currentHash = await this.fs.getMd5File(systemDxgi);
    }

    const currentIsProxy: boolean = Boolean(oldState && currentHash === oldState.proxyMd5);

    if (!currentIsProxy) {
      await this.fs.mkdir(stateDir);
      await this.copyWithProgress(systemDxgi, backupDxgi);
    } else if (!await this.fs.isFile(backupDxgi)) {
      const builtin: string | undefined = await this.findBuiltinDxgi();

      if (!builtin) {
        throw new Error('OptiScaler: backup of the original dxgi.dll is missing.');
      }

      await this.fs.mkdir(stateDir);
      await this.copyWithProgress(builtin, backupDxgi);
    }

    await this.fs.mkdir(payloadDir);
    await this.fs.mkdir(payloadPlugins);

    for (const relative of OptiScaler.PAYLOAD_FILES) {
      const source: string = `${root}/${relative}`;

      if (!await this.fs.isFile(source)) {
        continue;
      }

      const dest: string = `${payloadDir}/${relative}`;
      await this.fs.mkdir(this.fs.dirname(dest));
      await this.copyWithProgress(source, dest);
    }

    const sourceIni: string = `${root}/OptiScaler.ini`;
    const systemIni: string = `${system64}/OptiScaler.ini`;
    const payloadIni: string = `${payloadDir}/OptiScaler.ini`;
    const iniSource: string = await this.fs.isFile(systemIni)
      ? systemIni
      : sourceIni;

    if (!await this.fs.isFile(iniSource)) {
      throw new Error('OptiScaler archive has no OptiScaler.ini.');
    }

    const rawIni: string = await this.fs.fileGetContents(iniSource);
    const configured: string = this.setIniValue(
      this.setIniValue(rawIni, 'Libraries', 'OptiDllPath', OptiScaler.PAYLOAD_WIN),
      'Plugins',
      'Path',
      OptiScaler.PLUGINS_WIN,
    );

    await this.fs.filePutContents(systemIni, configured);
    await this.fs.filePutContents(payloadIni, configured);

    // Оригинальный dxgi должен лежать в plugins/: OptiScaler ищет его там
    // при работе в режиме dxgi.dll.
    await this.copyWithProgress(backupDxgi, `${payloadPlugins}/dxgi.dll`);

    const proxySource: string = `${root}/OptiScaler.dll`;

    if (!await this.fs.isFile(proxySource)) {
      throw new Error('OptiScaler archive has no OptiScaler.dll.');
    }

    await this.copyWithProgress(proxySource, systemDxgi);

    const state: OptiScalerState = {
      proxyMd5: await this.fs.getMd5File(systemDxgi),
    };

    await this.writeState(state);
    // В манифест входит только прокси-DLL: Proton не удаляет неизвестный ему
    // OptiScaler.ini из system32, а восстановление ini из ProgramData затирало
    // бы пользовательские правки действующего конфига при каждом запуске.
    await writeProtonRestoreManifest(this.fs, await this.getDriveC(), 'optiscaler', [
      {
        source: 'C:\\ProgramData\\OptiScaler\\OptiScaler.dll',
        destination: 'C:\\windows\\system32\\dxgi.dll',
      },
    ] as ProtonRestoreEntry[]);
  }

  private async isStateApplied(): Promise<boolean> {
    const kernel: Kernel = this.kernels.getKernel();
    const system64: string = await kernel.getSystem64Dir();
    const payloadDir: string = await this.getPayloadDir();
    const state: OptiScalerState | undefined = await this.readState();

    if (!state || !await this.fs.isFile(getProtonRestoreManifestHost(await this.getDriveC(), 'optiscaler'))) {
      return false;
    }

    const proxy: string = `${system64}/dxgi.dll`;
    const backup: string = await this.getBackupDxgi();
    const required: string[] = [
      proxy,
      `${system64}/OptiScaler.ini`,
      `${payloadDir}/OptiScaler.dll`,
      `${payloadDir}/fakenvapi.dll`,
      `${payloadDir}/plugins/dxgi.dll`,
      backup,
    ];

    for (const path of required) {
      if (!await this.fs.isFile(path)) {
        return false;
      }
    }

    return await this.fs.getMd5File(proxy) === state.proxyMd5;
  }

  public async isRequired(): Promise<boolean> {
    if (!this.isEnabled() || !await this.hasWow64()) {
      return false;
    }

    if (!await this.getVersion()) {
      return true;
    }

    return !(await this.isStateApplied());
  }

  public async isInstalled(): Promise<boolean> {
    if (!this.isEnabled() || !await this.getVersion()) {
      return false;
    }

    const payloadDir: string = await this.getPayloadDir();
    return await this.fs.exists(await this.getStateFile())
      && await this.fs.isFile(`${payloadDir}/OptiScaler.dll`);
  }

  public async syncState(): Promise<void> {
    if (this.isEnabled()) {
      return;
    }

    const driveC: string = await this.getDriveC();
    await removeProtonRestoreManifest(this.fs, driveC, 'optiscaler');

    const state: OptiScalerState | undefined = await this.readState();

    if (!state) {
      return;
    }

    const kernel: Kernel = this.kernels.getKernel();
    const system64: string = await kernel.getSystem64Dir();
    const systemDxgi: string = `${system64}/dxgi.dll`;
    const backupDxgi: string = await this.getBackupDxgi();

    if (await this.fs.isFile(systemDxgi) && await this.fs.getMd5File(systemDxgi) === state.proxyMd5) {
      if (await this.fs.isFile(backupDxgi)) {
        await this.copyWithProgress(backupDxgi, systemDxgi);
      } else {
        await this.fs.rm(systemDxgi);
      }
    }

    await this.fs.rm(backupDxgi);
    await this.fs.rm(await this.getStateFile());
  }

  public async getRegistry(): Promise<string[]> {
    if (!await this.getVersion()) {
      return [];
    }

    if (this.isEnabled()) {
      return [
        DLL_OVERRIDES_SECTION,
        `"dxgi"="${WineDllOverrides.toRegistryValue(DllOverrides.NATIVE_BUILT_IN)}"`,
      ];
    }

    // DXVK сам регистрирует dxgi=native,builtin; не перебиваем его, когда
    // OptiScaler выключен. Если DXVK тоже выключен — убираем старый native.
    if (this.settings.isDxvk()) {
      return [];
    }

    return [
      DLL_OVERRIDES_SECTION,
      `"dxgi"="${WineDllOverrides.toRegistryValue(DllOverrides.BUILT_IN)}"`,
    ];
  }
}
