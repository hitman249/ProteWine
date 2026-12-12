import GitHubDllPlugin from './github-dll-plugin';
import type {PluginType} from './abstract-plugin';

export default class Gxvk extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.gxvk';
  protected readonly name: string = 'GXVK';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Vulkan-based implementation of 3Dfx Glide';
  protected readonly repository: string = 'CkNoSFeRaTU/gxvk';
  protected readonly cacheDirName: string = 'gxvk';
  /**
   * Релиз GXVK содержит три варианта Glide API: glide, glide2x и glide3x.
   *
   * Upstream README: Wine не реализует Glide, поэтому DLL-оверрайд формально
   * не нужен. ProteWine регистрирует `native,builtin` для трёх библиотек —
   * тем же значением, что уходит в `WINEDLLOVERRIDES`. Native DLL из
   * system32/syswow64 загружается первым, builtin-заглушки у Wine нет,
   * поэтому результат совпадает с загрузкой по умолчанию.
   */
  protected readonly libraries: string[] = ['glide', 'glide2x', 'glide3x'];

  protected isEnabled(): boolean {
    return this.settings.isGxvk();
  }
}
