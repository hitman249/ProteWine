use crate::{
    App, Bounds, Corners, DevicePixels, FontId, GlyphId, Half, Hsla, LineLayout, Pixels, Point,
    RenderGlyphParams, RenderImage, Result, Rgba, ScaledPixels, SharedString, Size,
    StrikethroughStyle, TextAlign, TextShadow, TransformationMatrix, UnderlineStyle, Window,
    WrapBoundary, WrappedLineLayout, black, fill, point, px, size,
};
use derive_more::{Deref, DerefMut};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// Pre-computed glyph data for efficient painting without per-glyph cache lookups.
///
/// This is produced by `ShapedLine::compute_glyph_raster_data` during prepaint
/// and consumed by `ShapedLine::paint_with_raster_data` during paint.
#[derive(Clone, Debug)]
pub struct GlyphRasterData {
    /// The raster bounds for each glyph, in paint order.
    pub bounds: Vec<Bounds<DevicePixels>>,
    /// The render params for each glyph (needed for sprite atlas lookup).
    pub params: Vec<RenderGlyphParams>,
}

/// Set the text decoration for a run of text.
#[derive(Debug, Clone)]
pub struct DecorationRun {
    /// The length of the run in utf-8 bytes.
    pub len: u32,

    /// The color for this run
    pub color: Hsla,

    /// The background color for this run
    pub background_color: Option<Hsla>,

    /// The underline style for this run
    pub underline: Option<UnderlineStyle>,

    /// The strikethrough style for this run
    pub strikethrough: Option<StrikethroughStyle>,
}

/// A line of text that has been shaped and decorated.
#[derive(Clone, Default, Debug, Deref, DerefMut)]
pub struct ShapedLine {
    #[deref]
    #[deref_mut]
    pub(crate) layout: Arc<LineLayout>,
    /// The text that was shaped for this line.
    pub text: SharedString,
    pub(crate) decoration_runs: SmallVec<[DecorationRun; 32]>,
}

impl ShapedLine {
    /// The length of the line in utf-8 bytes.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.layout.len
    }

    /// The width of the shaped line in pixels.
    ///
    /// This is the glyph advance width computed by the text shaping system and is useful for
    /// incrementally advancing a "pen" when painting multiple fragments on the same row.
    pub fn width(&self) -> Pixels {
        self.layout.width
    }

    /// Override the len, useful if you're rendering text a
    /// as text b (e.g. rendering invisibles).
    pub fn with_len(mut self, len: usize) -> Self {
        let layout = self.layout.as_ref();
        self.layout = Arc::new(LineLayout {
            font_size: layout.font_size,
            width: layout.width,
            ascent: layout.ascent,
            descent: layout.descent,
            runs: layout.runs.clone(),
            len,
        });
        self
    }

    /// Paint the line of text to the window.
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        align_width: Option<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        paint_line(
            origin,
            &self.layout,
            line_height,
            align,
            align_width,
            &self.decoration_runs,
            &[],
            window,
            cx,
        )?;

        Ok(())
    }

    /// Paint the background of the line to the window.
    pub fn paint_background(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        align_width: Option<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        paint_line_background(
            origin,
            &self.layout,
            line_height,
            align,
            align_width,
            &self.decoration_runs,
            &[],
            window,
            cx,
        )?;

        Ok(())
    }

    /// Split this shaped line at a byte index, returning `(prefix, suffix)`.
    ///
    /// - `prefix` contains glyphs for bytes `[0, byte_index)` with original positions.
    ///   Its width equals the x-advance up to the split point.
    /// - `suffix` contains glyphs for bytes `[byte_index, len)` with positions
    ///   shifted left so the first glyph starts at x=0, and byte indices rebased to 0.
    /// - Decoration runs are partitioned at the boundary; a run that straddles it is
    ///   split into two with adjusted lengths.
    /// - `font_size`, `ascent`, and `descent` are copied to both halves.
    pub fn split_at(&self, byte_index: usize) -> (ShapedLine, ShapedLine) {
        let (left_layout, right_layout) = self.layout.split_at(byte_index);

        // Partition decoration runs. A run straddling the boundary is split into two.
        let mut left_decorations = SmallVec::new();
        let mut right_decorations = SmallVec::new();
        let mut decoration_offset = 0u32;
        let split_point = byte_index as u32;

        for decoration in &self.decoration_runs {
            let run_end = decoration_offset + decoration.len;

            if run_end <= split_point {
                left_decorations.push(decoration.clone());
            } else if decoration_offset >= split_point {
                right_decorations.push(decoration.clone());
            } else {
                let left_len = split_point - decoration_offset;
                let right_len = run_end - split_point;
                left_decorations.push(DecorationRun {
                    len: left_len,
                    color: decoration.color,
                    background_color: decoration.background_color,
                    underline: decoration.underline,
                    strikethrough: decoration.strikethrough,
                });
                right_decorations.push(DecorationRun {
                    len: right_len,
                    color: decoration.color,
                    background_color: decoration.background_color,
                    underline: decoration.underline,
                    strikethrough: decoration.strikethrough,
                });
            }

            decoration_offset = run_end;
        }

        // Split text
        let left_text = if byte_index == self.text.len() {
            self.text.clone()
        } else {
            SharedString::new(&self.text[..byte_index])
        };
        let right_text = if byte_index == 0 {
            self.text.clone()
        } else {
            SharedString::new(&self.text[byte_index..])
        };

        let left = ShapedLine {
            layout: Arc::new(left_layout),
            text: left_text,
            decoration_runs: left_decorations,
        };

        let right = ShapedLine {
            layout: Arc::new(right_layout),
            text: right_text,
            decoration_runs: right_decorations,
        };

        (left, right)
    }
}

impl LineLayout {
    /// Paint this layout to the window, using the given decoration runs to color
    /// glyphs and draw underlines and strikethroughs.
    ///
    /// This is a lower-level alternative to [`ShapedLine::paint`] for callers that
    /// hold a bare layout and track decorations themselves.
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        align_width: Option<Pixels>,
        decoration_runs: &[DecorationRun],
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        paint_line(
            origin,
            self,
            line_height,
            align,
            align_width,
            decoration_runs,
            &[],
            window,
            cx,
        )
    }

    /// Paint the background of this layout to the window, using the given
    /// decoration runs to determine background colors.
    ///
    /// This is a lower-level alternative to [`ShapedLine::paint_background`] for
    /// callers that hold a bare layout and track decorations themselves.
    pub fn paint_background(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        align_width: Option<Pixels>,
        decoration_runs: &[DecorationRun],
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        paint_line_background(
            origin,
            self,
            line_height,
            align,
            align_width,
            decoration_runs,
            &[],
            window,
            cx,
        )
    }
}

/// A line of text that has been shaped, decorated, and wrapped by the text layout system.
#[derive(Default, Debug, Deref, DerefMut)]
pub struct WrappedLine {
    #[deref]
    #[deref_mut]
    pub(crate) layout: Arc<WrappedLineLayout>,
    /// The text that was shaped for this line.
    pub text: SharedString,
    pub(crate) decoration_runs: Vec<DecorationRun>,
}

impl WrappedLine {
    /// The length of the underlying, unwrapped layout, in utf-8 bytes.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.layout.len()
    }

    /// Paint this line of text to the window.
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        bounds: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        let align_width = match bounds {
            Some(bounds) => Some(bounds.size.width),
            None => self.layout.wrap_width,
        };

        paint_line(
            origin,
            &self.layout.unwrapped_layout,
            line_height,
            align,
            align_width,
            &self.decoration_runs,
            &self.wrap_boundaries,
            window,
            cx,
        )?;

        Ok(())
    }

    /// Paint the background of line of text to the window.
    pub fn paint_background(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        bounds: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        let align_width = match bounds {
            Some(bounds) => Some(bounds.size.width),
            None => self.layout.wrap_width,
        };

        paint_line_background(
            origin,
            &self.layout.unwrapped_layout,
            line_height,
            align,
            align_width,
            &self.decoration_runs,
            &self.wrap_boundaries,
            window,
            cx,
        )?;

        Ok(())
    }
}

/// Границы строки для слоя отрисовки (`paint_layer`) — по нарисованным глифам,
/// а не по левому краю текстового блока.
///
/// `z-order` в GPUI назначает пространственное дерево: порядок слоя — это
/// максимум порядков пересекающихся с ним ранее нарисованных примитивов + 1.
/// При выравнивании по центру/правому краю глифы сдвинуты внутри `align_width`
/// (и могут выходить за него), поэтому слой, посчитанный от `origin` с шириной
/// `layout.width`, не пересекается с реально перекрывающими его элементами:
/// позже нарисованная панель может получить меньший порядок и оказаться под
/// текстом. Границы считаем по выровненному диапазону, консервативно расширяя
/// его до полной ширины `layout.width` на случай нескольких строк/переноса.
fn painted_line_bounds(
    origin: Point<Pixels>,
    layout: &LineLayout,
    line_height: Pixels,
    align: &TextAlign,
    align_width: Pixels,
    line_count: usize,
) -> Bounds<Pixels> {
    let (left, right): (Pixels, Pixels) = match align {
        TextAlign::Left => (origin.x, origin.x + layout.width),
        TextAlign::Center => (
            origin.x + (align_width - layout.width).half(),
            origin.x + (align_width + layout.width).half(),
        ),
        TextAlign::Right => (
            origin.x + align_width - layout.width,
            origin.x + align_width,
        ),
    };
    Bounds::new(
        point(left, origin.y),
        size(right - left, line_height * line_count as f32),
    )
}

fn paint_line(
    origin: Point<Pixels>,
    layout: &LineLayout,
    line_height: Pixels,
    align: TextAlign,
    align_width: Option<Pixels>,
    decoration_runs: &[DecorationRun],
    wrap_boundaries: &[WrapBoundary],
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let align_width = align_width.unwrap_or(layout.width);
    // Область клипа расширяется на запас размытия `text-shadow`, иначе
    // ореол обрезался бы по высоте строки.
    let shadows = window.text_style().text_shadows;
    // CSS blur radius — это 2σ; запас клипа берём по тому же профилю, что и
    // растеризация ниже. Смещение тени тоже входит в запас: без него нижняя
    // половина `4px 4px 2px` обрезается по строке и тень выглядит лежащей над
    // текстом, а не под ним.
    let shadow_pad = shadows
        .iter()
        .map(|shadow| {
            let sigma = (shadow.blur_radius.0 * 0.5).max(0.5);
            sigma * 3.0 + shadow.offset_x.0.abs().max(shadow.offset_y.0.abs())
        })
        .fold(0.0_f32, f32::max)
        .ceil();
    let text_bounds = painted_line_bounds(
        origin,
        layout,
        line_height,
        &align,
        align_width,
        wrap_boundaries.len() + 1,
    );
    let line_bounds = text_bounds.dilate(px(shadow_pad));

    // Тень и глифы должны быть в разных слоях. Внутри одного слоя все
    // примитивы получают одинаковый `order`, а сцена сортирует равные order
    // по типу: MonochromeSprite (глиф) идёт раньше PolychromeSprite (картинка
    // тени). Тень рисовалась поверх букв и просвечивала сквозь полупрозрачные
    // заголовки. Отдельный слой тени, вставленный раньше, даёт ей меньший
    // order и ставит её под глифы.
    if !shadows.is_empty() {
        window.paint_layer(line_bounds, |window| {
            paint_text_shadow(
                origin,
                layout,
                line_height,
                &align,
                align_width,
                wrap_boundaries,
                &shadows,
                window,
                cx,
            )
        })?;
    }

    window.paint_layer(line_bounds, |window| {
        let padding_top = (line_height - layout.ascent - layout.descent) / 2.;
        let baseline_offset = point(px(0.), padding_top + layout.ascent);
        let mut decoration_runs = decoration_runs.iter();
        let mut wraps = wrap_boundaries.iter().peekable();
        let mut run_end = 0;
        let mut color = black();
        let mut current_underline: Option<(Point<Pixels>, UnderlineStyle)> = None;
        let mut current_strikethrough: Option<(Point<Pixels>, StrikethroughStyle)> = None;
        let text_system = cx.text_system().clone();

        let mut glyph_origin = point(
            aligned_origin_x(
                origin,
                align_width,
                px(0.0),
                &align,
                layout,
                wraps.peek(),
            ),
            origin.y,
        );
        let mut prev_glyph_position = Point::default();
        let mut max_glyph_size = size(px(0.), px(0.));
        let mut first_glyph_x = origin.x;
        for (run_ix, run) in layout.runs.iter().enumerate() {
            max_glyph_size = text_system.bounding_box(run.font_id, layout.font_size).size;

            for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
                glyph_origin.x += glyph.position.x - prev_glyph_position.x;
                if glyph_ix == 0 && run_ix == 0 {
                    first_glyph_x = glyph_origin.x;
                }

                if wraps.peek() == Some(&&WrapBoundary { run_ix, glyph_ix }) {
                    wraps.next();
                    if let Some((underline_origin, underline_style)) = current_underline.as_mut() {
                        if glyph_origin.x == underline_origin.x {
                            underline_origin.x -= max_glyph_size.width.half();
                        };
                        window.paint_underline(
                            *underline_origin,
                            glyph_origin.x - underline_origin.x,
                            underline_style,
                        );
                        if glyph.index < run_end {
                            underline_origin.x = origin.x;
                            underline_origin.y += line_height;
                        } else {
                            current_underline = None;
                        }
                    }
                    if let Some((strikethrough_origin, strikethrough_style)) =
                        current_strikethrough.as_mut()
                    {
                        if glyph_origin.x == strikethrough_origin.x {
                            strikethrough_origin.x -= max_glyph_size.width.half();
                        };
                        window.paint_strikethrough(
                            *strikethrough_origin,
                            glyph_origin.x - strikethrough_origin.x,
                            strikethrough_style,
                        );
                        if glyph.index < run_end {
                            strikethrough_origin.x = origin.x;
                            strikethrough_origin.y += line_height;
                        } else {
                            current_strikethrough = None;
                        }
                    }

                    glyph_origin.x = aligned_origin_x(
                        origin,
                        align_width,
                        glyph.position.x,
                        &align,
                        layout,
                        wraps.peek(),
                    );
                    glyph_origin.y += line_height;
                }
                prev_glyph_position = glyph.position;

                let mut finished_underline: Option<(Point<Pixels>, UnderlineStyle)> = None;
                let mut finished_strikethrough: Option<(Point<Pixels>, StrikethroughStyle)> = None;
                if glyph.index >= run_end {
                    let mut style_run = decoration_runs.next();

                    // ignore style runs that apply to a partial glyph
                    while let Some(run) = style_run {
                        if glyph.index < run_end + (run.len as usize) {
                            break;
                        }
                        run_end += run.len as usize;
                        style_run = decoration_runs.next();
                    }

                    if let Some(style_run) = style_run {
                        if let Some((_, underline_style)) = &mut current_underline
                            && style_run.underline.as_ref() != Some(underline_style)
                        {
                            finished_underline = current_underline.take();
                        }
                        if let Some(run_underline) = style_run.underline.as_ref() {
                            current_underline.get_or_insert((
                                point(
                                    glyph_origin.x,
                                    glyph_origin.y + baseline_offset.y + (layout.descent * 0.618),
                                ),
                                UnderlineStyle {
                                    color: Some(run_underline.color.unwrap_or(style_run.color)),
                                    thickness: run_underline.thickness,
                                    wavy: run_underline.wavy,
                                },
                            ));
                        }
                        if let Some((_, strikethrough_style)) = &mut current_strikethrough
                            && style_run.strikethrough.as_ref() != Some(strikethrough_style)
                        {
                            finished_strikethrough = current_strikethrough.take();
                        }
                        if let Some(run_strikethrough) = style_run.strikethrough.as_ref() {
                            current_strikethrough.get_or_insert((
                                point(
                                    glyph_origin.x,
                                    glyph_origin.y
                                        + (((layout.ascent * 0.5) + baseline_offset.y) * 0.5),
                                ),
                                StrikethroughStyle {
                                    color: Some(run_strikethrough.color.unwrap_or(style_run.color)),
                                    thickness: run_strikethrough.thickness,
                                },
                            ));
                        }

                        run_end += style_run.len as usize;
                        color = style_run.color;
                    } else {
                        run_end = layout.len;
                        finished_underline = current_underline.take();
                        finished_strikethrough = current_strikethrough.take();
                    }
                }

                if let Some((mut underline_origin, underline_style)) = finished_underline {
                    if underline_origin.x == glyph_origin.x {
                        underline_origin.x -= max_glyph_size.width.half();
                    };
                    window.paint_underline(
                        underline_origin,
                        glyph_origin.x - underline_origin.x,
                        &underline_style,
                    );
                }

                if let Some((mut strikethrough_origin, strikethrough_style)) =
                    finished_strikethrough
                {
                    if strikethrough_origin.x == glyph_origin.x {
                        strikethrough_origin.x -= max_glyph_size.width.half();
                    };
                    window.paint_strikethrough(
                        strikethrough_origin,
                        glyph_origin.x - strikethrough_origin.x,
                        &strikethrough_style,
                    );
                }

                let max_glyph_bounds = Bounds {
                    origin: glyph_origin,
                    size: max_glyph_size,
                };

                let content_mask = window.content_mask();
                if glyph_bounds_intersects_content_mask(
                    max_glyph_bounds,
                    content_mask.bounds,
                    window.current_transform(),
                    window.scale_factor(),
                ) {
                    let vertical_offset = point(px(0.0), glyph.position.y);
                    if glyph.is_emoji {
                        window.paint_emoji(
                            glyph_origin + baseline_offset + vertical_offset,
                            run.font_id,
                            glyph.id,
                            layout.font_size,
                        )?;
                    } else {
                        window.paint_glyph(
                            glyph_origin + baseline_offset + vertical_offset,
                            run.font_id,
                            glyph.id,
                            layout.font_size,
                            color,
                        )?;
                    }
                }
            }
        }

        let mut last_line_end_x = first_glyph_x + layout.width;
        if let Some(boundary) = wrap_boundaries.last() {
            let run = &layout.runs[boundary.run_ix];
            let glyph = &run.glyphs[boundary.glyph_ix];
            last_line_end_x -= glyph.position.x;
        }

        if let Some((mut underline_start, underline_style)) = current_underline.take() {
            if last_line_end_x == underline_start.x {
                underline_start.x -= max_glyph_size.width.half()
            };
            window.paint_underline(
                underline_start,
                last_line_end_x - underline_start.x,
                &underline_style,
            );
        }

        if let Some((mut strikethrough_start, strikethrough_style)) = current_strikethrough.take() {
            if last_line_end_x == strikethrough_start.x {
                strikethrough_start.x -= max_glyph_size.width.half()
            };
            window.paint_strikethrough(
                strikethrough_start,
                last_line_end_x - strikethrough_start.x,
                &strikethrough_style,
            );
        }

        Ok(())
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct GlyphShadowKey {
    font_id: usize,
    glyph_id: u32,
    font_size_bits: u32,
    scale_bits: u32,
    blur_steps: u32,
    tint: [u8; 3],
}

#[derive(Clone)]
struct GlyphShadowEntry {
    image: Arc<RenderImage>,
    /// Смещение растеризованной копии от базовой точки глифа, включая запас
    /// размытия и поправку на масштаб окна.
    origin: Point<Pixels>,
    size: Size<Pixels>,
}

#[derive(Default)]
struct GlyphShadowCache {
    entries: HashMap<GlyphShadowKey, GlyphShadowEntry>,
    order: VecDeque<GlyphShadowKey>,
}

const MAX_GLYPH_SHADOW_ENTRIES: usize = 1024;

thread_local! {
    static GLYPH_SHADOW_CACHE: RefCell<GlyphShadowCache> = RefCell::new(GlyphShadowCache::default());
    /// Картинки, вытесненные из кэша, но ещё могущие быть в сцене текущего
    /// кадра. Освобождаем их в начале следующего кадра, когда предыдущая сцена
    /// уже презентована; иначе `drop_image` освободит atlas-тайл, на который
    /// ещё ссылаются спрайты.
    static PENDING_SHADOW_DROPS: RefCell<VecDeque<Arc<RenderImage>>> = RefCell::new(VecDeque::new());
}

/// Освобождает atlas-тайлы вытесненных теней. Вызывается в начале кадра,
/// после презентации предыдущей сцены.
pub(super) fn flush_text_shadow_drops(window: &mut Window) {
    PENDING_SHADOW_DROPS.with(|pending| {
        for image in pending.borrow_mut().drain(..) {
            window.drop_image(image).ok();
        }
    });
}

/// Рисует CSS `text-shadow` под строкой. У GPUI нет готового размытия текста,
/// поэтому каждый глиф растеризуется один раз на ключ (шрифт, размер, цвет,
/// blur), его альфа размывается по Гауссу и кладётся под глифом картинкой.
/// Так ореол остаётся непрерывным, а не набором видимых копий букв.
fn paint_text_shadow(
    origin: Point<Pixels>,
    layout: &LineLayout,
    line_height: Pixels,
    align: &TextAlign,
    align_width: Pixels,
    wrap_boundaries: &[WrapBoundary],
    shadows: &[TextShadow],
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let padding_top = (line_height - layout.ascent - layout.descent) / 2.;
    let baseline_offset = point(px(0.0), padding_top + layout.ascent);

    // CSS рисует слои с последнего к первому: широкий ореол остаётся позади
    // узких. Сначала вычисляем общий масштаб, он одинаков для всех глифов.
    let scale_factor =
        window.scale_factor() * crate::transform_raster_multiplier(window.current_transform());

    for shadow in shadows.iter().rev() {
        if shadow.color.a <= 0.001 {
            continue;
        }

        let blur_steps = shadow.blur_radius.0.max(0.0).round() as u32;
        let tint = shadow_rgba_bytes(shadow.color);
        let key_tint = [tint[0], tint[1], tint[2]];
        let mut wraps = wrap_boundaries.iter().peekable();
        let mut glyph_origin = point(
            aligned_origin_x(origin, align_width, px(0.0), align, layout, wraps.peek()),
            origin.y,
        );
        let mut prev_glyph_position = Point::default();

        for (run_ix, run) in layout.runs.iter().enumerate() {
            for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
                glyph_origin.x += glyph.position.x - prev_glyph_position.x;

                if wraps.peek() == Some(&&WrapBoundary { run_ix, glyph_ix }) {
                    wraps.next();
                    glyph_origin.x = aligned_origin_x(
                        origin,
                        align_width,
                        glyph.position.x,
                        align,
                        layout,
                        wraps.peek(),
                    );
                    glyph_origin.y += line_height;
                }
                prev_glyph_position = glyph.position;

                // Эмодзи рисуются собственными спрайтами и не имеют глифа для тени.
                if glyph.is_emoji {
                    continue;
                }

                let key = GlyphShadowKey {
                    font_id: run.font_id.0,
                    glyph_id: glyph.id.0,
                    font_size_bits: layout.font_size.0.to_bits(),
                    scale_bits: scale_factor.to_bits(),
                    blur_steps,
                    tint: key_tint,
                };
                let Some(entry) = glyph_shadow_entry(&key, cx) else {
                    continue;
                };

                let base = glyph_origin + baseline_offset + point(px(0.0), glyph.position.y);
                let image_bounds = Bounds::new(
                    base + entry.origin + point(shadow.offset_x, shadow.offset_y),
                    entry.size,
                );

                window.with_element_opacity(Some(shadow.color.a), |window| {
                    window
                        .paint_image(
                            image_bounds,
                            image_bounds,
                            Corners::default(),
                            entry.image.clone(),
                            0,
                            false,
                        )
                        .ok();
                });
            }
        }
    }

    Ok(())
}

/// Возвращает готовую размытую картинку глифа из кеша. В пикселях хранится
/// только цвет тени; её альфа накладывается через `element_opacity`, поэтому
/// одна картинка годится для любого шага пульсации.
fn glyph_shadow_entry(key: &GlyphShadowKey, cx: &mut App) -> Option<GlyphShadowEntry> {
    GLYPH_SHADOW_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();

        if let Some(entry) = cache.entries.get(key) {
            return Some(entry.clone());
        }

        let scale_factor = f32::from_bits(key.scale_bits).max(0.5);
        let text_system = cx.text_system().clone();
        let params = RenderGlyphParams {
            font_id: FontId(key.font_id),
            glyph_id: GlyphId(key.glyph_id),
            font_size: px(f32::from_bits(key.font_size_bits)),
            subpixel_variant: point(0u8, 0u8),
            scale_factor,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: 0,
        };
        let raster_bounds = text_system.raster_bounds(&params).ok()?;
        if raster_bounds.size.width.0 == 0 || raster_bounds.size.height.0 == 0 {
            return None;
        }

        let (bitmap_size, bytes) = text_system.rasterize_glyph(&params).ok()?;
        let width = bitmap_size.width.0.max(0) as usize;
        let height = bitmap_size.height.0.max(0) as usize;
        if width == 0 || height == 0 {
            return None;
        }

        let alpha = glyph_alpha_mask(&bytes, width, height)?;
        let blur = key.blur_steps as f32;
        // CSS `text-shadow: … 10px …` — sigma = 10 / 2 = 5. Профиль 0.6 ×
        // blur был в 1.2 раза шире и заполнял промежутки между глифами, из-за
        // чего ореол выглядел прямоугольником вокруг всей строки.
        let sigma = (blur * 0.5).max(0.5);
        let pad = (sigma * 3.0).ceil().clamp(1.0, 48.0) as usize;
        let blurred = blur_glyph_mask(&alpha, width, height, pad, sigma);

        let canvas_width = width + 2 * pad;
        let canvas_height = height + 2 * pad;
        let mut pixels = Vec::with_capacity(canvas_width * canvas_height * 4);
        for value in blurred {
            let alpha_value = value.clamp(0.0, 255.0).round() as u8;
            pixels.extend_from_slice(&[key.tint[2], key.tint[1], key.tint[0], alpha_value]);
        }

        let image = RenderImage::from_bgra(canvas_width as u32, canvas_height as u32, pixels)
            .map(Arc::new)?;
        let origin = point(
            px((raster_bounds.origin.x.0 as f32 - pad as f32) / scale_factor),
            px((raster_bounds.origin.y.0 as f32 - pad as f32) / scale_factor),
        );
        let size = size(
            px(canvas_width as f32 / scale_factor),
            px(canvas_height as f32 / scale_factor),
        );
        let entry = GlyphShadowEntry { image, origin, size };

        cache.order.push_back(key.clone());
        cache.entries.insert(key.clone(), entry.clone());

        while cache.entries.len() > MAX_GLYPH_SHADOW_ENTRIES {
            let Some(old_key) = cache.order.pop_front() else {
                break;
            };

            if let Some(old) = cache.entries.remove(&old_key) {
                PENDING_SHADOW_DROPS.with(|pending| pending.borrow_mut().push_back(old.image));
            }
        }

        Some(entry)
    })
}

fn shadow_rgba_bytes(color: Hsla) -> [u8; 4] {
    let rgba = Rgba::from(color);
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;

    [channel(rgba.r), channel(rgba.g), channel(rgba.b), channel(rgba.a)]
}

fn glyph_alpha_mask(bytes: &[u8], width: usize, height: usize) -> Option<Vec<f32>> {
    let pixels = width * height;

    if bytes.len() == pixels {
        return Some(bytes.iter().map(|value| *value as f32).collect());
    }

    if bytes.len() == pixels * 4 {
        return Some(
            bytes
                .chunks_exact(4)
                .map(|pixel| pixel[3] as f32)
                .collect(),
        );
    }

    None
}

fn blur_glyph_mask(alpha: &[f32], width: usize, height: usize, pad: usize, sigma: f32) -> Vec<f32> {
    let canvas_width = width + 2 * pad;
    let canvas_height = height + 2 * pad;
    let mut blurred = vec![0.0f32; canvas_width * canvas_height];

    for y in 0..height {
        for x in 0..width {
            blurred[(y + pad) * canvas_width + (x + pad)] = alpha[y * width + x];
        }
    }

    let kernel = gaussian_kernel(sigma, pad);
    blur_alpha(&mut blurred, canvas_width, canvas_height, &kernel);
    blurred
}

fn gaussian_kernel(sigma: f32, pad: usize) -> Vec<f32> {
    let mut kernel = Vec::with_capacity(pad * 2 + 1);
    let mut total = 0.0f32;

    for offset in -(pad as isize)..=(pad as isize) {
        let x = offset as f32;
        let weight = (-(x * x) / (2.0 * sigma * sigma)).exp();
        total += weight;
        kernel.push(weight);
    }

    for weight in &mut kernel {
        *weight /= total;
    }

    kernel
}

fn blur_alpha(alpha: &mut [f32], width: usize, height: usize, kernel: &[f32]) {
    let radius = (kernel.len() / 2) as isize;
    let mut horizontal = vec![0.0f32; alpha.len()];

    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let mut sum = 0.0f32;
            for (index, weight) in kernel.iter().enumerate() {
                let sample_x = x as isize + index as isize - radius;
                if sample_x >= 0 && (sample_x as usize) < width {
                    sum += alpha[row + sample_x as usize] * weight;
                }
            }
            horizontal[row + x] = sum;
        }
    }

    let mut vertical = vec![0.0f32; alpha.len()];
    for y in 0..height {
        for x in 0..width {
            let mut sum = 0.0f32;
            for (index, weight) in kernel.iter().enumerate() {
                let sample_y = y as isize + index as isize - radius;
                if sample_y >= 0 && (sample_y as usize) < height {
                    sum += horizontal[sample_y as usize * width + x] * weight;
                }
            }
            vertical[y * width + x] = sum;
        }
    }

    alpha.copy_from_slice(&vertical);
}

fn paint_line_background(
    origin: Point<Pixels>,
    layout: &LineLayout,
    line_height: Pixels,
    align: TextAlign,
    align_width: Option<Pixels>,
    decoration_runs: &[DecorationRun],
    wrap_boundaries: &[WrapBoundary],
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let align_width = align_width.unwrap_or(layout.width);
    let line_bounds = painted_line_bounds(
        origin,
        layout,
        line_height,
        &align,
        align_width,
        wrap_boundaries.len() + 1,
    );
    window.paint_layer(line_bounds, |window| {
        let mut decoration_runs = decoration_runs.iter();
        let mut wraps = wrap_boundaries.iter().peekable();
        let mut run_end = 0;
        let mut current_background: Option<(Point<Pixels>, Hsla)> = None;
        let text_system = cx.text_system().clone();
        let mut glyph_origin = point(
            aligned_origin_x(
                origin,
                align_width,
                px(0.0),
                &align,
                layout,
                wraps.peek(),
            ),
            origin.y,
        );
        let mut prev_glyph_position = Point::default();
        let mut max_glyph_size = size(px(0.), px(0.));
        for (run_ix, run) in layout.runs.iter().enumerate() {
            max_glyph_size = text_system.bounding_box(run.font_id, layout.font_size).size;

            for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
                glyph_origin.x += glyph.position.x - prev_glyph_position.x;

                if wraps.peek() == Some(&&WrapBoundary { run_ix, glyph_ix }) {
                    wraps.next();
                    if let Some((background_origin, background_color)) = current_background.as_mut()
                    {
                        if glyph_origin.x == background_origin.x {
                            background_origin.x -= max_glyph_size.width.half()
                        }
                        window.paint_quad(fill(
                            Bounds {
                                origin: *background_origin,
                                size: size(glyph_origin.x - background_origin.x, line_height),
                            },
                            *background_color,
                        ));
                        if glyph.index < run_end {
                            background_origin.x = origin.x;
                            background_origin.y += line_height;
                        } else {
                            current_background = None;
                        }
                    }

                    glyph_origin.x = aligned_origin_x(
                        origin,
                        align_width,
                        glyph.position.x,
                        &align,
                        layout,
                        wraps.peek(),
                    );
                    glyph_origin.y += line_height;
                }
                prev_glyph_position = glyph.position;

                let mut finished_background: Option<(Point<Pixels>, Hsla)> = None;
                if glyph.index >= run_end {
                    let mut style_run = decoration_runs.next();

                    // ignore style runs that apply to a partial glyph
                    while let Some(run) = style_run {
                        if glyph.index < run_end + (run.len as usize) {
                            break;
                        }
                        run_end += run.len as usize;
                        style_run = decoration_runs.next();
                    }

                    if let Some(style_run) = style_run {
                        if let Some((_, background_color)) = &mut current_background
                            && style_run.background_color.as_ref() != Some(background_color)
                        {
                            finished_background = current_background.take();
                        }
                        if let Some(run_background) = style_run.background_color {
                            current_background.get_or_insert((
                                point(glyph_origin.x, glyph_origin.y),
                                run_background,
                            ));
                        }
                        run_end += style_run.len as usize;
                    } else {
                        run_end = layout.len;
                        finished_background = current_background.take();
                    }
                }

                if let Some((mut background_origin, background_color)) = finished_background {
                    let mut width = glyph_origin.x - background_origin.x;
                    if background_origin.x == glyph_origin.x {
                        background_origin.x -= max_glyph_size.width.half();
                    };
                    window.paint_quad(fill(
                        Bounds {
                            origin: background_origin,
                            size: size(width, line_height),
                        },
                        background_color,
                    ));
                }
            }
        }

        let mut last_line_end_x = origin.x + layout.width;
        if let Some(boundary) = wrap_boundaries.last() {
            let run = &layout.runs[boundary.run_ix];
            let glyph = &run.glyphs[boundary.glyph_ix];
            last_line_end_x -= glyph.position.x;
        }

        if let Some((mut background_origin, background_color)) = current_background.take() {
            if last_line_end_x == background_origin.x {
                background_origin.x -= max_glyph_size.width.half()
            };
            window.paint_quad(fill(
                Bounds {
                    origin: background_origin,
                    size: size(last_line_end_x - background_origin.x, line_height),
                },
                background_color,
            ));
        }

        Ok(())
    })
}

fn aligned_origin_x(
    origin: Point<Pixels>,
    align_width: Pixels,
    last_glyph_x: Pixels,
    align: &TextAlign,
    layout: &LineLayout,
    wrap_boundary: Option<&&WrapBoundary>,
) -> Pixels {
    let end_of_line = if let Some(WrapBoundary { run_ix, glyph_ix }) = wrap_boundary {
        layout.runs[*run_ix].glyphs[*glyph_ix].position.x
    } else {
        layout.width
    };

    let line_width = end_of_line - last_glyph_x;

    match align {
        TextAlign::Left => origin.x,
        TextAlign::Center => (origin.x * 2.0 + align_width - line_width) / 2.0,
        TextAlign::Right => origin.x + align_width - line_width,
    }
}

fn glyph_bounds_intersects_content_mask(
    glyph_bounds: Bounds<Pixels>,
    content_mask_bounds: Bounds<Pixels>,
    transform: TransformationMatrix,
    scale_factor: f32,
) -> bool {
    let visual_bounds = if transform == TransformationMatrix::unit() {
        glyph_bounds
    } else {
        crate::scene::transform_bounds(glyph_bounds.scale(scale_factor), transform)
            .map(|coordinate: ScaledPixels| px(coordinate.0 / scale_factor))
    };

    visual_bounds.intersects(&content_mask_bounds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FontId, GlyphId, ShapedGlyph, ShapedRun};

    /// Helper: build a ShapedLine from glyph descriptors without the platform text system.
    /// Each glyph is described as (byte_index, x_position).
    fn make_shaped_line(
        text: &str,
        glyphs: &[(usize, f32)],
        width: f32,
        decorations: &[DecorationRun],
    ) -> ShapedLine {
        let shaped_glyphs: Vec<ShapedGlyph> = glyphs
            .iter()
            .map(|&(index, x)| ShapedGlyph {
                id: GlyphId(0),
                position: point(px(x), px(0.0)),
                index,
                is_emoji: false,
            })
            .collect();

        ShapedLine {
            layout: Arc::new(LineLayout {
                font_size: px(16.0),
                width: px(width),
                ascent: px(12.0),
                descent: px(4.0),
                runs: vec![ShapedRun {
                    font_id: FontId(0),
                    glyphs: shaped_glyphs,
                }],
                len: text.len(),
            }),
            text: SharedString::new(text),
            decoration_runs: SmallVec::from(decorations.to_vec()),
        }
    }

    #[test]
    fn test_split_at_invariants() {
        // Split "abcdef" at every possible byte index and verify structural invariants.
        let line = make_shaped_line(
            "abcdef",
            &[
                (0, 0.0),
                (1, 10.0),
                (2, 20.0),
                (3, 30.0),
                (4, 40.0),
                (5, 50.0),
            ],
            60.0,
            &[],
        );

        for i in 0..=6 {
            let (left, right) = line.split_at(i);

            assert_eq!(
                left.width() + right.width(),
                line.width(),
                "widths must sum at split={i}"
            );
            assert_eq!(
                left.len() + right.len(),
                line.len(),
                "lengths must sum at split={i}"
            );
            assert_eq!(
                format!("{}{}", left.text.as_ref(), right.text.as_ref()),
                "abcdef",
                "text must concatenate at split={i}"
            );
            assert_eq!(left.font_size, line.font_size, "font_size at split={i}");
            assert_eq!(right.ascent, line.ascent, "ascent at split={i}");
            assert_eq!(right.descent, line.descent, "descent at split={i}");
        }

        // Edge: split at 0 produces no left runs, full content on right
        let (left, right) = line.split_at(0);
        assert_eq!(left.runs.len(), 0);
        assert_eq!(right.runs[0].glyphs.len(), 6);

        // Edge: split at end produces full content on left, no right runs
        let (left, right) = line.split_at(6);
        assert_eq!(left.runs[0].glyphs.len(), 6);
        assert_eq!(right.runs.len(), 0);
    }

    #[test]
    fn test_split_at_glyph_rebasing() {
        // Two font runs (simulating a font fallback boundary at byte 3):
        //   run A (FontId 0): glyphs at bytes 0,1,2  positions 0,10,20
        //   run B (FontId 1): glyphs at bytes 3,4,5  positions 30,40,50
        // Successive splits simulate the incremental splitting done during wrap.
        let line = ShapedLine {
            layout: Arc::new(LineLayout {
                font_size: px(16.0),
                width: px(60.0),
                ascent: px(12.0),
                descent: px(4.0),
                runs: vec![
                    ShapedRun {
                        font_id: FontId(0),
                        glyphs: vec![
                            ShapedGlyph {
                                id: GlyphId(0),
                                position: point(px(0.0), px(0.0)),
                                index: 0,
                                is_emoji: false,
                            },
                            ShapedGlyph {
                                id: GlyphId(0),
                                position: point(px(10.0), px(0.0)),
                                index: 1,
                                is_emoji: false,
                            },
                            ShapedGlyph {
                                id: GlyphId(0),
                                position: point(px(20.0), px(0.0)),
                                index: 2,
                                is_emoji: false,
                            },
                        ],
                    },
                    ShapedRun {
                        font_id: FontId(1),
                        glyphs: vec![
                            ShapedGlyph {
                                id: GlyphId(0),
                                position: point(px(30.0), px(0.0)),
                                index: 3,
                                is_emoji: false,
                            },
                            ShapedGlyph {
                                id: GlyphId(0),
                                position: point(px(40.0), px(0.0)),
                                index: 4,
                                is_emoji: false,
                            },
                            ShapedGlyph {
                                id: GlyphId(0),
                                position: point(px(50.0), px(0.0)),
                                index: 5,
                                is_emoji: false,
                            },
                        ],
                    },
                ],
                len: 6,
            }),
            text: "abcdef".into(),
            decoration_runs: SmallVec::new(),
        };

        // First split at byte 2 — mid-run in run A
        let (first, remainder) = line.split_at(2);
        assert_eq!(first.text.as_ref(), "ab");
        assert_eq!(first.runs.len(), 1);
        assert_eq!(first.runs[0].font_id, FontId(0));

        // Remainder "cdef" should have two runs: tail of A (1 glyph) + all of B (3 glyphs)
        assert_eq!(remainder.text.as_ref(), "cdef");
        assert_eq!(remainder.runs.len(), 2);
        assert_eq!(remainder.runs[0].font_id, FontId(0));
        assert_eq!(remainder.runs[0].glyphs.len(), 1);
        assert_eq!(remainder.runs[0].glyphs[0].index, 0);
        assert_eq!(remainder.runs[0].glyphs[0].position.x, px(0.0));
        assert_eq!(remainder.runs[1].font_id, FontId(1));
        assert_eq!(remainder.runs[1].glyphs[0].index, 1);
        assert_eq!(remainder.runs[1].glyphs[0].position.x, px(10.0));

        // Second split at byte 2 within remainder — crosses the run boundary
        let (second, final_part) = remainder.split_at(2);
        assert_eq!(second.text.as_ref(), "cd");
        assert_eq!(final_part.text.as_ref(), "ef");
        assert_eq!(final_part.runs[0].glyphs[0].index, 0);
        assert_eq!(final_part.runs[0].glyphs[0].position.x, px(0.0));

        // Widths must sum across all three pieces
        assert_eq!(
            first.width() + second.width() + final_part.width(),
            line.width()
        );
    }

    #[test]
    fn test_split_at_decorations() {
        // Three decoration runs: red [0..2), green [2..5), blue [5..6).
        // Split at byte 3 — red goes entirely left, green straddles, blue goes entirely right.
        let red = Hsla {
            h: 0.0,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        };
        let green = Hsla {
            h: 0.3,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        };
        let blue = Hsla {
            h: 0.6,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        };

        let line = make_shaped_line(
            "abcdef",
            &[
                (0, 0.0),
                (1, 10.0),
                (2, 20.0),
                (3, 30.0),
                (4, 40.0),
                (5, 50.0),
            ],
            60.0,
            &[
                DecorationRun {
                    len: 2,
                    color: red,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                },
                DecorationRun {
                    len: 3,
                    color: green,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                },
                DecorationRun {
                    len: 1,
                    color: blue,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                },
            ],
        );

        let (left, right) = line.split_at(3);

        // Left: red(2) + green(1) — green straddled, left portion has len 1
        assert_eq!(left.decoration_runs.len(), 2);
        assert_eq!(left.decoration_runs[0].len, 2);
        assert_eq!(left.decoration_runs[0].color, red);
        assert_eq!(left.decoration_runs[1].len, 1);
        assert_eq!(left.decoration_runs[1].color, green);

        // Right: green(2) + blue(1) — green straddled, right portion has len 2
        assert_eq!(right.decoration_runs.len(), 2);
        assert_eq!(right.decoration_runs[0].len, 2);
        assert_eq!(right.decoration_runs[0].color, green);
        assert_eq!(right.decoration_runs[1].len, 1);
        assert_eq!(right.decoration_runs[1].color, blue);
    }

    #[test]
    fn translated_glyph_culling_uses_visual_bounds() {
        let glyph_bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(10.0), px(10.0)));
        let content_mask = Bounds::new(point(px(100.0), px(0.0)), size(px(10.0), px(10.0)));
        let transform =
            TransformationMatrix::unit().translate(point(ScaledPixels(100.0), ScaledPixels(0.0)));

        assert!(glyph_bounds_intersects_content_mask(
            glyph_bounds,
            content_mask,
            transform,
            1.0
        ));
    }

    #[test]
    fn painted_line_bounds_follow_text_alignment() {
        let layout = make_shaped_line("abc", &[(0, 0.0), (1, 12.0), (2, 24.0)], 36.0, &[]);
        let origin = point(px(10.0), px(5.0));

        let left = painted_line_bounds(
            origin,
            &layout.layout,
            px(20.0),
            &TextAlign::Left,
            px(300.0),
            1,
        );
        assert_eq!(left.origin, point(px(10.0), px(5.0)));
        assert_eq!(left.size, size(px(36.0), px(20.0)));

        let center = painted_line_bounds(
            origin,
            &layout.layout,
            px(20.0),
            &TextAlign::Center,
            px(300.0),
            1,
        );
        assert_eq!(center.origin, point(px(142.0), px(5.0)));
        assert_eq!(center.size, size(px(36.0), px(20.0)));

        let right = painted_line_bounds(
            origin,
            &layout.layout,
            px(20.0),
            &TextAlign::Right,
            px(300.0),
            1,
        );
        assert_eq!(right.origin, point(px(274.0), px(5.0)));
        assert_eq!(right.size, size(px(36.0), px(20.0)));

        // Правый край слоя совпадает с правым краем текстового блока:
        // перекрывающая его позже панель обязана получить больший порядок.
        let sidebar = Bounds::new(point(px(280.0), px(0.0)), size(px(20.0), px(30.0)));
        assert!(right.intersects(&sidebar));
    }

    #[test]
    fn right_aligned_text_keeps_overlapping_panel_above_it() {
        use crate::scene::{Quad, Scene};
        use crate::ContentMask;

        let scale = |bounds: Bounds<Pixels>| Bounds {
            origin: point(
                ScaledPixels(bounds.origin.x.0),
                ScaledPixels(bounds.origin.y.0),
            ),
            size: size(
                ScaledPixels(bounds.size.width.0),
                ScaledPixels(bounds.size.height.0),
            ),
        };
        let insert_quad = |scene: &mut Scene, bounds: Bounds<ScaledPixels>| {
            scene.insert_primitive(Quad {
                bounds,
                content_mask: ContentMask { bounds },
                ..Default::default()
            });
        };

        // Слой правого текста в поле шириной 300 px: глифы нарисованы у
        // правого края (x 1064..1124), а не у левого (x 824..884).
        let layout = make_shaped_line("abc", &[(0, 0.0), (1, 12.0), (2, 24.0)], 60.0, &[]);
        let text = painted_line_bounds(
            point(px(824.0), px(326.0)),
            &layout.layout,
            px(27.0),
            &TextAlign::Right,
            px(300.0),
            1,
        );
        assert_eq!(text.origin.x, px(1064.0));
        assert_eq!(text.size.width, px(60.0));

        let mut scene = Scene::default();
        let full = Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(720.0)));
        scene.push_layer(scale(full));
        scene.pop_layer();

        // Скрытое меню под попапом: несколько вложенных слоёв в левой части
        // поля текста поднимают порядок будущего слоя текста.
        let hidden = Bounds::new(point(px(820.0), px(320.0)), size(px(70.0), px(30.0)));
        for _ in 0..5 {
            scene.push_layer(scale(hidden));
        }
        for _ in 0..5 {
            scene.pop_layer();
        }

        scene.push_layer(scale(text));
        insert_quad(&mut scene, scale(text));
        scene.pop_layer();

        // Выехавшая позже боковая панель перекрывает правый край текста.
        let panel = Bounds::new(point(px(980.0), px(0.0)), size(px(300.0), px(720.0)));
        scene.push_layer(scale(panel));
        insert_quad(&mut scene, scale(panel));
        scene.pop_layer();

        scene.finish();
        assert!(scene.quads[1].order > scene.quads[0].order);
    }

    #[test]
    fn scaled_glyph_culling_uses_visual_bounds() {
        let glyph_bounds = Bounds::new(point(px(10.0), px(10.0)), size(px(10.0), px(10.0)));
        let content_mask = Bounds::new(point(px(20.0), px(20.0)), size(px(20.0), px(20.0)));
        let transform = TransformationMatrix::unit().scale(size(2.0, 2.0));

        assert!(glyph_bounds_intersects_content_mask(
            glyph_bounds,
            content_mask,
            transform,
            1.0
        ));
    }
}
