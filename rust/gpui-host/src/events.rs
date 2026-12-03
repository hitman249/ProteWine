//! Очередь событий UI → JS.
//!
//! UI-поток только кладёт события (и будит ожидающего). Читает очередь
//! JS-поток. Колбэк JS вызывается исключительно на JS-потоке в `tick()`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use gpuix_native::EventPayload;

#[derive(Default)]
struct Inner {
    items: Vec<EventPayload>,
}

pub struct EventQueue {
    inner: Mutex<Inner>,
    closed: AtomicBool,
    ready: Condvar,
}

impl EventQueue {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            closed: AtomicBool::new(false),
            ready: Condvar::new(),
        })
    }

    pub fn push(&self, payload: EventPayload) {
        let mut inner = self.inner.lock().unwrap();
        inner.items.push(payload);
        self.ready.notify_all();
    }

    pub fn drain(&self) -> Vec<EventPayload> {
        let mut inner = self.inner.lock().unwrap();
        inner.items.drain(..).collect()
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.ready.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Ждать событие или закрытие не дольше `timeout`.
    pub fn wait(&self, timeout: Duration) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.items.is_empty() && !self.closed.load(Ordering::Acquire) {
            let (guard, _) = self
                .ready
                .wait_timeout_while(inner, timeout, |inner| {
                    inner.items.is_empty() && !self.closed.load(Ordering::Acquire)
                })
                .unwrap();
            inner = guard;
        }
        !inner.items.is_empty() || self.closed.load(Ordering::Acquire)
    }
}
