<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import Progress from '../Progress.svelte';
  import Icon from '../icons/Icon.svelte';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {TaskEvent} from '../../../server/modules/tasks/types.ts';
  import {TaskType, type TaskExitEvent} from '../../../server/modules/tasks/types.ts';
  import type FormData from '../../models/form-data.ts';
  import type {MenuItem} from '../../modules/menu.ts';

  const formData: FormData<MenuItem> = client.getPopup().getData();
  const item: MenuItem = formData.getData();
  /** Выбран ли запуск `Play & FPS`: флаг положил `Menu.svelte` в `additionalData`. */
  const fps: boolean = Boolean((formData.getAdditionalData() as {fps?: boolean} | undefined)?.fps);
  const api = client.getApi();
  const tasks = api.getTasks();

  let width: number = $state(0);
  let height: number = $state(0);
  let animate: boolean = $state(false);
  let value: number = $state(0);
  let progress_timer: ReturnType<typeof setTimeout> | undefined;
  let animate_timer: ReturnType<typeof setTimeout> | undefined;

  function percent_up(): void {
    progress_timer = setTimeout((): void => {
      value = value >= 100 ? 0 : value + 5;
      percent_up();
    }, 1000);
  }

  function on_resize(next_width: number, next_height: number): void {
    width = next_width;
    height = next_height;
  }

  /**
   * `PopupFrame`: header 97 px, footer 100 px. Постер лежит внутри `.left`,
   * который уже стоит после header и имеет `margin-left: 50px`, поэтому его
   * `left/top` — координаты колонки, а не всего попапа. В эталоне постер был
   * абсолютным элементом самого попапа, и `leftRect.top` добавлялся к `top`;
   * здесь этот сдвиг уже даёт контейнер. Иначе header учитывается дважды и
   * постер уезжает вниз под нижнюю декоративную линию.
   */
  const content_height: number = $derived(Math.max(0, height - 197));
  const left_width: number = $derived(Math.max(0, width * 0.3 - 50));
  const right_width: number = $derived(Math.max(0, width * 0.7 - 100));
  const poster_width: number = 250;
  const poster_height: number = $derived(poster_width * (238 / 159));
  const target_left: number = $derived(left_width / 2 - poster_width / 4);
  const target_top: number = $derived(content_height / 2 - poster_height / 2);

  const initial_rect = {
    width: 73,
    height: 110,
    left: 218,
    top: 185,
  };

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.RUN_GAME)) {
      return;
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key) {
      unbindEvents();
      client.getPopup().back();
    }
  };

  function on_exit(event: TaskEvent.EXIT, data: TaskExitEvent): void {
    if (TaskType.KERNEL === data.type) {
      unbindEvents();
      client.getPopup().back();
    }
  }

  export function bindEvents(): void {
    client.getKeyboard().on(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  export function unbindEvents(): void {
    client.getKeyboard().off(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  onMount(() => {
    bindEvents();
    tasks.on(TaskEvent.EXIT, on_exit);
    percent_up();

    api.getGames().getRunningGame().then(async (config): Promise<void> => {
      // ESC мог закрыть попап до того, как `getRunningGame()` ответил. Без
      // этой проверки игра запустилась бы уже после закрытия попапа.
      if (!client.getPopup().isOpen(PopupNames.RUN_GAME)) {
        return;
      }

      if (!config) {
        await api.getGames().runById(item.id, fps);
      }
    }).catch((error: unknown): void => {
      console.error('[ProteWine] game launch failed:', error);
    });

    animate_timer = setTimeout((): void => {
      animate = true;
    }, 100);
  });

  onDestroy(() => {
    api.getGames().kill();
    tasks.off(TaskEvent.EXIT, on_exit);
    unbindEvents();

    if (progress_timer) {
      clearTimeout(progress_timer);
    }

    if (animate_timer) {
      clearTimeout(animate_timer);
    }
  });
</script>

<PopupFrame header_right="Running" onresize={on_resize}>
  {#snippet children()}
    <div style="display: flex; flex-direction: row; width: 100%; height: 100%;">
      <div style="position: relative; width: {left_width}px; height: 100%; margin-left: 50px; flex-shrink: 0;">
        {#if item?.poster}
          <img
            src={item.poster}
            alt=""
            objectfit="contain"
            motion={{
              initial: initial_rect,
              animate: {width: poster_width, height: poster_height, left: target_left, top: target_top},
              transition: {duration: 0.5, delay: 0.1, ease: 'easeInOut'},
            }}
            style="position: absolute; left: {target_left}px; top: {target_top}px; width: {poster_width}px; height: {poster_height}px; border-radius: 5px;"
          />
        {:else}
          <div
            style="position: absolute; left: {(target_left + poster_width / 2 - 80)}px; top: {(target_top + poster_height / 2 - 80)}px; opacity: {animate ? 1 : 0};"
          >
            <Icon icon="dice" size={160} />
          </div>
        {/if}
      </div>

      <div style="display: flex; flex-direction: column; width: {right_width}px; height: 100%; margin-left: 100px; justify-content: center; align-items: center; flex-shrink: 0;">
        <text style="font-size: 24px; line-height: 36px; margin-bottom: 20px; text-align: left;">{item?.title || ''}</text>
        <Progress {value} style="opacity: {animate ? 1 : 0};" />
      </div>
    </div>
  {/snippet}
</PopupFrame>
