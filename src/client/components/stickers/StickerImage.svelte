<script lang="ts">
  import Icon from '../icons/Icon.svelte';
  import Image from '../../models/image.ts';

  let {
    active = false,
    percent = 0,
    item = undefined,
    imageVersion = 0,
  }: {
    active?: boolean,
    dummy?: boolean,
    percent?: number,
    item?: unknown,
    imageVersion?: number,
  } = $props();

  const image: Image | undefined = $derived.by((): Image | undefined => {
    if (!item) {
      return undefined;
    }

    return item instanceof Image
      ? item
      : new Image(item as {url: string, thumb: string, type: 'url' | 'file', width?: number, height?: number});
  });

  /**
   * Геометрия эталонного `Image.svelte`: `.item` — 210×210 с `padding: 8px 16px`,
   * `.icon` — 210×194 и `img { max-width: 100%; max-height: 100% }`.
   *
   * Важно: `max-width`/`max-height` в браузере только ужимают картинку и не
   * растягивают её. Поэтому иконки 32×32 и 64×64 показываются маленькими, а
   * 256×256 и 512×512 упираются в 194 px по высоте. `object-fit: contain` с
   * блоком на весь слот так себя не ведёт — он увеличивает маленькие картинки
   * до слота, из-за чего все элементы выглядели одинаковыми.
   */
  const ICON_WIDTH: number = 210;
  const ICON_HEIGHT: number = 194;
  /**
   * Эталонный `.icon` шириной 210 px стоит внутри content-box шириной 178 px
   * после `padding-left: 16px`, поэтому его центр сдвинут на 16 px правее
   * центра плитки. Картинка центрируется в нём — без этого постеры стоят
   * на 16 px левее эталона.
   */
  const ICON_CENTER_X: number = ICON_WIDTH / 2 + 16;
  const ICON_SCALE: number = $derived(1.3 + 0.5 * percent / 100);

  /**
   * `@keyframes item-focused` эталона рисует `box-shadow: 0 0 10px` с альфой
   * 0.1 → 1 на 50% → 0.1 на 100% за 1.2 s. GPUI трактует `blurRadius` как
   * сигму гауссианы, а CSS blur radius — это две сигмы, поэтому базовое
   * размытие вдвое меньше и масштабируется вместе с картинкой, как CSS
   * `transform: scale(...)` масштабировал бы саму тень.
   */
  const GLOW_BLUR: number = 5;
  /** Базовая альфа ореола: пульсацию 0→1→0 ведёт нативный GPU-фактор. */
  const GLOW_BASE_ALPHA: number = 1.0;

  const natural_width: number = $derived(
    image && image.width > 0 && image.height > 0 ? image.width : ICON_HEIGHT
  );
  const natural_height: number = $derived(
    image && image.width > 0 && image.height > 0 ? image.height : ICON_HEIGHT
  );
  /** CSS `max-width`/`max-height`: коэффициент не больше 1, увеличивать нельзя. */
  const fit: number = $derived(
    Math.min(1, ICON_WIDTH / natural_width, ICON_HEIGHT / natural_height)
  );
  const image_width: number = $derived(natural_width * fit * ICON_SCALE);
  const image_height: number = $derived(natural_height * fit * ICON_SCALE);
  const image_left: number = $derived(ICON_CENTER_X - image_width / 2);
  const image_top: number = $derived((ICON_HEIGHT - image_height) / 2);
  /** Границы и радиус — часть картинки, поэтому тоже растут с масштабом. */
  const border_width: number = $derived(ICON_SCALE);
  const border_radius: number = $derived(2 * ICON_SCALE);

  const glow_alpha: number = $derived(active ? GLOW_BASE_ALPHA : 0);
  const glow_radius: number = $derived(GLOW_BLUR * ICON_SCALE);
  const footer_opacity: number = $derived(Math.max(percent / 100, 0.3));
  /**
   * Пропы свечения передаются спредом: типы npm-пакета `gpuix-svelte/html`
   * не знают о пропах img-ореола, они есть только в вендоренном адаптере.
   */
  const glow_props: Record<string, number | boolean> = $derived({
    glowRadius: glow_radius,
    glowAlpha: glow_alpha,
    glowPulse: active,
  });
</script>

<div style="display: flex; flex-direction: column; width: 100%; height: 100%; padding: 8px 0; font-family: sans-serif; color: #ffffff;">
  {#if image?.isFile()}
    <div style="display: flex; justify-content: center; align-items: center; flex-grow: 1; flex-basis: 0; min-height: 0; width: 100%;">
      <Icon icon="plus" scale={ICON_SCALE} status={active && percent > 90 ? 'focused' : 'normal'} />
    </div>
    <div style="display: flex; justify-content: center; align-items: center; width: 100%; height: 36px; font-size: 24px; line-height: 36px; text-align: center; opacity: {footer_opacity}; text-shadow: 4px 4px 2px rgba(0,0,0,0.35);">
      <text>Select image</text>
    </div>
  {:else if image}
    <div style="position: relative; width: 100%; height: 100%;">
      {#key `${image.thumb}:${imageVersion}`}
        <img
          src={image.thumb || ''}
          alt=""
          objectfit="fill"
          {...glow_props}
          style="position: absolute; left: {image_left}px; top: {image_top}px; width: {image_width}px; height: {image_height}px; border-width: {border_width}px; border-style: solid; border-color: rgba(255,255,255,1); border-radius: {border_radius}px;"
        />
      {/key}
    </div>
  {/if}
</div>
