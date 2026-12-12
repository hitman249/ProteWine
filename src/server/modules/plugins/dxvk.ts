import Utils from '../../helpers/utils';
import GitHubDllPlugin, {type GitHubAsset, type PluginRelease} from './github-dll-plugin';
import {ValueTemplate, type PluginType} from './abstract-plugin';
import {CpuVendor, type CpuFeatures} from '../system';

/**
 * Репозитории, из которых ставится DXVK: upstream и Sarek для обычной
 * установки, SAO и GPLALL — async-сборки Digger1955.
 */
export enum DxvkRepository {
  DXVK = 'doitsujin/dxvk',
  SAREK = 'pythonlover02/dxvk-sarek',
  SAO = 'Digger1955/dxvk-sao',
  GPLALL = 'Digger1955/dxvk-gplall',
}

/**
 * Вариант async-сборки под набор инструкций CPU. Все GCC-сборки Digger1955
 * собраны с `-march=x86-64` (SSE2) или `-march=x86-64-v2` (SSE4.2);
 * `-mtune=intel`/`-mtune=generic`/`-mtune=skylake`/`-mtune=znver3` меняет
 * только планирование инструкций, поэтому SSE4.2-варианты не требуют AVX2.
 * MSVC-варианты (в том числе AVX2) не используются: им нужен MSVCRT в prefix.
 */
export enum DxvkCpuVariant {
  SSE2 = 'sse2',
  SSE42_INTEL = 'sse4.2-intel',
  SSE42_AMD = 'sse4.2-amd',
}

/** Верхняя граница Vulkan API для старых сборок (Sarek и SAO): версии 1.2 и ниже. */
const SAREK_MAX_VULKAN_MINOR: number = 2;

/** Major-версия Vulkan API у старых сборок: ветка 1.x. */
const VULKAN_MAJOR: number = 1;

/** Ветка по умолчанию, если репозиторий неизвестен. */
const DEFAULT_CONFIG_BRANCH: string = 'master';

/** Поле метаданных с выбранным репозиторием: обновление должно знать вариант. */
const SOURCE_FIELD: string = 'plugins.dxvk.source';

/** Поле метаданных с вариантом async-сборки под набор инструкций CPU. */
const CPU_FIELD: string = 'plugins.dxvk.cpu';

/** Версия Vulkan, по которой выбран вариант: видно, почему стоит SAO/Sarek. */
const VULKAN_FIELD: string = 'plugins.dxvk.vulkan';

/** Ветка репозитория, откуда берётся `dxvk.conf`, если его нет в архиве. */
const CONFIG_BRANCHES: {[repository: string]: string} = {
  [DxvkRepository.DXVK]: DEFAULT_CONFIG_BRANCH,
  [DxvkRepository.SAREK]: 'main',
  [DxvkRepository.SAO]: DEFAULT_CONFIG_BRANCH,
  [DxvkRepository.GPLALL]: DEFAULT_CONFIG_BRANCH,
};

/** Короткие метки вариантов для пункта Updates. */
const REPOSITORY_LABELS: {[repository: string]: string} = {
  [DxvkRepository.DXVK]: 'DXVK',
  [DxvkRepository.SAREK]: 'Sarek',
  [DxvkRepository.SAO]: 'SAO',
  [DxvkRepository.GPLALL]: 'GPLALL',
};

/** Метки наборов инструкций в строке обновления (`1.11.1 (SAO/SSE4.2 Intel)`). */
const CPU_VARIANT_LABELS: {[variant: string]: string} = {
  [DxvkCpuVariant.SSE2]: 'SSE2',
  [DxvkCpuVariant.SSE42_INTEL]: 'SSE4.2 Intel',
  [DxvkCpuVariant.SSE42_AMD]: 'SSE4.2 AMD',
};

/**
 * Маркер ассета async-сборки под выбранный вариант. Имена различаются между
 * репозиториями: у SAO AMD-вариант называется `GENERIC`, у GPLALL — `ZEN3`.
 */
const ASYNC_ASSET_MARKERS: {[repository: string]: {[variant: string]: string}} = {
  [DxvkRepository.SAO]: {
    [DxvkCpuVariant.SSE2]: 'SSE2-O3-LTO',
    [DxvkCpuVariant.SSE42_INTEL]: 'SSE4.2-O3-LTO-INTEL',
    [DxvkCpuVariant.SSE42_AMD]: 'SSE4.2-O3-LTO-GENERIC',
  },
  [DxvkRepository.GPLALL]: {
    [DxvkCpuVariant.SSE2]: 'SSE2-O3-LTO',
    [DxvkCpuVariant.SSE42_INTEL]: 'SSE4.2-O3-LTO-SKYLAKE',
    [DxvkCpuVariant.SSE42_AMD]: 'SSE4.2-O3-LTO-ZEN3',
  },
};

export default class Dxvk extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.dxvk';
  protected readonly name: string = 'DXVK';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Vulkan-based implementation of D3D9, D3D10 and D3D11';
  protected readonly repository: string = DxvkRepository.DXVK;
  protected readonly cacheDirName: string = 'dxvk';
  /**
   * DLL из `x64/` идут в system32, из `x32/` — в syswow64. `ddraw.dll`
   * DXVK-Sarek тоже копируется, но override ему не ставится: официальная
   * инструкция DXVK добавляет native только для этих пяти библиотек.
   * Базовый `GitHubDllPlugin` регистрирует их в реестре с тем же значением
   * (`native,builtin`), что уходит в `WINEDLLOVERRIDES`.
   */
  protected readonly libraries: string[] = ['d3d8', 'd3d9', 'd3d10core', 'd3d11', 'dxgi'];

  private source: DxvkRepository;
  private cpuVariant: DxvkCpuVariant;

  protected isEnabled(): boolean {
    return this.settings.isDxvk();
  }

  /**
   * В одном пункте три режима: Enable (обычная сборка), Enable & Async
   * (SAO/GPLALL) и Disable. Значение режима хранится в `plugins.dxvk`, поэтому
   * выбрать и установить одновременно обе версии DXVK нельзя.
   */
  public async toObject(): Promise<PluginType> {
    return {
      code: this.code,
      name: this.name,
      type: this.type,
      description: this.description,
      value: this.settings.getDxvkMode(),
      template: ValueTemplate.DXVK_MODE,
    };
  }

  /**
   * Переустановка нужна не только при пустой версии: выбранный вариант мог
   * измениться после включения async, обновления драйвера (версия Vulkan) или
   * смены наборов инструкций CPU. В этом случае DLL из prefix заменяются даже
   * при совпадающем номере версии.
   */
  public async isRequired(): Promise<boolean> {
    if (!this.isEnabled()) {
      return false;
    }

    if (!await this.getVersion()) {
      return true;
    }

    return await this.isVariantChanged();
  }

  /**
   * Версия Vulkan проверяется перед установкой: DXVK 2.x/3.x требует Vulkan
   * 1.3, поэтому на драйверах с API 1.2 и ниже ставится DXVK-Sarek, а у
   * async-сборок — SAO вместо GPLALL.
   */
  protected async getRepository(): Promise<string> {
    return await this.getSource();
  }

  /**
   * Ассет релиза. У обычных сборок это единственный архив, у async-сборок
   * релиз предлагает варианты под наборы инструкций CPU — нужный выбирается
   * по `getCpuVariant()`.
   */
  protected async getAsset(assets: GitHubAsset[]): Promise<GitHubAsset | undefined> {
    const repository: DxvkRepository = await this.getSource();

    if (!this.isAsyncRepository(repository)) {
      return await super.getAsset(assets);
    }

    return this.selectAsyncAsset(assets, repository, await this.getCpuVariant());
  }

  protected getInstallMessage(release: PluginRelease): string {
    const label: string = this.getVariantLabel(release.repository, this.cpuVariant);

    return `Install "${this.name}" ${release.version} (${label}).`;
  }

  /**
   * Версия, репозиторий, вариант CPU и версия Vulkan пишутся вместе:
   * `Updates` сравнивает вариант и переустанавливает плагин, даже если номер
   * версии совпал.
   */
  protected async writeMetadata(release: PluginRelease): Promise<void> {
    await super.writeMetadata(release);
    await this.setMetadata(SOURCE_FIELD, release.repository);

    if (this.isAsyncRepository(release.repository)) {
      await this.setMetadata(CPU_FIELD, await this.getCpuVariant());
    } else {
      await this.setMetadata(CPU_FIELD, '');
    }

    await this.setMetadata(VULKAN_FIELD, await this.app.getDriver().getVulkanVersion());
  }

  /**
   * Конфиг DXVK есть в архиве Sarek; у остальных сборок его нет, поэтому файл
   * скачивается из ветки того же репозитория. Пользовательский `dxvk.conf` не
   * перезаписывается. Ссылка в prefix нужна, потому что `DXVK_CONFIG_FILE`
   * указывает на него.
   */
  protected async afterDllCopy(tmpDir: string, release: PluginRelease): Promise<void> {
    const configPath: string = await this.appFolders.getDxvkConfFile();

    if (!await this.fs.exists(configPath)) {
      await this.installConfig(configPath, tmpDir, release.repository);
    }

    if (await this.fs.exists(configPath)) {
      const configPathByPrefix: string = await this.kernels.getKernel().getDxvkFile();

      if (!await this.fs.exists(configPathByPrefix)) {
        await this.fs.lnOfRoot(configPath, configPathByPrefix);
      }
    }
  }

  /** Репозиторий, из которого DXVK установлен сейчас; `undefined` у старых установок. */
  public async getInstalledRepository(): Promise<DxvkRepository | undefined> {
    const value: string | boolean | number | undefined = await this.getMetadata(SOURCE_FIELD);

    if ('string' !== typeof value || !value) {
      return undefined;
    }

    return Object.values(DxvkRepository).includes(value as DxvkRepository)
      ? value as DxvkRepository
      : undefined;
  }

  /** Вариант CPU у установленной async-сборки; пусто у обычных DXVK/Sarek. */
  public async getInstalledCpuVariant(): Promise<DxvkCpuVariant | undefined> {
    const value: string | boolean | number | undefined = await this.getMetadata(CPU_FIELD);

    if ('string' !== typeof value || !value) {
      return undefined;
    }

    return Object.values(DxvkCpuVariant).includes(value as DxvkCpuVariant)
      ? value as DxvkCpuVariant
      : undefined;
  }

  /**
   * Вариант сборки изменился относительно текущих Vulkan и CPU: установлен
   * Sarek, а драйвер уже умеет 1.3+ (или наоборот), либо async-сборка собрана
   * под другой набор инструкций. `Updates` должен переустановить плагин, даже
   * если номера версий случайно совпали.
   */
  public async isVariantChanged(): Promise<boolean> {
    const source: DxvkRepository = await this.getSource();
    const installed: DxvkRepository | undefined = await this.getInstalledRepository();

    if (installed !== source) {
      return true;
    }

    if (!this.isAsyncRepository(source)) {
      return false;
    }

    return (await this.getInstalledCpuVariant()) !== await this.getCpuVariant();
  }

  /** Метка установленного варианта для пункта Updates (`1.14.1 (Sarek)`). */
  public async getVersionLabel(): Promise<string> {
    const version: string = await this.getVersion();
    const repository: DxvkRepository | undefined = await this.getInstalledRepository();

    return repository
      ? `${version} (${this.getVariantLabel(repository, await this.getInstalledCpuVariant())})`
      : version;
  }

  /** Метка варианта, который будет установлен при обновлении. */
  public async getRemoteVersionLabel(): Promise<string> {
    const version: string = await this.getRemoteVersion();
    const repository: DxvkRepository = await this.getSource();
    const cpuVariant: DxvkCpuVariant | undefined = this.isAsyncRepository(repository)
      ? await this.getCpuVariant()
      : undefined;

    return `${version} (${this.getVariantLabel(repository, cpuVariant)})`;
  }

  /**
   * `clear()` вызывается перед установкой и перед обновлением: выбранный
   * вариант нельзя кешировать между ними, потому что версия Vulkan (драйвер
   * обновлён) и наборы инструкций CPU могли измениться после первого расчёта.
   */
  public async clear(): Promise<void> {
    await super.clear();
    this.source = undefined;
    this.cpuVariant = undefined;
  }

  /**
   * Источник выбирается один раз по ICD-манифестам Vulkan (`Driver` берёт
   * версию API без `vulkaninfo`). Пустая версия считается современной:
   * доказательств, что драйвер старее 1.3, нет.
   */
  private async getSource(): Promise<DxvkRepository> {
    if (undefined !== this.source) {
      return this.source;
    }

    const vulkan: string = await this.app.getDriver().getVulkanVersion();
    const legacy: boolean = this.isLegacyVulkan(vulkan);
    const asyncEnabled: boolean = this.settings.isDxvkAsync();

    if (asyncEnabled) {
      this.source = legacy ? DxvkRepository.SAO : DxvkRepository.GPLALL;
    } else {
      this.source = legacy ? DxvkRepository.SAREK : DxvkRepository.DXVK;
    }

    console.log(`[ProteWine] DXVK source: ${this.source} (Vulkan ${vulkan || 'unknown'})`);

    return this.source;
  }

  /**
   * Вариант сборки по набору инструкций CPU: без SSE4.2 — базовая SSE2-сборка,
   * с SSE4.2 — вариант с планированием под Intel или AMD. Остальные
   * производители считаются AMD-профилем: у SAO это `GENERIC`, то есть
   * безопасная сборка без привязки к вендору.
   */
  private async getCpuVariant(): Promise<DxvkCpuVariant> {
    if (undefined !== this.cpuVariant) {
      return this.cpuVariant;
    }

    const features: CpuFeatures = await this.system.getCpuFeatures();

    if (!features.sse42) {
      this.cpuVariant = DxvkCpuVariant.SSE2;
    } else {
      this.cpuVariant = CpuVendor.INTEL === features.vendor
        ? DxvkCpuVariant.SSE42_INTEL
        : DxvkCpuVariant.SSE42_AMD;
    }

    console.log(
      `[ProteWine] DXVK CPU variant: ${this.cpuVariant} (${features.vendor}, sse4.2: ${features.sse42})`,
    );

    return this.cpuVariant;
  }

  /** Async-сборки Digger1955 различаются по набору инструкций и версии Vulkan. */
  private isAsyncRepository(repository: string): boolean {
    return DxvkRepository.SAO === repository || DxvkRepository.GPLALL === repository;
  }

  /** Метка варианта: `DXVK`, `Sarek`, `SAO/SSE4.2 Intel`, `GPLALL/SSE2`. */
  private getVariantLabel(repository: string, cpuVariant?: DxvkCpuVariant): string {
    const label: string = REPOSITORY_LABELS[repository] || repository;

    if (!this.isAsyncRepository(repository) || !cpuVariant) {
      return label;
    }

    return `${label}/${CPU_VARIANT_LABELS[cpuVariant] || cpuVariant}`;
  }

  /**
   * Ассет async-сборки под выбранный вариант CPU. Берутся только GCC-сборки
   * (`.zip` с DLL в `x32/` и `x64/`): они не требуют MSVCRT, в отличие от
   * MSVC. Архивы исходников и Native-`.tar.gz` отбрасываются. Если нужного
   * варианта в релизе нет, остаётся SSE2-сборка — самая совместимая.
   */
  private selectAsyncAsset(
    assets: GitHubAsset[],
    repository: string,
    cpuVariant: DxvkCpuVariant,
  ): GitHubAsset | undefined {
    const markers: {[variant: string]: string} = ASYNC_ASSET_MARKERS[repository] || {};
    const candidates: GitHubAsset[] = assets.filter(
      (asset: GitHubAsset): boolean => this.isGccZipAsset(asset),
    );

    const preferred: GitHubAsset | undefined = candidates.find(
      (asset: GitHubAsset): boolean => this.hasMark(asset, markers[cpuVariant]),
    );

    if (preferred) {
      return preferred;
    }

    const baseline: GitHubAsset | undefined = candidates.find(
      (asset: GitHubAsset): boolean => this.hasMark(asset, markers[DxvkCpuVariant.SSE2]),
    );

    return baseline || candidates[0];
  }

  /** Имя ассета; у GitHub оно всегда есть, путь — резерв. */
  private getAssetName(asset: GitHubAsset): string {
    return String(asset?.name ?? asset?.browser_download_url ?? '');
  }

  /** Сборки Digger1955 для Linux/Wine: GCC-архив с DLL, а не исходники. */
  private isGccZipAsset(asset: GitHubAsset): boolean {
    const name: string = this.getAssetName(asset).toLowerCase();

    return name.endsWith('.zip') && name.includes('gcc') && !name.includes('source');
  }

  private hasMark(asset: GitHubAsset, marker: string | undefined): boolean {
    if (!marker) {
      return false;
    }

    return this.getAssetName(asset).toLowerCase().includes(marker.toLowerCase());
  }

  /**
   * `1.2` и ниже — Sarek/SAO. Сравниваются только major/minor: патч-версия API
   * (`1.2.189`) не делает драйвер совместимым с DXVK 2.x/3.x.
   */
  private isLegacyVulkan(version: string): boolean {
    const match: RegExpMatchArray | null = version.trim().match(/^(\d+)(?:\.(\d+))?/);

    if (!match) {
      return false;
    }

    const major: number = parseInt(match[1], 10);
    const minor: number = parseInt(match[2] ?? '0', 10);

    return major < VULKAN_MAJOR || (VULKAN_MAJOR === major && minor <= SAREK_MAX_VULKAN_MINOR);
  }

  /**
   * `dxvk.conf` берётся из распакованного релиза; если его там нет (upstream и
   * async-сборки), скачивается из ветки того же репозитория. Ошибка сети не
   * валит установку: файл конфигурации необязателен.
   */
  private async installConfig(configPath: string, tmpDir: string, repository: string): Promise<void> {
    const archived: Set<string> = new Set([
      ...await this.fs.glob(`${tmpDir}/**/dxvk.conf`),
      ...await this.fs.glob(`${tmpDir}/dxvk.conf`),
    ]);
    const archivedConfig: string | undefined = [...archived][0];

    if (archivedConfig) {
      await this.fs.cp(archivedConfig, configPath, {overwrite: true});
      return;
    }

    const branch: string = CONFIG_BRANCHES[repository] || DEFAULT_CONFIG_BRANCH;
    const url: string = `https://raw.githubusercontent.com/${repository}/${branch}/dxvk.conf`;

    try {
      const configText: string = await this.network.get(url);

      if (configText) {
        await this.fs.filePutContents(configPath, configText);
      }
    } catch (error: unknown) {
      console.error(`[ProteWine] dxvk.conf download failed: ${url}:`, Utils.formatError(error));
    }
  }
}
