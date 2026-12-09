import GitHubReleases from './github-releases';

/** Расширения архивных ассетов Wineland. */
const ARCHIVE_EXTENSIONS: string[] = ['.tar.gz', '.tar.xz', '.tgz', '.zip'];

/**
 * Сборки Wineland для профилей CPU и без WoW64 — это варианты под конкретную
 * машину, а не основной раннер: на первом месте всегда стоит обычный
 * `-x86_64` архив. Поэтому из релиза берётся первый подходящий архив, а не
 * самый крупный ассет: после AVX2-профилей и `wow64` обычный архив может
 * оказаться меньше.
 */
const EXCLUDED_BUILD_MARKERS: string[] = [
  'x86_64_v2',
  'x86_64_v3',
  'x86_64_v4',
  'x86_64_v5',
  'wow64',
  'arm64',
  'aarch64',
];

/**
 * Wineland Proton — сборки nanomatters с GitHub. Кроме обычного
 * `proton-wineland-<версия>-x86_64.tar.xz` релиз содержит профили `-x86_64_v3`
 * и `-x86_64_wow64`, которые по умолчанию не устанавливаются.
 */
export default class ProtonWineland extends GitHubReleases {
  protected name: string = 'Wineland Proton';

  protected readonly description: string = 'Wayland-focused Proton (Salkim) by nanomatters.';

  protected readonly url: string = 'https://api.github.com/repos/nanomatters/proton-salkim/releases';

  protected getAsset(assets: any[] = []): any {
    return assets.find((asset: any): boolean => {
      const name: string = String(asset?.name ?? '').toLowerCase();

      if (!ARCHIVE_EXTENSIONS.some((extension: string): boolean => name.endsWith(extension))) {
        return false;
      }

      return !EXCLUDED_BUILD_MARKERS.some((marker: string): boolean => name.includes(marker));
    });
  }
}
