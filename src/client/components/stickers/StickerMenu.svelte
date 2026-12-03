<script lang="ts">
  import Icon from '../icons/Icon.svelte';
  import type {MenuItem} from '../../modules/menu.ts';

  let {
    active = false,
    percent = 0,
    item = undefined,
  }: {
    active?: boolean,
    dummy?: boolean,
    percent?: number,
    item?: MenuItem | undefined,
  } = $props();

  const icon_scale: number = $derived(active ? 0.75 + 0.65 * percent / 100 : 0.75);
  /**
   * В эталоне `.title { opacity: percent / 100 }`: яркость подписи ведёт
   * процент прокрутки. Поэтому при листании горизонтального списка у
   * следующего пункта подпись плавно появляется (0 → 1), а у предыдущего
   * плавно исчезает (1 → 0). На неподвижном списке активный пункт имеет
   * `percent = 100` и подпись непрозрачна, неактивные (`percent = 0`) — нет.
   * Тень под буквами гаснет вместе с глифами, потому что прозрачность
   * применяется к контейнеру, как `opacity` у `.title` в CSS эталона.
   */
  const title_opacity: number = $derived(Math.min(1, Math.max(0, percent / 100)));
  /**
   * Тень под заголовком: 0.49 = 0.7 × 0.7, то есть на 30% менее яркая,
   * чем `rgba(0,0,0,0.7)` эталона.
   */
  const TITLE_TEXT_SHADOW: string = '4px 4px 2px rgba(0,0,0,0.49)';
  const icon_value: number = $derived(item?.getCount() || 0);
</script>

<div class="menu-sticker" style="display: flex; flex-direction: column; width: 100%; height: 100%; padding-top: 10px; font-family: sans-serif; color: #ffffff;">
  <div style="display: flex; justify-content: center; align-items: center; width: 100%; height: 110px;">
    {#if item}
      <Icon
        icon={item.getIcon()}
        value={icon_value}
        scale={icon_scale}
        status={active ? 'active' : 'normal'}
        glow={percent / 100}
      />
    {/if}
  </div>
  <div style="display: flex; justify-content: center; align-items: center; width: 100%; height: 40px; text-align: center; line-height: 30px; font-size: 20px; opacity: {title_opacity};">
    <text style="text-shadow: {TITLE_TEXT_SHADOW};">{item?.getTitle() || ''}</text>
  </div>
</div>
