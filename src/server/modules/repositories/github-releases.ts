import _ from 'lodash';
import AbstractRepository from './abstract-repository';
import type {ItemType} from './index';
import Utils from '../../helpers/utils';

/**
 * Общая часть репозиториев, которые берут сборки из списка релизов GitHub:
 * из релиза выбирается один архивный ассет, а хэши, торренты и исходники
 * пропускаются. Релиз без подходящего ассета не попадает в Runner change.
 */
export default abstract class GitHubReleases extends AbstractRepository {
  /** API-адрес списка релизов выбранного репозитория. */
  protected abstract readonly url: string;
  protected data: ItemType[];

  public async init(): Promise<void> {

  }

  /** Ассет релиза, который показывается в Runner change. */
  protected getAsset(assets: any[] = []): any {
    return Utils.findAssetArchive(assets);
  }

  /** Подпись пункта; `''` означает, что релиз пропускается. */
  protected getItemName(item: any): string {
    return _.trim(String(item.name || item.tag_name).replace('Released', ''));
  }

  public async getList(): Promise<ItemType[]> {
    if (undefined !== this.data) {
      return this.data;
    }

    const data: any[] = await this.network.getJSON(this.url);

    const results: ItemType[] = [];

    for (const item of data) {
      const asset: any = this.getAsset(item.assets);
      const name: string = this.getItemName(item);

      if (!asset || !name) {
        continue;
      }

      results.push({
        name,
        type: 'file',
        url: asset.browser_download_url,
      });
    }

    this.data = this.sortItems(results);

    return this.data;
  }
}
