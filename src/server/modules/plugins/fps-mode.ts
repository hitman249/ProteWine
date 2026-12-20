import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';

/**
 * Режим FPS-мониторинга конкретной игры: Vulkan или OpenGL. Значение живёт в
 * конфиге игры (`kernel.fpsMode`), поэтому разные игры могут использовать
 * разные API одного и того же оверлея MangoHud.
 */
export default class FpsMode extends AbstractPlugin {
  protected readonly code: string = 'kernel.fpsMode';
  protected readonly name: string = 'FPS Mode';
  protected readonly type: PluginType['type'] = 'config';
  protected readonly description: string = 'Graphics API used for the FPS monitoring overlay';
  protected readonly template: ValueTemplate = ValueTemplate.FPS_MODE;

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
      value: Boolean(this.config) ? this.config.getFpsMode() : undefined,
      template: this.template,
    };
  }

  public async isRequired(): Promise<boolean> {
    return false;
  }

  public async getEnv(): Promise<EnvType> {
    // Окружение MangoHud собирает `MangoHud.getGameEnv()` при запуске
    // `Play & FPS`; этот пункт хранит только выбранный режим игры.
    return;
  }

  public async setDllOverrides(): Promise<void> {
  }

  public async getRegistry(): Promise<string[]> {
    return [];
  }

  public async isInstalled(): Promise<boolean> {
    return Boolean(this.config);
  }

  public async clear(): Promise<void> {
  }
}
