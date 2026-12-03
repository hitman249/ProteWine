import {render, toggle_fullscreen} from 'gpuix-svelte';
import App from './src/client/App.svelte';
import type {GpuixEvent} from 'gpuix-svelte';
import {bootstrap} from './src/setup.ts';
import {client} from './src/client/modules/runtime.ts';

const app_options = {
  name: 'ProteWine',
  identifier: 'com.protewine',
  description: 'Portable Windows application with Wine technology.',
  icon: './assets/icon.png',
};

const boot = await bootstrap();

render(App, {
  title: 'ProteWine',
  width: 1280,
  height: 720,
  tabNavigation: false,
  titlebar: boot?.fullscreen ? false : 'auto',
  app: app_options,
  // Иконка окна из встроенных байтов, а не путь к файлу (см. `app.ts`).
  icon: core.assets.icon(),
  onKeyDown: (event: GpuixEvent): void => client.getKeyboard().press(event),
  onKeyUp: (event: GpuixEvent): void => client.getKeyboard().release(event),
});

if (boot?.fullscreen) {
  toggle_fullscreen();
}
