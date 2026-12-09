import GitHubReleases from './github-releases';

/** Proton EM — сборки Etaash-mathamsetty. */
export default class ProtonEM extends GitHubReleases {
  protected name: string = 'Proton EM';

  protected readonly description: string = 'Development-oriented Proton fork by Etaash-mathamsetty.';

  protected readonly url: string = 'https://api.github.com/repos/Etaash-mathamsetty/Proton/releases';
}
