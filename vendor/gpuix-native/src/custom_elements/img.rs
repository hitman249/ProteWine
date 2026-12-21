/// Image custom elements for raster images and tintable SVG icons.
///
/// This provides a native `<img>` for GPUIX React apps while keeping the same
/// custom-element prop pipeline (`setCustomProp`/`custom_props`).
///
/// HTTP(S) `src` is a GPUI URI resource. GPUI fetches it through the app
/// `HttpClient` on a background task and paints once decode finishes. A
/// definite `width` and `height` keep the layout box stable during that load.
use std::hash::{Hash, Hasher};

use super::{CustomElement, CustomElementFactory, CustomRenderContext};
use base64::Engine as _;

pub struct ImgFactory;

pub struct SvgFactory;

impl CustomElementFactory for SvgFactory {
    fn element_type(&self) -> &str {
        "svg"
    }

    fn create(&self, _id: u64) -> Box<dyn CustomElement> {
        Box::new(SvgElement::default())
    }
}

impl CustomElementFactory for ImgFactory {
    fn element_type(&self) -> &str {
        "img"
    }

    fn create(&self, _id: u64) -> Box<dyn CustomElement> {
        Box::new(ImgElement::default())
    }
}

#[derive(Debug, Clone)]
enum ImgObjectFit {
    Fill,
    Contain,
    Cover,
    ScaleDown,
    None,
}

impl Default for ImgObjectFit {
    fn default() -> Self {
        Self::Contain
    }
}

impl ImgObjectFit {
    fn from_str(value: &str) -> Self {
        match value {
            "fill" => Self::Fill,
            "cover" => Self::Cover,
            "scaleDown" => Self::ScaleDown,
            "none" => Self::None,
            _ => Self::Contain,
        }
    }

    fn as_gpui(&self) -> gpui::ObjectFit {
        match self {
            Self::Fill => gpui::ObjectFit::Fill,
            Self::Contain => gpui::ObjectFit::Contain,
            Self::Cover => gpui::ObjectFit::Cover,
            Self::ScaleDown => gpui::ObjectFit::ScaleDown,
            Self::None => gpui::ObjectFit::None,
        }
    }
}

#[derive(Debug, Clone, Default)]
enum ImgSource {
    #[default]
    Empty,
    Path(std::path::PathBuf),
    Uri(gpui::SharedUri),
    Data(std::sync::Arc<gpui::Image>),
    Render(std::sync::Arc<gpui::RenderImage>),
    Invalid,
}

#[derive(Debug, Clone, Default)]
pub struct ImgElement {
    source: ImgSource,
    object_fit: ImgObjectFit,
    alt: String,
    dropped: Option<std::sync::Arc<gpui::RenderImage>>,
    /// Радиус пульсирующего ореола вокруг рамки картинки (как
    /// `box-shadow: 0 0 10px rgba(255,255,255,a)` в эталонной галерее).
    /// GPUI трактует значение как сигму — сюда приходит уже половина CSS
    /// blur radius.
    glow_radius: f32,
    /// Альфа единственного слоя ореола (0..1). Эталонный keyframes меняет
    /// только её: 0.1 → 1 → 0.1.
    glow_alpha: f32,
    /// Домножать альфу ореола нативным pulse-фактором GPU-рендерера вместо
    /// 32-мс обновлений Svelte (пульсация без пересборки дерева).
    glow_pulse: bool,
}

impl ImgElement {
    fn load_src(&mut self, src: &str) {
        let src = src.trim();
        self.source = if src.is_empty() {
            ImgSource::Empty
        } else if src.starts_with("data:") {
            // TODO: Replace JSON data URLs with binary mutations to keep base64 decoding off paint.
            decode_image_data_url(src)
                .map(|(format, bytes)| {
                    ImgSource::Data(std::sync::Arc::new(gpui::Image::from_bytes(format, bytes)))
                })
                .unwrap_or(ImgSource::Invalid)
        } else if let Some(uri) = http_image_uri(src) {
            ImgSource::Uri(uri)
        } else {
            ImgSource::Path(src.into())
        };
    }
}

fn http_image_uri(src: &str) -> Option<gpui::SharedUri> {
    let scheme_end = src.find("://")?;
    let scheme = &src[..scheme_end];
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    (src.len() > scheme_end + 3).then(|| gpui::SharedUri::from(src.to_string()))
}


#[cfg(test)]
mod tests {
    use super::http_image_uri;

    #[test]
    fn only_http_urls_become_uri_sources() {
        assert!(http_image_uri("https://example.test/a.png").is_some());
        assert!(http_image_uri("HTTP://localhost:9/a.png").is_some());
        assert!(http_image_uri("HTTPS://example.test/a.png").is_some());
        assert!(http_image_uri("/tmp/a.png").is_none());
        assert!(http_image_uri("data:image/png;base64,xx").is_none());
        assert!(http_image_uri("file:///tmp/a.png").is_none());
        assert!(http_image_uri("https://").is_none());
        assert!(http_image_uri("http://").is_none());
    }
}

fn img_fallback(ctx: &CustomRenderContext, alt: &str, message: &str) -> gpui::AnyElement {
    use gpui::prelude::*;

    let mut fallback = super::custom_surface(
        gpui::div()
            .id(gpui::SharedString::from(format!("__gpuix_img_{}", ctx.id)))
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x1f2230ff))
            .border(gpui::px(1.0))
            .border_color(gpui::rgba(0x5d6481ff))
            .text_color(gpui::rgba(0xa4accdff)),
        ctx,
    );
    fallback =
        crate::accessibility::apply_accessibility(fallback, ctx.props, Some(gpui::Role::Image));
    fallback = crate::accessibility::apply_image_label(fallback, ctx.props, alt);
    fallback
        .child(ctx.chrome_text(message.to_string(), None))
        .into_any_element()
}

impl CustomElement for ImgElement {
    fn render(
        &mut self,
        ctx: CustomRenderContext,
        window: &mut gpui::Window,
        _cx: &mut gpui::Context<crate::renderer::GpuixView>,
    ) -> gpui::AnyElement {
        use gpui::prelude::*;

        if let Some(image) = self.dropped.take() {
            window.drop_image(image).ok();
        }

        let el = match &self.source {
            ImgSource::Path(path) => gpui::img(path.clone()),
            ImgSource::Uri(uri) => gpui::img(uri.clone()),
            ImgSource::Data(image) => gpui::img(image.clone()),
            ImgSource::Render(image) => gpui::img(image.clone()),
            ImgSource::Empty => return img_fallback(&ctx, &self.alt, "img: no src"),
            ImgSource::Invalid => return img_fallback(&ctx, &self.alt, "img: load failed"),
        };
        // The id is what makes gpui's `ImgState` persist. Without it `Img` has no
        // `GlobalElementId`, so the animated-GIF frame index and the delayed
        // loading state are rebuilt from scratch on every frame and an animation
        // never advances past frame zero.
        let mut el = el
            .object_fit(self.object_fit.as_gpui())
            .with_fallback(|| {
                gpui::div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::rgba(0x1f2230ff))
                    .border(gpui::px(1.0))
                    .border_color(gpui::rgba(0x5d6481ff))
                    .text_color(gpui::rgba(0xa4accdff))
                    .child("img: load failed")
                    .into_any_element()
            })
            .id(gpui::SharedString::from(format!("__gpuix_img_{}", ctx.id)));

        if let Some(style) = ctx.style {
            el = crate::renderer::apply_interactive_styles(el, style);
            // GPUI fills `aspect_ratio` from the bitmap once it loads. That
            // overrides a definite height and jumps the box. A CSS `<img>` with
            // both width and height keeps that box; `objectFit` paints inside it.
            if let (
                Some(crate::style::DimensionValue::Pixels(width)),
                Some(crate::style::DimensionValue::Pixels(height)),
            ) = (style.width.as_ref(), style.height.as_ref())
            {
                if *width > 0.0 && *height > 0.0 {
                    el = el.aspect_ratio((*width as f32) / (*height as f32));
                }
            }
        }

        // Эталонная галерея пульсирует `box-shadow` вокруг `<img>`. GPUI
        // `box-shadow` рисует прямоугольник по границам элемента — для
        // постера это ровно то, что нужно (в отличие от SVG-иконки, где
        // нужен силуэт). Цвет фиксированно белый: в эталоне он не меняется,
        // пульсирует только альфа. Слой один, как и в CSS.
        if self.glow_alpha > 0.001 && self.glow_radius > 0.0 {
            let color: gpui::Hsla = gpui::rgba(0xffffffff)
                .opacity(self.glow_alpha.clamp(0.0, 1.0))
                .into();
            let mut shadow = gpui::BoxShadow::new(gpui::px(0.0), gpui::px(0.0), color)
                .blur_radius(gpui::px(self.glow_radius))
                .spread_radius(gpui::px(0.0));
            if self.glow_pulse {
                shadow = shadow.pulse();
            }
            el = el.shadow(vec![shadow]);
        }

        let mut el =
            crate::accessibility::apply_accessibility(el, ctx.props, Some(gpui::Role::Image));
        el = crate::accessibility::apply_image_label(el, ctx.props, &self.alt);
        let el = super::wire_standard_events(el, &ctx);
        crate::host_paint::track_own_bounds(el, ctx.id).into_any_element()
    }

    fn set_prop(&mut self, key: &str, value: serde_json::Value) {
        match key {
            "src" => {
                if value.is_null() && matches!(self.source, ImgSource::Render(_)) {
                    return;
                }
                if let ImgSource::Render(image) = &self.source {
                    self.dropped = Some(image.clone());
                }
                self.load_src(value.as_str().unwrap_or(""));
            }
            "objectFit" => {
                self.object_fit = value
                    .as_str()
                    .map(ImgObjectFit::from_str)
                    .unwrap_or_default()
            }
            "alt" => self.alt = value.as_str().unwrap_or_default().to_string(),
            "glowradius" | "glowRadius" => {
                self.glow_radius = prop_number(&value).unwrap_or(0.0).clamp(0.0, 128.0);
            }
            "glowalpha" | "glowAlpha" => {
                self.glow_alpha = prop_number(&value).unwrap_or(0.0).clamp(0.0, 1.0);
            }
            "glowpulse" | "glowPulse" => {
                self.glow_pulse = prop_bool(&value);
            }
            _ => {}
        }
    }

    fn supported_props(&self) -> &'static [&'static str] {
        &[
            "src",
            "objectFit",
            "alt",
            "glowRadius",
            "glowAlpha",
            "glowPulse",
        ]
    }

    fn supported_events(&self) -> &'static [&'static str] {
        &["click", "mouseEnter", "mouseLeave", "fileDrop"]
    }

    fn destroy(&mut self) {}

    fn take_dropped_images(&mut self) -> Vec<std::sync::Arc<gpui::RenderImage>> {
        let mut images = Vec::new();

        if let Some(image) = self.dropped.take() {
            images.push(image);
        }

        if let ImgSource::Render(image) = &self.source {
            images.push(image.clone());
        }

        images
    }

    fn replace_live_image(
        &mut self,
        image: std::sync::Arc<gpui::RenderImage>,
    ) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let previous = match &self.source {
            ImgSource::Render(previous) => Some(previous.clone()),
            _ => None,
        };
        self.source = ImgSource::Render(image);
        previous
    }
}

/// Byte order of a packed `setImagePixels` buffer. Alpha is straight in both.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba,
    /// GPUI's own `RenderImage` order, so the upload skips the swizzle pass.
    Bgra,
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
impl PixelFormat {
    pub fn parse(format: Option<&str>) -> std::result::Result<Self, String> {
        match format {
            None | Some("rgba") => Ok(Self::Rgba),
            Some("bgra") => Ok(Self::Bgra),
            Some(other) => Err(format!(
                "Unknown pixel format {other:?}, expected \"rgba\" or \"bgra\""
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Rgba => "RGBA",
            Self::Bgra => "BGRA",
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn render_image_from_pixels(
    width: u32,
    height: u32,
    mut bytes: Vec<u8>,
    format: PixelFormat,
) -> std::result::Result<std::sync::Arc<gpui::RenderImage>, String> {
    let name = format.name();
    let expected = (width as u64)
        .checked_mul(height as u64)
        .and_then(|pixels| pixels.checked_mul(4))
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or_else(|| format!("{name} pixel buffer {width}x{height} is too large"))?;
    if bytes.len() != expected {
        return Err(format!(
            "{name} pixel buffer length {} does not match {width}x{height} ({expected} bytes)",
            bytes.len()
        ));
    }
    if format == PixelFormat::Rgba {
        for pixel in bytes.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
    }
    gpui::RenderImage::from_bgra(width, height, bytes)
        .map(std::sync::Arc::new)
        .ok_or_else(|| format!("{name} pixel buffer is not a valid image"))
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn render_image_from_encoded(
    bytes: Vec<u8>,
    svg_renderer: gpui::SvgRenderer,
) -> std::result::Result<std::sync::Arc<gpui::RenderImage>, String> {
    let format = sniff_image_format(&bytes)
        .ok_or_else(|| "unrecognized image format".to_string())?;
    gpui::Image::from_bytes(format, bytes)
        .to_image_data(svg_renderer)
        .map_err(|error| error.to_string())
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn sniff_image_format(bytes: &[u8]) -> Option<gpui::ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some(gpui::ImageFormat::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        Some(gpui::ImageFormat::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(gpui::ImageFormat::Gif)
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(gpui::ImageFormat::Webp)
    } else if bytes.starts_with(b"BM") {
        Some(gpui::ImageFormat::Bmp)
    } else if bytes.starts_with(&[0x49, 0x49, 0x2A, 0x00])
        || bytes.starts_with(&[0x4D, 0x4D, 0x00, 0x2A])
    {
        Some(gpui::ImageFormat::Tiff)
    } else if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        Some(gpui::ImageFormat::Ico)
    } else if bytes.starts_with(b"P1")
        || bytes.starts_with(b"P2")
        || bytes.starts_with(b"P3")
        || bytes.starts_with(b"P4")
        || bytes.starts_with(b"P5")
        || bytes.starts_with(b"P6")
    {
        Some(gpui::ImageFormat::Pnm)
    } else if looks_like_svg(bytes) {
        Some(gpui::ImageFormat::Svg)
    } else {
        None
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn looks_like_svg(bytes: &[u8]) -> bool {
    let start = std::str::from_utf8(bytes)
        .ok()
        .map(|text| text.trim_start())
        .unwrap_or("");
    start.starts_with("<svg") || start.starts_with("<?xml")
}

/// Параметры размытой копии SVG — аналог CSS `drop-shadow(color dx dy blur)`.
///
/// GPUI не умеет ни `filter`, ни тень по силуэту: `box-shadow` рисует
/// прямоугольник за прозрачной иконкой. Поэтому и свечение, и тёмная тень —
/// растеризованная копия SVG, размытая по Гауссу и положенная под иконкой.
/// Альфа копии — альфа силуэта, поэтому тень повторяет форму штрихов, а не
/// увеличивает геометрию иконки, как наложенные масштабированные копии.
#[derive(Debug, Clone, Default)]
struct BlurParams {
    /// Радиус размытия в логических пикселях, как CSS `blur radius`.
    radius: f32,
    /// Альфа одной копии тени (0..1). Несколько копий складываются, как
    /// несколько функций `drop-shadow(...)`.
    alpha: f32,
    /// Число наложенных копий тени.
    layers: u8,
    /// Смещение копии, как `offset-x` и `offset-y` в `drop-shadow`.
    offset_x: f32,
    offset_y: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BlurKey {
    /// Размеры, которыми копия рисуется: они могут быть дробными.
    width: u32,
    height: u32,
    /// Размеры, в которых копия растеризована: квантованы, чтобы анимация
    /// масштаба иконки не пересобирала изображение каждый кадр.
    quant_width: u32,
    quant_height: u32,
    pad: u32,
    tint: [u8; 4],
    /// Профиль размытия входит в ключ: тень и ореол считаются с разными
    /// множителями sigma, и кеш не должен переиспользовать чужую копию.
    sigma_bits: u32,
    /// `f32::to_bits`, потому что `Eq` через биты сохраняет равенство ключа.
    offset_x_bits: u32,
    offset_y_bits: u32,
}

struct BlurCache {
    /// Хеш исходной SVG: разобранное дерево переиспользуется между размерами.
    source_hash: u64,
    parsed: std::sync::Arc<gpui::ParsedSvg>,
    key: BlurKey,
    image: std::sync::Arc<gpui::RenderImage>,
}

#[derive(Default)]
pub struct SvgElement {
    src: String,
    bytes: Option<std::sync::Arc<[u8]>>,
    source: String,
    glow: BlurParams,
    shadow: BlurParams,
    /// Нативная пульсация слоёв свечения (фокус меню).
    glow_pulse: bool,
    glow_cache: Option<BlurCache>,
    shadow_cache: Option<BlurCache>,
    /// Размытые копии, ждущие `window.drop_image` (нет окна в `set_prop`).
    dropped_images: Vec<std::sync::Arc<gpui::RenderImage>>,
}

impl std::fmt::Debug for SvgElement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SvgElement")
            .field("src", &self.src)
            .field("source_len", &self.source.len())
            .field("glow", &self.glow)
            .field("shadow", &self.shadow)
            .field("glow_pulse", &self.glow_pulse)
            .field("glow_cached", &self.glow_cache.is_some())
            .field("shadow_cached", &self.shadow_cache.is_some())
            .finish()
    }
}

impl SvgElement {
    fn load_src(&mut self, src: String) {
        self.bytes = svg_bytes(&src).map(std::sync::Arc::from);
        self.src = src;
        self.forget_images();
    }

    /// Размытые копии относятся к старому SVG: их тайлы освобождаются в
    /// следующем render, где есть окно.
    fn forget_images(&mut self) {
        if let Some(cache) = self.glow_cache.take() {
            self.dropped_images.push(cache.image);
        }

        if let Some(cache) = self.shadow_cache.take() {
            self.dropped_images.push(cache.image);
        }
    }

    fn render_plain(&self, bytes: &[u8], tint: gpui::Rgba, ctx: &CustomRenderContext) -> gpui::AnyElement {
        use gpui::prelude::*;

        let element_id = gpui::SharedString::from(format!("__gpuix_svg_{}", ctx.id));
        let mut icon = gpui::svg()
            .data(bytes)
            .flex_none()
            .text_color(tint)
            .id(element_id);
        if let Some(style) = ctx.style {
            icon = crate::renderer::apply_interactive_styles(icon, style);
        }
        icon = crate::accessibility::apply_accessibility(icon, ctx.props, None);
        let icon = super::wire_standard_events(icon, ctx);
        crate::host_paint::track_own_bounds(icon, ctx.id).into_any_element()
    }

    /// Собирает размытые копии силуэта: сначала тёмная тень (если включена),
    /// затем свечение, затем сама иконка. Обе копии могут жить одновременно —
    /// так `transition: filter 0.6s` в эталоне переводит тень в ореол.
    fn render_blurred(
        &mut self,
        bytes: &[u8],
        tint: gpui::Rgba,
        ctx: &CustomRenderContext,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<crate::renderer::GpuixView>,
    ) -> Option<gpui::AnyElement> {
        use gpui::prelude::*;

        let Some((width, height)) = svg_pixel_size(ctx.style) else {
            return None;
        };
        let width_px = width.round().clamp(1.0, 4096.0) as u32;
        let height_px = height.round().clamp(1.0, 4096.0) as u32;
        let element_id = gpui::SharedString::from(format!("__gpuix_svg_{}", ctx.id));
        let mut wrapper = gpui::div()
            .id(gpui::ElementId::Name(element_id))
            .relative()
            .flex_none();
        if let Some(style) = ctx.style {
            wrapper = crate::renderer::apply_interactive_styles(wrapper, style);
        }

        // Тень рисуется первой: она должна быть под свечением и под иконкой.
        if self.shadow.alpha > 0.001 && self.shadow.radius > 0.0 && self.shadow.layers > 0 {
            let black: gpui::Rgba = gpui::rgb(0x000000).into();
            let sigma_scale = tuning_scale("PROTEWINE_SHADOW_SIGMA", SHADOW_SIGMA_SCALE);
            if let Some((image, pad)) = blurred_image(&mut self.shadow_cache, bytes, black, &self.shadow, sigma_scale, width_px, height_px, window, cx) {
                wrapper = blur_layers(wrapper, image, width_px, height_px, pad, &self.shadow, shadow_opacity(&self.shadow), false);
            }
        }

        if self.glow.alpha > 0.001 && self.glow.radius > 0.0 && self.glow.layers > 0 {
            let sigma_scale = tuning_scale("PROTEWINE_GLOW_SIGMA", GLOW_SIGMA_SCALE);
            if let Some((image, pad)) = blurred_image(&mut self.glow_cache, bytes, tint, &self.glow, sigma_scale, width_px, height_px, window, cx) {
                wrapper = blur_layers(wrapper, image, width_px, height_px, pad, &self.glow, glow_opacity(&self.glow), self.glow_pulse);
            }
        }

        wrapper = wrapper.child(
            gpui::svg()
                .data(bytes)
                .flex_none()
                .text_color(tint)
                .absolute()
                .left(gpui::px(0.0))
                .top(gpui::px(0.0))
                .w(gpui::px(width))
                .h(gpui::px(height)),
        );
        wrapper = crate::accessibility::apply_accessibility(wrapper, ctx.props, None);
        let wrapper = super::wire_standard_events(wrapper, ctx);
        Some(crate::host_paint::track_own_bounds(wrapper, ctx.id).into_any_element())
    }
}

fn shadow_opacity(params: &BlurParams) -> f32 {
    (params.alpha * tuning_scale("PROTEWINE_SHADOW_ALPHA", SHADOW_ALPHA_SCALE)).clamp(0.0, 1.0)
}

fn glow_opacity(params: &BlurParams) -> f32 {
    (params.alpha * tuning_scale("PROTEWINE_GLOW_ALPHA", GLOW_ALPHA_SCALE)).clamp(0.0, 1.0)
}

/// Накладывает `layers` копий размытого силуэта со смещением из `params`.
fn blur_layers<E: gpui::ParentElement>(
    mut wrapper: E,
    image: std::sync::Arc<gpui::RenderImage>,
    width_px: u32,
    height_px: u32,
    pad_px: f32,
    params: &BlurParams,
    opacity: f32,
    pulse: bool,
) -> E {
    use gpui::prelude::*;

    let layers = params.layers.clamp(1, 4);
    let left = params.offset_x - pad_px;
    let top = params.offset_y - pad_px;

    for _ in 0..layers {
        wrapper = wrapper.child(
            gpui::img(gpui::ImageSource::Render(image.clone()))
                .object_fit(gpui::ObjectFit::Fill)
                .absolute()
                .left(gpui::px(left))
                .top(gpui::px(top))
                .w(gpui::px(width_px as f32 + 2.0 * pad_px))
                .h(gpui::px(height_px as f32 + 2.0 * pad_px))
                .opacity(opacity)
                .pulse_opacity(pulse),
        );
    }

    wrapper
}

/// Растеризует и размывает силуэт один раз на конечное множество ключей
/// (размер, цвет, смещение, радиус). Старые тайлы атласа освобождаются сразу.
fn blurred_image(
    cache: &mut Option<BlurCache>,
    bytes: &[u8],
    tint: gpui::Rgba,
    params: &BlurParams,
    sigma_scale: f32,
    width_px: u32,
    height_px: u32,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<crate::renderer::GpuixView>,
) -> Option<(std::sync::Arc<gpui::RenderImage>, f32)> {
    // CSS blur radius — это два стандартных отклонения гауссианы, но профиль
    // ореола после растеризации GPUI сверен по эталонному скриншоту и требует
    // множителя 1.75. Тень рисуется тем же ядром с CSS-множителем 0.5.
    let sigma = params.radius * sigma_scale;
    let pad = (sigma * 3.0).ceil().clamp(1.0, 128.0) as u32;
    let tint_bytes = rgba_bytes(tint);
    // Масштаб иконки меняется на каждом кадре анимации пункта; шаг 4 px
    // делает размеры ключа конечным множеством, а разобранная SVG остаётся
    // одна и та же.
    let quant_width = quantize_size(width_px);
    let quant_height = quantize_size(height_px);
    let key = BlurKey {
        width: width_px,
        height: height_px,
        quant_width,
        quant_height,
        pad,
        tint: tint_bytes,
        sigma_bits: sigma.to_bits(),
        offset_x_bits: params.offset_x.to_bits(),
        offset_y_bits: params.offset_y.to_bits(),
    };

    let source_hash = hash_bytes(bytes);
    let needs_rebuild = match cache.as_ref() {
        Some(cache) => {
            cache.source_hash != source_hash
                || cache.key.pad != key.pad
                || cache.key.tint != key.tint
                || cache.key.sigma_bits != key.sigma_bits
                || cache.key.quant_width != key.quant_width
                || cache.key.quant_height != key.quant_height
                || cache.key.offset_x_bits != key.offset_x_bits
                || cache.key.offset_y_bits != key.offset_y_bits
        }
        None => true,
    };

    let image = if needs_rebuild {
        let svg_renderer = cx.svg_renderer();
        let parsed = match cache.as_ref() {
            Some(cache) if cache.source_hash == source_hash => cache.parsed.clone(),
            _ => match svg_renderer.parse_svg(bytes) {
                Ok(parsed) => std::sync::Arc::new(parsed),
                Err(error) => {
                    log::warn!("[gpuix-native] svg blur skipped: {error}");
                    return None;
                }
            },
        };
        let image = match rasterize_glow(&parsed, quant_width, quant_height, pad, sigma, tint_bytes, svg_renderer) {
            Ok(image) => image,
            Err(error) => {
                log::warn!("[gpuix-native] svg blur skipped: {error}");
                return None;
            }
        };
        let previous = cache.replace(BlurCache { source_hash, parsed, key: key.clone(), image: image.clone() });
        // Старый размер/цвет/смещение больше не рисуется: освобождаем его
        // тайлы в атласе, иначе текстуры копятся при анимации масштаба.
        if let Some(previous) = previous {
            window.drop_image(previous.image).ok();
        }
        image
    } else {
        match cache.as_mut() {
            Some(cache) => {
                cache.key = key;
                cache.image.clone()
            }
            None => return None,
        }
    };

    Some((image, pad as f32))
}

/// Размер SVG из inline-стиля. Свечение требует определённых пикселей, чтобы
/// растеризовать копию без пересчёта процентов от ещё не разложенного родителя.
fn svg_pixel_size(style: Option<&crate::style::StyleDesc>) -> Option<(f32, f32)> {
    let style = style?;
    let width = dimension_pixels(style.width.as_ref())?;
    let height = dimension_pixels(style.height.as_ref())?;
    (width > 0.0 && height > 0.0).then_some((width, height))
}

fn dimension_pixels(value: Option<&crate::style::DimensionValue>) -> Option<f32> {
    match value {
        Some(crate::style::DimensionValue::Pixels(value)) => Some(*value as f32),
        _ => None,
    }
}

/// Округление размера растеризации вверх до шага 4 px: ореол в 1–2 px
/// разницы всё равно неразличим.
fn quantize_size(value: u32) -> u32 {
    value.div_ceil(4) * 4
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

fn rgba_bytes(tint: gpui::Rgba) -> [u8; 4] {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    [channel(tint.r), channel(tint.g), channel(tint.b), channel(tint.a)]
}

/// Поправки профиля ореола к CSS `drop-shadow`; сверены с эталонным
/// скриншотом: спад за кромкой совпадает с ним до 0.01–0.015 альфы на
/// первых 15 px. Переменные окружения нужны только для перепроверки профиля.
const GLOW_SIGMA_SCALE: f32 = 1.75;
const GLOW_ALPHA_SCALE: f32 = 1.25;
/// `drop-shadow(rgba(0,0,0,0.5) 3px 3px 3px)` эталона — CSS blur radius 3 px,
/// то есть sigma = radius / 2. Прежний профиль ореола (1.75 × radius) делал
/// тень в 3.5 раза шире и заметно темнее оригинала.
const SHADOW_SIGMA_SCALE: f32 = 0.5;
const SHADOW_ALPHA_SCALE: f32 = 1.0;

fn tuning_scale(name: &str, default: f32) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|text| text.trim().parse::<f32>().ok())
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .unwrap_or(default)
}

fn prop_number(value: &serde_json::Value) -> Option<f32> {
    value
        .as_f64()
        .map(|number| number as f32)
        .or_else(|| value.as_str().and_then(|text| text.trim().parse::<f32>().ok()))
}

/// Булевы пропы из JS приходят как bool или 0/1.
fn prop_bool(value: &serde_json::Value) -> bool {
    value
        .as_bool()
        .or_else(|| prop_number(value).map(|number| number != 0.0))
        .unwrap_or(false)
}

/// Гауссово ядро радиусом `pad`. `sigma` приходит уже с поправкой профиля
/// (`GLOW_SIGMA_SCALE`), а `pad = 3σ` покрывает хвост распределения до нуля.
fn gaussian_kernel(sigma: f32, pad: u32) -> Vec<f32> {
    let radius = pad as i32;
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let mut total = 0.0f32;
    for offset in -radius..=radius {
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

/// Растеризует SVG в пикселях и размывает его альфу. Цвет копии — цвет иконки,
/// поэтому свечение наследует `color` элемента; альфа умножается на альфу цвета.
fn rasterize_glow(
    parsed: &gpui::ParsedSvg,
    width: u32,
    height: u32,
    pad: u32,
    sigma: f32,
    tint: [u8; 4],
    svg_renderer: gpui::SvgRenderer,
) -> std::result::Result<std::sync::Arc<gpui::RenderImage>, String> {
    let icon = svg_renderer
        .render_parsed(parsed, gpui::SvgSize::ExactSize(gpui::size(
            gpui::DevicePixels::from(width),
            gpui::DevicePixels::from(height),
        )))
        .map_err(|error| error.to_string())?;
    let icon_bytes = icon.as_bytes(0).ok_or_else(|| "rasterized SVG has no frame".to_string())?;

    let canvas_width = width + 2 * pad;
    let canvas_height = height + 2 * pad;
    let mut alpha = vec![0.0f32; (canvas_width * canvas_height) as usize];
    for y in 0..height {
        for x in 0..width {
            let source_index = ((y * width + x) * 4 + 3) as usize;
            let alpha_value = icon_bytes[source_index] as f32;
            if alpha_value > 0.0 {
                let canvas_index = ((y + pad) * canvas_width + (x + pad)) as usize;
                alpha[canvas_index] = alpha_value;
            }
        }
    }

    let kernel = gaussian_kernel(sigma.max(0.5), pad);
    blur_alpha(&mut alpha, canvas_width as usize, canvas_height as usize, &kernel);

    let tint_alpha = tint[3] as f32 / 255.0;
    let mut pixels = Vec::with_capacity((canvas_width * canvas_height * 4) as usize);
    for value in alpha {
        let alpha_value = (value.clamp(0.0, 255.0) * tint_alpha).round() as u8;
        pixels.extend_from_slice(&[tint[2], tint[1], tint[0], alpha_value]);
    }
    gpui::RenderImage::from_bgra(canvas_width, canvas_height, pixels)
        .map(std::sync::Arc::new)
        .ok_or_else(|| "blurred SVG buffer is not a valid image".to_string())
}

fn svg_bytes(src: &str) -> Option<Vec<u8>> {
    if src.starts_with("data:") {
        let (format, bytes) = decode_image_data_url(src)?;
        return (format == gpui::ImageFormat::Svg).then_some(bytes);
    }
    #[cfg(target_family = "wasm")]
    return None;
    #[cfg(not(target_family = "wasm"))]
    std::fs::read(src).ok()
}

fn decode_image_data_url(src: &str) -> Option<(gpui::ImageFormat, Vec<u8>)> {
    let (metadata, data) = src.strip_prefix("data:")?.split_once(',')?;
    let mut parts = metadata.split(';');
    let mime_type = parts.next()?.to_ascii_lowercase();
    let format = gpui::ImageFormat::from_mime_type(&mime_type)?;
    let is_base64 = parts.any(|part| part.eq_ignore_ascii_case("base64"));
    let bytes = if is_base64 {
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()?
    } else {
        percent_decode(data)
    };
    Some((format, bytes))
}

fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(
                std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or(""),
                16,
            ) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    out
}

impl CustomElement for SvgElement {
    fn render(
        &mut self,
        ctx: CustomRenderContext,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<crate::renderer::GpuixView>,
    ) -> gpui::AnyElement {
        use gpui::prelude::*;

        // Старые размытые копии освобождаем здесь: `set_prop` окна не имеет.
        for image in std::mem::take(&mut self.dropped_images) {
            window.drop_image(image).ok();
        }

        // Копируем байты в Arc до `&mut self`: размытая копия кешируется
        // внутри элемента, а заимствование `self.source` это бы запретило.
        let bytes: Option<std::sync::Arc<[u8]>> = if self.source.trim().is_empty() {
            self.bytes.clone()
        } else {
            Some(std::sync::Arc::from(self.source.as_bytes()))
        };
        let Some(bytes) = bytes.as_deref() else {
            let element_id = gpui::SharedString::from(format!("__gpuix_svg_{}", ctx.id));
            let empty = super::custom_surface(gpui::div().id(element_id), &ctx);
            return empty.into_any_element();
        };

        let tint = ctx
            .style
            .and_then(|style| style.color.as_deref())
            .and_then(crate::color::parse_color_rgba)
            .unwrap_or_else(|| gpui::rgb(0xe2e2e2).into());

        let wants_shadow = self.shadow.alpha > 0.001 && self.shadow.layers > 0 && self.shadow.radius > 0.0;
        let wants_glow = self.glow.alpha > 0.001 && self.glow.layers > 0 && self.glow.radius > 0.0;
        if wants_shadow || wants_glow {
            if let Some(element) = self.render_blurred(bytes, tint, &ctx, window, cx) {
                return element;
            }
        }
        self.render_plain(bytes, tint, &ctx)
    }

    fn set_prop(&mut self, key: &str, value: serde_json::Value) {
        match key {
            "src" => self.load_src(value.as_str().unwrap_or_default().to_string()),
            "source" => {
                self.source = value.as_str().unwrap_or_default().to_string();
                self.forget_images();
            }
            "glowradius" | "glowRadius" => {
                self.glow.radius = prop_number(&value).unwrap_or(0.0).max(0.0);
            }
            "glowalpha" | "glowAlpha" => {
                self.glow.alpha = prop_number(&value).unwrap_or(0.0).clamp(0.0, 1.0);
            }
            "glowpulse" | "glowPulse" => {
                self.glow_pulse = prop_bool(&value);
            }
            "glowlayer" | "glowLayer" | "glowLayers" => {
                self.glow.layers = prop_number(&value).unwrap_or(0.0).round().clamp(0.0, 4.0) as u8;
            }
            "shadowradius" | "shadowRadius" => {
                self.shadow.radius = prop_number(&value).unwrap_or(0.0).max(0.0);
            }
            "shadowalpha" | "shadowAlpha" => {
                self.shadow.alpha = prop_number(&value).unwrap_or(0.0).clamp(0.0, 1.0);
            }
            "shadowlayer" | "shadowLayer" | "shadowLayers" => {
                self.shadow.layers = prop_number(&value).unwrap_or(0.0).round().clamp(0.0, 4.0) as u8;
            }
            "shadowoffsetx" | "shadowOffsetX" => {
                self.shadow.offset_x = prop_number(&value).unwrap_or(0.0);
            }
            "shadowoffsety" | "shadowOffsetY" => {
                self.shadow.offset_y = prop_number(&value).unwrap_or(0.0);
            }
            _ => {}
        }
    }

    fn supported_props(&self) -> &'static [&'static str] {
        &[
            "src",
            "source",
            "glowRadius",
            "glowAlpha",
            "glowPulse",
            "glowLayer",
            "shadowRadius",
            "shadowAlpha",
            "shadowLayer",
            "shadowOffsetX",
            "shadowOffsetY",
        ]
    }

    fn take_dropped_images(&mut self) -> Vec<std::sync::Arc<gpui::RenderImage>> {
        let mut images = std::mem::take(&mut self.dropped_images);

        if let Some(cache) = self.glow_cache.take() {
            images.push(cache.image);
        }

        if let Some(cache) = self.shadow_cache.take() {
            images.push(cache.image);
        }

        images
    }

    fn supported_events(&self) -> &'static [&'static str] {
        &["click", "mouseEnter", "mouseLeave", "fileDrop"]
    }

    fn destroy(&mut self) {}
}
