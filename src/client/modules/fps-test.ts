import {normalize_key, KeyboardKey} from './keyboard';
import {
  exit_fullscreen_to_windowed,
  is_fullscreen,
  toggle_fullscreen,
  type GpuixEvent,
} from 'gpuix-svelte';
import type {
  CoreGamepadActionEvent,
  CoreGamepadConnectReport,
  CoreGamepadPollReport,
} from '../../types/core';

/** Частота опроса evdev: тот же шаг, что у игрового геймпада в основном окне. */
const POLL_INTERVAL_MS: number = 20;

/** Чётный clickCount — завершение очередного двойного клика (2, 4, ...). */
const DOUBLE_CLICK_DIVISOR: number = 2;

/**
 * Управление отдельным окном FPS Test (процесс `--fps-test`).
 *
 * Серверный `ClientApp` в этом режиме не инициализируется, поэтому окно само
 * слушает клавиатуру (Esc/Backspace), геймпад (кнопка Back) и двойной клик
 * мышью, как только получает фокус. Клавиатура/геймпад закрывают процесс окна,
 * двойной клик переключает полноэкранный режим.
 */
export default class FpsTestWindow {
  private enabled: boolean = false;
  private connected: boolean = false;
  private generation: number = 0;
  private timer: ReturnType<typeof setInterval> | undefined;

  public start(): void {
    this.setWindowState(true, false);
  }

  public onKeyDown(event: GpuixEvent): void {
    const key: KeyboardKey | undefined = normalize_key(event.key);

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key) {
      event.defaultPrevented = true;
      this.close();
    }
  }

  /**
   * Двойной клик в окне Test переключает fullscreen и обратно. GPUI считает
   * подряд идущие клики в одном месте: 1 — одиночный, 2 — двойной, 3 —
   * тройной; каждый чётный клик закрывает очередную пару, поэтому два быстрых
   * двойных клика подряд успевают войти и выйти из fullscreen.
   */
  public onClick(event: GpuixEvent): void {
    const click_count: number = event.clickCount || 0;

    if (0 === click_count || 0 !== click_count % DOUBLE_CLICK_DIVISOR) {
      return;
    }

    if (true === is_fullscreen()) {
      // Возврат в оконный режим снимает и maximize, и подавляет повторный
      // авто-вход по maximize, как Esc в основном меню.
      exit_fullscreen_to_windowed();
    } else {
      toggle_fullscreen();
    }
  }

  public onWindowEvent(event: {eventType?: string, windowActive?: boolean, windowMinimized?: boolean}): void {
    if ('windowState' !== event?.eventType) {
      return;
    }

    this.setWindowState(Boolean(event.windowActive), Boolean(event.windowMinimized));
  }

  private setWindowState(active: boolean, minimized: boolean): void {
    const enabled: boolean = active && !minimized;

    if (enabled === this.enabled) {
      return;
    }

    this.enabled = enabled;
    this.generation += 1;

    if (enabled) {
      void this.activate(this.generation);
    } else {
      this.release();
    }
  }

  private getProfilesDir(): string {
    return core.env.get('PROTEWINE_GAMEPAD_PROFILES') ?? '';
  }

  private async activate(token: number): Promise<void> {
    if (this.connected || !this.enabled) {
      return;
    }

    let report: CoreGamepadConnectReport;

    try {
      report = core.gamepad.connect(this.getProfilesDir());
    } catch (error: unknown) {
      console.error('[FPS Test] gamepad connect failed:', error);
      return;
    }

    // Пока подключались, окно могло потерять фокус.
    if (!this.enabled || token !== this.generation) {
      try {
        core.gamepad.disconnect();
      } catch (error: unknown) {
        console.error('[FPS Test] gamepad disconnect failed:', error);
      }
      return;
    }

    this.connected = true;

    if (report.devices.length > 0) {
      console.log('[FPS Test] gamepads:', report.devices.map((device) => device.name).join(', '));
    }

    this.startPoll();
  }

  private release(): void {
    this.stopPoll();

    try {
      core.gamepad.disconnect();
    } catch (error: unknown) {
      console.error('[FPS Test] gamepad disconnect failed:', error);
    }

    this.connected = false;
  }

  private startPoll(): void {
    if (undefined !== this.timer) {
      return;
    }

    this.timer = setInterval((): void => this.poll(), POLL_INTERVAL_MS);
    (this.timer as unknown as {unref?: () => void}).unref?.();
  }

  private stopPoll(): void {
    if (undefined === this.timer) {
      return;
    }

    clearInterval(this.timer);
    this.timer = undefined;
  }

  private poll(): void {
    if (!this.enabled || !this.connected) {
      return;
    }

    let report: CoreGamepadPollReport;

    try {
      report = core.gamepad.poll();
    } catch (error: unknown) {
      console.error('[FPS Test] gamepad poll failed:', error);
      this.release();
      return;
    }

    for (const event of report.events) {
      this.handleAction(event);
    }
  }

  private handleAction(event: CoreGamepadActionEvent): void {
    if (event.pressed && 'back' === event.action) {
      this.close();
    }
  }

  public close(): void {
    this.shutdown();
    core.quit(0);
  }

  public shutdown(): void {
    this.enabled = false;
    this.generation += 1;
    this.stopPoll();
    this.release();
  }
}

export const fps_test_window: FpsTestWindow = new FpsTestWindow();
