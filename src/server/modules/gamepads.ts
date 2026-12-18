import Utils from '../helpers/utils';
import {AbstractModule} from './abstract-module';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import type Network from './network';

/** Успешная синхронизация раскладок: что скачано и сколько профилей загружено. */
export type GamepadProfilesSync = {
  updated: boolean,
  profiles: number,
};

type ProfileState = {
  sha: string,
  updatedAt: number,
};

const REPO_URL: string =
  'https://github.com/libretro/retroarch-joypad-autoconfig/archive/refs/heads/master.tar.gz';
const COMMITS_API: string =
  'https://api.github.com/repos/libretro/retroarch-joypad-autoconfig/commits/master';
const ARCHIVE_NAME: string = 'repo.tar.gz';
const REPO_NAME: string = 'repo';
const TEMP_NAME: string = 'repo.tmp';
const ARCHIVE_ROOT: string = 'retroarch-joypad-autoconfig-master';
const STATE_NAME: string = 'state.json';
/** Как часто проверять SHA апстрима при возврате фокуса (кэш живёт дольше). */
const CHECK_INTERVAL_MS: number = 30 * 60 * 1000;

/**
 * Раскладки геймпадов RetroArch (`retroarch-joypad-autoconfig`).
 *
 * Свежий снимок репозитория скачивается в фоне при старте: Rust-ядро читает
 * все `*.cfg` из каталога `repo`, поэтому новые раскладки апстрима
 * подхватываются без обновления приложения. Если GitHub недоступен,
 * остаётся предыдущий снимок, а при первом запуске без сети — встроенный
 * fallback по стандартным evdev-кодам.
 */
export default class Gamepads extends AbstractModule {
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly network: Network;

  private baseDir: string = '';
  private repoDir: string = '';
  private syncing: Promise<GamepadProfilesSync> | undefined;
  private lastCheckAt: number = 0;

  constructor(appFolders: AppFolders, fs: FileSystem, network: Network) {
    super();
    this.appFolders = appFolders;
    this.fs = fs;
    this.network = network;
  }

  public async init(): Promise<void> {
    const configsDir: string = await this.appFolders.getConfigsDir();
    this.baseDir = `${configsDir}/gamepads`;
    this.repoDir = `${this.baseDir}/${REPO_NAME}`;

    // Прошлый снимок уже лежит на диске: прогреваем раскладки до первого
    // подключения геймпада, не дожидаясь сети.
    if (await this.fs.exists(this.repoDir)) {
      try {
        core.gamepad.reloadProfiles(this.repoDir);
      } catch (error: unknown) {
        console.warn('[gamepads] cached profiles load failed:', Utils.formatError(error));
      }
    }

    void this.syncProfiles().catch((error: unknown): void => {
      console.warn('[gamepads] profile sync failed:', Utils.formatError(error));
    });
  }

  public getProfilesDir(): string {
    return this.repoDir;
  }

  /**
   * Сверить `master` апстрима с локальным снимком и скачать архив, если
   * появились новые раскладки. Проверка commit SHA идёт при каждом запуске;
   * недоступный GitHub не удаляет рабочий кэш.
   */
  public async syncProfiles(): Promise<GamepadProfilesSync> {
    if (!this.syncing) {
      this.syncing = this.doSyncProfiles().finally((): void => {
        this.syncing = undefined;
      });
    }

    return this.syncing;
  }

  private async doSyncProfiles(): Promise<GamepadProfilesSync> {
    const now: number = Date.now();
    if (this.lastCheckAt > 0 && now - this.lastCheckAt < CHECK_INTERVAL_MS) {
      return {updated: false, profiles: 0};
    }
    this.lastCheckAt = now;

    await this.fs.mkdir(this.baseDir);

    const repoExists: boolean = await this.fs.exists(this.repoDir);
    const state: ProfileState | undefined = await this.readState();
    let sha: string = '';

    try {
      const commit: {sha?: unknown} = await this.network.getJSON(COMMITS_API);
      sha = typeof commit?.sha === 'string' ? commit.sha : '';
    } catch (error: unknown) {
      console.warn('[gamepads] update check failed:', Utils.formatError(error));
    }

    if (sha && repoExists && state?.sha === sha) {
      return {updated: false, profiles: 0};
    }

    // Если GitHub API не ответил напрямую, не отказываемся от обновления:
    // архив качается через `Network.download` и его прокси-повторы, а
    // недоступный архив оставляет прежний снимок нетронутым. Это важно в
    // сетях с блокировкой: api.github.com и codeload.github.com могут
    // фильтроваться по-разному.
    await this.downloadAndSwap();

    const saved: ProfileState = {
      sha: sha || state?.sha || '',
      updatedAt: Date.now(),
    };
    await this.writeState(saved);

    const profiles: number = core.gamepad.reloadProfiles(this.repoDir);
    console.log(`[gamepads] profiles updated: ${profiles} layouts${sha ? ` @ ${sha.slice(0, 8)}` : ''}`);

    return {updated: true, profiles};
  }

  private async downloadAndSwap(): Promise<void> {
    const archive: string = `${this.baseDir}/${ARCHIVE_NAME}`;
    const tempDir: string = `${this.baseDir}/${TEMP_NAME}`;

    await this.fs.rm(tempDir);
    await this.fs.mkdir(tempDir);
    await this.fs.rm(archive);

    try {
      await this.network.download(REPO_URL, archive);
      await core.archive.extract(archive, tempDir);

      const extracted: string = `${tempDir}/${ARCHIVE_ROOT}`;
      if (!await this.fs.exists(extracted)) {
        throw new Error(`retroarch-joypad-autoconfig: archive root "${ARCHIVE_ROOT}" is missing`);
      }

      // Старый снимок заменяется целиком: удалённые апстримом раскладки не
      // должны оставаться в кэше, а rename в пределах одной ФС атомарен.
      await core.fs.mv(extracted, this.repoDir, {overwrite: true});
    } finally {
      await this.fs.rm(tempDir);
      await this.fs.rm(archive);
    }
  }

  private async readState(): Promise<ProfileState | undefined> {
    const path: string = `${this.baseDir}/${STATE_NAME}`;

    if (!await this.fs.exists(path)) {
      return undefined;
    }

    try {
      const state: Partial<ProfileState> = Utils.jsonDecode(await this.fs.fileGetContents(path));
      return {
        sha: typeof state?.sha === 'string' ? state.sha : '',
        updatedAt: Number(state?.updatedAt) || 0,
      };
    } catch (error: unknown) {
      console.warn('[gamepads] profile state read failed:', Utils.formatError(error));
      return undefined;
    }
  }

  private async writeState(state: ProfileState): Promise<void> {
    await this.fs.filePutContents(`${this.baseDir}/${STATE_NAME}`, Utils.jsonEncode(state));
  }
}
