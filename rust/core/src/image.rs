//! Изображения: decode/resize/toJpeg/encodePng через крейт image.
//! Заменяет pngjs/jpeg-js и сохраняет контракт Resizer.

use std::io::{Cursor, Write};
use std::path::Path;

use image::imageops::FilterType;
use image::ImageEncoder as _;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn decode(bytes: &[u8]) -> anyhow::Result<DecodedImage> {
    let image = image::load_from_memory(bytes)?;
    let rgba = image.to_rgba8();
    Ok(DecodedImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

/// Ресайз с сохранением пропорций, если задана одна сторона.
/// Билинейный фильтр (Triangle) — эквивалент текущего Resizer.
pub fn resize(
    src: &str,
    dest: &str,
    width: Option<u32>,
    height: Option<u32>,
) -> anyhow::Result<()> {
    let image = image::open(src)?;
    let (current_width, current_height) = (image.width(), image.height());
    let (target_width, target_height) = match (width, height) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => {
            let ratio = width as f64 / current_width as f64;
            (width, (current_height as f64 * ratio).round().max(1.0) as u32)
        }
        (None, Some(height)) => {
            let ratio = height as f64 / current_height as f64;
            ((current_width as f64 * ratio).round().max(1.0) as u32, height)
        }
        (None, None) => (current_width, current_height),
    };
    let resized = image::imageops::resize(&image, target_width, target_height, FilterType::Triangle);
    save_png(&image::DynamicImage::ImageRgba8(resized), dest)
}

pub fn to_jpeg(src: &str, dest: &str, quality: u8) -> anyhow::Result<()> {
    let image = image::open(src)?;
    if let Some(parent) = Path::new(dest).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut writer = std::io::BufWriter::new(std::fs::File::create(dest)?);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, quality);
    encoder.encode_image(&image)?;
    writer.flush()?;
    Ok(())
}

fn save_png(image: &image::DynamicImage, dest: &str) -> anyhow::Result<()> {
    if let Some(parent) = Path::new(dest).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut writer = std::io::BufWriter::new(std::fs::File::create(dest)?);
    image.write_to(&mut writer, image::ImageFormat::Png)?;
    writer.flush()?;
    Ok(())
}

pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> anyhow::Result<Vec<u8>> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected {
        return Err(anyhow::anyhow!(
            "encodePng: expected {expected} bytes for {width}x{height}, got {}",
            rgba.len()
        ));
    }
    let mut out = Cursor::new(Vec::new());
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    encoder.write_image(rgba, width, height, image::ExtendedColorType::Rgba8)?;
    Ok(out.into_inner())
}
