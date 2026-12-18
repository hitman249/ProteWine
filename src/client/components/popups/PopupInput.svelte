<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import type FormData from '../../models/form-data.ts';
  import type {MenuItem} from '../../modules/menu.ts';
  import type {GpuixEvent} from 'gpuix-svelte';

  const formData: FormData<MenuItem> = client.getPopup().getData();
  const data: {title: string, value: string} = client.getPopup().getArguments();
  const api = client.getApi();

  let value: string = $state(data.value || '');

  function save(): void {
    unbindEvents();
    formData.runCallback(value);
    client.getPopup().back();
  }

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.INPUT)) {
      return;
    }

    if (KeyboardKey.ENTER === key) {
      save();
      return;
    }

    if (KeyboardKey.ESC === key) {
      unbindEvents();
      client.getPopup().back();
    }
  };

  /**
   * Нативный single-line input привязывает Enter к действию Submit: keydown до
   * JS не доходит, поэтому сохранение идёт из `onsubmit`. ESC же привязки не
   * имеет и приходит сюда обычным keydown.
   */
  function input_key(event: GpuixEvent): void {
    const key: KeyboardKey | undefined = event.key === 'escape' ? KeyboardKey.ESC : undefined;

    if (!key) {
      return;
    }

    event.preventDefault();
    keyboardWatch(KeyboardPressEvent.KEY_DOWN, key);
  }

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
  });

  onDestroy(() => {
    unbindEvents();
    api.getNativeKeyboard().close().catch((error: unknown): void => {
      console.error('[ProteWine] on-screen keyboard close failed:', error);
    });
  });
</script>

<PopupFrame header_right={data.title}>
  {#snippet children()}
    <div style="display: flex; flex-direction: column; justify-content: flex-start; align-items: center; width: 100%; height: 100%; padding-top: 50px;">
      <div style="position: relative; width: 80%; background-color: rgba(255,255,255,0.7); padding: 2px; border-radius: 9px;">
        <div style="position: relative; background-color: rgba(0,0,0,0.2); padding: 1px; border-radius: 8px;">
          <input
            autofocus
            value={value}
            onchange={(event) => (value = event.value)}
            onkeydown={input_key}
            onsubmit={() => {
              client.getSound().playEnter();
              save();
            }}
            style="width: 100%; height: 50px; border-radius: 6px; padding-left: 15px; padding-right: 15px; font-size: 20px; line-height: 30px; border-width: 0; color: #000000; background-color: #ffffff;"
          />
        </div>
      </div>

      <text style="margin-top: 100px; font-size: 18px; line-height: 27px;">To save, press the confirmation button.</text>
    </div>
  {/snippet}
</PopupFrame>
