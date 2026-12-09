<script lang="ts">
  import Icon from '../icons/Icon.svelte';
  import {FileType} from '../../models/file';
  import {StickerType} from './index.ts';
  import {MenuItemKind} from '../../modules/menu.ts';
  import {PhaseName, phases} from '../../modules/phases.svelte.ts';

  type RowValue = {isVisible(): boolean, getValueFormatted(): string};
  /**
   * Полезная нагрузка пункта Layer: `type` = `MenuItemKind.LAYERS`
   * (`LayersApi.getList()` кладёт её в `item.item.type`), `active` — слой включён.
   */
  type LayerItemLike = {type?: string, active?: boolean};
  type RowLike = {
    icon?: string,
    title?: string,
    description?: string,
    value?: RowValue,
    basename?: string,
    directory?: boolean,
    path?: string,
    sizeFormat?: string,
    name?: string,
    sizeFormatted?: string,
    arguments?: string,
    type?: string,
    /** У пунктов Layer сюда попадает `LayerType` вместе с `type`. */
    item?: LayerItemLike,
    getType?(): string,
    isDirectory?(): boolean,
    isStorage?(): boolean,
    isImage?(): boolean,
    getSize?(): number,
  };

  let {
    active = false,
    percent = 0,
    type = StickerType.ITEM,
    item = undefined,
    dimInactive = false,
    hideFooterInactive = false,
    hideFooter = false,
    hideValue = false,
    inside = false,
  }: {
    active?: boolean,
    dummy?: boolean,
    percent?: number,
    type?: StickerType,
    item?: unknown,
    dimInactive?: boolean,
    hideFooterInactive?: boolean,
    hideFooter?: boolean,
    hideValue?: boolean,
    /** Открыт дочерний список: фокус ушёл на его карточку. */
    inside?: boolean,
  } = $props();

  const row: RowLike = $derived((item || {}) as RowLike);
  const is_file: boolean = $derived(type === StickerType.FILE);
  const is_image: boolean = $derived(is_file && Boolean(row.isImage?.()) && (row.getSize?.() || 0) <= 2 * 1024 * 1024);
  const description_exist: boolean = $derived.by((): boolean => {
    if (type === StickerType.ITEM) {
      return Boolean(row.description || (active && row.value?.isVisible()));
    }

    if (type === StickerType.FILE) {
      return Boolean(active && !row.isDirectory?.());
    }

    if (type === StickerType.OPERATION) {
      return Boolean(row.description);
    }

    if (type === StickerType.RUNTIME) {
      return Boolean(row.description);
    }

    return true;
  });
  const title: string = $derived.by((): string => {
    if (type === StickerType.FILE) {
      return (row.isStorage?.() ? row.path : row.basename) || '';
    }

    if (type === StickerType.WINETRICKS || type === StickerType.RUNTIME) {
      return row.name || '';
    }

    if (type === StickerType.LAYER) {
      return row.title || '';
    }

    return row.title || '';
  });
  const description: string = $derived.by((): string => {
    if (type === StickerType.FILE) {
      return `Size: ${row.sizeFormat || ''}`;
    }

    if (type === StickerType.LINK) {
      const path = String(row.path || '').split('/drive_c/')[1]?.split('/').join('\\');
      return path ? `C:\\${path} ${row.arguments || ''}` : '';
    }

    if (type === StickerType.WINETRICKS) {
      return row.description || '';
    }

    if (type === StickerType.LAYER) {
      return row.sizeFormatted || '';
    }

    if (type === StickerType.RUNTIME) {
      return row.description || '';
    }

    return row.description || '';
  });
  const icon_name: string = $derived.by((): string => {
    if (type === StickerType.FILE) {
      return row.getType?.() || FileType.FILE;
    }

    if (type === StickerType.LINK) {
      return 'link';
    }

    if (type === StickerType.WINETRICKS) {
      return FileType.EXECUTABLE;
    }

    if (type === StickerType.RUNTIME) {
      return row.type === 'file' ? FileType.ARCHIVE : FileType.DIRECTORY;
    }

    if (type === StickerType.LAYER) {
      return 'layers-list';
    }

    return row.icon || '';
  });
  const icon_scale: number = $derived.by((): number => {
    if (type === StickerType.ITEM) {
      return 1;
    }

    if (is_image) {
      return 1;
    }

    return 1 + 0.3 * percent / 100;
  });
  /**
   * Тень под подписями: 0.35 = 0.5 × 0.7, то есть на 30% менее яркая,
   * чем `rgba(0,0,0,0.5)` эталона.
   */
  const TEXT_SHADOW: string = '4px 4px 2px rgba(0,0,0,0.35)';
  const title_base: number = $derived(type === StickerType.ITEM ? 20 : 22);
  const title_top: number = $derived(description_exist ? (title_base - title_base * percent / 100) + 10 : 32);

  /**
   * Галочка включённого слоя в эталоне — inline-SVG внутри `.title`
   * (`Item.svelte`: `'layers' === item?.item?.type`). Разметка `.title` там
   * строчная, поэтому между SVG шириной 26 px и буквами остаётся пробел
   * обычного пробельного символа шрифта 24 px — 7 px. В GPUI строка
   * строится флексом, а пробел задаётся слотом фиксированной ширины.
   */
  const CHECKBOX_SIZE: number = 26;
  const CHECKBOX_GAP: number = 7;
  const CHECKBOX_SLOT_WIDTH: number = CHECKBOX_SIZE + CHECKBOX_GAP;
  /** `.footer { line-height: 1.5; font-size: 24px }` эталона: 36 px строки. */
  const TITLE_LINE_HEIGHT: number = 36;
  const CHECKBOX_CHECKED_ICON: string = 'checkbox';
  const CHECKBOX_EMPTY_ICON: string = 'checkbox-empty';
  const layer_item: LayerItemLike | undefined = $derived(row.item as LayerItemLike | undefined);
  const is_layer_item: boolean = $derived(MenuItemKind.LAYERS === layer_item?.type);
  /** Галочка показывает флаг `active` слоя: включён — закрашенный квадрат, выключен — пустой. */
  const checkbox_icon: string = $derived(
    Boolean(layer_item?.active) ? CHECKBOX_CHECKED_ICON : CHECKBOX_EMPTY_ICON
  );
  // В эталоне `.description` стоит на top:30px и дополнительно сдвигается на 40→20px
  // при анимации; GPUI не умеет transform, поэтому оба смещения складываются в top.
  const description_top: number = $derived(30 + 40 - 20 * percent / 100);

  // В эталоне все погасания — CSS-transition: `.list-move-to-left .footer` 0.2 s,
  // `.animate-items-opacity .footer/.icon` 0.2 s. Фазы дают те же плавные переходы.
  const footer_fade: number = $derived.by((): number => {
    if (hideFooter) {
      return 1 - phases[PhaseName.INNER_FADE];
    }

    if ((dimInactive || hideFooterInactive) && !active) {
      return 1 - phases[PhaseName.SELECT];
    }

    return 1;
  });
  // `hideFooter` скрывает подпись у всех строк (открыт внутренний список),
  // `hideFooterInactive` — только у неактивных (открыт список выбора).
  // В эталоне `.footer { opacity: max(percent / 100, 0.3) }`: яркость подписи
  // ведёт процент прокрутки. У следующего по движению пункта она плавно
  // растёт 0.3 → 1, у предыдущего так же плавно падает 1 → 0.3. На
  // неподвижном списке активная строка имеет `percent = 100` и непрозрачна,
  // неактивные (`percent = 0`) остаются на 0.3.
  const footer_base_opacity: number = $derived(Math.min(1, Math.max(percent / 100, 0.3)));
  const footer_opacity: number = $derived(footer_base_opacity * footer_fade);
  // `.hide-no-active-items ... .icon { opacity: 0.2 }` у неактивных пунктов, 0.2 s.
  const icon_opacity: number = $derived(dimInactive && !active ? 1 - 0.8 * phases[PhaseName.SELECT] : 1);
  // `.list-only-active ... .vertical-item.active .focused { animation-name: none }`:
  // при открытом списке выбора свечение активного пункта гаснет за 0.2 s.
  const glow: number = $derived(active ? (percent / 100) * (dimInactive ? 1 - phases[PhaseName.SELECT] : 1) : 0);
  const value_opacity: number = $derived((percent / 100) * (hideValue ? 1 - phases[PhaseName.SELECT] : 1));
  const value_visible: boolean = $derived(active && Boolean(row.value?.isVisible()));
  const focused: boolean = $derived(active && percent > 90);
  /**
   * Внутри раздела фокус принадлежит карточке дочернего списка, а не пункту
   * меню: `animation-name: none` в эталоне снимает пульсацию с активного
   * пункта. Стрелка показывает, какой раздел раскрыт, и остаётся единственным
   * индикатором выбранного пункта.
   */
  const muted: boolean = $derived(inside && focused);
  const icon_status: string = $derived(muted ? 'plain' : (focused ? 'focused' : 'normal'));
</script>

<div class="row-sticker" style="display: flex; flex-direction: row; width: 100%; height: 100%; padding: 8px 16px; font-family: sans-serif; color: #ffffff;">
  <div style="position: relative; display: flex; justify-content: center; align-items: center; width: 110px; height: 100%; flex-shrink: 0; opacity: {icon_opacity};">
    {#if is_image}
      <img src={row.path || ''} alt="" objectfit="contain" style="width: 80px; height: 80px;" />
    {:else}
      <Icon
        icon={icon_name}
        scale={icon_scale}
        status={icon_status}
        maxSize={110}
        {glow}
      />
    {/if}
    {#if muted}
      <div style="position: absolute; top: 37px; right: -35px; width: 22px; height: 20px; opacity: {phases[PhaseName.SLIDE]};">
        <Icon icon="chevron" status="plain" size={22} />
      </div>
    {/if}
  </div>

  <div style="display: flex; flex-direction: column; flex-grow: 1; flex-basis: 0; min-width: 0; position: relative; height: 100%; padding-left: 20px; opacity: {footer_opacity};">
    <div
      style="position: absolute; top: {title_top}px; left: 0; width: 100%; height: {TITLE_LINE_HEIGHT}px; display: flex; flex-direction: row; align-items: center;"
    >
      {#if is_layer_item}
        <div
          style="width: {CHECKBOX_SLOT_WIDTH}px; height: {CHECKBOX_SIZE}px; flex-shrink: 0; display: flex; justify-content: flex-start; align-items: center;"
        >
          <Icon icon={checkbox_icon} size={CHECKBOX_SIZE} status="normal" />
        </div>
      {/if}
      <text
        style="flex-grow: 1; flex-basis: 0; min-width: 0; font-size: 24px; line-height: {TITLE_LINE_HEIGHT}px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; text-shadow: {TEXT_SHADOW};"
      >{title}</text>
    </div>

    {#if value_visible}
      <text style="position: absolute; right: 0; top: 0; width: 300px; height: 35px; text-align: right; font-size: 18px; line-height: 27px; opacity: {value_opacity}; text-shadow: {TEXT_SHADOW};">
        {row.value?.getValueFormatted() || ''}
      </text>
    {/if}

    {#if description_exist}
      <text
        style="position: absolute; top: {description_top}px; left: 0; width: 100%; margin-top: 4px; padding-top: 4px; font-size: 18px; line-height: 27px; border-top-width: 1px; border-top-style: solid; border-color: rgba(255,255,255,0.4); text-shadow: {TEXT_SHADOW};"
      >{description}</text>
    {/if}
  </div>
</div>
