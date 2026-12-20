// todo("windows"): remove
#![cfg_attr(windows, allow(dead_code))]

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AtlasTextureId, AtlasTile, Background, Bounds, ContentMask, Corners, Edges, Hsla, Pixels,
    Point, Radians, ScaledPixels, Size, bounds_tree::BoundsTree, point,
};
use std::{
    fmt::Debug,
    iter::Peekable,
    ops::{Add, Range, Sub},
    slice,
};

#[allow(non_camel_case_types, unused)]
#[expect(missing_docs)]
pub type PathVertex_ScaledPixels = PathVertex<ScaledPixels>;

#[expect(missing_docs)]
pub type DrawOrder = u32;

/// A boolean stored as a `u32` so that GPU-facing structs contain no
/// compiler-inserted padding bytes, which would be undefined behavior to
/// reinterpret as `&[u8]` when writing instance buffers. Guaranteed to be
/// `0` or `1` by construction; shaders read it as a `u32`/`uint`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct PaddedBool32(u32);

impl From<bool> for PaddedBool32 {
    fn from(value: bool) -> Self {
        PaddedBool32(value as u32)
    }
}

#[derive(Default)]
#[expect(missing_docs)]
pub struct Scene {
    pub(crate) paint_operations: Vec<PaintOperation>,
    primitive_bounds: BoundsTree<ScaledPixels>,
    layer_stack: Vec<DrawOrder>,
    pub shadows: Vec<Shadow>,
    pub quads: Vec<Quad>,
    pub paths: Vec<Path<ScaledPixels>>,
    pub underlines: Vec<Underline>,
    pub monochrome_sprites: Vec<MonochromeSprite>,
    pub subpixel_sprites: Vec<SubpixelSprite>,
    pub polychrome_sprites: Vec<PolychromeSprite>,
    pub surfaces: Vec<PaintSurface>,
    /// Индексы теней/спрайтов, чья альфа домножается нативным pulse-фактором
    /// при каждой записи кадра. Отдельные векторы не меняют POD-раскладку
    /// GPU-структур и не требуют правок WGSL.
    pub pulse_shadows: Vec<usize>,
    pub pulse_sprites: Vec<usize>,
}

#[expect(missing_docs)]
impl Scene {
    pub fn clear(&mut self) {
        self.paint_operations.clear();
        self.primitive_bounds.clear();
        self.layer_stack.clear();
        self.paths.clear();
        self.shadows.clear();
        self.quads.clear();
        self.underlines.clear();
        self.monochrome_sprites.clear();
        self.subpixel_sprites.clear();
        self.polychrome_sprites.clear();
        self.surfaces.clear();
        self.pulse_shadows.clear();
        self.pulse_sprites.clear();
    }

    pub fn len(&self) -> usize {
        self.paint_operations.len()
    }

    pub fn push_layer(&mut self, bounds: Bounds<ScaledPixels>) {
        let order = self.primitive_bounds.insert(bounds);
        self.layer_stack.push(order);
        self.paint_operations
            .push(PaintOperation::StartLayer(bounds));
    }

    pub fn pop_layer(&mut self) {
        self.layer_stack.pop();
        self.paint_operations.push(PaintOperation::EndLayer);
    }

    pub fn insert_primitive(&mut self, primitive: impl Into<Primitive>) {
        self.insert_transformed_primitive(primitive, TransformationMatrix::unit(), false);
    }

    pub(crate) fn insert_pulsed_primitive(&mut self, primitive: impl Into<Primitive>) {
        self.insert_transformed_primitive(primitive, TransformationMatrix::unit(), true);
    }

    pub(crate) fn insert_transformed_primitive(
        &mut self,
        primitive: impl Into<Primitive>,
        transform: TransformationMatrix,
        pulse: bool,
    ) {
        let mut primitive = primitive.into().transform(transform);
        let clipped_bounds = primitive
            .visual_bounds()
            .intersect(&primitive.content_mask().bounds);

        if clipped_bounds.is_empty() {
            return;
        }

        let order = self
            .layer_stack
            .last()
            .copied()
            .unwrap_or_else(|| self.primitive_bounds.insert(clipped_bounds));
        match &mut primitive {
            Primitive::Shadow(shadow) => {
                shadow.order = order;
                let index = self.shadows.len();
                self.shadows.push(*shadow);
                if pulse {
                    self.pulse_shadows.push(index);
                }
            }
            Primitive::Quad(quad) => {
                quad.order = order;
                self.quads.push(*quad);
            }
            Primitive::Path(path) => {
                path.order = order;
                path.id = PathId(self.paths.len());
                self.paths.push(path.clone());
            }
            Primitive::Underline(underline) => {
                underline.order = order;
                self.underlines.push(*underline);
            }
            Primitive::MonochromeSprite(sprite) => {
                sprite.order = order;
                self.monochrome_sprites.push(*sprite);
            }
            Primitive::SubpixelSprite(sprite) => {
                sprite.order = order;
                self.subpixel_sprites.push(*sprite);
            }
            Primitive::PolychromeSprite(sprite) => {
                sprite.order = order;
                let index = self.polychrome_sprites.len();
                self.polychrome_sprites.push(*sprite);
                if pulse {
                    self.pulse_sprites.push(index);
                }
            }
            Primitive::Surface(surface) => {
                surface.order = order;
                self.surfaces.push(surface.clone());
            }
        }
        self.paint_operations.push(PaintOperation::Primitive {
            primitive,
            pulse,
        });
    }

    pub fn replay(&mut self, range: Range<usize>, prev_scene: &Scene) {
        for operation in &prev_scene.paint_operations[range] {
            match operation {
                PaintOperation::Primitive { primitive, pulse } => {
                    if *pulse {
                        self.insert_pulsed_primitive(primitive.clone());
                    } else {
                        self.insert_primitive(primitive.clone());
                    }
                }
                PaintOperation::StartLayer(bounds) => self.push_layer(*bounds),
                PaintOperation::EndLayer => self.pop_layer(),
            }
        }
    }

    pub fn finish(&mut self) {
        sort_with_pulses(&mut self.shadows, &mut self.pulse_shadows, |shadow| {
            shadow.order
        });
        self.quads.sort_by_key(|quad| quad.order);
        self.paths.sort_by_key(|path| path.order);
        self.underlines.sort_by_key(|underline| underline.order);
        self.monochrome_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        self.subpixel_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        sort_with_pulses(
            &mut self.polychrome_sprites,
            &mut self.pulse_sprites,
            |sprite| (sprite.order, sprite.tile.tile_id),
        );
        self.surfaces.sort_by_key(|surface| surface.order);
    }

    #[cfg_attr(
        all(
            any(target_os = "linux", target_os = "freebsd"),
            not(any(feature = "x11", feature = "wayland"))
        ),
        allow(dead_code)
    )]
    pub fn batches(&self) -> impl Iterator<Item = PrimitiveBatch> + '_ {
        BatchIterator {
            shadows_start: 0,
            shadows_iter: self.shadows.iter().peekable(),
            quads_start: 0,
            quads_iter: self.quads.iter().peekable(),
            paths_start: 0,
            paths_iter: self.paths.iter().peekable(),
            underlines_start: 0,
            underlines_iter: self.underlines.iter().peekable(),
            monochrome_sprites_start: 0,
            monochrome_sprites_iter: self.monochrome_sprites.iter().peekable(),
            subpixel_sprites_start: 0,
            subpixel_sprites_iter: self.subpixel_sprites.iter().peekable(),
            polychrome_sprites_start: 0,
            polychrome_sprites_iter: self.polychrome_sprites.iter().peekable(),
            surfaces_start: 0,
            surfaces_iter: self.surfaces.iter().peekable(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) enum PrimitiveKind {
    Shadow,
    #[default]
    Quad,
    Path,
    Underline,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite,
    Surface,
}

pub(crate) enum PaintOperation {
    Primitive { primitive: Primitive, pulse: bool },
    StartLayer(Bounds<ScaledPixels>),
    EndLayer,
}

/// Стабильная сортировка с пересчётом индексов пульсирующих примитивов:
/// после `finish` индексы должны указывать на те же элементы в GPU-массивах.
fn sort_with_pulses<T: Copy, K: Ord>(
    items: &mut Vec<T>,
    pulse_indices: &mut Vec<usize>,
    key: impl Fn(&T) -> K,
) {
    let previous = std::mem::take(pulse_indices);
    if previous.is_empty() {
        items.sort_by_key(key);
        return;
    }

    let mut marked = vec![false; items.len()];
    for index in previous {
        if let Some(slot) = marked.get_mut(index) {
            *slot = true;
        }
    }
    let mut indexed: Vec<(usize, T)> = std::mem::take(items).into_iter().enumerate().collect();
    indexed.sort_by_key(|(_, item)| key(item));
    for (new_index, (old_index, item)) in indexed.into_iter().enumerate() {
        if marked.get(old_index).copied().unwrap_or(false) {
            pulse_indices.push(new_index);
        }
        items.push(item);
    }
}

#[derive(Clone)]
#[expect(missing_docs)]
pub enum Primitive {
    Shadow(Shadow),
    Quad(Quad),
    Path(Path<ScaledPixels>),
    Underline(Underline),
    MonochromeSprite(MonochromeSprite),
    SubpixelSprite(SubpixelSprite),
    PolychromeSprite(PolychromeSprite),
    Surface(PaintSurface),
}

#[expect(missing_docs)]
impl Primitive {
    pub fn bounds(&self) -> &Bounds<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.bounds,
            Primitive::Quad(quad) => &quad.bounds,
            Primitive::Path(path) => &path.bounds,
            Primitive::Underline(underline) => &underline.bounds,
            Primitive::MonochromeSprite(sprite) => &sprite.bounds,
            Primitive::SubpixelSprite(sprite) => &sprite.bounds,
            Primitive::PolychromeSprite(sprite) => &sprite.bounds,
            Primitive::Surface(surface) => &surface.bounds,
        }
    }

    pub fn content_mask(&self) -> &ContentMask<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.content_mask,
            Primitive::Quad(quad) => &quad.content_mask,
            Primitive::Path(path) => &path.content_mask,
            Primitive::Underline(underline) => &underline.content_mask,
            Primitive::MonochromeSprite(sprite) => &sprite.content_mask,
            Primitive::SubpixelSprite(sprite) => &sprite.content_mask,
            Primitive::PolychromeSprite(sprite) => &sprite.content_mask,
            Primitive::Surface(surface) => &surface.content_mask,
        }
    }

    fn visual_bounds(&self) -> Bounds<ScaledPixels> {
        match self {
            Primitive::MonochromeSprite(sprite) => {
                transform_bounds(sprite.bounds, sprite.transformation)
            }
            Primitive::SubpixelSprite(sprite) => {
                transform_bounds(sprite.bounds, sprite.transformation)
            }
            _ => *self.bounds(),
        }
    }

    fn transform(self, transform: TransformationMatrix) -> Self {
        if transform == TransformationMatrix::unit() {
            return self;
        }

        match self {
            Primitive::Shadow(mut shadow) => {
                shadow.bounds = transform_bounds(shadow.bounds, transform);
                shadow.element_bounds = transform_bounds(shadow.element_bounds, transform);
                if let Some(scale) = transform.uniform_scale() {
                    shadow.blur_radius = ScaledPixels(shadow.blur_radius.0 * scale);
                    shadow.corner_radii = scale_corners(shadow.corner_radii, scale);
                    shadow.element_corner_radii = scale_corners(shadow.element_corner_radii, scale);
                }
                Primitive::Shadow(shadow)
            }
            Primitive::Quad(mut quad) => {
                quad.bounds = transform_bounds(quad.bounds, transform);
                if let Some(scale) = transform.uniform_scale() {
                    quad.corner_radii = scale_corners(quad.corner_radii, scale);
                    quad.border_widths = quad
                        .border_widths
                        .map(|width| ScaledPixels(width.0 * scale));
                }
                Primitive::Quad(quad)
            }
            Primitive::Path(mut path) => {
                path.transform(transform);
                Primitive::Path(path)
            }
            Primitive::Underline(mut underline) => {
                underline.bounds = transform_bounds(underline.bounds, transform);
                if let Some(scale) = transform.uniform_scale() {
                    underline.thickness = ScaledPixels(underline.thickness.0 * scale);
                }
                Primitive::Underline(underline)
            }
            Primitive::MonochromeSprite(mut sprite) => {
                sprite.transformation = transform.compose(sprite.transformation);
                Primitive::MonochromeSprite(sprite)
            }
            Primitive::SubpixelSprite(mut sprite) => {
                sprite.transformation = transform.compose(sprite.transformation);
                Primitive::SubpixelSprite(sprite)
            }
            Primitive::PolychromeSprite(mut sprite) => {
                sprite.bounds = transform_bounds(sprite.bounds, transform);
                if let Some(scale) = transform.uniform_scale() {
                    sprite.corner_radii = scale_corners(sprite.corner_radii, scale);
                }
                Primitive::PolychromeSprite(sprite)
            }
            Primitive::Surface(mut surface) => {
                surface.bounds = transform_bounds(surface.bounds, transform);
                Primitive::Surface(surface)
            }
        }
    }
}

fn scale_corners(corners: Corners<ScaledPixels>, scale: f32) -> Corners<ScaledPixels> {
    corners.map(|radius| ScaledPixels(radius.0 * scale))
}

pub(crate) fn transform_bounds(
    bounds: Bounds<ScaledPixels>,
    transform: TransformationMatrix,
) -> Bounds<ScaledPixels> {
    let top_left = transform.apply_scaled(bounds.origin);
    let top_right = transform.apply_scaled(point(bounds.right(), bounds.top()));
    let bottom_left = transform.apply_scaled(point(bounds.left(), bounds.bottom()));
    let bottom_right = transform.apply_scaled(point(bounds.right(), bounds.bottom()));

    let left = top_left
        .x
        .0
        .min(top_right.x.0)
        .min(bottom_left.x.0)
        .min(bottom_right.x.0);
    let top = top_left
        .y
        .0
        .min(top_right.y.0)
        .min(bottom_left.y.0)
        .min(bottom_right.y.0);
    let right = top_left
        .x
        .0
        .max(top_right.x.0)
        .max(bottom_left.x.0)
        .max(bottom_right.x.0);
    let bottom = top_left
        .y
        .0
        .max(top_right.y.0)
        .max(bottom_left.y.0)
        .max(bottom_right.y.0);

    Bounds::from_corners(
        point(ScaledPixels(left), ScaledPixels(top)),
        point(ScaledPixels(right), ScaledPixels(bottom)),
    )
}

#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
struct BatchIterator<'a> {
    shadows_start: usize,
    shadows_iter: Peekable<slice::Iter<'a, Shadow>>,
    quads_start: usize,
    quads_iter: Peekable<slice::Iter<'a, Quad>>,
    paths_start: usize,
    paths_iter: Peekable<slice::Iter<'a, Path<ScaledPixels>>>,
    underlines_start: usize,
    underlines_iter: Peekable<slice::Iter<'a, Underline>>,
    monochrome_sprites_start: usize,
    monochrome_sprites_iter: Peekable<slice::Iter<'a, MonochromeSprite>>,
    subpixel_sprites_start: usize,
    subpixel_sprites_iter: Peekable<slice::Iter<'a, SubpixelSprite>>,
    polychrome_sprites_start: usize,
    polychrome_sprites_iter: Peekable<slice::Iter<'a, PolychromeSprite>>,
    surfaces_start: usize,
    surfaces_iter: Peekable<slice::Iter<'a, PaintSurface>>,
}

impl<'a> Iterator for BatchIterator<'a> {
    type Item = PrimitiveBatch;

    fn next(&mut self) -> Option<Self::Item> {
        let mut orders_and_kinds = [
            (
                self.shadows_iter.peek().map(|s| s.order),
                PrimitiveKind::Shadow,
            ),
            (self.quads_iter.peek().map(|q| q.order), PrimitiveKind::Quad),
            (self.paths_iter.peek().map(|q| q.order), PrimitiveKind::Path),
            (
                self.underlines_iter.peek().map(|u| u.order),
                PrimitiveKind::Underline,
            ),
            (
                self.monochrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::MonochromeSprite,
            ),
            (
                self.subpixel_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::SubpixelSprite,
            ),
            (
                self.polychrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::PolychromeSprite,
            ),
            (
                self.surfaces_iter.peek().map(|s| s.order),
                PrimitiveKind::Surface,
            ),
        ];
        orders_and_kinds.sort_by_key(|(order, kind)| (order.unwrap_or(u32::MAX), *kind));

        let first = orders_and_kinds[0];
        let second = orders_and_kinds[1];
        let (batch_kind, max_order_and_kind) = if first.0.is_some() {
            (first.1, (second.0.unwrap_or(u32::MAX), second.1))
        } else {
            return None;
        };

        match batch_kind {
            PrimitiveKind::Shadow => {
                let shadows_start = self.shadows_start;
                let mut shadows_end = shadows_start + 1;
                self.shadows_iter.next();
                while self
                    .shadows_iter
                    .next_if(|shadow| (shadow.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    shadows_end += 1;
                }
                self.shadows_start = shadows_end;
                Some(PrimitiveBatch::Shadows(shadows_start..shadows_end))
            }
            PrimitiveKind::Quad => {
                let quads_start = self.quads_start;
                let mut quads_end = quads_start + 1;
                self.quads_iter.next();
                while self
                    .quads_iter
                    .next_if(|quad| (quad.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    quads_end += 1;
                }
                self.quads_start = quads_end;
                Some(PrimitiveBatch::Quads(quads_start..quads_end))
            }
            PrimitiveKind::Path => {
                let paths_start = self.paths_start;
                let mut paths_end = paths_start + 1;
                self.paths_iter.next();
                while self
                    .paths_iter
                    .next_if(|path| (path.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    paths_end += 1;
                }
                self.paths_start = paths_end;
                Some(PrimitiveBatch::Paths(paths_start..paths_end))
            }
            PrimitiveKind::Underline => {
                let underlines_start = self.underlines_start;
                let mut underlines_end = underlines_start + 1;
                self.underlines_iter.next();
                while self
                    .underlines_iter
                    .next_if(|underline| (underline.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    underlines_end += 1;
                }
                self.underlines_start = underlines_end;
                Some(PrimitiveBatch::Underlines(underlines_start..underlines_end))
            }
            PrimitiveKind::MonochromeSprite => {
                let texture_id = self.monochrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.monochrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.monochrome_sprites_iter.next();
                while self
                    .monochrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.monochrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::SubpixelSprite => {
                let texture_id = self.subpixel_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.subpixel_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.subpixel_sprites_iter.next();
                while self
                    .subpixel_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.subpixel_sprites_start = sprites_end;
                Some(PrimitiveBatch::SubpixelSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::PolychromeSprite => {
                let texture_id = self.polychrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.polychrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.polychrome_sprites_iter.next();
                while self
                    .polychrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.polychrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::Surface => {
                let surfaces_start = self.surfaces_start;
                let mut surfaces_end = surfaces_start + 1;
                self.surfaces_iter.next();
                while self
                    .surfaces_iter
                    .next_if(|surface| (surface.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    surfaces_end += 1;
                }
                self.surfaces_start = surfaces_end;
                Some(PrimitiveBatch::Surfaces(surfaces_start..surfaces_end))
            }
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
#[allow(missing_docs)]
pub enum PrimitiveBatch {
    Shadows(Range<usize>),
    Quads(Range<usize>),
    Paths(Range<usize>),
    Underlines(Range<usize>),
    MonochromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    SubpixelSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    PolychromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    Surfaces(Range<usize>),
}

impl PrimitiveBatch {
    #[expect(missing_docs)]
    pub fn label(&self) -> String {
        match self {
            Self::Shadows(range) => format!("shadows ({})", range.len()),
            Self::Quads(range) => format!("quads ({})", range.len()),
            Self::Paths(range) => format!("paths ({})", range.len()),
            Self::Underlines(range) => format!("underlines ({})", range.len()),
            Self::MonochromeSprites { texture_id, range } => {
                format!(
                    "monochrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::SubpixelSprites { texture_id, range } => {
                format!(
                    "subpixel sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::PolychromeSprites { texture_id, range } => {
                format!(
                    "polychrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::Surfaces(range) => format!("surfaces ({})", range.len()),
        }
    }
}

#[derive(Default, Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Quad {
    pub order: DrawOrder,
    pub border_style: BorderStyle,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub background: Background,
    pub border_color: Hsla,
    pub corner_radii: Corners<ScaledPixels>,
    pub border_widths: Edges<ScaledPixels>,
}

impl From<Quad> for Primitive {
    fn from(quad: Quad) -> Self {
        Primitive::Quad(quad)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Underline {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub thickness: ScaledPixels,
    pub wavy: PaddedBool32,
}

impl From<Underline> for Primitive {
    fn from(underline: Underline) -> Self {
        Primitive::Underline(underline)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Shadow {
    pub order: DrawOrder,
    pub blur_radius: ScaledPixels,
    pub bounds: Bounds<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub element_bounds: Bounds<ScaledPixels>,
    pub element_corner_radii: Corners<ScaledPixels>,
    /// 0 = drop shadow (rendered outside the element), 1 = inset shadow (rendered inside).
    pub inset: u32,
    pub pad: u32, // align to 8 bytes
}

impl From<Shadow> for Primitive {
    fn from(shadow: Shadow) -> Self {
        Primitive::Shadow(shadow)
    }
}

/// The style of a border.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(C)]
pub enum BorderStyle {
    /// A solid border.
    #[default]
    Solid = 0,
    /// A dashed border.
    Dashed = 1,
}

/// A data type representing a 2 dimensional transformation that can be applied to an element.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[repr(C)]
pub struct TransformationMatrix {
    /// 2x2 matrix containing rotation and scale,
    /// stored row-major
    pub rotation_scale: [[f32; 2]; 2],
    /// translation vector
    pub translation: [f32; 2],
}

impl Eq for TransformationMatrix {}

impl TransformationMatrix {
    /// The unit matrix, has no effect.
    pub fn unit() -> Self {
        Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [0.0, 0.0],
        }
    }

    /// Move the origin by a given point
    pub fn translate(mut self, point: Point<ScaledPixels>) -> Self {
        self.compose(Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [point.x.0, point.y.0],
        })
    }

    /// Clockwise rotation in radians around the origin
    pub fn rotate(self, angle: Radians) -> Self {
        self.compose(Self {
            rotation_scale: [
                [angle.0.cos(), -angle.0.sin()],
                [angle.0.sin(), angle.0.cos()],
            ],
            translation: [0.0, 0.0],
        })
    }

    /// Scale around the origin
    pub fn scale(self, size: Size<f32>) -> Self {
        self.compose(Self {
            rotation_scale: [[size.width, 0.0], [0.0, size.height]],
            translation: [0.0, 0.0],
        })
    }

    /// Perform matrix multiplication with another transformation
    /// to produce a new transformation that is the result of
    /// applying both transformations: first, `other`, then `self`.
    #[inline]
    pub fn compose(self, other: TransformationMatrix) -> TransformationMatrix {
        if other == Self::unit() {
            return self;
        }
        // Perform matrix multiplication
        TransformationMatrix {
            rotation_scale: [
                [
                    self.rotation_scale[0][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][0],
                    self.rotation_scale[0][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][1],
                ],
                [
                    self.rotation_scale[1][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][0],
                    self.rotation_scale[1][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][1],
                ],
            ],
            translation: [
                self.translation[0]
                    + self.rotation_scale[0][0] * other.translation[0]
                    + self.rotation_scale[0][1] * other.translation[1],
                self.translation[1]
                    + self.rotation_scale[1][0] * other.translation[0]
                    + self.rotation_scale[1][1] * other.translation[1],
            ],
        }
    }

    /// Applies this transform to a point in the same coordinate space as its translation.
    pub fn apply(&self, point: Point<Pixels>) -> Point<Pixels> {
        let input = [point.x.0, point.y.0];
        let mut output = self.translation;
        for (i, output_cell) in output.iter_mut().enumerate() {
            for (k, input_cell) in input.iter().enumerate() {
                *output_cell += self.rotation_scale[i][k] * *input_cell;
            }
        }
        Point::new(output[0].into(), output[1].into())
    }

    /// Returns the inverse, or `None` for a singular or non-finite transform.
    pub fn inverse(self) -> Option<Self> {
        let [[xx, xy], [yx, yy]] = self.rotation_scale;
        let determinant = xx * yy - xy * yx;
        if determinant == 0. || !determinant.is_finite() {
            return None;
        }
        let rotation_scale = [
            [yy / determinant, -xy / determinant],
            [-yx / determinant, xx / determinant],
        ];
        let translation = rotation_scale
            .map(|row| -(row[0] * self.translation[0] + row[1] * self.translation[1]));
        let inverse = Self {
            rotation_scale,
            translation,
        };
        inverse
            .rotation_scale
            .iter()
            .flatten()
            .chain(inverse.translation.iter())
            .all(|value| value.is_finite())
            .then_some(inverse)
    }

    /// Returns the axis-aligned bounds enclosing the transformed rectangle.
    pub fn apply_bounds(self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        transform_bounds(bounds.map(|value| ScaledPixels(value.0)), self)
            .map(|value| Pixels(value.0))
    }

    pub(crate) fn apply_scaled(&self, point: Point<ScaledPixels>) -> Point<ScaledPixels> {
        let input = [point.x.0, point.y.0];
        let mut output = self.translation;
        for (i, output_cell) in output.iter_mut().enumerate() {
            for (k, input_cell) in input.iter().enumerate() {
                *output_cell += self.rotation_scale[i][k] * *input_cell;
            }
        }
        Point::new(ScaledPixels(output[0]), ScaledPixels(output[1]))
    }

    /// The scale this matrix applies, when it is a scale and a translation.
    ///
    /// Decorations — corner radii, border widths, shadow blur — are painted in
    /// device pixels and have no elliptical form, so a rotated or anisotropic
    /// matrix reports `None` and they keep their unscaled size.
    pub(crate) fn uniform_scale(&self) -> Option<f32> {
        let [[xx, xy], [yx, yy]] = self.rotation_scale;
        let uniform = xy.abs() < 1e-5 && yx.abs() < 1e-5 && xx > 0.0 && (xx - yy).abs() < 1e-5;
        uniform.then_some(xx)
    }
}

impl Default for TransformationMatrix {
    fn default() -> Self {
        Self::unit()
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct MonochromeSprite {
    pub order: DrawOrder,
    pub pad: u32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub tile: AtlasTile,
    pub transformation: TransformationMatrix,
}

impl From<MonochromeSprite> for Primitive {
    fn from(sprite: MonochromeSprite) -> Self {
        Primitive::MonochromeSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct SubpixelSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub tile: AtlasTile,
    pub transformation: TransformationMatrix,
}

impl From<SubpixelSprite> for Primitive {
    fn from(sprite: SubpixelSprite) -> Self {
        Primitive::SubpixelSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PolychromeSprite {
    pub order: DrawOrder,
    pub nearest_neighbor: PaddedBool32,
    pub grayscale: PaddedBool32,
    pub opacity: f32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub tile: AtlasTile,
}

impl From<PolychromeSprite> for Primitive {
    fn from(sprite: PolychromeSprite) -> Self {
        Primitive::PolychromeSprite(sprite)
    }
}

/// Вариант процедурного фона окна.
///
/// Каждому варианту соответствует WGSL-модуль в `gpui_wgpu/src/background/`
/// (общий `common.wgsl` + файл с `fs_wave`) и отдельный render pipeline,
/// который создаётся лениво только для выбранного шейдера.
#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WaveShader {
    /// Базовые волны палитры `#3586ff` (фон приложения по умолчанию).
    Breathe = 0,
    /// «5-100»: двадцать синусоид в повёрнутых координатах.
    FiveHundred = 1,
    /// «Chilly waves 2»: слои точек с разным zoom и тонкие линии.
    ChillyWaves2 = 2,
    /// «Menu effect»: raymarch по волновой поверхности и звёздная пыль.
    MenuEffect = 3,
    /// «Noise sculptor shape»: гармоники 1/3/5/7 на десяти слоях.
    NoiseSculptorShape = 4,
    /// «Plasma Waves»: шестнадцать групп плазменных линий.
    PlasmaWaves = 5,
    /// «Sin move»: тридцать синусоид с радужным перекрытием.
    SinMove = 6,
    /// «Sinebabe»: двадцать синусоидально-косинусных линий.
    Sinebabe = 7,
    /// «Waving Lights»: три источника света с fbm-искажением.
    WavingLights = 8,
    /// «Glow sine waves»: десять светящихся волн с ACES-компрессией.
    GlowSineWaves = 9,
    /// «Cool wave form»: одна сканирующая линия с тремя синусоидами.
    CoolWaveForm = 10,
    /// «Cool wave shader 2»: пятнадцать линий с радиальной дисторсией.
    CoolWaveShader2 = 11,
    /// «Cosmic Strands»: семь скрученных пульсирующих волокон.
    CosmicStrands = 12,
    /// «Laser Landscape»: сетчатые лазерные плоскости, шары и частицы.
    LaserLandscape = 13,
    /// «NeonWavesGreen»: восемнадцать зелёно-жёлтых слоёв линий.
    NeonWavesGreen = 14,
    /// «Signal - First Wave»: сигнал из восьми гармоник с bloom.
    SignalFirstWave = 15,
    /// «WaveDance»: повёрнутая парабола и синусоидальные полосы.
    WaveDance = 16,
    /// «lava sine and cosine waves»: три сдвинутые прямоугольные полосы.
    LavaSineAndCosineWaves = 17,
    /// «maxwell 145»: три волны, сжатые лоренцианом Q = 100.
    Maxwell145 = 18,
    /// «some sinus waves»: три полосы с растущим к краю blur.
    SomeSinusWaves = 19,
    /// «visu 737»: три волновые линии на тёмно-синем фоне.
    Visu737 = 20,
    /// «waves01»: двадцать синусоидальных линий в повёрнутых координатах.
    Waves01 = 21,
    /// Сцена окна FPS Test: прозрачные светящиеся кубы над неоновой сеткой.
    /// Не входит в случайный выбор фона настроек — только для `--fps-test`.
    FpsTest = 22,
}

impl WaveShader {
    /// Количество вариантов. Порядок `ALL` совпадает с порядком
    /// shader-модулей в `gpui_wgpu`.
    pub const COUNT: usize = 23;

    /// Все варианты в порядке `index()`.
    pub const ALL: [WaveShader; WaveShader::COUNT] = [
        WaveShader::Breathe,
        WaveShader::FiveHundred,
        WaveShader::ChillyWaves2,
        WaveShader::MenuEffect,
        WaveShader::NoiseSculptorShape,
        WaveShader::PlasmaWaves,
        WaveShader::SinMove,
        WaveShader::Sinebabe,
        WaveShader::WavingLights,
        WaveShader::GlowSineWaves,
        WaveShader::CoolWaveForm,
        WaveShader::CoolWaveShader2,
        WaveShader::CosmicStrands,
        WaveShader::LaserLandscape,
        WaveShader::NeonWavesGreen,
        WaveShader::SignalFirstWave,
        WaveShader::WaveDance,
        WaveShader::LavaSineAndCosineWaves,
        WaveShader::Maxwell145,
        WaveShader::SomeSinusWaves,
        WaveShader::Visu737,
        WaveShader::Waves01,
        WaveShader::FpsTest,
    ];

    /// Варианты, которые может выбрать пользователь в настройке Background
    /// (случайный выбор и `PROTEWINE_BACKGROUND`): без служебного FpsTest.
    pub const BACKGROUNDS: [WaveShader; 22] = [
        WaveShader::Breathe,
        WaveShader::FiveHundred,
        WaveShader::ChillyWaves2,
        WaveShader::MenuEffect,
        WaveShader::NoiseSculptorShape,
        WaveShader::PlasmaWaves,
        WaveShader::SinMove,
        WaveShader::Sinebabe,
        WaveShader::WavingLights,
        WaveShader::GlowSineWaves,
        WaveShader::CoolWaveForm,
        WaveShader::CoolWaveShader2,
        WaveShader::CosmicStrands,
        WaveShader::LaserLandscape,
        WaveShader::NeonWavesGreen,
        WaveShader::SignalFirstWave,
        WaveShader::WaveDance,
        WaveShader::LavaSineAndCosineWaves,
        WaveShader::Maxwell145,
        WaveShader::SomeSinusWaves,
        WaveShader::Visu737,
        WaveShader::Waves01,
    ];

    /// Индекс варианта: по нему выбираются WGSL-модуль и render pipeline.
    pub fn index(self) -> usize {
        self as usize
    }

    /// Стабильное имя для `PROTEWINE_BACKGROUND` и журнала.
    pub fn name(self) -> &'static str {
        match self {
            WaveShader::Breathe => "breathe",
            WaveShader::FiveHundred => "5_100",
            WaveShader::ChillyWaves2 => "chilly_waves_2",
            WaveShader::MenuEffect => "menu_effect",
            WaveShader::NoiseSculptorShape => "noise_sculptor_shape",
            WaveShader::PlasmaWaves => "plasma_waves",
            WaveShader::SinMove => "sin_move",
            WaveShader::Sinebabe => "sinebabe",
            WaveShader::WavingLights => "waving_lights",
            WaveShader::GlowSineWaves => "glow_sine_waves",
            WaveShader::CoolWaveForm => "cool_wave_form",
            WaveShader::CoolWaveShader2 => "cool_wave_shader_2",
            WaveShader::CosmicStrands => "cosmic_strands",
            WaveShader::LaserLandscape => "laser_landscape",
            WaveShader::NeonWavesGreen => "neon_waves_green",
            WaveShader::SignalFirstWave => "signal_first_wave",
            WaveShader::WaveDance => "wave_dance",
            WaveShader::LavaSineAndCosineWaves => "lava_sine_and_cosine_waves",
            WaveShader::Maxwell145 => "maxwell_145",
            WaveShader::SomeSinusWaves => "some_sinus_waves",
            WaveShader::Visu737 => "visu_737",
            WaveShader::Waves01 => "waves01",
            WaveShader::FpsTest => "fps_test",
        }
    }

    /// Разбор имени без учёта регистра, пробелов и дефисов: `5-100`,
    /// `chilly waves 2` и `CHILLY_WAVES_2` находят один вариант.
    pub fn from_name(name: &str) -> Option<WaveShader> {
        let normalized: String = name
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '-'], "_");
        WaveShader::ALL
            .into_iter()
            .find(|shader| shader.name() == normalized)
    }
}

/// Параметры процедурного фонового шейдера.
///
/// Поверхность рисует WGSL-шейдер в `gpui_wgpu`: текстура не загружается и
/// CPU-растеризации нет. Время берётся из часов рендерера, поэтому волны
/// двигаются без подачи новых пикселей через JS.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaveBackground {
    /// Вариант шейдера. Портированные shadertoy-фоны игнорируют палитру
    /// ниже и рисуют свои константные цвета.
    pub shader: WaveShader,
    /// Цвет базового градиента у верхней кромки поверхности.
    pub base_top: Hsla,
    /// Цвет базового градиента у нижней кромки поверхности.
    pub base_bottom: Hsla,
    /// Цвет волновых лент и их гребней.
    pub crest: Hsla,
    /// Цвет свечения у гребней и центрального bloom.
    pub glow: Hsla,
    /// Сдвиг фазы, чтобы разные окна не выглядели одинаково.
    pub seed: f32,
    /// Множитель непрозрачности всех волн.
    pub intensity: f32,
    /// `true` замораживает фазу волн: рендерер не продвигает свои часы.
    /// Так фон замирает без прыжка при потере фокуса, reduce-motion и
    /// программном растеризаторе.
    pub paused: bool,
}

#[derive(Clone)]
#[allow(missing_docs)]
pub struct PaintSurface {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    #[cfg(target_os = "macos")]
    pub image_buffer: core_video::pixel_buffer::CVPixelBuffer,
    /// Type-erased GPU texture (`Arc<wgpu::Texture>`). Ported from gpui-ce
    /// ([#39](https://github.com/gpui-ce/gpui-ce/commit/6d043b22e477)).
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub texture: std::sync::Arc<dyn std::any::Any + Send + Sync>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub texture_size: Size<crate::DevicePixels>,
    /// Если поле заполнено, рендерер рисует этот процедурный шейдер вместо
    /// выборки из `texture`; `texture` тогда остаётся пустой заглушкой.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub wave: Option<WaveBackground>,
}

impl std::fmt::Debug for PaintSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("PaintSurface");
        debug
            .field("order", &self.order)
            .field("bounds", &self.bounds)
            .field("content_mask", &self.content_mask);
        #[cfg(target_os = "macos")]
        debug.field("image_buffer", &self.image_buffer);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        debug
            .field("texture_size", &self.texture_size)
            .field("wave", &self.wave);
        debug.finish_non_exhaustive()
    }
}

impl From<PaintSurface> for Primitive {
    fn from(surface: PaintSurface) -> Self {
        Primitive::Surface(surface)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[expect(missing_docs)]
pub struct PathId(pub usize);

/// A line made up of a series of vertices and control points.
#[derive(Clone, Debug)]
#[expect(missing_docs)]
pub struct Path<P: Clone + Debug + Default + PartialEq> {
    pub id: PathId,
    pub order: DrawOrder,
    pub bounds: Bounds<P>,
    pub content_mask: ContentMask<P>,
    pub vertices: Vec<PathVertex<P>>,
    pub color: Background,
    start: Point<P>,
    current: Point<P>,
    contour_count: usize,
}

impl Path<Pixels> {
    /// Create a new path with the given starting point.
    pub fn new(start: Point<Pixels>) -> Self {
        Self {
            id: PathId(0),
            order: DrawOrder::default(),
            vertices: Vec::new(),
            start,
            current: start,
            bounds: Bounds {
                origin: start,
                size: Default::default(),
            },
            content_mask: Default::default(),
            color: Default::default(),
            contour_count: 0,
        }
    }

    /// Scale this path by the given factor.
    pub fn scale(&self, factor: f32) -> Path<ScaledPixels> {
        Path {
            id: self.id,
            order: self.order,
            bounds: self.bounds.scale(factor),
            content_mask: self.content_mask.scale(factor),
            vertices: self
                .vertices
                .iter()
                .map(|vertex| vertex.scale(factor))
                .collect(),
            start: self.start.map(|start| start.scale(factor)),
            current: self.current.scale(factor),
            contour_count: self.contour_count,
            color: self.color,
        }
    }

    /// Move the start, current point to the given point.
    pub fn move_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        self.start = to;
        self.current = to;
    }

    /// Draw a straight line from the current point to the given point.
    pub fn line_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }
        self.current = to;
    }

    /// Draw a curve from the current point to the given point, using the given control point.
    pub fn curve_to(&mut self, to: Point<Pixels>, ctrl: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }

        self.push_triangle(
            (self.current, ctrl, to),
            (point(0., 0.), point(0.5, 0.), point(1., 1.)),
        );
        self.current = to;
    }

    /// Push a triangle to the Path.
    pub fn push_triangle(
        &mut self,
        xy: (Point<Pixels>, Point<Pixels>, Point<Pixels>),
        st: (Point<f32>, Point<f32>, Point<f32>),
    ) {
        self.bounds = self
            .bounds
            .union(&Bounds {
                origin: xy.0,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.1,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.2,
                size: Default::default(),
            });

        self.vertices.push(PathVertex {
            xy_position: xy.0,
            st_position: st.0,
            content_mask: Default::default(),
        });
        self.vertices.push(PathVertex {
            xy_position: xy.1,
            st_position: st.1,
            content_mask: Default::default(),
        });
        self.vertices.push(PathVertex {
            xy_position: xy.2,
            st_position: st.2,
            content_mask: Default::default(),
        });
    }
}

impl<T> Path<T>
where
    T: Clone + Debug + Default + PartialEq + PartialOrd + Add<T, Output = T> + Sub<Output = T>,
{
    #[allow(unused)]
    #[expect(missing_docs)]
    pub fn clipped_bounds(&self) -> Bounds<T> {
        self.bounds.intersect(&self.content_mask.bounds)
    }
}

impl Path<ScaledPixels> {
    fn transform(&mut self, transform: TransformationMatrix) {
        self.bounds = transform_bounds(self.bounds, transform);
        self.start = transform.apply_scaled(self.start);
        self.current = transform.apply_scaled(self.current);

        for vertex in &mut self.vertices {
            vertex.xy_position = transform.apply_scaled(vertex.xy_position);
        }
    }
}

impl From<Path<ScaledPixels>> for Primitive {
    fn from(path: Path<ScaledPixels>) -> Self {
        Primitive::Path(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AtlasTextureKind, DevicePixels, TileId, size};

    #[test]
    fn transformed_monochrome_sprite_is_culled_by_visual_bounds() {
        let transform =
            TransformationMatrix::unit().translate(point(ScaledPixels(100.), ScaledPixels(0.)));

        let mut sprite = test_sprite();
        sprite.content_mask = ContentMask {
            bounds: Bounds::new(
                point(ScaledPixels(100.), ScaledPixels(0.)),
                size(ScaledPixels(10.), ScaledPixels(10.)),
            ),
        };

        let mut scene = Scene::default();
        scene.insert_transformed_primitive(sprite, transform, false);

        assert_eq!(scene.monochrome_sprites.len(), 1);

        let Some(sprite) = scene.monochrome_sprites.first() else {
            panic!("scene should emit one transformed monochrome sprite");
        };

        assert_eq!(sprite.bounds, test_sprite().bounds);
        assert_eq!(sprite.transformation, transform);
    }

    #[test]
    fn transformed_subpixel_sprite_is_culled_by_visual_bounds() {
        let transform =
            TransformationMatrix::unit().translate(point(ScaledPixels(0.), ScaledPixels(100.)));

        let mut sprite = test_subpixel_sprite();
        sprite.content_mask = ContentMask {
            bounds: Bounds::new(
                point(ScaledPixels(0.), ScaledPixels(100.)),
                size(ScaledPixels(10.), ScaledPixels(10.)),
            ),
        };

        let mut scene = Scene::default();
        scene.insert_transformed_primitive(sprite, transform, false);

        assert_eq!(scene.subpixel_sprites.len(), 1);

        let Some(sprite) = scene.subpixel_sprites.first() else {
            panic!("scene should emit one transformed subpixel sprite");
        };

        assert_eq!(sprite.bounds, test_subpixel_sprite().bounds);
        assert_eq!(sprite.transformation, transform);
    }

    #[test]
    fn sort_with_pulses_remaps_indices_stably() {
        let mut items = vec![(2u32, 'a'), (1, 'b'), (2, 'c'), (1, 'd')];
        let mut pulses = vec![0usize, 2];
        sort_with_pulses(&mut items, &mut pulses, |item| item.0);

        assert_eq!(
            items,
            vec![(1, 'b'), (1, 'd'), (2, 'a'), (2, 'c')],
            "равные order сохраняют исходный порядок"
        );
        assert_eq!(pulses, vec![2, 3], "индексы пересчитаны после сортировки");
    }

    fn test_quad() -> Quad {
        Quad {
            order: 0,
            border_style: BorderStyle::default(),
            bounds: Bounds::new(
                point(ScaledPixels(1.), ScaledPixels(2.)),
                size(ScaledPixels(3.), ScaledPixels(4.)),
            ),
            content_mask: ContentMask {
                bounds: Bounds::new(
                    point(ScaledPixels(0.), ScaledPixels(0.)),
                    size(ScaledPixels(100.), ScaledPixels(100.)),
                ),
            },
            background: Background::default(),
            border_color: Hsla::default(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        }
    }

    #[test]
    fn uniform_transform_scales_image_corner_radii() {
        let sprite = test_sprite();
        let image = PolychromeSprite {
            order: 0,
            nearest_neighbor: false.into(),
            grayscale: false.into(),
            opacity: 1.,
            bounds: sprite.bounds,
            content_mask: sprite.content_mask,
            corner_radii: Corners::all(ScaledPixels(2.)),
            tile: sprite.tile,
        };
        let Primitive::PolychromeSprite(image) = Primitive::from(image).transform(scale_by(2., 2.))
        else {
            panic!("an image must stay an image");
        };
        assert_eq!(
            image.bounds.size,
            size(ScaledPixels(20.), ScaledPixels(20.))
        );
        assert_eq!(image.corner_radii.top_left, ScaledPixels(4.));
    }

    #[test]
    fn a_uniform_transform_scales_the_quad_decorations_with_its_bounds() {
        let Primitive::Quad(scaled) = decorated_quad().transform(scale_by(2., 2.)) else {
            panic!("a quad must stay a quad");
        };

        assert_eq!(scaled.bounds.size, size(ScaledPixels(6.), ScaledPixels(8.)));
        assert_eq!(scaled.corner_radii.top_left, ScaledPixels(8.));
        assert_eq!(scaled.border_widths.top, ScaledPixels(2.));
    }

    /// A rounded, bordered box cannot become an ellipse, so an anisotropic
    /// scale leaves the decorations at their authored size.
    #[test]
    fn an_anisotropic_transform_leaves_the_quad_decorations_alone() {
        let Primitive::Quad(scaled) = decorated_quad().transform(scale_by(2., 1.)) else {
            panic!("a quad must stay a quad");
        };

        assert_eq!(scaled.bounds.size, size(ScaledPixels(6.), ScaledPixels(4.)));
        assert_eq!(scaled.corner_radii.top_left, ScaledPixels(4.));
        assert_eq!(scaled.border_widths.top, ScaledPixels(1.));
    }

    #[test]
    fn a_uniform_transform_scales_the_shadow_geometry() {
        let Primitive::Shadow(scaled) = test_shadow().transform(scale_by(2., 2.)) else {
            panic!("a shadow must stay a shadow");
        };

        assert_eq!(scaled.blur_radius, ScaledPixels(16.));
        assert_eq!(scaled.corner_radii.top_left, ScaledPixels(6.));
        assert_eq!(scaled.element_corner_radii.bottom_right, ScaledPixels(6.));
    }

    fn scale_by(x: f32, y: f32) -> TransformationMatrix {
        TransformationMatrix::unit().scale(size(x, y))
    }

    fn decorated_quad() -> Primitive {
        let mut quad = test_quad();
        let corners = Corners {
            top_left: ScaledPixels(4.),
            top_right: ScaledPixels(4.),
            bottom_right: ScaledPixels(4.),
            bottom_left: ScaledPixels(4.),
        };
        quad.corner_radii = corners;
        quad.border_widths = Edges {
            top: ScaledPixels(1.),
            right: ScaledPixels(1.),
            bottom: ScaledPixels(1.),
            left: ScaledPixels(1.),
        };
        Primitive::Quad(quad)
    }

    fn test_shadow() -> Primitive {
        let bounds = Bounds::new(
            point(ScaledPixels(1.), ScaledPixels(2.)),
            size(ScaledPixels(3.), ScaledPixels(4.)),
        );
        let corners = Corners {
            top_left: ScaledPixels(3.),
            top_right: ScaledPixels(3.),
            bottom_right: ScaledPixels(3.),
            bottom_left: ScaledPixels(3.),
        };
        Primitive::Shadow(Shadow {
            order: 0,
            blur_radius: ScaledPixels(8.),
            bounds,
            corner_radii: corners,
            content_mask: ContentMask { bounds },
            color: Hsla::default(),
            element_bounds: bounds,
            element_corner_radii: corners,
            inset: 0,
            pad: 0,
        })
    }

    fn test_sprite() -> MonochromeSprite {
        MonochromeSprite {
            order: 0,
            pad: 0,
            bounds: Bounds::new(
                point(ScaledPixels(0.), ScaledPixels(0.)),
                size(ScaledPixels(10.), ScaledPixels(10.)),
            ),
            content_mask: ContentMask {
                bounds: Bounds::new(
                    point(ScaledPixels(0.), ScaledPixels(0.)),
                    size(ScaledPixels(100.), ScaledPixels(100.)),
                ),
            },
            color: Hsla::default(),
            tile: AtlasTile {
                texture_id: AtlasTextureId {
                    index: 0,
                    kind: AtlasTextureKind::Monochrome,
                },
                tile_id: TileId(0),
                padding: 0,
                bounds: Bounds::new(
                    point(DevicePixels(0), DevicePixels(0)),
                    size(DevicePixels(10), DevicePixels(10)),
                ),
            },
            transformation: TransformationMatrix::unit(),
        }
    }

    fn test_subpixel_sprite() -> SubpixelSprite {
        let sprite = test_sprite();

        SubpixelSprite {
            order: sprite.order,
            pad: sprite.pad,
            bounds: sprite.bounds,
            content_mask: sprite.content_mask,
            color: sprite.color,
            tile: sprite.tile,
            transformation: sprite.transformation,
        }
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PathVertex<P: Clone + Debug + Default + PartialEq> {
    pub xy_position: Point<P>,
    pub st_position: Point<f32>,
    pub content_mask: ContentMask<P>,
}

#[expect(missing_docs)]
impl PathVertex<Pixels> {
    pub fn scale(&self, factor: f32) -> PathVertex<ScaledPixels> {
        PathVertex {
            xy_position: self.xy_position.scale(factor),
            st_position: self.st_position,
            content_mask: self.content_mask.scale(factor),
        }
    }
}
