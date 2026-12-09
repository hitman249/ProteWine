import AbstractRepository from './abstract-repository';
import _ from 'lodash';
import type {ItemType} from './index';
import type {CoreSteamBuild} from '../../../types/core';
// @ts-ignore
import VDF from 'simple-vdf';

/**
 * Proton-приложения Valve, которые Steam отдаёт анонимному CM-клиенту:
 * Proton Experimental и Proton 6.3. Остальные версии Proton помечены
 * `ownersonly` и требуют лицензию Steam-аккаунта.
 */
const APPS: number[] = [1493710, 1580130];

export default class Steam extends AbstractRepository {
  protected name: string = 'Steam';

  protected readonly description: string = 'Proton builds downloaded from Valve\'s Steam CDN.';

  protected readonly configPath: string = '/.steam/steam/config/config.vdf';
  protected data: ItemType[];

  public async init(): Promise<void> {

  }

  /**
   * Список сборок строится по appinfo Steam CM, а не по локальному каталогу
   * Steam Library: установка скачивает депо с серверов Valve, а не копирует
   * уже установленную папку.
   */
  private async getRemote(): Promise<ItemType[]> {
    const builds: CoreSteamBuild[] = await core.net.steamList(APPS);

    // Свежие ветки первыми; одинаковое время разбирает натуральная сортировка.
    builds.sort((left: CoreSteamBuild, right: CoreSteamBuild): number => {
      if (right.timeUpdated !== left.timeUpdated) {
        return right.timeUpdated - left.timeUpdated;
      }

      return core.sort.naturalCompare(right.name, left.name);
    });

    return builds.map((build: CoreSteamBuild): ItemType => ({
      name: build.name,
      type: 'file',
      url: `steam://${build.appId}/${build.branch}`,
    }));
  }

  private async getConfigPath(): Promise<string> {
    return `/home/${await this.system.getUserName()}${this.configPath}`;
  }

  private async getConfig(): Promise<any> {
    const path: string = await this.getConfigPath();

    if (!await this.fs.exists(path)) {
      return {};
    }

    return VDF.parse(await this.fs.fileGetContents(path));
  }

  private async getSteamLibraryPaths(): Promise<string[]> {
    const user: string = await this.system.getUserName();
    const paths: string[] = [
      `/home/${user}/SteamLibrary`,
      `/home/${user}/.local/Steam`,
      `/home/${user}/.steam/steam`,
    ];

    for (let i: number = 1; ; i++) {
      const path: string = _.get(await this.getConfig(), 'InstallConfigStore.Software.Valve.Steam.BaseInstallFolder_' + i, '');

      if (!path) {
        break;
      }

      paths.push(path);
    }

    const result: string[] = [];

    for await (const path of _.uniq(paths)) {
      if (await this.fs.exists(path)) {
        result.push(path);
      }
    }

    return result;
  }

  /** Резерв, если CM/CDN недоступны: локальные Proton'ы Steam Library. */
  private async getInstalled(): Promise<ItemType[]> {
    const paths: string[] = await this.getSteamLibraryPaths();

    if (paths.length === 0) {
      return [];
    }

    const results: ItemType[] = [];

    for await (const path of paths) {
      const protons: string[] = await this.fs.glob(`${path}/steamapps/common/*`);

      for await (const proton of protons) {
        if (await this.fs.exists(`${proton}/proton`)) {
          results.push({
            name: this.fs.basename(proton),
            type: 'file',
            path: proton,
          });
        }
      }
    }

    return this.sortItems(results);
  }

  public async getList(): Promise<ItemType[]> {
    if (undefined !== this.data) {
      return this.data;
    }

    try {
      const remote: ItemType[] = await this.getRemote();

      this.data = 0 < remote.length ? remote : await this.getInstalled();
    } catch (error: unknown) {
      console.error('[ProteWine] Steam catalog load failed:', error);
      this.data = await this.getInstalled();
    }

    return this.data;
  }
}
