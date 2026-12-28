import Utils from '../../helpers/utils';
import type {Progress} from '../archiver';
import type {EnvType} from '../kernels/environment';
import WineDllOverrides, {DllOverrides} from '../kernels/wine-dll-overrides';
import {TaskEvent} from '../tasks/types.ts';
import GitHubDllPlugin, {DLL_OVERRIDES_SECTION, type GitHubAsset, type PluginRelease} from './github-dll-plugin';
import type {PluginType} from './abstract-plugin';
import type Config from '../games/config';

/** Разрядность файлов XInput-эмулятора, как в архиве релиза. */
type Architecture = 'x86' | 'x64';

const ARCHITECTURES: Architecture[] = ['x86', 'x64'];

/** Библиотеки XInput, которые игра ищет рядом с exe (xinput9_1_0 — тоже). */
const XINPUT_LIBRARIES: string[] = [
  'xinput1_1',
  'xinput1_2',
  'xinput1_3',
  'xinput1_4',
  'xinput9_1_0',
];

/** Шимы, которые плагин кладёт рядом с exe вместо настоящего xinputemu. */
const SHIM_FILES: string[] = XINPUT_LIBRARIES.map((library: string): string => `${library}.dll`);

/**
 * DLL xinputemu и его зависимость hidapi лежат в payload внутри prefix:
 * шим грузит их из C:\ProgramData\ProteWine\xinput\payload\<разрядность>.
 * dinput8/wh не нужны.
 */
const EMULATOR_FILES: string[] = [...SHIM_FILES, 'hidapi.dll'];

/**
 * Файлы в папке игры, которые плагин возвращает/удаляет при выключении.
 * `hidapi.dll` остался от прежней версии плагина (он клал его рядом с exe);
 * у новых установок в `state.files` его нет, поэтому чужой hidapi не трогаем.
 */
const RESTORE_FILES: string[] = [...SHIM_FILES, 'hidapi.dll'];

/**
 * Шимы общие для всех prefix: локально лежат в `<root>/bin/xinput-shim`
 * (`SHIM_DIR` относительно `<root>/bin`), а в репозитории — в
 * `assets/xinput-shim` (оттуда скачиваются при отсутствии файлов в
 * портативной сборке).
 */
const SHIM_DIR: string = '/xinput-shim';
const SHIM_REPO_DIR: string = '/assets/xinput-shim';

const CONFIG_FILE: string = 'input_config.ini';

/** Каталог внутри `drive_c`, где живут полезная нагрузка и шаблон. */
const PAYLOAD_DIR: string = '/ProgramData/ProteWine/xinput';

/**
 * Состояние и бэкапы файлов игр лежат вне prefix (`data/configs/xinput`):
 * сброс prefix или смена раннера удаляют `ProgramData`, а DLL в папках игр
 * (которые prefix не затрагивает) должны остаться под управлением плагина.
 */
const STATE_DIR: string = '/data/configs/xinput';

/**
 * Секция winebus в реестре Wine. `DisableHidraw=1` переводит DualShock 4 и
 * DualSense с hidraw на SDL: winebus строит из SDL-контроллера HID-дескриптор
 * в раскладке XInput, и Wine сам отдаёт такой геймпад через XInput.
 * `Enable SDL`/`Map Controllers` выставляем явно, чтобы SDL-бэкенд и
 * сопоставление кнопок не были выключены настройками prefix.
 */
const WINEBUS_SECTION: string = '\n[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus]\n';

const PE_MACHINE_I386: number = 0x014c;
const PE_MACHINE_AMD64: number = 0x8664;
const DOS_HEADER_SIZE: number = 64;
const PE_HEADER_OFFSET_AT: number = 0x3c;
const PE_MACHINE_AT: number = 4;

type XinputPayload = {
  /** MD5 DLL эмулятора и hidapi в `payload/<arch>` (ключ — имя файла). */
  files: Record<string, string>,
  /** MD5 шимов из `<root>/bin/xinput-shim/<arch>` (ключ — имя файла шима). */
  shims: Record<string, string>,
  /** MD5 шаблона `input_config.ini`, который лежит рядом с полезной нагрузкой. */
  config: string,
  /** Отпечаток payload и шимов: по нему видно, что игры пора обновить. */
  stamp: string,
};

type XinputGameState = {
  arch: Architecture,
  /** Отпечаток payload (`XinputPayload.stamp`), из которого поставлены шимы. */
  payloadVersion: string,
  /** MD5 установленных в каталог игры шимов (у старых записей — xinputemu). */
  files: Record<string, string>,
  /** Резервные копии исходных файлов игры: имя файла → имя копии или null. */
  backups: Record<string, string | null>,
  /** MD5 положенного плагином `input_config.ini` (пользовательский не трогаем). */
  configMd5?: string,
};

type XinputState = {
  version: string,
  payload: Partial<Record<Architecture, XinputPayload>>,
  /** Ключ — нормализованный внутриprefix'ный путь exe из `game.path`. */
  games: Record<string, XinputGameState>,
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return 'object' === typeof value && null !== value && !Array.isArray(value);
}

function readStringRecord(value: unknown): Record<string, string> {
  const result: Record<string, string> = {};

  if (!isRecord(value)) {
    return result;
  }

  for (const [key, item] of Object.entries(value)) {
    if ('string' === typeof item) {
      result[key] = item;
    }
  }

  return result;
}

function readBackupRecord(value: unknown): Record<string, string | null> {
  const result: Record<string, string | null> = {};

  if (!isRecord(value)) {
    return result;
  }

  for (const [key, item] of Object.entries(value)) {
    if ('string' === typeof item) {
      result[key] = item;
    } else if (null === item) {
      result[key] = null;
    }
  }

  return result;
}

function hasFiles(files: Record<string, string>): boolean {
  return EMULATOR_FILES.every((file: string): boolean => 'string' === typeof files[file] && 0 < files[file].length);
}

function hasShims(files: Record<string, string>): boolean {
  return SHIM_FILES.every((file: string): boolean => 'string' === typeof files[file] && 0 < files[file].length);
}

function readPayload(value: unknown): XinputPayload | undefined {
  if (!isRecord(value)) {
    return undefined;
  }

  const files: Record<string, string> = readStringRecord(value.files);
  const shims: Record<string, string> = readStringRecord(value.shims);

  if (!hasFiles(files) || !hasShims(shims)
    || 'string' !== typeof value.config || 0 === value.config.length
    || 'string' !== typeof value.stamp || 0 === value.stamp.length) {
    return undefined;
  }

  return {files, shims, config: value.config, stamp: value.stamp};
}

function readGameState(value: unknown): XinputGameState | undefined {
  if (!isRecord(value)) {
    return undefined;
  }

  let arch: Architecture;

  if ('x86' === value.arch) {
    arch = 'x86';
  } else if ('x64' === value.arch) {
    arch = 'x64';
  } else {
    return undefined;
  }

  const files: Record<string, string> = readStringRecord(value.files);

  // Набор файлов может быть неполным: состояние с бэкапами пишется до замены
  // файлов игры, поэтому после сбоя посередине установки часть MD5 ещё не
  // записана. Такие записи не отбрасываем, иначе следующий запуск потеряет
  // ссылки на исходные DLL в backups; isGameApplied()/installGamePayload()
  // дозаполнят файлы. Старые записи содержат MD5 xinputemu, новые — шимов.
  if ('string' !== typeof value.payloadVersion) {
    return undefined;
  }

  return {
    arch,
    payloadVersion: value.payloadVersion,
    files,
    backups: readBackupRecord(value.backups),
    configMd5: 'string' === typeof value.configMd5 ? value.configMd5 : undefined,
  };
}

function readState(value: unknown): XinputState | undefined {
  if (!isRecord(value) || 'string' !== typeof value.version || 0 === value.version.length) {
    return undefined;
  }

  const payload: Partial<Record<Architecture, XinputPayload>> = {};
  const payloadRaw: Record<string, unknown> = isRecord(value.payload) ? value.payload : {};

  for (const arch of ARCHITECTURES) {
    const item: XinputPayload | undefined = readPayload(payloadRaw[arch]);

    if (item) {
      payload[arch] = item;
    }
  }

  const games: Record<string, XinputGameState> = {};
  const gamesRaw: Record<string, unknown> = isRecord(value.games) ? value.games : {};

  for (const [key, item] of Object.entries(gamesRaw)) {
    const entry: XinputGameState | undefined = readGameState(item);

    if (entry) {
      games[key] = entry;
    }
  }

  return {version: value.version, payload, games};
}

/**
 * XInput для DirectInput/HID-геймпадов (DualShock 4, обычные USB-геймпады).
 *
 * Два уровня:
 * 1. Реестр WineBus: `DisableHidraw=1`, `Enable SDL=1`, `Map Controllers=1`.
 *    DualShock 4/DualSense и геймпады, которые SDL узнаёт как контроллер,
 *    winebus отдаёт через SDL-бэкенд в XInput-раскладке, и Wine выставляет их
 *    как XInput-устройства без сторонних DLL.
 * 2. Эмулятор xinputemu (sanjay900/xinputemu): настоящие DLL xinputemu и
 *    hidapi.dll лежат в `C:\ProgramData\ProteWine\xinput\payload\<arch>`,
 *    а рядом с exe игры кладутся только шимы xinput1_1..1_4/xinput9_1_0 с
 *    оверрайдом `native,builtin`. Шим грузит xinputemu из payload и никогда
 *    его не освобождает: игра может свободно вызывать FreeLibrary(xinputN.dll)
 *    (так делает, например, расширение Clickteam XBOXGamepad), фоновый поток
 *    xinputemu не теряет свой код и не падает. Эмулятор проксирует
 *    XInput-устройства Wine и сам разбирает HID-геймпады, которых нет в
 *    XInput Wine; раскладку нестандартного геймпада можно задать в
 *    `input_config.ini` рядом с exe.
 *
 * Обратная сторона `DisableHidraw=1`: геймпады больше не видны в Wine как
 * сырые hidraw-устройства (на DualShock 4 не будет тачпада/гироскопа через
 * сырой HID, а штурвалы/джойстики пойдут через SDL).
 */
export default class Xinput extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.xinput';
  protected readonly name: string = 'XInput';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'XInput emulation for DirectInput/HID gamepads (DualShock 4, generic USB gamepads)';
  protected readonly repository: string = 'sanjay900/xinputemu';
  protected readonly cacheDirName: string = 'xinput';
  protected readonly libraries: string[] = XINPUT_LIBRARIES;

  /** Очередь установки файлов в каталоги игр: состояние пишется без гонок. */
  private ensureQueue: Promise<void> = Promise.resolve();

  protected isEnabled(): boolean {
    return this.settings.isXinputPlugin();
  }

  /**
   * В релизе лежат `build.zip` (обычная сборка с `input_config.ini`) и
   * `build_gh3.zip` (вариант для Guitar Hero 3). Берём обычный архив, иначе
   * первый архив, но не gh3.
   */
  protected async getAsset(assets: GitHubAsset[]): Promise<GitHubAsset | undefined> {
    const exact: GitHubAsset | undefined = assets.find(
      (item: GitHubAsset): boolean => 'build.zip' === String(item?.name ?? '').toLowerCase(),
    );

    if (exact) {
      return exact;
    }

    return assets.find(
      (item: GitHubAsset): boolean => this.isArchiveAsset(item) && !/gh3/i.test(String(item?.name ?? '')),
    );
  }

  private async getDriveC(): Promise<string> {
    return await this.kernels.getKernel().getDriveCDir();
  }

  private async getRootDir(): Promise<string> {
    return await this.getDriveC() + PAYLOAD_DIR;
  }

  private async getStateDir(): Promise<string> {
    return await this.appFolders.getRootDir() + STATE_DIR;
  }

  private async getStateFile(): Promise<string> {
    return await this.getStateDir() + '/state.json';
  }

  private async getShimDir(arch: Architecture): Promise<string> {
    return `${await this.appFolders.getBinDir()}${SHIM_DIR}/${arch}`;
  }

  private async getShimFile(arch: Architecture, file: string): Promise<string> {
    return `${await this.getShimDir(arch)}/${file}`;
  }

  /**
   * Проверяет, что шимы в `<root>/bin/xinput-shim/<arch>` совпадают с
   * записанными в state. Отсутствие файла — false: установка плагина
   * (`installRelease`) скачает шимы из репозитория.
   */
  private async shimsMatch(arch: Architecture, expected: Record<string, string>): Promise<boolean> {
    for (const file of SHIM_FILES) {
      const path: string = await this.getShimFile(arch, file);

      if (!await this.fs.isFile(path) || await this.fs.getMd5File(path) !== expected[file]) {
        return false;
      }
    }

    return true;
  }

  /**
   * Гарантирует наличие шимов в `<root>/bin/xinput-shim/<arch>` и возвращает
   * их MD5. В портативной сборке файлов может не быть — тянем их из
   * репозитория тем же способом, что и остальные bin-утилиты (`Update.init`).
   */
  private async ensureShimFiles(arch: Architecture): Promise<Record<string, string>> {
    const dir: string = await this.getShimDir(arch);
    await this.fs.mkdir(dir);
    const hashes: Record<string, string> = {};

    for (const file of SHIM_FILES) {
      const path: string = `${dir}/${file}`;

      if (!await this.fs.isFile(path)) {
        await this.network.download(this.network.getRepo(`${SHIM_REPO_DIR}/${arch}/${file}`), path);
      }

      if (!await this.fs.isFile(path)) {
        throw new Error(`XInput shim is missing: ${path}`);
      }

      hashes[file] = await this.fs.getMd5File(path);
    }

    return hashes;
  }

  private getPayloadStamp(
    version: string,
    files: Record<string, string>,
    shims: Record<string, string>,
    config: string,
  ): string {
    return Utils.md5(Utils.jsonEncode({version, files, shims, config}));
  }

  private async readState(): Promise<XinputState | undefined> {
    const stateFile: string = await this.getStateFile();

    if (!await this.fs.exists(stateFile)) {
      return undefined;
    }

    try {
      return readState(Utils.jsonDecode(await this.fs.fileGetContents(stateFile)));
    } catch (error: unknown) {
      console.warn('[ProteWine] XInput state read failed:', Utils.formatError(error));
      return undefined;
    }
  }

  private async writeState(state: XinputState): Promise<void> {
    const stateFile: string = await this.getStateFile();
    await this.fs.mkdir(this.fs.dirname(stateFile));
    await this.fs.filePutContents(stateFile, Utils.jsonEncode(state));
  }

  private async copyWithProgress(src: string, dest: string): Promise<void> {
    await this.fs.cp(src, dest, {overwrite: true, follow: true}, (progress: Progress): void => {
      this.fireEvent(TaskEvent.PROGRESS, progress);
    });
  }

  private async payloadMatches(dir: string, expected: Record<string, string>): Promise<boolean> {
    for (const file of EMULATOR_FILES) {
      const path: string = `${dir}/${file}`;

      if (!await this.fs.isFile(path) || await this.fs.getMd5File(path) !== expected[file]) {
        return false;
      }
    }

    return true;
  }

  private async isPayloadComplete(): Promise<boolean> {
    const version: string | undefined = await this.getVersion();

    if (!version) {
      return false;
    }

    const state: XinputState | undefined = await this.readState();

    if (!state || state.version !== version) {
      return false;
    }

    const rootDir: string = await this.getRootDir();
    const template: string = `${rootDir}/${CONFIG_FILE}`;

    if (!await this.fs.isFile(template)) {
      return false;
    }

    const templateMd5: string = await this.fs.getMd5File(template);

    for (const arch of ARCHITECTURES) {
      const payload: XinputPayload | undefined = state.payload[arch];

      if (!payload || payload.config !== templateMd5) {
        return false;
      }

      if (!await this.payloadMatches(`${rootDir}/payload/${arch}`, payload.files)) {
        return false;
      }

      if (!await this.shimsMatch(arch, payload.shims)) {
        return false;
      }
    }

    return true;
  }

  public async isRequired(): Promise<boolean> {
    if (!this.isEnabled()) {
      return false;
    }

    if (!await this.getVersion()) {
      return true;
    }

    return !(await this.isPayloadComplete());
  }

  public async isInstalled(): Promise<boolean> {
    return this.isEnabled() && Boolean(await this.getVersion());
  }

  /**
   * Раскладывает полезную нагрузку из архива релиза в prefix:
   * `payload/x86`, `payload/x64` (xinputemu + hidapi), шаблон
   * `input_config.ini`; состояние с бэкапами игр пишется в
   * `data/configs/xinput/state.json` вне prefix. Шимы берутся из
   * `<root>/bin/xinput-shim` (при отсутствии скачиваются из репозитория),
   * их MD5 тоже попадают в state, чтобы обновление шимов доехало до игр.
   * Состояние игр сохраняем: при обновлении версии и сбросе prefix бэкапы и
   * списки файлов нужны, чтобы отключение плагина вернуло исходные DLL игр.
   */
  protected async installRelease(tmpDir: string, release: PluginRelease): Promise<void> {
    const sources: Record<Architecture, string> = {
      x86: `${tmpDir}/build/32`,
      x64: `${tmpDir}/build/64`,
    };
    const configSource: string = `${sources.x86}/${CONFIG_FILE}`;

    for (const arch of ARCHITECTURES) {
      for (const file of EMULATOR_FILES) {
        if (!await this.fs.isFile(`${sources[arch]}/${file}`)) {
          throw new Error(`XInput archive is missing ${arch} "${file}".`);
        }
      }
    }

    if (!await this.fs.isFile(configSource)) {
      throw new Error(`XInput archive is missing "${CONFIG_FILE}".`);
    }

    const shims: Record<Architecture, Record<string, string>> = {
      x86: await this.ensureShimFiles('x86'),
      x64: await this.ensureShimFiles('x64'),
    };

    const rootDir: string = await this.getRootDir();
    const payloadRoot: string = `${rootDir}/payload`;
    const previous: XinputState | undefined = await this.readState();

    await this.fs.rm(payloadRoot);
    await this.fs.mkdir(rootDir);
    await this.copyWithProgress(configSource, `${rootDir}/${CONFIG_FILE}`);

    const templateMd5: string = await this.fs.getMd5File(`${rootDir}/${CONFIG_FILE}`);
    const payload: Partial<Record<Architecture, XinputPayload>> = {};

    for (const arch of ARCHITECTURES) {
      const dir: string = `${payloadRoot}/${arch}`;
      const files: Record<string, string> = {};

      await this.fs.mkdir(dir);

      for (const file of EMULATOR_FILES) {
        const dest: string = `${dir}/${file}`;
        await this.copyWithProgress(`${sources[arch]}/${file}`, dest);
        files[file] = await this.fs.getMd5File(dest);
      }

      payload[arch] = {
        files,
        shims: shims[arch],
        config: templateMd5,
        stamp: this.getPayloadStamp(release.version, files, shims[arch], templateMd5),
      };
    }

    await this.writeState({
      version: release.version,
      payload,
      games: previous?.games ?? {},
    });
  }

  public async getRegistry(): Promise<string[]> {
    if (!await this.getVersion()) {
      return [];
    }

    const enabled: boolean = this.isEnabled();
    const lines: string[] = [WINEBUS_SECTION];

    if (enabled) {
      lines.push(
        '"Enable SDL"=dword:00000001',
        '"Map Controllers"=dword:00000001',
        '"DisableHidraw"=dword:00000001',
      );
    } else {
      // Выключение снимает только то, что ставил плагин: значения возвращаются
      // к дефолтам Wine (SDL включён, hidraw разрешён по правилам winebus).
      lines.push('"Enable SDL"=-', '"Map Controllers"=-', '"DisableHidraw"=-');
    }

    lines.push(DLL_OVERRIDES_SECTION);

    const nativeValue: string = WineDllOverrides.toRegistryValue(DllOverrides.NATIVE_BUILT_IN);

    for (const library of this.libraries) {
      lines.push(enabled ? `"${library}"="${nativeValue}"` : `"${library}"=-`);
    }

    return lines;
  }

  /**
   * Перед запуском игры плагин кладёт app-local шимы xinputN.dll рядом с exe.
   * `Plugins.getEnv()` вызывает `getEnv()` для установленного плагина, поэтому
   * здесь же поддерживаются в актуальном состоянии файлы для Steam-ярлыков и
   * игр, добавленных после установки плагина. Ошибки не должны ломать запуск:
   * без шимов остаётся штатный XInput Wine из SDL-бэкенда.
   */
  public async getEnv(): Promise<EnvType> {
    const config: Config | undefined = this.config;

    if (config && this.isEnabled()) {
      await this.enqueueEnsure(config).catch((error: unknown): void => {
        console.warn('[ProteWine] XInput game setup failed:', Utils.formatError(error));
      });
    }

    return {};
  }

  public async syncState(): Promise<void> {
    if (this.isEnabled()) {
      return;
    }

    const rootDir: string = await this.getRootDir();
    const state: XinputState | undefined = await this.readState();

    if (state) {
      await this.restoreGameFiles(state);
    }

    await this.fs.rm(rootDir);
    await this.fs.rm(await this.getStateDir());
  }

  private enqueueEnsure(config: Config): Promise<void> {
    const run: Promise<void> = this.ensureQueue.then(
      (): Promise<void> => this.ensureGame(config),
      (): Promise<void> => this.ensureGame(config),
    );

    this.ensureQueue = run.catch((): void => undefined);

    return run;
  }

  private async ensureGame(config: Config): Promise<void> {
    const gamePath: string = this.normalizeGamePath(String(config.getGamePath() ?? ''));
    const exeFile: string | undefined = await config.getExeFile();

    if (!gamePath || !exeFile) {
      return;
    }

    const state: XinputState | undefined = await this.readState();

    if (!state) {
      return;
    }

    const arch: Architecture | undefined = await this.detectArchitecture(exeFile);

    if (!arch) {
      console.warn('[ProteWine] XInput: unsupported game executable:', exeFile);
      return;
    }

    const payload: XinputPayload | undefined = state.payload[arch];

    if (!payload) {
      return;
    }

    const gameDir: string = this.fs.dirname(exeFile);
    const entry: XinputGameState | undefined = state.games[gamePath];

    if (await this.isGameApplied(gameDir, entry, arch, payload)) {
      return;
    }

    await this.installGamePayload(state, gamePath, gameDir, arch);
  }

  private async isGameApplied(
    gameDir: string,
    entry: XinputGameState | undefined,
    arch: Architecture,
    payload: XinputPayload,
  ): Promise<boolean> {
    if (!entry || entry.arch !== arch || entry.payloadVersion !== payload.stamp) {
      return false;
    }

    for (const file of SHIM_FILES) {
      const path: string = `${gameDir}/${file}`;

      if (entry.files[file] !== payload.shims[file]
        || !await this.fs.isFile(path) || await this.fs.getMd5File(path) !== payload.shims[file]) {
        return false;
      }
    }

    return !entry.configMd5 || await this.fs.isFile(`${gameDir}/${CONFIG_FILE}`);
  }

  private async installGamePayload(
    state: XinputState,
    gamePath: string,
    gameDir: string,
    arch: Architecture,
  ): Promise<void> {
    const payload: XinputPayload | undefined = state.payload[arch];
    const rootDir: string = await this.getRootDir();
    const payloadDir: string = `${rootDir}/payload/${arch}`;

    if (!payload || !await this.payloadMatches(payloadDir, payload.files)) {
      console.warn('[ProteWine] XInput payload is incomplete:', payloadDir);
      return;
    }

    const shimDir: string = await this.getShimDir(arch);
    const shims: Record<string, string> = await this.ensureShimFiles(arch);

    if (!SHIM_FILES.every((file: string): boolean => shims[file] === payload.shims[file])) {
      console.warn('[ProteWine] XInput shims are out of date:', shimDir);
      return;
    }

    const previous: XinputGameState | undefined = state.games[gamePath];
    const entry: XinputGameState = {
      arch,
      payloadVersion: payload.stamp,
      files: Object.assign({}, previous?.files),
      backups: Object.assign({}, previous?.backups),
      configMd5: previous?.configMd5,
    };
    const backupDir: string = `${await this.getStateDir()}/backup/${Utils.md5(gamePath)}`;
    const pending: string[] = [];

    for (const file of SHIM_FILES) {
      const needsCopy: boolean = await this.prepareGameFile(file, gameDir, payload.shims[file], backupDir, entry);

      if (needsCopy) {
        pending.push(file);
      }
    }

    state.games[gamePath] = entry;
    // Состояние с бэкапами пишем до замены файлов: при сбое копирования
    // отключение плагина всё равно сможет вернуть исходные DLL игры.
    await this.writeState(state);

    for (const file of pending) {
      await this.linkOrCopy(`${shimDir}/${file}`, `${gameDir}/${file}`);
      entry.files[file] = payload.shims[file];
      await this.writeState(state);
    }

    await this.syncGameConfig(`${rootDir}/${CONFIG_FILE}`, gameDir, entry);
    await this.writeState(state);
  }

  /**
   * Подготовка одного файла: возвращает true, если его нужно скопировать.
   * Чужой файл (не наш установленный MD5) сохраняется в бэкап; отсутствие
   * исходного файла отмечается null, чтобы при выключении плагина файл
   * просто удалился.
   */
  private async prepareGameFile(
    file: string,
    gameDir: string,
    expectedMd5: string,
    backupDir: string,
    entry: XinputGameState,
  ): Promise<boolean> {
    const dest: string = `${gameDir}/${file}`;
    const present: boolean = await this.fs.isFile(dest);
    const currentMd5: string | undefined = present ? await this.fs.getMd5File(dest) : undefined;
    const tracked: boolean = Object.prototype.hasOwnProperty.call(entry.backups, file);

    if (currentMd5 === expectedMd5) {
      entry.files[file] = expectedMd5;

      if (!tracked) {
        entry.backups[file] = null;
      }

      return false;
    }

    const installedMd5: string | undefined = entry.files[file];
    const currentIsOurs: boolean = undefined !== currentMd5 && currentMd5 === installedMd5;

    if (present && !currentIsOurs) {
      await this.fs.mkdir(backupDir);
      await this.copyWithProgress(dest, `${backupDir}/${file}`);
      entry.backups[file] = file;
      return true;
    }

    if (!tracked) {
      entry.backups[file] = null;
    }

    return true;
  }

  /**
   * `input_config.ini` рядом с exe читает сам эмулятор из текущего каталога.
   * Копируем шаблон, только если файла нет или он остался нашим неизменённым
   * шаблоном прежней версии; пользовательский/отредактированный не трогаем.
   */
  private async syncGameConfig(template: string, gameDir: string, entry: XinputGameState): Promise<void> {
    if (!await this.fs.isFile(template)) {
      return;
    }

    const templateMd5: string = await this.fs.getMd5File(template);
    const dest: string = `${gameDir}/${CONFIG_FILE}`;

    if (!await this.fs.isFile(dest)) {
      await this.copyWithProgress(template, dest);
      entry.configMd5 = templateMd5;
      return;
    }

    if (entry.configMd5 === templateMd5) {
      return;
    }

    const currentMd5: string = await this.fs.getMd5File(dest);

    if (currentMd5 === templateMd5) {
      entry.configMd5 = templateMd5;
      return;
    }

    if (!entry.configMd5 || currentMd5 !== entry.configMd5) {
      return;
    }

    await this.copyWithProgress(template, dest);
    entry.configMd5 = templateMd5;
  }

  /**
   * Жёсткая ссылка на файл-источник (шим), если ФС позволяет, иначе копирование.
   * Сначала кладём во временный файл и подменяем dest только готовым файлом:
   * при сбое посреди копирования в папке игры не остаётся недописанной DLL
   * (состояние с бэкапами уже записано, и восстановление должно видеть либо
   * исходный файл, либо целый шим).
   */
  private async linkOrCopy(src: string, dest: string): Promise<void> {
    const tmp: string = `${dest}.protewine-${Utils.rand(100000, 999999)}.tmp`;

    try {
      await this.fs.exec(`\\cp -a --link ${this.shellQuote(src)} ${this.shellQuote(tmp)}`);

      if (!await this.fs.isFile(tmp)) {
        await this.copyWithProgress(src, tmp);
      }

      if (await this.fs.isFile(tmp)) {
        await this.fs.exec(`\\mv -f ${this.shellQuote(tmp)} ${this.shellQuote(dest)}`);

        if (await this.fs.isFile(dest)) {
          return;
        }
      }

      await this.copyWithProgress(src, dest);
    } finally {
      if (await this.fs.isFile(tmp)) {
        await this.fs.rm(tmp);
      }
    }
  }

  private shellQuote(value: string): string {
    return `'${value.replace(/'/g, "'\\''")}'`;
  }

  private parseHexBytes(text: string): number[] {
    return text
      .split(/\s+/)
      .filter((token: string): boolean => token.length > 0)
      .map((token: string): number => parseInt(token, 16))
      .filter((value: number): boolean => !Number.isNaN(value));
  }

  /**
   * Разрядность PE-файла игры по заголовку (DOS `MZ` → `PE\0\0` → machine).
   * Файл целиком не читаем: `od` забирает только 64 байта и 6 байт заголовка.
   * Возвращает undefined для не-PE и неподдерживаемых архитектур (ARM64).
   */
  private async detectArchitecture(exeFile: string): Promise<Architecture | undefined> {
    const quoted: string = this.shellQuote(exeFile);
    const dosBytes: number[] = this.parseHexBytes(await this.fs.exec(`od -An -tx1 -N ${DOS_HEADER_SIZE} ${quoted}`));

    if (dosBytes.length < DOS_HEADER_SIZE || 0x4d !== dosBytes[0] || 0x5a !== dosBytes[1]) {
      return undefined;
    }

    const peOffset: number = dosBytes[PE_HEADER_OFFSET_AT]
      | (dosBytes[PE_HEADER_OFFSET_AT + 1] << 8)
      | (dosBytes[PE_HEADER_OFFSET_AT + 2] << 16)
      | (dosBytes[PE_HEADER_OFFSET_AT + 3] << 24);

    if (peOffset < DOS_HEADER_SIZE) {
      return undefined;
    }

    const peBytes: number[] = this.parseHexBytes(await this.fs.exec(`od -An -tx1 -j ${peOffset} -N 6 ${quoted}`));

    if (peBytes.length < 6 || 0x50 !== peBytes[0] || 0x45 !== peBytes[1] || 0 !== peBytes[2] || 0 !== peBytes[3]) {
      return undefined;
    }

    const machine: number = peBytes[PE_MACHINE_AT] | (peBytes[PE_MACHINE_AT + 1] << 8);

    switch (machine) {
      case PE_MACHINE_I386:
        return 'x86';
      case PE_MACHINE_AMD64:
        return 'x64';
      default:
        return undefined;
    }
  }

  private normalizeGamePath(gamePath: string): string {
    const chunks: string[] = String(gamePath ?? '')
      .replace(/\\/g, '/')
      .split('/')
      .filter((chunk: string): boolean => chunk.length > 0);

    return chunks.length > 0 ? `/${chunks.join('/')}` : '';
  }

  /** Каталог игры на диске хоста по сохранённому `game.path` (как у Config.getExeFile). */
  private async resolveGameDir(gamePath: string): Promise<string | undefined> {
    const chunks: string[] = this.normalizeGamePath(gamePath)
      .split('/')
      .filter((chunk: string): boolean => chunk.length > 0);

    if (0 === chunks.length) {
      return undefined;
    }

    const dirChunks: string[] = chunks.slice(0, -1);

    if ('Games' === dirChunks[0]) {
      return [await this.appFolders.getGamesDir(), ...dirChunks.slice(1)].join('/');
    }

    return [await this.getDriveC(), ...dirChunks].join('/');
  }

  private async restoreGameFiles(state: XinputState): Promise<void> {
    for (const [gamePath, entry] of Object.entries(state.games)) {
      const gameDir: string | undefined = await this.resolveGameDir(gamePath);

      if (!gameDir) {
        continue;
      }

      const backupDir: string = `${await this.getStateDir()}/backup/${Utils.md5(gamePath)}`;
      const payload: XinputPayload | undefined = state.payload[entry.arch];

      for (const file of RESTORE_FILES) {
        // Для шимов дополнительно знаем MD5 из payload: после сбоя установки
        // entry.files может быть неполным, но файл в игре уже наш шим.
        const knownMd5: string | undefined = entry.files[file] ?? payload?.shims[file];

        await this.restoreGameFile(gameDir, file, entry, backupDir, knownMd5);
      }

      await this.removeGameConfig(gameDir, entry);
    }
  }

  private async restoreGameFile(
    gameDir: string,
    file: string,
    entry: XinputGameState,
    backupDir: string,
    knownMd5: string | undefined,
  ): Promise<void> {
    const dest: string = `${gameDir}/${file}`;
    const present: boolean = await this.fs.isFile(dest);

    if (present) {
      const currentMd5: string = await this.fs.getMd5File(dest);

      // Файл уже заменили (обновление игры или пользователь) — чужой не трогаем.
      if (currentMd5 !== knownMd5) {
        return;
      }
    }

    const backup: string | null | undefined = entry.backups[file];
    const backupPath: string | undefined = 'string' === typeof backup ? `${backupDir}/${file}` : undefined;

    if (backupPath && await this.fs.isFile(backupPath)) {
      await this.copyWithProgress(backupPath, dest);
      return;
    }

    if (present) {
      await this.fs.rm(dest);
    }
  }

  private async removeGameConfig(gameDir: string, entry: XinputGameState): Promise<void> {
    if (!entry.configMd5) {
      return;
    }

    const dest: string = `${gameDir}/${CONFIG_FILE}`;

    if (!await this.fs.isFile(dest) || await this.fs.getMd5File(dest) !== entry.configMd5) {
      return;
    }

    await this.fs.rm(dest);
  }
}
