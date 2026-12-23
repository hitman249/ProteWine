<script lang="ts">
  import {onDestroy, onMount, untrack} from 'svelte';
  import Animate from '../../modules/animate.ts';
  import AnimatedPhase from '../../modules/animated-phase.svelte.ts';
  import {client} from '../../modules/runtime.ts';
  import ListMath, {type ListPosition} from './list-math.ts';
  import ListView from './ListView.svelte';
  import {StickerType} from '../stickers/index.ts';
  import type {GpuixEvent} from 'gpuix-svelte';

  let {
    items = [],
    type = StickerType.MENU,
    horizontal = true,
    itemSize = 170,
    itemSpace = 0,
    headersDummy = 1,
    paddingIndent = 0,
    marginIndent = 0,
    itemCenter = false,
    extendItemClass = '',
    style = '',
    dimInactive = false,
    fadeInactive = 0,
    hideInactive = false,
    hideFooterInactive = false,
    hideFooter = false,
    hideValue = false,
    inside = false,
    imageVersion = 0,
    sounds = true,
    onScroll = undefined,
  }: {
    items?: unknown[],
    type?: StickerType,
    horizontal?: boolean,
    itemSize?: number,
    itemSpace?: number,
    headersDummy?: number,
    paddingIndent?: number,
    marginIndent?: number,
    itemCenter?: boolean,
    extendItemClass?: string,
    style?: string,
    dimInactive?: boolean,
    fadeInactive?: number,
    hideInactive?: boolean,
    hideFooterInactive?: boolean,
    hideFooter?: boolean,
    hideValue?: boolean,
    inside?: boolean,
    imageVersion?: number,
    /** Озвучивать перемещение по пунктам (для журнала выполнения — false). */
    sounds?: boolean,
    onScroll?: ((position: number, activeIndex: number) => void) | undefined,
  } = $props();

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let scrollIndent: number = $state(0);
  let current: number = $state(0);
  let direction: boolean = $state(true);

  const viewport: number = $derived(horizontal ? viewport_width : viewport_height);

  const math: ListMath = $derived(new ListMath({itemSize, itemSpace, headersDummy, paddingIndent, itemCenter}));

  const tween: Animate = new Animate((value: number): void => set_scroll(value));
  /**
   * Плавные фазы списка вместо общих фаз меню: у попапа они свои, а скрытое
   * под попапом меню держит свои фазы в прежнем состоянии. Флаги остаются
   * только целью: при закрытии панели сам флаг гаснет сразу, а фаза едет
   * обратно за 0.2 s, поэтому текст и иконки возвращаются плавно.
   */
  const select_phase: AnimatedPhase = new AnimatedPhase(untrack((): boolean => dimInactive || hideFooterInactive));
  const value_phase: AnimatedPhase = new AnimatedPhase(untrack((): boolean => hideValue));
  const inner_phase: AnimatedPhase = new AnimatedPhase(untrack((): boolean => hideFooter));

  $effect((): void => {
    select_phase.set(dimInactive || hideFooterInactive);
  });

  $effect((): void => {
    value_phase.set(hideValue);
  });

  $effect((): void => {
    inner_phase.set(hideFooter);
  });

  function set_scroll(position: number): void {
    scrollIndent = position;
    onScroll?.(position, getIndexByPosition(position));
  }

  function on_layout(event: GpuixEvent): void {
    viewport_width = event.width || 0;
    viewport_height = event.height || 0;
  }

  onMount(() => {
    tween.setOffset(0);
  });

  onDestroy(() => {
    tween.stop();
    select_phase.stop();
    value_phase.stop();
    inner_phase.stop();
  });

  export function scrollTo(position: number): void {
    tween.setOffset(position);
  }

  export function getScrollPosition(): number {
    return scrollIndent;
  }

  export function setDirection(value: boolean): void {
    if (direction !== value) {
      direction = value;
    }
  }

  export function changeIndex(index: number, animated: boolean = false): void {
    current = index;
    direction = true;

    const position: number = current * itemSize;

    if (animated) {
      tween.set(position);
    } else {
      tween.setOffset(position);
    }
  }

  export function getIndex(): number {
    return current;
  }

  export function setIndex(index: number): void {
    current = index;
  }

  export function hasLeft(): boolean {
    return current > 0;
  }

  export function getItem(): unknown {
    return items[current];
  }

  export function hasRight(): boolean {
    return current < items.length - 1;
  }

  export function hasDown(): boolean {
    return current < items.length - 1;
  }

  export function hasUp(): boolean {
    return current > 0;
  }

  /** Перемещение по элементам списка с озвучиванием выбора пункта. */
  function move_index(next: number, directionValue: boolean): void {
    direction = directionValue;
    current = next;
    tween.set(current * itemSize);

    if (sounds) {
      client.getSound().playSelect();
    }
  }

  export function keyRight(): void {
    if (hasRight()) {
      move_index(current + 1, true);
    }
  }

  export function keyLeft(): void {
    if (hasLeft()) {
      move_index(current - 1, false);
    }
  }

  export function keyDown(): void {
    if (hasDown()) {
      move_index(current + 1, true);
    }
  }

  export function keyUp(): void {
    if (hasUp()) {
      move_index(current - 1, false);
    }
  }

  /** Шаг страницы: сколько элементов помещается в видимую область, без одного. */
  function page_step(): number {
    return Math.max(1, Math.floor(viewport / itemSize) - 1);
  }

  /** Page Up / L1: быстрая прокрутка к предыдущим элементам списка. */
  export function keyPageUp(): void {
    const next: number = Math.max(0, current - page_step());

    if (next !== current) {
      move_index(next, false);
    }
  }

  /** Page Down / R1: быстрая прокрутка к следующим элементам списка. */
  export function keyPageDown(): void {
    const last: number = Math.max(0, items.length - 1);
    const next: number = Math.min(last, current + page_step());

    if (next !== current) {
      move_index(next, true);
    }
  }

  export function getSize(): {width: number, height: number} {
    return {width: viewport_width, height: viewport_height};
  }

  export function getIndexByPosition(position: number = scrollIndent): number {
    return math.getIndexByPosition(position, direction);
  }

  export function getPositionByIndex(index: number): ListPosition {
    return math.getPositionByIndex(index, scrollIndent, direction, viewport);
  }
</script>

<div class="list" class:active={current} style="position: relative; width: 100%; height: 100%; overflow: hidden; {style}" onlayout={on_layout}>
  {#if viewport > 0}
    <ListView
      {items}
      {type}
      {viewport}
      scroll={scrollIndent}
      {direction}
      {itemSize}
      {itemSpace}
      {headersDummy}
      {paddingIndent}
      {marginIndent}
      {itemCenter}
      {horizontal}
      {extendItemClass}
      selectFade={select_phase.value}
      valueFade={value_phase.value}
      innerFade={inner_phase.value}
      {fadeInactive}
      {hideInactive}
      {inside}
      {imageVersion}
    />
  {/if}
</div>
