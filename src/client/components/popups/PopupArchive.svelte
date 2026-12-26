<script lang="ts">
  import {onDestroy, onMount, tick} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import PopupListSearch from './PopupListSearch.svelte';
  import List from '../list/List.svelte';
  import Loader from '../Loader.svelte';
  import {StickerType} from '../stickers/index.ts';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import Menu, {type MenuItem} from '../../modules/menu.ts';
  import FormData from '../../models/form-data.ts';
  import File from '../../models/file.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import ListSearch, {find_prefix_or_substring_match} from '../../modules/list-search.svelte.ts';
  import type {LayerArchiveItem} from '../../../server/modules/layers';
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

  const ArchiveItemKind = {
    PARENT: 'parent',
    DIRECTORY: 'directory',
    FILE: 'file',
  } as const;

  type ArchiveItemKindType = typeof ArchiveItemKind[keyof typeof ArchiveItemKind];

  type ArchiveItem = {
    kind: ArchiveItemKindType,
    title: string,
    description: string,
    icon: string,
    path: string,
    file?: File,
  };

  /** Аргументы попапа переживают переход в просмотр текста записи (history). */
  type ArchiveArgs = {
    root: string,
    path: string,
    dir?: string,
    index?: number,
    entries?: LayerArchiveItem[],
  };

  const api = client.getApi();
  const args: ArchiveArgs = (client.getPopup().getArguments() || {}) as ArchiveArgs;
  const archive_name: string = core.path.basename(args.path || '');

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let data: ArchiveItem[] | undefined = $state();
  let current_dir: string = $state(args.dir || '');
  let loading: boolean = $state(true);
  let error_message: string | undefined = $state();
  let entries: LayerArchiveItem[] | undefined = args.entries;
  let alive: boolean = true;

  const search: ListSearch = new ListSearch(update_position);

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  function update_position(query: string): void {
    if (undefined === data || 0 === data.length) {
      return;
    }

    const index: number = find_prefix_or_substring_match(data, query, (item: ArchiveItem): string => item.title);

    if (-1 !== index) {
      list?.changeIndex(index, true);
    }
  }

  function parent_dir(dir: string): string {
    const index: number = dir.lastIndexOf('/');
    return index < 0 ? '' : dir.slice(0, index);
  }

  function build_items(): void {
    if (!entries) {
      return;
    }

    const prefix: string = current_dir ? `${current_dir}/` : '';
    const dirs: string[] = [];
    const files: LayerArchiveItem[] = [];
    const seen_dirs: Set<string> = new Set();
    const seen_files: Set<string> = new Set();

    for (const entry of entries) {
      if (prefix && !entry.path.startsWith(prefix)) {
        continue;
      }

      if (entry.path === current_dir) {
        continue;
      }

      const rest: string = entry.path.slice(prefix.length);

      if (!rest) {
        continue;
      }

      const slash: number = rest.indexOf('/');

      if (slash >= 0) {
        const name: string = rest.slice(0, slash);

        if (name && !seen_dirs.has(name)) {
          seen_dirs.add(name);
          dirs.push(name);
        }
      } else if (entry.directory) {
        if (!seen_dirs.has(rest)) {
          seen_dirs.add(rest);
          dirs.push(rest);
        }
      } else if (!seen_files.has(rest)) {
        seen_files.add(rest);
        files.push(entry);
      }
    }

    const compare: (left: string, right: string) => number =
      (left: string, right: string): number => core.sort.naturalCompare(left, right);

    dirs.sort(compare);
    files.sort((left: LayerArchiveItem, right: LayerArchiveItem): number => compare(left.path, right.path));

    const items: ArchiveItem[] = [];

    if (current_dir) {
      items.push({
        kind: ArchiveItemKind.PARENT,
        title: '..',
        description: 'Up one level',
        icon: 'directory',
        path: parent_dir(current_dir),
      });
    }

    for (const name of dirs) {
      items.push({
        kind: ArchiveItemKind.DIRECTORY,
        title: name,
        description: 'Folder',
        icon: 'directory',
        path: `${prefix}${name}`,
      });
    }

    for (const entry of files) {
      const basename: string = core.path.basename(entry.path);
      const extension: string = core.path.extname(entry.path).replace(/^\./, '').toLowerCase();
      const file: File = new File({
        path: entry.path,
        directory: false,
        size: entry.size,
        sizeFormat: entry.sizeFormatted,
        extension,
        basename,
        dirname: core.path.dirname(entry.path),
      });

      items.push({
        kind: ArchiveItemKind.FILE,
        title: basename,
        description: `Size: ${entry.sizeFormatted || ''}`,
        icon: file.getType(),
        path: entry.path,
        file,
      });
    }

    data = items;
  }

  function navigate(dir: string): void {
    current_dir = dir;
    args.dir = dir;
    args.index = 0;
    search.reset();
    build_items();

    tick().then((): void => {
      list?.changeIndex(0);
    });
  }

  function open_file(item: ArchiveItem): void {
    const file: File | undefined = item.file;

    if (!file || !file.isText()) {
      return;
    }

    args.dir = current_dir;
    args.index = list?.getIndex() || 0;

    api.getLayers().archiveRead(args.root, args.path, item.path).then((text: string): void => {
      if (!alive) {
        return;
      }

      const editorData: FormData<MenuItem> = new FormData();
      client.getPopup().open(PopupNames.FILE_EDITOR, editorData, {
        path: `${args.path}/${item.path}`,
        value: text,
        readOnly: true,
      });
    }).catch((error: unknown): void => {
      error_message = String(error);
      console.error('[ProteWine] archive entry read failed:', error);
    });
  }

  function activate(item: ArchiveItem | undefined): void {
    if (!item) {
      return;
    }

    if (ArchiveItemKind.PARENT === item.kind || ArchiveItemKind.DIRECTORY === item.kind) {
      navigate(item.path);
      return;
    }

    open_file(item);
  }

  const charWatch = (event: KeyboardPressEvent.KEY_CHAR, char: string): void => {
    if (!client.getPopup().isOpen(PopupNames.ARCHIVE)) {
      return;
    }

    search.type(char);
  };

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.ARCHIVE)) {
      return;
    }

    if (KeyboardKey.BACKSPACE === key && search.backspace()) {
      return;
    }

    if (KeyboardKey.ESC === key && search.dismiss()) {
      return;
    }

    if ((KeyboardKey.PAGE_UP === key || KeyboardKey.PAGE_DOWN === key) && list) {
      if (KeyboardKey.PAGE_UP === key) {
        list.keyPageUp();
      } else {
        list.keyPageDown();
      }

      return;
    }

    if (KeyboardKey.DOWN === key && list) {
      list.keyDown();
      return;
    }

    if (KeyboardKey.UP === key && list) {
      list.keyUp();
      return;
    }

    if ((KeyboardKey.ENTER === key || KeyboardKey.RIGHT === key) && list) {
      const item: ArchiveItem | undefined = list.getItem() as ArchiveItem | undefined;

      if (KeyboardKey.RIGHT === key) {
        client.getSound().playSelect();
      }

      activate(item);
      return;
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
      if (current_dir) {
        navigate(parent_dir(current_dir));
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

    if (entries) {
      loading = false;
      build_items();

      tick().then((): void => {
        const index: number = Math.min(args.index || 0, Math.max(0, (data?.length || 1) - 1));
        list?.changeIndex(index);
      });
      return;
    }

    api.getLayers().archiveList(args.root, args.path).then((loaded: LayerArchiveItem[]): void => {
      if (!alive) {
        return;
      }

      entries = loaded;
      args.entries = loaded;
      loading = false;
      build_items();

      tick().then((): void => {
        if (!alive) {
          return;
        }

        list?.changeIndex(Math.min(args.index || 0, Math.max(0, (data?.length || 1) - 1)));
      });
    }).catch((error: unknown): void => {
      if (!alive) {
        return;
      }

      error_message = String(error);
      loading = false;
      console.error('[ProteWine] archive listing failed:', error);
    });
  });

  onDestroy(() => {
    alive = false;
    unbindEvents();
    search.stop();
  });
</script>

<PopupFrame
  header_left={current_dir ? `${archive_name}/${current_dir}` : archive_name}
  header_right="Archive"
  onresize={on_resize}
  content_style="justify-content: center;"
>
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
          type={StickerType.ITEM}
          style="opacity: {data.length > 0 ? 1 : 0};"
        />

        {#if data.length === 0}
          <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; display: flex; justify-content: center; align-items: center; font-size: 20px; line-height: 30px;">
            This archive is empty
          </div>
        {/if}
      {/if}
    </div>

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
