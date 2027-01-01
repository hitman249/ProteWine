//! Очередь «только последний кадр» без накопления задержки.
//!
//! Продюсер (захват, декодер, FSR) публикует новый элемент, заменяя ещё не
//! забранный старый; консюмер забирает самый свежий. Это ключевое свойство
//! низколатентного режима: в очереди никогда не больше одного ожидающего кадра.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

struct Slot<T> {
    value: Option<T>,
    generation: u64,
}

/// Последнее опубликованное значение с ожиданием нового поколения.
pub struct LatestSignal<T: Send> {
    slot: Mutex<Slot<T>>,
    ready: Condvar,
}

impl<T: Send> LatestSignal<T> {
    pub fn new() -> Self {
        Self {
            slot: Mutex::new(Slot {
                value: None,
                generation: 0,
            }),
            ready: Condvar::new(),
        }
    }

    /// Заменить ожидающий элемент новым (старый отбрасывается).
    pub fn publish(&self, value: T) -> u64 {
        let mut guard = self.slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.value = Some(value);
        guard.generation = guard.generation.wrapping_add(1);
        let generation = guard.generation;
        self.ready.notify_all();
        generation
    }

    /// Забрать свежий элемент, если он новее `last_generation`.
    pub fn take_newer(&self, last_generation: u64) -> Option<(u64, T)> {
        let mut guard = self.slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.generation == last_generation {
            return None;
        }
        let generation = guard.generation;
        let value = guard.value.take();
        value.map(|value| (generation, value))
    }

    /// Дождаться элемента новее `last_generation`, но не дольше `timeout`.
    pub fn wait_newer(&self, last_generation: u64, timeout: Duration) -> Option<(u64, T)> {
        let deadline = Instant::now() + timeout;
        let mut guard = self.slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if guard.generation != last_generation {
                let generation = guard.generation;
                let value = guard.value.take();
                if let Some(value) = value {
                    return Some((generation, value));
                }
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let wait = deadline.saturating_duration_since(now);
            let (next_guard, _) = self
                .ready
                .wait_timeout(guard, wait)
                .unwrap_or_else(|error| error.into_inner());
            guard = next_guard;
        }
    }

    pub fn current_generation(&self) -> u64 {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
    }

    pub fn clear(&self) {
        let mut guard = self.slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.value = None;
    }
}

impl<T: Send> Default for LatestSignal<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Последнее значение для чтения без изъятия (экран клиента): продюсер
/// заменяет его, потребитель копирует под мьютексом.
pub struct LatestValue<T> {
    value: Mutex<Option<(u64, T)>>,
}

impl<T: Clone> LatestValue<T> {
    pub fn new() -> Self {
        Self {
            value: Mutex::new(None),
        }
    }

    pub fn set(&self, value: T) -> u64 {
        let mut guard = self.value.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = guard.as_ref().map(|(generation, _)| generation + 1).unwrap_or(1);
        *guard = Some((generation, value));
        generation
    }

    pub fn get(&self, newer_than: u64) -> Option<(u64, T)> {
        let guard = self.value.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_ref() {
            Some((generation, value)) if *generation > newer_than => Some((*generation, value.clone())),
            _ => None,
        }
    }

    pub fn current_generation(&self) -> u64 {
        self.value
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|(generation, _)| *generation)
            .unwrap_or(0)
    }

    pub fn clear(&self) {
        *self.value.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

impl<T: Clone> Default for LatestValue<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn pending_frame_is_replaced_not_queued() {
        let signal: Arc<LatestSignal<u32>> = Arc::new(LatestSignal::new());
        let first = signal.publish(1);
        let second = signal.publish(2);
        let third = signal.publish(3);
        assert!(second > first && third > second);
        let (generation, value) = signal.take_newer(0).unwrap();
        assert_eq!(generation, third);
        assert_eq!(value, 3);
        assert!(signal.take_newer(third).is_none());
    }

    #[test]
    fn wait_returns_on_new_value() {
        let signal = Arc::new(LatestSignal::new());
        let producer = signal.clone();
        let join = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            producer.publish(42u32);
        });
        let result = signal.wait_newer(0, Duration::from_millis(500));
        assert_eq!(result.map(|(_, value)| value), Some(42));
        join.join().unwrap();
    }

    #[test]
    fn wait_returns_none_on_timeout() {
        let signal: LatestSignal<u32> = LatestSignal::new();
        assert!(signal.wait_newer(0, Duration::from_millis(10)).is_none());
    }

    #[test]
    fn latest_value_keeps_readable_frame() {
        let value: LatestValue<String> = LatestValue::new();
        assert!(value.get(0).is_none());
        let generation = value.set("frame".to_string());
        assert_eq!(value.get(0).map(|(_, text)| text), Some("frame".to_string()));
        assert!(value.get(generation).is_none());
    }
}
