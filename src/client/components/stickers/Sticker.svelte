<script lang="ts">
  import {StickerType} from './index.ts';
  import StickerMenu from './StickerMenu.svelte';
  import StickerGame from './StickerGame.svelte';
  import StickerRow from './StickerRow.svelte';
  import StickerSelect from './StickerSelect.svelte';
  import StickerImage from './StickerImage.svelte';
  import StickerLog from './StickerLog.svelte';
  import type {MenuItem} from '../../modules/menu.ts';

  let {
    active = false,
    dummy = false,
    percent = 0,
    type = StickerType.ITEM,
    item = undefined,
    itemClass = '',
    x = 0,
    y = 0,
    dimInactive = false,
    hideFooterInactive = false,
    hideFooter = false,
    hideValue = false,
    inside = false,
    imageVersion = 0,
    fadeInactive = 0,
  }: {
    active?: boolean,
    dummy?: boolean,
    percent?: number,
    type?: StickerType,
    item?: unknown,
    itemClass?: string,
    x?: number,
    y?: number,
    dimInactive?: boolean,
    hideFooterInactive?: boolean,
    hideFooter?: boolean,
    hideValue?: boolean,
    /** Открыт дочерний список этого пункта, фокус ушёл внутрь. */
    inside?: boolean,
    imageVersion?: number,
    /** Насколько погасить неактивный пункт горизонтального меню (0..1), как CSS-transition 0.3 s. */
    fadeInactive?: number,
  } = $props();

  const width: string = $derived(
    type === StickerType.MENU ? '170px'
      : type === StickerType.IMAGE ? '210px'
      : '100%'
  );

  const height: string = $derived(
    type === StickerType.MENU ? '170px'
      : type === StickerType.IMAGE ? '210px'
      : type === StickerType.SELECT || type === StickerType.SELECT_CENTER ? '35px'
      : type === StickerType.LOG ? '30px'
      : '110px'
  );

  /**
   * `.horizontal-item { transition: opacity 0.3s }` и `.list-move-to-left /
   * .list-only-active .horizontal-item:not(.active) { opacity: 0 }`: неактивные
   * пункты остаются в дереве и плавно гаснут вместе с фазой, а не исчезают.
   * `hideInactive` (галерея при открытом списке выбора) даёт `1` — мгновенное
   * скрытие, как `opacity: 0 !important` в эталоне.
   */
  const opacity: number = $derived(
    dummy ? 0 : (active ? 1 : 1 - Math.min(1, Math.max(0, fadeInactive)))
  );

  const click = (): void => {
    const menu_item = item as MenuItem | undefined;
    menu_item?.click?.();
  };
</script>

<div
  class="{itemClass}"
  hitbox="self"
  onclick={click}
  style="position: absolute; left: {x}px; top: {y}px; width: {width}; height: {height}; opacity: {opacity};"
>
  {#if type === StickerType.MENU}
    <StickerMenu {active} {dummy} {percent} item={item as MenuItem} />
  {:else if type === StickerType.GAME}
    <StickerGame {active} {dummy} {percent} item={item as MenuItem} {imageVersion} />
  {:else if type === StickerType.IMAGE}
    <StickerImage {active} {dummy} {percent} item={item} {imageVersion} />
  {:else if type === StickerType.LOG}
    <StickerLog {dummy} {percent} item={item} />
  {:else if type === StickerType.SELECT || type === StickerType.SELECT_CENTER}
    <StickerSelect {active} {dummy} {percent} item={item} centered={type === StickerType.SELECT_CENTER} />
  {:else if type === StickerType.ITEM || type === StickerType.OPERATION || type === StickerType.FILE
    || type === StickerType.LINK || type === StickerType.WINETRICKS || type === StickerType.RUNTIME
    || type === StickerType.LAYER}
    <StickerRow {active} {dummy} {percent} {type} item={item}
      {dimInactive} {hideFooterInactive} {hideFooter} {hideValue} {inside} />
  {/if}
</div>
