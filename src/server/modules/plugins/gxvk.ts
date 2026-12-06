import GitHubDllPlugin from './github-dll-plugin';
import type {PluginType} from './abstract-plugin';

export default class Gxvk extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.gxvk';
  protected readonly name: string = 'GXVK';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Vulkan-based implementation of 3Dfx Glide';
  protected readonly repository: string = 'CkNoSFeRaTU/gxvk';
  protected readonly cacheDirName: string = 'gxvk';
  /** Релиз GXVK содержит три варианта Glide API: glide, glide2x и glide3x. */
  protected readonly libraries: string[] = ['glide', 'glide2x', 'glide3x'];

  protected isEnabled(): boolean {
    return this.settings.isGxvk();
  }
}
