<script lang="ts">
  import {onDestroy, onMount, tick} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import PopupListSearch from './PopupListSearch.svelte';
  import List from '../list/List.svelte';
  import SelectList from '../SelectList.svelte';
  import Loader from '../Loader.svelte';
  import {StickerType} from '../stickers/index.ts';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import Menu from '../../modules/menu.ts';
  import Value, {ValueLabels, ValueTypes, FileManagerAction, type ValueType} from '../../modules/value.ts';
  import FormData, {GameOperation} from '../../models/form-data.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {cancel_select_list_cleanup, schedule_select_list_cleanup, type SelectListCleanup} from '../../modules/select-list.ts';
  import ListSearch, {find_prefix_or_substring_match} from '../../modules/list-search.svelte.ts';
  import type {MenuItem} from '../../modules/menu.ts';
  import type {LinkInfoData} from '../../../server/modules/link-info.ts';
  import type {ListPosition} from '../list/list-math.ts';

  type ListHandle = {
    changeIndex(index: number, animated?: boolean): void,
    getIndex(): number,
    getItem(): unknown,
    keyDown(): void,
    keyUp(): void,
    keyPageUp(): void,
    keyPageDown(): void,
    getPositionByIndex(index: number): ListPosition,
  };

  const api = client.getApi();
  const formData: FormData<MenuItem> = client.getPopup().getData();

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let data: LinkInfoData[] | undefined = $state();
  let loading: boolean = $state(true);

  const value: Value = new Value({value: FileManagerAction.SELECT, labels: ValueLabels.FILE_MANAGER, type: ValueTypes.SELECT});
  let select_list: {getItem(): unknown, keyDown(): void, keyUp(): void, keyPageUp(): void, keyPageDown(): void} | undefined = $state();
  let is_select_list: boolean = $state(false);
  let select_list_items: ValueType[] | undefined = $state();
  const select_cleanup: SelectListCleanup = {timer: undefined};
  const search: ListSearch = new ListSearch(update_position);

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  function update_position(query: string): void {
    if (undefined === data || 0 === data.length) {
      return;
    }

    const index: number = find_prefix_or_substring_match(data, query, (item: LinkInfoData): string => item.title || '');

    if (-1 !== index) {
      list?.changeIndex(index, true);
    }
  }

  function close_select(): void {
    is_select_list = false;

    schedule_select_list_cleanup(
      select_cleanup,
      (): boolean => is_select_list,
      (): void => {
        select_list_items = undefined;
      },
    );
  }

  const charWatch = (event: KeyboardPressEvent.KEY_CHAR, char: string): void => {
    if (!client.getPopup().isOpen(PopupNames.FIND_LINKS) || is_select_list) {
      return;
    }

    search.type(char);
  };

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.FIND_LINKS)) {
      return;
    }

    if (KeyboardKey.BACKSPACE === key && search.backspace()) {
      return;
    }

    if (KeyboardKey.ESC === key && search.dismiss()) {
      return;
    }

    if ((KeyboardKey.PAGE_UP === key || KeyboardKey.PAGE_DOWN === key) && list) {
      if (is_select_list) {
        if (KeyboardKey.PAGE_UP === key) {
          select_list?.keyPageUp();
        } else {
          select_list?.keyPageDown();
        }

        return;
      }

      if (KeyboardKey.PAGE_UP === key) {
        list.keyPageUp();
      } else {
        list.keyPageDown();
      }

      return;
    }

    if (KeyboardKey.DOWN === key && list) {
      if (is_select_list) {
        select_list?.keyDown();
        return;
      }

      list.keyDown();
    }

    if (KeyboardKey.UP === key && list) {
      if (is_select_list) {
        select_list?.keyUp();
        return;
      }

      list.keyUp();
    }

    if ((KeyboardKey.ENTER === key || KeyboardKey.RIGHT === key) && list) {
      const item: LinkInfoData = list.getItem() as LinkInfoData;

      if (!item) {
        return;
      }

      const right: boolean = KeyboardKey.RIGHT === key;

      if (is_select_list) {
        const select: ValueType = select_list?.getItem() as ValueType;

        if (FileManagerAction.IMPORT === select.value) {
          if (right) {
            client.getSound().playEnter();
          }

          api.getGames().create({
            name: item.title,
            arguments: item.arguments,
            path: item.path,
          }).then((): void => {
            unbindEvents();
            client.getPopup().back();
          }).catch((error: unknown): void => {
            console.error('[ProteWine] link import failed:', error);
          });
        }

        return;
      }

      if (right) {
        client.getSound().playSelect();
      }

      select_list_items = value.getList().filter((item_value: ValueType): boolean => {
        if (FileManagerAction.IMPORT === item_value.value) {
          return GameOperation.IMPORT_LINK === formData.getOperation();
        }

        return false;
      });

      cancel_select_list_cleanup(select_cleanup);

      tick().then((): void => {
        is_select_list = true;
      });
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
      if (is_select_list) {
        close_select();
        return;
      }

      unbindEvents();
      client.getPopup().back();
    }
  };

  export function bindEvents(): void {
    client.getKeyboard().on(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
    client.getKeyboard().on(KeyboardPressEvent.KEY_CHAR, charWatch);
  }

  export function unbindEvents(): void {
    client.getKeyboard().off(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
    client.getKeyboard().off(KeyboardPressEvent.KEY_CHAR, charWatch);
  }

  onMount(() => {
    bindEvents();

    api.getGames().findLinks().then((links: LinkInfoData[]): void => {
      data = links;
      loading = false;
    }).catch((error: unknown): void => {
      console.error('[ProteWine] link search failed:', error);
      loading = false;
    });
  });

  onDestroy(() => {
    unbindEvents();
    search.stop();

    cancel_select_list_cleanup(select_cleanup);
  });
</script>

<PopupFrame header_right="Find links" onresize={on_resize} content_style="justify-content: center;">
  {#snippet children()}
    <div style="position: absolute; top: 0; left: {Math.max(0, (viewport_width - 800) / 2)}px; width: 800px; height: 100%;">
      {#if data}
        <List
          bind:this={list}
          items={data}
          headersDummy={Math.max(0, Math.trunc((viewport_height - Menu.ITEM_HEIGHT) / (Menu.ITEM_HEIGHT - 20) / 2) - 1)}
          paddingIndent={-30}
          itemSize={Menu.ITEM_HEIGHT - 20}
          itemSpace={40}
          itemCenter={true}
          horizontal={false}
          extendItemClass="vertical-item"
          type={StickerType.LINK}
          dimInactive={is_select_list}
          style="opacity: {data.length > 0 ? 1 : 0};"
        />

        <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; display: flex; justify-content: center; align-items: center; font-size: 20px; line-height: 30px; opacity: {data.length > 0 ? 0 : 1};">
          This folder is empty
        </div>
      {/if}
    </div>

    <PopupListSearch {search} />
  {/snippet}

  {#snippet footer()}
    {#if loading}
      <Loader style="margin-top: 10px;" />
    {/if}
  {/snippet}
</PopupFrame>

{#if select_list_items}
  <SelectList
    bind:this={select_list}
    items={select_list_items}
    open={is_select_list}
    headersDummy={Math.trunc((viewport_height - 35) / 35 / 2)}
    paddingIndent={-30}
    background="#259efc"
  />
{/if}
