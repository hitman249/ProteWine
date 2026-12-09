import GitHubReleases from './github-releases';

/** Proton CachyOS — сборки CachyOS; релизы без архивного ассета пропускаются. */
export default class ProtonCachyOS extends GitHubReleases {
  protected name: string = 'Proton CachyOS';

  protected readonly description: string = 'Experimental Proton builds with extra tools from CachyOS.';

  protected readonly url: string = 'https://api.github.com/repos/CachyOS/proton-cachyos/releases';
}
