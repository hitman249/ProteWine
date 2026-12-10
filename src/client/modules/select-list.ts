import {ANIMATION_SCALE} from './animation-scale.ts';

/** Длительность motion панели выбора (0.2 s в эталоне, масштабируется отладочно). */
export const SELECT_LIST_DURATION_SECONDS: number = 0.2 * ANIMATION_SCALE;

/**
 * Таймер размонтирования панели выбора после закрытия.
 *
 * Панель выезжает/уезжает за `SELECT_LIST_DURATION_SECONDS`. Узел нельзя снимать
 * раньше конца motion: если его открыть заново в процессе закрытия,
 * `MotionState` обязан стартовать с текущего видимого места и поехать обратно,
 * а размонтирование обрывает анимацию. Запас в 50 ms покрывает последний кадр.
 */
const CLEANUP_DELAY: number = SELECT_LIST_DURATION_SECONDS * 1000 + 50;

export type SelectListCleanup = {
  timer: ReturnType<typeof setTimeout> | undefined,
};

export function cancel_select_list_cleanup(cleanup: SelectListCleanup): void {
  if (undefined !== cleanup.timer) {
    clearTimeout(cleanup.timer);
    cleanup.timer = undefined;
  }
}

/**
 * Ставит очистку списка после закрытия. `is_open` читается в момент срабатывания:
 * панель могли открыть заново, тогда снимать данные нельзя. `remove` очищает
 * пункты, `later` выполняет действие, зависящее от завершённого закрытия
 * (например, возврат из попапа игры).
 */
export function schedule_select_list_cleanup(
  cleanup: SelectListCleanup,
  is_open: () => boolean,
  remove: () => void,
  later?: () => void,
): void {
  cancel_select_list_cleanup(cleanup);

  cleanup.timer = setTimeout((): void => {
    cleanup.timer = undefined;

    if (is_open()) {
      return;
    }

    remove();
    later?.();
  }, CLEANUP_DELAY);
}
