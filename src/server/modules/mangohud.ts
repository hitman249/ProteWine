import Utils from '../helpers/utils';
import {AbstractModule} from './abstract-module';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import type Network from './network';
import type Settings from './settings';
import type {EnvType} from './kernels/environment';
import type Config from './games/config';
import {FpsModes} from './plugins/types';
import {
  FPS_SETTINGS,
  FPS_SETTINGS_BY_ID,
  FPS_TEST_DESCRIPTION,
  FPS_TEST_ID,
  FPS_TEST_TITLE,
  coerceFpsSetting,
  type FpsSettingDefinition,
  type FpsSettingValue,
  type FpsTemplate,
} from './fps-settings';
import type {CoreProcessHandle} from '../../types/core';
import type {Progress} from './archiver';

/** GitHub API последнего релиза MangoHud. */
const RELEASES_API: string = 'https://api.github.com/repos/flightlessmango/MangoHud/releases/latest';

/** Имя файла версии внутри переносимой установки. */
const VERSION_FILE: string = 'version';
/** Каталоги, которые обязательны для работы Vulkan- и OpenGL-оверлея. */
const REQUIRED_FILES: string[] = [
  'lib64/libMangoHud.so',
  'lib32/libMangoHud.so',
  'lib64/libMangoHud_opengl.so',
  'lib32/libMangoHud_opengl.so',
  'lib64/libMangoHud_shim.so',
  'lib32/libMangoHud_shim.so',
  'implicit_layer.d/MangoHud.x86_64.json',
  'implicit_layer.d/MangoHud.x86.json',
  'lib/x86_64-linux-gnu/libMangoHud_shim.so',
];

export type MangoHudRelease = {
  /** Тег релиза, например `v0.8.4`. */
  version: string,
  assetName: string,
  assetUrl: string,
};

/** Пункт меню `Prefix → FPS Settings` в серверном представлении. */
export type FpsMenuItem = {
  id: string,
  title: string,
  description?: string,
  icon?: string,
  type?: string,
  value?: {
    value: FpsSettingValue,
    labels: FpsTemplate,
    type: 'select',
    hidden: boolean,
  },
};

export type GitHubReleaseAsset = {
  name?: string,
  browser_download_url?: string,
};

/**
 * Автоматическая установка и запуск MangoHud.
 *
 * MangoHud берётся из официального GitHub-релиза как готовый пакет
 * (`MangoHud-<версия>.r0.g<hash>.tar.gz` → `MangoHud-package.tar`): внутрь
 * входят библиотеки для 32/64-битных Vulkan и OpenGL оверлеев и манифесты
 * implicit-слоя. Установка переносимая — всё кладётся в `<root>/bin/mangohud`,
 * без root и системных каталогов. Скачивание идёт через `Network`, поэтому
 * учитывает локальный SOCKS5 и автопоиск прокси при блокировках GitHub.
 *
 * Пакетный архив содержит библиотеки, собранные под системные зависимости
 * (libxkbcommon, wayland-client и т. п.); они линкуются в контейнере steamrt4
 * и на обычном Linux-хосте.
 */
export default class MangoHud extends AbstractModule {
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly network: Network;
  private readonly settings: Settings;

  private version: string = '';
  private latestRelease: MangoHudRelease | undefined;
  private syncing: Promise<void> | undefined;
  private openingTest: Promise<void> | undefined;
  private testProcess: CoreProcessHandle | undefined;
  /**
   * Конфиг и режим окна Test, с которыми запущен текущий процесс. Повторный
   * Test с другими настройками перезапускает окно, чтобы MangoHud перечитал
   * новый конфиг; тот же конфиг не пересоздаёт окно на автоповторе Enter.
   */
  private testSignature: string | undefined;

  constructor(appFolders: AppFolders, fs: FileSystem, network: Network, settings: Settings) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.network = network;
    this.settings = settings;
  }

  public async init(): Promise<void> {
    this.version = await this.readInstalledVersion();

    // Проверка последней версии идёт фоном: недоступный GitHub не должен
    // задерживать старт меню и уже установленный MangoHud продолжает работать.
    void this.syncLatest().catch((error: unknown): void => {
      console.warn('[mangohud] auto install failed:', Utils.formatError(error));
    });
  }

  public async getVersion(): Promise<string> {
    if ('' === this.version) {
      this.version = await this.readInstalledVersion();
    }

    return this.version;
  }

  public async isInstalled(): Promise<boolean> {
    const version: string = await this.readInstalledVersion();

    if ('' === version) {
      return false;
    }

    return await this.isComplete();
  }

  /**
   * Проверка установленного каталога: версия и все библиотеки/манифесты.
   * Битые остатки прошлой установки заменяются при следующем `syncLatest()`.
   */
  private async isComplete(): Promise<boolean> {
    return await this.isCompleteDir(await this.appFolders.getMangohudDir());
  }

  /** Та же проверка для произвольного каталога (staging до замены установки). */
  private async isCompleteDir(dir: string): Promise<boolean> {
    for (const relative of REQUIRED_FILES) {
      if (!await this.fs.exists(`${dir}/${relative}`)) {
        return false;
      }
    }

    return true;
  }

  private async readInstalledVersion(): Promise<string> {
    const path: string = `${await this.appFolders.getMangohudDir()}/${VERSION_FILE}`;

    if (!await this.fs.exists(path)) {
      return '';
    }

    try {
      return (await this.fs.fileGetContents(path)).trim();
    } catch (error: unknown) {
      console.warn('[mangohud] version read failed:', Utils.formatError(error));
      return '';
    }
  }

  /**
   * Последний релиз MangoHud. Ассет выбирается по расширению `.tar.gz` без
   * `Source`: готовый пакет содержит библиотеки и `MangoHud-package.tar`,
   * тогда как `-Source.tar.xz` требует сборки meson и компилятора.
   */
  private async getLatestRelease(): Promise<MangoHudRelease> {
    if (this.latestRelease) {
      return this.latestRelease;
    }

    const release: {tag_name?: unknown, assets?: GitHubReleaseAsset[]} = await this.network.getJSON(RELEASES_API);
    const version: string = String(release?.tag_name ?? '').trim();
    const assets: GitHubReleaseAsset[] = release?.assets || [];
    const archive: GitHubReleaseAsset | undefined = assets.find((asset: GitHubReleaseAsset): boolean => {
      const name: string = String(asset.name ?? '');
      return /\.tar\.gz$/i.test(name) && /mango/i.test(name) && !/source/i.test(name);
    });

    if (!version || !archive || !archive.browser_download_url) {
      throw new Error('MangoHud: release archive is not found in the latest GitHub release');
    }

    this.latestRelease = {
      version,
      assetName: String(archive.name || 'MangoHud.tar.gz'),
      assetUrl: String(archive.browser_download_url),
    };

    return this.latestRelease;
  }

  /** Установить MangoHud, если его ещё нет; уже установленный не трогаем. */
  public async ensureInstalled(): Promise<void> {
    if (await this.isInstalled()) {
      return;
    }

    await this.syncLatest();

    if (!await this.isInstalled()) {
      throw new Error('MangoHud installation failed');
    }
  }

  /**
   * Синхронизация с последним релизом. Один общий promise исключает двойное
   * скачивание при одновременном старте приложения и нажатии Test/Play & FPS.
   */
  public async syncLatest(): Promise<void> {
    if (this.syncing) {
      return this.syncing;
    }

    this.syncing = this.syncOnce().finally((): void => {
      this.syncing = undefined;
    });

    return this.syncing;
  }

  private async syncOnce(): Promise<void> {
    const installed: string = await this.readInstalledVersion();
    const complete: boolean = '' !== installed && await this.isComplete();
    let release: MangoHudRelease;

    try {
      release = await this.getLatestRelease();
    } catch (error: unknown) {
      // Без сети уже установленный MangoHud остаётся рабочим.
      if (complete) {
        console.warn(
          `[mangohud] update check failed, keeping installed ${installed}:`,
          Utils.formatError(error),
        );
        return;
      }

      throw error;
    }

    if (complete && release.version === installed) {
      this.version = installed;
      return;
    }

    console.log(`[mangohud] installing ${release.version} (${release.assetName})`);
    await this.installRelease(release);
    this.version = release.version;
  }

  private logDownloadProgress(name: string, progress: Progress): void {
    const percent: number = Math.floor(progress.progress ?? 0);

    if (percent % 25 === 0 && percent !== this.lastLoggedPercent) {
      this.lastLoggedPercent = percent;
      console.log(`[mangohud] download ${name}: ${percent}%`);
    }
  }

  private lastLoggedPercent: number = -1;

  private async installRelease(release: MangoHudRelease): Promise<void> {
    const cacheDir: string = await this.appFolders.getMangohudCacheDir();
    const binDir: string = `${await this.appFolders.getRootDir()}/bin`;
    const staging: string = `${binDir}/.mangohud-${Utils.rand(100000, 999999)}`;
    const outerDir: string = `${cacheDir}/outer-${Utils.rand(100000, 999999)}`;
    const packageDir: string = `${cacheDir}/package-${Utils.rand(100000, 999999)}`;
    const archive: string = `${cacheDir}/${release.assetName}`;

    await core.fs.mkdir(cacheDir);
    await core.fs.mkdir(binDir);

    try {
      await this.network.download(release.assetUrl, archive, (progress: Progress): void => {
        this.logDownloadProgress(release.assetName, progress);
      });

      await core.archive.extract(archive, outerDir);
      const inner: string | undefined = await this.findPackageTar(outerDir);

      if (!inner) {
        throw new Error(`MangoHud package tar is missing in ${release.assetName}`);
      }

      await core.archive.extract(inner, packageDir);
      await this.prepareStaging(staging, packageDir, release.version);
      await this.swapInstall(staging);
    } finally {
      await this.fs.rm(archive);
      await this.fs.rm(outerDir);
      await this.fs.rm(packageDir);
      await this.fs.rm(staging);
    }
  }

  private async findPackageTar(outerDir: string): Promise<string | undefined> {
    const matches: string[] = await this.fs.glob(`${outerDir}/*/MangoHud-package.tar`);
    const flat: string[] = await this.fs.glob(`${outerDir}/MangoHud-package.tar`);

    return matches[0] || flat[0];
  }

  /**
   * Подготовка каталога установки: библиотеки, symlink'и для `$LIB` (Debian
   * раскрывает его как `lib/x86_64-linux-gnu`, Arch — как `lib64`), манифесты
   * implicit-слоя с абсолютным путём к переносимым библиотекам и версия.
   */
  private async prepareStaging(staging: string, packageDir: string, version: string): Promise<void> {
    const source: string = `${packageDir}/usr/lib/mangohud`;
    const installDir: string = await this.appFolders.getMangohudDir();
    const implicitDir: string = `${staging}/implicit_layer.d`;

    if (!await this.fs.isDirectory(`${source}/lib64`) || !await this.fs.isDirectory(`${source}/lib32`)) {
      throw new Error(`MangoHud package does not contain libraries: ${source}`);
    }

    await core.fs.mkdir(`${staging}/lib64`);
    await core.fs.mkdir(`${staging}/lib32`);
    await core.fs.cp(`${source}/lib64`, `${staging}/lib64`, {recursive: true, overwrite: true});
    await core.fs.cp(`${source}/lib32`, `${staging}/lib32`, {recursive: true, overwrite: true});

    await this.createSymlinks(staging);
    await core.fs.mkdir(implicitDir);
    await this.fs.filePutContents(
      `${implicitDir}/MangoHud.x86_64.json`,
      JSON.stringify(this.buildManifest('VK_LAYER_MANGOHUD_overlay_x86_64', `${installDir}/lib64/libMangoHud.so`), null, 2),
    );
    await this.fs.filePutContents(
      `${implicitDir}/MangoHud.x86.json`,
      JSON.stringify(this.buildManifest('VK_LAYER_MANGOHUD_overlay_x86', `${installDir}/lib32/libMangoHud.so`), null, 2),
    );

    const example: string = `${packageDir}/usr/share/doc/mangohud/MangoHud.conf.example`;
    if (await this.fs.exists(example)) {
      await core.fs.cp(example, `${staging}/MangoHud.conf.example`, {overwrite: true});
    }

    await this.fs.filePutContents(`${staging}/${VERSION_FILE}`, version);
  }

  private async createSymlinks(staging: string): Promise<void> {
    const lib64: string = `${staging}/lib64`;
    const lib32: string = `${staging}/lib32`;
    // `$LIB` у glibc зависит от дистрибутива: Debian раскрывает его как
    // `lib/x86_64-linux-gnu` (32-bit — `lib/i386-linux-gnu`), Fedora/Arch —
    // `lib64`/`lib32`, отдельные сборки — просто `lib`. Покрываем все пути
    // без само-ссылающихся каталогов внутри lib64/lib32.
    const links: Array<[string, string]> = [
      [lib64, `${staging}/lib/x86_64-linux-gnu`],
      [lib32, `${staging}/lib/i386-linux-gnu`],
      [lib32, `${staging}/lib/i686-linux-gnu`],
      [`${lib64}/libMangoHud_shim.so`, `${staging}/lib/libMangoHud_shim.so`],
    ];

    for (const [source, link] of links) {
      await core.fs.ln(source, link);
    }
  }

  private buildManifest(name: string, libraryPath: string): object {
    return {
      file_format_version: '1.0.0',
      layer: {
        name,
        type: 'GLOBAL',
        api_version: '1.3.0',
        library_path: libraryPath,
        implementation_version: '1',
        description: 'Vulkan Hud Overlay',
        functions: {
          vkNegotiateLoaderLayerInterfaceVersion: 'vkNegotiateLoaderLayerInterfaceVersion',
        },
        enable_environment: {MANGOHUD: '1'},
        disable_environment: {DISABLE_MANGOHUD: '1'},
      },
    };
  }

  /** Замена установки целиком: старый рабочий вариант остаётся до успеха. */
  private async swapInstall(staging: string): Promise<void> {
    const installDir: string = await this.appFolders.getMangohudDir();

    if (!await this.isCompleteDir(staging)) {
      throw new Error(`MangoHud staging is incomplete: ${staging}`);
    }

    const hadInstall: boolean = await this.fs.exists(installDir);
    const backupDir: string = `${installDir}.backup-${Utils.rand(100000, 999999)}`;

    if (hadInstall) {
      await core.fs.mv(installDir, backupDir, {overwrite: true});
    }

    try {
      await core.fs.mv(staging, installDir, {overwrite: true});

      if (!await this.isComplete()) {
        throw new Error(`MangoHud installation is incomplete: ${installDir}`);
      }
    } catch (error: unknown) {
      await this.fs.rm(installDir);

      if (hadInstall && await this.fs.exists(backupDir)) {
        await core.fs.mv(backupDir, installDir, {overwrite: true});
      }

      throw error;
    }

    if (hadInstall) {
      await this.fs.rm(backupDir);
    }
  }

  /**
   * Значение настройки из `settings.json`: миграция уже дополнила объект
   * `fps` значениями по умолчанию, но защита от битых правок остаётся.
   */
  public getSetting(def: FpsSettingDefinition): FpsSettingValue {
    const fps: {[key: string]: unknown} = this.settings.toConfig()?.fps || {};
    const raw: unknown = Object.prototype.hasOwnProperty.call(fps, def.key) ? fps[def.key] : def.defaultValue;

    return coerceFpsSetting(def, raw);
  }

  /** Записать выбор пункта `Prefix → FPS Settings` в `settings.json`. */
  public async setMenuItemValue(id: string, value: FpsSettingValue): Promise<void> {
    const def: FpsSettingDefinition | undefined = FPS_SETTINGS_BY_ID.get(id);

    if (!def) {
      return;
    }

    await this.settings.setFpsSetting(def.key, coerceFpsSetting(def, value));
  }

  private getFpsOverrides(): string[] {
    const overrides: unknown = this.settings.toConfig()?.fpsOverrides;

    return Array.isArray(overrides)
      ? overrides.filter((key: unknown): key is string => 'string' === typeof key)
      : [];
  }

  /** Пункты раздела `Prefix → FPS Settings`: Test первым, затем настройки. */
  public getMenuItems(): FpsMenuItem[] {
    const items: FpsMenuItem[] = [{
      id: FPS_TEST_ID,
      icon: 'video',
      title: FPS_TEST_TITLE,
      description: FPS_TEST_DESCRIPTION,
    }];

    for (const def of FPS_SETTINGS) {
      items.push({
        id: def.id,
        icon: 'settings',
        title: def.title,
        description: def.description,
        type: 'fps',
        value: {
          value: this.getSetting(def),
          labels: def.template,
          type: 'select',
          hidden: false,
        },
      });
    }

    return items;
  }

  public getSettingKeys(): string[] {
    return FPS_SETTINGS.map((def: FpsSettingDefinition): string => def.id);
  }

  /**
   * Текст `MangoHud.conf`. Правила `truthy`/`falsy` для незатронутых опций не
   * пишут значения по умолчанию, чтобы не перебивать пресет; `always` пишут
   * выбранное значение (позиция, прозрачность, размер шрифта). Явно выбранные
   * пользователем настройки (`fpsOverrides`) пишутся даже при значении по
   * умолчанию и перебивают Preset. Окно Test использует тот же конфиг, что и
   * игры: отдельные overrides позиции/видимости не подменяют настройки.
   */
  public renderConfig(): string {
    const lines: string[] = ['### ProteWine MangoHud configuration'];
    const overrides: string[] = this.getFpsOverrides();

    for (const def of FPS_SETTINGS) {
      const value: FpsSettingValue = this.getSetting(def);

      if ('boolean' === typeof def.defaultValue) {
        const enabled: boolean = Boolean(value);

        if (overrides.includes(def.key)) {
          // Явный выбор пользователя перебивает Preset даже для значения по
          // умолчанию: MangoHud применяет preset только к незаданным опциям.
          lines.push(`${def.option}=${enabled ? '1' : '0'}`);
        } else if ('truthy' === def.emit && enabled) {
          lines.push(`${def.option}=1`);
        } else if ('falsy' === def.emit && !enabled) {
          lines.push(`${def.option}=0`);
        }

        continue;
      }

      if ('nonempty' === def.emit && '' === String(value)) {
        continue;
      }

      lines.push(`${def.option}=${String(value)}`);
    }

    return `${lines.join('\n')}\n`;
  }

  /** Записать сгенерированный конфиг в переносимый каталог и вернуть путь. */
  public async writeConfigFile(test: boolean = false): Promise<string> {
    const path: string = test
      ? await this.appFolders.getMangohudTestConfFile()
      : await this.appFolders.getMangohudConfFile();

    await core.fs.mkdir(core.path.dirname(path));
    await this.fs.filePutContents(path, this.renderConfig());

    return path;
  }

  /**
   * Окружение MangoHud для запуска игры (`Play & FPS`). Vulkan включается
   * implicit-слоем через `MANGOHUD=1` (манифесты лежат в путях Vulkan-загрузчика
   * из `Environment`); OpenGL — preload'ом shim'а, который сам загружает
   * `libMangoHud_opengl.so` и поддерживает 32/64 бита через `$LIB`.
   */
  public async getGameEnv(config?: Config): Promise<EnvType> {
    const mode: FpsModes = config ? config.getFpsMode() : FpsModes.VULKAN;
    const configFile: string = await this.writeConfigFile(false);
    const env: EnvType = {
      MANGOHUD: '1',
      MANGOHUD_CONFIGFILE: configFile,
    };

    if (FpsModes.OPENGL === mode) {
      const dir: string = await this.appFolders.getMangohudDir();
      // `\$LIB` должен дойти до динамического линкера буквально: `envToCmd`
      // оборачивает значение в двойные кавычки и запускает через `sh -c`.
      env.LD_PRELOAD = `${dir}/\\$LIB/libMangoHud_shim.so`;
    }

    return env;
  }

  /** Окружение отдельного окна Test: всегда Vulkan-бэкенд wgpu + слой MangoHud. */
  public async getTestEnv(): Promise<EnvType> {
    const configFile: string = await this.writeConfigFile(true);
    const layerDir: string = await this.appFolders.getMangohudImplicitLayerDir();
    const env: EnvType = {
      GPUI_WGPU_BACKENDS: 'vulkan',
      MANGOHUD: '1',
      MANGOHUD_CONFIGFILE: configFile,
      PROTEWINE_GAMEPAD_PROFILES: `${await this.appFolders.getConfigsDir()}/gamepads/repo`,
    };
    const hostImplicit: string | undefined = core.env.get('VK_IMPLICIT_LAYER_PATH');

    if (hostImplicit) {
      // `VK_ADD_IMPLICIT_LAYER_PATH` загрузчик игнорирует при заданном
      // `VK_IMPLICIT_LAYER_PATH`: дополняем существующий путь.
      env.VK_IMPLICIT_LAYER_PATH = `${hostImplicit}:${layerDir}`;
    } else {
      env.VK_ADD_IMPLICIT_LAYER_PATH = layerDir;
      env.VK_LAYER_PATH = layerDir;
    }

    return env;
  }

  private async getSelfFile(): Promise<string> {
    const self: string = await this.appFolders.getSelfFile();

    if (self) {
      return self;
    }

    // Dev-запуск: `bun`/`node` не умеет `--fps-test`, поэтому пробуем
    // собранный бинарь рядом с корнем данных.
    const built: string = `${await this.appFolders.getRootDir()}/dist/protewine`;

    if (await this.fs.isFile(built)) {
      return built;
    }

    throw new Error('FPS test window is unavailable in a development run');
  }

  /** Сигнатура запуска Test: режим окна и полный текст генерируемого конфига. */
  private getTestSignature(fullscreen: boolean): string {
    return `${fullscreen ? '1' : '0'}\n${this.renderConfig()}`;
  }

  /**
   * Открыть отдельное окно Test. Ребёнок запускается тем же бинарём с
   * `--fps-test`: он не инициализирует сервер, рисует 3D-сцену Vulkan-окном,
   * а MangoHud подключается к его Vulkan-инстансу implicit-слоем.
   * `fullscreen` переносит полноэкранный режим основного окна на Test-окно.
   * Повторный Test с изменившимися настройками перезапускает окно: MangoHud
   * читает конфиг только на старте процесса.
   */
  public async openTest(fullscreen: boolean = false): Promise<void> {
    // Быстрые повторные Enter не должны запустить два окна: общий promise
    // закрывает гонку на время ensureInstalled()/подготовки окружения.
    if (this.openingTest) {
      return this.openingTest;
    }

    const signature: string = this.getTestSignature(fullscreen);

    if (this.testProcess && !this.testProcess.isFinish() && this.testSignature === signature) {
      return;
    }

    this.openingTest = this.openTestProcess(fullscreen, signature).finally((): void => {
      this.openingTest = undefined;
    });

    return this.openingTest;
  }

  private async openTestProcess(fullscreen: boolean, signature: string): Promise<void> {
    await this.ensureInstalled();

    // Прежнее окно Test закрываем до запуска нового: иначе старый процесс
    // останется с прежним конфигом, а два окна висели бы одновременно.
    await this.closeTest();

    const env: EnvType = await this.getTestEnv();
    const self: string = await this.getSelfFile();
    const args: string[] = ['--fps-test'];

    if (fullscreen) {
      // `bootstrap()` окна Test увидит `--fullscreen` и откроет окно сразу
      // в полноэкранном режиме, как основное приложение.
      args.push('--fullscreen');
    }

    const process: CoreProcessHandle = await core.process.spawn(self, args, {
      cwd: await this.appFolders.getRootDir(),
      env,
      // Окно Test — сателлит меню: закрывается вместе с родителем при любом
      // способе выхода, включая закрытие окна средствами оконного менеджера.
      pdeathsig: true,
    });

    this.testProcess = process;
    this.testSignature = signature;

    // Потоки Test-окна не пробрасываем: дочерний процесс пишет собственный
    // лог, а его построчный разбор в родителе только засоряет консоль.
    process.exit((code: number | null): void => {
      console.log(`[mangohud] FPS test window closed: code=${code ?? 'null'}`);

      if (this.testProcess === process) {
        this.testProcess = undefined;
        this.testSignature = undefined;
      }
    });
  }

  /** Закрыть отдельное окно Test, если оно ещё живо. */
  public async closeTest(): Promise<void> {
    const process: CoreProcessHandle | undefined = this.testProcess;
    this.testProcess = undefined;
    this.testSignature = undefined;

    if (!process || process.isFinish()) {
      return;
    }

    try {
      await process.killTree();
    } catch (error: unknown) {
      console.warn('[mangohud] FPS test window close failed:', Utils.formatError(error));
    }
  }
}
