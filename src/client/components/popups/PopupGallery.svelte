<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import List from '../list/List.svelte';
  import SelectList from '../SelectList.svelte';
  import Loader from '../Loader.svelte';
  import {StickerType} from '../stickers/index.ts';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import Value, {ValueLabels, ValueTypes, FileManagerAction, type ValueType} from '../../modules/value.ts';
  import FormData, {GameOperation} from '../../models/form-data.ts';
  import Image from '../../models/image.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import type {ImageType} from '../../../server/modules/gallery.ts';
  import type {ListPosition} from '../list/list-math.ts';
  import {invalidate_system_info} from '../../modules/system-info.svelte.ts';

  const ITEM_SIZE: number = 280;

  type ListHandle = {
    changeIndex(index: number, animated?: boolean): void,
    getItem(): unknown,
    keyDown(): void,
    keyUp(): void,
    keyLeft(): void,
    keyRight(): void,
    keyPageUp(): void,
    keyPageDown(): void,
    getIndex(): number,
    getPositionByIndex(index: number): ListPosition,
  };

  const api = client.getApi();
  const formData: FormData<Image> = client.getPopup().getData();

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let data: Image[] | undefined = $state();
  let loading: boolean = $state(true);

  const value: Value = new Value({value: FileManagerAction.SELECT, labels: ValueLabels.FILE_MANAGER, type: ValueTypes.SELECT});
  let select_list: {getItem(): unknown, keyDown(): void, keyUp(): void, keyPageUp(): void, keyPageDown(): void} | undefined = $state();
  let is_select_list: boolean = $state(false);
  let select_list_items: ValueType[] = $state([]);

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.GALLERY)) {
      return;
    }

    if (KeyboardKey.LEFT === key) {
      if (is_select_list) {
        is_select_list = false;
        return;
      }

      list?.keyLeft();
      return;
    }

    if (KeyboardKey.RIGHT === key) {
      if (is_select_list) {
        return;
      }

      list?.keyRight();
      return;
    }

    if (KeyboardKey.DOWN === key && list) {
      if (is_select_list) {
        select_list?.keyDown();
      }

      return;
    }

    if (KeyboardKey.UP === key && list) {
      if (is_select_list) {
        select_list?.keyUp();
      }

      return;
    }

    if (KeyboardKey.PAGE_UP === key || KeyboardKey.PAGE_DOWN === key) {
      if (is_select_list) {
        if (KeyboardKey.PAGE_UP === key) {
          select_list?.keyPageUp();
        } else {
          select_list?.keyPageDown();
        }
      } else if (KeyboardKey.PAGE_UP === key) {
        list?.keyPageUp();
      } else {
        list?.keyPageDown();
      }

      return;
    }

    if (KeyboardKey.ENTER === key && list) {
      const item: Image = list.getItem() as Image;

      if (!item) {
        return;
      }

      if (is_select_list) {
        const select: ValueType = select_list?.getItem() as ValueType;

        if (FileManagerAction.IMPORT === select.value) {
          unbindEvents();
          formData.runCallback(item);
          client.getPopup().back();
        }

        return;
      }

      if (item.isFile()) {
        unbindEvents();
        formData.setOperation(GameOperation.SELECT_IMAGE);
        formData.setAdditionalData(item);
        client.getPopup().open(PopupNames.FILE_MANAGER, formData).clearHistory();
        return;
      }

      select_list_items = value.getList().filter((item_value: ValueType): boolean => {
        return FileManagerAction.IMPORT === item_value.value;
      });

      is_select_list = true;
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key) {
      if (is_select_list) {
        is_select_list = false;
        return;
      }

      unbindEvents();
      client.getPopup().back();
    }
  };

  export function bindEvents(): void {
    client.getKeyboard().on(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  export function unbindEvents(): void {
    client.getKeyboard().off(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  onMount(() => {
    bindEvents();

    const type: 'poster' | 'icon' = client.getPopup().getArguments();
    const title: string = formData.getData().title;

    const promise: Promise<ImageType[]> = 'icon' === type
      ? api.getGallery().findIcons(title)
      : api.getGallery().findPortraits(title);

    promise.then((images: ImageType[]): void => {
      data = [new Image({type: 'file', url: '', thumb: ''}), ...images.map((image: ImageType): Image => new Image(image))];
      loading = false;
      // Галерея могла запустить автопоиск прокси для CDN картинок: карточка
      // Info должна показать актуальное состояние, а не снимок со старта.
      invalidate_system_info();
    }).catch((error: unknown): void => {
      console.error('[ProteWine] gallery lookup failed:', error);
      loading = false;
      invalidate_system_info();
    });
  });

  onDestroy(() => {
    unbindEvents();
  });
</script>

<PopupFrame header_right="Gallery" onresize={on_resize} content_style="justify-content: center;">
  {#snippet children()}
    {#if data}
      <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; display: flex; justify-content: center; align-items: center; font-size: 20px; line-height: 30px; opacity: {data.length > 0 ? 0 : 1};">
        Images not found
      </div>

      <List
        bind:this={list}
        items={data}
        headersDummy={Math.trunc(viewport_width / ITEM_SIZE / 2) + 1}
        paddingIndent={-(ITEM_SIZE / 2 + 260)}
        marginIndent={Math.max(0, viewport_height / 2 - 200)}
        itemSize={ITEM_SIZE}
        itemSpace={80}
        itemCenter={true}
        horizontal={true}
        extendItemClass="horizontal-item"
        type={StickerType.IMAGE}
        hideInactive={is_select_list}
        style="opacity: {data.length > 0 ? 1 : 0};"
      />
    {/if}
  {/snippet}

  {#snippet footer()}
    {#if loading}
      <Loader style="margin-top: 10px;" />
    {/if}
  {/snippet}
</PopupFrame>

{#if select_list_items.length > 0}
  <SelectList
    bind:this={select_list}
    items={select_list_items}
    open={is_select_list}
    headersDummy={Math.trunc((viewport_height - 35) / 35 / 2)}
    paddingIndent={-30}
    background="#259efc"
  />
{/if}
