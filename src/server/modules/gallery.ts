import {AbstractModule} from './abstract-module';
import type Network from './network';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import Utils from '../helpers/utils';
import Resizer from '../helpers/resizer';
import type {CoreFetchResponse} from '../../types/core';

export type ImageType = {
  url: string,
  thumb: string,
  type: 'url' | 'file',
  /**
   * Натуральные пиксели картинки. Эталонный UI показывает `<img>` без
   * растягивания: `max-width`/`max-height` только ужимают картинку, поэтому
   * маленькая иконка 32×32 остаётся маленькой, а 512×512 упирается в высоту
   * блока. Без этих полей размер иконки нельзя повторить.
   */
  width?: number,
  height?: number,
};

type SgdbGame = {id: number, name: string};
type SgdbImage = {url: string, thumb: string, width?: number, height?: number};

/**
 * SteamGridDB у части иконок отдаёт `width: 0, height: 0`: размер зашит в путь
 * (`/32/512x512.png`) вместо полей ответа. Достаём его из `thumb`, иначе UI
 * получил бы неверный натуральный размер.
 */
function image_size(item: SgdbImage): {width: number, height: number} {
  const width: number = Number(item.width) || 0;
  const height: number = Number(item.height) || 0;

  if (width > 0 && height > 0) {
    return {width, height};
  }

  const match: RegExpMatchArray | null = /(\d+)x(\d+)/.exec(String(item.thumb));

  if (match) {
    return {width: Number(match[1]), height: Number(match[2])};
  }

  return {width: 0, height: 0};
}

const API: string = 'https://www.steamgriddb.com/api/v2';
const TOKEN: string = '42fb1a67abd4984a86355fc10e7c7402';

/**
 * SteamGridDB без npm-обёртки и axios: запросы идут через core.net.fetch.
 * Обёртка тянула Node-транспорт, который в QuickJS не существует.
 */
export default class Gallery extends AbstractModule {
  private network: Network;
  private fs: FileSystem;
  private appFolders: AppFolders;

  constructor(appFolders: AppFolders, fs: FileSystem, network: Network) {
    super();
    this.network = network;
    this.fs = fs;
    this.appFolders = appFolders;
  }

  public async init(): Promise<any> {
  }

  private async request<T>(path: string): Promise<T[]> {
    const headers: {[key: string]: string} = {
      'Authorization': `Bearer ${TOKEN}`,
      'Accept': 'application/json',
    };
    // Через Network, а не напрямую core.net.fetch: Network ждёт готовности
    // прокси и повторяет запрос, если SteamGridDB заблокирован провайдером.
    const response: CoreFetchResponse = await this.network.fetch(`${API}${path}`, headers);

    if (response.status < 200 || response.status >= 300) {
      return [];
    }

    const payload: {data?: T[]} = JSON.parse(response.body);
    return payload.data || [];
  }

  private async gameId(name: string): Promise<number | undefined> {
    const games: SgdbGame[] = await this.request<SgdbGame>(`/search/autocomplete/${encodeURIComponent(name)}`);
    return games[0]?.id;
  }

  public async findPortraits(name: string): Promise<ImageType[]> {
    const id: number | undefined = await this.gameId(name);

    if (undefined === id) {
      return [];
    }

    const grids: SgdbImage[] = await this.request<SgdbImage>(`/grids/game/${id}`);
    return grids.map((item: SgdbImage): ImageType => ({
      url: String(item.url),
      thumb: String(item.thumb),
      type: 'url',
      ...image_size(item),
    }));
  }

  public async findIcons(name: string): Promise<ImageType[]> {
    const id: number | undefined = await this.gameId(name);

    if (undefined === id) {
      return [];
    }

    const icons: SgdbImage[] = await this.request<SgdbImage>(`/icons/game/${id}`);
    return icons.map((item: SgdbImage): ImageType => ({
      url: String(item.url),
      thumb: String(item.thumb),
      type: 'url',
      ...image_size(item),
    }));
  }

  /** Кэш принимается, только если файл декодируется: битая картинка не должна
   *  попасть в игру (см. `Resizer.isValid()`). */
  private async isImage(path: string): Promise<boolean> {
    return await Resizer.create(this.fs, path, path).isValid();
  }

  public async getLocalPathByUrl(url: string): Promise<string> {
    const cacheImages: string = `${await this.appFolders.getCacheDir()}/images`;

    if (!await this.fs.exists(cacheImages)) {
      await this.fs.mkdir(cacheImages);
    }

    const filename: string = `${Utils.md5(url)}.${this.fs.extension(url)}`;
    const path: string = `${cacheImages}/${filename}`;

    if (await this.fs.exists(path)) {
      if (await this.isImage(path)) {
        return path;
      }

      // Оборванная докачка или подменённый файл не должны считаться готовыми.
      await this.fs.rm(path);
    }

    /** Скачиваем во временный файл: неудачная докачка не оставит в кэше
     *  недокачанные байты под именем готовой картинки. */
    const temp: string = `${path}.part`;

    try {
      await this.network.download(url, temp);
    } catch (error: unknown) {
      await this.fs.rm(temp);
      console.error('[ProteWine] gallery image download failed:', Utils.formatError(error));
      return '';
    }

    if (!await this.isImage(temp)) {
      await this.fs.rm(temp);
      console.error('[ProteWine] gallery image is not decodable:', url);
      return '';
    }

    try {
      await this.fs.mv(temp, path);
    } catch (error: unknown) {
      // Переименование может упасть на переполненном диске или правах:
      // временный файл не должен оставаться под видом готового.
      await this.fs.rm(temp);
      console.error('[ProteWine] gallery image move failed:', Utils.formatError(error));
      return '';
    }

    return path;
  }
}
