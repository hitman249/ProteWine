import GitHubReleases from './github-releases';

/**
 * WE Proton — сборки SHORiN-KiWATA на базе GE-Proton и DW-Proton с
 * исправлениями клиента WeGame. В релизе лежат основной архив
 * `<тег>.tar.xz`, архив исходников и контрольная сумма; `findAssetArchive`
 * выбирает самый крупный архив, то есть основной, а не `*-source.tar.xz`.
 */
export default class WeProton extends GitHubReleases {
  protected name: string = 'WE Proton';

  protected readonly description: string = 'Proton fork for running the WeGame client on Linux.';

  protected readonly url: string = 'https://api.github.com/repos/SHORiN-KiWATA/we-proton/releases';

  /**
   * Старые теги `we-proton-11.0-14-24` и новые `we-proton-ge11-14-33`
   * приводятся к общему префиксу `WE Proton `: иначе смешанные имена
   * ломают натуральную сортировку и старые сборки встают выше новых.
   */
  protected getItemName(item: any): string {
    return super.getItemName(item)
      .replace('we-proton-ge', 'WE Proton GE')
      .replace('we-proton-', 'WE Proton ');
  }
}
