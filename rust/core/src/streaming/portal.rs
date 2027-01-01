//! xdg-desktop-portal ScreenCast (Wayland) через динамический C-мост.
//!
//! Портал выбирает источник (окно/монитор), а PipeWire отдаёт поток кадров.
//! Модуль хранит D-Bus-сессию портала и передаёт PipeWire remote fd/node id в
//! `CaptureEngine`; сама библиотека libdbus в бинарь не линкуется.

use std::ffi::{CString, c_char, c_int, c_void};
use std::os::fd::RawFd;

use crate::streaming::diagnostics::stream_log;

type PortalHandle = *mut c_void;

unsafe extern "C" {
    fn pws_portal_open_screencast(prefer_window: c_int) -> PortalHandle;
    fn pws_portal_free(portal: PortalHandle);
    fn pws_portal_take_fd(portal: PortalHandle) -> c_int;
    fn pws_portal_node_id(portal: PortalHandle) -> u32;
    fn pws_portal_restore_token(portal: PortalHandle) -> *const c_char;
    fn pws_portal_error(portal: PortalHandle) -> *const c_char;
}

/// Открытая сессия ScreenCast: узел PipeWire и remote fd.
pub struct PipeWirePortal {
    handle: PortalHandle,
    pub node_id: u32,
    pub remote_fd: RawFd,
    pub restore_token: String,
}

unsafe impl Send for PipeWirePortal {}
unsafe impl Sync for PipeWirePortal {}

impl PipeWirePortal {
    fn from_handle(handle: PortalHandle) -> Result<Self, String> {
        if handle.is_null() {
            return Err("libdbus-1 or xdg-desktop-portal ScreenCast unavailable".to_string());
        }
        let error_text = unsafe { cstr_from_ptr(pws_portal_error(handle)) };
        let node_id = unsafe { pws_portal_node_id(handle) };
        let fd = unsafe { pws_portal_take_fd(handle) };
        if node_id == 0 || fd < 0 {
            unsafe { pws_portal_free(handle) };
            let reason = if error_text.trim().is_empty() {
                "portal did not provide a PipeWire stream".to_string()
            } else {
                error_text
            };
            return Err(reason);
        }
        let restore_token = unsafe { cstr_from_ptr(pws_portal_restore_token(handle)) };
        Ok(Self {
            handle,
            node_id,
            remote_fd: fd,
            restore_token,
        })
    }

    pub fn open(prefer_window: bool) -> Result<Self, String> {
        let handle = unsafe { pws_portal_open_screencast(i32::from(prefer_window)) };
        Self::from_handle(handle)
    }
}

impl Drop for PipeWirePortal {
    fn drop(&mut self) {
        if self.remote_fd >= 0 {
            // fd уже закрывается при остановке PipeWire stream (или здесь,
            // если поток не запускался).
            unsafe {
                libc::close(self.remote_fd);
            }
            self.remote_fd = -1;
        }
        if !self.handle.is_null() {
            unsafe { pws_portal_free(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

/// Открыть ScreenCast; при недоступности выбора окна пробуем весь монитор.
pub fn open_screencast(prefer_window: bool) -> Result<PipeWirePortal, String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
        return Err("no Wayland graphical session for ScreenCast".to_string());
    }
    match PipeWirePortal::open(prefer_window) {
        Ok(portal) => {
            stream_log(
                "portal",
                &format!(
                    "ScreenCast ready: node={} restore={} ",
                    portal.node_id,
                    if portal.restore_token.is_empty() { "none" } else { "yes" }
                ),
            );
            Ok(portal)
        }
        Err(first_error) if prefer_window => {
            stream_log("portal", &format!("portal window capture failed ({first_error}), trying monitor"));
            PipeWirePortal::open(false).map_err(|second_error| {
                format!("{first_error}; monitor: {second_error}")
            })
        }
        Err(error) => Err(error),
    }
}

unsafe fn cstr_from_ptr(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(pointer) }
        .to_string_lossy()
        .trim()
        .to_string()
}

/// C-строка для передачи в pw_shim (не используется в текущем API, оставлена
/// для будущих параметров выбора узла).
#[allow(dead_code)]
fn node_name(node_id: u32) -> Result<CString, String> {
    CString::new(node_id.to_string()).map_err(|_| "invalid node id".to_string())
}
