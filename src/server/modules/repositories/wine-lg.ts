import _ from 'lodash';
import GitHubReleases from './github-releases';

/**
 * Wine LG — сборки Castro-Fidel. Репозиторий содержит и Wine, и Proton:
 * префикс имени (`WINE_LG`/`PROTON_LG`) превращается в подпись пункта,
 * остальные релизы пропускаются.
 */
export default class WineLG extends GitHubReleases {
  protected name: string = 'Wine LG';

  protected readonly description: string = 'Wine and Proton builds by Castro-Fidel for PortProton.';

  protected readonly url: string = 'https://api.github.com/repos/Castro-Fidel/wine_builds/releases';

  protected getItemName(item: any): string {
    const name: string = _.trim(String(item.name || item.tag_name));

    if (-1 === name.indexOf('WINE_LG') && -1 === name.indexOf('PROTON_LG')) {
      return '';
    }

    return name
      .replace('WINE_LG', 'Wine LG')
      .replace('PROTON_LG', 'Proton LG')
      .split('-').join('.').split('_').join(' ');
  }
}
