import Utils from '../helpers/utils';
import {AbstractModule} from './abstract-module';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import type Network from './network';
import type Settings from './settings';
import type {EnvType} from './kernels/environment';
import type {
  CoreGamepadAction,
  CoreGamepadBinding,
  CoreGamepadDescribeDevice,
} from '../../types/core';

/** Успешная синхронизация раскладок: что скачано и сколько профилей загружено. */
export type GamepadProfilesSync = {
  updated: boolean,
  profiles: number,
};

type ProfileState = {
  sha: string,
  updatedAt: number,
};

/** Сохранённая раскладка устройства: ключ, геометрия и готовые SDL-строки. */
type StoredGamepadDevice = {
  key: string,
  name: string,
  deviceName: string,
  profile: string | null,
  fallback: boolean,
  vendorId: number,
  productId: number,
  busType: number,
  versionId: number,
  actions: Record<string, CoreGamepadBinding>,
  sdlMappings: string[],
};

type MappingFileState = {
  version: number,
  devices: StoredGamepadDevice[],
};

/** Максимум SDL-строк на устройство (основная шина + альтернативная USB/BT). */
const MAX_SDL_MAPPINGS: number = 2;
const MAPPING_VERSION: number = 1;
/** Файл с SDL-раскладками для игр (SDL_GAMECONTROLLERCONFIG_FILE). */
const SDL_CONFIG_FILE_NAME: string = 'sdl_mappings.txt';
const SDL_CONFIG_FILE_ENV: string = 'SDL_GAMECONTROLLERCONFIG_FILE';
/** Сколько старых значений ProteWine<N>_<slot> могло остаться в WineBus\map. */
const LEGACY_MAP_DEVICE_SLOTS: number = 32;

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
  private readonly settings: Settings;

  private baseDir: string = '';
  private repoDir: string = '';
  private mappingPath: string = '';
  private sdlConfigPath: string = '';
  private mapping: MappingFileState = {version: MAPPING_VERSION, devices: []};
  private syncing: Promise<GamepadProfilesSync> | undefined;
  /** Очередь записей mapping.json: две правки подряд не перетирают файл. */
  private mutation: Promise<void> = Promise.resolve();
  private lastCheckAt: number = 0;

  constructor(appFolders: AppFolders, fs: FileSystem, network: Network, settings: Settings) {
    super();
    this.appFolders = appFolders;
    this.fs = fs;
    this.network = network;
    this.settings = settings;
  }

  public async init(): Promise<void> {
    const configsDir: string = await this.appFolders.getConfigsDir();
    this.baseDir = `${configsDir}/gamepads`;
    this.repoDir = `${this.baseDir}/${REPO_NAME}`;
    this.mappingPath = `${this.baseDir}/mapping.json`;
    this.sdlConfigPath = `${this.baseDir}/${SDL_CONFIG_FILE_NAME}`;

    this.mapping = await this.readMapping();
    this.applyCoreMapping();

    try {
      await this.writeSdlConfig();
    } catch (error: unknown) {
      console.warn('[gamepads] SDL config write failed:', Utils.formatError(error));
    }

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

  /** Подключённые устройства с текущими привязками и SDL-раскладками. */
  public getMappingState(): CoreGamepadDescribeDevice[] {
    try {
      return core.gamepad.describe().devices;
    } catch (error: unknown) {
      console.warn('[gamepads] mapping describe failed:', Utils.formatError(error));
      return [];
    }
  }

  /**
   * Переменная окружения для Wine/Proton: SDL сам загружает файл с нашими
   * раскладками (включая несколько устройств). Registry `WineBus\map` в
   * актуальных Wine падает в `sdl_bus_load_mappings` при чтении любого REG_SZ,
   * поэтому раскладки передаются только через файл. При выключенной
   * настройке ProteWine Input ремаппинг в игре полностью отключён (файл не
   * передаётся), а управление геймпадом в меню ProteWine продолжает работать
   * через evdev.
   */
  public async getEnv(): Promise<EnvType> {
    if (!this.settings.isProtewineInput()) {
      return {};
    }

    await this.refreshLiveMappings();

    if (!this.sdlConfigPath) {
      return {};
    }

    return {[SDL_CONFIG_FILE_ENV]: this.sdlConfigPath};
  }

  /**
   * Нужно ли перезапустить wineserver перед игрой, чтобы winedevice получил
   * SDL_GAMECONTROLLERCONFIG_FILE. Учитываем и уже сохранённые раскладки, и
   * подключённые сейчас устройства (их дефолтные/пользовательские привязки).
   */
  public hasActiveMappings(): boolean {
    if (!this.settings.isProtewineInput()) {
      return false;
    }

    if (this.mapping.devices.some((device: StoredGamepadDevice): boolean => 0 < device.sdlMappings.length)) {
      return true;
    }

    return this.getMappingState()
      .some((device: CoreGamepadDescribeDevice): boolean => 0 < device.sdlMappings.length);
  }

  /**
   * Синхронизировать mapping.json и файл SDL-раскладок с текущим состоянием
   * настройки ProteWine Input (вызывается при переключении Settings).
   */
  public async syncInputConfig(): Promise<void> {
    if (this.settings.isProtewineInput()) {
      await this.refreshLiveMappings();
    }

    await this.writeSdlConfig();
  }

  /**
   * Подключённое устройство могло получить свежую SDL-раскладку после
   * обновления каталога или профиля, а незаремапленный геймпад должен
   * получить дефолтную раскладку RetroArch: синхронизируем все подключённые
   * устройства в mapping.json до запуска игры (и для нескольких геймпадов).
   */
  private async refreshLiveMappings(): Promise<void> {
    let live: CoreGamepadDescribeDevice[];

    try {
      live = core.gamepad.describe().devices;
    } catch (error: unknown) {
      console.warn('[gamepads] mapping describe failed:', Utils.formatError(error));
      return;
    }

    if (0 === live.length) {
      return;
    }

    await this.enqueueMutation(async (): Promise<void> => {
      let changed: boolean = false;

      for (const device of live) {
        const existing: StoredGamepadDevice | undefined = this.mapping.devices
          .find((candidate: StoredGamepadDevice): boolean => candidate.key === device.key);

        if (existing) {
          if (this.fillEntry(existing, device)) {
            changed = true;
          }
          continue;
        }

        // Новый (в том числе незаремапленный) геймпад сохраняем вместе с
        // дефолтной SDL-раскладкой из RetroArch, чтобы она попала в игру.
        const entry: StoredGamepadDevice = this.createEntry(device);
        this.mapping.devices.push(entry);
        this.fillEntry(entry, device);
        changed = true;
      }

      if (changed) {
        await this.writeMapping();
        await this.writeSdlConfig();
      }
    });
  }

  private overriddenActions(device: CoreGamepadDescribeDevice): Record<string, CoreGamepadBinding> {
    const actions: Record<string, CoreGamepadBinding> = {};

    for (const item of device.actions) {
      if (item.overridden && item.binding) {
        actions[item.action] = item.binding;
      }
    }

    return actions;
  }

  /**
   * Переписать файл SDL-раскладок для SDL_GAMECONTROLLERCONFIG_FILE. В файл
   * попадают все известные устройства: переназначенные — с их привязками,
   * незаремапленные — с дефолтной раскладкой RetroArch. При выключенной
   * настройке ProteWine Input файл остаётся пустым.
   */
  private async writeSdlConfig(): Promise<void> {
    if (!this.sdlConfigPath) {
      return;
    }

    const lines: string[] = [];
    const seen: Set<string> = new Set();

    if (this.settings.isProtewineInput()) {
      for (const device of this.mapping.devices) {
        for (const line of device.sdlMappings.slice(0, MAX_SDL_MAPPINGS)) {
          if (seen.has(line)) {
            continue;
          }
          seen.add(line);
          lines.push(line);
        }
      }
    }

    await this.fs.mkdir(this.baseDir);
    await this.fs.filePutContents(
      this.sdlConfigPath,
      lines.length > 0 ? `${lines.join('\n')}\n` : '',
    );
  }

  /** Переназначить действие устройства на захваченную кнопку. */
  public async setBinding(
    key: string,
    action: CoreGamepadAction,
    binding: CoreGamepadBinding,
  ): Promise<CoreGamepadDescribeDevice[]> {
    return await this.enqueueMutation(async (): Promise<CoreGamepadDescribeDevice[]> => {
      const live: CoreGamepadDescribeDevice | undefined = this.getMappingState()
        .find((device: CoreGamepadDescribeDevice): boolean => device.key === key);

      if (!live) {
        throw new Error('Gamepad is not connected');
      }

      const entry: StoredGamepadDevice = this.ensureEntry(key, live);
      entry.actions[action] = binding;

      return await this.commitMapping();
    });
  }

  /**
   * Переназначить действие сразу на всех подключённых геймпадах. Один захват
   * с выбранного устройства применяется к каждому ключу; Rust применит
   * привязку только к устройствам, где такой код кнопки/оси поддерживается.
   */
  public async setBindingAll(
    action: CoreGamepadAction,
    binding: CoreGamepadBinding,
  ): Promise<CoreGamepadDescribeDevice[]> {
    return await this.enqueueMutation(async (): Promise<CoreGamepadDescribeDevice[]> => {
      const live: CoreGamepadDescribeDevice[] = this.getMappingState();

      if (0 === live.length) {
        throw new Error('Gamepad is not connected');
      }

      for (const device of live) {
        const entry: StoredGamepadDevice = this.ensureEntry(device.key, device);
        entry.actions[action] = binding;
      }

      return await this.commitMapping();
    });
  }

  /** Сбросить все пользовательские привязки устройства к стандартной раскладке. */
  public async resetDevice(key: string): Promise<CoreGamepadDescribeDevice[]> {
    return await this.enqueueMutation(async (): Promise<CoreGamepadDescribeDevice[]> => {
      const entry: StoredGamepadDevice | undefined = this.mapping.devices
        .find((device: StoredGamepadDevice): boolean => device.key === key);

      if (!entry || (0 === Object.keys(entry.actions).length && 0 === entry.sdlMappings.length)) {
        return this.getMappingState();
      }

      entry.actions = {};
      entry.sdlMappings = [];

      return await this.commitMapping();
    });
  }

  private enqueueMutation<T>(work: () => Promise<T>): Promise<T> {
    const run: Promise<T> = this.mutation.then(work, work);
    this.mutation = run.then((): void => undefined, (): void => undefined);
    return run;
  }

  private createEntry(device: CoreGamepadDescribeDevice): StoredGamepadDevice {
    return {
      key: device.key,
      name: device.name,
      deviceName: device.deviceName,
      profile: device.profile,
      fallback: Boolean(device.fallback),
      vendorId: Number(device.vendorId) || 0,
      productId: Number(device.productId) || 0,
      busType: Number(device.busType) || 0,
      versionId: Number(device.versionId) || 0,
      actions: {},
      sdlMappings: [],
    };
  }

  /**
   * Обновить сохранённое устройство из `describe()` (геометрия, подписи,
   * пользовательские привязки и готовые SDL-строки). Возвращает `true`,
   * если запись изменилась и mapping.json нужно переписать.
   */
  private fillEntry(entry: StoredGamepadDevice, device: CoreGamepadDescribeDevice): boolean {
    const actions: Record<string, CoreGamepadBinding> = this.overriddenActions(device);
    const sdlMappings: string[] = device.sdlMappings.slice(0, MAX_SDL_MAPPINGS);
    const unchanged: boolean = entry.name === device.name
      && entry.deviceName === device.deviceName
      && entry.profile === device.profile
      && entry.fallback === Boolean(device.fallback)
      && entry.vendorId === (Number(device.vendorId) || 0)
      && entry.productId === (Number(device.productId) || 0)
      && entry.busType === (Number(device.busType) || 0)
      && entry.versionId === (Number(device.versionId) || 0)
      && JSON.stringify(entry.actions) === JSON.stringify(actions)
      && JSON.stringify(entry.sdlMappings) === JSON.stringify(sdlMappings);

    if (unchanged) {
      return false;
    }

    entry.name = device.name;
    entry.deviceName = device.deviceName;
    entry.profile = device.profile;
    entry.fallback = Boolean(device.fallback);
    entry.vendorId = Number(device.vendorId) || 0;
    entry.productId = Number(device.productId) || 0;
    entry.busType = Number(device.busType) || 0;
    entry.versionId = Number(device.versionId) || 0;
    entry.actions = actions;
    entry.sdlMappings = sdlMappings;

    return true;
  }

  private ensureEntry(key: string, live?: CoreGamepadDescribeDevice): StoredGamepadDevice {
    const existing: StoredGamepadDevice | undefined = this.mapping.devices
      .find((device: StoredGamepadDevice): boolean => device.key === key);

    if (existing) {
      return existing;
    }

    const entry: StoredGamepadDevice = live
      ? this.createEntry(live)
      : {
        key,
        name: '',
        deviceName: '',
        profile: null,
        fallback: false,
        vendorId: 0,
        productId: 0,
        busType: 0,
        versionId: 0,
        actions: {},
        sdlMappings: [],
      };
    entry.key = key;
    this.mapping.devices.push(entry);

    return entry;
  }

  /**
   * Передать раскладку в Rust, забрать свежие SDL-строки и сохранить файл.
   * Rust пересобирает привязки уже подключённых устройств сразу после
   * `setMapping`, поэтому меню подхватывает новое назначение без reconnect.
   * В mapping.json сохраняются все подключённые устройства, включая
   * незаремапленные: их дефолтная раскладка RetroArch тоже идёт в SDL-файл.
   */
  private async commitMapping(): Promise<CoreGamepadDescribeDevice[]> {
    this.applyCoreMapping();

    let live: CoreGamepadDescribeDevice[] = [];

    try {
      live = core.gamepad.describe().devices;
    } catch (error: unknown) {
      console.warn('[gamepads] mapping describe failed:', Utils.formatError(error));
    }

    for (const device of live) {
      const entry: StoredGamepadDevice = this.ensureEntry(device.key, device);
      this.fillEntry(entry, device);
    }

    await this.writeMapping();
    await this.writeSdlConfig();

    return live;
  }

  private applyCoreMapping(): void {
    try {
      core.gamepad.setMapping(Utils.jsonEncode(this.mapping));
    } catch (error: unknown) {
      console.warn('[gamepads] mapping apply failed:', Utils.formatError(error));
    }
  }

  private async readMapping(): Promise<MappingFileState> {
    const empty: MappingFileState = {version: MAPPING_VERSION, devices: []};

    if (!this.mappingPath || !await this.fs.exists(this.mappingPath)) {
      return empty;
    }

    try {
      const raw: unknown = Utils.jsonDecode(await this.fs.fileGetContents(this.mappingPath));

      if (!raw || 'object' !== typeof raw || !Array.isArray((raw as {devices?: unknown}).devices)) {
        return empty;
      }

      const devices: StoredGamepadDevice[] = [];

      for (const item of (raw as {devices: unknown[]}).devices) {
        const device: StoredGamepadDevice | undefined = readStoredDevice(item);

        if (device) {
          devices.push(device);
        }
      }

      return {version: MAPPING_VERSION, devices};
    } catch (error: unknown) {
      console.warn('[gamepads] mapping read failed:', Utils.formatError(error));
      return empty;
    }
  }

  private async writeMapping(): Promise<void> {
    if (!this.mappingPath) {
      return;
    }

    await this.fs.mkdir(this.baseDir);
    await this.fs.filePutContents(this.mappingPath, Utils.jsonEncode(this.mapping));
  }

  /**
   * Registry-строки для Wine/Proton. Раскладки идут через
   * SDL_GAMECONTROLLERCONFIG_FILE (см. getEnv), а здесь только снимаются
   * старые значения `WineBus\map` (Wine 10-12 падают при их чтении) и
   * `Devices\<VID>/<PID>\Hidraw=0` в Wine 11+ переводит конкретный геймпад
   * на SDL-бэкенд.
   */
  public async getRegistry(): Promise<string[]> {
    if (this.settings.isProtewineInput()) {
      // Свежие/незаремапленные геймпады должны получить Hidraw=0 и попасть
      // в SDL-файл до того, как реестр будет применён. Сбой записи файла не
      // должен отменять уже запрошенное применение реестра/установку prefix.
      try {
        await this.refreshLiveMappings();
      } catch (error: unknown) {
        console.warn('[gamepads] live mapping refresh failed:', Utils.formatError(error));
      }
    }

    const devices: StoredGamepadDevice[] = this.mapping.devices;
    const lines: string[] = [];
    const mapLines: string[] = [];
    const deviceLines: string[] = [];

    // Wine 10-12 падают в sdl_bus_load_mappings при любом значении в
    // WineBus\map. Снимаем старые ProteWine-значения прошлой версии, но
    // новые раскладки передаём через SDL_GAMECONTROLLERCONFIG_FILE.
    const legacySlots: number = Math.max(LEGACY_MAP_DEVICE_SLOTS, devices.length);
    for (let index: number = 0; index < legacySlots; index++) {
      for (let slot: number = 0; slot < MAX_SDL_MAPPINGS; slot++) {
        mapLines.push(`"ProteWine${index}_${slot}"=-`);
      }
    }

    if (this.settings.isProtewineInput()) {
      let anyActive: boolean = false;

      devices.forEach((device: StoredGamepadDevice): void => {
        // Незаремапленный геймпад тоже активен, если у него есть дефолтная
        // SDL-раскладка из RetroArch: он должен идти через SDL-бэкенд Wine.
        const active: boolean = device.sdlMappings.length > 0;
        anyActive = anyActive || active;

        const path: string | undefined = deviceRegistryPath(device);

        if (path) {
          deviceLines.push(
            `\n[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus\\Devices\\${path}]`,
            active ? '"Hidraw"=dword:00000000' : '"Hidraw"=-',
          );
        }
      });

      if (anyActive) {
        lines.push(
          '\n[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus]',
          '"Enable SDL"=dword:00000001',
          '"Map Controllers"=dword:00000001',
        );
      }
    } else {
      // ProteWine Input выключен: снимаем Hidraw=0 у устройств и (если не
      // включён XInput) выставленные нами Enable SDL/Map Controllers, чтобы
      // в игре не оставалось никакого ремаппинга.
      devices.forEach((device: StoredGamepadDevice): void => {
        const path: string | undefined = deviceRegistryPath(device);

        if (path) {
          deviceLines.push(
            `\n[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus\\Devices\\${path}]`,
            '"Hidraw"=-',
          );
        }
      });

      if (!this.settings.isXinputPlugin()) {
        lines.push(
          '\n[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus]',
          '"Enable SDL"=-',
          '"Map Controllers"=-',
        );
      }
    }

    lines.push(
      '\n[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus\\map]',
      ...mapLines,
    );

    lines.push(...deviceLines);

    return lines;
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

function isRecord(value: unknown): value is Record<string, unknown> {
  return 'object' === typeof value && null !== value && !Array.isArray(value);
}

function readBinding(value: unknown): CoreGamepadBinding | undefined {
  if (!isRecord(value)) {
    return undefined;
  }

  if ('button' === value.type && 'number' === typeof value.code) {
    return {type: 'button', code: value.code};
  }

  if ('axis' === value.type && 'number' === typeof value.code && 'number' === typeof value.sign) {
    return {type: 'axis', code: value.code, sign: value.sign};
  }

  return undefined;
}

function readStoredDevice(value: unknown): StoredGamepadDevice | undefined {
  if (!isRecord(value) || 'string' !== typeof value.key || !value.key) {
    return undefined;
  }

  const actions: Record<string, CoreGamepadBinding> = {};

  if (isRecord(value.actions)) {
    for (const [action, raw] of Object.entries(value.actions)) {
      const binding: CoreGamepadBinding | undefined = readBinding(raw);

      if (binding) {
        actions[action] = binding;
      }
    }
  }

  const sdlMappings: string[] = Array.isArray(value.sdlMappings)
    ? value.sdlMappings.filter((item: unknown): item is string => 'string' === typeof item)
    : [];

  return {
    key: value.key,
    name: 'string' === typeof value.name ? value.name : '',
    deviceName: 'string' === typeof value.deviceName ? value.deviceName : '',
    profile: 'string' === typeof value.profile ? value.profile : null,
    fallback: Boolean(value.fallback),
    vendorId: Number(value.vendorId) || 0,
    productId: Number(value.productId) || 0,
    busType: Number(value.busType) || 0,
    versionId: Number(value.versionId) || 0,
    actions,
    sdlMappings,
  };
}

function hex4(value: number): string {
  return (value & 0xffff).toString(16).padStart(4, '0');
}

/** Подключ `Devices\<VID>/<PID>` из WineBus (ключ с `/` внутри имени). */
function deviceRegistryPath(device: StoredGamepadDevice): string | undefined {
  if (!device.vendorId && !device.productId) {
    return undefined;
  }

  if (device.productId) {
    return `${hex4(device.vendorId)}/${hex4(device.productId)}`;
  }

  return hex4(device.vendorId);
}
