import EventListener from '../../server/helpers/event-listener';
import Value, {ValueLabels, type ValueParams, ValueTypes} from './value.ts';
import {PopupNames} from './popup.ts';
import type Config from '../models/config.ts';
import type {LayerType} from '../../server/modules/layers/layer';
import {GameOperation} from '../models/form-data';
import {client} from './runtime.ts';
import {getLayerCount, setLayerCount} from './layer-count.svelte.ts';
import packageInfo from '../../../package.json';

export enum MenuItemKind {
  LAYERS = 'layers',
  UPDATE = 'update',
}

export enum MenuItemId {
  GAMES = 'games',
  MANAGE = 'manage',
  ADD_GAME = 'add-game',
  EXIT = 'exit',
  PREFIX = 'prefix',
  WINE = 'wine',
  WINE_TOOLS = 'wine-tools',
  WINETRICKS = 'winetricks',
  LAYERS = 'layers',
  UPDATES = 'updates',
  PLUGINS = 'plugins',
  SETTINGS = 'settings',
  FPS_SETTINGS = 'fps-settings',
  FPS_TEST = 'fps-test',
  CONFIG = 'config',
  REGISTRY = 'registry',
  GAMEPAD = 'gamepad',
  GAMEPAD_MAPPING = 'gamepad-mapping',
  DGVOODOO2 = 'dgvoodoo2',
  RESET = 'reset',
  LAYERS_LIST = 'layers-list',
  LAYERS_ADD = 'layers-add',
  DATABASE = 'database',
  STREAMING = 'streaming',
  STREAM_CONNECT = 'stream-connect',
  STREAM_HOST = 'stream-host',
}

export type MenuItemType = {
  id: string,
  title: string,
  icon?: string,
  poster?: string,
  description?: string,
  type?: string,
  template?: ValueLabels,
  click?: () => void,
  items?: () => Promise<MenuItemType[]>,
  value?: ValueParams,
  popup?: PopupNames,
  item?: any,
};

export class MenuItem {
  private currentIndex: number = 0;
  public readonly parent: Menu | MenuItem | undefined;
  public readonly index: number;
  public readonly id: string;
  public readonly icon: string;
  public readonly poster: string;
  public readonly title: string;
  public description: string;
  public readonly template: ValueLabels;
  public readonly value: Value;
  public readonly popup: PopupNames;
  public readonly item: any;
  private readonly fetchItems: MenuItemType['items'];
  public items: MenuItem[];
  /**
   * Один пункт могут грузить одновременно ListPreloader (при открытии списка)
   * и предзагрузка разделов на старте. Без общего promise второй вызов видел
   * `items = []` (isLoaded() === true) и возвращался с пустым списком.
   */
  private load_promise: Promise<void> | undefined;
  /**
   * `clear()` обрывает загрузку по номеру поколения: поздний ответ на старый
   * запрос не должен вернуть устаревшие items после смены данных.
   */
  private load_generation: number = 0;

  public readonly click?: () => void = () => undefined;

  constructor(params: MenuItemType, parent: Menu | MenuItem | undefined, index: number) {
    this.parent = parent;
    this.index = index;
    this.id = params.id;
    this.icon = params.icon;
    this.poster = params.poster;
    this.title = params.title;
    this.description = params.description;
    this.template = params.template;
    this.value = params.value ? new Value(params.value) : undefined;
    this.click = params.click;
    this.fetchItems = params.items;
    this.popup = params.popup;
    this.item = params.item;

    if (!this.value && ValueLabels.GAME === params.template && !this.hasItems()) {
      this.value = new Value({
        value: 'start',
        type: ValueTypes.SELECT,
        labels: ValueLabels.GAME,
        hidden: true,
      });
    } else if (!this.value && ValueLabels.MANAGE === params.template && !this.hasItems()) {
      this.value = new Value({
        value: 'start',
        type: ValueTypes.SELECT,
        labels: ValueLabels.MANAGE,
        hidden: true,
      });
    }
  }

  public async load(): Promise<void> {
    if (this.load_promise) {
      return await this.load_promise;
    }

    if (this.isLoaded()) {
      return;
    }

    const generation: number = this.load_generation;
    this.items = [];
    /**
     * `Promise.resolve().then(...)` нужен, чтобы `load_promise` был назначен до
     * первого обращения к `fetchItems`: синхронный throw в нём иначе сбросил бы
     * promise в `finally` раньше, чем мы его сохранили.
     */
    const promise: Promise<void> = Promise.resolve()
      .then(async (): Promise<void> => {
        const items: MenuItemType[] = this.fetchItems ? await this.fetchItems() : [];

        if (generation !== this.load_generation) {
          return;
        }

        this.items = (items || []).map((item: MenuItemType, index: number): MenuItem => {
          return new MenuItem(Object.assign({}, item, {template: item.template || this.template}), this, index);
        });
      })
      .finally((): void => {
        if (generation === this.load_generation) {
          this.load_promise = undefined;
        }
      });

    this.load_promise = promise;

    return await promise;
  }

  public async reload(): Promise<void> {
    this.clear();
    await this.load();
  }

  public clear(): void {
    this.load_generation += 1;
    this.load_promise = undefined;
    this.items = undefined;
  }

  public isLoaded(): boolean {
    return undefined !== this.items;
  }

  public getItems(): MenuItem[] {
    return this.items || [];
  }

  public hasItems(): boolean {
    return undefined !== this.fetchItems;
  }

  public getId(): string { return this.id; }
  public getIndex(): number { return this.index; }
  public getIcon(): string { return this.icon; }

  public getCount(): number {
    if (MenuItemId.LAYERS === this.id) {
      return getLayerCount();
    }

    return this.item?.count || 0;
  }

  public getTitle(): string { return this.title; }
  public setDescription(value: string): void { this.description = value; }
  public setCurrentIndex(index: number): void { this.currentIndex = index; }
  public getCurrentIndex(): number { return this.currentIndex; }
  public getCurrentItem(): MenuItem | undefined { return this.items?.[this.currentIndex]; }

  public isActive(activeIndex?: number): boolean {
    if (undefined !== activeIndex) {
      return activeIndex === this.index;
    }

    return this.parent?.getCurrentIndex() === this.index;
  }

  public getStackIndex(activeIndex?: number): number {
    const parentIndex: number = undefined !== activeIndex ? activeIndex : this.parent?.getCurrentIndex();
    const index: number = this.index - parentIndex;

    if (0 === index) return 1;
    if (-1 === index) return 0;
    if (1 === index) return 2;
    return 0;
  }

  public next(): MenuItem | undefined {
    const parent = this.parent;
    if (!parent || parent.getItems().length < this.index + 1) return undefined;
    return parent.getItems()[this.index + 1];
  }

  public prev(): MenuItem | undefined {
    const parent = this.parent;
    if (!parent || this.index - 1 < 0) return undefined;
    return parent.getItems()[this.index - 1];
  }

  public getMenu(): Menu {
    let node: Menu | MenuItem = this;
    while (node instanceof MenuItem && node.parent) {
      node = node.parent;
    }
    return node as Menu;
  }

  public getPath(): Array<Menu | MenuItem> {
    let node: Menu | MenuItem = this;
    const path: Array<Menu | MenuItem> = [node];

    while (node instanceof MenuItem && node.parent) {
      node = node.parent;
      path.push(node);
    }

    return path.reverse();
  }

  public updateFocusedItem(): void {
    const path: Array<Menu | MenuItem> = this.getPath();
    const menu: Menu = this.getMenu();

    menu.setFocusedPath(path);
    menu.setFocusedItem(this);

    let node: Menu | MenuItem = this;
    while (node instanceof MenuItem && node.parent) {
      const index: number = node.index;
      node = node.parent;
      node.setCurrentIndex(index);
    }
  }
}

export default class Menu extends EventListener {
  private focusedItem: MenuItem;
  private focusedPath: Array<Menu | MenuItem>;

  public static ROOT_ITEM_HEIGHT: number = 170;
  public static ROOT_ITEM_WIDTH: number = 170;
  public static ITEM_HEIGHT: number = 110;

  private currentIndex: number = 0;
  /** Номер последнего запроса счётчика: поздний ответ не перебивает свежий. */
  private layer_count_generation: number = 0;

  /**
   * Счётчик поколений кэша игр: `clearGames()` обрывает уже начатый запрос, и
   * поздний `catch` старого запроса не должен обнулить свежий `games_request`.
   */
  private games_generation: number = 0;

  /**
   * Общий запрос списка игр: Games и Manage строятся из одних и тех же конфигов,
   * поэтому два раздела не должны запускать `Games.getList()` дважды.
   */
  private games_request: Promise<MenuItemType[]> | undefined;

  /**
   * Загрузчики — стрелочные поля, а не методы: `MenuItem.load()` вызывает
   * `fetchItems()` на самом пункте меню, поэтому обычный метод получал
   * `this` = MenuItem и клал кэш в пункт, а не в `Menu`. После этого
   * `Menu.clearGames()` сбрасывал пустой кэш Menu, `reload()` возвращал старый
   * снимок, и удалённый ярлык/пункт продолжал отображаться в списке.
   */
  private readonly fetchGames: () => Promise<MenuItemType[]> = async (): Promise<MenuItemType[]> => {
    if (undefined === this.games_request) {
      const generation: number = this.games_generation;

      this.games_request = client.getApi().getGames().getList()
        .then((configs: Config[]): MenuItemType[] => configs.map((config: Config): MenuItemType => config.toObject()))
        .catch((error: unknown): never => {
          // Кэшировать неудачу нельзя: следующее открытие раздела повторит запрос.
          if (generation === this.games_generation) {
            this.games_request = undefined;
          }

          throw error;
        });
    }

    return await this.games_request;
  };

  private readonly fetchPlugins: () => Promise<MenuItemType[]> = async (): Promise<MenuItemType[]> => {
    return client.getApi().getPlugins().getPlugins();
  };

  private readonly fetchSettings: () => Promise<MenuItemType[]> = async (): Promise<MenuItemType[]> => {
    return client.getApi().getPlugins().getSettings();
  };

  private readonly fetchFpsSettings: () => Promise<MenuItemType[]> = async (): Promise<MenuItemType[]> => {
    return client.getApi().getFps().getSettings();
  };

  /**
   * `Prefix → Wine`: инструменты Wine, Winetricks и условный запуск dgVoodooCpl.exe.
   * Пункт dgVoodoo2 появляется только если exe реально есть в prefix, поэтому
   * список собирается асинхронно при каждом открытии/сбросе кэша колонки.
   */
  private readonly fetchWine: () => Promise<MenuItemType[]> = async (): Promise<MenuItemType[]> => {
    const items: MenuItemType[] = [
      {
        id: MenuItemId.CONFIG,
        icon: 'config',
        title: 'Config',
        description: 'Open the Wine configuration editor',
        popup: PopupNames.EXECUTING,
      },
      {
        id: MenuItemId.REGISTRY,
        icon: 'registry',
        title: 'Registry',
        description: 'Edit the Wine registry',
        popup: PopupNames.REGISTRY,
      },
      {
        id: MenuItemId.GAMEPAD,
        icon: 'gamepad',
        title: 'Gamepad',
        description: 'Open the Wine gamepad configuration',
        popup: PopupNames.EXECUTING,
      },
      {
        id: MenuItemId.GAMEPAD_MAPPING,
        icon: 'gamepad',
        title: 'Gamepad buttons',
        description: 'Remap gamepad buttons for multiple gamepads, the menu and Wine/Proton games',
        popup: PopupNames.GAMEPAD_MAPPING,
      },
    ];

    if (await client.getApi().getKernel().hasDgVoodoo2()) {
      items.push({
        id: MenuItemId.DGVOODOO2,
        icon: 'wine',
        title: 'dgVoodoo2',
        description: 'Open the dgVoodoo2 control panel',
        popup: PopupNames.EXECUTING,
      });
    }

    items.push({
      id: MenuItemId.WINETRICKS,
      icon: 'wine',
      title: 'Winetricks',
      popup: PopupNames.WINETRICKS,
    });

    return items;
  };

  private readonly fetchUpdates: () => Promise<MenuItemType[]> = async (): Promise<MenuItemType[]> => {
    return client.getApi().getUpdate().getList();
  };

  private readonly fetchLayers: () => Promise<MenuItemType[]> = async (): Promise<MenuItemType[]> => {
    return client.getApi().getLayers().getList();
  };

  public readonly items: MenuItem[] = ([
    {
      id: MenuItemId.GAMES,
      icon: 'storage',
      title: 'Storage',
      items: async (): Promise<MenuItemType[]> => Promise.resolve([
        {
          id: MenuItemId.GAMES,
          icon: 'gamepad',
          title: 'Games',
          template: ValueLabels.GAME,
          items: this.fetchGames,
        },
        {
          id: MenuItemId.MANAGE,
          icon: 'manage',
          title: 'Manage',
          template: ValueLabels.MANAGE,
          items: this.fetchGames,
        },
        {
          id: MenuItemId.ADD_GAME,
          icon: 'plus',
          title: 'Add game',
          template: ValueLabels.OPERATION,
          items: (): Promise<MenuItemType[]> => Promise.resolve([
            {id: GameOperation.INSTALL_FILE, title: 'Install file', icon: 'executable'},
            {id: GameOperation.IMPORT_LINK, title: 'Import game link from *.lnk files', icon: 'link'},
            {id: GameOperation.INSTALL_DISK_IMAGE, title: 'Install file from disk image', description: '.iso, .nrg, .mdf, .img, .bin, .cue', icon: 'disk-image'},
            {id: GameOperation.COPY_GAME, title: 'Copy existing game folder', icon: 'copy'},
            {id: GameOperation.MOVE_GAME, title: 'Move existing game folder', icon: 'move'},
            {id: GameOperation.SYMLINK_GAME, title: 'Symlink to existing game folder', icon: 'symlink'},
          ]),
        },
        {
          id: MenuItemId.EXIT,
          icon: 'exit',
          title: 'Exit',
          description: `Version ${packageInfo.version}`,
          value: {
            hidden: true,
            value: true,
            labels: ValueLabels.YESNO,
            type: ValueTypes.SELECT,
          },
        },
      ]),
    },
    {
      id: MenuItemId.PREFIX,
      icon: 'prefix',
      title: 'Prefix',
      items: (): Promise<MenuItemType[]> => Promise.resolve([
        {id: MenuItemId.WINE, icon: 'wine', title: 'Runner change', description: '', popup: PopupNames.RUNNER},
        {
          id: MenuItemId.WINE_TOOLS,
          icon: 'wine',
          title: 'Wine',
          description: 'Wine configuration and tools',
          items: this.fetchWine,
        },
        {id: MenuItemId.PLUGINS, icon: 'settings', title: 'Plugins', items: this.fetchPlugins},
        {id: MenuItemId.SETTINGS, icon: 'settings', title: 'Settings', items: this.fetchSettings},
        {id: MenuItemId.FPS_SETTINGS, icon: 'video', title: 'FPS Settings', items: this.fetchFpsSettings},
        {
          id: MenuItemId.RESET,
          icon: 'reset',
          title: 'Prefix reset',
          value: {hidden: true, value: false, labels: ValueLabels.YESNO, type: ValueTypes.SELECT},
        },
      ]),
    },
    {
      id: MenuItemId.LAYERS,
      icon: 'layers',
      title: 'Layers',
      /**
       * Состав колонки зависит от `Auto Layers`: при включённом режиме ручная
       * сессия (`Add layer`) скрыта, потому что слои создаются автоматически.
       * Загрузчик асинхронный: режим читается из `settings.json` при каждом
       * перезагрузе колонки, в том числе после переключения настройки.
       */
      items: async (): Promise<MenuItemType[]> => {
        const layers: MenuItemType[] = [
          {id: MenuItemId.LAYERS_LIST, icon: 'layers-list', title: 'Layers', items: this.fetchLayers},
          {id: MenuItemId.DATABASE, icon: 'database', title: 'Database', popup: PopupNames.DATABASE},
        ];

        if (!await client.getApi().getSettings().getAutoLayers()) {
          layers.splice(1, 0, {
            id: MenuItemId.LAYERS_ADD,
            icon: 'layers-add',
            title: 'Add layer',
            value: {hidden: true, value: false, labels: ValueLabels.LAYERS, type: ValueTypes.SELECT},
          });
        }

        return layers;
      },
    },
    {
      id: MenuItemId.UPDATES,
      icon: 'updates',
      title: 'Updates',
      items: this.fetchUpdates,
    },
    {
      id: MenuItemId.STREAMING,
      icon: 'video',
      title: 'Streaming',
      items: (): Promise<MenuItemType[]> => Promise.resolve([
        {
          id: MenuItemId.STREAM_CONNECT,
          icon: 'video',
          title: 'Connect to Host',
          description: 'Join a remote game session by invite code',
          popup: PopupNames.STREAM_CLIENT,
        },
        {
          id: MenuItemId.STREAM_HOST,
          icon: 'gamepad',
          title: 'Host session',
          description: 'Stream this monitor to up to four remote players',
          popup: PopupNames.STREAM_HOST,
        },
      ]),
    },
  ] as MenuItemType[]).map((item: MenuItemType, index: number): MenuItem => new MenuItem(item, this, index));

  constructor() {
    super();
    this.items[this.currentIndex].updateFocusedItem();
  }

  /**
   * Сбрасывает кэш загруженных пунктов колонки по `MenuItemId`, а не по индексу
   * в массиве `items`: состав колонки задаётся порядком `items` в конструкторе,
   * и обращение по позиции ломается при любом изменении этого порядка.
   */
  private clearChildren(column: MenuItem | undefined, ids: MenuItemId[]): void {
    const children: MenuItem[] = column?.getItems() || [];

    for (const id of ids) {
      children.find((item: MenuItem): boolean => id === item.id)?.clear();
    }
  }

  /**
   * Колонка корневого меню по `MenuItemId`, а не по позиции: порядок `items`
   * задаётся конструктором, и обращение по индексу ломается при добавлении
   * нового пункта (например, Winetricks в Wine).
   */
  public getColumn(id: MenuItemId): MenuItem | undefined {
    return this.items.find((item: MenuItem): boolean => id === item.id);
  }

  public clearGames(): void {
    // Список игр изменился — предзагруженный снимок больше не актуален.
    this.games_generation += 1;
    this.games_request = undefined;
    this.clearChildren(this.getColumn(MenuItemId.GAMES), [MenuItemId.GAMES, MenuItemId.MANAGE]);
  }

  /**
   * Games и Manage берут один и тот же список через `fetchGames`; первый запрос
   * занимает около секунды, потому что `Games.getList()` последовательно
   * проверяет иконки и Steam-ярлыки каждого конфига, а каждый `await core.fs.*`
   * завершается только на следующем тике кадра. Предзагрузка на старте убирает
   * эту паузу из первого открытия раздела — повторное открытие уже было
   * мгновенным, потому что `MenuItem.load()` видел готовые items.
   */
  public async preloadGames(): Promise<void> {
    const storage: MenuItem | undefined = this.getColumn(MenuItemId.GAMES);

    if (!storage) {
      return;
    }

    await storage.load();

    const games: MenuItem | undefined = storage.getItems().find((item: MenuItem): boolean => MenuItemId.GAMES === item.id);
    const manage: MenuItem | undefined = storage.getItems().find((item: MenuItem): boolean => MenuItemId.MANAGE === item.id);

    await Promise.all([games?.load(), manage?.load()]);
  }

  public clearPrefixPlugins(): void {
    this.clearChildren(this.getColumn(MenuItemId.PREFIX), [MenuItemId.PLUGINS, MenuItemId.SETTINGS]);
  }

  /** Сброс кэша `Prefix → Wine` после установки/выключения dgVoodoo2. */
  public clearPrefixWine(): void {
    this.clearChildren(this.getColumn(MenuItemId.PREFIX), [MenuItemId.WINE_TOOLS]);
  }

  /** Сброс кэша раздела `Prefix → FPS Settings` после смены его значения. */
  public clearFpsSettings(): void {
    this.clearChildren(this.getColumn(MenuItemId.PREFIX), [MenuItemId.FPS_SETTINGS]);
  }

  /** Идентификаторы настроек MangoHud из колонки `FPS Settings`. */
  public getFpsKeys(): string[] {
    const prefix: MenuItem | undefined = this.getColumn(MenuItemId.PREFIX);
    const group: MenuItem | undefined = prefix
      ?.getItems()
      .find((item: MenuItem): boolean => MenuItemId.FPS_SETTINGS === item.id);

    return (group?.getItems?.() || []).map((item: MenuItem): string => item.id);
  }

  public clearLayers(): void {
    this.clearChildren(this.getColumn(MenuItemId.LAYERS), [MenuItemId.LAYERS_LIST]);
  }

  public clearUpdates(): void {
    this.getColumn(MenuItemId.UPDATES)?.clear();
  }

  public async updateLayerCount(): Promise<void> {
    const generation: number = ++this.layer_count_generation;
    const items: MenuItemType[] = await client.getApi().getLayers().getList();

    if (generation !== this.layer_count_generation) {
      return;
    }

    setLayerCount(items ? items.length : 0);
  }

  /** Пункты плагинов и настроек из колонки Prefix — по id, не по позиции. */
  public getPluginsKeys(): string[] {
    const result: string[] = [];
    const prefix: MenuItem | undefined = this.getColumn(MenuItemId.PREFIX);
    const groups: Array<MenuItem | undefined> = [MenuItemId.PLUGINS, MenuItemId.SETTINGS]
      .map((id: MenuItemId): MenuItem | undefined => {
        return prefix?.getItems().find((item: MenuItem): boolean => id === item.id);
      });

    for (const group of groups) {
      const groupItems: MenuItem[] = group?.getItems?.() || [];

      for (const item of groupItems) {
        result.push(item.id);
      }
    }

    return result;
  }

  public setWineVersion(version: string): void {
    this.getColumn(MenuItemId.PREFIX)
      ?.getItems()
      .find((item: MenuItem): boolean => MenuItemId.WINE === item.id)
      ?.setDescription(version);
  }

  public setFocusedItem(item: MenuItem): void { this.focusedItem = item; }
  public setFocusedPath(path: Array<Menu | MenuItem>): void { this.focusedPath = path; }
  public getFocusedLevel(level: number = 0): MenuItem | undefined { return this.focusedPath[level] as MenuItem | undefined; }
  public setCurrentIndex(index: number): void { this.currentIndex = index; }
  public getCurrentIndex(): number { return this.currentIndex; }
  public getItems(): MenuItem[] { return this.items; }
  public getFocusedItem(): MenuItem { return this.focusedItem; }
  public getFocusedPath(): Array<Menu | MenuItem> { return this.focusedPath; }

  /**
   * Подняться на уровень вверх из дочернего списка: путь `[колонка, пункт,
   * строка]` (длина 3) сворачивается до `[колонка, пункт]` (длина 2). Порог
   * `<= 2` не даёт выйти за пределы колонки; прежний `<= 3` для строки списка
   * всегда возвращал `false`, и после закрытия пустого списка фокус оставался
   * на удалённой строке.
   */
  public backFocus(): boolean {
    if (this.focusedPath.length <= 2) {
      return false;
    }

    this.focusedPath.pop();
    this.setFocusedItem(this.focusedPath[this.focusedPath.length - 1] as MenuItem);

    return true;
  }
}
