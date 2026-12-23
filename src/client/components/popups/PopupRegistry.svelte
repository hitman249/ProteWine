<script lang="ts" module>
  /** Индекс строки переживает переход в дочерний попап (Input/YesNo). */
  let last_index: number = 0;
  /** Мутация реестра, которую новый экземпляр попапа должен дождаться. */
  let mutation: Promise<void> = Promise.resolve();
  /** Ошибка последней мутации; новый экземпляр показывает её в footer. */
  let mutation_error: string | undefined;
</script>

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
  import FormData from '../../models/form-data.ts';
  import Value, {ValueLabels, ValueTypes, RegistryAction, type ValueType} from '../../modules/value.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {cancel_select_list_cleanup, schedule_select_list_cleanup, type SelectListCleanup} from '../../modules/select-list.ts';
  import ListSearch, {find_prefix_or_substring_match} from '../../modules/list-search.svelte.ts';
  import type {CoreRegistryQueryReport, CoreRegistryQueryValue} from '../../../types/core';

  type ListHandle = {
    changeIndex(index: number, animated?: boolean): void,
    getIndex(): number,
    getItem(): unknown,
    keyDown(): void,
    keyUp(): void,
    keyPageUp(): void,
    keyPageDown(): void,
  };

  type SelectHandle = {
    getItem(): unknown,
    keyDown(): void,
    keyUp(): void,
    keyPageUp(): void,
    keyPageDown(): void,
    focus(): void,
  };

  type RegistryEditorItem = {
    kind: 'parent' | 'key' | 'value' | 'action',
    title: string,
    description: string,
    icon: string,
    path?: string,
    info?: CoreRegistryQueryValue,
    action?: RegistryAction,
  };

  type RegistryArgs = {menu?: Menu, key?: string};

  const api = client.getApi();
  const formData: FormData<MenuItem> = client.getPopup().getData();
  const args: RegistryArgs = (client.getPopup().getArguments() || {}) as RegistryArgs;

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let current_key: string = $state(args.key || '');
  let data: RegistryEditorItem[] | undefined = $state();
  let loading: boolean = $state(true);
  let error_message: string | undefined = $state();
  /** Номер последнего запроса: ответ старого ключа не должен перебить новый. */
  let load_generation: number = 0;
  let destroyed: boolean = false;

  const value: Value = new Value({value: 'select', labels: ValueLabels.REGISTRY, type: ValueTypes.SELECT});
  let select_list: SelectHandle | undefined = $state();
  let is_select_list: boolean = $state(false);
  let select_list_items: ValueType[] | undefined = $state();
  let pending_value_item: RegistryEditorItem | undefined;
  const select_cleanup: SelectListCleanup = {timer: undefined};
  const search: ListSearch = new ListSearch(update_position);

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  function parent_path(path: string): string | undefined {
    const index: number = path.lastIndexOf('\\');
    return index <= 0 ? undefined : path.slice(0, index);
  }

  function is_root(path: string): boolean {
    return undefined === parent_path(path);
  }

  function update_position(query: string): void {
    if (undefined === data || 0 === data.length) {
      return;
    }

    const index: number = find_prefix_or_substring_match(data, query, (item: RegistryEditorItem): string => item.title || '');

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

  function build_items(report: CoreRegistryQueryReport): RegistryEditorItem[] {
    if (!current_key) {
      return report.roots.map((root: string): RegistryEditorItem => ({
        kind: 'key',
        title: root,
        description: 'Registry root',
        icon: 'registry',
        path: root,
      }));
    }

    const items: RegistryEditorItem[] = [];
    const parent: string | undefined = parent_path(current_key);

    if (parent) {
      items.push({
        kind: 'parent',
        title: '..',
        description: 'Up one level',
        icon: 'directory',
        path: parent,
      });
    }

    for (const name of report.subkeys) {
      items.push({
        kind: 'key',
        title: name,
        description: 'Key',
        icon: 'directory',
        path: `${current_key}\\${name}`,
      });
    }

    for (const info of report.values) {
      items.push({
        kind: 'value',
        title: info.name || '(Default)',
        description: `${info.typeName}: ${info.display}`,
        icon: 'text',
        info,
      });
    }

    /**
     * HKEY_USERS — синтетический корень над `.Default` и SID. Создавать
     * подключи или значения прямо в нём нельзя: это не ветвь файла.
     */
    if ('HKEY_USERS' !== current_key.toUpperCase()) {
      items.push({
        kind: 'action',
        title: 'New subkey',
        description: 'Create a key inside this key',
        icon: 'plus',
        action: RegistryAction.ADD_KEY,
      });
      items.push({
        kind: 'action',
        title: 'New string value',
        description: 'Create a REG_SZ value as name=value',
        icon: 'plus',
        action: RegistryAction.ADD_VALUE,
      });
      items.push({
        kind: 'action',
        title: 'New DWORD value',
        description: 'Create a REG_DWORD value as name=number or name=0xHEX',
        icon: 'plus',
        action: RegistryAction.ADD_DWORD,
      });
    }

    /**
     * Удаление целой ветви `.Default`/SID (`[-HKEY_USERS\...]`) нативный
     * импорт пока не поддерживает: в модели это корень userdef.reg/user.reg.
     */
    const user_profile_root: boolean = 'HKEY_USERS' === (parent || '').toUpperCase();
    if (!is_root(current_key) && !user_profile_root && !report.symlink) {
      items.push({
        kind: 'action',
        title: 'Delete this key',
        description: 'Delete the key and all its subkeys',
        icon: 'reset',
        action: RegistryAction.DELETE_KEY,
      });
    }

    return items;
  }

  async function load(target_key: string = current_key): Promise<void> {
    const generation: number = ++load_generation;

    search.reset();
    loading = true;
    error_message = undefined;

    try {
      const report: CoreRegistryQueryReport = await api.getRegistry().get(target_key || undefined);

      if (generation !== load_generation) {
        return;
      }

      if (report.problems.length > 0) {
        console.warn('[ProteWine] registry query:', report.problems.join('\n'));
      }

      if (target_key && !report.found) {
        const missing_message: string = report.problems.join('; ')
          || `Registry key ${target_key} was not found`;

        current_key = '';
        args.key = '';
        last_index = 0;
        const root_generation: number = load_generation + 1;
        await load();

        if (destroyed || load_generation !== root_generation) {
          return;
        }

        if (!error_message) {
          error_message = missing_message;
        }
        return;
      }

      data = build_items(report);
      args.key = current_key;
      loading = false;

      await tick();

      if (generation !== load_generation) {
        return;
      }

      const index: number = Math.min(last_index, Math.max(0, data.length - 1));
      list?.changeIndex(index);
    } catch (error: unknown) {
      if (generation !== load_generation) {
        return;
      }

      console.error('[ProteWine] registry query failed:', error);
      error_message = String(error);
      data = [];
      loading = false;
    }
  }

  function navigate(path: string): void {
    current_key = path;
    args.key = path;
    last_index = 0;
    search.reset();
    close_select();
    void load();
  }

  function track(work: Promise<unknown>): void {
    mutation = work
      .then((): void => {
        mutation_error = undefined;
      })
      .catch((error: unknown): void => {
        mutation_error = String(error);
        console.error('[ProteWine] registry edit failed:', error);
      });
  }

  function open_input(title: string, initial: string, save: (value?: any) => void): void {
    const inputData: FormData<MenuItem> = new FormData();
    inputData.setCallback(save);

    last_index = list?.getIndex() || 0;
    client.getPopup().open(PopupNames.INPUT, inputData, {title, value: initial});
  }

  function open_yes_no(title: string, description: string, save: () => void): void {
    const confirmData: FormData<MenuItem> = new FormData();
    confirmData.setCallback(save);

    last_index = list?.getIndex() || 0;
    client.getPopup().open(PopupNames.YES_NO, confirmData, {title, description});
  }

  function open_value_actions(item: RegistryEditorItem): void {
    const info: CoreRegistryQueryValue | undefined = item.info;

    if (!info) {
      return;
    }

    pending_value_item = item;
    select_list_items = value.getList().filter((entry: ValueType): boolean => {
      if (RegistryAction.EDIT_VALUE === entry.value) {
        return info.editable;
      }

      if (RegistryAction.DELETE_VALUE === entry.value) {
        return true;
      }

      return false;
    });

    cancel_select_list_cleanup(select_cleanup);

    tick().then((): void => {
      is_select_list = true;
      select_list?.focus();
    });
  }

  function edit_value(item: RegistryEditorItem): void {
    const info: CoreRegistryQueryValue | undefined = item.info;

    if (!info || !info.editable || null === info.editValue) {
      return;
    }

    const kind: 'string' | 'dword' = 'REG_DWORD' === info.typeName ? 'dword' : 'string';
    const title: string = 'dword' === kind ? 'DWORD value (decimal or 0xHEX)' : 'Text value';

    open_input(title, info.editValue, (result?: any): void => {
      track(api.getRegistry().setValue(current_key, info.name, kind, String(result ?? '')));
    });
  }

  function delete_value(item: RegistryEditorItem): void {
    const info: CoreRegistryQueryValue | undefined = item.info;

    if (!info) {
      return;
    }

    open_yes_no(
      'Delete value?',
      `Delete "${info.name || '(Default)'}" from ${current_key}?`,
      (): void => {
        track(api.getRegistry().deleteValue(current_key, info.name));
      },
    );
  }

  function add_key(): void {
    open_input('New subkey', '', (result?: any): void => {
      track(api.getRegistry().addKey(current_key, String(result ?? '')));
    });
  }

  function add_value(): void {
    open_input('New string value (name=value)', '', (result?: any): void => {
      const {name, value: new_value} = parse_name_value(String(result ?? ''));

      track(api.getRegistry().addValue(current_key, name, new_value));
    });
  }

  function add_dword(): void {
    open_input('New DWORD value (name=number or name=0xHEX)', '', (result?: any): void => {
      const {name, value: new_value} = parse_name_value(String(result ?? ''));

      track(api.getRegistry().setValue(current_key, name, 'dword', new_value));
    });
  }

  function parse_name_value(text: string): {name: string, value: string} {
    const separator: number = text.indexOf('=');

    return {
      name: separator >= 0 ? text.slice(0, separator).trim() : text.trim(),
      value: separator >= 0 ? text.slice(separator + 1) : '',
    };
  }

  function delete_key(): void {
    const parent: string | undefined = parent_path(current_key);

    open_yes_no(
      'Delete key?',
      `Delete ${current_key} and all its subkeys?`,
      (): void => {
        const target: string = current_key;
        const next: string = parent || '';

        track(api.getRegistry().deleteKey(target));
        args.key = next;
        last_index = 0;
      },
    );
  }

  function run_action(action: RegistryAction | undefined): void {
    if (RegistryAction.ADD_KEY === action) {
      add_key();
      return;
    }

    if (RegistryAction.ADD_VALUE === action) {
      add_value();
      return;
    }

    if (RegistryAction.ADD_DWORD === action) {
      add_dword();
      return;
    }

    if (RegistryAction.DELETE_KEY === action) {
      delete_key();
    }
  }

  function run_value_action(action: ValueType): void {
    const item: RegistryEditorItem | undefined = pending_value_item;

    if (!item) {
      return;
    }

    if (RegistryAction.EDIT_VALUE === action.value) {
      edit_value(item);
    } else if (RegistryAction.DELETE_VALUE === action.value) {
      delete_value(item);
    }
  }

  const charWatch = (event: KeyboardPressEvent.KEY_CHAR, char: string): void => {
    if (!client.getPopup().isOpen(PopupNames.REGISTRY) || is_select_list) {
      return;
    }

    search.type(char);
  };

  const keyboardWatch = async (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): Promise<void> => {
    if (!client.getPopup().isOpen(PopupNames.REGISTRY)) {
      return;
    }

    if (KeyboardKey.BACKSPACE === key && search.backspace()) {
      return;
    }

    if (KeyboardKey.ESC === key && search.dismiss()) {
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

    if (KeyboardKey.DOWN === key) {
      if (is_select_list) {
        select_list?.keyDown();
      } else {
        list?.keyDown();
      }
      return;
    }

    if (KeyboardKey.UP === key) {
      if (is_select_list) {
        select_list?.keyUp();
      } else {
        list?.keyUp();
      }
      return;
    }

    if (KeyboardKey.ENTER === key && list) {
      if (is_select_list) {
        const action: ValueType | undefined = select_list?.getItem() as ValueType | undefined;

        if (action) {
          run_value_action(action);
        }
        return;
      }

      const item: RegistryEditorItem = list.getItem() as RegistryEditorItem;

      if (!item) {
        return;
      }

      if ('parent' === item.kind || 'key' === item.kind) {
        if (item.path) {
          navigate(item.path);
        }
        return;
      }

      if ('value' === item.kind) {
        open_value_actions(item);
        return;
      }

      if ('action' === item.kind) {
        run_action(item.action);
      }
      return;
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
      if (is_select_list) {
        close_select();
        return;
      }

      const parent: string | undefined = current_key ? parent_path(current_key) : undefined;

      if (parent) {
        navigate(parent);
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

    api.getNativeKeyboard().open().catch((error: unknown): void => {
      console.error('[ProteWine] on-screen keyboard failed:', error);
    });

    if (!args.key) {
      last_index = 0;
      // Свежий вход из меню не должен показывать ошибку прошлой сессии.
      mutation_error = undefined;
    }

    void (async (): Promise<void> => {
      await mutation;

      if (destroyed) {
        return;
      }

      const pending_error: string | undefined = mutation_error;
      mutation_error = undefined;
      await load();

      if (destroyed) {
        return;
      }

      if (pending_error && !error_message) {
        error_message = pending_error;
      }
    })();
  });

  onDestroy(() => {
    // Ответ незавершённого query/mutation не должен менять общий `args`
    // после размонтирования (например, после удаления ключа с parent).
    destroyed = true;
    load_generation++;
    unbindEvents();
    formData.runCallback();
    api.getNativeKeyboard().close().catch((error: unknown): void => {
      console.error('[ProteWine] on-screen keyboard close failed:', error);
    });
    search.stop();
    cancel_select_list_cleanup(select_cleanup);
  });
</script>

<PopupFrame header_right="Registry" onresize={on_resize} content_style="justify-content: center;">
  {#snippet children()}
    <div style="position: absolute; top: 30px; left: 100px; width: {Math.max(0, viewport_width - 200)}px; height: 50px; background-color: rgba(255,255,255,0.7); padding: 2px; border-radius: 9px; opacity: {is_select_list ? 0.4 : 1};">
      <div style="position: relative; display: flex; align-items: center; width: 100%; height: 100%; background-color: rgba(0,0,0,0.2); padding: 1px 15px; border-radius: 8px;">
        <text style="width: 100%; font-size: 20px; line-height: 30px; color: #ffffff; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">{current_key || 'Registry roots'}</text>
      </div>
    </div>

    {#if data}
      <div style="position: absolute; top: 88px; left: {Math.max(0, (viewport_width - 800) / 2)}px; width: 800px; height: {Math.max(0, viewport_height - 197 - 88)}px;">
        <List
          bind:this={list}
          items={data}
          headersDummy={Math.max(0, Math.trunc((viewport_height - Menu.ITEM_HEIGHT - 88) / (Menu.ITEM_HEIGHT - 20) / 2) - 1)}
          paddingIndent={-30}
          itemSize={Menu.ITEM_HEIGHT - 20}
          itemSpace={40}
          itemCenter={true}
          horizontal={false}
          extendItemClass="vertical-item"
          type={StickerType.ITEM}
          dimInactive={is_select_list}
          hideFooterInactive={is_select_list}
          style="opacity: {data.length > 0 ? 1 : 0};"
        />

        {#if data.length === 0}
          <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; display: flex; justify-content: center; align-items: center; font-size: 20px; line-height: 30px;">
            This key is empty
          </div>
        {/if}
      </div>
    {/if}

    <PopupListSearch {search} />
  {/snippet}

  {#snippet footer()}
    {#if loading}
      <Loader style="margin-top: 10px;" />
    {:else if error_message}
      <text style="font-size: 18px; line-height: 27px; color: #ffd0d0; text-align: center;">{error_message}</text>
    {/if}
  {/snippet}
</PopupFrame>

{#if select_list_items}
  <SelectList
    bind:this={select_list}
    items={select_list_items}
    open={is_select_list}
    headersDummy={Math.trunc((viewport_height - 35) / 35 / 2)}
    paddingIndent={-32}
    background="#259efc"
  />
{/if}
