import _ from 'lodash';
import Utils from '../../helpers/utils';
import type AppFolders from '../app-folders';
import type FileSystem from '../file-system';
import type Command from '../command';
import type System from '../system';
import type Network from '../network';
import type {Progress} from '../archiver';
import type {CoreProgress, CoreStat} from '../../../types/core';

/**
 * Steam Linux Runtime: контейнер, без которого Proton не запускается.
 *
 * Proton (`proton` script) требует переменную `STEAM_COMPAT_CLIENT_INSTALL_PATH`
 * и библиотеки runtime'а: вне контейнера wine не находит `libfreetype.so.6` для
 * win32u и драйвер winex11 не загружается (`nodrv_CreateWindow`). Поэтому все
 * команды Proton оборачиваются в `<runtime>/run -- <cmd>`.
 *
 * Конкретный runtime определяется по `require_tool_appid` из
 * `wine/toolmanifest.vdf` — Proton GE 11 собирается под SteamRT 4.0
 * (appid 4183110, Python 3.13), а sniper 3.0 (appid 1628350, Python 3.9)
 * падает на `from typing import Self` при импорте `vulkan.py`.
 */
export enum SteamRuntimeSuite {
  SCOUT = 'scout',
  SOLDIER = 'soldier',
  SNIPER = 'sniper',
  SNIPER_ARM64 = 'sniper-arm64',
  STEAMRT4 = 'steamrt4',
  STEAMRT4_ARM64 = 'steamrt4-arm64',
  STEAMRT5 = 'steamrt5',
  STEAMRT5_ARM64 = 'steamrt5-arm64',
}

/** appid инструмента Steam, который требует `toolmanifest.vdf`. */
export enum SteamRuntimeTool {
  SCOUT = '1070560',
  SOLDIER = '1391110',
  SNIPER = '1628350',
  SNIPER_ARM64 = '3810310',
  STEAMRT4 = '4183110',
  STEAMRT4_ARM64 = '4185400',
  STEAMRT5 = '4185420',
  STEAMRT5_ARM64 = '4185440',
}

const TOOL_SUITES: {[toolId: string]: SteamRuntimeSuite} = {
  [SteamRuntimeTool.SCOUT]: SteamRuntimeSuite.SCOUT,
  [SteamRuntimeTool.SOLDIER]: SteamRuntimeSuite.SOLDIER,
  [SteamRuntimeTool.SNIPER]: SteamRuntimeSuite.SNIPER,
  [SteamRuntimeTool.SNIPER_ARM64]: SteamRuntimeSuite.SNIPER_ARM64,
  [SteamRuntimeTool.STEAMRT4]: SteamRuntimeSuite.STEAMRT4,
  [SteamRuntimeTool.STEAMRT4_ARM64]: SteamRuntimeSuite.STEAMRT4_ARM64,
  [SteamRuntimeTool.STEAMRT5]: SteamRuntimeSuite.STEAMRT5,
  [SteamRuntimeTool.STEAMRT5_ARM64]: SteamRuntimeSuite.STEAMRT5_ARM64,
};

/** Явный override пути к контейнеру; нужен, если runtime лежит вне `<root>/bin`. */
const STEAMRT_ENV: string = 'PROTEWINE_STEAMRT';

/** Управляемый каталог приложения: `~/.local/share/ProteWine/steamrt`. */
const STEAMRT_MANAGED_DIR: string = '/.local/share/ProteWine/steamrt';

/** Официальный публичный репозиторий образов Steam Runtime. */
const STEAMRT_IMAGE_BASE: string = 'https://repo.steampowered.com';
const STEAMRT_IMAGE_CHANNEL: string = 'latest-public-stable';
const STEAMRT_CHECKSUMS: string = 'SHA256SUMS';
const STEAMRT_ARCHIVE_ATTEMPTS: number = 3;

type SteamRuntimeImage = {
  repository: string,
  archive: string,
};

/**
 * DepotDownloader для appid 4183110 работает только с аккаунтом Steam:
 * anonymous login получает "App 4183110 is not available from this account"
 * (приложение `ownersonly`). Valve публикует тот же образ контейнера на
 * repo.steampowered.com; оттуда он скачивается без Steam-клиента и логина.
 *
 * Для scout (`steamrt`) и steamrt5 публичных образов в этом репозитории нет:
 * такие суиты остаются на установке через Steam-клиент.
 */
const SUITE_IMAGES: {[suite: string]: SteamRuntimeImage} = {
  [SteamRuntimeSuite.SOLDIER]: {
    repository: 'steamrt2',
    archive: 'SteamLinuxRuntime_soldier.tar.xz',
  },
  [SteamRuntimeSuite.SNIPER]: {
    repository: 'steamrt3',
    archive: 'SteamLinuxRuntime_sniper.tar.xz',
  },
  [SteamRuntimeSuite.SNIPER_ARM64]: {
    repository: 'steamrt3',
    archive: 'SteamLinuxRuntime_sniper.tar.xz',
  },
  [SteamRuntimeSuite.STEAMRT4]: {
    repository: 'steamrt4',
    archive: 'SteamLinuxRuntime_4.tar.xz',
  },
  [SteamRuntimeSuite.STEAMRT4_ARM64]: {
    repository: 'steamrt4',
    archive: 'SteamLinuxRuntime_4-arm64.tar.xz',
  },
};

/**
 * В `VERSIONS.txt` arm64-образы названы базовым суитом (`steamrt4`), а не
 * `steamrt4-arm64`. Поэтому строка версии проверяется по базовому имени.
 */
const SUITE_VERSION_NAMES: {[suite: string]: SteamRuntimeSuite} = {
  [SteamRuntimeSuite.SNIPER_ARM64]: SteamRuntimeSuite.SNIPER,
  [SteamRuntimeSuite.STEAMRT4_ARM64]: SteamRuntimeSuite.STEAMRT4,
  [SteamRuntimeSuite.STEAMRT5_ARM64]: SteamRuntimeSuite.STEAMRT5,
};

export default class SteamRuntime {
  /**
   * Общий lock установки между экземплярами контейнера: при смене kernel
   * создаётся новый `SteamRuntime`, но скачивание одного суита не должно
   * идти дважды в один и тот же архив.
   */
  private static readonly INSTALLS: Map<string, Promise<boolean>> = new Map();

  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly system: System;
  private readonly command: Command;
  private readonly network: Network;

  private toolId: string | undefined;
  private suite: SteamRuntimeSuite | null | undefined;
  private path: string | undefined;
  private lastDownloadPercent: number | undefined;
  private lastExtractPercent: number | undefined;

  constructor(appFolders: AppFolders, fs: FileSystem, system: System, command: Command, network: Network) {
    this.appFolders = appFolders;
    this.fs = fs;
    this.system = system;
    this.command = command;
    this.network = network;
  }

  /**
   * Здесь контейнер только разрешается. Скачивание запускает `App.startup()`
   * через `Tasks.installSteamRuntime()`: прогресс установки должен идти
   * событиями задания в попап, а не молча в консоль. `getCmd()` по-прежнему
   * ждёт общий `SteamRuntime.INSTALLS`, поэтому запуск Proton не обгоняет
   * установку контейнера.
   */
  public async init(): Promise<void> {
    await this.resolve();
  }

  /**
   * Разрешение ленивое и повторяемое: каталог `wine/` появляется позже, чем
   * создаётся kernel, а пользователь может доустановить контейнер во время
   * работы. Кэшируются только tool id и найденный путь; путь перепроверяется
   * при каждом `resolve()`, поэтому удалённый runtime не остаётся «найденным».
   */
  public async resolve(): Promise<void> {
    if (undefined === this.toolId) {
      const toolId: string | undefined = await this.readToolId();

      if (undefined !== toolId) {
        this.toolId = toolId;
      }
    }

    if (undefined === this.toolId) {
      return;
    }

    if (undefined === this.suite) {
      this.suite = this.toolId ? TOOL_SUITES[this.toolId] ?? null : null;
    }

    if (!this.suite) {
      return;
    }

    // Кэшированный путь мог исчезнуть или перестать быть нужным суитом:
    // только тогда ищем заново (Steam мог доустановить контейнер, или
    // managed-каталог появился после фонового скачивания).
    if (undefined !== this.path && await this.isRuntimeOfSuite(this.path, this.suite)) {
      return;
    }

    this.path = undefined;

    const found: string | null = await this.findRuntime();

    if (found) {
      this.path = found;
    }
  }

  private async readToolId(): Promise<string | undefined> {
    const manifest: string = `${await this.appFolders.getWineDir()}/toolmanifest.vdf`;

    if (!await this.fs.isFile(manifest)) {
      return undefined;
    }

    const contents: string = await this.fs.fileGetContents(manifest);
    const match: RegExpMatchArray | null = contents.match(/"require_tool_appid"\s+"(\d+)"/);

    // Манифест есть, но контейнер не требуется (обычная сборка Wine).
    return match ? match[1] : '';
  }

  /** Каталоги-кандидаты: переносимый `<root>/bin/<suite>` и Steam-клиент. */
  private async getCandidates(): Promise<string[]> {
    const candidates: string[] = [];
    const override: string | undefined = core.env.get(STEAMRT_ENV);

    if (override) {
      candidates.push(core.path.resolve(override));
    }

    const root: string = await this.appFolders.getRootDir();
    candidates.push(`${root}/bin/${this.suite}`);
    candidates.push(`${root}/${this.suite}`);

    const home: string = await this.system.getHomeDir();

    // Скачанный приложением контейнер кладётся в отдельный подкаталог суита:
    // так steamrt4 и sniper могут сосуществовать без перезаписи.
    candidates.push(`${home}${STEAMRT_MANAGED_DIR}/${this.suite}`);

    const steamDirs: string[] = [
      `${home}/.steam/steam`,
      `${home}/.local/share/Steam`,
    ];

    for (const steamDir of steamDirs) {
      const common: string = `${steamDir}/steamapps/common`;

      if (!await this.fs.isDirectory(common)) {
        continue;
      }

      // Имена каталогов runtime'ов Valve меняет между релизами, поэтому
      // проверяем содержимое `VERSIONS.txt`, а не только имя папки.
      const dirs: string[] = await this.fs.glob(`${common}/SteamLinuxRuntime*`);

      for (const dir of dirs) {
        candidates.push(_.trimEnd(dir, '/'));
      }
    }

    return candidates;
  }

  private async findRuntime(): Promise<string | null> {
    if (!this.suite) {
      return null;
    }

    for (const candidate of await this.getCandidates()) {
      if (await this.isRuntimeOfSuite(candidate, this.suite)) {
        return candidate;
      }
    }

    return null;
  }

  /**
   * Готовность контейнера: есть исполняемый `run` и `VERSIONS.txt`, в котором
   * runtime назван нужной версией (`steamrt4`, `sniper`, `soldier`, `scout`).
   */
  private async isRuntimeOfSuite(path: string, suite: SteamRuntimeSuite): Promise<boolean> {
    if (!await this.fs.isDirectory(path)) {
      return false;
    }

    const runFile: string = `${path}/run`;
    const versionsFile: string = `${path}/VERSIONS.txt`;

    if (!await this.fs.isFile(runFile) || !await this.fs.isFile(versionsFile)) {
      return false;
    }

    const stat: CoreStat = await core.fs.stat(runFile);

    if (0 === (stat.mode & 0o111)) {
      return false;
    }

    const versions: string = await this.fs.fileGetContents(versionsFile);
    const lines: string[] = versions.split('\n');
    const versionSuite: SteamRuntimeSuite = SUITE_VERSION_NAMES[suite] ?? suite;

    for (const line of lines) {
      if (0 === line.indexOf('#')) {
        continue;
      }

      const chunks: string[] = line.split('\t');

      if (chunks.length < 4) {
        continue;
      }

      if (chunks[0] === versionSuite && chunks[2] === versionSuite) {
        return true;
      }
    }

    return false;
  }

  public async exists(): Promise<boolean> {
    if (undefined === this.path || !this.suite) {
      return false;
    }

    return await this.isRuntimeOfSuite(this.path, this.suite);
  }

  /** Нужен ли контейнер: Proton с известным `require_tool_appid`. */
  public async isRequired(): Promise<boolean> {
    await this.resolve();

    return Boolean(this.suite);
  }

  /**
   * Возвращает `true`, если контейнер готов. Ошибки скачивания логируются и
   * не вылетают из `install()`: отсутствующий runtime даст явную ошибку уже в
   * `getCmd()`, а не сорвёт инициализацию остальных модулей.
   *
   * `onProgress` — это тот же поток прогресса, что у скачивания Wine/Proton:
   * `download` с байтами, затем `extract` по сжатому архиву. Коллбек получает
   * задания `Tasks.installSteamRuntime()`, попап рисует его полосой.
   */
  public async install(onProgress?: (value: Progress) => void): Promise<boolean> {
    await this.resolve();

    if (!this.suite) {
      return false;
    }

    const key: string = this.suite;
    const shared: Promise<boolean> | undefined = SteamRuntime.INSTALLS.get(key);

    if (shared) {
      const result: boolean = await shared;

      // Другой экземпляр уже мог скачать контейнер: подхватываем путь из
      // managed-каталога, не запуская второй архив.
      await this.resolve();

      return result && await this.exists();
    }

    const promise: Promise<boolean> = this.installOnce(onProgress).catch((error: unknown): boolean => {
      console.error('[steam-runtime] install failed:', Utils.formatError(error));
      return false;
    });

    SteamRuntime.INSTALLS.set(key, promise);
    promise.then((): void => {
      SteamRuntime.INSTALLS.delete(key);
    });

    return await promise;
  }

  private async installOnce(onProgress?: (value: Progress) => void): Promise<boolean> {
    await this.resolve();

    if (!this.suite || !this.toolId) {
      return false;
    }

    if (await this.exists()) {
      return true;
    }

    try {
      await this.download(onProgress);
    } catch (error: unknown) {
      console.error(`[steam-runtime] ${this.suite} image download failed:`, Utils.formatError(error));
    }

    if (await this.exists()) {
      return true;
    }

    if (await this.system.existsCommand('steam')) {
      console.log(`[steam-runtime] falling back to Steam: steam://install/${this.toolId}`);
      await this.command.exec(`steam steam://install/${this.toolId} &`);
    }

    return false;
  }

  /**
   * Скачивание из публичного репозитория Valve: архив содержит каталог
   * `SteamLinuxRuntime_*`, который переносится в `steamrt/<suite>`.
   */
  private async download(onProgress?: (value: Progress) => void): Promise<void> {
    if (!this.suite) {
      throw new Error('Steam runtime suite is not resolved');
    }

    const image: SteamRuntimeImage = SUITE_IMAGES[this.suite];

    if (!image) {
      throw new Error(`No public Valve image for Steam runtime ${this.suite}; Steam client is required.`);
    }

    const home: string = await this.system.getHomeDir();
    const managed: string = `${home}${STEAMRT_MANAGED_DIR}`;
    const target: string = `${managed}/${this.suite}`;
    const archive: string = `${managed}/${image.archive}`;
    const work: string = `${managed}/.extract-${this.suite}-${Utils.rand(100000, 999999)}`;
    const archiveUrl: string = `${STEAMRT_IMAGE_BASE}/${image.repository}/images/${STEAMRT_IMAGE_CHANNEL}/${image.archive}`;

    if (!await this.fs.mkdir(managed)) {
      throw new Error(`Cannot create Steam runtime directory: ${managed}`);
    }

    // Битый контейнер не должен перекрывать свежескачанный.
    if (await this.fs.exists(target)) {
      await this.fs.rm(target);
    }

    try {
      console.log(`[steam-runtime] downloading ${this.suite}: ${archiveUrl}`);
      await this.downloadArchive(archiveUrl, archive, image.archive, onProgress);
      await this.verifyChecksum(image, archive);

      // Остатки прерванного распаковывания не должны попасть в свежий runtime.
      if (await this.fs.exists(work)) {
        await this.fs.rm(work);
      }

      if (!await this.fs.mkdir(work)) {
        throw new Error(`Cannot create extraction directory: ${work}`);
      }

      console.log(`[steam-runtime] extracting ${image.archive}`);
      await core.archive.extract(archive, work, (progress: CoreProgress): void => {
        this.logExtractProgress(image.archive, progress);
        onProgress?.(this.toExtractProgress(image.archive, progress));
      });

      const extracted: string | null = await this.findExtracted(work);

      if (!extracted) {
        throw new Error(`${image.archive} does not contain Steam runtime ${this.suite}`);
      }

      await this.fs.mv(extracted, target, {overwrite: true});

      if (!await this.isRuntimeOfSuite(target, this.suite)) {
        throw new Error(`Extracted Steam runtime ${this.suite} is incomplete: ${target}`);
      }

      this.path = target;
      console.log(`[steam-runtime] ready: ${target}`);
    } finally {
      await this.fs.rm(archive);
      await this.fs.rm(work);
    }
  }

  private async downloadArchive(
    url: string,
    path: string,
    name: string,
    onProgress?: (value: Progress) => void,
  ): Promise<void> {
    let lastError: unknown;

    for (let attempt: number = 1; attempt <= STEAMRT_ARCHIVE_ATTEMPTS; attempt++) {
      try {
        await this.network.download(url, path, (progress: Progress): void => {
          this.logDownloadProgress(name, progress);
          onProgress?.(progress);
        });
        return;
      } catch (error: unknown) {
        lastError = error;
        console.error(
          `[steam-runtime] download attempt ${attempt}/${STEAMRT_ARCHIVE_ATTEMPTS} failed:`,
          Utils.formatError(error),
        );

        if (await this.fs.exists(path)) {
          await this.fs.rm(path);
        }
      }
    }

    throw new Error(
      `Steam runtime download failed after ${STEAMRT_ARCHIVE_ATTEMPTS} attempts: ${Utils.formatError(lastError)}`,
    );
  }

  /** Проверка целостности архива по официальному `SHA256SUMS`. */
  private async verifyChecksum(image: SteamRuntimeImage, archive: string): Promise<void> {
    const url: string = `${STEAMRT_IMAGE_BASE}/${image.repository}/images/${STEAMRT_IMAGE_CHANNEL}/${STEAMRT_CHECKSUMS}`;
    const contents: string = await this.network.get(url);
    const expected: string | undefined = this.parseChecksum(contents, image.archive);

    if (!expected) {
      throw new Error(`${STEAMRT_CHECKSUMS} for ${image.repository} does not list ${image.archive}`);
    }

    const actual: string = await this.fs.getSha256File(archive);

    if (actual !== expected) {
      throw new Error(`SHA-256 mismatch for ${image.archive}: expected ${expected}, got ${actual}`);
    }

    console.log(`[steam-runtime] SHA-256 verified: ${image.archive}`);
  }

  /** Строки `SHA256SUMS`: `<hash> *<file>` или `<hash> <file>`. */
  private parseChecksum(contents: string, archive: string): string | undefined {
    for (const line of contents.split('\n')) {
      const chunks: string[] = line.trim().split(/\s+/);

      if (2 > chunks.length) {
        continue;
      }

      const name: string = _.trimStart(chunks[1] ?? '', '*');

      if (name === archive) {
        return chunks[0];
      }
    }

    return undefined;
  }

  /**
   * Внутри архива один каталог `SteamLinuxRuntime_*`. Нативный tar сохраняет
   * режимы, но на всякий случай восстанавливаем executable-бит у `run`
   * до проверки готовности.
   */
  private async findExtracted(work: string): Promise<string | null> {
    if (!this.suite) {
      return null;
    }

    const paths: string[] = await this.fs.glob(`${work}/SteamLinuxRuntime*`);

    for (const path of paths) {
      const dir: string = _.trimEnd(path, '/');
      const runFile: string = `${dir}/run`;

      if (await this.fs.isFile(runFile)) {
        const stat: CoreStat = await core.fs.stat(runFile);

        if (0 === (stat.mode & 0o111)) {
          await core.fs.chmod(runFile);
        }
      }

      if (await this.isRuntimeOfSuite(dir, this.suite)) {
        return dir;
      }
    }

    return null;
  }

  /**
   * Консольный лог квантован по проценту: полоса в попапе обновляется на
   * каждом событии, а журнал процесса не должен получать сотню строк на
   * один и тот же процент.
   */
  private logDownloadProgress(name: string, progress: Progress): void {
    const percent: number = Math.floor(progress.progress ?? 0);
    const lastPercent: number = Math.floor(this.lastDownloadPercent ?? -1);

    this.lastDownloadPercent = percent;

    if (percent === lastPercent) {
      return;
    }

    console.log(
      `[steam-runtime] download ${name}: ${percent}% ` +
      `(${Utils.convertBytes(progress.transferredBytes ?? 0)} / ${Utils.convertBytes(progress.totalBytes ?? 0)})`,
    );
  }

  private logExtractProgress(name: string, progress: CoreProgress): void {
    const percent: number = Math.floor(progress.progress ?? 0);
    const lastPercent: number = Math.floor(this.lastExtractPercent ?? -1);

    this.lastExtractPercent = percent;

    if (percent === lastPercent) {
      return;
    }

    console.log(`[steam-runtime] extract ${name}: ${percent}%`);
  }

  /** Прогресс распаковки приводится к тому же виду, что у Wine/Proton. */
  private toExtractProgress(name: string, progress: CoreProgress): Progress {
    const totalBytes: number = progress.totalBytes ?? 0;
    const transferredBytes: number = progress.transferredBytes ?? 0;
    const source: string = progress.path ?? name;

    return {
      success: progress.success ?? false,
      progress: progress.progress ?? 0,
      totalBytes,
      transferredBytes,
      totalBytesFormatted: Utils.convertBytes(totalBytes),
      transferredBytesFormatted: Utils.convertBytes(transferredBytes),
      itemsCount: progress.itemsCount ?? 0,
      itemsComplete: progress.itemsComplete ?? 0,
      path: source,
      // `Archiver` для tar тоже подписывает распаковку именем архива, а не
      // каждого распакованного файла: иначе журнал забивается тысячами строк.
      name: this.fs.basename(source),
      event: 'extract',
    } as Progress;
  }

  public async getPath(): Promise<string | null> {
    await this.resolve();

    return this.path ?? null;
  }

  /** Имя суита для сообщений задания (`steamrt4`, `sniper`, ...). */
  public async getSuite(): Promise<SteamRuntimeSuite | null> {
    await this.resolve();

    return this.suite ?? null;
  }

  public async getCmd(cmd: string): Promise<string> {
    await this.resolve();

    // Запуск Proton обязан ждать фоновую установку, иначе `run` ещё не готов
    // и приложение запустит игру в голом Wine.
    if (!await this.exists()) {
      await this.install();
      await this.resolve();
    }

    if (undefined === this.path || !this.suite || !await this.exists()) {
      const root: string = await this.appFolders.getRootDir();
      const home: string = await this.system.getHomeDir();
      const suite: string = this.suite ?? 'unknown';

      throw new Error(
        `Steam runtime ${suite} не найден (steam://install/${this.toolId || '?'}). ` +
        `Установите контейнер в Steam или положите его в ${root}/bin/${suite} ` +
        `либо в ${home}${STEAMRT_MANAGED_DIR}/${suite}.`
      );
    }

    return `"${this.path}/run" -- ${cmd}`;
  }
}
