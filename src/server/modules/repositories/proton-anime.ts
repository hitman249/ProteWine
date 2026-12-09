import GitHubReleases from './github-releases';

/**
 * Proton Anime — форк GE-Proton от MrLGamer для аниме-игр и их лаунчеров.
 * Кроме обычного `Anime-Proton<версия>.tar.gz` релиз содержит `-arm64`
 * архив; `findAssetArchive` отбрасывает arm64 и берёт обычный архив.
 */
export default class ProtonAnime extends GitHubReleases {
  protected name: string = 'Proton Anime';

  protected readonly description: string = 'GE-Proton fork for anime-themed gacha games and launchers.';

  protected readonly url: string = 'https://api.github.com/repos/MrLGamer/proton-anime/releases';
}
