import {AbstractModule} from '../../server/modules/abstract-module';
import type Api from './api';
import Keyboard, {KeyboardKey} from './keyboard';
import {push_gamepad_notice} from './gamepad-tooltip.svelte.ts';
import type {
  CoreGamepadAction,
  CoreGamepadActionEvent,
  CoreGamepadBinding,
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

const ACTION_KEYS: Partial<Record<CoreGamepadAction, KeyboardKey>> = {
  up: KeyboardKey.UP,
  down: KeyboardKey.DOWN,
  left: KeyboardKey.LEFT,
  right: KeyboardKey.RIGHT,
  accept: KeyboardKey.ENTER,
  back: KeyboardKey.ESC,
  // Start/Select сохраняют прежнее управление меню, но теперь могут быть
  // переназначены независимо от A/B.
  start: KeyboardKey.ENTER,
  select: KeyboardKey.ESC,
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
  private synthetic_enabled: boolean = true;
  private generation: number = 0;
  private profilesDir: string | undefined;
  private pollTimer: ReturnType<typeof setInterval> | undefined;
  private readonly held: Map<CoreGamepadAction, HeldAction> = new Map();
  /** Ожидание следующей нажатой кнопки для переназначения (попап кнопок). */
  private capturing: boolean = false;
  private capture_callback: ((binding?: CoreGamepadBinding) => void) | undefined;

  constructor(keyboard: Keyboard, api: Api) {
    super();
    this.keyboard = keyboard;
    this.api = api;
  }

  public async init(): Promise<void> {
  }

  /**
   * Захватить следующее нажатие кнопки геймпада. Пока захват активен,
   * действия не переводятся в клавиши, поэтому попап не получает Enter/Esc.
   * Коллбек вызывается один раз: с кнопкой или `undefined` при отмене.
   */
  public beginCapture(
    action: CoreGamepadAction,
    callback: (binding?: CoreGamepadBinding) => void,
    deviceKey?: string,
  ): void {
    this.cancelCapture();
    this.capture_callback = callback;
    this.capturing = true;
    this.held.clear();

    try {
      core.gamepad.captureStart(action, deviceKey);
    } catch (error: unknown) {
      console.error('[ProteWine] gamepad capture start failed:', error);
      this.finish_capture(undefined);
    }
  }

  /** Снять захват кнопки; `notify=false` — без вызова коллбека (unmount). */
  public cancelCapture(notify: boolean = false): void {
    if (!this.capturing) {
      return;
    }

    try {
      core.gamepad.captureCancel();
    } catch (error: unknown) {
      console.error('[ProteWine] gamepad capture cancel failed:', error);
    }

    if (notify) {
      this.finish_capture(undefined);
    } else {
      this.capturing = false;
      this.capture_callback = undefined;
    }
  }

  private finish_capture(binding?: CoreGamepadBinding): void {
    const callback: ((binding?: CoreGamepadBinding) => void) | undefined = this.capture_callback;
    this.capture_callback = undefined;
    this.capturing = false;

    if (callback) {
      callback(binding);
    }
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
    // Захват кнопки в попапе тоже должен завершиться, даже если опрос упал
    // (notify=false отключает только подсказки connect/disconnect).
    this.cancelCapture(true);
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

    const capture_active: boolean = this.capturing || Boolean(report.capturing);

    if (report.captured && this.capturing) {
      this.finish_capture(report.captured.binding);
    }

    // Во время захвата Rust не генерирует action-события; дополнительно
    // очищаем удержания, чтобы отпустить ранее нажатые кнопки.
    if (capture_active) {
      this.held.clear();
      return;
    }

    // В режиме стриминга геймпад принадлежит удалённой игре: локальные
    // синтетические клавиши меню не должны закрывать/переключать оверлей.
    if (!this.synthetic_enabled) {
      this.held.clear();
      return;
    }

    const now: number = performance.now();

    for (const event of report.events) {
      this.handle_action(event, now);
    }

    this.repeat_actions(performance.now());
  }

  private handle_action(event: CoreGamepadActionEvent, now: number): void {
    const action: CoreGamepadAction = event.action;

    // Триггеры, клики стиков и оси (LeftStickX и т. п.) нужны для игр, а не
    // для синтетических клавиш меню.
    if (undefined === ACTION_KEYS[action]) {
      return;
    }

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

  /**
   * Включить/выключить преобразование действий геймпада в клавиши меню.
   * Чтение evdev при этом продолжается — стриминговый клиент берёт состояние
   * контроллера из того же менеджера.
   */
  public setSyntheticEnabled(enabled: boolean): void {
    this.synthetic_enabled = enabled;
    if (!enabled) {
      this.held.clear();
    }
  }

  /** Освободить дескрипторы при выходе (без всплывающих подсказок). */
  public shutdown(): void {
    this.enabled = false;
    this.connected = false;
    this.generation += 1;
    this.cancelCapture(false);
    this.stop_poll();
    this.held.clear();

    try {
      core.gamepad.disconnect();
    } catch (error: unknown) {
      console.error('[ProteWine] gamepad shutdown failed:', error);
    }
  }
}
