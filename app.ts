import {render, toggle_fullscreen} from 'gpuix-svelte';
import App from './src/client/App.svelte';
import FpsTest from './src/client/components/FpsTest.svelte';
import {bootstrap, WINDOW_HEIGHT, WINDOW_WIDTH} from './src/setup.ts';
import {client} from './src/client/modules/runtime.ts';
import {fps_test_window} from './src/client/modules/fps-test.ts';
import type {GpuixEvent} from 'gpuix-svelte';

const FPS_TEST_WIDTH: number = 1280;
const FPS_TEST_HEIGHT: number = 720;
/** Простой мыши в окне Test, после которого курсор скрывается. */
const FPS_TEST_CURSOR_HIDE_MS: number = 3000;

const boot = await bootstrap();

if (boot?.mode === 'fps-test') {
  // Отдельное окно Test из `Prefix → FPS Settings` (процесс `--fps-test`):
  // сцена рисуется Vulkan-шейдером `fps_test`, HUD — слоем MangoHud.
  render(FpsTest, {
    title: 'FPS Test',
    width: FPS_TEST_WIDTH,
    height: FPS_TEST_HEIGHT,
    minWidth: 640,
    minHeight: 360,
    tabNavigation: false,
    titlebar: boot.fullscreen ? false : 'auto',
    background: boot.background,
    cursorAutoHideMs: FPS_TEST_CURSOR_HIDE_MS,
    app: {
      name: 'ProteWine FPS Test',
      identifier: 'com.protewine.fpstest',
      description: 'FPS monitoring appearance preview.',
      icon: './assets/icon.png',
    },
    icon: core.assets.icon(),
    onEvent: (event): void => fps_test_window.onWindowEvent(event),
    onKeyDown: (event: GpuixEvent): void => fps_test_window.onKeyDown(event),
    onKeyUp: (): void => undefined,
  });

  if (boot.fullscreen) {
    toggle_fullscreen();
  }
} else if (boot) {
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
