import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import {DllOverrides} from '../kernels/wine-dll-overrides';

/**
 * Per-game переключатель NVAPI: при выключенном значении `n,...`/`disable`
 * запрещает загрузку `nvapi`, `nvapi64`, `nvofapi64` и `nvcuda` в этой игре.
 * Глобальная установка DXVK-NVAPI живёт в отдельном плагине `plugins.nvapi`;
 * этот config остаётся для совместимости с существующими профилями игр.
 */
export default class NvapiMode extends AbstractPlugin {
  protected readonly code: string = 'kernel.nvapi';
  protected readonly name: string = 'NVAPI';
  protected readonly type: PluginType['type'] = 'config';
  protected readonly description: string = 'NVAPI support for this game';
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
      value: Boolean(this.config) ? this.config.isNvapi() : undefined,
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
      .add('nvapi', DllOverrides.DISABLE)
      .add('nvapi64', DllOverrides.DISABLE)
      .add('nvofapi64', DllOverrides.DISABLE)
      .add('nvcuda', DllOverrides.DISABLE)
      .add('nvcuda64', DllOverrides.DISABLE);
  }

  public async getRegistry(): Promise<string[]> {
    return [];
  }

  public async isInstalled(): Promise<boolean> {
    return Boolean(this.config) && !this.config.isNvapi();
  }

  public async clear(): Promise<void> {
  }
}
