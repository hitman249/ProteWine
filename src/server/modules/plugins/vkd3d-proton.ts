import GitHubDllPlugin from './github-dll-plugin';
import type {PluginType} from './abstract-plugin';
import {DllOverrides} from '../kernels/wine-dll-overrides';
import type {EnvType} from '../kernels/environment';

/**
 * VKD3D Proton ставится напрямую из GitHub-релиза репозитория
 * `HansKristian-Work/vkd3d-proton`, без winetricks.
 *
 * Релизный архив (`vkd3d-proton-<версия>.tar.zst`) содержит `x64/` и `x86/`
 * с `d3d12.dll` и `d3d12core.dll`, а также `setup_vkd3d_proton.sh`. Скрипт
 * копирует DLL по разрядности и регистрирует native-override для обеих
 * библиотек в `HKEY_CURRENT_USER\Software\Wine\DllOverrides`:
 *
 *     "d3d12"="native"
 *     "d3d12core"="native"
 *
 * Установка повторяет эту схему: `x64/` → system32, `x86/` → syswow64
 * (в 32-битном prefix — system32), а `getRegistry()` отдаёт те же строки
 * для общего `registry.reg`. `WINEDLLOVERRIDES` для запуска игры тоже
 * получает `d3d12=n` и `d3d12core=n`.
 */
export default class Vkd3dProton extends GitHubDllPlugin {
  protected readonly code: string = 'plugins.vkd3dProton';
  protected readonly name: string = 'VKD3D Proton';
  protected readonly type: PluginType['type'] = 'plugin';
  protected readonly description: string = 'Vulkan-based implementation of D3D12';
  protected readonly repository: string = 'HansKristian-Work/vkd3d-proton';
  protected readonly cacheDirName: string = 'vkd3d-proton';
  /**
   * Обе библиотеки обязательны: `d3d12.dll` — точка входа, `d3d12core.dll` —
   * реализация. Скрипт релиза ставит native для обеих.
   */
  protected readonly libraries: string[] = ['d3d12', 'd3d12core'];

  protected isEnabled(): boolean {
    return this.settings.isVkd3dProton();
  }

  public async getEnv(): Promise<EnvType> {
    return {
      VKD3D_SHADER_CACHE_PATH: await this.kernels.getKernel().getCacheDir(),
      VKD3D_LOG_FILE: `${await this.kernels.getKernel().getLogsDir()}/vkd3d.log`,
    };
  }

  /**
   * Скрипт релиза ставит ровно `native`, без builtin-фолбэка: при отсутствии
   * DLL игра должна получить ошибку, а не тихо уйти на встроенную заглушку.
   */
  public async setDllOverrides(): Promise<void> {
    for (const library of this.libraries) {
      this.wineDllOverrides.add(library, DllOverrides.NATIVE);
    }
  }

  /**
   * Регистрация библиотек, как в `setup_vkd3d_proton.sh`. Строки пишутся в
   * общий `registry.reg` и применяются `regedit /S` после установки плагинов.
   * Только для установленного плагина: иначе реестр получил бы override на
   * DLL, которых нет в prefix.
   */
  public async getRegistry(): Promise<string[]> {
    if (!await this.isInstalled()) {
      return [];
    }

    return [
      '\n[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\n',
      '"d3d12"="native"',
      '"d3d12core"="native"',
    ];
  }
}
