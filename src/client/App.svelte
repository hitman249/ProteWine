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
  import {client} from './modules/runtime.ts';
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

    if (PopupNames.FIND_LINKS === name) {
      menu?.getMenu().clearGames();
    }
  };

  const on_close = (event: PopupEvents.CLOSE, name: PopupNames): void => {
    menu?.bindEvents();
    show_popup = false;
    show_menu = true;
  };

  popup.on(PopupEvents.OPEN, on_open);
  popup.on(PopupEvents.CLOSE, on_close);

  onMount(() => {
    api.getPrefix().isProcessed().then((processed: boolean): void => {
      if (!processed) {
        return;
      }

      const data: FormData<void> = new FormData();
      data.setOperation(GameOperation.PREFIX);
      data.setCallback((): void => {
        menu?.updateWineVersion();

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
    {/if}
  {/if}
</div>
