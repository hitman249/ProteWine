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
  import ListSearch, {find_prefix_or_substring_match} from '../../modules/list-search.svelte.ts';
  import Menu from '../../modules/menu.ts';
  import File from '../../models/file.ts';
  import {ValueLabels, ValueTypes, FileManagerAction, type ValueType} from '../../modules/value.ts';
  import Value from '../../modules/value.ts';
  import FormData, {FileManagerMode, GameOperation} from '../../models/form-data.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {cancel_select_list_cleanup, schedule_select_list_cleanup, type SelectListCleanup} from '../../modules/select-list.ts';
  import Image from '../../models/image.ts';
  import type {MenuItem} from '../../modules/menu.ts';
  import type {ListPosition} from '../list/list-math.ts';

  type FileManagerArgs = {
    menu?: Menu,
    path?: string,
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
  const fsApi = api.getFileSystem();

  const formData: FormData<MenuItem> = client.getPopup().getData();
  const operation: GameOperation = formData.getOperation();
  const mode: FileManagerMode = formData.getFileManagerMode();
  const root: string = formData.getFileManagerRootPath();
  const args: FileManagerArgs = (client.getPopup().getArguments() || {}) as FileManagerArgs;

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let data: File[] | undefined = $state();
  let current_path: string = $state((FileManagerMode.VIEW === mode && args.path) ? args.path : (root || ''));
  let path_indices: {[path: string]: number} = {};
  let loading: boolean = $state(true);
  /** Поздний ответ чтения файла не должен открыть редактор после закрытия попапа. */
  let alive: boolean = true;

  const value: Value = new Value({value: FileManagerAction.SELECT, labels: ValueLabels.FILE_MANAGER, type: ValueTypes.SELECT});
  let select_list: {changeIndex(index: number): void, getItem(): unknown, keyDown(): void, keyUp(): void, keyPageUp(): void, keyPageDown(): void, getIndex(): number} | undefined = $state();
  let is_select_list: boolean = $state(false);
  let select_list_items: ValueType[] | undefined = $state();
  const select_cleanup: SelectListCleanup = {timer: undefined};
  const search: ListSearch = new ListSearch(update_position);

  const header_right: string = $derived.by((): string => {
    if (FileManagerMode.VIEW === mode) return 'View layer';
    if (GameOperation.SELECT_EXE === operation) return 'Select executable file';
    if (FileManagerMode.EXECUTABLE === mode) return 'Select installation file';

    if (FileManagerMode.DIRECTORY === mode) {
      if (GameOperation.SYMLINK_GAME === operation) return 'Symlink to existing game folder';
      if (GameOperation.MOVE_GAME === operation) return 'Move existing game folder';
      if (GameOperation.COPY_GAME === operation) return 'Copy existing game folder';
      if (GameOperation.SELECT_DIRECTORY === operation) return 'Select working directory';
      return 'Select the game folder';
    }

    if (FileManagerMode.DISK_IMAGE === mode) {
      return GameOperation.INSTALL_DISK_IMAGE === operation ? 'Install file from disk image' : 'Select disk image';
    }

    if (FileManagerMode.IMAGE === mode) return 'Select image';
    return 'File Manager';
  });

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  function filter_files(files: File[]): File[] {
    return files.filter((file: File): boolean => {
      if (FileManagerMode.EXECUTABLE === mode) {
        return file.isDirectory() || file.isExecutable();
      }

      if (FileManagerMode.DIRECTORY === mode) {
        return file.isDirectory();
      }

      if (FileManagerMode.IMAGE === mode) {
        return file.isDirectory() || file.isImage();
      }

      if (FileManagerMode.DISK_IMAGE === mode) {
        return file.isDirectory() || file.isDiskImage();
      }

      return true;
    });
  }

  function file_title(item: File): string {
    return (item.isStorage() ? item.path : item.basename) || '';
  }

  function update_position(query: string): void {
    if (undefined === data || 0 === data.length) {
      return;
    }

    const index: number = find_prefix_or_substring_match(data, query, file_title);

    if (-1 !== index) {
      list?.changeIndex(index, true);
    }
  }

  function load_directory(path: string): void {
    loading = true;
    search.reset();

    const view: boolean = FileManagerMode.VIEW === mode;
    const request: Promise<File[]> = view
      ? api.getLayers().listView(root, path || root)
      : (path ? fsApi.ls(path) : fsApi.getStorages());

    request.then((files: File[]): void => {
      current_path = view ? (path || root) : path;

      if (view) {
        // Путь переживает переход в редактор/архив: FileManager вернётся из history.
        args.path = current_path;
      }

      data = filter_files(files);
      list?.changeIndex(path_indices[current_path] || 0);
      loading = false;
    }).catch((error: unknown): void => {
      console.error('[ProteWine] file listing failed:', error);
      loading = false;
    });
  }

  /**
   * Файл слоя в режиме просмотра: текст открывается редактором с записью
   * обратно в папку слоя, архив — виртуальным списком содержимого.
   */
  function open_view_file(item: File): void {
    if (FileManagerMode.VIEW !== mode || !root) {
      return;
    }

    args.path = current_path;

    if (item.isText()) {
      api.getLayers().readText(root, item.path).then((text: string): void => {
        if (!alive) {
          return;
        }

        const editorData: FormData<MenuItem> = new FormData();

        editorData.setCallback(async (value?: string): Promise<void> => {
          await api.getLayers().writeText(root, item.path, String(value ?? ''));
        });

        client.getPopup().open(PopupNames.FILE_EDITOR, editorData, {path: item.path, value: text});
      }).catch((error: unknown): void => {
        console.error('[ProteWine] layer file read failed:', error);
      });
      return;
    }

    if (item.isArchive()) {
      const archiveData: FormData<void> = new FormData();
      client.getPopup().open(PopupNames.ARCHIVE, archiveData, {root, path: item.path});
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

  /** Открывает панель действий для выбранного файла или папки. */
  function open_actions(item: File): void {
    select_list_items = value.getList().filter((item_value: ValueType): boolean => {
      if (FileManagerAction.EXECUTE === item_value.value) {
        return item.isExecutable() && formData.isFileManagerExecutable() && GameOperation.SELECT_EXE !== operation;
      }

      if (FileManagerAction.MOUNT === item_value.value) {
        return item.isDiskImage();
      }

      if (FileManagerAction.COPY === item_value.value) {
        return GameOperation.COPY_GAME === operation;
      }

      if (FileManagerAction.MOVE === item_value.value) {
        return GameOperation.MOVE_GAME === operation;
      }

      if (FileManagerAction.SYMLINK === item_value.value) {
        return GameOperation.SYMLINK_GAME === operation;
      }

      if (FileManagerAction.IMPORT === item_value.value) {
        return GameOperation.SELECT_IMAGE === operation;
      }

      if (FileManagerAction.SELECT === item_value.value) {
        return GameOperation.SELECT_EXE === operation || GameOperation.SELECT_DIRECTORY === operation;
      }

      return false;
    });

    cancel_select_list_cleanup(select_cleanup);

    tick().then((): void => {
      is_select_list = true;
    });
  }

  const charWatch = (event: KeyboardPressEvent.KEY_CHAR, char: string): void => {
    if (!client.getPopup().isOpen(PopupNames.FILE_MANAGER) || is_select_list) {
      return;
    }

    search.type(char);
  };

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.FILE_MANAGER)) {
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

      path_indices[current_path] = list.getIndex();
      return;
    }

    if (KeyboardKey.DOWN === key && list) {
      if (is_select_list) {
        select_list?.keyDown();
        return;
      }

      list.keyDown();
      path_indices[current_path] = list.getIndex();
    }

    if (KeyboardKey.UP === key && list) {
      if (is_select_list) {
        select_list?.keyUp();
        return;
      }

      list.keyUp();
      path_indices[current_path] = list.getIndex();
    }

    if (KeyboardKey.ENTER === key) {
      const item: File = list?.getItem() as File;

      if (is_select_list) {
        if (item) {
          const select: ValueType = select_list?.getItem() as ValueType;

          if (FileManagerAction.EXECUTE === select.value) {
            formData.setFileManagerMountImage(false);
            formData.setExtension(item.getExtension());
            formData.setPath(item.getPath());
          } else if (FileManagerAction.MOUNT === select.value) {
            formData.setFileManagerMountImage(true);
            formData.setFileManagerImage(true);
            formData.setPath(item.getPath());
          } else if (FileManagerAction.COPY === select.value || FileManagerAction.MOVE === select.value || FileManagerAction.SYMLINK === select.value) {
            formData.setFileManagerMountImage(false);
            formData.setFileManagerImage(false);
            formData.setPath(item.getPath());
          } else if (FileManagerAction.IMPORT === select.value) {
            if (FileManagerMode.IMAGE === mode) {
              unbindEvents();
              formData.runCallback(new Image({thumb: item.getPath(), url: item.getPath(), type: 'file'}));
              client.getPopup().back();
              return;
            }
          } else if (FileManagerAction.SELECT === select.value) {
            if (GameOperation.SELECT_EXE === operation || GameOperation.SELECT_DIRECTORY === operation) {
              unbindEvents();
              formData.runCallback(item);
              client.getPopup().back();
              return;
            }
          }

          client.getPopup().open(PopupNames.EXECUTING, formData);
        }

        return;
      }

      if (item && item.isDirectory()) {
        load_directory(item.path);
      } else if (item) {
        if (FileManagerMode.VIEW === mode) {
          open_view_file(item);
        } else {
          open_actions(item);
        }
      }
    }

    if (KeyboardKey.RIGHT === key && list) {
      if (is_select_list) {
        return;
      }

      const item: File = list?.getItem() as File;

      if (!item) {
        return;
      }

      client.getSound().playSelect();

      if (FileManagerMode.VIEW === mode) {
        if (item.isDirectory()) {
          load_directory(item.path);
        } else {
          open_view_file(item);
        }

        return;
      }

      if (item.isDirectory() && (GameOperation.INSTALL_FILE === operation
        || GameOperation.INSTALL_DISK_IMAGE === operation
        || GameOperation.SELECT_IMAGE === operation
        || GameOperation.SELECT_EXE === operation)) {
        load_directory(item.path);
        return;
      }

      open_actions(item);
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
      if (is_select_list) {
        close_select();
        return;
      }

      if (FileManagerMode.VIEW === mode) {
        if (current_path === root) {
          unbindEvents();
          client.getPopup().back();
          return;
        }

        load_directory(core.path.dirname(current_path));
        return;
      }

      let min_length: number = 0;

      if (root) {
        min_length = root.split('/').length - 1;
      }

      const path: string[] = current_path.split('/').slice(0, -1);

      if (!current_path || path.length === min_length) {
        unbindEvents();
        client.getPopup().back();
        return;
      }

      load_directory(path.join('/'));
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
    // В VIEW возврат из редактора/архива восстанавливает текущий подкаталог,
    // а не корень слоя.
    load_directory(current_path || root || '');
  });

  onDestroy(() => {
    alive = false;
    unbindEvents();
    search.stop();

    cancel_select_list_cleanup(select_cleanup);

    if (formData.isFileManagerImage() && !client.getPopup().isOpen(PopupNames.EXECUTING)) {
      api.getIso().unmount().catch((error: unknown): void => {
        console.error('[ProteWine] ISO unmount failed:', error);
      });
    }
  });
</script>

<PopupFrame header_left={current_path} header_right={header_right} onresize={on_resize} content_style="justify-content: center;">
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
          type={StickerType.FILE}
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
