import type Command from './command';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import _ from 'lodash';
import Utils from '../helpers/utils';
import {AbstractModule} from './abstract-module';
import Kernels, {Kernel} from './kernels';
import type {CoreShortcutInfo, CoreWalkEntry} from '../../types/core';

export type LinkInfoData = {
  title: string,
  filename: string,
  arguments: string,
  path: string,
};

const SKIP: string[] = [
  '3dfx',
  'benchmark',
  'binkplay',
  'browser',
  'changer',
  'client',
  'compiler',
  'config',
  'console',
  'crash',
  'decode',
  'dedicated',
  'depend',
  'directx',
  'dos4gw',
  'dump',
  'edit',
  'encoder',
  'files',
  'framework',
  'gamespy',
  'glide',
  'help',
  'install',
  'language',
  'maindos',
  'manual',
  'modeler',
  'patch',
  'process',
  'profile',
  'remove',
  'replay',
  'report',
  'send',
  'server',
  'service',
  'setting',
  'setup',
  'soundtrack',
  'studio',
  'tool',
  'unins',
  'unwise',
  'update',
  'upgrade',
  'vcredist',
  'voodoo',
  'version',
  'repair',
];

const PRIORITY: string[] = [
  'launch',
  'start',
];

const BINS: string[] = [
  'bin',
  'binaries',
  'bin64',
  'win64',
  'x64',
  'bin32',
  'win32',
  'x32',
  'system',
  'engine',
];

/**
 * Запасные ANSI-кодировки для старых .lnk (LinkInfo без Unicode-полей).
 * Первую попытку делает Rust по системной локали; сюда попадают только
 * варианты для ярлыков, созданных в другой локали Windows.
 */
const LNK_ANSI_ENCODINGS: string[] = [
  'utf-8',
  'windows-1251',
  'windows-1252',
  'windows-1250',
  'windows-1253',
  'windows-1254',
  'windows-1255',
  'windows-1256',
  'windows-1257',
  'windows-1258',
  'windows-874',
  'shift_jis',
  'gbk',
  'big5',
  'euc-kr',
];

type ExeCounters = {
  filename: string,
  path: string,
  link?: LinkInfoData,

  gameChunks: string[],     // имя папки в виде чанков
  filenameChunks: string[], // имя файла в виде чанков
  identicalChunks: number,  // идентичные слова из названия папки

  priority: boolean,        // содержит приоритетное слово, больше лучше
  first: number,            // количество совпадений первых букв со словами из названия папки, больше лучше
  lossFirst: number,        // количество символов не с первых мест, меньше лучше
  loss: number,             // количество букв не содержащихся в названии папки, меньше лучше
  count: number,            // общее количество совпадений букв в названии папки, больше лучше
  skips: number,            // количество совпадающих игнорирующих слов, меньше лучше
  size: number,             // размер exe файла
}

export default class LinkInfo extends AbstractModule {
  private readonly command: Command;
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly kernels: Kernels;

  constructor(appFolders: AppFolders, command: Command, fs: FileSystem, kernels: Kernels) {
    super();

    this.command = command;
    this.appFolders = appFolders;
    this.fs = fs;
    this.kernels = kernels;
  }

  public async init(): Promise<any> {
  }

  /**
   * Имя для сравнения: Unicode-нормализация NFC и нижний регистр.
   *
   * Один и тот же каталог может быть записан в ярлыке Windows и создан на
   * диске Wine в разных формах одной кириллицы (NFC/NFD). Побайтовое `===`
   * такие имена не сближает, и ссылка выпадала из импорта.
   */
  private normalizeName(value: string): string {
    return value.normalize('NFC').toLowerCase();
  }

  private linkTitle(path: string): string {
    return this.fs.basename(path).split('.').slice(0, -1).join('.');
  }

  /** Разбор .lnk собственным UTF-8-парсером (CoreShortcutInfo). */
  private async parseShortcut(path: string, encoding?: string): Promise<{link: LinkInfoData, ansi: boolean}> {
    const info: CoreShortcutInfo = await core.link.parse(path, encoding);
    const link: LinkInfoData = {
      title: this.linkTitle(path),
      filename: '',
      arguments: _.trim(String(info.arguments ?? ''), ' \t'),
      path: '',
    };

    if (info.path) {
      link.path = String(info.path).split('\\').join('/');
      link.filename = this.fs.basename(link.path);
    }

    return {link, ansi: info.ansi};
  }

  /**
   * Запасной разбор через lnkinfo: если Rust-парсер не увидел Local path
   * (нестандартная структура .lnk), оставляем прежнее поведение.
   */
  private async parseFileWithLnkinfo(path: string): Promise<LinkInfoData> {
    const result: LinkInfoData = {
      title: '',
      filename: '',
      arguments: '',
      path: '',
    };

    const start: string = 'Link information:';
    const local: string = 'Local path';
    const working: string = 'Working directory';
    const args: string = 'Command line arguments';

    const output: string[] = (await this.command.exec(`"${await this.appFolders.getLinkInfoFile()}" "${path}"`)).split(/\r?\n/);

    let isStarted: boolean = false;

    for (const line of output) {
      const fixLine: string = _.trim(line, ' \t');

      if (!isStarted) {
        if (-1 !== fixLine.indexOf(start)) {
          isStarted = true;
        }

        continue;
      }

      if (0 === fixLine.indexOf(local)) {
        result.path = _.trim(fixLine.split(':').slice(1).join(':'), ' \t').split('\\').join('/');
        result.filename = this.fs.basename(result.path);
        continue;
      }

      if (0 === fixLine.indexOf(working)) {
        continue;
      }

      if (0 === fixLine.indexOf(args)) {
        result.arguments = _.trim(fixLine.split(':').slice(1).join(':'), ' \t');
        continue;
      }

      if ('' === fixLine) {
        break;
      }
    }

    result.title = this.linkTitle(path);

    return result;
  }

  /**
   * Разбор .lnk с перебором ANSI-кодировок, пока путь не совпадёт с файлом
   * на диске. Unicode-поля (UTF-16LE) от кодировки не зависят.
   */
  private async parseLink(path: string): Promise<LinkInfoData | undefined> {
    const candidates: LinkInfoData[] = [];
    let parsedAny: boolean = false;

    for (const encoding of [undefined, ...LNK_ANSI_ENCODINGS]) {
      let parsed: {link: LinkInfoData, ansi: boolean};

      try {
        parsed = await this.parseShortcut(path, encoding);
      } catch (error: unknown) {
        break;
      }

      const link: LinkInfoData = parsed.link;

      if (!link.path) {
        break;
      }

      parsedAny = true;
      candidates.push(link);

      const exact: string | undefined = await this.findGamePath(link.path, false);

      if (exact && ((await this.fs.isFile(exact)) || (await this.fs.isDirectory(exact)))) {
        link.path = exact;
        return link;
      }

      // Unicode LinkInfo/строки: дальнейший перебор кодировок бессмыслен.
      if (!parsed.ansi) {
        break;
      }

      // Чистый ASCII одинаков во всех кодировках: перебирать нечего.
      if (!/[^\x00-\x7F]/.test(link.path + link.arguments)) {
        break;
      }
    }

    // Путь мог не совпасть по промежуточным каталогам (переименованная
    // папка): последняя попытка — поиск по имени файла.
    for (const link of candidates) {
      const any: string | undefined = await this.findGamePath(link.path, true);

      if (any && ((await this.fs.isFile(any)) || (await this.fs.isDirectory(any)))) {
        return {...link, path: any};
      }
    }

    if (!parsedAny) {
      const legacy: LinkInfoData = await this.parseFileWithLnkinfo(path);

      if (!legacy.path) {
        return undefined;
      }

      legacy.path = await this.findGamePath(legacy.path);

      if (legacy.path && ((await this.fs.isFile(legacy.path)) || (await this.fs.isDirectory(legacy.path)))) {
        return legacy;
      }
    }

    return undefined;
  }

  private async findExeFiles(path: string, allFiles: string[] = []): Promise<string[]> {
    const exeFiles: string[] = await this.fs.glob(`${path}/*.{EXE,exe,Exe}`);

    if (exeFiles.length > 0) {
      allFiles.push(...exeFiles);
      return allFiles;
    }

    const folders: string[] = [];

    for await (const folder of await this.fs.glob(`${path}/*`)) {
      if (await this.fs.isDirectory(folder)) {
        folders.push(folder);
      }
    }

    for await (const bin of BINS) {
      for await (const folder of folders) {
        const name: string = this.fs.basename(folder).toLowerCase();

        if (bin === name) {
          const result: string[] = await this.findExeFiles(folder, allFiles);

          if (result.length > 0) {
            return result;
          }
        }
      }
    }

    return allFiles;
  }

  private async getExeFiles(path: string): Promise<string[]> {
    const exeFiles: string[] = await this.findExeFiles(path);

    if (exeFiles.length > 0) {
      return exeFiles;
    }

    return await this.fs.glob(`${path}/**/*.{EXE,exe,Exe}`);
  }

  private getIdenticalChunks(gameChunks: string[], filenameChunks: string[]): number {
    let i: number = 0;

    for (const file of filenameChunks) {
      for (const game of gameChunks) {
        if (-1 !== game.indexOf(file)) {
          i++;
        }
      }
    }

    return i;
  }

  private isPriority(filename: string): boolean {
    for (const item of PRIORITY) {
      if (-1 !== filename.indexOf(item)) {
        return true;
      }
    }

    return false;
  }

  private getSkipChunks(filename: string): number {
    let i: number = 0;

    for (const item of SKIP) {
      if (-1 !== filename.indexOf(item)) {
        i++;
      }
    }

    return i;
  }

  private dropExtension(name: string): string {
    const chunks: string[] = name.split('.');
    chunks.pop();

    return chunks.join('.');
  }

  private getChunks(name: string): string[] {
    return _.snakeCase(name).split('_');
  }

  private getSymbolsCounter(filename: string, gameChunks: string[]): {first: number, lossFirst: number, loss: number, count: number} {
    let first: number = 0;
    let lossFirst: number = 0;
    let loss: number = 0;
    let count: number = 0;

    for (const symbol of filename.split('')) {
      for (const chunk of gameChunks) {
        const position: number = chunk.indexOf(symbol);

        if (0 === position) {
          first++;
        } else if (-1 !== position) {
          lossFirst++;
        } else {
          loss++;
        }
      }
    }

    count = first + lossFirst;

    return {first, lossFirst, loss, count};
  }

  private async findAutoLink(path: string): Promise<LinkInfoData> {
    const allFiles: ExeCounters[] = [];
    const exeFiles: string[] = await this.getExeFiles(path);
    const gameName: string = this.fs.basename(path);

    for await (const path of exeFiles) {
      const filename: string = this.fs.basename(path);
      const filenameLowCase: string = this.dropExtension(filename).toLowerCase();
      const file: ExeCounters = {
        filename,
        path,

        gameChunks: this.getChunks(gameName),
        filenameChunks: this.getChunks(this.dropExtension(filename)),
        identicalChunks: 0,

        priority: this.isPriority(filenameLowCase),
        first: 0,
        lossFirst: 0,
        loss: 0,
        count: 0,
        skips: this.getSkipChunks(filenameLowCase),
        size: await this.fs.size(path),
      };

      file.identicalChunks = this.getIdenticalChunks(file.gameChunks, file.filenameChunks);

      const {first, lossFirst, loss, count}: {first: number, lossFirst: number, loss: number, count: number}
        = this.getSymbolsCounter(file.filenameChunks.join(''), file.gameChunks);

      file.first = first;
      file.lossFirst = lossFirst;
      file.loss = loss;
      file.count = count;

      allFiles.push(file);
    }

    const up: number = -1;
    const down: number = 1;
    const equal: number = 0;


    allFiles.sort((a: ExeCounters, b: ExeCounters): number => {
      if (a.priority && !b.priority) {
        return up;
      }
      if (!a.priority && b.priority) {
        return down;
      }

      if (a.skips < b.skips) {
        return up;
      }
      if (a.skips > b.skips) {
        return down;
      }

      if (a.identicalChunks > b.identicalChunks) {
        return up;
      }
      if (a.identicalChunks < b.identicalChunks) {
        return down;
      }

      if (a.first > b.first) {
        return up;
      }
      if (a.first < b.first) {
        return down;
      }

      if (a.lossFirst > b.lossFirst) {
        return down;
      }
      if (a.lossFirst < b.lossFirst) {
        return up;
      }

      if (a.loss < b.loss) {
        return up;
      }
      if (a.loss > b.loss) {
        return down;
      }

      if (a.count > b.count) {
        return up;
      }
      if (a.count < b.count) {
        return down;
      }

      if (a.size > b.size) {
        return up;
      }
      if (a.size < b.size) {
        return down;
      }

      return equal;
    });

    if (0 === allFiles.length) {
      return;
    }

    const gamePath: string = allFiles?.[0]?.path;

    return {
      path: gamePath,
      arguments: '',
      filename: this.fs.basename(gamePath),
      title: this.fs.basename(path),
    };
  }

  /**
   * Хвост Windows-пути без буквы диска: `C:\Games\Игра\game.exe` →
   * `['Games', 'Игра', 'game.exe']`.
   */
  private splitWindowsPath(pathExe: string): string[] {
    return pathExe
      .replace(/^[a-zA-Z]:\//, '')
      .split('/')
      .filter((chunk: string): boolean => Boolean(chunk));
  }

  /**
   * Пройти компоненты пути по каталогу, сравнивая имена нормализованно.
   *
   * `tolerant` повторяет эталонный обход каталога игр: первый компонент
   * (`Games`) описывает сам каталог, поэтому несовпавший сегмент просто
   * пропускается. Для drive_c нужен строгий обход: там пропуск компонента
   * уводит в чужой каталог.
   */
  private async walkPath(baseDir: string, chunks: string[], tolerant: boolean): Promise<string | undefined> {
    let current: string = baseDir;
    let items: string[] = await this.fs.glob(`${current}/*`);
    let matched: boolean = false;

    for await (const chunk of chunks) {
      const wanted: string = this.normalizeName(chunk);
      const found: string | undefined = items.find(
        (path: string): boolean => this.normalizeName(this.fs.basename(path)) === wanted,
      );

      if (!found) {
        if (tolerant) {
          continue;
        }

        return undefined;
      }

      matched = true;
      current = found;

      if (await this.fs.isFile(current)) {
        return current;
      }

      items = await this.fs.glob(`${current}/*`);
    }

    return matched ? current : undefined;
  }

  /**
   * Запасной поиск по имени последнего компонента пути.
   *
   * Нужен, когда имена промежуточных каталогов в ярлыке и на диске разошлись
   * (переименованная кириллическая папка, другая раскладка архива). Импорт не
   * должен терять игру из-за одного несовпавшего сегмента.
   */
  private async findPathByBasename(baseDir: string, filename: string): Promise<string | undefined> {
    const wanted: string = this.normalizeName(filename);

    if (!wanted) {
      return undefined;
    }

    const candidates: string[] = await this.fs.glob(`${baseDir}/**/*`);
    const files: string[] = [];

    for await (const path of candidates) {
      if (this.normalizeName(this.fs.basename(path)) !== wanted) {
        continue;
      }

      if (await this.fs.isFile(path)) {
        return path;
      }

      files.push(path);
    }

    // Ярлык может указывать на каталог, а не на exe: он тоже валиден.
    return files[0];
  }

  private async findGamePath(pathExe: string, allowBasename: boolean = true): Promise<string> {
    const kernel: Kernel = this.kernels.getKernel();
    const gamesDir: string = await kernel.getGamesDir();
    const chunks: string[] = this.splitWindowsPath(pathExe);
    const filename: string = chunks[chunks.length - 1] || '';

    // Игры ProteWine живут в `data/games` (в prefix — symlink `Games`).
    const gamesPath: string | undefined = await this.walkPath(gamesDir, chunks, true);

    if (gamesPath && await this.fs.isFile(gamesPath)) {
      return gamesPath;
    }

    // Игра могла быть установлена внутри prefix (`C:\Program Files\...`):
    // строгий обход по drive_c находит точный exe по тем же компонентам.
    const driveC: string = await kernel.getDriveCDir();
    const drivePath: string | undefined = await this.walkPath(driveC, chunks, false);

    if (drivePath && await this.fs.isFile(drivePath)) {
      return drivePath;
    }

    // Имена каталогов в ярлыке и на диске разошлись (переименованная папка
    // или exe): последняя попытка — поиск по имени файла в каталоге игр.
    if (allowBasename) {
      const renamed: string | undefined = await this.findPathByBasename(gamesDir, filename);

      if (renamed) {
        return renamed;
      }
    }

    // Ярлык может указывать на каталог, а не на исполняемый файл.
    return gamesPath || drivePath;
  }

  private isExistLink(link: LinkInfoData, links: LinkInfoData[]): boolean {
    for (const item of links) {
      if (
        this.normalizeName(item.title) === this.normalizeName(link.title)
        && this.normalizeName(item.filename) === this.normalizeName(link.filename)
        && item.arguments === link.arguments
      ) {
        return true;
      }
    }

    return false;
  }

  /**
   * Каталог игр для поиска авто-ссылок.
   *
   * Активный kernel может быть Proton: его wine-prefix лежит в
   * `<prefix>/pfx`, значит игры видны по пути `<prefix>/pfx/drive_c/Games`
   * (symlink на переносимый `<root>/data/games`). Если prefix ещё не создан
   * под текущий runner, kernel-путь не существует — тогда список игр берём
   * напрямую из `data/games`, иначе импорт показывал бы «пусто», хотя игры
   * на месте.
   */
  private async getGamesDirForSearch(kernel: Kernel): Promise<string> {
    const kernelGamesDir: string = await kernel.getGamesDir();

    if (await this.fs.isDirectory(kernelGamesDir)) {
      return kernelGamesDir;
    }

    return await this.appFolders.getGamesDir();
  }

  private isShortcutPath(path: string): boolean {
    return /\.lnk$/i.test(path);
  }

  /**
   * Обход дерева без разворота вложенных симлинков.
   *
   * Рекурсивный `glob` следует по каталогам-симлинкам: в Wine
   * `drive_c/users/Default/Downloads` ведёт в `~/Загрузки`, а если корень
   * приложения лежит внутри него, получается бесконечный цикл. `walk` с
   * `follow: false` разворачивает только корневой симлинк (например,
   * `drive_c/Games -> ../../data/games`), но не обходит циклы внутри.
   */
  private async walkShortcutPaths(rootDir: string): Promise<string[]> {
    if (!await this.fs.isDirectory(rootDir)) {
      return [];
    }

    const entries: CoreWalkEntry[] = await this.fs.walk(rootDir);

    return entries
      .filter((entry: CoreWalkEntry): boolean => 'dir' !== entry.kind && this.isShortcutPath(entry.path))
      .map((entry: CoreWalkEntry): string => entry.path);
  }

  private async walkShortcutDirs(pattern: string): Promise<string[]> {
    const roots: string[] = await this.fs.glob(pattern);
    const chunks: string[][] = [];

    for (const root of roots) {
      chunks.push(await this.walkShortcutPaths(root));
    }

    return chunks.flat();
  }

  private async globShortcutFiles(pattern: string): Promise<string[]> {
    const paths: string[] = await this.fs.glob(pattern);
    const files: string[] = [];

    for (const path of paths) {
      if (this.isShortcutPath(path) && await this.fs.isFile(path)) {
        files.push(path);
      }
    }

    return files;
  }

  /**
   * Все `.lnk` пользователя и игр: физические каталоги обходятся без
   * симлинков, а Desktop/Links/Downloads у пользователей проверяются
   * точечно (это ссылки на домашние каталоги хоста). Рекурсивный `glob`
   * по `users` здесь недопустим из-за циклов `Downloads -> ~/Загрузки -> ...`.
   */
  private async findShortcutPaths(usersDir: string, gamesDir: string): Promise<string[]> {
    const savesDir: string = await this.appFolders.getSavesDir();
    const paths: string[] = [
      ...await this.walkShortcutPaths(usersDir),
      ...await this.walkShortcutPaths(savesDir),
      ...await this.walkShortcutPaths(gamesDir),
      ...await this.walkShortcutDirs(`${usersDir}/*/Desktop`),
      ...await this.globShortcutFiles(`${usersDir}/*/Links/*.{LNK,lnk}`),
      ...await this.globShortcutFiles(`${usersDir}/*/Downloads/*.{LNK,lnk}`),
    ];

    return Array.from(new Set(paths)).sort();
  }

  public async findLinks(): Promise<LinkInfoData[]> {
    const links: LinkInfoData[] = [];

    const kernel: Kernel = this.kernels.getKernel();
    const fs: FileSystem = this.fs;

    const usersDir: string = `${await kernel.getDriveCDir()}/users`;
    const gamesDir: string = await this.getGamesDirForSearch(kernel);

    const shortcutPaths: string[] = await this.findShortcutPaths(usersDir, gamesDir);
    const gamesListPaths: string[] = (await fs.glob(`${gamesDir}/*`));

    for await (const path of shortcutPaths) {
      try {
        const link: LinkInfoData | undefined = await this.parseLink(path);

        if (link && !this.isExistLink(link, links)) {
          links.push(link);
        }
      } catch (error: unknown) {
        // Один битый .lnk не должен обнулять весь результат импорта.
        console.error('[ProteWine] link parse failed:', path, Utils.formatError(error));
      }
    }

    for await (const path of gamesListPaths) {
      if (await fs.isDirectory(path)) {
        try {
          const link: LinkInfoData = await this.findAutoLink(path);

          if (link && !this.isExistLink(link, links)) {
            links.push(link);
          }
        } catch (error: unknown) {
          console.error('[ProteWine] auto link failed:', path, Utils.formatError(error));
        }
      }
    }

    return links;
  }
}