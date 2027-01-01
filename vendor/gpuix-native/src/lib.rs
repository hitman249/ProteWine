//! GPUI-движок ProteWine (форк gpuix-native без N-API).
//!
//! Формат батча мутаций сохранён один-в-один. Слой N-API заменён
//! на обычные Rust-методы и очередь событий.

#![deny(clippy::all)]

mod accessibility;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod background;
mod clipboard;
mod color;
mod custom_elements;
mod element_tree;
mod host_error;
mod host_paint;
mod motion;
mod native_http;
mod retained_tree;
mod renderer;
mod style;
mod text;
mod theme;

pub use custom_elements::{
    CustomElement, CustomElementConstructor, CustomElementFactory, CustomRenderContext,
    RegisterCustomElementError, custom_surface, register_custom_element, wire_standard_events,
};
pub use custom_elements::img::PixelFormat;
pub use element_tree::*;
/// GPUI, на котором построен рендерер. Кастомные элементы обязаны использовать эту копию.
pub use gpui;
pub use host_error::{HostError, HostResult};
pub use native_http::UreqHttpClient;
pub use renderer::*;
pub use style::*;
