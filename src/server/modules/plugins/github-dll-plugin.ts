import Utils from '../../helpers/utils';
import Archiver, {ArchiverEvent, type Progress} from '../archiver';
import {TaskEvent} from '../tasks/types.ts';
import type {EnvType} from '../kernels/environment';
import {KernelEvent} from '../kernels/abstract-kernel';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import WineDllOverrides, {DllOverrides} from '../kernels/wine-dll-overrides';

const RELEASES_API: string = 'https://api.github.com/repos';

/**
 * Раздел реестра Wine с DLL-оверрайдами: сюда пишут winecfg и winetricks.
 * Пустая строка перед заголовком отделяет раздел от предыдущего в общем
 * `registry.reg`.
 */
export const DLL_OVERRIDES_SECTION: string = '\n[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\n';

/**
 * Ассеты DXVK, Sarek, D7VK и GXVK упакованы в zip или tar. Остальные
 * расширения оставлены на случай, если проект сменит упаковку релиза.
 */
const RELEASE_ARCHIVE_EXTENSIONS: string[] = ['.zip', '.tar.gz', '.tgz', '.tar.xz', '.tar.zst', '.7z'];

/** Разрядность каталога внутри релизного архива. */
export enum DllArchitecture {
  X32 = 'x32',
  /** vkd3d-proton называет 32-битный каталог `x86`, а не `x32`. */
  X86 = 'x86',
  X64 = 'x64',
  ARM64X = 'arm64x',
}

export type GitHubAsset = {
  name?: string,
  browser_download_url?: string,
};

export type GitHubRelease = {
  tag_name?: string,
  assets?: GitHubAsset[],
};

export type PluginRelease = {
  version: string,
  assetUrl: string,
  filename: string,
  /** Репозиторий `owner/repo`, из которого взят релиз (у DXVK зависит от Vulkan). */
  repository: string,
};

export type PluginDllGroup = {
  architecture: DllArchitecture,
  paths: string[],
};

/**
 * Плагины, которые ProteWine ставит не через winetricks, а копированием DLL
 * из последнего GitHub-релиза: DXVK (либо DXVK-Sarek при старом Vulkan),
 * VKD3D Proton, D7VK и GXVK.
 *
 * Установка повторяет ручную инструкцию DXVK: DLL из `x64/` идут в
 * `drive_c/windows/system32` (64-битная часть prefix), DLL из `x32/` — в
 * `drive_c/windows/syswow64`. В 32-битном prefix каталога syswow64 нет —
 * тогда 32-битные DLL кладутся прямо в system32.
 *
 * DLL-оверрайды регистрируются дважды одним значением `getDllOverride()`:
 * в `WINEDLLOVERRIDES` при запуске игры (`getEnv()`) и в
 * `HKCU\Software\Wine\DllOverrides` через общий `registry.reg`
 * (`getRegistry()`), как делали winetricks и `setup_vkd3d_proton.sh`.
 */
export default abstract class GitHubDllPlugin extends AbstractPlugin {
  protected readonly template: ValueTemplate = ValueTemplate.BOOLEAN;

  /** Репозиторий в формате `owner/repo`, откуда берётся последний релиз. */
  protected abstract readonly repository: string;
  /** Имена DLL без `.dll`, которым нужен native override. */
  protected abstract readonly libraries: string[];
  /** Отдельный подкаталог кэша, чтобы архивы плагинов не смешивались. */
  protected abstract readonly cacheDirName: string;

  /**
   * Оверрайд библиотек плагина. Одно значение уходит и в `WINEDLLOVERRIDES`
   * (`Plugins.getEnv()`), и в `registry.reg` (`Plugins.applyRegistry()`),
   * поэтому окружение запуска и реестр prefix не расходятся.
   * `undefined` — оверрайд не нужен.
   */
  protected getDllOverride(): DllOverrides | undefined {
    return DllOverrides.NATIVE_BUILT_IN;
  }

  private version: string;
  private remoteVersion: string;
  private release: PluginRelease;

  public async init(): Promise<void> {
  }

  /** Включён ли пункт в настройках; реализация читает свой ключ `settings`. */
  protected abstract isEnabled(): boolean;

  /**
   * Репозиторий последнего релиза. По умолчанию постоянный `repository`;
   * DXVK переопределяет выбор пары `doitsujin/dxvk` / `dxvk-sarek` по
   * версии Vulkan.
   */
  protected async getRepository(): Promise<string> {
    return this.repository;
  }

  /**
   * Выбор ассета из релиза. По умолчанию — первый архив; DXVK переопределяет
   * выбор, когда async-сборка предлагает варианты под наборы инструкций CPU.
   */
  protected async getAsset(assets: GitHubAsset[]): Promise<GitHubAsset | undefined> {
    return assets.find((item: GitHubAsset): boolean => this.isArchiveAsset(item));
  }

  /** Строка журнала установки; у DXVK в неё добавляется выбранный репозиторий. */
  protected getInstallMessage(release: PluginRelease): string {
    return `Install "${this.name}" ${release.version}.`;
  }

  /**
   * Запись версии в метаданные. Вызывается после успешного копирования DLL;
   * DXVK дописывает сюда выбранный репозиторий.
   */
  protected async writeMetadata(release: PluginRelease): Promise<void> {
    await this.setMetadata(this.code, release.version);
  }

  /**
   * Дополнительные действия после раскладки DLL. Временный каталог ещё
   * существует, поэтому отсюда можно забрать файлы самого релиза (`dxvk.conf`).
   */
  protected async afterDllCopy(tmpDir: string, release: PluginRelease): Promise<void> {
  }

  public async isRequired(): Promise<boolean> {
    return !(!this.isEnabled() || await this.getVersion());
  }

  public async toObject(): Promise<PluginType> {
    return {
      code: this.code,
      name: this.name,
      type: this.type,
      description: this.description,
      value: this.isEnabled(),
      template: this.template,
    };
  }

  /**
   * DXVK, D7VK и GXVK используют общий `dxvk.conf`, поэтому каталоги логов и
   * кэша шейдеров те же, что у DXVK.
   */
  public async getEnv(): Promise<EnvType> {
    return {
      DXVK_CONFIG_FILE: await this.kernels.getKernel().getDxvkFile(),
      DXVK_STATE_CACHE_PATH: await this.kernels.getKernel().getCacheDir(),
      DXVK_LOG_PATH: await this.kernels.getKernel().getLogsDir(),
    };
  }

  public async setDllOverrides(): Promise<void> {
    const override: DllOverrides | undefined = this.getDllOverride();

    if (undefined === override) {
      return;
    }

    for (const library of this.libraries) {
      this.wineDllOverrides.add(library, override);
    }
  }

  /**
   * Регистрация DLL-оверрайдов в `HKEY_CURRENT_USER\Software\Wine\DllOverrides`:
   * та же запись, которую делает winecfg или winetricks. `WINEDLLOVERRIDES`
   * при запуске игры приоритетнее реестра, но реестр нужен самому prefix:
   * winecfg видит оверрайды, а игра, запущенная мимо ProteWine (напрямую
   * через wine, Steam или Lutris с этим prefix), тоже получает native DLL.
   * Только для установленного плагина: иначе реестр получил бы override на
   * DLL, которых нет в prefix.
   */
  public async getRegistry(): Promise<string[]> {
    const override: DllOverrides | undefined = this.getDllOverride();

    if (undefined === override || !await this.isInstalled()) {
      return [];
    }

    const value: string = WineDllOverrides.toRegistryValue(override);

    return [
      DLL_OVERRIDES_SECTION,
      ...this.libraries.map((library: string): string => `"${library}"="${value}"`),
    ];
  }

  /**
   * Раскладка содержимого релиза. Базовый вариант копирует все DLL по
   * разрядности и зовёт `afterDllCopy`; плагины с нестандартной структурой
   * архива (OptiScaler, dgVoodoo2) переопределяют шаг целиком.
   */
  protected async installRelease(tmpDir: string, release: PluginRelease): Promise<void> {
    const groups: PluginDllGroup[] = await this.collectDlls(tmpDir);
    await this.copyDlls(groups);
    await this.afterDllCopy(tmpDir, release);
  }

  public async install(): Promise<void> {
    // `isInstallRequired()` учитывает принудительную переустановку из Updates.
    if (!await this.isInstallRequired()) {
      return;
    }

    this.events = this.kernels.getKernel();
    this.bindEvents();

    try {
      const release: PluginRelease = await this.getRelease();
      this.onLog(KernelEvent.LOG, this.getInstallMessage(release));

      const tmpDir: string = await this.downloadRelease(release);

      try {
        await this.installRelease(tmpDir, release);
      } finally {
        await this.fs.rm(tmpDir);
      }

      await this.writeMetadata(release);
      this.version = release.version;
    } finally {
      this.unbindEvents();
    }
  }

  public async getRemoteVersion(): Promise<string> {
    if (undefined !== this.remoteVersion) {
      return this.remoteVersion;
    }

    this.remoteVersion = (await this.getRelease()).version;

    return this.remoteVersion;
  }

  public async getVersion(): Promise<string> {
    if (undefined !== this.version) {
      return this.version;
    }

    this.version = await this.getMetadata(this.code) as string;

    return this.version;
  }

  /** Версия релиза уже записана в метаданные после копирования DLL. */
  public async getLayerVersion(): Promise<string> {
    return await this.getVersion();
  }

  public async isInstalled(): Promise<boolean> {
    return Boolean(await this.getVersion());
  }

  /**
   * `clear()` вызывается перед каждой установкой плагинов. Кэш релиза тоже
   * сбрасывается: после удаления метаданных (Updates → плагин) версия должна
   * запрашиваться заново, а не браться из ответа, полученного до обновления.
   */
  public async clear(): Promise<void> {
    this.version = undefined;
    this.remoteVersion = undefined;
    this.release = undefined;
  }

  /**
   * Последний опубликованный релиз GitHub: тег и первый архивный ассет.
   * `/releases/latest` не возвращает черновики и prerelease-сборки. Кэш
   * хранит и репозиторий: у DXVK он зависит от версии Vulkan.
   */
  private async getRelease(): Promise<PluginRelease> {
    if (undefined !== this.release) {
      return this.release;
    }

    const repository: string = await this.getRepository();
    const release: GitHubRelease = await this.network.getJSON(
      `${RELEASES_API}/${repository}/releases/latest`,
    ) as GitHubRelease;

    const tag: string = String(release?.tag_name ?? '').trim();
    const assets: GitHubAsset[] = Array.isArray(release?.assets) ? release.assets : [];
    const asset: GitHubAsset | undefined = await this.getAsset(assets);

    if (!tag || !asset?.browser_download_url) {
      throw new Error(`Latest release of "${repository}" has no installable DLL archive.`);
    }

    this.release = {
      version: Utils.findVersion(tag) || tag.replace(/^v/i, ''),
      assetUrl: asset.browser_download_url,
      filename: asset.name || this.fs.basename(asset.browser_download_url),
      repository,
    };

    return this.release;
  }

  protected isArchiveAsset(asset: GitHubAsset): boolean {
    const name: string = String(asset?.name ?? asset?.browser_download_url ?? '').toLowerCase();

    return RELEASE_ARCHIVE_EXTENSIONS.some((extension: string): boolean => name.endsWith(extension));
  }

  /**
   * Скачивает архив в кэш и распаковывает во временный каталог. Временный
   * каталог удаляет вызывающий `install()` после копирования DLL.
   */
  private async downloadRelease(release: PluginRelease): Promise<string> {
    const cacheDir: string = `${await this.appFolders.getCacheDir()}/plugins/${this.cacheDirName}`;
    await this.fs.mkdir(cacheDir);

    const archivePath: string = `${cacheDir}/${release.filename}`;

    if (await this.fs.exists(archivePath)) {
      await this.fs.rm(archivePath);
    }

    await this.network.download(release.assetUrl, archivePath, (progress: Progress): void => {
      this.fireEvent(TaskEvent.PROGRESS, progress);
    });

    if (!await this.fs.exists(archivePath)) {
      throw new Error(`Downloaded archive is missing: ${archivePath}`);
    }

    const tmpDir: string = await this.fs.createTmpDir();
    const archiver: Archiver = new Archiver(this.fs, archivePath, tmpDir);
    archiver.on(ArchiverEvent.PROGRESS, (event: ArchiverEvent.PROGRESS, progress: Progress): void => {
      this.fireEvent(TaskEvent.PROGRESS, progress);
    });

    try {
      await (await archiver.unpack()).getProcess()?.wait();
    } catch (error: unknown) {
      await this.fs.rm(tmpDir);
      throw error;
    } finally {
      archiver.removeAllListeners();
    }

    if (await this.fs.exists(archivePath)) {
      await this.fs.rm(archivePath);
    }

    return tmpDir;
  }

  /**
   * Раскладывает DLL по разрядности. Каталог над файлом (`x32/`, `x64/`)
   * задаёт архитектуру; DLL из корня архива считаем 32-битными — так
   * упаковывались самые ранние сборки.
   */
  private async collectDlls(tmpDir: string): Promise<PluginDllGroup[]> {
    // `**` покрывает `x32/` и вложенный `d7vk-v2.5/x32/`; отдельный шаблон
    // нужен для архивов, где DLL лежат в корне без каталога разрядности.
    const files: Set<string> = new Set([
      ...await this.fs.glob(`${tmpDir}/**/*.dll`),
      ...await this.fs.glob(`${tmpDir}/*.dll`),
    ]);

    const groups: Map<DllArchitecture, string[]> = new Map();

    for (const path of files) {
      const architecture: DllArchitecture | undefined = this.getArchitecture(path);

      // ARM64X не устанавливаем: ProteWine работает только на Linux x86_64.
      if (undefined === architecture) {
        continue;
      }

      const paths: string[] = groups.get(architecture) ?? [];
      paths.push(path);
      groups.set(architecture, paths);
    }

    if (0 === groups.size) {
      throw new Error(`No usable DLL files found in "${this.name}" archive.`);
    }

    return [...groups.entries()].map(
      ([architecture, paths]: [DllArchitecture, string[]]): PluginDllGroup => ({architecture, paths}),
    );
  }

  private getArchitecture(path: string): DllArchitecture | undefined {
    const folder: string = this.fs.basename(this.fs.dirname(path)).toLowerCase();

    if (DllArchitecture.X64 === folder) {
      return DllArchitecture.X64;
    }

    if (DllArchitecture.X32 === folder) {
      return DllArchitecture.X32;
    }

    // vkd3d-proton собирает 32-битные DLL в каталог `x86/`.
    if (DllArchitecture.X86 === folder) {
      return DllArchitecture.X86;
    }

    if (DllArchitecture.ARM64X === folder) {
      return undefined;
    }

    // DLL из корня архива (или из незнакомого каталога) — 32-битные.
    return DllArchitecture.X32;
  }

  private async copyDlls(groups: PluginDllGroup[]): Promise<void> {
    const system32Dir: string = await this.kernels.getKernel().getSystem64Dir();
    const syswow64Dir: string = await this.kernels.getKernel().getSystem32Dir();
    const hasWow64Dir: boolean = await this.fs.isDirectory(syswow64Dir);

    for (const group of groups) {
      const is32Bit: boolean = DllArchitecture.X32 === group.architecture
        || DllArchitecture.X86 === group.architecture;

      // В 32-битном prefix каталога syswow64 нет: x64-библиотеки там
      // не загрузятся, а при копировании в system32 могли бы перекрыть
      // 32-битные (порядок групп зависит от обхода архива). Скрипт
      // vkd3d-proton в таком prefix ставит только `x86/`.
      if (!hasWow64Dir && !is32Bit) {
        continue;
      }

      const targetDir: string = is32Bit && hasWow64Dir
        ? syswow64Dir
        : system32Dir;

      await this.fs.mkdir(targetDir);

      for (const path of group.paths) {
        const dest: string = `${targetDir}/${this.fs.basename(path)}`;

        await this.fs.cp(path, dest, {overwrite: true, follow: true}, (progress: Progress): void => {
          this.fireEvent(TaskEvent.PROGRESS, progress);
        });
      }
    }
  }
}
