import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import {SettingsCode} from './types';

/**
 * Настройка слоёв, а не Wine: включает автоматическое создание слоя вокруг
 * каждого запуска Windows-программы. Значение живёт в `settings.json`, prefix
 * от него не зависит, поэтому смена режима не перезапускает установку плагинов.
 */
export default class AutoLayers extends AbstractPlugin {
  protected readonly code: string = SettingsCode.AUTO_LAYERS;
  protected readonly name: string = 'Auto Layers';
  protected readonly type: PluginType['type'] = 'settings';
  protected readonly description: string = 'Automatic creation of layers';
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
      value: this.settings.isAutoLayers(),
      template: this.template,
    };
  }

  /** Prefix не зависит от режима автослоёв: установка не запускается. */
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
