import GitHubDllPlugin from './github-dll-plugin';
import type {PluginType} from './abstract-plugin';

export default class D7vk extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.d7vk';
  protected readonly name: string = 'D7VK';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Vulkan-based implementation of D3D7, D3D6, D3D5 and D3D3';
  protected readonly repository: string = 'WinterSnowfall/d7vk';
  protected readonly cacheDirName: string = 'd7vk';
  /**
   * D7VK поставляет один `ddraw.dll`: интерфейсы D3D7 и более ранних версий
   * доступны через него, отдельных `d3d7.dll` и т. п. в релизе нет.
   * Override — `native,builtin` (README требует «explicitly in that order»),
   * одно значение для `WINEDLLOVERRIDES` и `DllOverrides` в реестре.
   */
  protected readonly libraries: string[] = ['ddraw'];

  protected isEnabled(): boolean {
    return this.settings.isD7vk();
  }
}
