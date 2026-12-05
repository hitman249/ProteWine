import type {SystemInfoType} from '../../server/modules/system-info';
import {client} from './runtime.ts';

/**
 * Состояние карточки `Settings → Info`. Модуль `.svelte.ts` переживает hot
 * reload компонентов, поэтому включение и последний снимок не теряются при
 * пересборке UI.
 *
 * `generation` обрывает устаревший ответ: при смене раннера или повторном
 * включении старый запрос не должен вернуть снимок с прежней версией Wine.
 */
export type SystemInfoState = {
  enabled: boolean,
  data: SystemInfoType | undefined,
  loading: boolean,
};

export const system_info: SystemInfoState = $state({
  enabled: false,
  data: undefined,
  loading: false,
});

let generation: number = 0;
/**
 * Последняя попытка завершилась ошибкой. Без этого флага `$effect`
 * перезапускал запрос сразу после `loading = false`: при постоянном отказе
 * сервера получался бесконечный цикл запросов.
 */
let failed: boolean = false;

export function set_info_enabled(enabled: boolean): void {
  if (system_info.enabled === enabled) {
    return;
  }

  system_info.enabled = enabled;

  if (enabled) {
    // Между выключением и повторным включением мог смениться раннер:
    // снимок собирается заново, а старый остаётся на экране до ответа.
    invalidate_system_info();
  }
}

/**
 * Пересобирает снимок без очистки: карточка остаётся видимой, пока новый
 * запрос не вернёт актуальные значения. Вызывается после установки нового
 * раннера (`Menu.updateWineVersion()`) и при повторном включении.
 */
export function invalidate_system_info(): void {
  if (!system_info.enabled) {
    return;
  }

  generation += 1;
  failed = false;
  system_info.loading = false;
  void load_system_info(true);
}

export async function load_system_info(force: boolean = false): Promise<void> {
  if (!system_info.enabled || system_info.loading) {
    return;
  }

  if (system_info.data && !force) {
    return;
  }

  if (failed && !force) {
    return;
  }

  const current: number = ++generation;
  system_info.loading = true;

  try {
    const data: SystemInfoType = await client.getApi().getSystemInfo().get();

    if (current === generation) {
      system_info.data = data;
      failed = false;
    }
  } catch (error: unknown) {
    if (current === generation) {
      failed = true;
    }

    console.error('[ProteWine] system info failed:', error);
  } finally {
    if (current === generation) {
      system_info.loading = false;
    }
  }
}
