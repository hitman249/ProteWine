/**
 * Кривые времени, общие для фаз меню, пульсации свечения и `Animate`.
 *
 * В эталоне (Electron/CSS) используются `ease` у transition-ов и
 * `animation` у keyframes. GPUI не умеет CSS-анимации, поэтому те же
 * кривые считаются здесь и передаются в интерполяторы явно.
 */

/** CSS `cubic-bezier(x1, y1, x2, y2)`: бинарный поиск по x и выборка по y. */
export function cubic_bezier(t: number, x1: number, y1: number, x2: number, y2: number): number {
  const sample = (p: number, a: number, b: number): number => {
    const c: number = 3 * a;
    const bb: number = 3 * (b - a) - c;
    const aa: number = 1 - c - bb;
    return ((aa * p + bb) * p + c) * p;
  };

  let low: number = 0;
  let high: number = 1;

  for (let i: number = 0; i < 20; i++) {
    const middle: number = (low + high) / 2;

    if (sample(middle, x1, x2) < t) {
      low = middle;
    } else {
      high = middle;
    }
  }

  return Math.min(1, Math.max(0, sample((low + high) / 2, y1, y2)));
}

/** CSS `ease`: cubic-bezier(0.25, 0.1, 0.25, 1), как у transition в эталоне. */
export function css_ease(t: number): number {
  return cubic_bezier(t, 0.25, 0.1, 0.25, 1);
}

/** `svelte/easing` sineInOut — кривая старых tween-сдвигов списков. */
export function sine_in_out(t: number): number {
  return -0.5 * (Math.cos(Math.PI * t) - 1);
}
