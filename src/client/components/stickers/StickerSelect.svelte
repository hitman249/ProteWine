<script lang="ts">
  import {select_glow} from '../../modules/pulse.svelte.ts';
  import type {GpuixEvent} from 'gpuix-svelte';

  type SelectItem = {title?: string};

  let {
    percent = 0,
    item = undefined,
    centered = false,
  }: {
    active?: boolean,
    dummy?: boolean,
    percent?: number,
    item?: unknown,
    centered?: boolean,
  } = $props();

  const select: SelectItem = $derived((item || {}) as SelectItem);
  const level: number = $derived(Math.max(0, Math.min(1, percent / 100)));

  /**
   * Эталон масштабирует выделенный пункт: `scale(1 + 0.2 * percent / 100)` и
   * `translate(20 * percent / 100 px)` (только для `SELECT`, не `SELECT_CENTER`).
   * GPUI не умеет transform, поэтому масштаб выражен размерами и шрифтом, а
   * положение пункта считается как у матрицы `scale(s) translate(T)`: центр
   * остаётся на месте, ширина и высота растут в `s` раз, левый край уходит на
   * `-w(s-1)/2 + s*T`. Ширина ряда приходит из `onlayout`.
   */
  const scale: number = $derived(1 + 0.2 * level);
  const item_height: number = $derived(35 * scale);
  const font_size: number = $derived(17 * scale);
  const line_height: number = $derived(26 * scale);
  const padding: number = $derived(25 * scale);

  let row_width: number = $state(300);

  function on_layout(event: GpuixEvent): void {
    if (event.width && event.width !== row_width) {
      row_width = event.width;
    }
  }

  const item_width: number = $derived(row_width * scale);
  const item_left: number = $derived(-(row_width * (scale - 1)) / 2 + scale * 20 * level);
  const item_top: number = $derived((35 - item_height) / 2);

  /**
   * Эталон рисует подсветку пункта как `box-shadow: inset 0 0 20px 0
   * rgba(255,255,255,0.8)` с keyframes 0.8 → 0.1 (70%) → 0.8 за 1.2 s и
   * умножает на `percent / 100`. GPUI inset-тень распределяет альфу почти
   * заливкой, поэтому подложка — два вертикальных градиента: верхняя и нижняя
   * половины пункта повторяют профиль тени (ярко у кромок, тускло в середине).
   * Неактивные пункты фазу пульсации не читают.
   */
  const glow: {top: string, bottom: string} = $derived.by((): {top: string, bottom: string} => {
    if (level <= 0) {
      return {top: '', bottom: ''};
    }

    const edge: number = level * select_glow();
    if (edge <= 0.01) {
      return {top: '', bottom: ''};
    }

    const middle: number = edge * 0.18;
    const gradient = (from: number, to: number): string =>
      `linear-gradient(180deg, rgba(255,255,255,${from.toFixed(3)}) 0%, rgba(255,255,255,${to.toFixed(3)}) 100%)`;

    return {
      top: gradient(edge, middle),
      bottom: gradient(middle, edge),
    };
  });
  /**
   * Тень под пунктами списка выбора: 0.35 = 0.5 × 0.7,
   * на 30% менее яркая, чем `rgba(0,0,0,0.5)` эталона.
   */
  const SELECT_TEXT_SHADOW: string = '3px 3px 3px rgba(0,0,0,0.35)';
</script>

<div
  style="position: relative; width: 100%; height: 100%; font-family: sans-serif; font-weight: 500; color: #ffffff;"
  onlayout={on_layout}
>
  {#if centered}
    <div style="display: flex; justify-content: center; align-items: center; width: 100%; height: 100%;">
      <div style="position: relative; display: flex; flex-direction: row; align-items: center; overflow: hidden; width: auto; height: {item_height}px; padding: 0 {padding}px;">
        <div style="position: absolute; top: 0; bottom: 0; left: 0; right: 0; display: flex; flex-direction: column;">
          <div style="height: 50%; background: {glow.top};"></div>
          <div style="height: 50%; background: {glow.bottom};"></div>
        </div>
        <text style="position: relative; font-size: {font_size}px; line-height: {line_height}px; text-shadow: {SELECT_TEXT_SHADOW};">{select.title || ''}</text>
      </div>
    </div>
  {:else}
    <div style="position: absolute; left: {item_left}px; top: {item_top}px; width: {item_width}px; height: {item_height}px; display: flex; flex-direction: row; align-items: center; overflow: hidden; padding: 0 {padding}px;">
      <div style="position: absolute; top: 0; bottom: 0; left: 0; right: 0; display: flex; flex-direction: column;">
        <div style="height: 50%; background: {glow.top};"></div>
        <div style="height: 50%; background: {glow.bottom};"></div>
      </div>
      <text style="position: relative; font-size: {font_size}px; line-height: {line_height}px; text-shadow: {SELECT_TEXT_SHADOW};">{select.title || ''}</text>
    </div>
  {/if}
</div>
