<script lang="ts">
  import Icon from '../icons/Icon.svelte';
  import {focus_glow} from '../../modules/pulse.svelte.ts';
  import type {MenuItem} from '../../modules/menu.ts';

  let {
    active = false,
    percent = 0,
    item = undefined,
    imageVersion = 0,
  }: {
    active?: boolean,
    dummy?: boolean,
    percent?: number,
    item?: MenuItem | undefined,
    imageVersion?: number,
  } = $props();

  /**
   * Геометрия постера из эталона: в строке 110 px с padding 8 px сверху и снизу
   * картинка занимает 94 px по высоте, а её ширина следует аспекту 159/238.
   * `transform: scale((100 + percent * ((160 - w) / w)) / 100)` растягивает
   * активный постер до 160 px по ширине; GPUI не умеет transform, поэтому те же
   * размеры считаются явно.
   */
  const POSTER_HEIGHT: number = 94;
  const POSTER_WIDTH: number = POSTER_HEIGHT * (159 / 238);
  const FOCUSED_POSTER_WIDTH: number = 160;
  const ICON_WIDTH: number = 210;
  /**
   * `border-radius: 2px` эталона стоит на `img`, который браузер растягивает
   * через `transform: scale(...)`. Радиус масштабируется вместе с картинкой:
   * активный постер (160 px) даёт ≈5 px, неактивный — ровно 2 px.
   */
  const POSTER_RADIUS: number = 2;

  const level: number = $derived(Math.min(100, Math.max(0, percent)) / 100);
  const poster_scale: number = $derived(
    1 + level * (FOCUSED_POSTER_WIDTH - POSTER_WIDTH) / POSTER_WIDTH
  );
  const poster_width: number = $derived(POSTER_WIDTH * poster_scale);
  const poster_height: number = $derived(POSTER_HEIGHT * poster_scale);
  const poster_left: number = $derived((ICON_WIDTH - poster_width) / 2);
  const poster_top: number = $derived((POSTER_HEIGHT - poster_height) / 2);
  const poster_radius: number = $derived(POSTER_RADIUS * poster_scale);

  const description_exist: boolean = $derived(Boolean(item?.description || (active && item?.value?.isVisible())));
  const value_visible: boolean = $derived(active && Boolean(item?.value?.isVisible()));
  const footer_opacity: number = $derived(percent / 100);
  const poster_opacity: number = $derived(Math.max(percent / 100, 0.2));

  /**
   * `@keyframes title-focused` эталона: на краях один слой
   * `0 0 10px rgba(255,255,255,0.5)`, в середине — `0 0 20px` alpha 1,
   * `0 0 10px` alpha 1 и `0 0 10px` alpha 0.5. CSS интерполирует короткий
   * список с прозрачными слоями: второй слой растёт alpha 0→1, третий
   * alpha 0→0.5. Тёмной тени у заголовка в эталоне нет.
   */
  const title_glow: number = $derived(active ? focus_glow() : 0);
  /**
   * Ореол эталона держит радиус размытия 10 px: при пульсации меняется только
   * альфа. Радиус 20 px из середины `title-focused` размывает соседние глифы
   * настолько, что промежутки между буквами заливаются и свечение становится
   * прямоугольным вокруг всей строки. Увеличение альфы даёт ту же пульсацию,
   * но ореол остаётся по контуру букв.
   */
  const title_shadow: string = $derived.by((): string => {
    if (!active) {
      return '';
    }

    const alpha: number = 0.5 + 0.5 * title_glow;

    return `0 0 10px rgba(255,255,255,${alpha.toFixed(2)})`;
  });
</script>

<div class="game-sticker" style="display: flex; flex-direction: row; width: 100%; height: 100%; padding: 8px 16px; font-family: sans-serif; color: #ffffff;">
  <div class="game-icon" style="position: relative; display: flex; justify-content: center; align-items: center; width: {ICON_WIDTH}px; height: 100%; flex-shrink: 0;">
    {#if item}
      {#if item.poster}
        {#key `${item.poster}:${imageVersion}`}
          <img
            src={item.poster}
            alt=""
            objectfit="contain"
            style="position: absolute; left: {poster_left}px; top: {poster_top}px; width: {poster_width}px; height: {poster_height}px; border-radius: {poster_radius}px; opacity: {poster_opacity};"
          />
        {/key}
      {:else}
        <Icon icon="dice" scale={1 + percent / 100} status={active && percent > 90 ? 'focused' : 'plain'} />
      {/if}
    {/if}
  </div>
  <div class="game-footer" style="display: flex; flex-direction: column; flex-grow: 1; flex-basis: 0; min-width: 0; position: relative; height: 100%; padding-left: 20px; justify-content: center; align-items: start; text-align: left; opacity: {footer_opacity};">
    <div style="position: relative; display: flex; flex-direction: row; width: 100%; font-size: 24px; line-height: 36px;">
      <text
        style="flex-grow: 1; flex-basis: 0; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; text-shadow: {title_shadow};"
      >{item?.title || ''}</text>
      {#if value_visible}
        <text style="position: absolute; right: 0; top: 0; width: 300px; height: 35px; text-align: right; font-size: 18px; line-height: 27px;">{item?.value?.getValueFormatted() || ''}</text>
      {/if}
    </div>
    {#if description_exist}
      <text style="width: 100%; margin-top: 4px; padding-top: 4px; font-size: 18px; line-height: 27px; border-top-width: 1px; border-top-style: solid; border-color: rgba(255,255,255,0.4);">{item?.description || ''}</text>
    {/if}
  </div>
</div>
