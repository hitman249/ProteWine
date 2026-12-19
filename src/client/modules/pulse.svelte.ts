import {css_ease} from './easing.ts';

/**
 * Фаза пульсации фокуса (1.2 s), как у CSS keyframes в эталоне. Раньше здесь
 * шёл 32-мс `setInterval` в `$state`, но каждое обновление Svelte пересобирало
 * всё retained-tree GPUI (~31 кадр/с) даже без движения интерфейса.
 *
 * Крупные ореолы (SVG-иконки и постеры галереи) теперь пульсируют нативно в
 * GPU-рендерере тем же CSS-ease профилем, пока аппаратный фон представляет
 * уже собранную сцену. Для текста и градиента списка выбора, которые нельзя
 * пометить GPU-примитивом без изменения вёрстки, берётся средняя неподвижная
 * фаза: свечение остаётся заметным, но кадры из-за него не форсируются.
 */

const STATIC_FOCUS_GLOW: number = 0.55;
const STATIC_SELECT_GLOW: number = 0.45;

/** Сила свечения иконки в фокусе (0..1): середина keyframes 0→1→0. */
export function focus_glow(): number {
  return STATIC_FOCUS_GLOW;
}

/** Альфа inset-подсветки выпадающего списка: середина 0.8→0.1→0.8. */
export function select_glow(): number {
  return STATIC_SELECT_GLOW;
}
