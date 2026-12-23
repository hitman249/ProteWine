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
}
