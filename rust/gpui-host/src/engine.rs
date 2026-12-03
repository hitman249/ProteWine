//! Реестр GPUI-рендереров и фасад над движком.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gpuix_native::{
    EventCallback, EventPayload, GpuixRenderer, HostError, HostResult, WindowInsets,
    WindowOptions, WindowSize,
};
use serde_json::Value;

use crate::events::EventQueue;

pub type RendererId = u64;

struct RendererSlot {
    renderer: Arc<GpuixRenderer>,
    events: Arc<EventQueue>,
    initialized: AtomicBool,
    init_micros: AtomicU64,
}

impl RendererSlot {
    fn renderer(&self) -> HostResult<Arc<GpuixRenderer>> {
        if !self.initialized.load(Ordering::Acquire) {
            return Err(HostError::from_reason("renderer is not initialized"));
        }
        Ok(self.renderer.clone())
    }
}

pub struct Engine {
    started_at: Instant,
    next_id: AtomicU64,
    renderers: Mutex<HashMap<RendererId, RendererSlot>>,
}

impl Engine {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            started_at: Instant::now(),
            next_id: AtomicU64::new(1),
            renderers: Mutex::new(HashMap::new()),
        })
    }

    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    fn slot<T>(&self, id: RendererId, f: impl FnOnce(&RendererSlot) -> HostResult<T>) -> HostResult<T> {
        let renderers = self.renderers.lock().unwrap();
        let slot = renderers
            .get(&id)
            .ok_or_else(|| HostError::from_reason(format!("unknown renderer id {id}")))?;
        f(slot)
    }

    /// Создать рендерер. Колбэк JS регистрируется в runtime, здесь — очередь.
    pub fn create(&self) -> RendererId {
        let id = self.next_id.fetch_add(1, Ordering::AcqRel);
        let events = EventQueue::new();
        let callback: EventCallback = {
            let queue = events.clone();
            Arc::new(move |payload: EventPayload| queue.push(payload))
        };
        let renderer = Arc::new(GpuixRenderer::new(Some(callback)));
        self.renderers.lock().unwrap().insert(
            id,
            RendererSlot {
                renderer,
                events,
                initialized: AtomicBool::new(false),
                init_micros: AtomicU64::new(0),
            },
        );
        id
    }

    pub fn init(&self, id: RendererId, options_json: &str) -> HostResult<()> {
        let options: WindowOptions = serde_json::from_str(options_json)
            .map_err(|error| HostError::from_reason(format!("init options: {error}")))?;
        let renderer = self.slot(id, |slot| Ok(slot.renderer.clone()))?;
        renderer.init(Some(options))?;
        let micros = self.started_at.elapsed().as_micros() as u64;
        let renderers = self.renderers.lock().unwrap();
        if let Some(slot) = renderers.get(&id) {
            slot.init_micros.store(micros, Ordering::Release);
            slot.initialized.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub fn apply_batch(&self, id: RendererId, json: &str) -> HostResult<Vec<f64>> {
        let renderer = self.slot(id, |slot| slot.renderer())?;
        renderer.apply_batch(json.to_string())
    }

    /// Вычитать события, накопившиеся с прошлого tick. Сериализуются в JSON.
    pub fn drain_events(&self, id: RendererId) -> HostResult<Vec<Value>> {
        let events = self.slot(id, |slot| Ok(slot.events.clone()))?;
        events
            .drain()
            .into_iter()
            .map(|payload| {
                serde_json::to_value(payload)
                    .map_err(|error| HostError::from_reason(error.to_string()))
            })
            .collect()
    }

    /// `false` после закрытия последнего окна: приложение должно завершиться.
    pub fn ui_running(&self, id: RendererId) -> HostResult<bool> {
        let renderer = self.slot(id, |slot| slot.renderer())?;
        renderer.tick()
    }

    pub fn any_running(&self) -> bool {
        let renderers = self.renderers.lock().unwrap();
        renderers.values().any(|slot| {
            slot.initialized.load(Ordering::Acquire) && slot.renderer.tick().unwrap_or(false)
        })
    }

    pub fn get_window_size(&self, id: RendererId) -> HostResult<WindowSize> {
        self.slot(id, |slot| slot.renderer().and_then(|renderer| renderer.get_window_size(None)))
    }

    pub fn get_window_insets(&self, id: RendererId) -> HostResult<WindowInsets> {
        self.slot(id, |slot| slot.renderer().and_then(|renderer| renderer.get_window_insets()))
    }

    pub fn set_window_title(&self, id: RendererId, title: &str) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer()
                .and_then(|renderer| renderer.set_window_title(title.to_string()))
        })
    }

    /// Переключить фоновый шейдер и запросить кадр.
    pub fn set_background_shader(&self, id: RendererId, name: &str) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer()
                .and_then(|renderer| renderer.set_background_shader(name))
        })
    }

    /// Имя активного фонового шейдера.
    pub fn get_background_shader(&self, id: RendererId) -> HostResult<String> {
        self.slot(id, |slot| {
            slot.renderer()
                .map(|renderer| renderer.get_background_shader())
        })
    }

    pub fn activate_window(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| renderer.activate_window())
        })
    }

    pub fn minimize_window(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| renderer.minimize_window())
        })
    }

    pub fn zoom_window(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| renderer.zoom_window())
        })
    }

    pub fn toggle_fullscreen(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer()
                .and_then(|renderer| renderer.toggle_fullscreen())
        })
    }

    pub fn blur(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| slot.renderer().and_then(|renderer| renderer.blur()))
    }

    pub fn focus_element(&self, id: RendererId, element_id: u64) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer()
                .and_then(|renderer| renderer.focus_element(element_id as f64))
        })
    }

    pub fn focus_next(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| slot.renderer().and_then(|renderer| renderer.focus_next()))
    }

    pub fn focus_previous(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| renderer.focus_previous())
        })
    }

    pub fn get_focused_element_id(&self, id: RendererId) -> HostResult<Option<u64>> {
        self.slot(id, |slot| {
            slot.renderer()
                .and_then(|renderer| renderer.get_focused_element_id())
                .map(|element_id| element_id.map(|value| value as u64))
        })
    }

    pub fn set_window_key_events(
        &self,
        id: RendererId,
        key_down: bool,
        key_up: bool,
        event_id: u64,
    ) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| {
                renderer.set_window_key_events(key_down, key_up, event_id as f64)
            })
        })
    }

    pub fn set_window_selection_change(
        &self,
        id: RendererId,
        enabled: bool,
        event_id: u64,
    ) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| {
                renderer.set_window_selection_change(enabled, event_id as f64)
            })
        })
    }

    pub fn get_selected_text(&self, id: RendererId) -> HostResult<Option<String>> {
        self.slot(id, |slot| {
            slot.renderer().map(|renderer| renderer.get_selected_text())
        })
    }

    pub fn clear_selection(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| renderer.clear_selection())
        })
    }

    pub fn register_font(&self, id: RendererId, bytes: Vec<u8>) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| renderer.register_font(bytes))
        })
    }

    pub fn close_window(&self, id: RendererId) -> HostResult<()> {
        self.slot(id, |slot| {
            slot.renderer().and_then(|renderer| renderer.close_window())
        })
    }

    pub fn init_micros(&self, id: RendererId) -> HostResult<u64> {
        self.slot(id, |slot| Ok(slot.init_micros.load(Ordering::Acquire)))
    }

    /// `true`, если хотя бы один рендерер был инициализирован.
    pub fn has_initialized(&self) -> bool {
        let renderers = self.renderers.lock().unwrap();
        renderers
            .values()
            .any(|slot| slot.initialized.load(Ordering::Acquire))
    }
}
