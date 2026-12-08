<script lang="ts">
  import type {GpuixEvent} from 'gpuix-svelte';
  import List from './list/List.svelte';
  import type {ValueType} from '../modules/value.ts';
  import {StickerType} from './stickers/index.ts';
  import type {ListPosition} from './list/list-math.ts';
  import {ANIMATION_SCALE} from '../modules/animation-scale.ts';

  type ListHandle = {
    changeIndex(index: number, animated?: boolean): void,
    setIndex(index: number): void,
    getIndex(): number,
    getItem(): unknown,
    keyDown(): void,
    keyUp(): void,
    getPositionByIndex(index: number): ListPosition,
  };

  let {
    items = [],
    open = false,
    headersDummy = 9,
    paddingIndent = -40,
    background = '#259efc',
    onSelect = undefined,
  }: {
    items?: ValueType[],
    open?: boolean,
    headersDummy?: number,
    paddingIndent?: number,
    background?: string,
    onSelect?: ((activeIndex: number) => void) | undefined,
  } = $props();

  let list: ListHandle | undefined = $state();
  let panelHeight: number = $state(0);

  /**
   * Высоту панели измеряем сами: у `top` GPUI принимает только пиксели, не `%`,
   * поэтому середину кромки нельзя задать через CSS. Внешний `height` не нужен -
   * панель растянута от `top: 0` до `bottom: 0`, значит её высота равна высоте родителя.
   */
  function on_layout(event: GpuixEvent): void {
    panelHeight = event.height || 0;
  }

  export function changeIndex(index: number): void {
    list?.changeIndex(index);
  }

  export function keyDown(): void {
    list?.keyDown();
  }

  export function keyUp(): void {
    list?.keyUp();
  }

  export function getItem(): unknown {
    return list?.getItem();
  }

  export function getIndex(): number {
    return list?.getIndex() || 0;
  }

  /** Активный пункт во время прокрутки: родитель использует его для предпросмотра. */
  function on_list_scroll(_position: number, activeIndex: number): void {
    onSelect?.(activeIndex);
  }
</script>

<!-- Подложка панели и её левая кромка — как `.select-list`, `:before` и `:after` в эталоне. -->
<div
  class="select-list"
  onlayout={on_layout}
  style="position: absolute; top: 0; bottom: 0; width: 300px; right: {open ? 0 : -300}px; opacity: {open ? 1 : 0}; background-color: {background}; overflow: hidden;"
  motion={{animate: {right: open ? 0 : -300, opacity: open ? 1 : 0}, transition: {duration: 0.2 * ANIMATION_SCALE, ease: 'ease'}}}
>
  <div
    style="position: absolute; top: 0; left: 0; width: 30px; height: 100%; background: linear-gradient(90deg, rgba(255,255,255,0.1) 0%, rgba(255,255,255,0) 100%);"
  ></div>
  <div style="position: absolute; top: 0; left: 0; width: 1px; height: 100%; background-color: rgba(0,0,0,0.2);"></div>
  <div
    style="position: absolute; top: 0; left: 1px; width: 1px; height: 50%; background: linear-gradient(180deg, rgba(255,255,255,0) 0%, rgba(255,255,255,0.8) 100%);"
  ></div>
  {#if panelHeight > 0}
    <!-- Нижняя половина кромки симметрична верхней: гаснет от середины панели к низу. -->
    <div
      style="position: absolute; top: {Math.trunc(panelHeight / 2)}px; left: 1px; width: 1px; height: 50%; background: linear-gradient(180deg, rgba(255,255,255,0.8) 0%, rgba(255,255,255,0) 100%);"
    ></div>
  {/if}

  <List
    bind:this={list}
    {items}
    headersDummy={headersDummy}
    paddingIndent={paddingIndent}
    itemSize={35}
    itemSpace={30}
    horizontal={false}
    itemCenter={true}
    extendItemClass="vertical-item"
    type={StickerType.SELECT}
    onScroll={on_list_scroll}
  />
</div>
