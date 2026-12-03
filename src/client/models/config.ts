import type {ConfigType} from '../../server/modules/games/config';
import type {MenuItemType} from '../modules/menu';

export default class Config {
  private readonly config: ConfigType;

  constructor(config: ConfigType) {
    this.config = config;
  }

  public get id(): string {
    return String(this.config.createAt);
  }

  public get title(): string {
    return this.config.game.name;
  }

  public get time(): string {
    return this.config.game.timeFormatted || 'n/a';
  }

  public get path(): string {
    return this.config.game.path;
  }

  public get size(): string {
    return this.config.sizeFormatted || 'n/a';
  }

  public get menuIcons(): string[] {
    return this.config.menuIcons || [];
  }

  public get desktopIcons(): string[] {
    return this.config.desktopIcons || [];
  }

  public get steamIcons(): boolean {
    return this.config.steamIcons || false;
  }

  public get poster(): string {
    return this.config.poster;
  }

  public get icon(): string {
    return this.config.icon;
  }

  public get arguments(): string {
    return this.config.game.arguments;
  }

  public toObject(): MenuItemType {
    return {
      id: this.id,
      title: this.title,
      poster: this.poster || this.icon,
      icon: this.icon,
      item: this,
    };
  }
}
