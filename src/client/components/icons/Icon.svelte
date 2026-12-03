<script lang="ts">
  import {onDestroy, untrack} from 'svelte';
  import {ICONS, type IconAsset} from './icons.ts';
  import {focus_glow} from '../../modules/pulse.svelte.ts';
  import Animate from '../../modules/animate.ts';
  import {css_ease} from '../../modules/easing.ts';

  let {
    status = 'normal',
    icon = '',
    value = undefined,
    size = undefined,
    scale = 1,
    maxSize = undefined,
    color = '#ffffff',
    glow = 1,
  }: {
    status?: 'normal' | 'active' | 'focused' | 'plain' | string,
    icon?: string,
    value?: number | string | undefined,
    size?: number | undefined,
    scale?: number,
    /**
     * Потолок размера иконки в логических пикселях. В эталоне SVG — flex-элемент
     * внутри `.icon` шириной 110 px и по умолчанию сжимается до ширины контейнера:
     * Gamepad (120 px) рисуется 110 px, остальные иконки меньше и не сжимаются.
     */
    maxSize?: number | undefined,
    color?: string,
    /** Насколько пункт «активен» (0..1): в эталоне свечение идёт от `percent`. */
    glow?: number,
  } = $props();

  const ALIASES: {[name: string]: string} = {
    settings: 'PrefixSettings',
    'layers-add': 'LayersAdd',
    'layers-item': 'LayersItem',
    'layers-list': 'LayersList',
    'update-self': 'UpdateSelf',
    'update-layer': 'UpdateLayer',
    'disk-image': 'DiskImage',
  };

  function resolve_name(name: string): string {
    if (ALIASES[name]) {
      return ALIASES[name];
    }

    return name.split('-').map((part: string): string => part.charAt(0).toUpperCase() + part.slice(1)).join('');
  }

  const asset: IconAsset | undefined = $derived(ICONS[resolve_name(icon)]);
  const base_size: number = $derived(asset?.size || 80);
  const actual_size: number = $derived(
    Math.min(size ?? base_size * scale, maxSize ?? Number.POSITIVE_INFINITY)
  );

  /**
   * Счётчик слоёв в эталоне — `<text x y>` внутри SVG с `viewBox="0 0 72 72"`:
   * круг иконки имеет центр (36, 23.295) и радиус 16.336 в системе viewBox,
   * цифра стоит ровно по центру круга. GPUI не рисует текст внутри SVG,
   * поэтому счётчик — отдельный `<text>` поверх иконки; его бокс — квадрат по
   * границам круга, а флекс центрирует строку по обеим осям. `line-height`,
   * равный `font-size`, оставляет центр строки центром бокса, а ink-центр
   * цифры sans-serif совпадает с ним в пределах долей пикселя.
   */
  const LAYERS_COUNTER: {centerX: number, centerY: number, radius: number, fontSize: number} = {
    centerX: 36,
    centerY: 23.295,
    radius: 16.336,
    fontSize: 15,
  };
  const counter_box_size: number = $derived(actual_size * LAYERS_COUNTER.radius * 2 / 72);
  const counter_box_left: number = $derived(actual_size * (LAYERS_COUNTER.centerX - LAYERS_COUNTER.radius) / 72);
  const counter_box_top: number = $derived(actual_size * (LAYERS_COUNTER.centerY - LAYERS_COUNTER.radius) / 72);
  const counter_font_size: number = $derived(actual_size * LAYERS_COUNTER.fontSize / 72);

  /**
   * В эталоне `.icon { transition: filter 0.6s }`: при появлении и снятии
   * `svg.active`/`svg.focused` ореол вводится и гаснет плавно, а не прыжком.
   */
  let glow_presence: number = $state(0);
  // CSS-transition `filter 0.6s` идёт кривой `ease`, а не sineInOut старых tween.
  const presence: Animate = new Animate((value: number): void => {
    glow_presence = value;
  }, 600, css_ease);

  const glowing: boolean = $derived(status === 'active' || status === 'focused');

  $effect((): void => {
    presence.set(glowing ? 1 : 0);
  });

  onDestroy((): void => {
    presence.stop();
  });

  /**
   * Эталон: `.active` — два `drop-shadow(rgba(255,255,255,0.5) 0 0 4px)`;
   * `.focused` — три таких же тени с blur 6px в keyframes 0% → 50% → 100%
   * за 1.2 s. GPUI не умеет CSS `filter` по силуэту (`box-shadow` рисует
   * прямоугольник за прозрачной SVG), поэтому `<svg>` получает готовую
   * размытую копию силуэта: движок растеризует иконку, размывает альфу по
   * Гауссу и кладёт `glowLayer` копий под ней. Здесь считается только альфа
   * одной копии; её ведёт общая фаза пульсации.
   */
  /** Вид последнего ореола: `active` — статичные 2 тени, `focused` — пульс 3 теней. */
  type GlowKind = 'active' | 'focused';
  const GLOW_ACTIVE: GlowKind = 'active';
  const GLOW_FOCUSED: GlowKind = 'focused';

  /**
   * Геометрия последнего ореола и его сила. При `status = normal` они не
   * обнуляются: ореол должен догасать за 0.6 s, как CSS-transition фильтра,
   * а не исчезать в кадре смены активного пункта.
   */
  let glow_kind: GlowKind = $state<GlowKind>(GLOW_ACTIVE);
  let glow_level: number = $state(0);
  /** Пульс в момент снятия `focused`: во время затухания он замирает. */
  let exit_pulse: number = $state(1);

  $effect.pre((): void => {
    if (status === 'active' || status === 'focused') {
      glow_kind = status === 'focused' ? 'focused' : 'active';
      glow_level = Math.max(0, Math.min(1, glow));
    }
  });

  $effect.pre((): void => {
    if (status !== 'normal') {
      return;
    }

    // `untrack` обязателен: иначе эффект перезапускался бы на каждый тик
    // пульсации и затухание шло бы с живой фазой вместо замороженной.
    exit_pulse = glow_kind === 'focused' ? untrack(focus_glow) : 1;
  });

  const glow_focused: boolean = $derived(glow_kind === GLOW_FOCUSED);
  /** `blur radius` теней: 4px у активного пункта, 6px у фокуса. */
  const glow_radius: number = $derived(glow_focused ? 6 : 4);
  const glow_layer_count: number = $derived(glow_focused ? 3 : 2);
  const glow_alpha: number = $derived.by((): number => {
    const pulse_factor: number = status === 'normal'
      ? exit_pulse
      : glow_focused ? focus_glow() : 1;
    const alpha: number = 0.5 * glow_level * glow_presence * pulse_factor;

    return alpha <= 0.001 ? 0 : alpha;
  });

  /**
   * Свойства размытия передаются спредом: `<svg>` — встроенный GPUI-элемент,
   * и типы npm-пакета `gpuix-svelte/html` не знают о пропах свечения (они есть
   * только в вендоренном адаптере, которым собирается приложение).
   */
  const glow_props: Record<string, number> = $derived({
    glowRadius: glow_radius,
    glowAlpha: glow_alpha,
    glowLayer: glow_layer_count,
  });

  /**
   * `.svg.normal { filter: drop-shadow(rgba(0,0,0,0.5) 3px 3px 3px) }` из
   * эталона. Тёмная копия силуэта живёт одновременно со свечением: при смене
   * статуса они перекрестно гаснут за те же 0.6 s, как CSS-transition фильтра.
   * `plain` — служебный статус для пункта, который раскрыл дочерний список:
   * фокус ушёл внутрь, поэтому у него нет ни тени, ни ореола.
   */
  const shadow_alpha: number = $derived(
    status === 'plain' ? 0 : 0.5 * (1 - glow_presence)
  );
  const shadow_props: Record<string, number> = $derived({
    shadowRadius: 3,
    shadowAlpha: shadow_alpha,
    /** CSS `drop-shadow(...)` — одна копия силуэта, не три наложенные. */
    shadowLayer: 1,
    shadowOffsetX: 3,
    shadowOffsetY: 3,
  });
</script>

{#if asset}
  {#if icon === 'layers'}
    <div class="icon-wrap" style="position: relative; width: {actual_size}px; height: {actual_size}px;">
      <svg
        source={asset.source}
        {...glow_props}
        {...shadow_props}
        style="position: relative; width: {actual_size}px; height: {actual_size}px; color: {color};"
      ></svg>
      {#if value !== undefined}
        <div
          class="counter-box"
          style="position: absolute; left: {counter_box_left}px; top: {counter_box_top}px; width: {counter_box_size}px; height: {counter_box_size}px; display: flex; justify-content: center; align-items: center; pointer-events: none;"
        >
          <text
            class="counter"
            style="font-size: {counter_font_size}px; line-height: {counter_font_size}px; color: {color};"
          >{value}</text>
        </div>
      {/if}
    </div>
  {:else}
    <div class="icon-box" style="position: relative; width: {actual_size}px; height: {actual_size}px;">
      <svg
        source={asset.source}
        {...glow_props}
        {...shadow_props}
        style="position: relative; width: {actual_size}px; height: {actual_size}px; color: {color};"
      ></svg>
    </div>
  {/if}
{/if}

<style>
  .counter {
    font-family: sans-serif;
    font-weight: 600;
  }
</style>
