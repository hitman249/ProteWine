import {css_ease} from './easing.ts';

/**
 * Фазы раскрытия вложенных списков меню. В эталоне это CSS-transition:
 * `.horizontal-list`/`.vertical-lists` сдвигаются на 160 px за 0.3 s,
 * подписи пунктов гаснут за 0.2 s, неактивные пункты списка выбора — за 0.2 s.
 * GPUI требует абсолютные координаты и не умеет CSS-transition, поэтому одна
 * общая анимация считает фазы, а компоненты читают их в `$derived`.
 */

export enum PhaseName {
  /** Сдвиг родительских списков влево при открытии дочернего списка. */
  SLIDE = 'slide',
  /** Погасание неактивных пунктов горизонтального меню. */
  HIDE = 'hide',
  /** Погасание подписей вертикальных пунктов при открытии дочернего списка. */
  INNER_FADE = 'inner-fade',
  /** Затемнение пунктов и сужение колонки при открытии списка выбора. */
  SELECT = 'select',
}

/**
 * Отладочный множитель длительности: `PROTEWINE_ANIM_SCALE=10` замедляет все
 * фазы в десять раз, чтобы промежуточные кадры можно было снять скриншотом.
 * Без переменной множитель равен единице и длительности совпадают с эталоном.
 */
export const ANIMATION_SCALE: number = ((): number => {
  const raw: string | undefined = core.env.get('PROTEWINE_ANIM_SCALE');
  const parsed: number = Number(raw);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
})();

const DURATIONS: Record<PhaseName, number> = {
  [PhaseName.SLIDE]: 300 * ANIMATION_SCALE,
  [PhaseName.HIDE]: 300 * ANIMATION_SCALE,
  [PhaseName.INNER_FADE]: 200 * ANIMATION_SCALE,
  [PhaseName.SELECT]: 200 * ANIMATION_SCALE,
};

const FRAME_MS: number = 16;

type PhaseState = Record<PhaseName, number>;

export const phases: PhaseState = $state({
  [PhaseName.SLIDE]: 0,
  [PhaseName.HIDE]: 0,
  [PhaseName.INNER_FADE]: 0,
  [PhaseName.SELECT]: 0,
});

type PhaseAnimation = {
  from: number,
  to: number,
  startedAt: number,
};

const running: Map<PhaseName, PhaseAnimation> = new Map();
let timer: ReturnType<typeof setTimeout> | undefined;

function step(): void {
  timer = undefined;

  const now: number = Date.now();
  let alive: boolean = false;

  for (const [name, animation] of running) {
    const progress: number = Math.min(1, (now - animation.startedAt) / DURATIONS[name]);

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

  if (alive && !timer) {
    timer = setTimeout(step, FRAME_MS);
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

  if (undefined === current && phases[name] === value) {
    return;
  }

  running.set(name, {from: phases[name], to: value, startedAt: Date.now()});

  if (!timer) {
    timer = setTimeout(step, FRAME_MS);
  }
}
