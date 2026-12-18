import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import {SettingsCode} from './types';

/**
 * Настройка интерфейса, а не Wine: включает короткие звуки на Enter/OK и при
 * перемещении по пунктам меню. Значение живёт в `settings.json` как
 * `menuSounds`, prefix от него не зависит, поэтому смена режима не
 * перезапускает установку плагинов.
 */
export default class MenuSounds extends AbstractPlugin {
  protected readonly code: string = SettingsCode.MENU_SOUNDS;
  protected readonly name: string = 'Menu sounds';
  protected readonly type: PluginType['type'] = 'settings';
  protected readonly description: string = 'Sound effects when navigating the menu';
  protected readonly template: ValueTemplate = ValueTemplate.BOOLEAN;

  public async init(): Promise<void> {
  }

  public async install(): Promise<void> {
  }

  public async toObject(): Promise<PluginType> {
    return {
      code: this.code,
      name: this.name,
      type: this.type,
      description: this.description,
      value: this.settings.isMenuSounds(),
      template: this.template,
    };
  }

  /** Prefix не зависит от звуков меню: установка не запускается. */
  public async isRequired(): Promise<boolean> {
    return false;
  }

  public async getEnv(): Promise<EnvType> {
    return;
  }

  public async setDllOverrides(): Promise<void> {
  }

  public async getRegistry(): Promise<string[]> {
    return [];
  }

  public async isInstalled(): Promise<boolean> {
    return true;
  }

  public async clear(): Promise<void> {
  }
}
