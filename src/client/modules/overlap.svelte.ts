/**
 * Прямоугольники, которые сейчас нарисованы поверх окна. Карточка
 * `Settings → Info` живёт в правом верхнем углу и обязана гаснуть, если этот
 * угол занят другим содержимым: пунктами горизонтального меню, выехавшей
 * панелью выбора или попапом.
 *
 * Никаких `getElementBounds()`/`elements_at()` в этом форке нет: размеры
 * известны из `onlayout` самого окна меню (`Menu.svelte`) и арифметики списков,
 * поэтому пересечение считается геометрией, а не опросом нативного дерева.
 */

export type Rect = {x: number, y: number, width: number, height: number};

/** Владелец зоны; ключи стабильны, чтобы одинаковые зоны не размножались. */
export enum ZoneName {
  /** Горизонтальная полоса корневых пунктов меню (`top: 110px`, высота 170px). */
  MENU_ROOT_ITEMS = 'menu-root-items',
  /** Панель выбора справа (300px), выезжает из-за правой кромки. */
  SELECT_LIST = 'select-list',
  /** Любой попап: модальный слой, закрывающий окно целиком. */
  POPUP = 'popup',
}

export type OcclusionZone = {
  /** Полное перекрытие окна: попап занимает всё окно. */
  full?: boolean,
  rect?: Rect,
};

export const occlusion: {zones: {[name: string]: OcclusionZone | undefined}} = $state({
  zones: {},
});

export function set_zone(name: ZoneName, rect: Rect | undefined): void {
  const current: OcclusionZone | undefined = occlusion.zones[name];

  if (undefined === rect) {
    if (undefined !== current) {
      occlusion.zones[name] = undefined;
    }

    return;
  }

  if (current?.rect && rect_equal(current.rect, rect)) {
    return;
  }

  occlusion.zones[name] = {rect};
}

export function set_full_zone(name: ZoneName, active: boolean): void {
  const current: OcclusionZone | undefined = occlusion.zones[name];

  if (current?.full === active) {
    return;
  }

  occlusion.zones[name] = active ? {full: true} : undefined;
}

function rect_equal(a: Rect, b: Rect): boolean {
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

export function intersects(a: Rect, b: Rect): boolean {
  if (0 >= a.width || 0 >= a.height || 0 >= b.width || 0 >= b.height) {
    return false;
  }

  return a.x < b.x + b.width && b.x < a.x + a.width
    && a.y < b.y + b.height && b.y < a.y + a.height;
}

/** Перекрыт ли прямоугольник хотя бы одной активной зоной. */
export function is_occluded(rect: Rect): boolean {
  for (const zone of Object.values(occlusion.zones)) {
    if (!zone) {
      continue;
    }

    if (zone.full) {
      return true;
    }

    if (zone.rect && intersects(rect, zone.rect)) {
      return true;
    }
  }

  return false;
}
