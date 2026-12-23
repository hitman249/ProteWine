import {AbstractModule} from '../../server/modules/abstract-module';
import type {GpuixEvent} from 'gpuix-svelte';
import type Sound from './sound';

export enum KeyboardKey {
  UP = 'ArrowUp',
  DOWN = 'ArrowDown',
  LEFT = 'ArrowLeft',
  RIGHT = 'ArrowRight',
  PAGE_UP = 'PageUp',
  PAGE_DOWN = 'PageDown',
  ENTER = 'Enter',
  ESC = 'Escape',
  BACKSPACE = 'Backspace',
}

export enum KeyboardPressEvent {
  KEY_UP = 'up',
  KEY_DOWN = 'down',
  /** Печатный символ (буква, цифра, знак) без управляющих клавиш. */
  KEY_CHAR = 'char',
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
  pageup: KeyboardKey.PAGE_UP,
  pagedown: KeyboardKey.PAGE_DOWN,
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

/**
 * Печатный символ ввода. В GPUI `key` для букв — имя клавиши (`a`, `space`),
 * а фактический с учётом раскладки/Shift символ приходит в `keyChar`.
 * Ctrl/Alt/Cmd — не текст: они оставлены сочетаниям горячих клавиш.
 */
function typed_char(event: GpuixEvent): string | undefined {
  const modifiers = event.modifiers;

  if (modifiers?.ctrl || modifiers?.alt || modifiers?.cmd) {
    return undefined;
  }

  if ('string' === typeof event.keyChar && event.keyChar.length > 0) {
    const char: string = event.keyChar;

    if (1 === char.length && char.charCodeAt(0) >= 32 && 127 !== char.charCodeAt(0)) {
      return char;
    }
  }

  const key: string = String(event.key || '');

  if ('space' === key.toLowerCase()) {
    return ' ';
  }

  if (1 === key.length && key.charCodeAt(0) >= 32 && 127 !== key.charCodeAt(0)) {
    return key;
  }

  return undefined;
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
      return;
    }

    const char: string | undefined = typed_char(event);

    if (char) {
      this.fireEvent(KeyboardPressEvent.KEY_CHAR, char, event);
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
