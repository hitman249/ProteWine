import $app from './server/app.ts';
import type {AppHost} from './server/app.ts';
import Arguments from './server/arguments.ts';
import {GamesEvent} from './server/modules/games/index.ts';
import {Backgrounds} from './server/modules/plugins/types.ts';
import {client} from './client/modules/runtime.ts';
import {activate_window, minimize_window} from 'gpuix-svelte';

export type BootResult = {
  fullscreen: boolean,
  /** Сохранённый фон окна; `undefined` — случайный выбор на этот запуск. */
  background?: string,
  /** Режим запуска: обычное меню или отдельное окно FPS Test. */
  mode?: 'fps-test',
};

/** Размер окна по умолчанию; он же — минимальный размер (окно не ужимается меньше). */
export const WINDOW_WIDTH: number = 1280;
export const WINDOW_HEIGHT: number = 720;

/**
 * Svelte 5's client runtime switches `tick()` to the async branch when it sees
 * a custom renderer, and that branch races requestAnimationFrame with a timer.
 * GPUI has no DOM frame callback, so the equivalent is a short timer. Nothing
 * else in this app uses animation frames.
 */
type FrameGlobal = {
  requestAnimationFrame?: (callback: (time: number) => void) => number,
  cancelAnimationFrame?: (handle: number) => void,
};

const frame_global: FrameGlobal = globalThis as unknown as FrameGlobal;

frame_global.requestAnimationFrame ??= (callback: (time: number) => void): number => {
  return setTimeout((): void => callback(performance.now()), 16) as unknown as number;
};

frame_global.cancelAnimationFrame ??= (handle: number): void => {
  clearTimeout(handle as unknown as ReturnType<typeof setTimeout>);
};

let quitting: boolean = false;

/**
 * The Electron build quit the native window first and then the app. In one
 * process the host quits the running kernel and exits, which is what the
 * native title bar's close button does as well.
 */
async function quit(): Promise<void> {
  if (quitting) {
    return;
  }

  quitting = true;

  client.getGamepad().shutdown();

  // Прокси и демонтаж ФС независимы: параллельный запуск убирает лишнюю
  // последовательную задержку, из-за которой окно висело после выбора Exit.
  const [proxy, system, fpsTest]: PromiseSettledResult<void>[] = await Promise.allSettled([
    // Остановка прокси пишет пул и политику доменов на диск до выхода.
    $app.getProxy().stop(),
    $app.getSystem().closeApp(),
    // Отдельное окно Test — самостоятельный процесс и не гаснет вместе с меню.
    $app.getMangoHud().closeTest(),
  ]);

  if ('rejected' === proxy.status) {
    console.error('[ProteWine] proxy shutdown failed:', proxy.reason);
  }

  if ('rejected' === system.status) {
    console.error('[ProteWine] shutdown failed:', system.reason);
  }

  if ('rejected' === fpsTest.status) {
    console.error('[ProteWine] FPS test shutdown failed:', fpsTest.reason);
  }

  core.quit(0);
}

export async function bootstrap(): Promise<BootResult | undefined> {
  const arguments_: Arguments = new Arguments();

  if (arguments_.isFpsTest()) {
    // Окно Test не поднимает серверные модули (прокси, prefix, задачи): ему
    // нужен только Vulkan-инстанс wgpu и подключённый к нему слой MangoHud.
    // `--fullscreen` передаёт режим основного окна, если оно раскрыто на весь экран.
    return {
      fullscreen: arguments_.isFullscreen(),
      background: 'fps_test',
      mode: 'fps-test',
    };
  }

  const host: AppHost = {
    isHeadless: (): boolean => arguments_.isHeadless(),
    minimize: (): void => minimize_window(),
    activate: (): void => activate_window(),
    quit: quit,
    getWindowSize: () => ({width: WINDOW_WIDTH, height: WINDOW_HEIGHT}),
  };

  $app.setHost(host);

  try {
    await $app.init();
  } catch (error) {
    console.error('[ProteWine] server initialization failed:', error);
  }
  await client.init();

  const gameId: string = arguments_.getGameId();

  if (gameId) {
    // Запуск игры обязан ждать стартовой инициализации: prefix создаётся
    // заданием, а старт игры занял бы единственный слот `Tasks`.
    await $app.waitStartup();

    $app.getGames().on(GamesEvent.EXIT, (): void => {
      void quit();
    });

    if (!await $app.getGames().runById(gameId)) {
      await quit();
      return;
    }

    await new Promise<void>((resolve: () => void): void => {
      $app.getGames().once(GamesEvent.EXIT, (): void => resolve());
    });

    await quit();
    return;
  }

  if (arguments_.isHeadless()) {
    await quit();
    return;
  }

  const background: Backgrounds = $app.getSettings().getBackground();

  return {
    fullscreen: arguments_.isFullscreen(),
    background: Backgrounds.RANDOM === background ? undefined : background,
  };
}
