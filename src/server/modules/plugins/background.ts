import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import {SettingsCode} from './types';

/**
 * Настройка окна, а не Wine: вариант процедурного фона. Хост получает имя
 * шейдера из `toConfig()` при старте, а UI применяет выбор сразу во время
 * пролистывания списка и сохраняет его в settings.json по Enter.
 */
export default class Background extends AbstractPlugin {
  protected readonly code: string = SettingsCode.BACKGROUND;
  protected readonly name: string = 'Background';
  protected readonly type: PluginType['type'] = 'settings';
  protected readonly description: string = 'Window background shader';
  protected readonly template: ValueTemplate = ValueTemplate.BACKGROUND;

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
      value: this.settings.getBackground(),
      template: this.template,
    };
  }

  /** Prefix не зависит от фона: установка не запускается при смене настройки. */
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
