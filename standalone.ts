import {render, toggle_fullscreen} from 'gpuix-svelte';
import App from './src/client/App.svelte';
import FpsTest from './src/client/components/FpsTest.svelte';
import type {GpuixEvent} from 'gpuix-svelte';
import {bootstrap, WINDOW_HEIGHT, WINDOW_WIDTH} from './src/setup.ts';
import {client} from './src/client/modules/runtime.ts';
import {fps_test_window} from './src/client/modules/fps-test.ts';

const app_options = {
  name: 'ProteWine',
  identifier: 'com.protewine',
  description: 'Portable Windows application with Wine technology.',
  icon: './assets/icon.png',
};

const boot = await bootstrap();

if (boot?.mode === 'fps-test') {
  render(FpsTest, {
    title: 'FPS Test',
    width: 1280,
    height: 720,
    minWidth: 640,
    minHeight: 360,
    tabNavigation: false,
    titlebar: boot.fullscreen ? false : 'auto',
    background: boot.background,
    // Окно Test: курсор скрывается после 3 с без движения мыши.
    cursorAutoHideMs: 3000,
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
} else {
  render(App, {
    title: 'ProteWine',
    width: WINDOW_WIDTH,
    height: WINDOW_HEIGHT,
    minWidth: WINDOW_WIDTH,
    minHeight: WINDOW_HEIGHT,
    tabNavigation: false,
    titlebar: boot?.fullscreen ? false : 'auto',
    app: app_options,
    // Иконка окна из встроенных байтов, а не путь к файлу (см. `app.ts`).
    icon: core.assets.icon(),
    onEvent: (event): void => client.handleWindowEvent(event),
    onKeyDown: (event: GpuixEvent): void => client.getKeyboard().press(event),
    onKeyUp: (event): void => client.getKeyboard().release(event),
  });

  if (boot?.fullscreen) {
    toggle_fullscreen();
  }
}
