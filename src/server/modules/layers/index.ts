import {AbstractModule} from '../abstract-module';
import _ from 'lodash';
import Layer from './layer';
import {TaskEvent} from '../tasks/types.ts';
import Utils, {type DecodedTextType} from '../../helpers/utils';
import type AppFolders from '../app-folders';
import type FileSystem from '../file-system';
import type Kernels from '../kernels';
import type {Kernel} from '../kernels';
import type Snapshot from '../snapshot';
import type Command from '../command';
import type {Options} from '../../helpers/copy-dir';
import type System from '../system';
import Database from './database';
import Replaces from '../replaces';

import type {CoreArchiveEntry, CoreSnapshotLayerReport} from '../../../types/core';

/** Запись содержимого архива слоя для попапа просмотра. */
export type LayerArchiveItem = {
  path: string,
  directory: boolean,
  size: number,
  sizeFormatted: string,
};

export type LayerSaveOptions = {
  /**
   * Удалять слой, если снапшот не обнаружил изменений. Используется автослоями:
   * пустой запуск Windows-программы не должен оставлять слой в списке Layers.
   */
  dropEmpty?: boolean,
  /**
   * Название слоя. Для установки плагинов слой называется по имени плагина
   * и его версии, например `DXVK 2.7.1`; каталог переименовывается kebab-case.
   */
  title?: string,
};

export default class Layers extends AbstractModule {
  private index: number = 0;
  private layersDir: string;

  public readonly database: Database;
  public readonly appFolders: AppFolders;
  public readonly fs: FileSystem;
  public readonly kernels: Kernels;
  public readonly snapshot: Snapshot;
  public readonly command: Command;
  public readonly system: System;
  public readonly replaces: Replaces;

  constructor(appFolders: AppFolders, fs: FileSystem, kernels: Kernels, snapshot: Snapshot, command: Command, system: System, replaces: Replaces) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.kernels = kernels;
    this.snapshot = snapshot;
    this.command = command;
    this.system = system;
    this.replaces = replaces;
    this.database = new Database(fs, system, this);
  }

  public async init(): Promise<void> {
    this.layersDir = await this.appFolders.getLayersDir();
    await this.database.init();
  }

  private async createLayerPath(): Promise<string> {
    const path: string = `${this.layersDir}/layer-${this.index}`;

    if (await this.fs.exists(path)) {
      this.index++;
      return this.createLayerPath();
    }

    return path;
  }

  public async create(): Promise<void> {
    this.fireEvent(TaskEvent.RUN, 'Start creating snapshot prefix.');
    this.fireEvent(TaskEvent.LOG, 'Creating snapshot prefix. Step: before prefix changes.');

    await this.snapshot.createBefore();

    if (!await this.isProcessed()) {
      const path: string = await this.createLayerPath();
      const layer: Layer = new Layer(path, this);
      await layer.init();
      await layer.save();
    }

    this.fireEvent(TaskEvent.LOG, 'Snapshot "before" created successfully.');
  }

  public async makeLayer(options: LayerSaveOptions = {}): Promise<void> {
    this.fireEvent(TaskEvent.RUN, 'Start creating layer.');
    this.fireEvent(TaskEvent.LOG, 'Creating snapshot prefix. Step: after prefix changes.');

    const layer: Layer = await this.getTmpLayer();

    if (!layer) {
      this.fireEvent(TaskEvent.LOG, 'Error. Session not started.');
      return;
    }

    const report: CoreSnapshotLayerReport = await this.snapshot.createAfter();
    const layerDir: string = await this.snapshot.getLayerDir();

    if (!await this.fs.exists(layerDir)) {
      this.fireEvent(TaskEvent.LOG, 'The snapshot creation failed.');
      return;
    }

    this.fireEvent(TaskEvent.LOG, 'Snapshot "after" created successfully.');

    // Реальных изменений нет: файловые диффы пусты и реестр не изменился.
    // Слой, состоящий только из пустого каталога, в Layers не сохраняется.
    if (options.dropEmpty && 0 === report.files && !report.registry) {
      this.fireEvent(TaskEvent.LOG, 'No changes detected. The empty layer was removed.');

      await this.fs.rm(layerDir);
      await layer.remove();
      await this.snapshot.clear();

      return;
    }

    if (await this.fs.exists(layer.getFolder())) {
      await this.fs.rm(layer.getFolder());
    }

    await this.fs.mv(layerDir, layer.getFolder());

    layer.set('created', true);
    layer.set('size', await this.fs.size(layer.getFolder()));

    if (options.title) {
      layer.set('title', options.title);
    }

    await layer.save();

    // `setTitle()` переименовывает каталог в kebab-case имени; если такой
    // каталог уже существует, заголовок сохраняется, но имя каталога не
    // меняется, чтобы не перетереть чужой слой. Ошибка переименования не
    // отменяет уже сохранённый слой: заголовок остаётся в `layer.json`.
    if (options.title) {
      try {
        await layer.setTitle(options.title);
      } catch (error: unknown) {
        console.warn('[ProteWine] layer rename failed:', error);
      }
    }

    await this.snapshot.clear();

    this.fireEvent(TaskEvent.LOG, options.title
      ? `Layer "${options.title}" created successfully.`
      : 'Layer created successfully.');
  }

  public async cancel(): Promise<void> {
    await this.snapshot.clear();
    const layer: Layer = await this.getTmpLayer();

    if (layer) {
      await layer.remove();
    }
  }

  public async isProcessed(): Promise<boolean> {
    const paths: string[] = await this.fs.glob(`${this.layersDir}/*`);

    /**
     * Параллельный обход: каждый `await` в `Layer.init()` ждёт тик кадра,
     * последовательное чтение десяти `layer.json` давало задержку перед
     * открытием меню действий «Add layer».
     */
    const layers: Layer[] = await Promise.all(paths.map(async (path: string): Promise<Layer> => {
      const layer: Layer = new Layer(path, this);
      await layer.init();

      return layer;
    }));

    return layers.some((layer: Layer): boolean => !layer.created);
  }

  public async getList(): Promise<Layer[]> {
    const paths: string[] = await this.fs.glob(`${this.layersDir}/*`);

    /** Тот же параллельный обход, что и в `isProcessed()`: ждём кадр не на каждой записи. */
    const layers: Layer[] = await Promise.all(paths.map(async (path: string): Promise<Layer> => {
      const layer: Layer = new Layer(path, this);
      await layer.init();

      return layer;
    }));

    const configs: Layer[] = layers.filter((layer: Layer): boolean => layer.created);

    return _.sortBy(
      configs,
      ['sort', 'createdAt'],
    );
  }

  public async getById(id: string): Promise<Layer> {
    return (await this.getList()).find((item: Layer): boolean => id === item.id);
  }

  public async getTmpLayer(): Promise<Layer> {
    const paths: string[] = await this.fs.glob(`${this.layersDir}/*`);

    for await (const path of paths) {
      const layer: Layer = new Layer(path, this);
      await layer.init();

      if (!layer.created) {
        return layer;
      }
    }
  }

  private async unpack(path: string, driveC: string): Promise<boolean> {
    if (!await this.fs.exists(path)) {
      return false;
    }

    await this.command.exec(`tar -h -xzf "${path}" -C "${driveC}"`);

    return true;
  }

  public async install(): Promise<void> {
    const layers: Layer[] = ((await this.getList()) || []).filter((layer: Layer) => layer.active);

    if (!layers || 0 === layers.length) {
      return;
    }

    const kernel: Kernel = this.kernels.getKernel();

    if (!await this.fs.exists(await kernel.getPrefixDir())) {
      return;
    }

    const driveC: string = await kernel.getDriveCDir();
    const username: string = await kernel.getUserName();
    const userDefault: string = `${driveC}/users/default`;
    const userCurrent: string = `${driveC}/users/${username}`;
    const overwrite: Options = {overwrite: true};

    for await (const layer of layers) {
      const file: string = await layer.getFilesArchive();

      if (await this.fs.exists(file)) {
        await this.unpack(file, driveC);

        if ('default' !== username && await this.fs.exists(userDefault)) {
          await this.fs.mv(userDefault, userCurrent, overwrite);
        }
      }
    }
  }

  public async getRegistry(): Promise<string[]> {
    const layers: Layer[] = ((await this.getList()) || []).filter((layer: Layer) => layer.active);

    if (!layers || 0 === layers.length) {
      return [];
    }

    const register: string[] = [];
    const skip: string[] = ['Windows Registry Editor Version 5.00', 'REGEDIT4'];

    for await (const layer of layers) {
      for await (const path of await layer.getRegistryFiles()) {
        const plainText: string = await this.fs.fileGetContents(path, true);
        const lines: string[] = (await this.replaces.replaceByString(plainText)).split('\n');

        if (skip.indexOf(_.head(lines)) !== -1) {
          lines.shift();
        }

        register.push(...lines);
      }
    }

    return register;
  }

  /**
   * Канонический путь внутри папки слоя. Корень проверяется по каталогу
   * активных слоёв, а `realpath` разворачивает `..` и симлинки: ссылка,
   * ведущая за пределы каталога слоя, отклоняется. Разбор `layer.json` здесь
   * не нужен, поэтому просмотр и правка файлов работают даже при испорченном
   * JSON слоя.
   */
  public async getViewPath(root: string, path?: string): Promise<{folder: string, target: string}> {
    const base: string = await core.fs.realpath(await this.appFolders.getLayersDir());
    const folder: string = await core.fs.realpath(root);

    if (folder === base || !folder.startsWith(`${base}/`) || folder.slice(base.length + 1).includes('/')) {
      throw new Error('Folder is outside the layers directory');
    }

    const target: string = path ? await core.fs.realpath(path) : folder;

    if (target !== folder && !target.startsWith(`${folder}/`)) {
      throw new Error('Path is outside the layer folder');
    }

    return {folder, target};
  }

  /** Текст файла слоя в исходной кодировке без обрезки и смены переводов строк. */
  public async readViewText(root: string, path: string): Promise<string> {
    const {target} = await this.getViewPath(root, path);
    const bytes: Uint8Array = await this.fs.fileGetContentsBuffer(target);
    const decoded: DecodedTextType = await Utils.decodeTextBytes(bytes);

    return decoded.text;
  }

  /** Запись отредактированного текста в той же кодировке, что и у файла. */
  public async writeViewText(root: string, path: string, text: string): Promise<void> {
    const {target} = await this.getViewPath(root, path);
    const original: Uint8Array = await this.fs.fileGetContentsBuffer(target);
    const decoded: DecodedTextType = await Utils.decodeTextBytes(original);
    const bytes: Uint8Array = await Utils.encodeTextBytes(text, decoded.encoding);

    await this.fs.filePutContents(target, bytes);
  }

  /** Содержимое архива слоя: список записей без распаковки на диск. */
  public async listViewArchive(root: string, path: string): Promise<LayerArchiveItem[]> {
    const {target} = await this.getViewPath(root, path);
    const entries: CoreArchiveEntry[] = await core.archive.list(target);

    return entries.map((entry: CoreArchiveEntry): LayerArchiveItem => ({
      ...entry,
      sizeFormatted: entry.directory ? '' : Utils.convertBytes(entry.size),
    }));
  }

  /** Текст записи архива для просмотра (редактирование архива не поддерживается). */
  public async readViewArchiveEntry(root: string, path: string, entry: string): Promise<string> {
    const {target} = await this.getViewPath(root, path);
    const bytes: Uint8Array = await core.archive.readEntry(target, entry);
    const decoded: DecodedTextType = await Utils.decodeTextBytes(bytes);

    return decoded.text;
  }

  public async exist(layer: Layer): Promise<boolean> {
    const layers: Layer[] = await this.getList();

    for (const item of layers) {
      if (item.getDirname() === layer.getDirname()) {
        return true;
      }
    }

    return false;
  }

  public async addLayer(layer: Layer): Promise<void> {
    if (await this.exist(layer)) {
      return;
    }

    await this.fs.cp(layer.getFolder(), `${this.layersDir}/${layer.getDirname()}`);
  }

  public async removeLayer(layer: Layer): Promise<void> {
    const layers: Layer[] = await this.getList();

    for await (const item of layers) {
      if (item.getDirname() === layer.getDirname()) {
        return await item.remove();
      }
    }
  }
}