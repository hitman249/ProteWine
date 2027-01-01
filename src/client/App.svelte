<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import MenuWidget from './components/Menu.svelte';
  import PopupGame from './components/popups/PopupGame.svelte';
  import PopupFileManager from './components/popups/PopupFileManager.svelte';
  import PopupExecuting from './components/popups/PopupExecuting.svelte';
  import PopupFindLinks from './components/popups/PopupFindLinks.svelte';
  import PopupGallery from './components/popups/PopupGallery.svelte';
  import PopupYesNo from './components/popups/PopupYesNo.svelte';
  import PopupInput from './components/popups/PopupInput.svelte';
  import PopupInfo from './components/popups/PopupInfo.svelte';
  import PopupWinetricks from './components/popups/PopupWinetricks.svelte';
  import PopupRunners from './components/popups/PopupRunners.svelte';
  import PopupConfig from './components/popups/PopupConfig.svelte';
  import PopupDatabase from './components/popups/PopupDatabase.svelte';
  import PopupRegistry from './components/popups/PopupRegistry.svelte';
  import PopupEditor from './components/popups/PopupEditor.svelte';
  import PopupArchive from './components/popups/PopupArchive.svelte';
  import PopupGamepadMapping from './components/popups/PopupGamepadMapping.svelte';
  import PopupStreamHost from './components/popups/PopupStreamHost.svelte';
  import PopupStreamClient from './components/popups/PopupStreamClient.svelte';
  import SystemInfo from './components/SystemInfo.svelte';
  import GamepadTooltip from './components/GamepadTooltip.svelte';
  import {client} from './modules/runtime.ts';
  import {set_full_zone, ZoneName} from './modules/overlap.svelte.ts';
  import {set_info_enabled, invalidate_system_info} from './modules/system-info.svelte.ts';
  import type {SettingsType} from '../server/modules/settings';
  import {PopupEvents, PopupNames} from './modules/popup.ts';
  import FormData, {GameOperation} from './models/form-data.ts';
  import type Config from './models/config.ts';
  import {MenuItem} from './modules/menu.ts';
  import type Popup from './modules/popup.ts';

  type MenuHandle = {
    bindEvents(): void,
    unbindEvents(): void,
    updateWineVersion(): Promise<void>,
    getMenu(): {clearGames(): void},
  };

  const api = client.getApi();
  const popup: Popup = client.getPopup();

  let menu: MenuHandle | undefined = $state();
  let show_menu: boolean = $state(true);
  let name_popup: PopupNames | undefined = $state(undefined);
  let show_popup: boolean = $state(false);

  const on_open = (event: PopupEvents.OPEN, name: PopupNames): void => {
    menu?.unbindEvents();
    show_menu = false;
    name_popup = name;
    show_popup = true;
    // Зона ставится сразу в обработчике, а не только в эффекте: карточка
    // должна начать гаснуть в том же кадре, где появился попап.
    set_full_zone(ZoneName.POPUP, true);

    if (PopupNames.FIND_LINKS === name) {
      menu?.getMenu().clearGames();
    }
  };

  const on_close = (event: PopupEvents.CLOSE, name: PopupNames): void => {
    menu?.bindEvents();
    show_popup = false;
    show_menu = true;
    set_full_zone(ZoneName.POPUP, false);
  };

  popup.on(PopupEvents.OPEN, on_open);
  popup.on(PopupEvents.CLOSE, on_close);

  /**
   * Зеркало зоны попапа для переходов, которые не идут через обработчики
   * `Popup`: держит зону в согласии с `show_popup` на каждом кадре.
   */
  $effect((): void => {
    set_full_zone(ZoneName.POPUP, show_popup);
  });

  onMount(() => {
    api.getSettings().get().then((config: SettingsType): void => {
      // В settings.json старых версий ключа `info` нет: значение по умолчанию — включено.
      set_info_enabled(Boolean(config.info ?? true));
    }).catch((error: unknown): void => {
      console.error('[ProteWine] info setting failed:', error);
    });

    api.getPrefix().isProcessed().then((processed: boolean): void => {
      if (!processed) {
        return;
      }

      const data: FormData<void> = new FormData();
      data.setOperation(GameOperation.PREFIX);
      data.setCallback((): void => {
        menu?.updateWineVersion();
        // При первом запуске prefix создаётся после того, как карточка уже
        // успела снять данные: плагины (DXVK/VKD3D/D7VK/GXVK) установлены
        // позже, поэтому снимок обязан пересобраться.
        invalidate_system_info();

        if (popup.isOpen(PopupNames.EXECUTING)) {
          popup.clearHistory().back();
        }
      });

      popup.open(PopupNames.EXECUTING, data);
    }).catch((error: unknown): void => {
      console.error('[ProteWine] prefix state failed:', error);
    });

    api.getGames().getRunningGame().then((config: Config | undefined): void => {
      if (!config) {
        return;
      }

      const data: FormData<MenuItem> = new FormData(new MenuItem(config.toObject(), undefined, 0));
      popup.open(PopupNames.RUN_GAME, data);
    }).catch((error: unknown): void => {
      console.error('[ProteWine] running game lookup failed:', error);
    });
  });

  onDestroy(() => {
    popup.off(PopupEvents.OPEN, on_open);
    popup.off(PopupEvents.CLOSE, on_close);
  });
</script>

<div style="position: relative; width: 100%; height: 100%;">
  <MenuWidget bind:this={menu} {popup} style="opacity: {show_menu ? 1 : 0};" />

  {#if show_popup}
    {#if PopupNames.RUN_GAME === name_popup}
      <PopupGame />
    {:else if PopupNames.FILE_MANAGER === name_popup}
      <PopupFileManager />
    {:else if PopupNames.EXECUTING === name_popup}
      <PopupExecuting />
    {:else if PopupNames.FIND_LINKS === name_popup}
      <PopupFindLinks />
    {:else if PopupNames.GALLERY === name_popup}
      <PopupGallery />
    {:else if PopupNames.YES_NO === name_popup}
      <PopupYesNo />
    {:else if PopupNames.INPUT === name_popup}
      <PopupInput />
    {:else if PopupNames.INFO === name_popup}
      <PopupInfo />
    {:else if PopupNames.WINETRICKS === name_popup}
      <PopupWinetricks />
    {:else if PopupNames.CONFIG === name_popup}
      <PopupConfig />
    {:else if PopupNames.RUNNER === name_popup}
      <PopupRunners />
    {:else if PopupNames.DATABASE === name_popup}
      <PopupDatabase />
    {:else if PopupNames.REGISTRY === name_popup}
      <PopupRegistry />
    {:else if PopupNames.ENV === name_popup || PopupNames.FILE_EDITOR === name_popup}
      <PopupEditor />
    {:else if PopupNames.ARCHIVE === name_popup}
      <PopupArchive />
    {:else if PopupNames.GAMEPAD_MAPPING === name_popup}
      <PopupGamepadMapping />
    {:else if PopupNames.STREAM_HOST === name_popup}
      <PopupStreamHost />
    {:else if PopupNames.STREAM_CLIENT === name_popup}
      <PopupStreamClient />
    {/if}
  {/if}

  <!-- Последний узел красится поверх всех остальных: карточка не может быть перекрыта ничем. -->
  <SystemInfo />
  <GamepadTooltip />
</div>
