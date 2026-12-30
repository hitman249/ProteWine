import _ from 'lodash';
import {AbstractModule} from './abstract-module';
import AppFolders from './app-folders';
import Command from './command';
import Utils from '../helpers/utils';
import CopyDir, {CopyDirEvent, type Options} from '../helpers/copy-dir';
import type {CoreWalkEntry, CoreWalkOptions} from '../../types/core';
import Archiver, {type Progress} from './archiver';
import CopyFile, {CopyFileEvent} from '../helpers/copy-file';

export default class FileSystem extends AbstractModule {
  private readonly appFolders: AppFolders;

  private DEFAULT_MODE_FILE: number = 0o644;
  private DEFAULT_MODE_DIR: number = 0o755;
  private FILE_APPEND: string = 'a';

  constructor(appFolders: AppFolders) {
    super();
    this.appFolders = appFolders;
  }

  public async init(): Promise<any> {
  }

  public async exec(cmd: string): Promise<string> {
    return await Command.create().exec(cmd);
  }

  public async exists(path: string): Promise<boolean> {
    return await core.fs.exists(_.trimEnd(path, '/'));
  }

  public async isDirectory(path: string): Promise<boolean> {
    return await core.fs.isDirectory(_.trimEnd(path, '/'));
  }

  public async isFile(path: string): Promise<boolean> {
    return await core.fs.isFile(_.trimEnd(path, '/'));
  }

  public async isSymbolicLink(path: string): Promise<boolean> {
    return await core.fs.isSymbolicLink(_.trimEnd(path, '/'));
  }

  public async getCreateDate(path: string): Promise<Date> {
    const stat = await core.fs.stat(_.trimEnd(path, '/'));
    return new Date(stat.mtimeMs);
  }

  public async mkdir(path: string): Promise<boolean> {
    const pathDir: string = _.trimEnd(path, '/');

    if (await core.fs.exists(pathDir)) {
      return true;
    }

    try {
      await core.fs.mkdir(pathDir);
      return true;
    } catch (error) {
      return false;
    }
  }

  /**
   * Размер файла или каталога.
   *
   * Каталог считает нативный `core.fs.size` — один проход `WalkDir` в Rust.
   * Прежний путь через `CopyDir` обходил всё дерево `glob`-ом и возвращал
   * только каталоги: файлы в сумму не попадали, размер оставался нулевым
   * (`n/a`), а на каждый каталог уходили отдельные вызовы рантайма.
   * Симлинк на каталог, как и раньше, меряется по самому линку, а не по цели.
   */
  public async size(path: string): Promise<number> {
    const target: string = _.trimEnd(path, '/');

    if (!await this.exists(target)) {
      return 0;
    }

    return await core.fs.size(target);
  }

  public async directoryAnalysis(path: string): Promise<CopyDir> {
    return new CopyDir(this, path);
  }

  public async rm(path: string): Promise<boolean> {
    try {
      await core.fs.rm(_.trimEnd(path, '/'));
      return true;
    } catch (error) {
      return false;
    }
  }

  public async mv(src: string, dest: string, options?: Options, callback?: (progress: Progress) => void): Promise<void> {
    if (await this.isDirectory(src)) {
      const copyDir: CopyDir = new CopyDir(this, src, dest);
      copyDir.on(
        CopyDirEvent.PROGRESS,
        (event: CopyDirEvent.PROGRESS, progress: Progress) => callback ? callback(progress) : undefined,
      );

      return copyDir.move(options);
    }

    const copyFile: CopyFile = new CopyFile(this, src, dest);
    copyFile.on(
      CopyFileEvent.PROGRESS,
      (event: CopyDirEvent.PROGRESS, progress: Progress) => callback ? callback(progress) : undefined,
    );

    return copyFile.move(options);
  }

  public async cp(src: string, dest: string, options?: Options, callback?: (progress: Progress) => void): Promise<void> {
    if (await this.isDirectory(src)) {
      const copyDir: CopyDir = new CopyDir(this, src, dest);
      copyDir.on(
        CopyDirEvent.PROGRESS,
        (event: CopyDirEvent.PROGRESS, progress: Progress) => callback ? callback(progress) : undefined,
      );

      return copyDir.copy(options);
    }

    const copyFile: CopyFile = new CopyFile(this, src, dest);
    copyFile.on(
      CopyFileEvent.PROGRESS,
      (event: CopyDirEvent.PROGRESS, progress: Progress) => callback ? callback(progress) : undefined,
    );

    return copyFile.copy(options);
  }

  public async resetFileTimestamps(path: string): Promise<boolean> {
    try {
      await core.fs.touch(path);
      return true;
    } catch (error) {
      return false;
    }
  }

  public async cpHardLink(src: string, dest: string): Promise<string> {
    if (await this.isDirectory(src)) {
      return await this.exec(`\\cp -ra --link "${src}" "${dest}"`);
    }

    return await this.exec(`\\cp -a --link "${src}" "${dest}"`);
  }

  public async glob(path: string, options: {} = {}): Promise<string[]> {
    return await core.fs.glob(path);
  }

  /** Записи дерева одним проходом Rust: файлы, каталоги и симлинки.
   *  Каталоги-симлинки не обходятся — их цель может быть вне prefix
   *  (`drive_c/users/Default/Desktop` → домашний каталог хоста). */
  public async walk(path: string, options: CoreWalkOptions = {}): Promise<CoreWalkEntry[]> {
    return await core.fs.walk(path, options);
  }

  /** Имена файлов каталога без путей. В отличие от `glob`, шаблонные
   *  символы в самом пути (`[`, `{`, `*`) здесь не имеют силы. */
  public async readDir(path: string): Promise<string[]> {
    try {
      return await core.fs.readDir(path);
    } catch (error: unknown) {
      // Каталог конфига мог исчезнуть между `load()` и `getList()`:
      // отсутствие картинок важнее ошибки чтения каталога.
      console.error('[ProteWine] read dir failed:', Utils.formatError(error), path);
      return [];
    }
  }

  public async fileGetContents(filepath: string, autoEncoding: boolean = false): Promise<string> {
    const bytes: Uint8Array = await core.fs.readFileBytes(filepath);

    if (autoEncoding) {
      return await Utils.normalize(bytes);
    }

    return await core.text.decode(bytes);
  }

  public async fileGetContentsBuffer(filepath: string): Promise<Uint8Array> {
    return await core.fs.readFileBytes(filepath);
  }

  public async fileGetContentsByEncoding(filepath: string, encoding: string = 'utf-8'): Promise<string> {
    const bytes: Uint8Array = await core.fs.readFileBytes(filepath);
    return await core.text.decode(bytes, encoding);
  }

  public async filePutContents(filepath: string, data: string | Uint8Array, flag?: string): Promise<void> {
    if (flag === this.FILE_APPEND) {
      await this.appendFile(filepath, data);
      return;
    }

    await core.fs.saveFile(filepath, data);
  }

  public async appendFile(filepath: string, data: string | Uint8Array): Promise<void> {
    await core.fs.appendFile(filepath, data);
  }

  public async relativePath(absPath: string, path?: string): Promise<string> {
    if (undefined !== path) {
      return _.trimStart(absPath.replace(path, '').trim(), '/');
    }

    return _.trimStart(absPath.replace(await this.appFolders.getRootDir(), '').trim(), '/');
  }

  public async chmod(path: string): Promise<string> {
    await core.fs.chmod(path);
    return '';
  }

  public async ln(path: string, dest: string): Promise<string> {
    await core.fs.ln(path, dest);
    return '';
  }

  public async lnOfRoot(path: string, dest: string): Promise<void> {
    if (!await this.exists(path)) {
      await this.mkdir(path);
    }

    if (!await this.exists(dest)) {
      await this.mkdir(dest);
    }

    if (!await this.isEmptyDir(dest) && await this.isEmptyDir(path)) {
      await this.mv(dest, path, {overwrite: true});
    }

    if (await this.exists(dest)) {
      await this.rm(dest);
    }

    /**
     * Источник передаём абсолютным путём. `core.fs.ln` считает относительную
     * ссылку от каталога ссылки к источнику, а `relativePath()` возвращает путь
     * относительно корня приложения — для `<prefix>/pfx/drive_c` это давало
     * лишний `..` и висячий симлинк. Эталонный `ln -sfr` запускается из корня
     * приложения, поэтому абсолютный источник даёт тот же результат.
     */
    await this.ln(path, dest);
  }

  public async readSymbolicLink(path: string): Promise<string | undefined> {
    try {
      return await core.fs.readlink(path);
    } catch (error) {
      return undefined;
    }
  }

  public async isEmptyDir(path: string): Promise<boolean> {
    return (await this.glob(`${_.trimEnd(path, '/')}/*`)).length === 0;
  }

  public dirname(src: string): string {
    return core.path.dirname(src);
  }

  public basename(src: string): string {
    return core.path.basename(src);
  }

  public extension(src: string): string {
    return _.trimStart(core.path.extname(src), '.');
  }

  public async getMd5File(src: string): Promise<string> {
    return await core.hash.md5File(src);
  }

  public async getSha256File(src: string): Promise<string> {
    return await core.hash.sha256File(src);
  }

  public async unpack(src: string, dest: string): Promise<Archiver> {
    return new Archiver(this, src, dest).unpack();
  }

  public isArchive(path: string): boolean {
    return Archiver.isArchive(path);
  }

  public async pack(path: string): Promise<Archiver> {
    return new Archiver(this, path).pack();
  }

  public getAppFolders(): AppFolders {
    return this.appFolders;
  }

  public async createTmpDir(): Promise<string> {
    const path: string = `${await this.appFolders.getCacheDir()}/tmp_${Utils.rand(10000, 99999)}`;

    if (await this.exists(path)) {
      return await this.createTmpDir();
    }

    await this.mkdir(path);

    return path;
  }
}