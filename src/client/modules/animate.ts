import {on_animation_frame} from 'gpuix-svelte';
import {ANIMATION_SCALE} from './animation-scale.ts';
import {sine_in_out} from './easing.ts';

export type Subscriber = (value: number) => void;
export type Easing = (progress: number) => number;

/**
 * Кадровый tween вместо таймера.
 *
 * `svelte/motion` — DOM-стор, а в GPUI-процессе нет `requestAnimationFrame`,
 * поэтому движение считает этот класс. Раньше кадры шли по `setTimeout(16)`:
 * шаг приходил не в момент отрисовки и отрисовка показывала ступени через
 * кадр. Теперь шаг делает `on_animation_frame` — обработчик получает время
 * ОТРИСОВАННОГО кадра, поэтому каждый кадр композитора показывает новое
 * положение: один шаг на один кадр, как `requestAnimationFrame` в браузере.
 *
 * Ретаргет (`set` во время анимации) продолжает движение от последнего
 * отрисованного значения, поэтому частые нажатия не сбрасывают список.
 * Каждый запуск получает номер поколения: снятая подписка не может
 * воскресить старую цепочку кадров и перезаписать цель новой.
 */
export default class Animate {
  private offset: number = 0;
  private current: number = 0;
  /** Номер активной цепочки; `stop()` инвалидирует все предыдущие. */
  private generation: number = 0;
  /** Подписка на кадры; `null` — анимация не идёт. */
  private unsubscribe: (() => void) | null = null;
  private from: number = 0;
  private to: number = 0;
  private startedAt: number = 0;
  private run?: Subscriber;

  private readonly duration: number;
  private readonly easing: Easing;

  constructor(run?: Subscriber, duration: number = 300, easing: Easing = sine_in_out) {
    this.run = run;
    // Длительность эталона; отладочный множитель замедляет её для скриншотов.
    this.duration = duration * ANIMATION_SCALE;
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
    // Совпадает с текущим — двигать нечего: кадры на пустую анимацию не тратятся.
    if (value === this.current) {
      this.stop();
      this.offset = value;
      return;
    }

    this.stop();

    const generation: number = this.generation;
    this.from = this.current;
    this.to = value;
    this.startedAt = performance.now();
    this.unsubscribe = on_animation_frame((time: number): void => this.step(generation, time));

    // Стартовое положение уже в кадре; первый шаг придёт на следующем кадре.
    this.run?.(this.current);
  }

  private step(generation: number, time: number): void {
    // Подписку могли снять уже после доставки кадра: тогда кадр устарел и не
    // имеет права двигать состояние.
    if (generation !== this.generation) {
      return;
    }

    const progress: number = Math.min(1, (time - this.startedAt) / this.duration);
    this.current = this.from + (this.to - this.from) * this.easing(progress);
    this.run?.(this.current);

    if (progress >= 1) {
      this.finish(this.to);
    }
  }

  /** Последний шаг ставит точную цель: `css_ease(1)` оставляет остаток ~1e-13. */
  private finish(value: number): void {
    this.current = value;
    this.offset = value;
    this.run?.(value);
    this.release();
  }

  private release(): void {
    if (this.unsubscribe !== null) {
      this.unsubscribe();
      this.unsubscribe = null;
    }
  }

  public stop(): void {
    this.generation++;
    this.release();
  }
}
