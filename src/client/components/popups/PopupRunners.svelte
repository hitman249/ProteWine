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
  import Menu, {type MenuItem} from '../../modules/menu.ts';
  import Value, {ValueLabels, ValueTypes, FileManagerAction, type ValueType} from '../../modules/value.ts';
  import FormData, {GameOperation} from '../../models/form-data.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {cancel_select_list_cleanup, schedule_select_list_cleanup, type SelectListCleanup} from '../../modules/select-list.ts';
  import ListSearch, {find_prefix_or_substring_match} from '../../modules/list-search.svelte.ts';
  import type {ItemType} from '../../../server/modules/repositories/index.ts';
  import type {ListPosition} from '../list/list-math.ts';

  type HistoryItem = {
    index: number,
    item: ItemType,
    items: ItemType[],
  };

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
  let data: ItemType[] | undefined = $state();
  let history: HistoryItem[] = [];

  const value: Value = new Value({value: 'select', labels: ValueLabels.FILE_MANAGER, type: ValueTypes.SELECT});
  let select_list: {getItem(): unknown, keyDown(): void, keyUp(): void, keyPageUp(): void, keyPageDown(): void} | undefined = $state();
  let is_select_list: boolean = $state(false);
  let select_list_items: ValueType[] | undefined = $state();
  const select_cleanup: SelectListCleanup = {timer: undefined};
  let loading: boolean = $state(true);
  const search: ListSearch = new ListSearch(update_position);

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  function update_position(query: string): void {
    if (undefined === data || 0 === data.length) {
      return;
    }

    const index: number = find_prefix_or_substring_match(data, query, (item: ItemType): string => item.name || '');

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

  function add_history(): void {
    if (!list || !data) {
      return;
    }

    search.reset();
    history.push({
      index: list.getIndex(),
      item: list.getItem() as ItemType,
      items: [...data],
    });
  }

  function back_history(): boolean {
    if (history.length > 0) {
      const last: HistoryItem = history.pop() as HistoryItem;
      search.reset();
      data = last.items;
      list?.changeIndex(last.index);

      return true;
    }

    return false;
  }

  function get_title(): string {
    const names: string[] = [];

    for (const item of history) {
      names.push(item.item.name);
    }

    return names.join(' / ');
  }

  const charWatch = (event: KeyboardPressEvent.KEY_CHAR, char: string): void => {
    if (!client.getPopup().isOpen(PopupNames.RUNNER) || is_select_list) {
      return;
    }

    search.type(char);
  };

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.RUNNER)) {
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
      const item: ItemType = list.getItem() as ItemType;

      if (!item) {
        return;
      }

      const right: boolean = KeyboardKey.RIGHT === key;

      if ('repository' === item.type) {
        if (right) {
          client.getSound().playSelect();
        }

        add_history();
        loading = true;

        api.getRepositories().getListByName(item.name).then((items: ItemType[]): void => {
          data = items;
          list?.changeIndex(0);
          loading = false;
        }).catch((error: unknown): void => {
          console.error('[ProteWine] repository load failed:', error);
          loading = false;
        });

        return;
      }

      if ('dir' === item.type) {
        if (right) {
          client.getSound().playSelect();
        }

        add_history();
        data = item.items;
        list.changeIndex(0);
        return;
      }

      if (is_select_list) {
        const select: ValueType = select_list?.getItem() as ValueType;

        if (FileManagerAction.INSTALL === select.value) {
          if (right) {
            client.getSound().playEnter();
          }

          formData.setOperation(GameOperation.RUNNER_INSTALL);
          client.getPopup().open(PopupNames.EXECUTING, formData, item);
        }

        return;
      }

      if (right) {
        client.getSound().playSelect();
      }

      select_list_items = value.getList().filter((item_value: ValueType): boolean => {
        return FileManagerAction.INSTALL === item_value.value;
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

      if (!back_history()) {
        unbindEvents();
        client.getPopup().back();
      }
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

    api.getRepositories().getList().then((items: ItemType[]): void => {
      data = items;
      loading = false;
    }).catch((error: unknown): void => {
      console.error('[ProteWine] repositories load failed:', error);
      loading = false;
    });
  });

  onDestroy(() => {
    unbindEvents();
    search.stop();

    cancel_select_list_cleanup(select_cleanup);
  });
</script>

<PopupFrame header_left={get_title()} header_right="Runner repositories" onresize={on_resize} content_style="justify-content: center;">
  {#snippet children()}
    {#if data}
      <div style="position: absolute; top: 0; left: {Math.max(0, (viewport_width - 800) / 2)}px; width: 800px; height: 100%;">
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
          type={StickerType.RUNTIME}
          dimInactive={is_select_list}
          hideFooterInactive={is_select_list}
          style="opacity: {data.length > 0 ? 1 : 0};"
        />

        <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; display: flex; justify-content: center; align-items: center; font-size: 20px; line-height: 30px; opacity: {data.length > 0 ? 0 : 1};">
          This folder is empty
        </div>
      </div>
    {/if}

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
