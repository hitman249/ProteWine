import GitHubReleases from './github-releases';

/**
 * DW Proton — сборки Dawn Winery с GitHub-зеркала. Релиз содержит один архив
 * `dwproton-<версия>-x86_64.tar.xz`; остальные ассеты — контрольная сумма и
 * торрент того же архива.
 */
export default class DwProton extends GitHubReleases {
  protected name: string = 'DW Proton';

  protected readonly description: string = 'Dawn Winery dwproton builds, mirrored from dawn.wine.';

  protected readonly url: string = 'https://api.github.com/repos/dawn-winery/dwproton-mirror/releases';
}
