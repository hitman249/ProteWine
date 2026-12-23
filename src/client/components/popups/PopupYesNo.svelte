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
  const data: {title: string, description: string} = client.getPopup().getArguments();

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey, source?: GpuixEvent): void => {
    if (!client.getPopup().isOpen(PopupNames.YES_NO)) {
      return;
    }

    // L1/R1 геймпада (PAGE_UP/PAGE_DOWN) без списка сохраняют прежние LEFT/RIGHT.
    if (!source && KeyboardKey.PAGE_UP === key) {
      key = KeyboardKey.LEFT;
    }

    if (!source && KeyboardKey.PAGE_DOWN === key) {
      key = KeyboardKey.RIGHT;
    }

    if (KeyboardKey.DOWN === key || KeyboardKey.UP === key) {
      return;
    }

    if (KeyboardKey.ENTER === key) {
      unbindEvents();
      formData.runCallback();
      client.getPopup().back();
      return;
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
      unbindEvents();
      client.getPopup().back();
      formData.runRejectCallback();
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
  });

  onDestroy(() => {
    unbindEvents();
  });
</script>

<PopupFrame header_right={data.title}>
  {#snippet children()}
    <div style="display: flex; justify-content: center; align-items: center; width: 100%; height: 100%; font-size: 18px; line-height: 27px; text-align: center;">
      {data.description}
    </div>
  {/snippet}
</PopupFrame>
