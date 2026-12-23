<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import Loader from '../Loader.svelte';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import type FormData from '../../models/form-data.ts';
  import type {MenuItem} from '../../modules/menu.ts';
  import type Config from '../../models/config.ts';
  import type {GpuixEvent} from 'gpuix-svelte';

  const formData: FormData<MenuItem> = client.getPopup().getData();
  const model: MenuItem = formData.getData();
  const api = client.getApi();

  let loading: boolean = $state(true);
  let items: Array<{label: string, value: string}> = $state([]);

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey, source?: GpuixEvent): void => {
    if (!client.getPopup().isOpen(PopupNames.INFO)) {
      return;
    }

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

    api.getGames().getInfoById(model.id).then((config: Config): void => {
      const labels: Array<{label: string, value: string}> = [
        {label: 'Title', value: config.title},
        {label: 'Time', value: config.time},
        {label: 'Size', value: config.size},
        {label: 'Path', value: `C:${config.path}`},
      ];

      if (config.arguments) {
        labels.push({label: 'Arguments', value: config.arguments});
      }

      items = labels;
      loading = false;
    }).catch((error: unknown): void => {
      console.error('[ProteWine] game info failed:', error);
      loading = false;
    });
  });

  onDestroy(() => {
    unbindEvents();
  });
</script>

<PopupFrame header_right="Info">
  {#snippet children()}
    <div style="display: flex; flex-direction: column; justify-content: center; align-items: center; width: 100%; height: 100%;">
      {#each items as item (item.label)}
        <div style="display: flex; flex-direction: row; align-items: center; height: 40px; font-size: 20px; line-height: 30px;">
          <text style="display: flex; width: 200px; justify-content: end; padding-right: 40px; font-weight: bold;">{item.label}:</text>
          <text style="display: flex; width: 500px; justify-content: start;">{item.value}</text>
        </div>
      {/each}
    </div>
  {/snippet}

  {#snippet footer()}
    {#if loading}
      <Loader style="margin-top: 10px;" />
    {/if}
  {/snippet}
</PopupFrame>
