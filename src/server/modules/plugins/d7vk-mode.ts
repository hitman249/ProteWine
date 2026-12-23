import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import {DllOverrides} from '../kernels/wine-dll-overrides';

/**
 * Переключение режима D7VK для конкретной игры (`kernel.d7vk`, по умолчанию
 * включено). Включённое значение оставляет native-оверрайд `ddraw` от
 * глобального плагина D7VK, выключенное принудительно возвращает ddraw Wine
 * (`builtin`) и перебивает этот оверрайд в `WINEDLLOVERRIDES`.
 */
export default class D7vkMode extends AbstractPlugin {
  protected readonly code: string = 'kernel.d7vk';
  protected readonly name: string = 'D7VK';
  protected readonly type: PluginType['type'] = 'config';
  protected readonly description: string = 'D7VK or Wine';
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
      value: Boolean(this.config) ? this.config.isD7vk() : undefined,
      template: this.template,
    };
  }

  public async isRequired(): Promise<boolean> {
    return false;
  }

  public async getEnv(): Promise<EnvType> {
    return;
  }

  public async setDllOverrides(): Promise<void> {
    this.wineDllOverrides.add('ddraw', DllOverrides.BUILT_IN);
  }

  public async getRegistry(): Promise<string[]> {
    return [];
  }

  public async isInstalled(): Promise<boolean> {
    return Boolean(this.config) && !this.config.isD7vk();
  }

  public async clear(): Promise<void> {
  }
}
