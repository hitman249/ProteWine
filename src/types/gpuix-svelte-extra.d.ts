/**
 * Расширения контракта `gpuix-svelte` для ProteWine.
 *
 * Типы npm-пакета не знают о фоновом шейдере: он реализован в vendored
 * `vendor/gpuix-svelte` и Rust-хосте. Модульная декларация добавляет поле
 * `WindowOptions.background` (через неё его видит `RenderOptions`) и две
 * функции окна, чтобы исходники приложения проверялись typecheck'ом.
 */

import 'gpuix-svelte';
import '@gpuix/native';

declare module '@gpuix/native' {
  interface WindowOptions {
    /** Активный фоновый шейдер на старте (`breathe`, `5-100`, ...); нет — случайный выбор. */
    background?: string;
    /** PNG-иконка окна в base64: байты из `core.assets.icon()`, а не путь к файлу. */
    icon?: string;
  }
}

declare module 'gpuix-svelte' {
  /** Переключить активный фоновый шейдер окна (`breathe`, `5-100`, `random`, ...). */
  export function set_background(name: string): void;

  /** Стабильное имя активного фонового шейдера. */
  export function get_background(): string | null;
}
