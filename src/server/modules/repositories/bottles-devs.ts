import GitHubReleases from './github-releases';
import type {ItemType} from './index';

/**
 * Bottles Devs — Wine CI сборки Bottles (Soda, McSoda, ProtoSoda, Vaniglia и
 * старые Caffe/Chardonnay). У релизов Soda, кроме x86_64-архива, есть более
 * крупный `*-symbols.tar.xz`; `findAssetArchive` отбрасывает такие ассеты.
 * Префиксы поколений разные, поэтому порядок релизов GitHub (новые первыми)
 * сохраняется, а не пересортировывается по имени.
 */
export default class BottlesDevs extends GitHubReleases {
  protected name: string = 'Bottles Devs';

  protected readonly description: string = 'Soda and Vaniglia Wine CI builds for Bottles.';

  protected readonly url: string = 'https://api.github.com/repos/bottlesdevs/wine/releases';

  protected getItemName(item: any): string {
    const name: string = String(item.name || item.tag_name);

    // У Soda в имени релиза есть кодовое слово после « - » («Windows Escape»).
    // В списке Runner change нужна чистая версия, совпадающая с версией
    // установленного раннера из `share/soda/build.json`.
    return name.replace(/\s+-\s+[^-]+$/, '').trim();
  }

  /** GitHub отдаёт релизы от новых к старым; при смешанных префиксах это важно. */
  protected sortItems(items: ItemType[]): ItemType[] {
    return items.slice();
  }
}
