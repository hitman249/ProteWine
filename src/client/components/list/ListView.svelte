<script lang="ts">
  import ListMath, {DUMMY} from './list-math.ts';
  import Sticker from '../stickers/Sticker.svelte';
  import {StickerType} from '../stickers/index.ts';

  let {
    items = [],
    type,
    viewport = 0,
    scroll = 0,
    direction = true,
    itemSize = 170,
    itemSpace = 0,
    headersDummy = 1,
    paddingIndent = 0,
    marginIndent = 0,
    itemCenter = false,
    horizontal = true,
    extendItemClass = '',
    selectFade = 0,
    valueFade = 0,
    innerFade = 0,
    fadeInactive = 0,
    hideInactive = false,
    inside = false,
    imageVersion = 0,
  }: {
    items?: unknown[],
    type: StickerType,
    viewport?: number,
    scroll?: number,
    direction?: boolean,
    itemSize?: number,
    itemSpace?: number,
    headersDummy?: number,
    paddingIndent?: number,
    marginIndent?: number,
    itemCenter?: boolean,
    horizontal?: boolean,
    extendItemClass?: string,
    /** Фазы 0..1 из `List`: гашение соседей списком выбора, значения и подписей. */
    selectFade?: number,
    valueFade?: number,
    innerFade?: number,
    fadeInactive?: number,
    hideInactive?: boolean,
    inside?: boolean,
    imageVersion?: number,
  } = $props();

  const math: ListMath = $derived(new ListMath({itemSize, itemSpace, headersDummy, paddingIndent, itemCenter}));
  const slice: {items: unknown[], indexTags: number[]} = $derived(math.getSlice(items, scroll, viewport));

  function item_class(active: boolean): string {
    return `sticker-item${active ? ' active' : ''}${extendItemClass ? ` ${extendItemClass}` : ''}`;
  }
</script>

{#each slice.indexTags as indexTag (indexTag)}
  {@const item = slice.items[indexTag]}
  {@const position = math.getPositionByIndex(indexTag, scroll, direction, viewport)}
  {@const inactive_fade = !position.active && hideInactive ? 1 : fadeInactive}

  {#if item !== DUMMY}
    <Sticker
      item={item}
      dummy={false}
      active={position.active}
      percent={position.percent}
      type={type}
      itemClass={item_class(position.active)}
      x={horizontal ? position.position : marginIndent}
      y={horizontal ? marginIndent : position.position}
      selectFade={selectFade}
      valueFade={valueFade}
      innerFade={innerFade}
      inside={inside}
      imageVersion={imageVersion}
      fadeInactive={inactive_fade}
    />
  {/if}
{/each}
