/**
 * Расширения контракта `gpuix-svelte` для ProteWine.
 *
 * Типы npm-пакета не знают о фоновом шейдере и скрытии курсора по простою:
 * они реализованы в vendored `vendor/gpuix-svelte` и Rust-хосте. Модульная
 * декларация добавляет поля `WindowOptions` (через них их видит
 * `RenderOptions`) и функции окна, чтобы исходники приложения проверялись
 * typecheck'ом.
 */

import 'gpuix-svelte';
import '@gpuix/native';

declare module '@gpuix/native' {
  interface WindowOptions {
    /** Активный фоновый шейдер на старте (`breathe`, `5-100`, ...); нет — случайный выбор. */
    background?: string;
    /** PNG-иконка окна в base64: байты из `core.assets.icon()`, а не путь к файлу. */
    icon?: string;
    /** Скрыть курсор, если мышь не двигается в окне, через столько мс; 0 — не скрывать. */
    cursorAutoHideMs?: number;
  }

  interface EventPayload {
    /** Состояние окна в событии `windowState`. */
    windowActive?: boolean;
    windowMinimized?: boolean;
  }
}

declare module 'gpuix-svelte' {
  /** Переключить активный фоновый шейдер окна (`breathe`, `5-100`, `random`, ...). */
  export function set_background(name: string): void;

  /** Стабильное имя активного фонового шейдера. */
  export function get_background(): string | null;

  /**
   * `requestAnimationFrame` без таймера: обработчик получает время каждого
   * отрисованного кадра и возвращает отписку. Ядро кадра живёт в vendored
   * `vendor/gpuix-svelte` и Rust-хосте (`frame`-событие из отрисовки).
   */
  export function on_animation_frame(handler: (time: number) => void): () => void;

  /** Идёт ли хоть одна кадровая анимация: от этого зависит запрос следующего кадра. */
  export function animations_running(): boolean;

  /** Esc из fullscreen: снять fullscreen и maximize, вернуть окно в оконный режим. */
  export function exit_fullscreen_to_windowed(): void;

  /** Текущее состояние fullscreen; `null`, когда окно уже закрыто. */
  export function is_fullscreen(): boolean | null;

  /** Записать текст в системный буфер обмена; `false`, если это не удалось. */
  export function write_to_clipboard(text: string): boolean;
}

/**
 * `<button>` есть в vendored `vendor/gpuix-svelte/src/html.d.ts`, но не в типах
 * npm-пакета 0.5.0: дополняем его контракт для typecheck'а приложения.
 */
declare global {
  namespace gpuixHTML {
    interface IntrinsicElements {
      button: {
        style?: string | null | undefined;
        class?: string | null | undefined;
        hover?: string | null | undefined;
        active?: string | null | undefined;
        'focus-visible'?: string | null | undefined;
        onclick?: ((event: import('gpuix-svelte').GpuixEvent) => void) | null | undefined;
        onkeydown?: ((event: import('gpuix-svelte').GpuixEvent) => void) | null | undefined;
        onfocus?: ((event: import('gpuix-svelte').GpuixEvent) => void) | null | undefined;
        onblur?: ((event: import('gpuix-svelte').GpuixEvent) => void) | null | undefined;
        disabled?: boolean | 'true' | 'false' | '' | null | undefined;
        type?: string | null | undefined;
        role?: string | null | undefined;
        'aria-label'?: string | null | undefined;
        tabindex?: number | `${number}` | true | '' | null | undefined;
        testid?: string | null | undefined;
        children?: import('svelte').Snippet;
        [key: symbol]:
          | ((node: import('gpuix-svelte').ShadowNode) => unknown)
          | false
          | null
          | undefined;
      };
    }

    interface TextareaAttributes {
      style?: string | null | undefined;
      value?: string | null | undefined;
      theme?: import('gpuix-svelte').GpuixTheme;
      autofocus?: boolean | 'true' | 'false' | '' | null | undefined;
      readonly?: boolean | 'true' | 'false' | '' | null | undefined;
      readOnly?: boolean | 'true' | 'false' | '' | null | undefined;
      minrows?: number | `${number}` | null | undefined;
      maxrows?: number | `${number}` | null | undefined;
      minRows?: number | `${number}` | null | undefined;
      maxRows?: number | `${number}` | null | undefined;
      cursorstart?: boolean | 'true' | 'false' | '' | null | undefined;
      cursorStart?: boolean | 'true' | 'false' | '' | null | undefined;
      navigateonend?: boolean | 'true' | 'false' | '' | null | undefined;
      navigateOnEnd?: boolean | 'true' | 'false' | '' | null | undefined;
      navcommand?: string | null | undefined;
      navCommand?: string | null | undefined;
      onfocus?: ((event: import('gpuix-svelte').GpuixEvent) => void) | null | undefined;
      onchange?:
        | ((event: import('gpuix-svelte').GpuixEvent & {value?: string}) => void)
        | null
        | undefined;
      [key: symbol]:
        | ((node: import('gpuix-svelte').ShadowNode) => unknown)
        | false
        | null
        | undefined;
    }
  }
}
