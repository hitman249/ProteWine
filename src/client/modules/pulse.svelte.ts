import {css_ease} from './easing.ts';

/**
 * Фаза пульсации фокуса (1.2 s), как у CSS keyframes в эталоне. GPUI не умеет
 * CSS-анимации, поэтому один таймер считает фазу, а стикеры читают её в
 * `$derived` — перерисовываются только элементы с активным свечением.
 */

const PERIOD_MS: number = 1200;
const FRAME_MS: number = 32;

/** Прогресс внутри периода в диапазоне 0..1. */
export const pulse = $state({value: 0});

/**
 * Сила свечения иконки в фокусе: 0% — нет свечения, 50% — пик, 100% — снова нет
 * (`item-focused` из эталона). Функция читает `pulse`, поэтому вызов в `$derived`
 * подписывает компонент на фазу.
 */
export function focus_glow(): number {
  const phase: number = pulse.value;

  return css_ease(phase <= 0.5 ? phase / 0.5 : (1 - phase) / 0.5);
}

/**
 * Альфа inset-подсветки пункта выпадающего списка: 0% — 0.8, 70% — 0.1,
 * 100% — 0.8, как `@keyframes item-focused` у `Select.svelte`.
 */
export function select_glow(): number {
  const phase: number = pulse.value;

  if (phase <= 0.7) {
    return 0.8 + (0.1 - 0.8) * css_ease(phase / 0.7);
  }

  return 0.1 + (0.8 - 0.1) * css_ease((phase - 0.7) / 0.3);
}

const timer: ReturnType<typeof setInterval> = setInterval((): void => {
  pulse.value = (Date.now() % PERIOD_MS) / PERIOD_MS;
}, FRAME_MS);

(timer as unknown as {unref?: () => void}).unref?.();
