import _ from 'lodash';
import FileSystem from './file-system';
import {AbstractModule} from './abstract-module';
import type Settings from './settings';

export default class AppFolders extends AbstractModule {
  private readonly fs: FileSystem;
  private folders: string[];

  private rootDir: string;
  private binDir: string = '/bin';
  private lib64Dir: string = '/bin/lib64';
  private linkInfoFile: string = '/bin/lnkinfo';
  private winetricksFile: string = '/bin/winetricks';
  private squashfuseFile: string = '/bin/squashfuse';
  private mksquashfsFile: string = '/bin/mksquashfs';
  private barFile: string = '/bin/bar';
  private dosboxFile: string = '/bin/dosbox';
  private fuseisoFile: string = '/bin/fuseiso';
  private cabextractFile: string = '/bin/cabextract';
  private shareDir: string = '/bin/share';
  private dataDir: string = '/data';
  private gamesDir: string = '/data/games';
  private gamesFile: string = '/data/games.squashfs';
  private savesDir: string = '/data/saves';
  private configsDir: string = '/data/configs';
  private configsGamesDir: string = '/data/configs/games';
  private dxvkConfFile: string = '/data/configs/dxvk.conf';
  private dosboxConfFile: string = '/data/configs/dosbox.conf';
  private dosboxRuLangFile: string = '/data/configs/russian.txt';
  private vkBasaltConfFile: string = '/data/configs/vkBasalt.conf';
  private mangohudDir: string = '/bin/mangohud';
  private mangohudCacheDir: string = '/data/cache/mangohud';
  private mangohudConfFile: string = '/data/configs/MangoHud.conf';
  private mangohudTestConfFile: string = '/data/cache/MangoHud-test.conf';
  private cacheDir: string = '/data/cache';
  private implicitLayerDir: string = '/data/cache/implicit_layer.d';
  private runPidFile: string = '/data/cache/run.pid';
  private resolutionsFile: string = '/data/cache/resolutions.json';
  private logsDir: string = '/data/logs';
  private logFileManager: string = '/data/logs/filemanager.log';
  private logFileConfig: string = '/data/logs/config.log';
  private logFileProton: string = '/data/logs/proton.log';
  private logFileVkBasalt: string = '/data/logs/vkBasalt.log';
  private layersDir: string = '/data/layers';
  private buildDir: string = '/build';
  private prefixDir: string = '/prefix';
  private wineDir: string = '/wine';
  private wineFile: string = '/wine.squashfs';
  private protonFile: string = '/wine/proton';

  constructor() {
    super();
    this.fs = new FileSystem(this);
  }

  public async init(): Promise<any> {
    await this.getFolders();
  }

  private async getFolders(): Promise<string[]> {
    if (undefined === this.folders) {
      this.folders = [
        await this.getRootDir(),
        await this.getBinDir(),
        await this.getLib64Dir(),
        await this.getDataDir(),
        await this.getLogsDir(),
        await this.getCacheDir(),
        await this.getConfigsDir(),
        await this.getConfigsGamesDir(),
        await this.getShareDir(),
        await this.getGamesDir(),
        await this.getLayersDir(),
      ];
    }

    return this.folders;
  }

  public getFileSystem(): FileSystem {
    return this.fs;
  }

  public async create(): Promise<void> {
    if (await this.isCreated()) {
      return;
    }

    const folders: string[] = await this.getFolders();

    for await (const folder of folders) {
      if (!await this.fs.exists(folder)) {
        await this.fs.mkdir(folder);
      }
    }

    const settings: Settings = globalThis.$app.getSettings();
    await settings.save();
  }

  public async isCreated(): Promise<boolean> {
    return (await this.fs.exists(await this.getDataDir())) && await this.fs.exists(await this.getBinDir());
  }

  /**
   * Dev-запуск (`bun app.ts` / `node`): исполняемый файл принадлежит Node/Bun,
   * а не приложению. Такой процесс нельзя ни брать за корень данных, ни
   * подменять при самообновлении.
   */
  private isDevelopmentRun(): boolean {
    const executable: string = core.path.basename(core.os.getExecPath()).toLowerCase();
    return ['bun', 'bun.exe', 'node', 'node.exe'].includes(executable);
  }

  public async getRootDir(): Promise<string> {
    if (undefined !== this.rootDir) {
      return this.rootDir;
    }

    const override: string = core.env.get('PROTEWINE_ROOT');

    if (override) {
      this.rootDir = core.path.resolve(override);
    } else if (core.env.get('APPIMAGE')) {
      // Данные лежат рядом с самим AppImage, а не рядом с точкой монтирования.
      this.rootDir = core.path.dirname(core.path.resolve(core.env.get('APPIMAGE') ?? ''));
    } else if (this.isDevelopmentRun()) {
      this.rootDir = core.folders.getCwd();
    } else {
      // Собранный бинарь сам является переносимым корнем: данные рядом с ним.
      this.rootDir = core.path.dirname(core.path.resolve(core.os.getExecPath()));
    }

    return this.rootDir;
  }

  public async getStartFilename(): Promise<string> {
    return 'start';
  }

  public async getStartFile(): Promise<string> {
    const startFile: string = `${await this.getRootDir()}/start`;

    if (await this.fs.exists(startFile)) {
      return startFile;
    }

    // У dev-запуска нет переносимого `start`, поэтому ярлык указывает на
    // рантайм, который исполняет этот код.
    return core.os.getExecPath();
  }

  /**
   * Файл, который подменяется при самообновлении: AppImage на диске или
   * собранный бинарь. `APPIMAGE` указывает на сам файл, а не на точку
   * монтирования squashfs, поэтому подмена идёт по нему. В dev-запуске
   * обновлять нечего — возвращается пустая строка.
   */
  public async getSelfFile(): Promise<string> {
    const appImage: string | undefined = core.env.get('APPIMAGE');

    if (appImage) {
      return core.path.resolve(appImage);
    }

    if (this.isDevelopmentRun()) {
      return '';
    }

    return core.path.resolve(core.os.getExecPath());
  }

  public async getBinDir(): Promise<string> {
    return await this.getRootDir() + this.binDir;
  }

  public async getLib64Dir(): Promise<string> {
    return await this.getRootDir() + this.lib64Dir;
  }

  public async getShareDir(): Promise<string> {
    return await this.getRootDir() + this.shareDir;
  }

  public async getDataDir(): Promise<string> {
    return await this.getRootDir() + this.dataDir;
  }

  public async getGamesDir(): Promise<string> {
    return await this.getRootDir() + this.gamesDir;
  }

  public async getGamesFile(): Promise<string> {
    return await this.getRootDir() + this.gamesFile;
  }

  public async getSavesDir(): Promise<string> {
    return await this.getRootDir() + this.savesDir;
  }

  public async getCacheDir(): Promise<string> {
    return await this.getRootDir() + this.cacheDir;
  }

  public async getCacheImplicitLayerDir(): Promise<string> {
    return await this.getRootDir() + this.implicitLayerDir;
  }

  public async getWineDir(): Promise<string> {
    return await this.getRootDir() + this.wineDir;
  }

  public async getPrefixDir(): Promise<string> {
    return await this.getRootDir() + this.prefixDir;
  }

  public async getWineFile(): Promise<string> {
    return await this.getRootDir() + this.wineFile;
  }

  public async getProtonFile(): Promise<string> {
    return await this.getRootDir() + this.protonFile;
  }

  public async getConfigsDir(): Promise<string> {
    return await this.getRootDir() + this.configsDir;
  }

  public async getConfigsGamesDir(): Promise<string> {
    return await this.getRootDir() + this.configsGamesDir;
  }

  public async getLogsDir(): Promise<string> {
    return await this.getRootDir() + this.logsDir;
  }

  public async getLogFileManager(): Promise<string> {
    return await this.getRootDir() + this.logFileManager;
  }

  public async getLogFileProton(): Promise<string> {
    return await this.getRootDir() + this.logFileProton;
  }

  public async getLogFileVkBasalt(): Promise<string> {
    return await this.getRootDir() + this.logFileVkBasalt;
  }

  public async getLogFileConfig(): Promise<string> {
    return await this.getRootDir() + this.logFileConfig;
  }

  public async getLayersDir(): Promise<string> {
    return await this.getRootDir() + this.layersDir;
  }

  public async getDxvkConfFile(): Promise<string> {
    return await this.getRootDir() + this.dxvkConfFile;
  }

  public async getDosboxConfFile(): Promise<string> {
    return await this.getRootDir() + this.dosboxConfFile;
  }

  public async getDosboxRuLangFile(): Promise<string> {
    return await this.getRootDir() + this.dosboxRuLangFile;
  }

  public async getVkBasaltConfFile(): Promise<string> {
    return await this.getRootDir() + this.vkBasaltConfFile;
  }

  /** Переносимая установка MangoHud: библиотеки, манифесты Vulkan и версия. */
  public async getMangohudDir(): Promise<string> {
    return await this.getRootDir() + this.mangohudDir;
  }

  /** Каталог скачанных архивов и временной распаковки MangoHud. */
  public async getMangohudCacheDir(): Promise<string> {
    return await this.getRootDir() + this.mangohudCacheDir;
  }

  /** Генерируемый `MangoHud.conf` из раздела `Prefix → FPS Settings`. */
  public async getMangohudConfFile(): Promise<string> {
    return await this.getRootDir() + this.mangohudConfFile;
  }

  /** Конфиг окна Test: тот же набор настроек плюс позиция top-right. */
  public async getMangohudTestConfFile(): Promise<string> {
    return await this.getRootDir() + this.mangohudTestConfFile;
  }

  /** Манифесты implicit-слоя Vulkan, указывающие на переносимые библиотеки. */
  public async getMangohudImplicitLayerDir(): Promise<string> {
    return `${await this.getMangohudDir()}/implicit_layer.d`;
  }

  public async getRunPidFile(): Promise<string> {
    return await this.getRootDir() + this.runPidFile;
  }

  public async getBuildDir(): Promise<string> {
    return await this.getRootDir() + this.buildDir;
  }

  public async getWineTricksFile(): Promise<string> {
    return await this.getRootDir() + this.winetricksFile;
  }

  public async getLinkInfoFile(): Promise<string> {
    return await this.getRootDir() + this.linkInfoFile;
  }

  public async getSquashFuseFile(): Promise<string> {
    return await this.getRootDir() + this.squashfuseFile;
  }

  public async getMkSquashFsFile(): Promise<string> {
    return await this.getRootDir() + this.mksquashfsFile;
  }

  public async getBarFile(): Promise<string> {
    return await this.getRootDir() + this.barFile;
  }

  public async getDosboxFile(): Promise<string> {
    return await this.getRootDir() + this.dosboxFile;
  }

  public async getFuseIsoFile(): Promise<string> {
    return await this.getRootDir() + this.fuseisoFile;
  }

  public async getCabExtractFile(): Promise<string> {
    return await this.getRootDir() + this.cabextractFile;
  }

  public async getResolutionsFile(): Promise<string> {
    return await this.getRootDir() + this.resolutionsFile;
  }
}