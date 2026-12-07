import AbstractRepository from './abstract-repository';
import _ from 'lodash';
import type {ItemType} from './index';
import Utils from '../../helpers/utils';

export default class BottlesDevs extends AbstractRepository {
  protected name: string = 'Bottles Devs';

  protected readonly url: string = 'https://api.github.com/repos/bottlesdevs/wine/releases';
  protected data: ItemType[];

  public async init(): Promise<void> {

  }

  public async getList(): Promise<ItemType[]> {
    if (undefined !== this.data) {
      return this.data;
    }

    const data: any[] = await this.network.getJSON(this.url);

    let results: ItemType[] = [];

    for (const item of data) {
      const asset: any = Utils.findAssetArchive(item.assets);

      if (!asset) {
        continue;
      }

      results.push({
        name: String(item.name || item.tag_name),
        type: 'file',
        url: asset.browser_download_url,
      });
    }

    this.data = this.sortItems(results);

    return this.data;
  }
}