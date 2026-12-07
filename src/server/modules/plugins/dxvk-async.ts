import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';

/**
 * Пункт Prefix → Plugins → DXVK: включает async-сборки DXVK. Собственных DLL
 * настройка не ставит — вариант выбирает `Dxvk` при установке (`SAO` для
 * Vulkan 1.2 и ниже, `GPLALL` для 1.3 и выше), поэтому `install()` пуст.
 * Смена значения переустанавливает плагины общим путём UI: `Plugins.install()`
 * запускает `Dxvk` заново, и он берёт другой репозиторий.
 */
export default class DxvkAsync extends AbstractPlugin {
  protected readonly code: string = 'plugins.dxvkAsync';
  protected readonly name: string = 'Enable Async';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Async pipeline compilation: DXVK-SAO on Vulkan 1.2 and older, DXVK-GPLALL on Vulkan 1.3 and newer';
  protected readonly template: ValueTemplate = ValueTemplate.BOOLEAN;

  public async init(): Promise<void> {
  }

  /** Установка async-сборки идёт внутри `Dxvk`, отдельного шага нет. */
  public async isRequired(): Promise<boolean> {
    return false;
  }

  public async install(): Promise<void> {
  }

  /** Prefix от настройки не зависит: пункт считается готовым всегда. */
  public async isInstalled(): Promise<boolean> {
    return true;
  }

  public async toObject(): Promise<PluginType> {
    return {
      code: this.code,
      name: this.name,
      type: this.type,
      description: this.description,
      value: this.settings.isDxvkAsync(),
      template: this.template,
    };
  }

  public async getEnv(): Promise<EnvType> {
    return;
  }

  public async setDllOverrides(): Promise<void> {
  }

  public async getRegistry(): Promise<string[]> {
    return [];
  }

  public async clear(): Promise<void> {
  }
}
