import AbstractRepository from './abstract-repository';
import type {ItemType} from './index';

/** Разделы зеркала StartWine и каталоги на его сервере. */
const SECTIONS: {name: string, path: string}[] = [
  {name: 'Proton GE', path: 'proton-ge-custom'},
  {name: 'Proton EM', path: 'proton-em'},
  {name: 'Wine Staging', path: 'wine-staging'},
  {name: 'Steam Proton', path: 'wine-steam-proton'},
];

const ARCHIVE: RegExp = /\.(tar\.gz|tar\.xz|tgz|zip)$/i;
const X86: RegExp = /(^|[-_.])x86([-_.]|$)|i[3-6]86/i;
const AMD64_SUFFIX: string = '-amd64';

export default class StartWine extends AbstractRepository {
  protected name: string = 'StartWine';

  protected readonly description: string = 'StartWine mirror of Proton GE/EM, Wine Staging and Steam Proton.';

  protected readonly base: string = 'https://startwine-launcher.ru/StartWine-data';
  protected data: ItemType[];

  public async init(): Promise<void> {

  }

  /**
   * Имя файла — это только сборка: расширение архива и суффикс архитектуры
   * не помогают выбрать версию, поэтому в UI они не показываются.
   */
  private getDisplayName(filename: string): string {
    let name: string = filename.replace(ARCHIVE, '');

    if (name.endsWith(AMD64_SUFFIX)) {
      name = name.slice(0, -AMD64_SUFFIX.length);
    }

    return name;
  }

  /** На x86_64 зеркало может содержать и 32-битные сборки Wine. */
  private isCompatible(filename: string): boolean {
    if ('amd64' !== core.os.getArch()) {
      return true;
    }

    return !X86.test(filename.replace(ARCHIVE, ''));
  }

  private async getSection(path: string): Promise<ItemType[]> {
    const url: string = `${this.base}/${path}/`;
    const html: string = await this.network.get(url);
    const results: ItemType[] = [];
    const links: RegExp = /<a\s+href="([^"]+)"[^>]*>([^<]+)<\/a>/gi;
    let match: RegExpExecArray | null;

    while (null !== (match = links.exec(html))) {
      const href: string = match[1];

      if ('../' === href || href.startsWith('?') || href.endsWith('/')) {
        continue;
      }

      if (!ARCHIVE.test(href) || !this.isCompatible(href)) {
        continue;
      }

      results.push({
        name: this.getDisplayName(href),
        type: 'file',
        url: `${url}${href}`,
      });
    }

    return this.sortItems(results);
  }

  public async getList(): Promise<ItemType[]> {
    if (undefined !== this.data) {
      return this.data;
    }

    const sections: {name: string, items: ItemType[]}[] = await Promise.all(
      SECTIONS.map(async (section: {name: string, path: string}): Promise<{name: string, items: ItemType[]}> => ({
        name: section.name,
        items: await this.getSection(section.path),
      })),
    );
    const results: ItemType[] = [];

    for (const section of sections) {
      if (0 === section.items.length) {
        continue;
      }

      results.push({
        name: section.name,
        type: 'dir',
        items: section.items,
      });
    }

    this.data = results;

    return this.data;
  }
}
