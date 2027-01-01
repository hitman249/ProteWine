//! Подсистема стриминга игры ProteWine: захват, кодирование, транспорт WebRTC,
//! декодирование, FSR и синхронизация ввода. Все медиа-данные обрабатываются
//! в нативном слое; JS видит только настройки и статистику.

pub mod audio;
pub mod capture;
pub mod diagnostics;
pub mod ffi;
pub mod latest;
pub mod portal;
pub mod quality;
pub mod rtp;
pub mod signaling;
pub mod decoder;
pub mod encoder;
pub mod h264;
pub mod fsr;
pub mod webrtc;
pub mod gamepad_transport;
pub mod session;
