//! Rust-core ProteWine: операционные примитивы без Node API.
//!
//! Модули синхронные. Runtime оборачивает их в Promise на worker-потоке и
//! возвращает результат на JS-потоке через очередь завершений.

pub mod archive;
pub mod diff;
pub mod disk_image;
pub mod fs;
pub mod fuse_iso;
pub mod isofs;
pub mod lnk;
pub mod gamepad;
pub mod hash;
pub mod image;
pub mod net;
pub mod os;
pub mod proxy;
pub mod path;
pub mod process;
pub mod registry;
pub mod snapshot;
pub mod sort;
pub mod sound;
pub mod steam;
pub mod streaming;
pub mod text;
mod udfs;
pub mod window;

mod progress;

pub use progress::{format_bytes, Progress};
