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

type DgVoodooTarget = {
  /** Путь относительно `drive_c`: system32/syswow64 и имя DLL в нижнем регистре. */
  relative: string,
  /** Путь внутри распакованного архива. */
  source: string,
};

type DgVoodooState = {
  /** MD5 установленных файлов, чтобы не затереть чужой обновлённый DXVK. */
  installed: Record<string, string>,
  /** Резервные копии исходных файлов: относительный путь цели → путь копии. */
  backups: Record<string, string | null>,
};

/**
 * dgVoodoo2 из NostalgiaRealm/dgVoodoo-Linux-Fix: исправленная для Wine/Proton
 * сборка 2.87.8-r2. Официальные DLL из dege-diosg/dgVoodoo2 намеренно
 * отказываются работать под Wine, поэтому плагин берёт уже пропатченный
 * дистрибутив, а не оригинальный релиз.
 *
 * Все файлы ставятся только в prefix: x64-обёртки — в `windows/system32`,
 * x86 — в `windows/syswow64`, CPL — в `ProgramData/dgVoodoo2`, глобальный
 * конфиг — в `AppData/Roaming/dgVoodoo`. Исходные `d3d9.dll`/`d3d8.dll` и
 * другие DLL, которые перекрываются обёртками (включая DXVK/D7VK/GXVK),
 * сохраняются в `ProgramData/dgVoodoo2/backup` и восстанавливаются при
 * выключении плагина.
 */
export default class DgVoodoo2 extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.dgVoodoo2';
  protected readonly name: string = 'dgVoodoo2';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Wine-compatible dgVoodoo2 build wrapping DirectDraw, Direct3D 8/9 and Glide over Vulkan (DXVK); AMD, Intel and NVIDIA GPUs';
  protected readonly repository: string = 'NostalgiaRealm/dgVoodoo-Linux-Fix';
  protected readonly cacheDirName: string = 'dgvoodoo2';
  protected readonly libraries: string[] = [
    'd3d8',
    'd3d9',
    'd3dimm',
    'ddraw',
    'glide',
    'glide2x',
    'glide3x',
  ];

  protected isEnabled(): boolean {
    return this.settings.isDgVoodoo2();
  }

  private async getDriveC(): Promise<string> {
    const kernel: Kernel = this.kernels.getKernel();
    return await kernel.getDriveCDir();
  }

  private async getStateFile(): Promise<string> {
    return `${await this.getDriveC()}/ProgramData/dgVoodoo2/install-state.json`;
  }

  private async getBackupRoot(): Promise<string> {
    return `${await this.getDriveC()}/ProgramData/dgVoodoo2/backup`;
  }

  private async getCplDir(): Promise<string> {
    return `${await this.getDriveC()}/ProgramData/dgVoodoo2`;
  }

  private async getPayloadRoot(): Promise<string> {
    return `${await this.getCplDir()}/payload`;
  }

  private async getGlobalConfigDir(): Promise<string> {
    const kernel: Kernel = this.kernels.getKernel();
    const driveC: string = await kernel.getDriveCDir();
    const user: string = await kernel.getUserName();
    return `${driveC}/users/${user}/AppData/Roaming/dgVoodoo`;
  }

  private async readState(): Promise<DgVoodooState | undefined> {
    const stateFile: string = await this.getStateFile();

    if (!await this.fs.exists(stateFile)) {
      return undefined;
    }

    try {
      const raw: unknown = Utils.jsonDecode(await this.fs.fileGetContents(stateFile));

      if (!raw || 'object' !== typeof raw) {
        return undefined;
      }

      const source: Partial<DgVoodooState> = raw as Partial<DgVoodooState>;
      const installed: Record<string, string> = {};

      if (source.installed && 'object' === typeof source.installed) {
        for (const [key, value] of Object.entries(source.installed)) {
          if ('string' === typeof value) {
            installed[key] = value;
          }
        }
      }

      const backups: Record<string, string | null> = {};

      if (source.backups && 'object' === typeof source.backups) {
        for (const [key, value] of Object.entries(source.backups)) {
          if ('string' === typeof value || null === value) {
            backups[key] = value;
          }
        }
      }

      return {installed, backups};
    } catch (error: unknown) {
      console.warn('[ProteWine] dgVoodoo2 state read failed:', Utils.formatError(error));
      return undefined;
    }
  }

  private async writeState(state: DgVoodooState): Promise<void> {
    const stateFile: string = await this.getStateFile();
    await this.fs.mkdir(this.fs.dirname(stateFile));
    await this.fs.filePutContents(stateFile, Utils.jsonEncode(state));
  }

  private buildTargets(hasWow64: boolean): DgVoodooTarget[] {
    const win64: string = 'windows/system32';
    const win32: string = hasWow64 ? 'windows/syswow64' : 'windows/system32';
    // В 32-битном prefix syswow64 отсутствует: x86-обёртки идут в system32,
    // а x64-библиотеки туда не ставятся, чтобы не перекрывать их одноимёнными
    // x86-файлами в том же каталоге.
    const targets: DgVoodooTarget[] = [
      {relative: `${win32}/d3d8.dll`, source: 'MS/x86/D3D8.dll'},
      {relative: `${win32}/d3d9.dll`, source: 'MS/x86/D3D9.dll'},
      {relative: `${win32}/d3dimm.dll`, source: 'MS/x86/D3DImm.dll'},
      {relative: `${win32}/ddraw.dll`, source: 'MS/x86/DDraw.dll'},
      {relative: `${win32}/glide.dll`, source: '3Dfx/x86/Glide.dll'},
      {relative: `${win32}/glide2x.dll`, source: '3Dfx/x86/Glide2x.dll'},
      {relative: `${win32}/glide3x.dll`, source: '3Dfx/x86/Glide3x.dll'},
    ];

    if (hasWow64) {
      targets.push(
        {relative: `${win64}/d3d9.dll`, source: 'MS/x64/D3D9.dll'},
        {relative: `${win64}/glide.dll`, source: '3Dfx/x64/Glide.dll'},
        {relative: `${win64}/glide2x.dll`, source: '3Dfx/x64/Glide2x.dll'},
        {relative: `${win64}/glide3x.dll`, source: '3Dfx/x64/Glide3x.dll'},
      );
    }

    return targets;
  }

  private async findArchiveRoot(tmpDir: string): Promise<string> {
    const matches: string[] = await this.fs.glob(`${tmpDir}/**/MS/x64/D3D9.dll`);

    if (0 === matches.length) {
      throw new Error('dgVoodoo2 archive has no MS/x64/D3D9.dll.');
    }

    let root: string = matches[0];
    for (let index: number = 0; index < 3; index += 1) {
      root = this.fs.dirname(root);
    }

    return root;
  }

  private async copyWithProgress(src: string, dest: string): Promise<void> {
    await this.fs.cp(src, dest, {overwrite: true, follow: true}, (progress: Progress): void => {
      this.fireEvent(TaskEvent.PROGRESS, progress);
    });
  }

  protected async installRelease(tmpDir: string, release: PluginRelease): Promise<void> {
    const kernel: Kernel = this.kernels.getKernel();
    const driveC: string = await kernel.getDriveCDir();
    const system32: string = await kernel.getSystem32Dir();
    const hasWow64: boolean = await this.fs.isDirectory(system32);
    const root: string = await this.findArchiveRoot(tmpDir);
    const targets: DgVoodooTarget[] = this.buildTargets(hasWow64);
    const backupRoot: string = await this.getBackupRoot();
    const stateFile: string = await this.getStateFile();
    const state: DgVoodooState = await this.readState() ?? {installed: {}, backups: {}};

    // Сохраняем исходные файлы, которые будут перекрыты. Если в цели всё
    // ещё лежит наша DLL, резерв уже актуален и его не трогаем. Если же файл
    // обновил DXVK или пользователь, текущую версию нужно сохранить как новую
    // резервную копию, иначе после выключения плагина восстановится старое.
    // Состояние пишем до копирования: при сбое следующие установки не затрут
    // резерв уже установленными DLL dgVoodoo2.
    for (const target of targets) {
      const host: string = `${driveC}/${target.relative}`;
      const present: boolean = await this.fs.isFile(host);
      const currentHash: string | undefined = present ? await this.fs.getMd5File(host) : undefined;
      const installedHash: string | undefined = state.installed[target.relative];
      const currentIsOurs: boolean = undefined !== currentHash && currentHash === installedHash;
      const backupKnown: boolean = Object.prototype.hasOwnProperty.call(state.backups, target.relative);

      if (currentIsOurs && backupKnown) {
        continue;
      }

      const backup: string = `${backupRoot}/${target.relative}`;

      if (present) {
        await this.fs.mkdir(this.fs.dirname(backup));
        await this.copyWithProgress(host, backup);
        state.backups[target.relative] = target.relative;
      } else {
        await this.fs.rm(backup);
        state.backups[target.relative] = null;
      }
    }

    await this.fs.mkdir(this.fs.dirname(stateFile));
    await this.writeState(state);

    // Proton setup_prefix возвращает свои DXVK/draw DLL на место при каждом
    // запуске, поэтому храним пропатченные dgVoodoo DLL в prefix и список для
    // VBS-обёртки, которая копирует их обратно после setup_prefix.
    const payloadRoot: string = await this.getPayloadRoot();
    const restoreEntries: ProtonRestoreEntry[] = [];

    for (const target of targets) {
      const source: string = `${root}/${target.source}`;

      if (!await this.fs.isFile(source)) {
        throw new Error(`dgVoodoo2 archive is missing "${target.source}".`);
      }

      const payload: string = `${payloadRoot}/${target.relative}`;
      await this.fs.mkdir(this.fs.dirname(payload));
      await this.copyWithProgress(source, payload);

      const host: string = `${driveC}/${target.relative}`;
      await this.fs.mkdir(this.fs.dirname(host));
      await this.copyWithProgress(payload, host);
      state.installed[target.relative] = await this.fs.getMd5File(host);
      restoreEntries.push({
        source: `C:\\ProgramData\\dgVoodoo2\\payload\\${target.relative.replace(/\//g, '\\')}`,
        destination: `C:\\${target.relative.replace(/\//g, '\\')}`,
      });
    }

    await writeProtonRestoreManifest(this.fs, driveC, 'dgvoodoo2', restoreEntries);

    // CPL кладём в ProgramData: рядом с ним нет dgVoodoo.conf, поэтому при
    // запуске он выбирает глобальный конфиг из AppData. Так один конфиг
    // действует сразу для x64- и x86-обёрток.
    const cplSource: string = `${root}/dgVoodooCpl.exe`;
    const cplDir: string = await this.getCplDir();
    const cplDest: string = `${cplDir}/dgVoodooCpl.exe`;

    if (!await this.fs.isFile(cplSource)) {
      throw new Error('dgVoodoo2 archive is missing dgVoodooCpl.exe.');
    }

    await this.fs.mkdir(cplDir);
    await this.copyWithProgress(cplSource, cplDest);

    const configSource: string = `${root}/dgVoodoo.conf`;
    const globalConfigDir: string = await this.getGlobalConfigDir();
    const globalConfig: string = `${globalConfigDir}/dgVoodoo.conf`;

    if (await this.fs.isFile(configSource) && !await this.fs.exists(globalConfig)) {
      await this.fs.mkdir(globalConfigDir);
      await this.copyWithProgress(configSource, globalConfig);
    }

    await this.writeState(state);
  }

  private async isStateApplied(): Promise<boolean> {
    const kernel: Kernel = this.kernels.getKernel();
    const driveC: string = await kernel.getDriveCDir();
    const system32: string = await kernel.getSystem32Dir();
    const hasWow64: boolean = await this.fs.isDirectory(system32);
    const state: DgVoodooState | undefined = await this.readState();

    if (!state) {
      return false;
    }

    if (!await this.fs.isFile(getProtonRestoreManifestHost(driveC, 'dgvoodoo2'))) {
      return false;
    }

    const payloadRoot: string = await this.getPayloadRoot();

    for (const target of this.buildTargets(hasWow64)) {
      const expected: string | undefined = state.installed[target.relative];
      const host: string = `${driveC}/${target.relative}`;

      if (!expected || !await this.fs.isFile(host) || await this.fs.getMd5File(host) !== expected) {
        return false;
      }

      if (!await this.fs.isFile(`${payloadRoot}/${target.relative}`)) {
        return false;
      }
    }

    const cpl: string = `${await this.getCplDir()}/dgVoodooCpl.exe`;
    return await this.fs.isFile(cpl);
  }

  public async isRequired(): Promise<boolean> {
    if (!this.isEnabled()) {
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

    return await this.fs.exists(await this.getStateFile());
  }

  public async syncState(): Promise<void> {
    if (this.isEnabled()) {
      return;
    }

    const driveC: string = await this.getDriveC();
    const stateFile: string = await this.getStateFile();
    const backupRoot: string = await this.getBackupRoot();
    const payloadRoot: string = await this.getPayloadRoot();

    await removeProtonRestoreManifest(this.fs, driveC, 'dgvoodoo2');

    if (!await this.fs.exists(stateFile)) {
      await this.fs.rm(payloadRoot);
      return;
    }

    const state: DgVoodooState | undefined = await this.readState();

    if (state) {
      for (const [relative, installedMd5] of Object.entries(state.installed)) {
        const host: string = `${driveC}/${relative}`;
        const backupRelative: string | null | undefined = state.backups[relative];
        const backup: string | undefined = backupRelative ? `${backupRoot}/${backupRelative}` : undefined;
        const currentExists: boolean = await this.fs.isFile(host);
        const currentMatches: boolean = currentExists && await this.fs.getMd5File(host) === installedMd5;

        // Возвращаем исходный файл только если на месте всё ещё лежит наша
        // DLL. Если её уже перекрыл обновлённый DXVK, чужой файл не трогаем.
        if (currentMatches || !currentExists) {
          if (backup && await this.fs.isFile(backup)) {
            await this.copyWithProgress(backup, host);
          } else if (currentExists) {
            await this.fs.rm(host);
          }
        }
      }
    }

    await this.fs.rm(backupRoot);
    await this.fs.rm(stateFile);
    await this.fs.rm(payloadRoot);
  }

  public async getRegistry(): Promise<string[]> {
    if (!await this.getVersion()) {
      return [];
    }

    const values: Map<string, DllOverrides> = new Map();

    if (this.isEnabled()) {
      for (const library of this.libraries) {
        values.set(library, DllOverrides.NATIVE_BUILT_IN);
      }
    } else {
      // Выключенный плагин не должен оставлять native-оверрайды на свои
      // удалённые DLL, но и перебивать активные DXVK/D7VK/GXVK нельзя.
      if (!this.settings.isDxvk()) {
        values.set('d3d8', DllOverrides.BUILT_IN);
        values.set('d3d9', DllOverrides.BUILT_IN);
      }

      values.set('d3dimm', DllOverrides.BUILT_IN);

      if (!this.settings.isD7vk()) {
        values.set('ddraw', DllOverrides.BUILT_IN);
      }

      if (!this.settings.isGxvk()) {
        values.set('glide', DllOverrides.BUILT_IN);
        values.set('glide2x', DllOverrides.BUILT_IN);
        values.set('glide3x', DllOverrides.BUILT_IN);
      }
    }

    if (0 === values.size) {
      return [];
    }

    return [
      DLL_OVERRIDES_SECTION,
      ...Array.from(values.entries()).map(
        ([library, override]: [string, DllOverrides]): string =>
          `"${library}"="${WineDllOverrides.toRegistryValue(override)}"`,
      ),
    ];
  }
}
