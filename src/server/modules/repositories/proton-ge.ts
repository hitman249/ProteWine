import GitHubReleases from './github-releases';

/**
 * Proton GE — сборки GloriousEggroll. Каждый релиз несёт один архив
 * `GE-Proton<версия>.tar.gz`; служебное слово «Released» в списке убирается.
 */
export default class ProtonGE extends GitHubReleases {
  protected name: string = 'Proton GE';

  protected readonly url: string = 'https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases';
}
