/** Сколько показывается блок введённого текста, если не закрыть его вручную. */
export const LIST_SEARCH_TIMEOUT_MS: number = 3000;

/**
 * Тот же поиск, что в поле Winetricks: первое совпадение с начала строки,
 * независимо от регистра. Пустая строка в Winetricks тоже даёт индекс 0.
 */
export function find_prefix_match<T>(items: T[], query: string, title: (item: T) => string): number {
  const needle: string = query.toLowerCase();

  return items.findIndex((item: T): boolean => 0 === title(item).toLowerCase().indexOf(needle));
}

/**
 * Поиск в списках с оверлеем (без постоянного поля ввода): сначала совпадение
 * с начала строки, а если его нет — первое вхождение подстроки в середине;
 * оба этапа независимы от регистра.
 */
export function find_prefix_or_substring_match<T>(items: T[], query: string, title: (item: T) => string): number {
  const prefix: number = find_prefix_match(items, query, title);

  if (-1 !== prefix) {
    return prefix;
  }

  const needle: string = query.toLowerCase();

  return items.findIndex((item: T): boolean => -1 !== title(item).toLowerCase().indexOf(needle));
}

/**
 * Ввод текста без поля ввода в списке попапа: накапливает символы, отдаёт
 * запрос в поиск списка и показывает полупрозрачный блок с введёнными
 * буквами, который гаснет через 3 секунды или по Esc/back геймпада.
 */
export default class ListSearch {
  public buffer: string = $state('');
  public visible: boolean = $state(false);

  private readonly on_search: (query: string) => void;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(on_search: (query: string) => void) {
    this.on_search = on_search;
  }

  /** Печатный символ: добавить в буфер, пересчитать позицию и продлить показ. */
  public type(char: string): void {
    this.buffer += char;
    this.visible = true;
    this.on_search(this.buffer);
    this.arm_timer();
  }

  /** Backspace при открытом поиске стирает последний символ; событие поглощается. */
  public backspace(): boolean {
    if (!this.active()) {
      return false;
    }

    this.buffer = Array.from(this.buffer).slice(0, -1).join('');

    if (0 === this.buffer.length) {
      this.visible = false;
      this.cancel_timer();
    } else {
      this.arm_timer();
    }

    // Как в Winetricks: очищенная строка возвращает список к первому элементу.
    this.on_search(this.buffer);

    return true;
  }

  /** Esc/back геймпада закрывает блок и сбрасывает буфер; событие поглощается. */
  public dismiss(): boolean {
    if (!this.active()) {
      return false;
    }

    this.reset();

    return true;
  }

  /** Скрыть поиск без поглощения клавиши (смена каталога/раздела списка). */
  public reset(): void {
    this.buffer = '';
    this.visible = false;
    this.cancel_timer();
  }

  /** Размонтирование компонента: таймер не должен стрелять после destroy. */
  public stop(): void {
    this.cancel_timer();
  }

  private active(): boolean {
    return this.visible || this.buffer.length > 0;
  }

  private arm_timer(): void {
    this.cancel_timer();

    this.timer = setTimeout((): void => {
      this.timer = undefined;
      this.buffer = '';
      this.visible = false;
    }, LIST_SEARCH_TIMEOUT_MS);
  }

  private cancel_timer(): void {
    if (undefined !== this.timer) {
      clearTimeout(this.timer);
      this.timer = undefined;
    }
  }
}
