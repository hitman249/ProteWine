<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import {focus_element, on_window_key, type GpuixEvent, type GpuixTheme, type ShadowNode} from 'gpuix-svelte';
  import Icon from '../icons/Icon.svelte';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import type FormData from '../../models/form-data.ts';
  import type {MenuItem} from '../../modules/menu.ts';

  /** Аргументы редактора: путь в заголовке, текст и признак просмотра без записи. */
  type EditorData = {
    path: string,
    value: string,
    readOnly?: boolean,
  };

  /** Геометрия окна редактора текста (макет `tmp/env.png` в масштабе 1280×720). */
  const ROOT_PAD_SIDE: number = 53;
  const ROOT_PAD_TOP: number = 60;
  const ROOT_PAD_BOTTOM: number = 70;
  const CARD_PAD_SIDE: number = 21;
  const CARD_PAD_BOTTOM: number = 18;
  const HEADER_HEIGHT: number = 57;
  const HINT_MARGIN_TOP: number = 12;
  const HINT_HEIGHT: number = 28;
  const SEPARATOR_MARGIN_TOP: number = 10;
  const BUTTONS_MARGIN_TOP: number = 16;
  const BUTTONS_HEIGHT: number = 60;
  const BUTTONS_SIDE_PAD: number = 25;
  const BUTTON_GAP: number = 26;
  /** Высота всех элементов карточки, кроме редактора: 57+12+28+10+1+16+60+18. */
  const CARD_FIXED_HEIGHT: number = 202;
  /** Рамка и внутренние отступы textarea вокруг строк текста. */
  const EDITOR_CHROME_HEIGHT: number = 28;
  const EDITOR_LINE_HEIGHT: number = 30;
  const EDITOR_MIN_ROWS: number = 3;
  const EDITOR_DEFAULT_ROWS: number = 12;

  const FOCUS_EDITOR = 'editor';
  const FOCUS_SAVE = 'save';
  const FOCUS_DISCARD = 'discard';
  type FocusControl = 'editor' | 'save' | 'discard';
  const NAV_DOWN = 'down';
  const NAV_UP = 'up';
  const NAV_LEFT = 'left';
  const NAV_RIGHT = 'right';
  type NavDirection = 'down' | 'up' | 'left' | 'right';

  const EDITOR_THEME: GpuixTheme = {
    appearance: 'dark',
    bg: 'transparent',
    border: 'transparent',
    text: '#ffffff',
    textMuted: '#ffffff',
    accent: '#ffffff',
    caret: '#ffffff',
  };

  const formData: FormData<MenuItem> = client.getPopup().getData();
  const data: EditorData = client.getPopup().getArguments() || {path: '', value: ''};
  const read_only: boolean = Boolean(data.readOnly);

  function is_editor_open(): boolean {
    return client.getPopup().isOpen(PopupNames.ENV) || client.getPopup().isOpen(PopupNames.FILE_EDITOR);
  }
  const api = client.getApi();

  let text: string = $state(data.value || '');
  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let saving: boolean = $state(false);
  let closing: boolean = false;
  let editor_node: ShadowNode | undefined = $state();
  let save_node: ShadowNode | undefined = $state();
  let discard_node: ShadowNode | undefined = $state();
  let focused_control: FocusControl = $state(FOCUS_EDITOR);
  let nav_sequence: number = 0;
  let nav_command: string = $state('');

  const card_width: number = $derived(Math.max(0, viewport_width - ROOT_PAD_SIDE * 2));
  const card_height: number = $derived(Math.max(0, viewport_height - ROOT_PAD_TOP - ROOT_PAD_BOTTOM));
  const editor_rows: number = $derived.by((): number => {
    if (viewport_height <= 0) {
      return EDITOR_DEFAULT_ROWS;
    }

    const editor_height: number = Math.max(
      0,
      viewport_height - ROOT_PAD_TOP - ROOT_PAD_BOTTOM - CARD_FIXED_HEIGHT,
    );

    return Math.max(
      EDITOR_MIN_ROWS,
      Math.round((editor_height - EDITOR_CHROME_HEIGHT) / EDITOR_LINE_HEIGHT),
    );
  });

  function on_layout(event: GpuixEvent): void {
    viewport_width = event.width || 0;
    viewport_height = event.height || 0;
  }

  function close(): void {
    if (closing) {
      return;
    }

    closing = true;
    unbindEvents();
    client.getPopup().back();
  }

  function discard_click(): void {
    close();
  }

  async function save(): Promise<void> {
    if (saving || closing || read_only) {
      return;
    }

    saving = true;
    client.getSound().playEnter();

    try {
      // Колбэк меню асинхронный: попап закрывается только после записи `.env`.
      await formData.runCallback(text);
    } catch (error: unknown) {
      console.error('[ProteWine] env save failed:', error);
      saving = false;
      return;
    }

    close();
  }

  function save_click(): void {
    void save();
  }

  function on_focus_control(control: FocusControl): void {
    focused_control = control;
  }

  function focus_control(control: FocusControl): void {
    on_focus_control(control);

    if (FOCUS_EDITOR === control) {
      focus_element(editor_node);
      return;
    }

    if (FOCUS_SAVE === control) {
      focus_element(save_node);
      return;
    }

    focus_element(discard_node);
  }

  const focus_order = (): FocusControl[] => read_only
    ? [FOCUS_EDITOR, FOCUS_DISCARD]
    : [FOCUS_EDITOR, FOCUS_SAVE, FOCUS_DISCARD];

  function cycle_focus(forward: boolean): void {
    const order: FocusControl[] = focus_order();
    const current: number = order.indexOf(focused_control);
    const step: number = forward ? 1 : order.length - 1;
    const next: FocusControl = order[(current + step) % order.length];
    focus_control(next);
    client.getSound().playSelect();
  }

  function navigate_editor(direction: NavDirection): void {
    nav_sequence += 1;
    nav_command = `${nav_sequence}:${direction}`;
  }

  /**
   * Enter/Space на сфокусированной кнопке. Нативный click кнопки синтетический
   * (`dispatch` в renderer), поэтому событие клавиатуры останавливается здесь:
   * иначе его window-часть успевает дойти до уже вернувшего себе ввод меню,
   * когда попап закрылся в click-обработчике, и пункт открывается заново.
   */
  function button_key(event: GpuixEvent, activate: () => void): void {
    if (event.modifiers?.ctrl || event.modifiers?.cmd) {
      return;
    }

    const key: string = String(event.key || '').toLowerCase();

    if ('enter' !== key && 'space' !== key && ' ' !== key) {
      return;
    }

    event.preventDefault();
    event.stopPropagation();
    activate();
  }

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey, source?: GpuixEvent): void => {
    if (!is_editor_open()) {
      return;
    }

    // L1/R1 геймпада пришли как PAGE_UP/PAGE_DOWN; в редакторе это
    // прежние LEFT/RIGHT для перемещения по тексту и кнопкам.
    if (!source && KeyboardKey.PAGE_UP === key) {
      key = KeyboardKey.LEFT;
    }

    if (!source && KeyboardKey.PAGE_DOWN === key) {
      key = KeyboardKey.RIGHT;
    }

    if (KeyboardKey.ESC === key) {
      source?.preventDefault();
      close();
      return;
    }

    if (KeyboardKey.DOWN === key) {
      // Клавиатурную стрелку в редакторе обрабатывает нативный textarea (в конце
      // текста и прокрутки он сам переводит фокус на «Save Changes»). Геймпад
      // приходит без source, поэтому его стрелка передаётся текстом в редактор.
      if (!source && FOCUS_EDITOR === focused_control) {
        navigate_editor(NAV_DOWN);
      }

      return;
    }

    if (KeyboardKey.UP === key) {
      if (FOCUS_EDITOR === focused_control) {
        if (!source) {
          navigate_editor(NAV_UP);
        }

        return;
      }

      source?.preventDefault();
      focus_control(FOCUS_EDITOR);
      client.getSound().playSelect();
      return;
    }

    if (KeyboardKey.LEFT === key || KeyboardKey.RIGHT === key) {
      if (FOCUS_EDITOR === focused_control) {
        if (!source) {
          navigate_editor(KeyboardKey.LEFT === key ? NAV_LEFT : NAV_RIGHT);
        }

        return;
      }

      source?.preventDefault();

      if (read_only) {
        focus_control(FOCUS_EDITOR);
      } else {
        // У существующего редактора .env стрелки переключают только кнопки,
        // не возвращая фокус в textarea.
        focus_control(FOCUS_SAVE === focused_control ? FOCUS_DISCARD : FOCUS_SAVE);
      }

      client.getSound().playSelect();
      return;
    }

    // Геймпад приходит синтетическим KEY_DOWN без события окна: Enter активирует
    // сфокусированную кнопку (или сохраняет из редактора). У клавиатуры Enter
    // в textarea вставляет перенос строки, а Enter/Space на кнопке обрабатывает
    // её `onkeydown`.
    if (!source && KeyboardKey.ENTER === key) {
      if (FOCUS_DISCARD === focused_control || read_only) {
        discard_click();
      } else {
        save_click();
      }
    }
  };

  const windowKey = (event: GpuixEvent): void => {
    if (!is_editor_open()) {
      return;
    }

    const key: string = String(event.key || '').toLowerCase();

    // Общая навигация окна выключена (`tabNavigation: false`), поэтому Tab
    // переводит фокус между редактором и кнопками здесь.
    if ('tab' === key) {
      event.preventDefault();
      cycle_focus(!event.modifiers?.shift);
      return;
    }

    if ('enter' === key && (event.modifiers?.ctrl || event.modifiers?.cmd)) {
      event.preventDefault();

      if (!read_only) {
        void save();
      }
    }
  };

  function bindEvents(): void {
    client.getKeyboard().on(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  function unbindEvents(): void {
    client.getKeyboard().off(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  $effect((): (() => void) => {
    return on_window_key('keydown', windowKey);
  });

  onMount(() => {
    bindEvents();
    api.getNativeKeyboard().open().catch((error: unknown): void => {
      console.error('[ProteWine] on-screen keyboard failed:', error);
    });
  });

  onDestroy(() => {
    unbindEvents();
    api.getNativeKeyboard().close().catch((error: unknown): void => {
      console.error('[ProteWine] on-screen keyboard close failed:', error);
    });
  });
</script>

<div
  style="position: absolute; top: 0; left: 0; width: 100%; height: 100%;"
  onlayout={on_layout}
>
  <div
    style="position: absolute; left: {ROOT_PAD_SIDE}px; top: {ROOT_PAD_TOP}px; width: {card_width}px; height: {card_height}px; display: flex; flex-direction: column; color: #ffffff; font-family: sans-serif; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.55); border-radius: 18px; background-color: rgba(255,255,255,0.12); padding: 0 {CARD_PAD_SIDE}px {CARD_PAD_BOTTOM}px {CARD_PAD_SIDE}px;"
  >
    <div style="display: flex; align-items: center; justify-content: flex-end; width: 100%; height: {HEADER_HEIGHT}px;">
      <text style="width: 100%; min-width: 0; text-align: right; white-space: nowrap; overflow: hidden; text-overflow: ellipsis-start; font-size: 18px; line-height: 27px;">{data.path}</text>
    </div>

    <textarea
      autofocus
      readonly={read_only}
      {@attach (node: ShadowNode) => (editor_node = node)}
      onfocus={() => on_focus_control(FOCUS_EDITOR)}
      value={text}
      minRows={editor_rows}
      maxRows={editor_rows}
      cursorStart={true}
      navigateOnEnd={true}
      navCommand={nav_command}
      theme={EDITOR_THEME}
      onchange={(event: GpuixEvent): void => {
        text = String(event.value ?? '');
      }}
      style="flex-grow: 1; flex-basis: 0; min-height: 0; width: 100%; padding: 12px 8px 12px 16px; border-width: 2px; border-style: solid; border-color: rgba(255,255,255,0.82); border-radius: 10px; background-color: rgba(255,255,255,0.08); color: #ffffff; font-size: 20px; line-height: {EDITOR_LINE_HEIGHT}px;"
    ></textarea>

    <div style="display: flex; align-items: center; justify-content: center; width: 100%; height: {HINT_HEIGHT}px; margin-top: {HINT_MARGIN_TOP}px;">
      <text style="font-size: 18px; line-height: 27px; text-align: center;">{read_only ? 'Read-only preview. Press Esc to go back.' : 'To save, scroll down to the confirmation buttons.'}</text>
    </div>

    <div style="width: 100%; height: 1px; margin-top: {SEPARATOR_MARGIN_TOP}px; background-color: rgba(255,255,255,0.45);"></div>

    <div style="display: flex; flex-direction: row; gap: {BUTTON_GAP}px; width: 100%; height: {BUTTONS_HEIGHT}px; margin-top: {BUTTONS_MARGIN_TOP}px; padding: 0 {BUTTONS_SIDE_PAD}px;">
      {#if !read_only}
        <button
          class="action-button save-button"
          {@attach (node: ShadowNode) => (save_node = node)}
          onfocus={() => on_focus_control(FOCUS_SAVE)}
          onclick={save_click}
          onkeydown={(event: GpuixEvent): void => button_key(event, save_click)}
          hover="background: linear-gradient(180deg, rgba(255,255,255,0.55) 0%, rgba(255,255,255,0.18) 100%); border-color: rgba(255,255,255,0.95);"
        >
          <Icon icon="check" size={24} status="plain" />
          <text style="font-size: 20px; line-height: 28px;">Save Changes</text>
        </button>
      {/if}

      <button
        class="action-button discard-button"
        {@attach (node: ShadowNode) => (discard_node = node)}
        onfocus={() => on_focus_control(FOCUS_DISCARD)}
        onclick={discard_click}
        onkeydown={(event: GpuixEvent): void => button_key(event, discard_click)}
        hover="background: linear-gradient(180deg, rgba(255,255,255,0.34) 0%, rgba(255,255,255,0.12) 100%); border-color: rgba(255,255,255,0.7);"
      >
        <Icon icon="close" size={24} status="plain" />
        <text style="font-size: 20px; line-height: 28px;">{read_only ? 'Close' : 'Discard Changes'}</text>
      </button>
    </div>
  </div>
</div>

<style>
  .action-button {
    display: flex;
    flex-direction: row;
    align-items: center;
    justify-content: center;
    gap: 12px;
    flex-grow: 1;
    flex-basis: 0;
    min-width: 0;
    height: 60px;
    border-radius: 30px;
    border-width: 1px;
    border-style: solid;
    color: #ffffff;
    font-size: 20px;
    line-height: 28px;
    cursor: pointer;
  }
  .action-button:focus-visible {
    outline-width: 2px;
    outline-color: rgba(255,255,255,0.95);
    outline-offset: 3px;
  }
  .save-button {
    border-color: rgba(255,255,255,0.85);
    background: linear-gradient(180deg, rgba(255,255,255,0.43) 0%, rgba(255,255,255,0.13) 100%);
  }
  .discard-button {
    border-color: rgba(255,255,255,0.45);
    background: linear-gradient(180deg, rgba(255,255,255,0.24) 0%, rgba(255,255,255,0.05) 100%);
    color: rgba(255,255,255,0.85);
  }
</style>
