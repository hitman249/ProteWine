import Utils from '../../helpers/utils';
import GitHubDllPlugin, {type PluginRelease} from './github-dll-plugin';
import type {PluginType} from './abstract-plugin';

/** Репозитории, из которых ставится DXVK: обычный и Sarek для Vulkan <= 1.2. */
export enum DxvkRepository {
  DXVK = 'doitsujin/dxvk',
  SAREK = 'pythonlover02/dxvk-sarek',
}

/** Верхняя граница Vulkan API для Sarek: версии 1.2 и ниже. */
const SAREK_MAX_VULKAN_MINOR: number = 2;

/** Major-версия Vulkan API у Sarek: ветка 1.x. */
const VULKAN_MAJOR: number = 1;

/** Ветка по умолчанию, если репозиторий неизвестен. */
const DEFAULT_CONFIG_BRANCH: string = 'master';

/** Поле метаданных с выбранным репозиторием: обновление должно знать вариант. */
const SOURCE_FIELD: string = 'plugins.dxvk.source';

/** Ветка репозитория, откуда берётся `dxvk.conf`, если его нет в архиве. */
const CONFIG_BRANCHES: {[repository: string]: string} = {
  [DxvkRepository.DXVK]: DEFAULT_CONFIG_BRANCH,
  [DxvkRepository.SAREK]: 'main',
};

/** Короткие метки вариантов для пункта Updates. */
const REPOSITORY_LABELS: {[repository: string]: string} = {
  [DxvkRepository.DXVK]: 'DXVK',
  [DxvkRepository.SAREK]: 'Sarek',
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
   */
  protected readonly libraries: string[] = ['d3d8', 'd3d9', 'd3d10core', 'd3d11', 'dxgi'];

  private source: DxvkRepository;

  protected isEnabled(): boolean {
    return this.settings.isDxvk();
  }

  /**
   * Версия Vulkan проверяется перед установкой: DXVK 2.x/3.x требует Vulkan
   * 1.3, поэтому на драйверах с API 1.2 и ниже ставится DXVK-Sarek.
   */
  protected async getRepository(): Promise<string> {
    return await this.getSource();
  }

  protected getInstallMessage(release: PluginRelease): string {
    const label: string = REPOSITORY_LABELS[release.repository] || release.repository;

    return `Install "${this.name}" ${release.version} (${label}).`;
  }

  /** Версия и выбранный репозиторий пишутся вместе: Updates сравнивает оба. */
  protected async writeMetadata(release: PluginRelease): Promise<void> {
    await super.writeMetadata(release);
    await this.setMetadata(SOURCE_FIELD, release.repository);
  }

  /**
   * Конфиг DXVK есть в архиве Sarek; у upstream-релиза его нет, поэтому файл
   * скачивается из той же ветки репозитория. Пользовательский `dxvk.conf` не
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

  /**
   * Вариант сборки изменился относительно текущего Vulkan: установлен Sarek,
   * а драйвер уже умеет 1.3+ (или наоборот). `Updates` должен переустановить
   * плагин, даже если номера версий случайно совпали.
   */
  public async isVariantChanged(): Promise<boolean> {
    return (await this.getInstalledRepository()) !== await this.getSource();
  }

  /** Метка установленного варианта для пункта Updates (`1.14.1 (Sarek)`). */
  public async getVersionLabel(): Promise<string> {
    const version: string = await this.getVersion();
    const repository: DxvkRepository | undefined = await this.getInstalledRepository();

    return repository ? `${version} (${REPOSITORY_LABELS[repository] || repository})` : version;
  }

  /** Метка варианта, который будет установлен при обновлении. */
  public async getRemoteVersionLabel(): Promise<string> {
    const version: string = await this.getRemoteVersion();
    const repository: DxvkRepository = await this.getSource();

    return `${version} (${REPOSITORY_LABELS[repository] || repository})`;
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
    this.source = this.isLegacyVulkan(vulkan) ? DxvkRepository.SAREK : DxvkRepository.DXVK;

    console.log(`[ProteWine] DXVK source: ${this.source} (Vulkan ${vulkan || 'unknown'})`);

    return this.source;
  }

  /**
   * `1.2` и ниже — Sarek. Сравниваются только major/minor: патч-версия API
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
   * `dxvk.conf` берётся из распакованного релиза; если его там нет (upstream),
   * скачивается из ветки того же репозитория. Ошибка сети не валит установку:
   * файл конфигурации необязателен.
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
