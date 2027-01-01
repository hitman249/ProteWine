import _ from 'lodash';
import {AbstractModule} from '../abstract-module';
import Utils from '../../helpers/utils';
import {SessionType} from '../kernels/abstract-kernel';
import type AppFolders from '../app-folders';
import type FileSystem from '../file-system';
import type Settings from '../settings';
import {FpsModes} from '../plugins/types';
import type {BiasModes, FsrModes, FsrSharpening} from '../plugins/types';
import type {EnvType} from '../kernels/environment';
import type {App} from '../../app';
import type Plugins from '../plugins';
import type {Kernel} from '../kernels';
import type {Resolution} from '../monitor';

export type ConfigType = {
  createAt: number,
  poster?: string,
  icon?: string,
  size?: number,
  sizeFormatted?: string,
  menuIcons?: string[],
  desktopIcons?: string[],
  steamIcons?: boolean,
  game: {
    path: string,
    arguments: string,
    name: string,
    /** Рабочий каталог запуска внутри drive_c (`/Games/<каталог>`); пусто — каталог exe. */
    workDir?: string,
    sort?: number,
    time?: number,
    timeFormatted?: string,
  },
  kernel: {
    window: boolean,
    d3d12: boolean,
    d3d11: boolean,
    d3d10: boolean,
    d3d9: boolean,
    d3d8: boolean,
    d7vk: boolean,
    gxvk: boolean,
    nvapi: boolean,
    ntsync: boolean,
    esync: boolean,
    fsync: boolean,
    fsrMode: FsrModes,
    fsrStrength: FsrSharpening,
    bias: BiasModes,
    /** API оверлея FPS (`Play & FPS`), по умолчанию Vulkan. */
    fpsMode: FpsModes,
  },
}

/**
 * Имя виртуального рабочего стола Wine (`explorer /desktop=<name>,<size>`).
 * Пробелы и запятые ломают аргумент: лончер Proton передаёт его без кавычек,
 * а запятая отделяет размер. Буквы/цифры и `._-` сохраняем для узнаваемости.
 */
const DESKTOP_UNSAFE_NAME: RegExp = /[^\p{L}\p{N}._-]+/gu;
const DESKTOP_DEFAULT_NAME: string = 'ProteWine';

/** Расширения картинок, с которыми постер мог попасть в каталог конфига. */
const POSTER_EXTENSIONS: string[] = ['png', 'jpeg', 'jpg', 'webp', 'gif'];
/** Имя постера: `poster.png` или `poster-<ms>.png`. */
const POSTER_NAME: RegExp = /^poster(-\d+)?\.(png|jpeg|jpg|webp|gif)$/i;
/** Имя постера с версией; такие файлы приоритетнее старых `poster.png`. */
const VERSIONED_POSTER: RegExp = /^poster-\d+\.(png|jpeg|jpg|webp|gif)$/i;

/**
 * Иконка намеренно остаётся `icon.png`: путь иконки записан в `.desktop`
 * (`Icon=`) и в Steam-ярлык. Версия в имени сломала бы уже созданные ярлыки,
 * и `removeIcon()` удалил бы файл, на который они ссылаются.
 */

export default class Config extends AbstractModule {
  private readonly path: string;
  private readonly envPath: string;
  private readonly steamPath: string;
  private env: EnvType;
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly settings: Settings;
  private readonly app: App;

  private config: ConfigType;

  constructor(path: string, appFolders: AppFolders, fs: FileSystem, settings: Settings, app: App) {
    super();
    this.path = path;
    this.envPath = `${fs.dirname(path)}/.env`;
    this.steamPath = `${fs.dirname(path)}/steam.sh`;
    this.appFolders = appFolders;
    this.fs = fs;
    this.settings = settings;
    this.app = app;

    this.appendTime = this.appendTime.bind(this);
  }

  public async init(): Promise<void> {
    await this.load();
  }

  private async load(): Promise<void> {
    const path: string = this.path;

    if (!this.config && await this.fs.exists(path)) {
      this.config = Utils.jsonDecode(await this.fs.fileGetContents(path));
    }

    if (!this.config) {
      this.config = this.getDefaultConfig();
    }

    if (await this.fs.exists(this.envPath)) {
      this.env = Utils.parseEnv(await this.fs.fileGetContents(this.envPath));
    } else {
      this.env = {};

      if (await this.fs.exists(path)) {
        await this.fs.filePutContents(this.envPath, '');
      }
    }
  }

  public async save(): Promise<void> {
    const path: string = this.path;

    if (!this.config) {
      await this.load();
    }

    const folder: string = this.fs.dirname(path);

    if (!await this.fs.exists(folder)) {
      await this.fs.mkdir(folder);
    }

    if (await this.fs.exists(path)) {
      await this.fs.rm(path);
    }

    await this.updateSteam();

    return this.fs.filePutContents(path, Utils.jsonEncode(Object.assign({}, this.config, {size: undefined})));
  }

  public async updateSteam(): Promise<void> {
    const kernel: Kernel = this.app.getKernels().getKernel();
    const plugins: Plugins = this.app.getPlugins();

    if (!kernel || !plugins) {
      return;
    }

    // `plugins.getEnv()` строит окружение по активному config. При импорте игры
    // config ещё не передан плагинам, поэтому steam.sh терял env плагинов
    // (NTsync/ESync/Fsync, DXVK-оверрайды).
    plugins.setConfig(this);

    const env: EnvType = Object.assign({}, await plugins.getEnv(), this.getEnv());
    const container: string = await kernel.getCmd(this.getCmd(), SessionType.RUN, env, {
      // У Steam-ярлыка должен быть свой файл команды: общий prefix-файл
      // перезаписался бы при следующем сохранении другой игры.
      pluginLaunchFileHost: `${this.fs.dirname(this.path)}/plugin-launch.txt`,
    });

    // `steam.sh` запускается Steam из StartDir, поэтому переход в Work Dir
    // должен быть частью самого скрипта: игра ищет файлы относительно cwd.
    const workDir: string | undefined = await this.getWorkDir();
    const cd: string = workDir ? `cd "${workDir}" && ` : '';
    const script: string = `#!/usr/bin/env bash

${cd}${container}`;

    await this.fs.filePutContents(this.steamPath, script);
    await this.fs.chmod(this.steamPath);
  }

  public getSteamPath(): string {
    return this.steamPath;
  }

  public get sort(): number {
    return this.config?.game.sort ?? 500;
  }

  public get id(): string {
    return String(this.config?.createAt);
  }

  public get title(): string {
    return this.config?.game.name;
  }

  public getGamePath(): string {
    return this.config?.game.path;
  }

  public getArguments(): string {
    return this.config?.game.arguments || '';
  }

  /**
   * Путь к файлу игры на диске хоста.
   *
   * `game.path` хранится как путь внутри drive_c (`/Games/<игра>/game.exe`),
   * причём `/Games` — это symlink на `<root>/data/games`. Прямая склейка
   * `<root>/data/games` + `game.path` давала `<root>/data/games/Games/...`:
   * файла там нет, извлечение иконки из exe молча пропускалось. Каталог игр
   * заменяем на настоящий путь, остальные каталоги (`/Program Files/...`)
   * берём из drive_c текущего kernel.
   */
  public async getExeFile(): Promise<string | undefined> {
    const gamePath: string = (this.config?.game?.path || '')
      .replace(/\\/g, '/')
      .trim();

    if (!gamePath || !_.startsWith(gamePath, '/')) {
      return undefined;
    }

    const chunks: string[] = _.trimStart(gamePath, '/').split('/');

    if ('Games' === chunks[0]) {
      return `${await this.appFolders.getGamesDir()}/${chunks.slice(1).join('/')}`;
    }

    return `${await this.app.getKernels().getKernel().getDriveCDir()}/${chunks.join('/')}`;
  }

  public getEnv(): EnvType {
    return this.env || {};
  }

  /** Путь к `.env` игры: файл лежит рядом с `link.json` в каталоге конфига. */
  public getEnvPath(): string {
    return this.envPath;
  }

  public async getEnvText(): Promise<string> {
    if (!await this.fs.exists(this.envPath)) {
      return '';
    }

    return await this.fs.fileGetContents(this.envPath);
  }

  /**
   * Сохраняет текст `.env` как введён пользователь и сразу обновляет
   * окружение игры: следующий запуск берёт `getEnv()`, а `steam.sh` — свежий
   * набор переменных.
   */
  public async setEnvText(text: string): Promise<void> {
    const folder: string = this.fs.dirname(this.envPath);

    if (!await this.fs.exists(folder)) {
      await this.fs.mkdir(folder);
    }

    await this.fs.filePutContents(this.envPath, text);
    this.env = Utils.parseEnv(text);
    await this.updateSteam();
  }

  public async getConfig(): Promise<ConfigType> {
    return {
      ...this.config,
      poster: await this.getPoster(),
      icon: await this.getIcon(),
    };
  }

  public set(path: string, value: any): void {
    _.set(this.config, path, value);
  }

  /**
   * Путь на диске хоста в формате drive_c (`/Games/<...>`). Каталог игр
   * заменяется на `Games`, как в `setPath`: `/Games` в prefix — symlink на
   * `<root>/data/games`, поэтому хранить абсолютный путь хоста нельзя.
   */
  private async toDrivePath(path: string): Promise<string> {
    let chunks: string[] = path.split('/drive_c/');
    const gamesDir: string = await this.appFolders.getGamesDir();
    chunks = chunks[chunks.length - 1].split(gamesDir).join('Games').split(gamesDir);
    const normalized: string = `/${_.trimStart(chunks[chunks.length - 1], '/')}`;
    return normalized.length > 1 ? normalized.replace(/\/+$/, '') : normalized;
  }

  public async setPath(path: string): Promise<void> {
    this.set('game.path', await this.toDrivePath(path));
  }

  public async setWorkDir(path: string): Promise<void> {
    this.set('game.workDir', path ? await this.toDrivePath(path) : '');
  }

  /**
   * Рабочий каталог запуска игры на диске хоста. Явный `game.workDir` имеет
   * приоритет; без него это каталог, в котором лежит exe игры.
   */
  public async getWorkDir(): Promise<string | undefined> {
    const workDir: string = String(this.config?.game?.workDir ?? '')
      .replace(/\\/g, '/')
      .trim();

    if (workDir) {
      if (!_.startsWith(workDir, '/')) {
        return workDir;
      }

      const chunks: string[] = _.trimStart(workDir, '/').split('/').filter(Boolean);

      if ('Games' === chunks[0]) {
        const gamesDir: string = await this.appFolders.getGamesDir();
        const rest: string = chunks.slice(1).join('/');
        return rest ? `${gamesDir}/${rest}` : gamesDir;
      }

      return `${await this.app.getKernels().getKernel().getDriveCDir()}/${chunks.join('/')}`;
    }

    const exeFile: string | undefined = await this.getExeFile();
    return exeFile ? this.fs.dirname(exeFile) : undefined;
  }

  public async setArguments(cmd: string): Promise<void> {
    this.set('game.arguments', cmd);
  }

  public async setTitle(title: string): Promise<void> {
    this.set('game.name', title);
  }

  public async loadSize(): Promise<void> {
    if (undefined !== this.config?.size) {
      return;
    }

    const gamePath: string = String(_.get(this.config, 'game.path', ''))
      .replace(/\\/g, '/')
      .trim();
    const chunks: string[] = _.trimStart(gamePath, '/')
      .split('/')
      .filter((chunk: string): boolean => chunk.length > 0);

    if ('Games' === chunks[0] && chunks.length > 1) {
      // Игры лежат в `<root>/data/games/<каталог>`, C:\Games — симлинк на него.
      this.set('size', await this.fs.size(`${await this.appFolders.getGamesDir()}/${chunks[1]}`));
      return;
    }

    // Вне C:\Games размер считаем по каталогу исполняемого файла.
    const exeFile: string | undefined = await this.getExeFile();
    this.set('size', exeFile ? await this.fs.size(this.fs.dirname(exeFile)) : 0);
  }

  public getFolder(): string {
    return this.fs.dirname(this.path);
  }

  /**
   * Имя файла для нового постера. GPUI кэширует ассеты по пути (`AssetCache`),
   * поэтому перезапись `poster.png` оставляла в списке старую картинку: путь
   * не менялся, и библиотека рисовала байты из кэша. Версия в имени даёт
   * новый ключ ассета. Старые постеры удаляются отдельно через
   * `removePoster(dest)`: этот путь передаётся исключением, чтобы очистка не
   * зависела от того, успел ли `resize()` записать новый файл.
   */
  public async createPosterPath(): Promise<string> {
    const folder: string = this.getFolder();
    let stamp: number = Date.now();
    let path: string = `${folder}/poster-${stamp}.png`;

    // Две записи в одну миллисекунду получили бы общий путь и прежний кэш.
    while (await this.fs.exists(path)) {
      stamp += 1;
      path = `${folder}/poster-${stamp}.png`;
    }

    return path;
  }

  private async getPosterPath(): Promise<string> {
    const folder: string = this.getFolder();
    const names: string[] = await this.fs.readDir(folder);
    const versioned: string | undefined = names.find((name: string): boolean => VERSIONED_POSTER.test(name));

    if (versioned) {
      return `${folder}/${versioned}`;
    }

    for await (const ext of POSTER_EXTENSIONS) {
      const path: string = `${folder}/poster.${ext}`;

      if (await this.fs.exists(path)) {
        return path;
      }
    }
  }

  /**
   * Удаляет старые постеры, кроме `keep`. Шаблон `POSTER_NAME` совпадает и с
   * версионным `poster-<ms>.png`, поэтому вызов без исключения снёс бы постер,
   * который `createPosterPath()` только что выделил под новую картинку.
   */
  public async removePoster(keep?: string): Promise<void> {
    const folder: string = this.getFolder();
    const names: string[] = await this.fs.readDir(folder);

    for await (const name of names) {
      const path: string = `${folder}/${name}`;

      if (path === keep) {
        continue;
      }

      if (POSTER_NAME.test(name)) {
        await this.fs.rm(path);
      }
    }
  }

  public async removeIcon(): Promise<void> {
    const path: string = `${this.getFolder()}/icon.png`;

    if (await this.fs.exists(path)) {
      await this.fs.rm(path);
    }
  }

  public async remove(): Promise<void> {
    const folder: string = this.getFolder();

    if (await this.fs.exists(folder)) {
      await this.fs.rm(folder);
    }
  }

  public async getPoster(): Promise<string> {
    return await this.getPosterPath();
  }

  public async getIcon(): Promise<string> {
    const folder: string = this.getFolder();
    const path: string = `${folder}/icon.png`;

    if (await this.fs.exists(path)) {
      return path;
    }
  }

  public getCmd(): string {
    return `"C:${this.config.game.path}" ${this.config.game.arguments}`;
  }

  public async getDesktop(): Promise<string> {
    if (!this.isWindow()) {
      return '';
    }

    const title: string = (`${this.config.game.name}`
      .replace(DESKTOP_UNSAFE_NAME, '_')
      .replace(/^_+|_+$/g, '')) || DESKTOP_DEFAULT_NAME;
    const {width, height}: Resolution = await this.app.getMonitor().getResolution();
    const resolution: string = `${width}x${height}`;

    return `explorer "/desktop=${title},${resolution}"`;
  }

  public getDefaultConfig(): any {
    return {
      createAt: 0,
      game: {
        path: '',
        arguments: '',
        name: '',
        workDir: '',
        sort: 500,
        time: 0,
      },
      kernel: {
        window: false,
        d3d12: true,
        d3d11: true,
        d3d10: true,
        d3d9: true,
        d3d8: true,
        d7vk: true,
        gxvk: true,
        nvapi: true,
        ntsync: true,
        esync: true,
        fsync: false,
        fsrMode: '',
        fsrStrength: '2',
        bias: '',
        fpsMode: FpsModes.VULKAN,
      },
    };
  }

  public async appendTime(seconds: number): Promise<void> {
    this.config.game.time += seconds;
    await this.save();
  }

  public isEsync(): boolean {
    return _.get(this.config, 'kernel.esync', true);
  }

  public isNtsync(): boolean {
    return _.get(this.config, 'kernel.ntsync', true);
  }

  public isFsync(): boolean {
    return _.get(this.config, 'kernel.fsync', false);
  }

  public isNvapi(): boolean {
    return _.get(this.config, 'kernel.nvapi', true);
  }

  public isD3d12(): boolean {
    return _.get(this.config, 'kernel.d3d12', true);
  }

  public isD3d11(): boolean {
    return _.get(this.config, 'kernel.d3d11', true);
  }

  public isD3d10(): boolean {
    return _.get(this.config, 'kernel.d3d10', true);
  }

  public isD3d9(): boolean {
    return _.get(this.config, 'kernel.d3d9', true);
  }

  public isD3d8(): boolean {
    return _.get(this.config, 'kernel.d3d8', true);
  }

  /**
   * Режим D7VK для игры: включённый использует установленный плагин, а
   * выключенный возвращает встроенный ddraw Wine. Старым конфигам без ключа
   * соответствует прежнее поведение — плагин применяется, если установлен.
   */
  public isD7vk(): boolean {
    return _.get(this.config, 'kernel.d7vk', true);
  }

  /** Режим GXVK для игры: включённый использует плагин, выключенный — нет. */
  public isGxvk(): boolean {
    return _.get(this.config, 'kernel.gxvk', true);
  }

  public isWindow(): boolean {
    return _.get(this.config, 'kernel.window', false);
  }

  public getFrsMode(): string {
    return _.get(this.config, 'kernel.fsrMode', '');
  }

  public getFsrStrength(): string {
    return _.get(this.config, 'kernel.fsrStrength', '2');
  }

  public getBiasMode(): string {
    return _.get(this.config, 'kernel.bias', '');
  }

  /**
   * Графический API оверлея FPS. Старые конфиги игры не содержат
   * `kernel.fpsMode` — по умолчанию используется Vulkan.
   */
  public getFpsMode(): FpsModes {
    const value: unknown = _.get(this.config, 'kernel.fpsMode', FpsModes.VULKAN);

    return FpsModes.OPENGL === value ? FpsModes.OPENGL : FpsModes.VULKAN;
  }
}