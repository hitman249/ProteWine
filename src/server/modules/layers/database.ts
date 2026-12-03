import {AbstractModule} from '../abstract-module';
import Utils from '../../helpers/utils';
import Layer, {type LayerDatabaseItemType} from './layer';
import type System from '../system';
import type FileSystem from '../file-system';
import type Layers from './index';

export default class Database extends AbstractModule {
  private readonly repository: string = '/.local/share/ProteWine/layers';
  private path: string;

  private readonly fs: FileSystem;
  private readonly system: System;
  private readonly layers: Layers;

  constructor(fs: FileSystem, system: System, layers: Layers) {
    super();

    this.fs = fs;
    this.system = system;
    this.layers = layers;
  }

  public async init(): Promise<any> {
    const homeDir: string = await this.system.getHomeDir();
    this.path = `${homeDir}${this.repository}`;

    if (!await this.fs.exists(this.path)) {
      await this.fs.mkdir(this.path);
    }
  }

  public async getById(id: string): Promise<Layer> {
    return (await this.getList()).find((item: Layer): boolean => id === item.id);
  }

  /**
   * Чтение `layer.json` идёт параллельно: каждый `await core.fs.*` завершается
   * на следующем тике кадра, поэтому последовательный обход десяти записей
   * стоил десятков кадров. `Promise.all` сохраняет порядок `paths`.
   */
  public async getList(): Promise<Layer[]> {
    const paths: string[] = Utils.natsort(await this.fs.glob(`${this.path}/*`));

    return await Promise.all(paths.map(async (path: string): Promise<Layer> => {
      const layer: Layer = new Layer(path, this.layers);
      await layer.init();

      return layer;
    }));
  }

  /**
   * Имена каталогов БД. `LayersApi.getList()` считает по ним признак `present`
   * для строк Layers — это тот же обход, что и у `exist()`, но без чтения
   * `layer.json` каждой записи.
   */
  public async getDirnames(): Promise<Set<string>> {
    const paths: string[] = await this.fs.glob(`${this.path}/*`);

    return new Set(paths.map((path: string): string => this.fs.basename(path)));
  }

  /**
   * Список БД с флагом присутствия в Layers: клиент получает данные и
   * состояние одним запросом при загрузке попапа, поэтому Enter открывает
   * меню действий без серверного обхода каталогов.
   */
  public async getListWithPresence(): Promise<LayerDatabaseItemType[]> {
    const databaseLayers: Layer[] = await this.getList();
    const active: Set<string> = new Set(
      (await this.layers.getList()).map((layer: Layer): string => layer.getDirname()),
    );

    return databaseLayers.map((layer: Layer): LayerDatabaseItemType => ({
      ...layer.toObject(),
      present: active.has(layer.getDirname()),
    }));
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
    const path: string = `${this.path}/${layer.getDirname()}`;
    await this.fs.cp(layer.getFolder(), path);

    if (!layer.active) {
      const item: Layer = new Layer(path, this.layers);
      await item.init();
      item.set('active', true);
      await item.save();
    }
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