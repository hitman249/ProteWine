<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import _ from 'lodash';
  import PopupFrame from './PopupFrame.svelte';
  import List from '../list/List.svelte';
  import Loader from '../Loader.svelte';
  import Progress from '../Progress.svelte';
  import {StickerType} from '../stickers/index.ts';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import FormData, {GameOperation} from '../../models/form-data.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {TaskEvent, BusModule, PrefixEvent} from '../../../server/modules/tasks/types.ts';
  import {TaskType, type BodyBus, type TaskRunEvent, type TaskLogEvent, type TaskErrorEvent, type TaskProgressEvent, type TaskExitEvent} from '../../../server/modules/tasks/types.ts';
  import type {Progress as ProgressType} from '../../../server/modules/archiver.ts';
  import type {MenuItem} from '../../modules/menu.ts';
  import type {WineTrickItemType} from '../../../server/modules/winetricks.ts';
  import type {ItemType} from '../../../server/modules/repositories/index.ts';
  import type {ListPosition} from '../list/list-math.ts';
  import type {IsoData} from '../../../server/modules/iso.ts';

  type ListHandle = {
    changeIndex(index: number, animated?: boolean): void,
    getIndex(): number,
    keyDown(): void,
    keyUp(): void,
    keyPageUp(): void,
    keyPageDown(): void,
    getPositionByIndex(index: number): ListPosition,
  };

  const COPY_FILES: GameOperation[] = [
    GameOperation.COPY_GAME,
    GameOperation.MOVE_GAME,
    GameOperation.SYMLINK_GAME,
  ];

  /**
   * Событие `prefix` в поле `event` — шаги инициализации prefix. Остальные
   * события (`download`, `copy`, `extract`, `packing`) описывают файлы: их
   * счётчики нельзя подписывать как шаги.
   */
  const PREFIX_PROGRESS_EVENT: string = 'prefix';

  /**
   * Строки процесса копятся между кадрами и применяются одним обновлением
   * состояния. Раньше каждая строка копировала весь массив `items` и
   * планировала отдельный `tick()`, поэтому вывод длинной команды превращался
   * в квадратичную работу на JS-потоке и кадровый цикл замирал до её конца.
   */
  const LOG_FLUSH_MS: number = 16;
  /** UI рисует только видимый срез; держать больше журнала незачем. */
  const MAX_LOG_LINES: number = 2000;

  const formData: FormData<MenuItem | any> = client.getPopup().getData();
  const item: MenuItem = formData.getData();
  const operation: GameOperation = formData.getOperation();
  const args: {blockExit?: boolean, autoLayers?: boolean} = client.getPopup().getArguments() || {};
  /**
   * Операции, которые могут получить автослой: установщик, winetricks, Debug
   * (в том числе установка плагинов), prefix (внутри ставит плагины),
   * Config/Gamepad (`blockExit`) и Updates (`autoLayers` в аргументах).
   */
  const layers_pipeline: boolean = Boolean(args?.autoLayers)
    || Boolean(args?.blockExit)
    || GameOperation.PREFIX === operation
    || GameOperation.INSTALL_FILE === operation
    || GameOperation.WINETRICKS === operation
    || GameOperation.DEBUG === operation;

  /**
   * Попап ручной сессии Layers (`Add layer`) не задаёт `operation`, не просит
   * `blockExit` и не помечен как автослой: только там `EXIT` задания Layers
   * означает конец операции. В автослоях за снапшотом `before` ещё идёт
   * основная задача, а за снапшотом `after` — сохранение слоя.
   */
  const manual_layers: boolean = undefined === operation && !args?.blockExit && !Boolean(args?.autoLayers);
  const api = client.getApi();
  const tasks = api.getTasks();

  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let block_exit: boolean = $state(GameOperation.PREFIX === operation || Boolean(args?.blockExit));
  let running: boolean = $state(false);
  let completed: boolean = $state(false);
  let progress: boolean = $state(false);
  let progress_data: ProgressType = $state({
    success: true,
    progress: 0,
    totalBytes: 0,
    transferredBytes: 0,
    totalBytesFormatted: '0',
    transferredBytesFormatted: '0',
    path: '',
    name: '',
    itemsCount: 0,
    itemsComplete: 0,
    event: 'download',
  });
  let items: string[] = $state([]);
  let pending_lines: string[] = [];
  let flush_timer: ReturnType<typeof setTimeout> | undefined;
  /**
   * Журнал следует за хвостом, пока пользователь не ушёл клавишами вверх.
   * Раньше автопрокрутку включало сравнение `list.getIndex() === items.length - 1`,
   * посчитанное ДО добавления пачки строк: первая же пачка из двух и более строк
   * увеличивала длину журнала раньше индекса списка, условие больше никогда не
   * выполнялось и прокрутка гасла навсегда (работала только если первая пачка
   * была ровно одна строка).
   */
  let follow_tail: boolean = $state(true);
  /**
   * Основная задача цепочки уже завершилась (`KernelTask`, `PluginsTask`,
   * `UpdatesTask`). В автослоях `EXIT` снапшота `before` приходит до неё, а
   * `EXIT` снапшота `after` — после. Только второй должен разрешать выход из
   * попапа вместе с завершением основной работы.
   */
  let main_done: boolean = false;

  const content_height: number = $derived(Math.max(0, viewport_height - 197));

  const header_label: string = $derived.by((): string => {
    if (completed) {
      return '';
    }

    if (GameOperation.PREFIX === operation) return 'Prefix initialization';
    if (GameOperation.COPY_GAME === operation) return 'Copying the game folder';
    if (GameOperation.MOVE_GAME === operation) return 'Moving the game folder';
    if (GameOperation.SYMLINK_GAME === operation) return 'Creating a link to the game folder';
    if (GameOperation.RUNNER_INSTALL === operation) return 'Runner install';
    if (GameOperation.WINETRICKS === operation) return 'Winetricks';
    return 'Running';
  });

  /**
   * Строка прогресса собирается как одна строка, а не как цепочка текстовых
   * узлов: Svelte обрезает пробелы по краям узлов рядом с `{#if}`, из-за чего
   * разделители печатались слипшимися (`tar.xz— Completed`, `MB·Step`).
   *
   * Подпись счётчика определяется источником прогресса, а не операцией попапа.
   * Инициализация prefix включает вложенные задачи (скачивание и распаковка
   * Wine), их счётчики — файлы архива, а не шаги prefix.
   */
  const progress_line: string = $derived.by((): string => {
    const is_step: boolean = PREFIX_PROGRESS_EVENT === progress_data.event;
    // Заголовок уже описывает операции с папкой игры; имя файла там лишнее.
    const show_name: boolean = Boolean(progress_data.name) && -1 === COPY_FILES.indexOf(operation);
    const items: number = progress_data.itemsCount || 0;
    // Файловые счётчики не показываем в инициализации prefix: шагов у неё 8,
    // а числа вложенных задач к ним не относятся.
    const show_files: boolean = !is_step && GameOperation.PREFIX !== operation && items > 1;

    let line: string = '';

    if (show_name) {
      // У шагов prefix имя — это название шага, подпись события избыточна.
      const label: string = is_step ? '' : _.capitalize(progress_data.event || '');
      line = label ? `${label}: ${progress_data.name}` : progress_data.name;
    }

    // `convertBytes(0)` возвращает `n/a`; пока размер не известен, строку
    // `Completed: n/a / n/a` не печатаем.
    if (0 < progress_data.totalBytes) {
      line += `${line ? ' — ' : ''}Completed: ${progress_data.transferredBytesFormatted} / ${progress_data.totalBytesFormatted}`;
    }

    if (is_step && items > 1) {
      line += `${line ? ' · ' : ''}Step: [${progress_data.itemsComplete}/${items}]`;
    } else if (show_files) {
      line += `${line ? ' · ' : ''}Files: [${progress_data.itemsComplete}/${items}]`;
    }

    return line;
  });

  function on_resize(width: number, height: number): void {
    viewport_height = height;
  }

  function push_line(line: string): void {
    pending_lines.push(line);

    if (undefined === flush_timer) {
      flush_timer = setTimeout(flush_lines, LOG_FLUSH_MS);
    }
  }

  /**
   * Последняя строка журнала должна быть видна на каждом кадре. Прокрутка
   * выполняется без твина (`changeIndex` без `animated`): при потоке строк
   * `Animate.set` перезапускался на каждой пачке от текущего значения, и за
   * 300 ms список сдвигался лишь на доли пикселя — во время установки журнал
   * практически стоял, а после её конца рывком догонял цель.
   */
  function scroll_to_tail(): void {
    if (!list || 0 === items.length) {
      return;
    }

    list.changeIndex(items.length - 1);
  }

  /**
   * Пользователь сам управляет журналом клавишами: автопрокрутка остаётся
   * включённой только пока он находится в конце списка.
   */
  function update_follow_tail(): void {
    if (!list) {
      return;
    }

    follow_tail = list.getIndex() >= items.length - 1;
  }

  /**
   * Один коммит на кадр: забрать накопленные строки, обрезать журнал до
   * предела и сохранить автопрокрутку, если пользователь был в конце списка.
   */
  function flush_lines(): void {
    if (undefined !== flush_timer) {
      clearTimeout(flush_timer);
      flush_timer = undefined;
    }

    if (0 === pending_lines.length) {
      return;
    }

    const batch: string[] = pending_lines;
    pending_lines = [];

    let next: string[] = items.concat(batch);

    if (next.length > MAX_LOG_LINES) {
      next = next.slice(next.length - MAX_LOG_LINES);
    }

    items = next;

    if (!list) {
      return;
    }

    // После обрезки журнала индекс списка мог оказаться за его концом.
    if (list.getIndex() > items.length - 1) {
      list.changeIndex(Math.max(0, items.length - 1));
      follow_tail = true;
    }

    if (follow_tail) {
      scroll_to_tail();
    }
  }

  /**
   * Строки могли прийти до раскладки списка (`list` ещё undefined) или попап
   * открылся уже во время установки. Хвост догоняется, как только список
   * появился, и каждое изменение журнала сразу доводит его до последней строки.
   */
  $effect((): void => {
    if (follow_tail) {
      scroll_to_tail();
    }
  });

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.EXECUTING)) {
      return;
    }

    if (KeyboardKey.DOWN === key) {
      list?.keyDown();
      update_follow_tail();
    }

    if (KeyboardKey.UP === key) {
      list?.keyUp();
      update_follow_tail();
    }

    if (KeyboardKey.PAGE_UP === key) {
      list?.keyPageUp();
      update_follow_tail();
    }

    if (KeyboardKey.PAGE_DOWN === key) {
      list?.keyPageDown();
      update_follow_tail();
    }

    if ((running || completed) && !block_exit) {
      if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key) {
        unbindEvents();
        client.getPopup().back();
      }

      if (KeyboardKey.ENTER === key || KeyboardKey.RIGHT === key || KeyboardKey.LEFT === key) {
        if (GameOperation.DEBUG === operation) {
          api.getGames().getRunningGame().then((config): void => {
            if (!config) {
              unbindEvents();
              client.getPopup().back();
            }
          });
        } else {
          unbindEvents();
          client.getPopup().clearHistory().back();
        }
      }
    }
  };

  function on_run(event: TaskEvent.RUN, data: TaskRunEvent): void {
    if (TaskType.KERNEL === data.type || TaskType.PLUGINS === data.type) {
      running = true;
      push_line('Kernel start.');
      push_line(data.cmd);

      // Установка плагинов не отменяется закрытием попапа: `PluginsTask` не
      // убивается по `kill()`. Блокируем выход, пока идут плагинные автослои,
      // чтобы пользователь не запустил вторую операцию поверх снапшотов.
      if (TaskType.PLUGINS === data.type) {
        block_exit = true;
      }
    }

    if (TaskType.FILE_SYSTEM === data.type) {
      running = true;
      block_exit = true;
      push_line('Start.');
      push_line(data.cmd);
    }

    if (TaskType.STEAM_RUNTIME === data.type) {
      running = true;
      block_exit = true;
      push_line(data.cmd);
    }

    if (TaskType.REPOSITORIES === data.type || TaskType.UPDATES === data.type || TaskType.LAYERS === data.type) {
      running = true;
      block_exit = true;
      push_line(data.cmd);
    }
  }

  function on_log(event: TaskEvent.LOG, data: TaskLogEvent): void {
    if (TaskType.KERNEL === data.type || TaskType.FILE_SYSTEM === data.type
      || TaskType.REPOSITORIES === data.type || TaskType.STEAM_RUNTIME === data.type
      || TaskType.UPDATES === data.type || TaskType.PLUGINS === data.type
      || TaskType.LAYERS === data.type) {
      push_line(data.line);
    }
  }

  /**
   * Завершить операцию и разрешить выход. Ошибка задачи может прийти без
   * `RUN`/`EXIT`: например, установка плагина падает на скачивании релиза
   * до первого wine-процесса. Раньше в этом случае `running` и `completed`
   * оставались false, условие `(running || completed)` не выполнялось, и
   * попап с заголовком Running нельзя было закрыть ни ESC, ни Enter.
   */
  function complete_operation(): void {
    flush_lines();
    running = false;
    completed = true;
    block_exit = false;
  }

  function on_error(event: TaskEvent.ERROR, data: TaskErrorEvent): void {
    push_line(data.error);

    // В инициализации prefix ошибка может быть промежуточной: попап
    // закрывают `PrefixEvent.CREATED/FAILED`, а не отдельный TaskEvent.ERROR.
    if (GameOperation.PREFIX !== operation) {
      /**
       * Сбой снапшота автослоя не отменяет запрошенную программу: после него
       * всё равно запускается kernel, и попап должен остаться закрываемым
       * только по настоящему завершению задачи.
       */
      const auto_layer_error: boolean = TaskType.LAYERS === data.type && layers_pipeline && !manual_layers;

      if (!auto_layer_error) {
        complete_operation();
      }
    }
  }

  function on_bus(event: TaskEvent.BUS, body: BodyBus): void {
    if (BusModule.ISO === body.module) {
      const value: IsoData = body.value;
      push_line(`${body.module}.${body.event}: ${value.basename} (${value.src} -> ${value.dest})`);
    }

    if (BusModule.PREFIX === body.module && PrefixEvent.CREATED === body.event) {
      if (GameOperation.PREFIX === operation) {
        // Последние строки установки должны попасть в журнал до закрытия.
        complete_operation();
        formData.runCallback();
      }
    }

    if (BusModule.PREFIX === body.module && PrefixEvent.WARNING === body.event) {
      push_line(String(body.value));
    }

    if (BusModule.PREFIX === body.module && PrefixEvent.FAILED === body.event) {
      push_line(`Prefix initialization failed: ${String(body.value)}`);

      if (GameOperation.PREFIX === operation) {
        progress = false;
        complete_operation();
      }
    }
  }

  function on_progress(event: TaskEvent.PROGRESS, data: TaskProgressEvent): void {
    if (Boolean(data.progress.success)) {
      progress = false;
      return;
    }

    if (data.progress.name !== progress_data.name) {
      push_line(data.progress.name || '');
    }

    progress_data = data.progress;
    progress = true;
  }

  function on_exit(event: TaskEvent.EXIT, data: TaskExitEvent): void {
    if (TaskType.STEAM_RUNTIME === data.type) {
      push_line('Steam runtime exit.');

      // В инициализации prefix сразу после runtime начинаются шаги prefix,
      // поэтому попап не закрываем: его закроет `PrefixEvent.CREATED/FAILED`.
      if (GameOperation.PREFIX !== operation) {
        complete_operation();
      }
    }

    if (TaskType.KERNEL === data.type || TaskType.PLUGINS === data.type) {
      push_line('Kernel exit.');

      main_done = true;

      // PLUGINS EXIT приходит и при успехе, и при ошибке: попап должен
      // стать закрываемым и без коллбэка Menu.
      if (GameOperation.INSTALL_DISK_IMAGE !== operation && GameOperation.PREFIX !== operation) {
        complete_operation();
      }
    }

    if (TaskType.LAYERS === data.type) {
      push_line('Layer operation complete.');

      /**
       * Ручная сессия закрывается по своему `EXIT`. В автослоях `EXIT`
       * снапшота `before` не закрывает попап, а `EXIT` снапшота `after`
       * закрывает его уже после завершения основной задачи. Без второго
       * условия `LAYERS RUN` снапшота `after` снова ставил `block_exit=true`
       * и попап оставался навсегда с «Press any key to exit» и заблокированным
       * выходом. Prefix не закрывается по Layers: его закрывает PrefixEvent.
       */
      if (GameOperation.PREFIX !== operation && (manual_layers || (layers_pipeline && main_done))) {
        complete_operation();
      }

      return;
    }

    if ((TaskType.FILE_SYSTEM === data.type || TaskType.REPOSITORIES === data.type
      || TaskType.UPDATES === data.type)
      && GameOperation.PREFIX !== operation) {
      if (TaskType.UPDATES === data.type) {
        main_done = true;
      }

      push_line('Complete.');
      complete_operation();
    }

    if (args?.blockExit) {
      complete_operation();
    }
  }

  export function bindEvents(): void {
    client.getKeyboard().on(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
    tasks.on(TaskEvent.RUN, on_run);
    tasks.on(TaskEvent.LOG, on_log);
    tasks.on(TaskEvent.ERROR, on_error);
    tasks.on(TaskEvent.BUS, on_bus);
    tasks.on(TaskEvent.PROGRESS, on_progress);
    tasks.on(TaskEvent.EXIT, on_exit);
  }

  export function unbindEvents(): void {
    client.getKeyboard().off(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
    tasks.off(TaskEvent.RUN, on_run);
    tasks.off(TaskEvent.LOG, on_log);
    tasks.off(TaskEvent.ERROR, on_error);
    tasks.off(TaskEvent.BUS, on_bus);
    tasks.off(TaskEvent.PROGRESS, on_progress);
    tasks.off(TaskEvent.EXIT, on_exit);
  }

  onMount(() => {
    bindEvents();

    const run = async (): Promise<void> => {
      if (GameOperation.INSTALL_FILE === operation) {
        await api.getKernel().install(`"${formData.getPath()}"`);
      } else if (GameOperation.DEBUG === operation) {
        await api.getGames().debugById(item.id);
      } else if (GameOperation.INSTALL_DISK_IMAGE === operation) {
        const mounted_path: string = await api.getIso().mount(formData.getPath());
        formData.setFileManagerRootPath(mounted_path);
        formData.setOperation(GameOperation.INSTALL_FILE);
        formData.setFileManagerImage(true);
        formData.setFileManagerMountImage(true);
        client.getPopup().open(PopupNames.FILE_MANAGER, formData);
      } else if (GameOperation.PREFIX === operation) {
        await api.getPrefix().sendLastProgress();
      } else if (GameOperation.COPY_GAME === operation) {
        await api.getFileSystem().cp(
          formData.getPath(),
          `${await api.getAppFolders().getGamesDir()}/${await api.getFileSystem().basename(formData.getPath())}`,
        );
      } else if (GameOperation.MOVE_GAME === operation) {
        await api.getFileSystem().mv(
          formData.getPath(),
          `${await api.getAppFolders().getGamesDir()}/${await api.getFileSystem().basename(formData.getPath())}`,
        );
      } else if (GameOperation.SYMLINK_GAME === operation) {
        await api.getFileSystem().ln(
          formData.getPath(),
          `${await api.getAppFolders().getGamesDir()}/${await api.getFileSystem().basename(formData.getPath())}`,
        );
      } else if (GameOperation.WINETRICKS === operation) {
        const trick: WineTrickItemType = client.getPopup().getArguments();
        await api.getKernel().winetricks(trick.name);
      } else if (GameOperation.RUNNER_INSTALL === operation) {
        const runner: ItemType = client.getPopup().getArguments();
        await api.getRepositories().installRunner(runner.url || runner.path || '');
      }
    };

    run().catch((error: unknown): void => {
      console.error('[ProteWine] operation failed:', error);
      on_error(TaskEvent.ERROR, {error: (error as Error).message, type: tasks.getType(), date: ''});

      // `on_error` уже завершил операцию, кроме prefix: там финал приходит
      // через `PrefixEvent.FAILED`, и закрывать попап здесь нельзя.
      if (GameOperation.PREFIX !== operation) {
        complete_operation();
      }
    });
  });

  onDestroy(() => {
    if (undefined !== flush_timer) {
      clearTimeout(flush_timer);
      flush_timer = undefined;
    }

    pending_lines = [];
    unbindEvents();

    if (running) {
      if (GameOperation.INSTALL_FILE === operation) {
        const finish: boolean = tasks.isFinish();

        if (!finish && TaskType.KERNEL === tasks.getType()) {
          tasks.kill();
        }
      } else if (GameOperation.DEBUG === operation) {
        api.getGames().kill();
      }
    }

    if (formData.isFileManagerImage() && !formData.isFileManagerMountImage()) {
      api.getIso().unmount().catch((error: unknown): void => {
        console.error('[ProteWine] ISO unmount failed:', error);
      });
    }

    if (GameOperation.RUNNER_INSTALL === operation) {
      formData.runCallback();
    }
  });
</script>

<PopupFrame header_right={header_label} onresize={on_resize} content_style="justify-content: center;">
  {#snippet children()}
    <div style="position: absolute; top: 0; left: 50px; right: 50px; height: {progress ? Math.max(0, content_height - 125) : content_height}px;">
      <List
        bind:this={list}
        {items}
        headersDummy={Math.max(0, Math.trunc((viewport_height - 200) / 30 / 2) - 1)}
        paddingIndent={0}
        itemSize={30}
        itemSpace={40}
        itemCenter={true}
        horizontal={false}
        extendItemClass="vertical-item"
        type={StickerType.LOG}
        sounds={false}
      />
    </div>

    <div
      style="position: absolute; top: {Math.max(0, content_height - 125)}px; left: 50px; right: 50px; height: 100px; display: flex; flex-direction: column; justify-content: center; align-items: center; background-color: rgba(0,212,255,0.3); opacity: {progress ? 1 : 0};"
    >
      <div style="position: absolute; top: 0; left: 0; width: 100%; height: 1px; background-color: rgba(255,255,255,0.8);"></div>
      <div style="position: absolute; bottom: 0; left: 0; width: 100%; height: 1px; background-color: rgba(255,255,255,0.8);"></div>

      <text style="font-size: 18px; line-height: 27px; text-align: center;">{Math.trunc(progress_data.progress)}%</text>
      <Progress value={progress_data.progress} style="width: 80%; margin-top: 0px;" />
      <text style="display: flex; justify-content: center; font-size: 18px; line-height: 27px; text-align: center;">{progress_line}</text>
    </div>
  {/snippet}

  {#snippet footer()}
    {#if running}
      <Loader style="margin-top: 10px;" />
    {:else if completed}
      <div style="display: flex; justify-content: center; align-items: center; width: 100%;">
        <text style="font-size: 18px; line-height: 27px;">Press any key to exit.</text>
      </div>
    {/if}
  {/snippet}
</PopupFrame>
