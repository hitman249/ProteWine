import {AbstractModule} from '../../server/modules/abstract-module';
import type Api from './api';
import Keyboard, {KeyboardKey} from './keyboard';
import {push_gamepad_notice} from './gamepad-tooltip.svelte.ts';
import type {
  CoreGamepadAction,
  CoreGamepadActionEvent,
  CoreGamepadConnectReport,
  CoreGamepadDevice,
  CoreGamepadPollReport,
} from '../../types/core';

/** Частота опроса evdev: ~20 ms, отклик кнопок без нагрузки на поток. */
const POLL_INTERVAL_MS: number = 20;
/** Удержание крестовины/стика: задержка первого повтора и шаг повтора. */
const REPEAT_DELAY_MS: number = 380;
const REPEAT_INTERVAL_MS: number = 120;

const REPEATABLE_ACTIONS: Set<CoreGamepadAction> = new Set([
  'up',
  'down',
  'left',
  'right',
]);

const ACTION_KEYS: Record<CoreGamepadAction, KeyboardKey> = {
  up: KeyboardKey.UP,
  down: KeyboardKey.DOWN,
  left: KeyboardKey.LEFT,
  right: KeyboardKey.RIGHT,
  accept: KeyboardKey.ENTER,
  back: KeyboardKey.ESC,
  // Бамперы L1/R1 листают списки попапов страницами; меню и однокнопочные
  // попапы возвращают им прежнее LEFT/RIGHT по отсутствию источника события.
  leftShoulder: KeyboardKey.PAGE_UP,
  rightShoulder: KeyboardKey.PAGE_DOWN,
};

type HeldAction = {
  devices: Set<string>,
  nextRepeatAt: number,
};

/**
 * Управление приложением с геймпадов.
 *
 * Пока окно в фокусе и не свёрнуто, evdev-дескрипторы открыты и опрашиваются;
 * при потере фокуса или сворачивании они закрываются (`core.gamepad.disconnect`),
 * при возврате — открываются заново. Действия RetroPad переводятся в те же
 * `KeyboardPressEvent.KEY_DOWN`, которые получает клавиатура, поэтому меню и
 * попапы работают без отдельной логики навигации.
 */
export default class Gamepad extends AbstractModule {
  private readonly keyboard: Keyboard;
  private readonly api: Api;

  private enabled: boolean = false;
  private connected: boolean = false;
  private generation: number = 0;
  private profilesDir: string | undefined;
  private pollTimer: ReturnType<typeof setInterval> | undefined;
  private readonly held: Map<CoreGamepadAction, HeldAction> = new Map();

  constructor(keyboard: Keyboard, api: Api) {
    super();
    this.keyboard = keyboard;
    this.api = api;
  }

  public async init(): Promise<void> {
  }

  /** Событие `windowState` из Rust-хоста: фокус и свёрнутость окна. */
  public setWindowState(active: boolean, minimized: boolean): void {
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

  private async activate(token: number): Promise<void> {
    if (this.connected || !this.enabled) {
      return;
    }

    try {
      if (undefined === this.profilesDir) {
        this.profilesDir = await this.api.getGamepads().getProfilesDir();
      }
    } catch (error: unknown) {
      console.error('[ProteWine] gamepad profiles path failed:', error);
      return;
    }

    if (!this.enabled || token !== this.generation) {
      return;
    }

    let report: CoreGamepadConnectReport;

    try {
      report = core.gamepad.connect(this.profilesDir);
    } catch (error: unknown) {
      console.error('[ProteWine] gamepad connect failed:', error);
      return;
    }

    // Пока ждали каталог раскладок, окно могло потерять фокус/свернуться.
    if (!this.enabled || token !== this.generation) {
      try {
        core.gamepad.disconnect();
      } catch (error: unknown) {
        console.error('[ProteWine] gamepad disconnect failed:', error);
      }
      return;
    }

    this.connected = true;

    for (const device of report.devices) {
      push_gamepad_notice('connected', device.name);
    }

    // Фоновая проверка новых раскладок апстрима (с троттлингом в Gamepads).
    void this.api.getGamepads().syncProfiles().catch((error: unknown): void => {
      console.warn('[ProteWine] gamepad profiles sync failed:', error);
    });

    this.start_poll();
  }

  private release(notify: boolean = true): void {
    this.stop_poll();
    this.held.clear();

    let devices: CoreGamepadDevice[] = [];

    try {
      devices = core.gamepad.disconnect();
    } catch (error: unknown) {
      console.error('[ProteWine] gamepad disconnect failed:', error);
    }

    this.connected = false;

    if (!notify) {
      return;
    }

    for (const device of devices) {
      push_gamepad_notice('disconnected', device.name);
    }
  }

  private start_poll(): void {
    if (undefined !== this.pollTimer) {
      return;
    }

    this.pollTimer = setInterval((): void => this.poll(), POLL_INTERVAL_MS);
    (this.pollTimer as unknown as {unref?: () => void}).unref?.();
  }

  private stop_poll(): void {
    if (undefined !== this.pollTimer) {
      clearInterval(this.pollTimer);
      this.pollTimer = undefined;
    }
  }

  private poll(): void {
    if (!this.enabled || !this.connected) {
      return;
    }

    let report: CoreGamepadPollReport;

    try {
      report = core.gamepad.poll();
    } catch (error: unknown) {
      console.error('[ProteWine] gamepad poll failed:', error);
      // Сбой опроса не оставляет открытые evdev-дескрипторы без опроса.
      this.release(false);
      return;
    }

    // Горячее подключение/отключение (в том числе во время работы окна).
    for (const change of report.changes) {
      push_gamepad_notice(change.kind, change.device.name);
    }

    const now: number = performance.now();

    for (const event of report.events) {
      this.handle_action(event, now);
    }

    this.repeat_actions(performance.now());
  }

  private handle_action(event: CoreGamepadActionEvent, now: number): void {
    const action: CoreGamepadAction = event.action;

    if (event.pressed) {
      let entry: HeldAction | undefined = this.held.get(action);

      if (undefined === entry) {
        entry = {
          devices: new Set(),
          nextRepeatAt: now + REPEAT_DELAY_MS,
        };
        this.held.set(action, entry);
        this.fire_action(action);
      }

      entry.devices.add(event.deviceId);
      return;
    }

    const entry: HeldAction | undefined = this.held.get(action);
    if (undefined === entry) {
      return;
    }

    entry.devices.delete(event.deviceId);
    if (0 === entry.devices.size) {
      this.held.delete(action);
    }
  }

  private repeat_actions(now: number): void {
    for (const [action, entry] of this.held) {
      if (!REPEATABLE_ACTIONS.has(action) || now < entry.nextRepeatAt) {
        continue;
      }

      entry.nextRepeatAt = now + REPEAT_INTERVAL_MS;
      this.fire_action(action);
    }
  }

  private fire_action(action: CoreGamepadAction): void {
    const key: KeyboardKey | undefined = ACTION_KEYS[action];

    if (undefined !== key) {
      this.keyboard.pressKey(key);
    }
  }

  /** Освободить дескрипторы при выходе (без всплывающих подсказок). */
  public shutdown(): void {
    this.enabled = false;
    this.connected = false;
    this.generation += 1;
    this.stop_poll();
    this.held.clear();

    try {
      core.gamepad.disconnect();
    } catch (error: unknown) {
      console.error('[ProteWine] gamepad shutdown failed:', error);
    }
  }
}
