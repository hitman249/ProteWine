import Utils from '../helpers/utils';
import {AbstractModule} from './abstract-module';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import type Network from './network';
import type {Progress} from './archiver';
import type Command from './command';
import type {App} from '../app';
import packageInfo from '../../../package.json';
import {TaskEvent} from './tasks/types.ts';

type ReleaseAsset = {
  name?: string,
  browser_download_url?: string,
};

type ReleaseInfo = {
  tag_name?: string,
  draft?: boolean,
  prerelease?: boolean,
  assets?: ReleaseAsset[],
};

/** AppImage релиза публикуется под именем `start` (как в старом проекте). */
const UPDATE_ASSET_NAME: string = 'start';
const UPDATE_ASSET_EXTENSION: string = '.AppImage';
/** Сигнатура ELF: ассет обязан быть исполняемым файлом, а не HTML-страницей ошибки. */
const ELF_MAGIC: string = '7f454c46';

export default class Update extends AbstractModule {
  private readonly version: string = packageInfo.version;
  private readonly api: string = 'https://api.github.com/repos/hitman249/ProteWine/releases';
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly network: Network;
  private readonly command: Command;
  private readonly app: App;

  /** Список релизов кэшируется только при успешном ответе GitHub API. */
  private releases: ReleaseInfo[] | undefined;
  /** Самый свежий релиз по semver; `undefined`, пока список не получен. */
  private release: ReleaseInfo | undefined;

  constructor(appFolders: AppFolders, fs: FileSystem, network: Network, command: Command, app: App) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.network = network;
    this.command = command;
    this.app = app;
  }

  public async init(): Promise<any> {
    const bins: string[] = ['unzstd', 'zstd', 'unzip', 'wrestool', 'icotool', 'diff'];
    const libs64: string[] = ['libunwind.so', 'libunwind.so.1', 'libunwind.so.1.0', 'libunwind.so.8', 'libunwind.so.8.0.1'];

    for await (const bin of bins) {
      const path: string = `${await this.appFolders.getBinDir()}/${bin}`;

      if (!await this.fs.exists(path)) {
        const binPath: string = await this.command.exec(`command -v ${bin}`);

        if (binPath) {
          await this.fs.cp(binPath, path, {follow: true});

          if (await this.fs.exists(path)) {
            await this.fs.chmod(path);
          }
        } else {
          await this.downloadRepoBinFile(bin);
        }
      } else {
        await this.fs.chmod(path);
      }
    }

    for await (const lib of libs64) {
      const path: string = `${await this.appFolders.getLib64Dir()}/${lib}`;

      if (!await this.fs.exists(path)) {
        await this.downloadRepoLib64File(lib);
      }
    }
  }

  public async downloadSquashFuse(progress: (value: Progress) => void): Promise<void> {
    const url: string = this.network.getRepo('/bin/squashfuse');
    const path: string = await this.appFolders.getSquashFuseFile();

    if (!(await this.fs.exists(path)) || (await this.fs.size(path)) !== 548328) {
      await this.network.download(url, path, progress);

      if (await this.fs.exists(path)) {
        await this.fs.chmod(path);
      }
    }
  }

  public async downloadDosbox(progress: (value: Progress) => void): Promise<void> {
    const url: string = this.network.getRepo('/bin/dosbox');
    const path: string = await this.appFolders.getDosboxFile();

    if (!(await this.fs.exists(path)) || (await this.fs.size(path)) !== 2776552) {
      await this.network.download(url, path, progress);

      if (await this.fs.exists(path)) {
        await this.fs.chmod(path);
      }
    }
  }

  public async downloadFuseIso(progress: (value: Progress) => void): Promise<void> {
    return this.downloadRepoBinFile('fuseiso', progress);
  }

  public async downloadCabExtract(progress?: (value: Progress) => void): Promise<void> {
    return this.downloadRepoBinFile('cabextract', progress);
  }

  public async downloadBar(progress?: (value: Progress) => void): Promise<void> {
    return this.downloadRepoBinFile('bar', progress);
  }

  public async downloadLinkInfo(progress?: (value: Progress) => void): Promise<void> {
    return this.downloadRepoBinFile('lnkinfo', progress);
  }

  public async downloadRepoBinFile(file: string, progress?: (value: Progress) => void): Promise<void> {
    const url: string = this.network.getRepo(`/bin/${file}`);
    const path: string = `${await this.appFolders.getBinDir()}/${file}`;

    if (!await this.fs.exists(path)) {
      await this.network.download(url, path, progress);

      if (await this.fs.exists(path)) {
        await this.fs.chmod(path);
      }
    }
  }

  public async downloadRepoLib64File(file: string, progress?: (value: Progress) => void): Promise<void> {
    const url: string = this.network.getRepo(`/bin/lib64/${file}`);
    const lib64: string = await this.appFolders.getLib64Dir();
    const path: string = `${lib64}/${file}`;

    if (!await this.fs.exists(lib64)) {
      await this.fs.mkdir(lib64);
    }

    if (!await this.fs.exists(path)) {
      await this.network.download(url, path, progress);
    }
  }

  public getVersion(): string {
    return this.version;
  }

  /** Список релизов GitHub; сбой сети не кэшируется, чтобы следующая попытка шла в сеть. */
  private async getReleases(): Promise<ReleaseInfo[]> {
    if (undefined !== this.releases) {
      return this.releases;
    }

    try {
      const data: unknown = await this.network.getJSON(this.api);

      if (!Array.isArray(data)) {
        return [];
      }

      this.releases = (data as ReleaseInfo[]).filter((release: ReleaseInfo): boolean => {
        return !release.draft && !release.prerelease && Boolean(this.normalizeVersion(release.tag_name));
      });
    } catch (error: unknown) {
      console.error('[update] failed to fetch releases:', Utils.formatError(error));
      return [];
    }

    return this.releases;
  }

  private normalizeVersion(tag: string | undefined): string {
    return String(tag ?? '').trim().replace(/^v/i, '');
  }

  /**
   * Самый свежий релиз по числовому сравнению версий, а не по порядку ответа
   * API: порядок задан датой публикации, поэтому prerelease/draft и откат
   * версии не должны попасть в выбор.
   */
  private async getLatestRelease(): Promise<ReleaseInfo | undefined> {
    if (undefined !== this.release) {
      return this.release;
    }

    const releases: ReleaseInfo[] = await this.getReleases();

    for (const release of releases) {
      const isLatest: boolean = !this.release
        || Utils.compareVersions(this.normalizeVersion(release.tag_name), this.normalizeVersion(this.release.tag_name)) > 0;

      if (isLatest) {
        this.release = release;
      }
    }

    return this.release;
  }

  public async getRemoteVersion(): Promise<string> {
    const release: ReleaseInfo | undefined = await this.getLatestRelease();
    return this.normalizeVersion(release?.tag_name);
  }

  /**
   * Обновление предлагается только при строгом старшинстве релиза.
   * Совпадающие версии и релиз старее установленного дают `false`:
   * в репозитории сейчас лежит 1.0.24, а установлена 1.0.25 — откат не нужен.
   */
  public async isUpdateAvailable(): Promise<boolean> {
    const remoteVersion: string = await this.getRemoteVersion();

    return Boolean(remoteVersion) && Utils.compareVersions(remoteVersion, this.version) > 0;
  }

  /** В dev-запуске подменять нечего: исполняемый файл принадлежит bun/node. */
  public async isSelfUpdateSupported(): Promise<boolean> {
    return Boolean(await this.appFolders.getSelfFile());
  }

  /**
   * Ассет обновления: `start` из старого проекта либо AppImage нового. Варианты
   * под arm64 отфильтрованы — сборка приложения только x86_64.
   */
  private async getUpdateAsset(): Promise<ReleaseAsset | undefined> {
    const release: ReleaseInfo | undefined = await this.getLatestRelease();
    const assets: ReleaseAsset[] = release?.assets ?? [];

    const candidates: ReleaseAsset[] = assets.filter((asset: ReleaseAsset): boolean => {
      const name: string = String(asset.name ?? '');
      return Boolean(asset.browser_download_url) && !Utils.includes(name, ['arm64', 'aarch64']);
    });

    return candidates.find((asset: ReleaseAsset): boolean => UPDATE_ASSET_NAME === asset.name)
      ?? candidates.find((asset: ReleaseAsset): boolean => Utils.endsWith(asset.name ?? '', UPDATE_ASSET_EXTENSION));
  }

  /** Экранирование пути для POSIX shell: одинарные кавычки внутри пути закрываются и открываются заново. */
  private shellQuote(value: string): string {
    return `'${value.replace(/'/g, "'\\''")}'`;
  }

  /**
   * Скрипт подмены. Приложение запускает его отсоединённым процессом (setsid),
   * поэтому он переживает выход приложения. Ожидание по PID, а не таймаут:
   * подмена происходит ровно после остановки wine/prefix, сколько бы она ни длилась.
   */
  private buildUpdateScript(selfFile: string, updateFile: string, scriptFile: string, logFile: string): string {
    const pid: number = core.os.getPid();

    return `#!/usr/bin/env sh
# Подменяет запущенное приложение скачанной сборкой и запускает её заново.
set -u

processPid=${pid}
targetFile=${this.shellQuote(selfFile)}
updateFile=${this.shellQuote(updateFile)}
scriptFile=${this.shellQuote(scriptFile)}
logFile=${this.shellQuote(logFile)}

exec >> "$logFile" 2>&1

echo "$(date '+%Y-%m-%d %H:%M:%S') update started: $updateFile -> $targetFile"

# Ждём завершения приложения: новый экземпляр не должен подняться раньше,
# чем старый отпустит prefix, wine и смонтированные образы.
while kill -0 "$processPid" 2>/dev/null; do
  sleep 1
done

echo "$(date '+%Y-%m-%d %H:%M:%S') application exited"

# rename поверх файла атомарно заменяет его, даже если старый ещё открыт на запись.
mv -f "$updateFile" "$targetFile"
chmod +x "$targetFile"

rm -f "$scriptFile"
echo "$(date '+%Y-%m-%d %H:%M:%S') starting $targetFile"
"$targetFile" &
`;
  }

  public async updateSelf(): Promise<void> {
    this.fireEvent(TaskEvent.RUN, 'Start self updating..');

    try {
      await this.performSelfUpdate();
    } catch (error: unknown) {
      this.fireEvent(TaskEvent.ERROR, Utils.formatError(error));
      this.fireEvent(TaskEvent.EXIT);
    }
  }

  private async performSelfUpdate(): Promise<void> {
    const selfFile: string = await this.appFolders.getSelfFile();

    if (!selfFile) {
      this.fireEvent(TaskEvent.LOG, 'Self-update is unavailable for a development run (bun/node).');
      this.fireEvent(TaskEvent.EXIT);
      return;
    }

    if (!await this.fs.exists(selfFile)) {
      this.fireEvent(TaskEvent.LOG, `Application file not found: ${selfFile}`);
      this.fireEvent(TaskEvent.EXIT);
      return;
    }

    const remoteVersion: string = await this.getRemoteVersion();

    if (!remoteVersion) {
      this.fireEvent(TaskEvent.LOG, 'Failed to read the latest release version.');
      this.fireEvent(TaskEvent.EXIT);
      return;
    }

    if (Utils.compareVersions(remoteVersion, this.version) <= 0) {
      this.fireEvent(TaskEvent.LOG, `The latest version is installed (${this.version}), no update required.`);
      this.fireEvent(TaskEvent.EXIT);
      return;
    }

    const asset: ReleaseAsset | undefined = await this.getUpdateAsset();

    if (!asset || !asset.browser_download_url) {
      this.fireEvent(TaskEvent.LOG, 'No update asset found in the latest release.');
      this.fireEvent(TaskEvent.EXIT);
      return;
    }

    const cacheDir: string = await this.appFolders.getCacheDir();
    const updateFile: string = `${cacheDir}/${await this.appFolders.getStartFilename()}`;
    const scriptFile: string = `${cacheDir}/update.sh`;
    const logFile: string = `${cacheDir}/update.log`;

    this.fireEvent(TaskEvent.LOG, `Updating ${this.version} -> ${remoteVersion}`);
    this.fireEvent(TaskEvent.LOG, asset.browser_download_url);

    if (await this.fs.exists(updateFile)) {
      await this.fs.rm(updateFile);
    }

    if (await this.fs.exists(scriptFile)) {
      await this.fs.rm(scriptFile);
    }

    const progress = (value: Progress): void => this.fireEvent(TaskEvent.PROGRESS, value);
    await this.network.download(asset.browser_download_url, updateFile, progress);

    if (!await this.fs.exists(updateFile)) {
      this.fireEvent(TaskEvent.LOG, 'Failed to download update.');
      this.fireEvent(TaskEvent.EXIT);
      return;
    }

    const magic: string = await this.command.exec(`od -An -tx1 -N4 ${this.shellQuote(updateFile)}`);

    if (ELF_MAGIC !== magic.replace(/\s+/g, '')) {
      await this.fs.rm(updateFile);
      this.fireEvent(TaskEvent.LOG, 'Downloaded asset is not an executable file.');
      this.fireEvent(TaskEvent.EXIT);
      return;
    }

    await this.fs.filePutContents(scriptFile, this.buildUpdateScript(selfFile, updateFile, scriptFile, logFile));
    await this.fs.chmod(scriptFile);

    if (!await this.fs.exists(scriptFile)) {
      this.fireEvent(TaskEvent.LOG, 'Failed to create the update script.');
      this.fireEvent(TaskEvent.EXIT);
      return;
    }

    // setsid внутри core.process.spawn: скрипт переживает выход приложения.
    await core.process.spawn('sh', [scriptFile], {detached: true});

    this.fireEvent(TaskEvent.LOG, 'Success.');
    this.fireEvent(TaskEvent.LOG, 'Restart ProteWine.');
    this.fireEvent(TaskEvent.EXIT);

    await this.app.getHost().quit();
  }
}
