import GitHubReleases from './github-releases';

/**
 * Proton RTSP — сборки SpookySkeletons. Репозиторий переименован из
 * `proton-ge-rtsp` в `proton-rtsp`; URL указывает на каноническое имя,
 * чтобы не зависеть от 301-редиректа GitHub.
 */
export default class ProtonRtsp extends GitHubReleases {
  protected name: string = 'Proton RTSP';

  protected readonly description: string = 'SpookySkeletons\' Proton fork for Steam Play compatibility.';

  protected readonly url: string = 'https://api.github.com/repos/SpookySkeletons/proton-rtsp/releases';
}
