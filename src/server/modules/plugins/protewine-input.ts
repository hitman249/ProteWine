import type {EnvType} from '../kernels/environment';
import AbstractPlugin, {PluginType, ValueTemplate} from './abstract-plugin';
import {SettingsCode} from './types';

/**
 * Настройка ремаппинга геймпадов в играх, а не Wine: при Disable ProteWine не
 * передаёт SDL-раскладки и не меняет WineBus-реестр, но управление геймпадом
 * в самом меню продолжает работать через evdev/RetroArch. Значение живёт в
 * `settings.json` как `protewineInput`, поэтому смена режима не перезапускает
 * установку плагинов.
 */
export default class ProtewineInput extends AbstractPlugin {
  protected readonly code: string = SettingsCode.PROTEWINE_INPUT;
  protected readonly name: string = 'ProteWine Input';
  protected readonly type: PluginType['type'] = 'settings';
  protected readonly description: string = 'Apply gamepad button remapping in games (menu control stays enabled)';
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
      value: this.settings.isProtewineInput(),
      template: this.template,
    };
  }

  /** Prefix не зависит от ремаппинга ввода: установка не запускается. */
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
