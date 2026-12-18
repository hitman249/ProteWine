import {render, toggle_fullscreen} from 'gpuix-svelte';
import App from './src/client/App.svelte';
import {bootstrap, WINDOW_HEIGHT, WINDOW_WIDTH} from './src/setup.ts';
import {client} from './src/client/modules/runtime.ts';
import type {GpuixEvent} from 'gpuix-svelte';

const boot = await bootstrap();
if (boot) {
  render(App, {
    title: 'ProteWine',
    width: WINDOW_WIDTH,
    height: WINDOW_HEIGHT,
    minWidth: WINDOW_WIDTH,
    minHeight: WINDOW_HEIGHT,
    tabNavigation: false,
    titlebar: boot.fullscreen ? false : 'auto',
    background: boot.background,
    app: {
      name: 'ProteWine',
      identifier: 'com.protewine',
      description: 'Portable Windows application with Wine technology.',
      icon: './assets/icon.png',
    },
    // В собранном бинаре файлового пути к иконке нет: окно получает PNG из
    // встроенных байтов (`core.assets.icon`) — X11 в `_NET_WM_ICON`,
    // Wayland — через `xdg-toplevel-icon-v1`.
    icon: core.assets.icon(),
    onEvent: (event): void => client.handleWindowEvent(event),
    onKeyDown: (event: GpuixEvent): void => client.getKeyboard().press(event),
    onKeyUp: (event: GpuixEvent): void => client.getKeyboard().release(event),
  });

  if (boot.fullscreen) {
    toggle_fullscreen();
  }
}
