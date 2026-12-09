import GitHubReleases from './github-releases';

/** Bottles Devs — сборки команды Bottles; имя релиза показывается как есть. */
export default class BottlesDevs extends GitHubReleases {
  protected name: string = 'Bottles Devs';

  protected readonly description: string = 'Vaniglia Wine CI builds for Bottles.';

  protected readonly url: string = 'https://api.github.com/repos/bottlesdevs/wine/releases';

  protected getItemName(item: any): string {
    return String(item.name || item.tag_name);
  }
}
