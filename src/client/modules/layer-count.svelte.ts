/**
 * Счётчик слоёв на иконке Layers. `MenuItem` — обычный класс, его поля не
 * реактивны, поэтому `_.set(item, 'item.count', ...)` обновлял число в объекте,
 * но не перерисовывал иконку. Runes-модуль даёт реактивное значение: чтение
 * `getLayerCount()` в `$derived` подписывает стикер меню на изменение счётчика.
 */
let count: number = $state(0);

export function getLayerCount(): number {
  return count;
}

export function setLayerCount(value: number): void {
  count = Math.max(0, Math.trunc(value));
}
