import GitHubReleases from './github-releases';

/** Wine GE — сборки GloriousEggroll для обычного Wine. */
export default class WineGE extends GitHubReleases {
  protected name: string = 'Wine GE';

  protected readonly description: string = 'GloriousEggroll\'s Wine build for Lutris.';

  protected readonly url: string = 'https://api.github.com/repos/GloriousEggroll/wine-ge-custom/releases';
}
