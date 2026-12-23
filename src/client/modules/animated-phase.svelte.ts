import Animate from './animate.ts';
import {css_ease} from './easing.ts';

/**
 * Плавный переход булевого флага в фазу 0..1 за 0.2 s (`ease`), как
 * `transition: opacity 0.2s ease` эталона. Шаги ведёт `Animate` на кадровом
 * событии, ретаргет продолжает движение с текущего значения.
 *
 * Нужен спискам внутри попапов: общие фазы меню (`phases.svelte.ts`) живут
 * под попапом и отражают состояние скрытого меню, поэтому для списка попапа
 * они не годятся.
 */
export default class AnimatedPhase {
  public value: number = $state(0);
  private readonly animate: Animate;

  constructor(initial: boolean = false, duration: number = 200) {
    this.value = initial ? 1 : 0;

    this.animate = new Animate((value: number): void => {
      this.value = value;
    }, duration, css_ease);

    this.animate.setOffset(this.value);
  }

  /** Целевое положение: `true` — 1, `false` — 0. */
  public set(active: boolean): void {
    this.animate.set(active ? 1 : 0);
  }

  public stop(): void {
    this.animate.stop();
  }
}
