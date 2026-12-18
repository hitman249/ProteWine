import {AbstractModule} from '../../server/modules/abstract-module';
import type {GpuixEvent} from 'gpuix-svelte';
import type Sound from './sound';

export enum KeyboardKey {
  UP = 'ArrowUp',
  DOWN = 'ArrowDown',
  LEFT = 'ArrowLeft',
  RIGHT = 'ArrowRight',
  ENTER = 'Enter',
  ESC = 'Escape',
  BACKSPACE = 'Backspace',
}

export enum KeyboardPressEvent {
  KEY_UP = 'up',
  KEY_DOWN = 'down',
}

/** GPUI reports lowercase key names (`down`, `escape`), the client compared DOM `code` values. */
const KEY_MAP: {[key: string]: KeyboardKey} = {
  up: KeyboardKey.UP,
  arrowup: KeyboardKey.UP,
  down: KeyboardKey.DOWN,
  arrowdown: KeyboardKey.DOWN,
  left: KeyboardKey.LEFT,
  arrowleft: KeyboardKey.LEFT,
  right: KeyboardKey.RIGHT,
  arrowright: KeyboardKey.RIGHT,
  enter: KeyboardKey.ENTER,
  return: KeyboardKey.ENTER,
  escape: KeyboardKey.ESC,
  esc: KeyboardKey.ESC,
  backspace: KeyboardKey.BACKSPACE,
};

export function normalize_key(key?: string): KeyboardKey | undefined {
  if (!key) {
    return undefined;
  }

  return KEY_MAP[String(key).toLowerCase()];
}

export default class Keyboard extends AbstractModule {
  private readonly sound: Sound;

  constructor(sound: Sound) {
    super();
    this.sound = sound;
  }

  public async init(): Promise<any> {
  }

  /**
   * `render()`'s `onKeyDown` hook calls this. There is no `document` listener:
   * GPUI delivers window keys from the native event loop.
   */
  public press(event: GpuixEvent): void {
    // A focused input that handled the key calls preventDefault; the window
    // handler must not run the same navigation twice.
    if (event.defaultPrevented) {
      return;
    }

    const key: KeyboardKey = normalize_key(event.key);

    if (key) {
      if (KeyboardKey.ENTER === key) {
        this.sound.playEnter();
      }

      this.fireEvent(KeyboardPressEvent.KEY_DOWN, key, event);
    }
  }

  public release(event: GpuixEvent): void {
    const key: KeyboardKey = normalize_key(event.key);

    if (key) {
      this.fireEvent(KeyboardPressEvent.KEY_UP, key, event);
    }
  }

  /**
   * Синтетическое нажатие от геймпада: меню и попапы слушают те же
   * `KEY_DOWN`, что и клавиатура, поэтому отдельная ветка навигации не нужна.
   */
  public pressKey(key: KeyboardKey): void {
    if (KeyboardKey.ENTER === key) {
      this.sound.playEnter();
    }

    this.fireEvent(KeyboardPressEvent.KEY_DOWN, key, undefined);
  }
}
