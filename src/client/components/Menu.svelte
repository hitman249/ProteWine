<script lang="ts">
  import {onDestroy, onMount, tick, flushSync} from 'svelte';
  import Menu, {MenuItem, MenuItemId, MenuItemKind, type MenuItemType} from '../modules/menu.ts';
  import {KeyboardKey, KeyboardPressEvent} from '../modules/keyboard.ts';
  import ListPreloader from './list/ListPreloader.svelte';
  import List from './list/List.svelte';
  import SelectList from './SelectList.svelte';
  import {ValueLabels, type ValueType, GameAction, ManageAction, LayersAction, LayerAction, FileManagerAction} from '../modules/value.ts';
  import Animate from '../modules/animate.ts';
  import {StickerType} from './stickers/index.ts';
  import Popup, {PopupNames} from '../modules/popup.ts';
  import {client} from '../modules/runtime.ts';
  import FormData, {FileManagerMode, GameOperation} from '../models/form-data.ts';
  import type Image from '../models/image.ts';
  import type File from '../models/file.ts';
  import type Config from '../models/config.ts';
  import type {GpuixEvent} from 'gpuix-svelte';
  import {get_background, set_background, commit, exit_fullscreen_to_windowed, is_fullscreen} from 'gpuix-svelte';
  import {SettingsCode} from '../../server/modules/plugins/types.ts';
  import {BusModule, LayersEvent, TaskEvent, TaskType, type BodyBus, type TaskExitEvent} from '../../server/modules/tasks/types.ts';
  import ListMath, {type ListPosition} from './list/list-math.ts';
  import {set_zone, ZoneName, type Rect} from '../modules/overlap.svelte.ts';
  import {set_info_enabled, invalidate_system_info} from '../modules/system-info.svelte.ts';
  import {PhaseName, phases, set_phase} from '../modules/phases.svelte.ts';
  import {ANIMATION_SCALE} from '../modules/animation-scale.ts';
  import {cancel_select_list_cleanup, schedule_select_list_cleanup, type SelectListCleanup} from '../modules/select-list.ts';

  type ListHandle = {
    scrollTo(position: number): void,
    setDirection(value: boolean): void,
    changeIndex(index: number, animated?: boolean): void,
    getIndex(): number,
    setIndex(index: number): void,
    getItem(): unknown,
    hasLeft(): boolean,
    hasRight(): boolean,
    keyDown(): void,
    keyUp(): void,
    getIndexByPosition(position?: number): number,
    getPositionByIndex(index: number): ListPosition,
  };

  type ListPreloaderHandle = {
    update(): void,
    getIndex(): number,
    setIndex(index: number): void,
    changeIndex(index: number): void,
    getItem(): MenuItem | undefined,
    hasLeft(): boolean,
    hasRight(): boolean,
    hasDown(): boolean,
    hasUp(): boolean,
    keyDown(): void,
    keyUp(): void,
    keyLeft(): void,
    keyRight(): void,
    getModel(): MenuItem | undefined,
  };

  /** Флаги строки Layer, которые кладёт в `item.item` `LayersApi.getList()`. */
  type LayerItemState = {active?: boolean, present?: boolean, folder?: string};

  /**
   * Геометрия меню, которую читают и зоны перекрытия: те же числа стоят в
   * `style` и в пропсах `List`, поэтому они вынесены в константы.
   */
  const ROOT_ITEM_SPACE: number = 50;
  const ROOT_PADDING_INDENT: number = -50;
  const ROOT_HEADERS_DUMMY: number = 1;
  const ROOT_LIST_TOP: number = 110;
  /** Сдвиг горизонтального и вертикальных списков при открытии дочернего. */
  const ROOT_LIST_SHIFT: number = 160;
  const SELECT_LIST_WIDTH: number = 300;
  /** Дочерний список гаснет за 0.15 s; снимаем узел после motion, с запасом на последний кадр. */
  const INNER_LIST_CLEANUP_DELAY: number = 150 * ANIMATION_SCALE + 50;

  let {popup, style = ''}: {popup: Popup, style?: string} = $props();

  const menu: Menu = new Menu();

  let horizontalList: ListHandle | undefined = $state();
  let verticalList: Array<ListPreloaderHandle | undefined> = $state([]);
  let innerList: ListPreloaderHandle | undefined = $state();
  let innerListItem: MenuItem | undefined = $state();
  let isInnerList: boolean = $state(false);
  let selectList: {changeIndex(index: number): void, keyDown(): void, keyUp(): void, getItem(): unknown, getIndex(): number} | undefined = $state();
  let isSelectList: boolean = $state(false);
  let selectListItems: ValueType[] | undefined = $state();
  /**
   * Предпросмотр фона: пока список Background прокручивается, выбранный
   * вариант применяется сразу. `original` — активный шейдер на момент
   * открытия списка, его возвращает ESC/LEFT без подтверждения.
   */
  let background_preview_original: string | null = null;
  let background_preview_index: number | undefined = undefined;
  let background_preview_active: boolean = false;
  let items: MenuItem[] = $state(menu.getItems());
  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let imageVersion: number = $state(0);
  let inner_timeout: ReturnType<typeof setTimeout> | undefined;
  /** Очистка закрытой панели выбора и размонтирование дочернего списка — разные таймеры. */
  const select_cleanup: SelectListCleanup = {timer: undefined};

  const animate: Animate = new Animate((value: number): void => horizontalList?.scrollTo(value));

  function on_layout(event: GpuixEvent): void {
    viewport_width = event.width || 0;
    viewport_height = event.height || 0;
  }

  /**
   * Ширина активной колонки в эталоне тоже анимируется (`transition: width 0.2s`):
   * при открытии дочернего списка остаётся 180 px, при списке выбора — 480 px.
   */
  function column_width(active: boolean): string {
    const reserved: number = 180 * Math.max(phases.slide, phases.select) + 300 * phases.select;

    if (!active || reserved === 0) {
      return '100%';
    }

    return `${Math.max(0, viewport_width - reserved)}px`;
  }

  /**
   * Все сдвиги и погасания при раскрытии дочерних списков — CSS-transition в эталоне;
   * здесь их ведут фазы, чтобы промежуточные кадры действительно рисовались.
   */
  $effect((): void => {
    set_phase(PhaseName.SLIDE, isInnerList ? 1 : 0);
    set_phase(PhaseName.HIDE, isInnerList || isSelectList ? 1 : 0);
    set_phase(PhaseName.SELECT, isSelectList ? 1 : 0);
  });

  function select_headers(): number {
    return Math.trunc((viewport_height - 35) / 35 / 2);
  }

  function key_right(): void {
    if (!horizontalList || !horizontalList.hasRight()) {
      return;
    }

    const index: number = horizontalList.getIndex() + 1;
    horizontalList.setDirection(true);
    horizontalList.setIndex(index);
    menu.setCurrentIndex(index);
    animate.set(index * Menu.ROOT_ITEM_WIDTH);
    verticalList[index]?.getItem()?.updateFocusedItem();
    client.getSound().playSelect();
  }

  function key_left(): void {
    if (!horizontalList || !horizontalList.hasLeft()) {
      return;
    }

    const index: number = horizontalList.getIndex() - 1;
    horizontalList.setDirection(false);
    horizontalList.setIndex(index);
    menu.setCurrentIndex(index);
    animate.set(index * Menu.ROOT_ITEM_WIDTH);
    verticalList[index]?.getItem()?.updateFocusedItem();
    client.getSound().playSelect();
  }

  /**
   * Версия раннера, которую меню уже показывало. Первый замер не считается
   * сменой: карточка Info в этот момент собирает тот же снимок сама, и лишний
   * пересбор не должен гасить её на старте.
   */
  let displayed_runner_version: string | undefined;

  export async function updateWineVersion(): Promise<void> {
    const version: string = await client.getApi().getKernel().version();
    const changed: boolean = undefined !== displayed_runner_version && displayed_runner_version !== version;

    displayed_runner_version = version;

    /**
     * `MenuItem.description` — обычное поле класса, не `$state`. Svelte видит
     * новые значения только когда меняется идентичность объекта пункта,
     * поэтому одного `setDescription()` + `update()` (тот же объект в массиве)
     * недостаточно: подпись «Runner change» оставалась старой до пересоздания
     * списка. Перезагрузка раздела Prefix дёшева (пункты статические) и даёт
     * новые `MenuItem`, после чего версия действительно перерисовывается.
     */
    const prefix: MenuItem | undefined = menu.getColumn(MenuItemId.PREFIX);

    if (prefix) {
      await prefix.reload();
    }

    menu.setWineVersion(version);

    if (changed) {
      // Установлен другой Wine/Proton: снимок карточки Info должен собраться заново.
      invalidate_system_info();
    }

    await tick();
    verticalList[1]?.update();
  }

  const tasks = client.getApi().getTasks();

  /**
   * Завершение задачи `repositories` — это установка или смена Wine/Proton.
   * Событие приходит независимо от попапа выполнения: пользователь может
   * закрыть прогресс раньше окончания распаковки, и единственный колбэк формы
   * прочитал бы прежнюю версию. Слушатель в меню обновляет строку
   * `Runner change` сразу после фактического завершения установки.
   */
  const on_task_exit = (event: TaskEvent.EXIT, data: TaskExitEvent): void => {
    if (TaskType.REPOSITORIES !== data.type) {
      return;
    }

    updateWineVersion().catch((error: unknown): void => {
      console.error('[ProteWine] runner version failed:', error);
    });
  };

  /**
   * Автослой меняет список Layers внутри попапа выполнения, поэтому кэш
   * `LAYERS_LIST` и счётчик колонки обновляются через шину заданий. Без этого
   * новый слой был бы виден только после перезапуска приложения.
   */
  const on_task_bus = (event: TaskEvent.BUS, body: BodyBus): void => {
    if (BusModule.LAYERS !== body.module || LayersEvent.CHANGED !== body.event) {
      return;
    }

    menu.clearLayers();

    updateLayerCount().catch((error: unknown): void => {
      console.error('[ProteWine] layer count failed:', error);
    });
  };

  /**
   * Правый край горизонтальной полосы корневых пунктов. При прокрутке вправо
   * пункты уезжают влево, поэтому край считается по `scroll = 0`: у последнего
   * из четырёх пунктов он равен 900 px.
   */
  const ROOT_ITEMS_MATH: ListMath = new ListMath({
    itemSize: Menu.ROOT_ITEM_WIDTH,
    itemSpace: ROOT_ITEM_SPACE,
    headersDummy: ROOT_HEADERS_DUMMY,
    paddingIndent: ROOT_PADDING_INDENT,
    itemCenter: true,
  });

  const root_items_zone: Rect = $derived({
    x: 0,
    y: ROOT_LIST_TOP,
    width: Math.max(0, Math.min(
      viewport_width,
      ROOT_ITEMS_MATH.getPositionByIndex(items.length, 0, true, viewport_width).position
        + Menu.ROOT_ITEM_WIDTH
        - ROOT_LIST_SHIFT * phases[PhaseName.SLIDE],
    )),
    height: Menu.ROOT_ITEM_HEIGHT,
  });

  /** Панель выбора выезжает из-за правой кромки; пока она в кадре, угол занят. */
  const select_list_zone: Rect | undefined = $derived.by((): Rect | undefined => {
    if (!isSelectList && 0 >= phases[PhaseName.SELECT]) {
      return undefined;
    }

    return {
      x: Math.max(0, viewport_width - SELECT_LIST_WIDTH),
      y: 0,
      width: SELECT_LIST_WIDTH,
      height: viewport_height,
    };
  });

  $effect((): void => {
    set_zone(ZoneName.MENU_ROOT_ITEMS, root_items_zone);
    set_zone(ZoneName.SELECT_LIST, select_list_zone);
  });

  export async function updateLayerCount(): Promise<void> {
    await menu.updateLayerCount();
  }

  /**
   * Закрывает дочерний список после исчезновения его данных (удаление
   * последней игры/слоя). Пустой список не должен оставаться открытым:
   * колонка возвращается к обычному виду меню.
   */
  function close_inner_list(): void {
    if (!isInnerList) {
      return;
    }

    if (inner_timeout) {
      clearTimeout(inner_timeout);
      inner_timeout = undefined;
    }

    menu.backFocus();
    isInnerList = false;

    tick().then((): void => {
      inner_timeout = setTimeout((): void => {
        innerListItem = undefined;
        inner_timeout = undefined;
      }, INNER_LIST_CLEANUP_DELAY);
    });
  }

  async function refresh_inner_list(): Promise<void> {
    if (!innerListItem) {
      return;
    }

    await innerListItem.reload();

    // Удаление последнего пункта не должно оставлять открытой пустую колонку.
    if (0 === innerListItem.getItems().length) {
      close_inner_list();
      return;
    }

    innerList?.update();
  }

  /**
   * Замена постера/иконки: сервер пишет картинку под новым именем, затем
   * строка Manage перезагружается и получает актуальный путь. Ошибку нельзя
   * глотать: без неё попап молча закрывался, а картинка оставалась прежней.
   */
  async function apply_image(item: MenuItem, image: Image, type: 'poster' | 'icon'): Promise<void> {
    try {
      await client.getApi().getGames().updateImage(image.toObject(), item.id, type);
    } catch (error: unknown) {
      console.error(`[ProteWine] ${type} update failed:`, error);
      return;
    }

    imageVersion++;
    menu.clearGames();
    await refresh_inner_list();
  }

  /**
   * Открывает панель выбора действий. Узел панели монтируется закрытым
   * (`right: -300`) через `flushSync()` + `commit()` до `isSelectList = true`,
   * поэтому следующий коммит меняет только `open` и панель выезжает из-за
   * правой кромки. Начальное положение теперь есть и в `motion.initial`
   * `SelectList`, поэтому выезд сохраняется даже после размонтирования панели.
   *
   * Раньше здесь стоял `await tick()`: для строк Layers перед ним был серверный
   * `dbExist()`, из-за которого узел создавался вне кадра события и сразу
   * открытым — отсюда задержка и пропавшая анимация.
   */
  function show_select(item: MenuItem): void {
    // Закрытая панель могла ждать размонтирования. Открытие отменяет очистку:
    // иначе таймер убрал бы уже выехавшую панель на середине хода.
    cancel_select_list_cleanup(select_cleanup);

    flushSync();
    commit();

    tick().then((): void => {
      if (selectList) {
        if (MenuItemId.LAYERS_ADD === item.id || MenuItemKind.LAYERS === item.item?.type) {
          selectList.changeIndex(0);
        } else {
          background_preview_start(item);
          selectList.changeIndex(item.value.getIndexValue());
        }
      }

      isSelectList = true;
    });
  }

  async function openSelect(item: MenuItem): Promise<void> {
    if (ValueLabels.MANAGE === item.template) {
      const config: Config = item.item as Config;

      selectListItems = item.value.getList().filter((value: ValueType): boolean => {
        if (ManageAction.DESKTOP_LINK === value.value) {
          return 0 === config.desktopIcons.length;
        }

        if (ManageAction.REMOVE_DESKTOP_LINK === value.value) {
          return 0 < config.desktopIcons.length;
        }

        if (ManageAction.MENU_LINK === value.value) {
          return 0 === config.menuIcons.length;
        }

        if (ManageAction.REMOVE_MENU_LINK === value.value) {
          return 0 < config.menuIcons.length;
        }

        if (ManageAction.STEAM_LINK === value.value) {
          return !config.steamIcons;
        }

        if (ManageAction.REMOVE_STEAM_LINK === value.value) {
          return config.steamIcons;
        }

        return true;
      });
    } else if (MenuItemKind.UPDATE === item.item?.type) {
      selectListItems = item.value.getList().filter((value: ValueType): boolean => FileManagerAction.INSTALL === value.value);
    } else if (MenuItemKind.LAYERS === item.item?.type) {
      /**
       * `present` приехал вместе со списком (`LayersApi.getList()`), поэтому фильтр
       * считается синхронно в кадре события: серверного `dbExist()` в пути
       * открытия нет.
       */
      const layer_item: LayerItemState = (item.item || {}) as LayerItemState;

      selectListItems = item.value.getList().filter((value: ValueType): boolean => {
        if (LayerAction.ENABLE === value.value) {
          return !Boolean(layer_item.active);
        }

        if (LayerAction.DISABLE === value.value) {
          return Boolean(layer_item.active);
        }

        if (LayerAction.ADD_DB === value.value) {
          return !Boolean(layer_item.present);
        }

        if (LayerAction.REMOVE_DB === value.value) {
          return Boolean(layer_item.present);
        }

        return true;
      });
    } else if (MenuItemId.LAYERS_ADD === item.id) {
      const isProcessed: boolean = await client.getApi().getLayers().isProcessed();

      selectListItems = item.value.getList().filter((value: ValueType): boolean => {
        if (LayersAction.CREATE === value.value) {
          return !isProcessed;
        }

        if (LayersAction.SAVE === value.value) {
          return isProcessed;
        }

        if (LayersAction.CANCEL === value.value) {
          return isProcessed;
        }

        return true;
      });
    } else {
      selectListItems = item.value.getList();
    }

    show_select(item);
  }

  /**
   * Предпросмотр фона при прокрутке списка Background. Анимация списка
   * подсвечивает промежуточные пункты, поэтому применяется именно тот,
   * который сейчас виден под курсором.
   */
  function on_select_scroll(activeIndex: number): void {
    if (!isSelectList) {
      return;
    }

    const item: MenuItem = menu.getFocusedItem();

    if (SettingsCode.BACKGROUND !== item?.id) {
      return;
    }

    if (background_preview_index === activeIndex) {
      return;
    }

    const value: ValueType | undefined = selectListItems?.[activeIndex];

    if (!value) {
      return;
    }

    background_preview_index = activeIndex;
    apply_background(String(value.value));
  }

  function apply_background(value: string): void {
    try {
      set_background(value);
    } catch (error: unknown) {
      console.error('[ProteWine] background switch failed:', error);
    }
  }

  function background_preview_start(item: MenuItem): void {
    if (SettingsCode.BACKGROUND !== item.id) {
      return;
    }

    background_preview_original = get_background();
    background_preview_index = item.value.getIndexValue();
    background_preview_active = true;
  }

  function background_preview_stop(revert: boolean): void {
    if (!background_preview_active) {
      return;
    }

    if (revert && null !== background_preview_original) {
      apply_background(background_preview_original);
    }

    background_preview_original = null;
    background_preview_index = undefined;
    background_preview_active = false;
  }

  /**
   * Размонтирует панель после закрытия. Повторное открытие отменяет очистку
   * (`show_select`), а если она уже поставлена — таймер не трогает открытую
   * панель: движение продолжается с текущего видимого места.
   */
  function closeSelect(revert_background: boolean = true): void {
    background_preview_stop(revert_background);
    isSelectList = false;

    schedule_select_list_cleanup(
      select_cleanup,
      (): boolean => isSelectList,
      (): void => {
        selectListItems = undefined;
      },
    );
  }

  function closeSelectLater(): void {
    background_preview_stop(true);
    isSelectList = false;

    schedule_select_list_cleanup(
      select_cleanup,
      (): boolean => isSelectList,
      (): void => {
        selectListItems = undefined;
      },
      (): void => {
        if (popup.isOpen(PopupNames.RUN_GAME)) {
          popup.back();
        }
      },
    );
  }

  const keyboardWatch = async (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey, source?: GpuixEvent): Promise<void> => {
    const api = client.getApi();

    // Геймпад L1/R1 приходит синтетическими PAGE_UP/PAGE_DOWN: в меню они
    // по-прежнему переключают колонки, а физические Page Up/Down не трогают.
    if (!source && KeyboardKey.PAGE_UP === key) {
      key = KeyboardKey.LEFT;
    }

    if (!source && KeyboardKey.PAGE_DOWN === key) {
      key = KeyboardKey.RIGHT;
    }

    if (KeyboardKey.DOWN === key) {
      if (isSelectList) {
        selectList?.keyDown();
        return;
      }

      if (isInnerList) {
        innerList?.keyDown();
        innerList?.getItem()?.updateFocusedItem();
        return;
      }

      const list: ListPreloaderHandle | undefined = verticalList[horizontalList?.getIndex() || 0];

      if (list) {
        list.keyDown();
        list.getItem()?.updateFocusedItem();
      }
    }

    if (KeyboardKey.UP === key) {
      if (isSelectList) {
        selectList?.keyUp();
        return;
      }

      if (isInnerList) {
        innerList?.keyUp();
        innerList?.getItem()?.updateFocusedItem();
        return;
      }

      const list: ListPreloaderHandle | undefined = verticalList[horizontalList?.getIndex() || 0];

      if (list) {
        list.keyUp();
        list.getItem()?.updateFocusedItem();
      }
    }

    if (KeyboardKey.LEFT === key) {
      if (isInnerList || isSelectList) {
        key = KeyboardKey.ESC;
      } else {
        key_left();
      }
    }

    if (KeyboardKey.RIGHT === key) {
      if (isInnerList || isSelectList) {
        const item: MenuItem = menu.getFocusedItem();

        if (ValueLabels.OPERATION === item.template) {
          key = KeyboardKey.ENTER;
          client.getSound().playEnter();
        } else {
          if (isInnerList && !isSelectList) {
            if (!item?.value) {
              return;
            }

            client.getSound().playSelect();
            await openSelect(item);
          }

          return;
        }
      } else {
        key_right();
      }
    }

    if (KeyboardKey.ENTER === key) {
      const list: ListPreloaderHandle | undefined = verticalList[horizontalList?.getIndex() || 0];

      if (!list || !list.getItem()) {
        return;
      }

      const item: MenuItem = menu.getFocusedItem();
      const formData: FormData<MenuItem> = new FormData(item);

      if (item?.popup) {
        const blockExit: boolean = [MenuItemId.CONFIG, MenuItemId.GAMEPAD, MenuItemId.DGVOODOO2].some((id: MenuItemId): boolean => id === item.id);

        if (PopupNames.DATABASE === item?.popup) {
          formData.setCallback((): Promise<void> => updateLayerCount());
        } else if (PopupNames.WINETRICKS === item.popup) {
          // Wine → Winetricks больше не идёт через `GameOperation`: попап
          // выбирает действие по `formData.getOperation()`, и без операции
          // список действий оставался пустым.
          formData.setOperation(GameOperation.WINETRICKS);
        } else if (
          PopupNames.REGISTRY !== item.popup
          && PopupNames.GAMEPAD_MAPPING !== item.popup
          && PopupNames.STREAM_HOST !== item.popup
          && PopupNames.STREAM_CLIENT !== item.popup
        ) {
          /**
           * Закрытие редактора реестра не меняет runner. `updateWineVersion()`
           * при пустом кеше запускает `wine --version` и поднимает wineserver
           * уже после записи реестра — этого в редакторе не нужно.
           */
          formData.setCallback((): Promise<void> => updateWineVersion());
        }

        popup.open(item?.popup, formData, {blockExit, menu});

        if (MenuItemId.CONFIG === item.id) {
          await api.getKernel().config();
        } else if (MenuItemId.GAMEPAD === item.id) {
          await api.getKernel().gamepad();
        } else if (MenuItemId.DGVOODOO2 === item.id) {
          await api.getKernel().dgVoodoo2();
        }

        return;
      } else if (item?.hasItems()) {
        if (inner_timeout) {
          clearTimeout(inner_timeout);
          inner_timeout = undefined;
        }

        innerListItem = item;
        isInnerList = true;
      } else if (item.value) {
        if (selectListItems) {
          let config: Config | undefined;
          const value: ValueType = selectList?.getItem() as ValueType;

          item.value.setValue(value.value);

          if (SettingsCode.BACKGROUND === item.id) {
            // Предпросмотр уже мог оставить другой шейдер из-за незавершённой
            // анимации списка: фиксируем именно выбранный вариант.
            apply_background(String(value.value));
            await api.getSettings().set(item.id, value.value);
            background_preview_stop(false);
            menu.clearPrefixPlugins();
            await refresh_inner_list();
            closeSelect();
            return;
          }

          if (SettingsCode.INFO === item.id) {
            // UI-настройка: не переустанавливает плагины и не трогает prefix.
            await api.getSettings().set(item.id, value.value);
            set_info_enabled(Boolean(value.value));
            menu.clearPrefixPlugins();
            await refresh_inner_list();
            closeSelect();
            return;
          }

          if (SettingsCode.AUTO_LAYERS === item.id) {
            // Режим меняет состав Layers: при Enable ручная сессия `Add layer`
            // скрывается, при Disable — возвращается. Колонку перезагружаем,
            // чтобы её `MenuItem` пересобрались из нового значения settings.json.
            await api.getSettings().set(item.id, value.value);
            menu.clearPrefixPlugins();
            await refresh_inner_list();

            const layers_column: MenuItem | undefined = menu.getColumn(MenuItemId.LAYERS);

            if (layers_column) {
              await layers_column.reload();

              // Индекс мог указывать на скрытый `Add layer`: после перезагрузки
              // прижимаем его к последней существующей строке, иначе список
              // остался бы без выбранного пункта.
              const index: number = Math.max(0, Math.min(
                layers_column.getCurrentIndex(),
                layers_column.getItems().length - 1,
              ));

              layers_column.setCurrentIndex(index);
              verticalList[2]?.update();
              verticalList[2]?.changeIndex(index);
            }

            closeSelect();
            return;
          }

          if (SettingsCode.MENU_SOUNDS === item.id) {
            // Настройка живёт только в UI: мгновенно применяем режим к
            // клиентскому проигрывателю, prefix не трогаем.
            await api.getSettings().set(item.id, value.value);
            client.getSound().setEnabled(Boolean(value.value));
            menu.clearPrefixPlugins();
            await refresh_inner_list();
            closeSelect();
            return;
          }

          if (SettingsCode.PROTEWINE_INPUT === item.id) {
            // Ремаппинг в играх: пересобираем SDL-файл, WineBus-реестр и
            // steam.sh, не переустанавливая плагины и не трогая управление
            // геймпадом в меню ProteWine.
            await api.getSettings().set(item.id, value.value);

            try {
              await api.getGamepads().applySettings();
            } catch (error: unknown) {
              console.error('[ProteWine] gamepad input setting apply failed:', error);
            }

            menu.clearPrefixPlugins();
            await refresh_inner_list();
            closeSelect();
            return;
          }

          if (-1 !== menu.getFpsKeys().indexOf(item.id)) {
            // Настройка MangoHud: сохраняем в settings.json и перезагружаем
            // колонку, чтобы пункт показал выбранное значение.
            await api.getFps().set(item.id, value.value);
            menu.clearFpsSettings();
            await refresh_inner_list();
            closeSelect();
            return;
          }

          if (-1 !== menu.getPluginsKeys().indexOf(item.id)) {
            await api.getSettings().set(item.id, value.value);
            menu.clearPrefixPlugins();
            await refresh_inner_list();
            closeSelect();

            formData.setOperation(GameOperation.DEBUG);
            popup.open(PopupNames.EXECUTING, formData);

            api.getPlugins().install().then((): void => {
              // Установка могла добавить DXVK/VKD3D/D7VK/GXVK: карточка Info
              // должна показать их версии, а не снимок до установки.
              invalidate_system_info();
              // Пункт dgVoodoo2 в Prefix → Wine зависит от наличия
              // dgVoodooCpl.exe в prefix: после установки плагина обновляем кэш.
              menu.clearPrefixWine();

              if (popup.isOpen(PopupNames.EXECUTING)) {
                popup.back();
              }
            });

            return;
          }

          if (MenuItemId.RESET === item.id) {
            if (value.value) {
              closeSelect();
              // Prefix пересоздаётся: dgVoodooCpl.exe из старого ProgramData
              // исчезнет, поэтому кэш Prefix → Wine нельзя оставлять прежним.
              menu.clearPrefixWine();
              api.getPrefix().refresh().catch((error: unknown): void => {
                console.error('[ProteWine] prefix refresh failed:', error);
              });
              formData.setOperation(GameOperation.PREFIX);
              // Новый prefix ставит включённые плагины заново: после создания
              // карточка Info должна пересобраться, даже если раннер тот же.
              formData.setCallback((): void => {
                updateWineVersion().catch((error: unknown): void => {
                  console.error('[ProteWine] runner version failed:', error);
                });
                invalidate_system_info();
              });
              popup.open(PopupNames.EXECUTING, formData);
            } else {
              closeSelect();
            }
          }

          if (MenuItemId.EXIT === item.id) {
            if (value.value) {
              closeSelect();
              await api.getSystem().appExit();
            } else {
              closeSelect();
            }
          }

          if (MenuItemId.LAYERS_ADD === item.id) {
            if (LayersAction.CREATE === value.value) {
              popup.open(PopupNames.EXECUTING, formData);
              api.getLayers().layerBefore().catch((error: unknown): void => {
                console.error('[ProteWine] layer session start failed:', error);
              });
            } else if (LayersAction.SAVE === value.value) {
              popup.open(PopupNames.EXECUTING, formData);
              api.getLayers().layerAfter().then(async (): Promise<void> => {
                menu.clearLayers();
                await updateLayerCount();
              }).catch((error: unknown): void => {
                console.error('[ProteWine] layer save failed:', error);
              });
            } else if (LayersAction.CANCEL === value.value) {
              await api.getLayers().cancel();
            }

            closeSelect();
            return;
          }

          if (MenuItemKind.LAYERS === item.item?.type) {
            if (LayerAction.VIEW === value.value) {
              const root: string | undefined = (item.item as LayerItemState | undefined)?.folder;

              if (root) {
                formData.setFileManagerMode(FileManagerMode.VIEW);
                formData.setFileManagerRootPath(root);
                popup.open(PopupNames.FILE_MANAGER, formData, {menu, path: root});
              }
            } else if (LayerAction.TITLE === value.value) {
              formData.setCallback(async (text: string): Promise<void> => {
                await api.getLayers().updateTitle(item.id, text);
                menu.clearLayers();
                await refresh_inner_list();
              });

              popup.open(PopupNames.INPUT, formData, {title: 'Title', value: item.title});
            } else if (LayerAction.ADD_DB === value.value) {
              await api.getLayers().dbAdd(item.id);
              menu.clearLayers();
              await refresh_inner_list();
            } else if (LayerAction.REMOVE_DB === value.value) {
              await api.getLayers().dbRemove(item.id);
              menu.clearLayers();
              await refresh_inner_list();
            } else if (LayerAction.ENABLE === value.value) {
              await api.getLayers().updateActive(item.id, true);
              menu.clearLayers();
              await refresh_inner_list();
            } else if (LayerAction.DISABLE === value.value) {
              await api.getLayers().updateActive(item.id, false);
              menu.clearLayers();
              await refresh_inner_list();
            } else if (LayerAction.REMOVE === value.value) {
              formData.setCallback(async (): Promise<void> => {
                await api.getLayers().remove(item.id);
                menu.clearLayers();
                innerListItem?.setCurrentIndex(0);
                await refresh_inner_list();
                await updateLayerCount();
              });

              popup.open(PopupNames.YES_NO, formData, {
                title: `Remove "${item.title}"?`,
                description: `To delete "${item.title}" press the confirmation button.`,
              });
            }

            closeSelect();
            return;
          }

          if (MenuItemKind.UPDATE === item.item?.type) {
            // Плагинные обновления ставятся через `installPlugins`, который
            // при Auto Layers оборачивается слоем; помечаем попап, чтобы его
            // не приняли за ручную сессию Layers.
            popup.open(PopupNames.EXECUTING, formData, {autoLayers: true});
            api.getUpdate().update(item.id).then(async (): Promise<void> => {
              menu.clearUpdates();
              // Обновлённый графический компонент должен попасть в карточку Info.
              invalidate_system_info();

              const model: MenuItem | undefined = items[horizontalList?.getIndex() || 0];

              if (model) {
                await model.reload();
                verticalList[horizontalList?.getIndex() || 0]?.update();
              }

              items = items.slice();
              closeSelect();

              if (popup.isOpen(PopupNames.EXECUTING)) {
                popup.back();
              }
            }).catch((error: unknown): void => {
              console.error('[ProteWine] update failed:', error);
            });
          }

          if (ValueLabels.GAME === item.template) {
            if (GameAction.RUN === value.value) {
              popup.open(PopupNames.RUN_GAME, formData);
            } else if (GameAction.RUN_STREAM === value.value) {
              // Play & Stream: игра запускается с видимым окном Host-панели,
              // а попап поднимает сессию захвата и WebRTC.
              formData.setAdditionalData({stream: true});
              popup.open(PopupNames.STREAM_HOST, formData);
            } else if (GameAction.RUN_FPS === value.value) {
              // Флаг едет в попап запуска: `runById()` поставит MangoHud и
              // включит его окружение согласно FPS Mode из настроек игры.
              formData.setAdditionalData({fps: true});
              popup.open(PopupNames.RUN_GAME, formData);
            } else if (GameAction.DEBUG === value.value) {
              formData.setOperation(GameOperation.DEBUG);
              popup.open(PopupNames.EXECUTING, formData);
            } else if (GameAction.INFO === value.value) {
              popup.open(PopupNames.INFO, formData);
            }

            return;
          }

          if (ValueLabels.MANAGE === item.template) {
            if (ManageAction.SETTINGS === value.value) {
              popup.open(PopupNames.CONFIG, formData);
            } else if (ManageAction.EDIT_ENV === value.value) {
              formData.setCallback(async (text: string): Promise<void> => {
                await api.getGames().updateEnv(item.id, text);
              });

              const env = await api.getGames().getEnv(item.id);
              popup.open(PopupNames.ENV, formData, {path: env.path, value: env.value});
            } else if (ManageAction.CHANGE_POSTER === value.value) {
              formData.setCallback((image: Image): Promise<void> => apply_image(item, image, 'poster'));

              popup.open(PopupNames.GALLERY, formData, 'poster');
            } else if (ManageAction.CHANGE_ICON === value.value) {
              formData.setCallback((image: Image): Promise<void> => apply_image(item, image, 'icon'));

              popup.open(PopupNames.GALLERY, formData, 'icon');
            } else if (ManageAction.CHANGE_EXE === value.value) {
              formData.setCallback(async (file: File): Promise<void> => {
                await api.getGames().updateExe(item.id, file.getPath());
                menu.clearGames();
                await refresh_inner_list();
              });

              formData.setFileManagerExecutable(true);
              formData.setOperation(GameOperation.SELECT_EXE);
              formData.setFileManagerRootPath(await api.getAppFolders().getGamesDir());
              popup.open(PopupNames.FILE_MANAGER, formData);
            } else if (ManageAction.CHANGE_WORK_DIR === value.value) {
              formData.setCallback(async (file: File): Promise<void> => {
                await api.getGames().updateWorkDir(item.id, file.getPath());
                menu.clearGames();
                await refresh_inner_list();
              });

              formData.setOperation(GameOperation.SELECT_DIRECTORY);
              formData.setFileManagerRootPath(await api.getAppFolders().getGamesDir());
              popup.open(PopupNames.FILE_MANAGER, formData);
            } else if (ManageAction.CHANGE_ARGUMENTS === value.value) {
              formData.setCallback(async (text: string): Promise<void> => {
                await api.getGames().updateArguments(item.id, text);
                menu.clearGames();
                await refresh_inner_list();
              });

              config = await api.getGames().getById(item.id);
              popup.open(PopupNames.INPUT, formData, {title: 'Arguments', value: config?.arguments || ''});
            } else if (ManageAction.CHANGE_TITLE === value.value) {
              formData.setCallback(async (text: string): Promise<void> => {
                await api.getGames().updateTitle(item.id, text);
                menu.clearGames();
                await refresh_inner_list();
              });

              config = await api.getGames().getById(item.id);
              popup.open(PopupNames.INPUT, formData, {title: 'Title', value: config?.title || ''});
            } else if (ManageAction.REMOVE_GAME === value.value) {
              formData.setCallback(async (): Promise<void> => {
                await api.getGames().removeById(item.id);
                menu.clearGames();
                innerListItem?.setCurrentIndex(0);
                await refresh_inner_list();
              });

              popup.open(PopupNames.YES_NO, formData, {
                title: 'Remove game link',
                description: `To delete the game link "${item.title}" press the confirmation button.`,
              });
              closeSelect();
            } else if (ManageAction.DESKTOP_LINK === value.value) {
              formData.setCallback(async (): Promise<void> => {
                await api.getGames().createIcon(item.id, false);
                menu.clearGames();
                await refresh_inner_list();
              });

              popup.open(PopupNames.YES_NO, formData, {
                title: 'Creating desktop link',
                description: `To create an "${item.title}" link on desktop, press the confirmation button`,
              });
              closeSelect();
            } else if (ManageAction.REMOVE_DESKTOP_LINK === value.value) {
              formData.setCallback(async (): Promise<void> => {
                await api.getGames().removeIcon(item.id, false);
                menu.clearGames();
                await refresh_inner_list();
              });

              popup.open(PopupNames.YES_NO, formData, {
                title: 'Removing desktop link',
                description: `To remove an "${item.title}" link on desktop, press the confirmation button`,
              });
              closeSelect();
            } else if (ManageAction.MENU_LINK === value.value) {
              formData.setCallback(async (): Promise<void> => {
                await api.getGames().createIcon(item.id, true);
                menu.clearGames();
                await refresh_inner_list();
              });

              popup.open(PopupNames.YES_NO, formData, {
                title: 'Creating system menu link',
                description: `To create an "${item.title}" link on system menu, press the confirmation button`,
              });
              closeSelect();
            } else if (ManageAction.REMOVE_MENU_LINK === value.value) {
              formData.setCallback(async (): Promise<void> => {
                await api.getGames().removeIcon(item.id, true);
                menu.clearGames();
                await refresh_inner_list();
              });

              popup.open(PopupNames.YES_NO, formData, {
                title: 'Removing system menu link',
                description: `To remove an "${item.title}" link on system menu, press the confirmation button`,
              });
              closeSelect();
            } else if (ManageAction.STEAM_LINK === value.value) {
              formData.setCallback(async (): Promise<void> => {
                await api.getGames().createSteamIcon(item.id);
                menu.clearGames();
                await refresh_inner_list();
              });

              popup.open(PopupNames.YES_NO, formData, {
                title: 'Creating Steam link',
                description: `To create an "${item.title}" link on Steam, press the confirmation button`,
              });
              closeSelect();
            } else if (ManageAction.REMOVE_STEAM_LINK === value.value) {
              formData.setCallback(async (): Promise<void> => {
                await api.getGames().removeSteamIcon(item.id);
                menu.clearGames();
                await refresh_inner_list();
              });

              popup.open(PopupNames.YES_NO, formData, {
                title: 'Removing Steam link',
                description: `To remove an "${item.title}" link on Steam, press the confirmation button`,
              });
              closeSelect();
            }
          }
        } else {
          await openSelect(item);
        }
      } else if (ValueLabels.OPERATION === item.template) {
        const operation: GameOperation = item.id as GameOperation;

        formData.setOperation(operation);

        if (GameOperation.IMPORT_LINK === operation) {
          popup.open(PopupNames.FIND_LINKS, formData);
        } else {
          formData.setFileManagerExecutable(true);
          popup.open(PopupNames.FILE_MANAGER, formData);
        }

        return;
      } else if (MenuItemId.FPS_TEST === item.id) {
        // Отдельное Vulkan-окно Test открывает сервер; ошибка установки
        // MangoHud не должна глотаться молча. Полноэкранное состояние меню
        // переносится на Test-окно, чтобы предпросмотр шёл на весь экран.
        api.getFps().test(true === is_fullscreen()).catch((error: unknown): void => {
          console.error('[ProteWine] FPS test failed:', error);
        });
      }
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key) {
      if (isSelectList) {
        closeSelectLater();
        return;
      }

      if (popup.isOpen()) {
        popup.back();
        return;
      }

      if (isInnerList) {
        close_inner_list();
        return;
      }

      // Ни один слой меню не открыт: Esc выводит окно из fullscreen.
      if (KeyboardKey.ESC === key && true === is_fullscreen()) {
        exit_fullscreen_to_windowed();
      }
    }
  };

  export function bindEvents(): void {
    client.getKeyboard().on(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  export function unbindEvents(): void {
    client.getKeyboard().off(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  export function getMenu(): Menu {
    return menu;
  }

  onMount(() => {
    bindEvents();
    tasks.on(TaskEvent.EXIT, on_task_exit);
    tasks.on(TaskEvent.BUS, on_task_bus);
    animate.setOffset(0);
    updateWineVersion().catch((error: unknown): void => console.error('[ProteWine] runner version failed:', error));
    updateLayerCount().catch((error: unknown): void => console.error('[ProteWine] layer count failed:', error));
    /**
     * Games/Manage грузятся лениво при первом открытии раздела (~1 s: проверка
     * иконок и Steam-ярлыков каждого конфига, каждый `await core.fs.*` ждёт
     * следующего тика кадра). Предзагрузка на старте делает первое открытие
     * таким же мгновенным, как повторное.
     */
    menu.preloadGames().catch((error: unknown): void => console.error('[ProteWine] games preload failed:', error));
  });

  onDestroy(() => {
    unbindEvents();
    tasks.off(TaskEvent.EXIT, on_task_exit);
    tasks.off(TaskEvent.BUS, on_task_bus);
    animate.stop();
    cancel_select_list_cleanup(select_cleanup);

    if (inner_timeout) {
      clearTimeout(inner_timeout);
    }
  });
</script>

<div
  class="content"
  style="position: relative; width: 100%; height: 100%; {style}"
  onlayout={on_layout}
>
  <div
    class="horizontal-list"
    style="position: absolute; top: {ROOT_LIST_TOP}px; left: {-ROOT_LIST_SHIFT * phases.slide}px; width: 100%; height: {Menu.ROOT_ITEM_HEIGHT}px;"
  >
    <List
      bind:this={horizontalList}
      {items}
      horizontal={true}
      itemSize={Menu.ROOT_ITEM_WIDTH}
      itemSpace={ROOT_ITEM_SPACE}
      itemCenter={true}
      paddingIndent={ROOT_PADDING_INDENT}
      extendItemClass="horizontal-item"
      type={StickerType.MENU}
      fadeInactive={phases.hide}
    />
  </div>

  <div
    class="vertical-lists"
    style="position: absolute; top: 0; left: {-ROOT_LIST_SHIFT * phases.slide}px; width: 100%; height: 100%; overflow: hidden;"
  >
    {#if horizontalList}
      {#each items as item, index (item.id)}
        {@const state: ListPosition = horizontalList.getPositionByIndex(index + 1)}
        <ListPreloader
          bind:this={verticalList[index]}
          model={item}
          left={state.position - 40}
          style="opacity: {state.percent / 100};"
          current={state.active}
          delta={-50}
          headersDummy={ROOT_HEADERS_DUMMY}
          paddingIndent={0}
          itemCenter={false}
          horizontal={false}
          itemSize={Menu.ITEM_HEIGHT}
          itemSpace={Menu.ROOT_ITEM_HEIGHT}
          extendItemClass="vertical-item"
          type={StickerType.ITEM}
          width={column_width(state.active)}
          dimInactive={isSelectList}
          hideFooterInactive={isSelectList}
          hideFooter={isInnerList}
          inside={isInnerList}
          {imageVersion}
        />
      {/each}
    {/if}
  </div>

  {#if innerListItem}
    {@const is_games = ValueLabels.GAME === innerListItem.template || ValueLabels.MANAGE === innerListItem.template}
    {@const is_operation = ValueLabels.OPERATION === innerListItem.template}

    <div
      class="inner-list"
      style="position: absolute; top: 0; left: 200px; right: {SELECT_LIST_WIDTH * phases.select}px; height: 100%; overflow: hidden;"
    >
      <ListPreloader
        bind:this={innerList}
        current={isInnerList}
        model={innerListItem}
        delta={0}
        headersDummy={is_games ? 2 : 3}
        paddingIndent={is_games ? -38 : -100}
        itemSize={Menu.ITEM_HEIGHT}
        itemSpace={is_games ? 100 : 50}
        itemCenter={true}
        horizontal={false}
        extendItemClass="vertical-item"
        type={is_games ? StickerType.GAME : (is_operation ? StickerType.OPERATION : StickerType.ITEM)}
        dimInactive={isSelectList}
        hideFooterInactive={isSelectList}
        hideValue={isSelectList}
        {imageVersion}
      />
    </div>
  {/if}

  {#if selectListItems}
    <SelectList
      bind:this={selectList}
      items={selectListItems}
      open={isSelectList}
      headersDummy={select_headers()}
      paddingIndent={-40}
      background="rgba(0, 212, 255, 0.3)"
      onSelect={on_select_scroll}
    />
  {/if}
</div>

<style>
  .content {
    font-family: sans-serif;
  }
</style>
