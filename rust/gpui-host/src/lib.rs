//! GPUI-хост ProteWine: реестр рендереров и очередь событий UI → JS.
//!
//! Движок — форк `gpuix-native` без N-API. Здесь только мост: рендерер живёт
//! в своём worker-потоке, события складываются в очередь, JS читает их в `tick`.

mod engine;
mod events;

pub use engine::{Engine, RendererId};
pub use events::EventQueue;
pub use gpuix_native::{
    EventPayload, HostError, HostResult, WindowInsets, WindowOptions, WindowSize,
};
