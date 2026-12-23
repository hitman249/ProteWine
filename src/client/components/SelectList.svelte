<script lang="ts">
  import type {GpuixEvent, ShadowNode} from 'gpuix-svelte';
  import {focus_element} from 'gpuix-svelte';
  import List from './list/List.svelte';
  import type {ValueType} from '../modules/value.ts';
  import {StickerType} from './stickers/index.ts';
  import type {ListPosition} from './list/list-math.ts';
  import {SELECT_LIST_DURATION_SECONDS} from '../modules/select-list.ts';

  type ListHandle = {
    changeIndex(index: number, animated?: boolean): void,
    setIndex(index: number): void,
    getIndex(): number,
    getItem(): unknown,
    keyDown(): void,
    keyUp(): void,
    keyPageUp(): void,
    keyPageDown(): void,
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
   * Корневой узел панели. Панель может принять клавиатурный фокус
   * (`tabIndex = -1`): попапы с полем поиска иначе отдают стрелку влево
   * нативному `<input>`, который двигает каретку и останавливает событие до
   * оконного обработчика.
   */
  let panel_node: ShadowNode | undefined = $state();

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

  export function keyPageUp(): void {
    list?.keyPageUp();
  }

  export function keyPageDown(): void {
    list?.keyPageDown();
  }

  export function getItem(): unknown {
    return list?.getItem();
  }

  export function getIndex(): number {
    return list?.getIndex() || 0;
  }

  /** Переводит клавиатурный фокус на панель: стрелки больше не уходят в `<input>`. */
  export function focus(): void {
    if (panel_node) {
      focus_element(panel_node);
    }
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
  tabIndex={-1}
  {@attach (node: ShadowNode) => (panel_node = node)}
  style="position: absolute; top: 0; bottom: 0; width: 300px; right: {open ? 0 : -300}px; opacity: {open ? 1 : 0}; background-color: {background}; overflow: hidden;"
  motion={{initial: {right: -300, opacity: 0}, animate: {right: open ? 0 : -300, opacity: open ? 1 : 0}, transition: {duration: SELECT_LIST_DURATION_SECONDS, ease: 'ease'}}}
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
