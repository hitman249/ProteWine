import GitHubReleases from './github-releases';

/** Proton GE RTSP — сборки SpookySkeletons. */
export default class ProtonGeRtsp extends GitHubReleases {
  protected name: string = 'Proton GE RTSP';

  protected readonly url: string = 'https://api.github.com/repos/SpookySkeletons/proton-ge-rtsp/releases';
}
