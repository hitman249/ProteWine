<script lang="ts" module>
  let lastIndex: number = 0;
  let promise: Promise<void> = Promise.resolve();
  /**
   * Подтверждённое удаление: попап пересоздаётся возвратом из YES_NO, поэтому
   * признак «это удаление, а не обычное открытие» живёт в модуле, а не в
   * локальной переменной уничтоженного экземпляра.
   */
  let removal: Promise<void> | undefined;
</script>

<script lang="ts">
  import {onDestroy, onMount, tick} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import List from '../list/List.svelte';
  import SelectList from '../SelectList.svelte';
  import Loader from '../Loader.svelte';
  import {StickerType} from '../stickers/index.ts';
  import {KeyboardKey, KeyboardPressEvent, normalize_key} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import Menu, {type MenuItem} from '../../modules/menu.ts';
  import FormData from '../../models/form-data.ts';
  import Value, {ValueLabels, ValueTypes, DbLayersAction, type ValueType} from '../../modules/value.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {cancel_select_list_cleanup, schedule_select_list_cleanup, type SelectListCleanup} from '../../modules/select-list.ts';
  import {find_prefix_match} from '../../modules/list-search.svelte.ts';
  import type {LayerDatabaseItemType} from '../../../server/modules/layers/layer.ts';
  import type {GpuixEvent, ShadowNode} from 'gpuix-svelte';
  import {focus_element} from 'gpuix-svelte';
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
    /** Переводит фокус с поля поиска на панель, чтобы стрелка влево дошла до окна. */
    focus(): void,
  };

  const api = client.getApi();
  const formData: FormData<MenuItem> = client.getPopup().getData();
  const args: {menu: Menu} = client.getPopup().getArguments();

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let data: LayerDatabaseItemType[] | undefined = $state();
  let input_value: string = $state('');
  let loading: boolean = $state(true);
  /** `dbList().then` не должен трогать попап после размонтирования компонента. */
  let alive: boolean = true;

  const value: Value = new Value({value: 'select', labels: ValueLabels.DB_LAYERS, type: ValueTypes.SELECT});
  let select_list: SelectHandle | undefined = $state();
  let is_select_list: boolean = $state(false);
  let select_list_items: ValueType[] | undefined = $state();
  let input_node: ShadowNode | undefined = $state();
  const select_cleanup: SelectListCleanup = {timer: undefined};

  /**
   * Поле поиска эталона: `.input` — content-box `height: 53px` + `padding: 2px`,
   * то есть 57 px по внешнему краю. GPUI считает `height` как border-box,
   * поэтому обёртка здесь 57 px: 2 px светлой рамки + 1 px тёмной + 50 px
   * input + 1 px тёмной + 3 px светлой снизу. Прежние 53 px срезали нижнюю
   * светлую рамку — снизу border не рисовался.
   */

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  function close_select(): void {
    is_select_list = false;

    // Панель получила фокус при открытии: возвращаем поле поиска, иначе после
    // закрытия ввод в него перестанет работать.
    if (input_node) {
      focus_element(input_node);
    }

    schedule_select_list_cleanup(
      select_cleanup,
      (): boolean => is_select_list,
      (): void => {
        select_list_items = undefined;
      },
    );
  }

  function update_position(search: string): void {
    if (undefined === data || 0 === data.length) {
      return;
    }

    const index: number = find_prefix_match(data, search, (item: LayerDatabaseItemType): string => item.title);

    if (-1 !== index) {
      list?.changeIndex(index, true);
    }
  }

  /**
   * Нативный single-line input привязывает Enter к действию Submit: keydown до
   * JS не доходит, поэтому меню действий открывается из `onsubmit`.
   */
  function input_key(event: GpuixEvent): void {
    const key: KeyboardKey | undefined = normalize_key(event.key);

    if (!key) {
      return;
    }

    if (KeyboardKey.DOWN === key || KeyboardKey.UP === key || KeyboardKey.ESC === key) {
      event.preventDefault();
      keyboardWatch(KeyboardPressEvent.KEY_DOWN, key);
    }
  }

  const keyboardWatch = async (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): Promise<void> => {
    if (!client.getPopup().isOpen(PopupNames.DATABASE)) {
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
    }

    if (KeyboardKey.ENTER === key && list) {
      const item: LayerDatabaseItemType = list.getItem() as LayerDatabaseItemType;

      if (!item) {
        return;
      }

      if (is_select_list) {
        const select: ValueType = select_list?.getItem() as ValueType;

        if (DbLayersAction.ADD_LAYERS === select.value) {
          await api.getLayers().layerAdd(item.id);
          item.present = true;
        } else if (DbLayersAction.REMOVE_LAYERS === select.value) {
          await api.getLayers().layerRemove(item.id);
          item.present = false;
        } else if (DbLayersAction.DB_REMOVE === select.value) {
          const removeFormData: FormData<void> = new FormData();
          const index: number = list.getIndex();

          lastIndex = index - 1 > 0 ? index - 1 : 0;

          removeFormData.setCallback((): void => {
            const pending: Promise<void> = api.getLayers().dbRemove(item.id);
            removal = pending;
            promise = pending;
          });

          removeFormData.setRejectCallback(async (): Promise<void> => {
            lastIndex = index;
          });

          client.getPopup().open(PopupNames.YES_NO, removeFormData, {
            title: `Remove "${item.title}"?`,
            description: `To delete "${item.title}" press the confirmation button.`,
          });
        }

        args.menu.clearLayers();
        close_select();
        return;
      }

      /**
       * Фильтр берёт признак присутствия из элемента (`dbList()` отдаёт его
       * вместе со списком). Раньше здесь стоял `await exist(item.id)`: первый
       * await выносил установку `select_list_items` за пределы кадра события,
       * узел панели создавался сразу со стилем «открыто», `motion` не видел
       * начального `right: -300`, и выезд шёл без анимации, а серверный обход
       * каталогов давал задержку перед появлением меню.
       */
      select_list_items = value.getList().filter((item_value: ValueType): boolean => {
        if (DbLayersAction.ADD_LAYERS === item_value.value) {
          return !item.present;
        }

        if (DbLayersAction.REMOVE_LAYERS === item_value.value) {
          return item.present;
        }

        return true;
      });

      cancel_select_list_cleanup(select_cleanup);

      tick().then((): void => {
        is_select_list = true;
        // Нативный `<input>` поглощает стрелку влево (двигает каретку), поэтому
        // фокус переезжает на панель: LEFT закрывает её через оконный обработчик.
        select_list?.focus();
      });
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
      if (is_select_list) {
        close_select();
        return;
      }

      if (KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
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

    api.getNativeKeyboard().open().catch((error: unknown): void => {
      console.error('[ProteWine] on-screen keyboard failed:', error);
    });

    void (async (): Promise<void> => {
      const pending_removal: Promise<void> | undefined = removal;
      let remove_failed: boolean = false;

      // Неудачное удаление не должно считаться поводом закрыть попап.
      await promise.catch((error: unknown): void => {
        remove_failed = true;
        console.error('[ProteWine] layer database remove failed:', error);
      });

      if (pending_removal && removal === pending_removal) {
        removal = undefined;
      }

      api.getLayers().dbList().then((items: LayerDatabaseItemType[]): void => {
        if (!alive) {
          return;
        }

        data = items;
        loading = false;

        // Удаление последней записи не оставляет попап на пустом списке.
        if (pending_removal && !remove_failed && 0 === items.length) {
          unbindEvents();
          client.getPopup().back();
          return;
        }

        tick().then((): void => {
          list?.changeIndex(lastIndex);
        });
      }).catch((error: unknown): void => {
        if (!alive) {
          return;
        }

        console.error('[ProteWine] layer database load failed:', error);
        loading = false;
      });
    })();
  });

  onDestroy(() => {
    unbindEvents();
    // Поздний `dbList().then` не должен трогать попап после размонтирования.
    alive = false;
    formData.runCallback();
    api.getNativeKeyboard().close().catch((error: unknown): void => {
      console.error('[ProteWine] on-screen keyboard close failed:', error);
    });

    cancel_select_list_cleanup(select_cleanup);
  });
</script>

<PopupFrame header_right="Database" onresize={on_resize} content_style="justify-content: center;">
  {#snippet children()}
    <div style="position: absolute; top: 30px; left: 100px; width: {Math.max(0, viewport_width - 200)}px; height: 57px; background-color: rgba(255,255,255,0.7); padding: 2px; border-radius: 9px; opacity: {is_select_list ? 0.4 : 1};">
      <div style="position: relative; background-color: rgba(0,0,0,0.2); padding: 1px; border-radius: 8px;">
        <input
          autofocus
          {@attach (node: ShadowNode) => (input_node = node)}
          onfocus={() => {
            // Клик по полю во время открытой панели не должен отбирать фокус:
            // иначе LEFT снова уйдёт в нативный input и панель не закроется.
            if (is_select_list) {
              select_list?.focus();
            }
          }}
          value={input_value}
          onchange={(event) => {
            input_value = event.value;
            update_position(input_value);
          }}
          onkeydown={input_key}
          onsubmit={() => {
            client.getSound().playEnter();
            keyboardWatch(KeyboardPressEvent.KEY_DOWN, KeyboardKey.ENTER);
          }}
          style="width: 100%; height: 50px; border-radius: 6px; padding-left: 15px; padding-right: 15px; font-size: 20px; line-height: 30px; border-width: 0; color: #000000; background-color: #ffffff;"
        />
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
          type={StickerType.LAYER}
          dimInactive={is_select_list}
          hideFooterInactive={is_select_list}
          style="opacity: {data.length > 0 ? 1 : 0};"
        />

        <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; display: flex; justify-content: center; align-items: center; font-size: 20px; line-height: 30px; opacity: {data.length > 0 ? 0 : 1};">
          This folder is empty
        </div>
      </div>
    {/if}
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
    paddingIndent={-32}
    background="#259efc"
  />
{/if}
