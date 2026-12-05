import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import {SettingsCode} from './types';

/**
 * Настройка окна, а не Wine: показывает карточку с информацией о системе в
 * правом верхнем углу. Как и Background, prefix от неё не зависит, поэтому
 * `isRequired()` всегда false и смена значения не перезапускает установку
 * плагинов.
 */
export default class Info extends AbstractPlugin {
  protected readonly code: string = SettingsCode.INFO;
  protected readonly name: string = 'Info';
  protected readonly type: PluginType['type'] = 'settings';
  protected readonly description: string = 'Show CPU, GPU, memory and runner information in the top right corner';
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
      value: this.settings.isInfo(),
      template: this.template,
    };
  }

  /** prefix не зависит от карточки информации: установка не запускается. */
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
