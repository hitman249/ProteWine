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
  import Menu, {MenuItem, type MenuItemType} from '../../modules/menu.ts';
  import FormData from '../../models/form-data.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {cancel_select_list_cleanup, schedule_select_list_cleanup, type SelectListCleanup} from '../../modules/select-list.ts';
  import ListSearch, {find_prefix_or_substring_match} from '../../modules/list-search.svelte.ts';
  import type {ValueType} from '../../modules/value.ts';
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

  type SelectHandle = {
    changeIndex(index: number): void,
    getIndex(): number,
    getItem(): unknown,
    keyDown(): void,
    keyUp(): void,
    keyPageUp(): void,
    keyPageDown(): void,
  };

  const api = client.getApi();
  const formData: FormData<MenuItem> = client.getPopup().getData();
  const game: MenuItem = formData.getData();

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let data: MenuItem[] | undefined = $state();
  let loading: boolean = $state(true);

  let select_list: SelectHandle | undefined = $state();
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

    const index: number = find_prefix_or_substring_match(data, query, (item: MenuItem): string => item.title || '');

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
    if (!client.getPopup().isOpen(PopupNames.CONFIG) || is_select_list) {
      return;
    }

    search.type(char);
  };

  const keyboardWatch = async (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): Promise<void> => {
    if (!client.getPopup().isOpen(PopupNames.CONFIG)) {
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
      const item: MenuItem = list.getItem() as MenuItem;

      if (!item) {
        return;
      }

      if (is_select_list) {
        const select: ValueType = select_list?.getItem() as ValueType;

        // RIGHT в панели выбора подтверждает значение, как Enter/OK.
        if (KeyboardKey.RIGHT === key) {
          client.getSound().playEnter();
        }

        await api.getGames().updateConfig(game.id, item.id, select.value);
        await reload();
        close_select();
        return;
      }

      if (KeyboardKey.RIGHT === key) {
        client.getSound().playSelect();
      }

      select_list_items = item.value.getList();
      cancel_select_list_cleanup(select_cleanup);

      tick().then((): void => {
        const index: number = item.value.getIndexValue();
        select_list?.changeIndex(index);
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

  function reload(): Promise<void> {
    search.reset();

    return api.getPlugins().getConfigs(game.id).then((items: MenuItemType[]): void => {
      data = (items || []).map((item: MenuItemType, index: number): MenuItem => new MenuItem(item, undefined, index));
      loading = false;
    }).catch((error: unknown): void => {
      console.error('[ProteWine] config load failed:', error);
      loading = false;
    });
  }

  onMount(() => {
    bindEvents();
    reload();
  });

  onDestroy(() => {
    unbindEvents();
    search.stop();

    cancel_select_list_cleanup(select_cleanup);
  });
</script>

<PopupFrame header_right="Settings" onresize={on_resize} content_style="justify-content: center;">
  {#snippet children()}
    {#if data}
      <div style="position: absolute; top: 0; left: {Math.max(0, (viewport_width - 1000) / 2)}px; width: 1000px; height: 100%;">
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
          type={StickerType.ITEM}
          dimInactive={is_select_list}
          hideFooterInactive={is_select_list}
          hideValue={is_select_list}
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
