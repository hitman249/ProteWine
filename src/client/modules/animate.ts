import {sine_in_out} from './easing.ts';

export type Subscriber = (value: number) => void;
export type Easing = (progress: number) => number;

const FRAME_MS = 16;

/**
 * `svelte/motion` is a DOM-runtime store and `requestAnimationFrame` does not
 * exist in a GPUI process, so the same 300 ms tween is a small timer-driven
 * interpolator. It feeds a callback; the list components copy the value into
 * reactive rune state, which is what actually moves the GPUI nodes.
 *
 * Ретаргет (`set` во время анимации) продолжает движение от последнего
 * отрисованного значения, поэтому частые нажатия не сбрасывают список.
 * Каждый запуск получает номер поколения: таймер, снятый через `stop()`,
 * не может воскресить старую цепочку кадров и перезаписать цель новой.
 */
export default class Animate {
  private offset: number = 0;
  private current: number = 0;
  /** Номер активной цепочки; `stop()` инвалидирует все предыдущие. */
  private generation: number = 0;
  private run: Subscriber;
  private timer: ReturnType<typeof setTimeout> | null = null;

  private readonly duration: number;
  private readonly easing: Easing;

  constructor(run?: Subscriber, duration: number = 300, easing: Easing = sine_in_out) {
    this.run = run;
    this.duration = duration;
    this.easing = easing;
  }

  public subscribe(run: Subscriber): void {
    this.run = run;
    this.run(this.current);
  }

  public setOffset(offset: number): void {
    this.stop();
    this.offset = offset;
    this.current = offset;
    this.run?.(this.current);
  }

  public getCurrent(): number {
    return this.current;
  }

  public set(value: number): void {
    this.stop();

    const generation: number = this.generation;
    const start: number = this.current;
    const startedAt: number = Date.now();

    const step = (): void => {
      // Таймер мог быть исполнен уже после `stop()`: тогда кадр устарел и
      // не имеет права двигать состояние или планировать следующий.
      if (generation !== this.generation) {
        return;
      }

      const progress: number = Math.min(1, (Date.now() - startedAt) / this.duration);
      this.current = start + (value - start) * this.easing(progress);
      this.run?.(this.current);

      if (progress < 1) {
        this.timer = setTimeout(step, FRAME_MS);
      } else {
        this.current = value;
        this.offset = value;
        this.timer = null;
      }
    };

    step();
  }

  public stop(): void {
    this.generation++;

    if (null !== this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }
}
