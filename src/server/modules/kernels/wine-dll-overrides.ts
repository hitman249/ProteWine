import _ from 'lodash';
import {EnvType} from './environment';

export enum DllOverrides {
  NATIVE_BUILT_IN = 'n,b',
  BUILT_IN = 'b',
  NATIVE = 'n',
  BUILT_IN_NATIVE = 'b,n',
  DISABLE = '',
}

export type WineDllOverridesType = {[lib: string]: DllOverrides};

/**
 * Значения оверрайдов в формате реестра Wine. winecfg пишет полные имена
 * (`native,builtin`), а `WINEDLLOVERRIDES` допускает сокращения (`n,b`);
 * Wine понимает оба вида, поэтому в `registry.reg` пишем полные имена.
 */
const REGISTRY_VALUES: Record<DllOverrides, string> = {
  [DllOverrides.NATIVE_BUILT_IN]: 'native,builtin',
  [DllOverrides.BUILT_IN]: 'builtin',
  [DllOverrides.NATIVE]: 'native',
  [DllOverrides.BUILT_IN_NATIVE]: 'builtin,native',
  [DllOverrides.DISABLE]: '',
};

export default class WineDllOverrides {
  private readonly values: WineDllOverridesType = {};

  constructor(overrides?: string) {
    if (overrides) {
      overrides.split(';').forEach((chunk: string) => {
        const [lib, value]: string[] = chunk.split('=');
        this.values[lib] = value as DllOverrides;
      });
    }
  }

  public add(lib: string, override: DllOverrides): this {
    if (_.endsWith(lib, '.dll')) {
      const chunks: string[] = lib.split('');
      this.values[chunks.slice(0, chunks.length - 4).join('')] = override;
    } else {
      this.values[lib] = override;
    }

    return this;
  }

  /** Значение оверрайда для строки `"lib"="..."` в `registry.reg`. */
  public static toRegistryValue(override: DllOverrides): string {
    return REGISTRY_VALUES[override];
  }

  public async getEnv(): Promise<EnvType> {
    return {
      WINEDLLOVERRIDES: Object.keys(this.values).map((lib: string) => `${lib}=${this.values[lib]}`).join(';'),
    };
  }
}