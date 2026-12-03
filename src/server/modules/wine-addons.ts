import {AbstractModule} from './abstract-module';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import type Network from './network';
import type Settings from './settings';
import type Kernels from './kernels';
import type {EnvType} from './kernels/environment';
import type {Progress} from './archiver';
import Utils from '../helpers/utils';

/**
 * Wine сам устанавливает Mono и Gecko при инициализации prefix: wine.inf
 * регистрирует mscoree.dll и mshtml.dll, а их DllRegisterServer запускает
 * appwiz.cpl. Если MSI нет локально, appwiz показывает модальное окно
 * «Wine Mono/Gecko Installer» и ждёт нажатия Install — автоматическая
 * инициализация зависает.
 *
 * Wine ищет готовые MSI в следующих местах (dlls/appwiz.cpl/addons.c):
 *  - $WINEDATADIR/mono|gecko/<file> (в переносимом дереве это
 *    <wineDir>/share/wine/mono|gecko) и /usr/share/wine, /opt/wine;
 *  - $WINE_HOST_XDG_CACHE_HOME/wine/<file>.
 *
 * Поэтому addon-файлы скачиваются заранее в <cache>/wine с проверкой SHA-256
 * из appwiz.cpl. Тогда wineboot устанавливает их без окна и без участия
 * пользователя.
 */
export enum WineAddonKind {
  MONO = 'mono',
  GECKO = 'gecko',
}

/** Окно appwiz появляется только когда mscoree/mshtml не отключены. */
export const WINE_ADDONS_DISABLED_ENV: EnvType = {
  WINEDLLOVERRIDES: 'mscoree=;mshtml=',
};

const CACHE_SUBDIR: string = 'wine';
const MONO_REPOSITORY: string = 'wine-mono';
const GECKO_REPOSITORY: string = 'wine-gecko';
const DOWNLOAD_BASE_URL: string = 'https://dl.winehq.org/wine';
const APPWIZ_FILE: string = 'appwiz.cpl';
const HASH_LENGTH: number = 64;

export type WineAddonPackage = {
  kind: WineAddonKind,
  version: string,
  filename: string,
  url: string,
};

export default class WineAddons extends AbstractModule {
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly network: Network;
  private readonly settings: Settings;
  private readonly kernels: Kernels;

  constructor(appFolders: AppFolders, fs: FileSystem, network: Network, settings: Settings, kernels: Kernels) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.network = network;
    this.settings = settings;
    this.kernels = kernels;
  }

  public async init(): Promise<void> {
  }

  /**
   * Гарантирует, что все включённые в настройках addon'ы лежат в кэше Wine.
   * Возвращает false, если подготовить их не удалось: вызывающий код должен
   * подавить окна appwiz через WINE_ADDONS_DISABLED_ENV, иначе инициализация
   * prefix может ждать пользователя бесконечно.
   */
  public async prepare(onProgress?: (progress: Progress) => void): Promise<boolean> {
    const kinds: WineAddonKind[] = this.getEnabledKinds();

    if (0 === kinds.length) {
      return true;
    }

    const wineDir: string = await this.kernels.getKernel().findWineDir();
    const appwizFiles: string[] = await this.getAppwizFiles(wineDir);

    if (0 === appwizFiles.length) {
      console.error(`[ProteWine] ${APPWIZ_FILE} not found in ${wineDir}, Mono/Gecko cannot be installed automatically.`);
      return false;
    }

    // x86_64 и i386 appwiz перечисляют один и тот же mono-x86; ключ по
    // имени файла убирает повторные проверки кэша и скачивания.
    const packages: Map<string, WineAddonPackage> = new Map();
    const hashes: Set<string> = new Set();

    for (const path of appwizFiles) {
      const bytes: Uint8Array = await this.fs.fileGetContentsBuffer(path);
      // Имена MSI в appwiz.cpl — широкие строки (UTF-16LE), SHA-256 — ASCII.
      const wideText: string = await core.text.decode(bytes, 'utf-16le');
      const asciiText: string = await core.text.decode(bytes, 'latin1');

      for (const addon of this.parsePackages(wideText)) {
        packages.set(addon.filename, addon);
      }

      for (const hash of this.parseHashes(asciiText)) {
        hashes.add(hash);
      }
    }

    const required: WineAddonPackage[] = this.selectPackages([...packages.values()], kinds);
    const missing: WineAddonKind[] = kinds.filter((kind: WineAddonKind): boolean => !required.some(
      (addon: WineAddonPackage): boolean => addon.kind === kind,
    ));

    if (0 < missing.length) {
      console.error(`[ProteWine] appwiz.cpl does not list enabled Wine addons: ${missing.join(', ')}.`);
      return false;
    }

    const cacheDir: string = await this.getCacheDir();

    if (!await this.fs.mkdir(cacheDir)) {
      console.error(`[ProteWine] cannot create Wine addon cache ${cacheDir}.`);
      return false;
    }

    let complete: boolean = true;

    for (const addon of required) {
      if (await this.findLocalPackage(wineDir, addon)) {
        continue;
      }

      const path: string = `${cacheDir}/${addon.filename}`;

      if (await this.isValidCachedPackage(path, hashes)) {
        continue;
      }

      if (await this.fs.exists(path)) {
        // Битый/чужой файл Wine всё равно удалит по несовпадению SHA.
        await this.fs.rm(path);
      }

      if (!await this.downloadPackage(addon, path, hashes, onProgress)) {
        complete = false;
      }
    }

    // У каждой версии Wine свои mono/gecko. MSI прежнего runner'а больше не
    // нужны: оставляем только файлы, которые требует текущий appwiz.cpl.
    await this.pruneCache(cacheDir, required);

    return complete;
  }

  public async getCacheDir(): Promise<string> {
    return `${await this.appFolders.getCacheDir()}/${CACHE_SUBDIR}`;
  }

  private async pruneCache(cacheDir: string, required: WineAddonPackage[]): Promise<void> {
    const keep: Set<string> = new Set(required.map((addon: WineAddonPackage): string => addon.filename));
    const files: string[] = await this.fs.glob(`${cacheDir}/*.msi`);

    for (const path of files) {
      const filename: string = this.fs.basename(path);

      if (!keep.has(filename)) {
        await this.fs.rm(path);
        console.log(`[ProteWine] removed stale Wine addon ${filename}.`);
      }
    }
  }

  private getEnabledKinds(): WineAddonKind[] {
    const kinds: WineAddonKind[] = [];

    if (this.settings.isMono()) {
      kinds.push(WineAddonKind.MONO);
    }

    if (this.settings.isGecko()) {
      kinds.push(WineAddonKind.GECKO);
    }

    return kinds;
  }

  private async getAppwizFiles(wineDir: string): Promise<string[]> {
    const patterns: string[] = [
      `${wineDir}/lib/wine/*/${APPWIZ_FILE}`,
      `${wineDir}/lib64/wine/*/${APPWIZ_FILE}`,
    ];

    const files: string[] = [];

    for (const pattern of patterns) {
      files.push(...await this.fs.glob(pattern));
    }

    return files;
  }

  private parsePackages(text: string): WineAddonPackage[] {
    const packages: WineAddonPackage[] = [];
    const seen: Set<string> = new Set();

    for (const match of text.matchAll(/wine-(mono|gecko)-([\w.]+)-([\w]+)\.msi/g)) {
      const filename: string = match[0];

      if (seen.has(filename)) {
        continue;
      }

      seen.add(filename);

      const kind: WineAddonKind = WineAddonKind.MONO === match[1] ? WineAddonKind.MONO : WineAddonKind.GECKO;
      const version: string = match[2];
      const repository: string = WineAddonKind.MONO === kind ? MONO_REPOSITORY : GECKO_REPOSITORY;

      packages.push({
        kind,
        version,
        filename,
        url: `${DOWNLOAD_BASE_URL}/${repository}/${version}/${filename}`,
      });
    }

    return packages;
  }

  /**
   * SHA-256 в appwiz.cpl хранится ASCII-строкой рядом с другими строками.
   * Широкие строки после latin1-декодирования содержат NUL между символами,
   * поэтому максимальный hex-run ровно в 64 символа — это хэш.
   */
  private parseHashes(text: string): string[] {
    const hashes: string[] = [];

    for (const match of text.matchAll(/[0-9a-f]+/g)) {
      if (HASH_LENGTH === match[0].length) {
        hashes.push(match[0]);
      }
    }

    return hashes;
  }

  private selectPackages(packages: WineAddonPackage[], kinds: WineAddonKind[]): WineAddonPackage[] {
    const result: WineAddonPackage[] = [];

    for (const kind of kinds) {
      // На win64 нужно несколько вариантов: 64-битный appwiz ставит
      // mono-x86 и gecko-x86_64, 32-битный (wow64) — mono-x86 и gecko-x86.
      result.push(...packages.filter((addon: WineAddonPackage): boolean => addon.kind === kind));
    }

    return result;
  }

  /**
   * Wine проверяет эти каталоги раньше кэша и ставит найденный MSI без окна.
   * Для обычного Wine wineDir — корень сборки, для Proton — его files/.
   */
  private async findLocalPackage(wineDir: string, addon: WineAddonPackage): Promise<string | undefined> {
    const subdir: string = addon.kind;
    const paths: string[] = [
      `${wineDir}/share/wine/${subdir}/${addon.filename}`,
      `/usr/share/wine/${subdir}/${addon.filename}`,
      `/opt/wine/${subdir}/${addon.filename}`,
    ];

    for (const path of paths) {
      if (await this.fs.exists(path)) {
        return path;
      }
    }

    return undefined;
  }

  private async isValidCachedPackage(path: string, hashes: Set<string>): Promise<boolean> {
    if (!await this.fs.exists(path)) {
      return false;
    }

    if (0 === hashes.size) {
      return true;
    }

    try {
      return hashes.has(await this.fs.getSha256File(path));
    } catch (error: unknown) {
      console.error(`[ProteWine] cannot verify Wine addon ${path}:`, Utils.formatError(error));
      return false;
    }
  }

  private async downloadPackage(
    addon: WineAddonPackage,
    path: string,
    hashes: Set<string>,
    onProgress?: (progress: Progress) => void,
  ): Promise<boolean> {
    try {
      await this.network.download(addon.url, path, onProgress);

      if (!await this.fs.exists(path)) {
        throw new Error('downloaded file is missing');
      }

      if (0 < hashes.size && !hashes.has(await this.fs.getSha256File(path))) {
        await this.fs.rm(path);
        throw new Error(`SHA-256 mismatch for ${addon.url}`);
      }

      return true;
    } catch (error: unknown) {
      if (await this.fs.exists(path)) {
        await this.fs.rm(path);
      }

      console.error(`[ProteWine] Wine addon download failed (${addon.filename}):`, Utils.formatError(error));
      return false;
    }
  }
}
