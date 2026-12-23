import {on_animation_frame} from 'gpuix-svelte';
import {ANIMATION_SCALE} from './animation-scale.ts';
import {css_ease} from './easing.ts';

/**
 * Фазы раскрытия вложенных списков меню. В эталоне это CSS-transition:
 * `.horizontal-list`/`.vertical-lists` сдвигаются на 160 px за 0.3 s,
 * неактивные пункты горизонтального меню гаснут за 0.3 s, колонка и зона
 * списка выбора ужимаются за 0.2 s. Гашение подписей, иконок и значения
 * конкретного списка (в том числе попапа) ведёт `AnimatedPhase` самого списка:
 * общая фаза скрытого под попапом меню иначе перебивала бы попап.
 * GPUI требует абсолютные координаты и не умеет CSS-transition, поэтому одна
 * общая анимация считает фазы меню, а компоненты читают их в `$derived`.
 *
 * Кадры ведёт `on_animation_frame`: шаг делается на отрисованном кадре, а не
 * по таймеру, поэтому фазы двигаются ровно так же часто, как рисует
 * композитор.
 */

export enum PhaseName {
  /** Сдвиг родительских списков влево при открытии дочернего списка. */
  SLIDE = 'slide',
  /** Погасание неактивных пунктов горизонтального меню. */
  HIDE = 'hide',
  /** Сужение колонки и зона списка выбора при его открытии. */
  SELECT = 'select',
}

const DURATIONS: Record<PhaseName, number> = {
  [PhaseName.SLIDE]: 300 * ANIMATION_SCALE,
  [PhaseName.HIDE]: 300 * ANIMATION_SCALE,
  [PhaseName.SELECT]: 200 * ANIMATION_SCALE,
};

type PhaseState = Record<PhaseName, number>;

export const phases: PhaseState = $state({
  [PhaseName.SLIDE]: 0,
  [PhaseName.HIDE]: 0,
  [PhaseName.SELECT]: 0,
});

type PhaseAnimation = {
  from: number,
  to: number,
  startedAt: number,
};

const running: Map<PhaseName, PhaseAnimation> = new Map();
let unsubscribe: (() => void) | null = null;

function start_frames(): void {
  if (unsubscribe === null) {
    unsubscribe = on_animation_frame(step);
  }
}

function stop_frames(): void {
  if (unsubscribe !== null) {
    unsubscribe();
    unsubscribe = null;
  }
}

function step(time: number): void {
  let alive: boolean = false;

  for (const [name, animation] of running) {
    const progress: number = Math.min(1, (time - animation.startedAt) / DURATIONS[name]);

    if (progress < 1) {
      phases[name] = animation.from + (animation.to - animation.from) * css_ease(progress);
      alive = true;
    } else {
      // Последний кадр ставит точную цель: `css_ease(1)` в двоичном поиске
      // оставляет остаток ~1e-13, а зоны перекрытия проверяют фазу на ноль.
      phases[name] = animation.to;
      running.delete(name);
    }
  }

  if (!alive) {
    stop_frames();
  }
}

/**
 * Плавно доводит фазу до `target` (0 или 1). Повторный вызов с тем же целевым
 * значением не перезапускает анимацию: важно для `$effect`, который срабатывает
 * на каждое изменение состояния меню.
 */
export function set_phase(name: PhaseName, target: number): void {
  const value: number = Math.min(1, Math.max(0, target));
  const current: PhaseAnimation | undefined = running.get(name);

  if (current?.to === value) {
    return;
  }

  if (phases[name] === value) {
    // Фаза уже стоит в цели: идущую анимацию к другой цели надо снять, а не
    // ждать её. Иначе запустилась бы пустая анимация `from === to`, которая
    // держит кадровую подписку весь срок и просит кадры без единой мутации.
    if (current !== undefined) {
      running.delete(name);

      if (running.size === 0) {
        stop_frames();
      }
    }

    return;
  }

  running.set(name, {from: phases[name], to: value, startedAt: performance.now()});
  start_frames();
}
