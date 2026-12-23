import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import {DllOverrides} from '../kernels/wine-dll-overrides';

/**
 * Переключение режима GXVK для конкретной игры (`kernel.gxvk`, по умолчанию
 * включено). Включённое значение оставляет native-оверрайды Glide от
 * глобального плагина GXVK, выключенное принудительно задаёт `builtin`:
 * встроенной реализации Glide в Wine нет, поэтому native-DLL GXVK больше
 * не загружаются.
 */
export default class GxvkMode extends AbstractPlugin {
  protected readonly code: string = 'kernel.gxvk';
  protected readonly name: string = 'GXVK';
  protected readonly type: PluginType['type'] = 'config';
  protected readonly description: string = 'GXVK or Disable';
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
      value: Boolean(this.config) ? this.config.isGxvk() : undefined,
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
    this.wineDllOverrides
      .add('glide', DllOverrides.BUILT_IN)
      .add('glide2x', DllOverrides.BUILT_IN)
      .add('glide3x', DllOverrides.BUILT_IN);
  }

  public async getRegistry(): Promise<string[]> {
    return [];
  }

  public async isInstalled(): Promise<boolean> {
    return Boolean(this.config) && !this.config.isGxvk();
  }

  public async clear(): Promise<void> {
  }
}
