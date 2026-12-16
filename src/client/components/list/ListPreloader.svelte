<script lang="ts">
  import {tick} from 'svelte';
  import type {MenuItem} from '../../modules/menu.ts';
  import List from './List.svelte';
  import {StickerType} from '../stickers/index.ts';
  import type {ListPosition} from './list-math.ts';
  import {ANIMATION_SCALE} from '../../modules/animation-scale.ts';

  type ListHandle = {
    scrollTo(position: number): void,
    getScrollPosition(): number,
    setDirection(value: boolean): void,
    changeIndex(index: number, animated?: boolean): void,
    getIndex(): number,
    setIndex(index: number): void,
    hasLeft(): boolean,
    getItem(): unknown,
    hasRight(): boolean,
    hasDown(): boolean,
    hasUp(): boolean,
    keyRight(): void,
    keyLeft(): void,
    keyDown(): void,
    keyUp(): void,
    getSize(): {width: number, height: number},
    getIndexByPosition(position?: number): number,
    getPositionByIndex(index: number): ListPosition,
  };

  let {
    style = '',
    current = false,
    left = 0,
    delta = 0,
    itemSize = 110,
    headersDummy = 0,
    paddingIndent = 0,
    itemSpace = 0,
    itemCenter = false,
    horizontal = true,
    extendItemClass = '',
    type = StickerType.ITEM,
    width = '100%',
    dimInactive = false,
    hideFooterInactive = false,
    hideFooter = false,
    hideValue = false,
    inside = false,
    imageVersion = 0,
    model = undefined,
  }: {
    style?: string,
    current?: boolean,
    left?: number,
    delta?: number,
    itemSize?: number,
    headersDummy?: number,
    paddingIndent?: number,
    itemSpace?: number,
    itemCenter?: boolean,
    horizontal?: boolean,
    extendItemClass?: string,
    type?: StickerType,
    width?: string,
    dimInactive?: boolean,
    hideFooterInactive?: boolean,
    hideFooter?: boolean,
    hideValue?: boolean,
    /** Открыт дочерний список этого пункта, фокус ушёл внутрь. */
    inside?: boolean,
    imageVersion?: number,
    model?: MenuItem | undefined,
  } = $props();

  let list: ListHandle | undefined = $state();
  let items: MenuItem[] = $state([]);
  let visible: boolean = $state(false);
  let loaded_model: MenuItem | undefined;

  /**
   * Стиль колонки с `opacity: percent/100` меняется каждый кадр скролла, поэтому
   * она остаётся inline. У дочернего списка (`style` пуст) прозрачность меняется
   * только по флагу — её анимирует нативный `motion` за 0.15 s, как
   * `.list-transition { transition: opacity 0.15s ease }` в эталоне.
   *
   * `initial: {opacity: 0}` обязателен: узел дочернего списка монтируется уже
   * с `current && visible`, и без начального значения `MotionState` стартовал
   * бы сразу с цели — список появлялся бы за один кадр (периодически, когда
   * данные приходят из кеша).
   */
  const opacity_style: string = $derived(style);
  const motion_props = $derived(style ? undefined : {
    initial: {opacity: 0},
    animate: {opacity: current && visible ? 1 : 0},
    transition: {duration: 0.15 * ANIMATION_SCALE, ease: 'ease' as const},
  });
  const left_position: number = $derived(left - delta);

  $effect(() => {
    const active_model = model;

    if (!active_model || active_model === loaded_model) {
      return;
    }

    loaded_model = active_model;
    let cancelled: boolean = false;

    active_model.load().then((): void => {
      if (cancelled) {
        return;
      }

      items = [...(active_model.items || [])];

      tick().then((): void => {
        if (list) {
          list.changeIndex(active_model.getCurrentIndex());
        }

        if (!visible) {
          visible = true;
        }
      });
    });

    return (): void => {
      cancelled = true;
    };
  });

  let previous_items: MenuItem[] | undefined;

  $effect(() => {
    if (items !== previous_items && items.length > 0 && current) {
      previous_items = items;

      if (!model?.getCurrentItem()) {
        model?.setCurrentIndex(0);
        list?.changeIndex(0);
      }

      model?.getCurrentItem()?.updateFocusedItem();
    }
  });

  /**
   * Перезагрузка данных пункта не должна оставлять старую прокрутку:
   * `refresh_inner_list()` меняет `items`, но `scrollIndent` остаётся от
   * прежнего списка. После удаления/добавления записей это давало элементы
   * выше верхней кромки; переоткрытие меню чинило положение, потому что
   * снова вызывало `changeIndex()`. Здесь делаем то же самое сразу.
   */
  export function update(): void {
    const active_model: MenuItem | undefined = model;
    const next_items: MenuItem[] = [...(active_model?.items || [])];
    const index: number = active_model?.getCurrentIndex() || 0;
    const clamped: number = next_items.length > 0
      ? Math.max(0, Math.min(index, next_items.length - 1))
      : 0;

    items = next_items;

    if (active_model && active_model.getCurrentIndex() !== clamped) {
      active_model.setCurrentIndex(clamped);
    }

    list?.changeIndex(clamped);
  }

  export function getIndex(): number {
    return list?.getIndex() || 0;
  }

  export function setIndex(index: number): void {
    list?.setIndex(index);
  }

  export function changeIndex(index: number): void {
    list?.changeIndex(index);
  }

  export function getItem(): MenuItem | undefined {
    return list?.getItem() as MenuItem | undefined;
  }

  export function hasLeft(): boolean {
    return list?.hasLeft() || false;
  }

  export function hasRight(): boolean {
    return list?.hasRight() || false;
  }

  export function hasDown(): boolean {
    return list?.hasDown() || false;
  }

  export function hasUp(): boolean {
    return list?.hasUp() || false;
  }

  export function keyDown(): void {
    list?.keyDown();
  }

  export function keyUp(): void {
    list?.keyUp();
  }

  export function keyLeft(): void {
    list?.keyLeft();
  }

  export function keyRight(): void {
    list?.keyRight();
  }

  export function getModel(): MenuItem | undefined {
    return model;
  }

  export function changeList(list_model: MenuItem): void {
    model = list_model;

    const focused_item: MenuItem | undefined = list_model.getCurrentItem();

    if (!focused_item) {
      return;
    }

    focused_item.updateFocusedItem();
    changeIndex(focused_item.index);

    if (visible) {
      visible = false;
    }
  }
</script>

<div
  class="list"
  class:active={current}
  style="position: absolute; top: 0; left: {left_position}px; width: {width}; height: 100%; {opacity_style}"
  motion={motion_props}
>
  <List
    bind:this={list}
    {items}
    {horizontal}
    {itemSize}
    {headersDummy}
    {paddingIndent}
    {itemSpace}
    {itemCenter}
    {extendItemClass}
    {type}
    {dimInactive}
    {hideFooterInactive}
    {hideFooter}
    {hideValue}
    {inside}
    {imageVersion}
  />
</div>
