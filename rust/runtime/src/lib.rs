//! QuickJS-рантайм ProteWine.
//!
//! JS живёт на главном потоке. GPUI и тяжёлые операции — на своих потоках.
//! Взаимодействие только через очереди и каналы; JS вызывается исключительно
//! на JS-потоке (в `tick()` и в драйвере завершений Promise).

mod bindings;
mod jobs;
mod streaming;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

use gpui_host::Engine;
use jobs::{JobValue, Jobs};
use rquickjs::{
    CatchResultExt as _, Ctx, Error, Exception, Function, Object, Persistent, Promise, Runtime,
    Value,
    function::{Opt, Rest},
};

pub use jobs::ProcessMessage;

/// Относится ли запись лога к UI-хосту (`gpuix_native`/`gpui_host`).
pub fn is_ui_log_target(target: &str) -> bool {
    target.starts_with("gpuix_native") || target.starts_with("gpui_host")
}

/// Проброс ошибок и предупреждений UI-хоста (`gpuix_native`/`gpui_host`) в
/// журнал стриминга: ошибки применения кадров в UI иначе видны только в stderr.
pub fn report_ui_log(level: log::Level, target: &str, message: &str) {
    if level > log::Level::Warn || !is_ui_log_target(target) {
        return;
    }
    let tag = if level == log::Level::Error {
        "[ERROR]"
    } else {
        "[WARN]"
    };
    protewine_core::streaming::diagnostics::stream_log(
        "ui",
        &format!("{tag} {target}: {message}"),
    );
}

/// Встроенные шрифты: DejaVu Sans с кириллицей, regular + bold.
const FONT_REGULAR: &[u8] = include_bytes!("../../assets/DejaVuSans.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../../assets/DejaVuSans-Bold.ttf");
/// Иконка приложения лежит внутри бинаря. Единственный источник — корневой
/// `assets/icon.png`: копия в `rust/assets` разошлась бы с ним при замене.
const APP_ICON: &[u8] = include_bytes!("../../../assets/icon.png");

/// Сколько драйвер спит без единого таймера в JS. Это темп кадра, не таймаут логики.
const IDLE_WAIT: Duration = Duration::from_millis(20);

#[derive(Debug)]
struct TimerEntry {
    deadline: Instant,
    interval: Option<Duration>,
    callback: Persistent<Function<'static>>,
}

#[derive(Debug, Default)]
struct Timers {
    next_id: u64,
    entries: HashMap<u64, TimerEntry>,
    /// Идентификаторы, снятые `clearTimeout` после того, как попали в текущую
    /// пачку просроченных таймеров (или это `setInterval` в исполнении).
    cancelled: HashSet<u64>,
}

impl Timers {
    fn schedule(
        &mut self,
        callback: Persistent<Function<'static>>,
        delay: Duration,
        interval: Option<Duration>,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.entries.insert(
            id,
            TimerEntry {
                deadline: Instant::now() + delay,
                interval,
                callback,
            },
        );
        id
    }

    fn clear(&mut self, id: u64) {
        // `clearTimeout` обязан работать и для таймера, который уже вынут из
        // `entries` в пачку due: JS-контракт требует, чтобы снятый коллбек не
        // выполнился ни разу. Помеченные id пропускаются при исполнении пачки.
        if self.entries.remove(&id).is_none() {
            self.cancelled.insert(id);
        }
    }

    /// Просроченные id в порядке дедлайнов (и порядка планирования).
    fn due_ids(&self, now: Instant) -> Vec<u64> {
        let mut due: Vec<(Instant, u64)> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.deadline <= now)
            .map(|(id, entry)| (entry.deadline, *id))
            .collect();
        due.sort_by_key(|(deadline, id)| (*deadline, *id));
        due.into_iter().map(|(_, id)| id).collect()
    }

    /// Забирает таймер только в момент исполнения: если его успели снять
    /// через `clearTimeout`, вернётся `None` и кадр не выполнится.
    fn take(&mut self, id: u64) -> Option<TimerEntry> {
        self.entries.remove(&id)
    }

    /// Был ли `setInterval` снят прямо во время своего коллбека.
    fn was_cancelled(&mut self, id: u64) -> bool {
        self.cancelled.remove(&id)
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.entries.values().map(|entry| entry.deadline).min()
    }
}

#[derive(Clone)]
struct Shared {
    engine: Arc<Engine>,
    callbacks: Rc<RefCell<HashMap<u64, Persistent<Function<'static>>>>>,
    timers: Rc<RefCell<Timers>>,
    /// Кадровый будильник JS: хост зовёт его сразу, как только UI положил
    /// события, поэтому кадровое событие не ждёт следующего тика таймера.
    frame_wake: Rc<RefCell<Option<Persistent<Function<'static>>>>>,
    jobs: Jobs,
    processes: Rc<RefCell<HashMap<u64, bindings::ProcessEntry>>>,
    next_process: Rc<Cell<u64>>,
    quit_requested: Arc<AtomicBool>,
    quit_code: Arc<AtomicI32>,
}

pub struct RuntimeOptions<'a> {
    /// JS-приложение: исходник в dev, bytecode-модуль в релизе.
    pub script: Script<'a>,
}

pub enum Script<'a> {
    Source(&'a str),
    /// Байткод QuickJS (`Module::write`).
    Bytecode(&'a [u8]),
}

fn js_error_to_host(error: &rquickjs::Error) -> gpui_host::HostError {
    gpui_host::HostError::from_reason(error.to_string())
}

fn throw(ctx: &Ctx<'_>, error: gpui_host::HostError) -> rquickjs::Error {
    Exception::throw_message(ctx, error.message())
}

pub fn run(engine: Arc<Engine>, options: RuntimeOptions<'_>) -> gpui_host::HostResult<i32> {
    let runtime = Runtime::new().map_err(|error| js_error_to_host(&error))?;
    let context = rquickjs::Context::full(&runtime).map_err(|error| js_error_to_host(&error))?;

    let quit_requested = Arc::new(AtomicBool::new(false));
    let quit_code = Arc::new(AtomicI32::new(0));
    let callbacks = Rc::new(RefCell::new(HashMap::new()));
    let timers = Rc::new(RefCell::new(Timers::default()));
    let processes = Rc::new(RefCell::new(HashMap::new()));
    let frame_wake: Rc<RefCell<Option<Persistent<Function<'static>>>>> = Rc::new(RefCell::new(None));

    let shared = Shared {
        engine: engine.clone(),
        callbacks: callbacks.clone(),
        timers: timers.clone(),
        frame_wake: frame_wake.clone(),
        jobs: Jobs::new(),
        processes: processes.clone(),
        next_process: Rc::new(Cell::new(0)),
        quit_requested: quit_requested.clone(),
        quit_code: quit_code.clone(),
    };

    let outcome = execute(&context, &shared, options.script);

    // Persistent-ссылки должны умереть до Runtime::drop, иначе QuickJS abort.
    callbacks.borrow_mut().clear();
    timers.borrow_mut().entries.clear();
    shared.frame_wake.borrow_mut().take();
    shared.jobs.clear();
    processes.borrow_mut().clear();
    drop(context);
    drop(runtime);

    outcome
}

fn execute(context: &rquickjs::Context, shared: &Shared, script: Script<'_>) -> gpui_host::HostResult<i32> {
    let eval_started = Instant::now();
    let init_outcome: gpui_host::HostResult<()> = context.with(|ctx| {
        let registered: rquickjs::Result<()> = (|| {
            let globals = ctx.globals();
            bindings::register(&ctx, &globals, shared)?;
            register_prelude(&ctx, &globals, shared)?;
            register_console(&ctx, &globals)?;
            register_timers(&ctx, &globals, shared)?;
            Ok(())
        })();
        match registered.catch(&ctx) {
            Ok(()) => {
                let eval: rquickjs::Result<()> = match script {
                    Script::Source(source) => (|| -> rquickjs::Result<()> {
                        let promise = ctx.eval_promise(source)?;
                        log::debug!("[runtime] app promise state: {:?}", promise.state());
                        ctx.globals().set("__protewine_app_promise", promise)?;
                        ctx.eval::<Value, _>(
                            "globalThis.__protewine_app_promise.catch((error) => { console.error('[runtime] app rejected:', String(error), error && error.name, error && error.message, error && error.stack); });",
                        )?;
                        Ok(())
                    })(),
                    Script::Bytecode(bytes) => load_bytecode_module(&ctx, bytes),
                };
                match eval.catch(&ctx) {
                    Ok(()) => Ok(()),
                    Err(error) => Err(gpui_host::HostError::from_reason(format!(
                        "JS initialization failed: {error}"
                    ))),
                }
            }
            Err(error) => Err(gpui_host::HostError::from_reason(format!(
                "host initialization failed: {error}"
            ))),
        }
    });
    init_outcome?;

    log::info!(
        "[runtime] JS evaluated in {} ms",
        eval_started.elapsed().as_millis()
    );

    // Проверка top-level await: модульный TLA обязателен для standalone entry.
    let tla_supported: bool = context.with(|ctx| {
        let promise: rquickjs::Result<Promise> =
            ctx.eval_promise("globalThis.__tla = 'pending'; await Promise.resolve(); globalThis.__tla = 'ok';");
        match promise {
            Ok(_) => {
                while ctx.execute_pending_job() {}
                ctx.eval::<String, _>("globalThis.__tla")
                    .is_ok_and(|state| state == "ok")
            }
            Err(_) => false,
        }
    });
    log::info!("[runtime] top-level await supported: {tla_supported}");

    let engine = shared.engine.clone();
    let timers = shared.timers.clone();
    let mut saw_running = false;
    loop {
        if shared.quit_requested.load(Ordering::Acquire) {
            break;
        }

        let step_outcome: gpui_host::HostResult<()> = context.with(|ctx| {
            let step: rquickjs::Result<()> = (|| {
                // UI положил события: JS разбирает их сразу, до таймеров. Кадровое
                // событие обязано отработать до кадра композитора, иначе шаг
                // анимации придёт после того, как кадр уже отрисован.
                if shared.engine.take_notification() {
                    let callback = shared.frame_wake.borrow().clone();
                    if let Some(callback) = callback {
                        let function = callback.restore(&ctx)?;
                        if let Err(error) = function.call::<_, ()>(()) {
                            log::error!("[runtime] frame wake callback failed: {error}");
                            ctx.catch();
                        }
                    }
                }

                // Завершения Promise и события процессов — на JS-потоке.
                let process_messages = shared.jobs.drain(&ctx);
                bindings::handle_process_messages(&ctx, shared, process_messages);

                let due: Vec<u64> = timers.borrow_mut().due_ids(Instant::now());
                for id in due {
                    // Таймер могли снять через `clearTimeout` уже после того,
                    // как он попал в пачку due: `take` вернёт `None`, кадр
                    // пропускается, как требует JS-контракт.
                    let Some(entry) = timers.borrow_mut().take(id) else {
                        continue;
                    };

                    let callback = entry.callback.restore(&ctx)?;
                    callback.call::<_, ()>(())?;

                    if let Some(interval) = entry.interval {
                        // `clearInterval` внутри своего коллбека отменяет
                        // следующее планирование.
                        if timers.borrow_mut().was_cancelled(id) {
                            continue;
                        }

                        timers.borrow_mut().entries.insert(
                            id,
                            TimerEntry {
                                deadline: Instant::now() + interval,
                                interval: Some(interval),
                                callback: Persistent::save(&ctx, callback),
                            },
                        );
                    }
                }

                // Оставшиеся пометки относятся к уже разобранной пачке.
                timers.borrow_mut().cancelled.clear();
                while ctx.execute_pending_job() {}
                Ok(())
            })();
            match step.catch(&ctx) {
                Ok(()) => Ok(()),
                Err(error) => Err(gpui_host::HostError::from_reason(format!("{error}"))),
            }
        });
        if let Err(error) = step_outcome {
            log::error!("[runtime] JS error: {error}");
            shared.quit_code.store(1, Ordering::Release);
            break;
        }

        let running = engine.any_running();
        if running {
            saw_running = true;
        } else if saw_running {
            // Окно закрылось: JS должен был вызвать core.quit; если нет — выходим.
            break;
        }

        let wait = timers
            .borrow()
            .next_deadline()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .filter(|duration| *duration > Duration::from_millis(0))
            .unwrap_or(IDLE_WAIT)
            .min(IDLE_WAIT);
        if !wait.is_zero() {
            // Событие UI возвращает из сна сразу: это и есть будильник кадра.
            engine.wait_for_events(wait);
        }
    }

    // Окно могли закрыть нативно мимо JS-quit: снимаем активные FUSE-образы,
    // чтобы не оставить «Transport endpoint is not connected» на mountpoint.
    protewine_core::fuse_iso::unmount_all();

    let code = shared.quit_code.load(Ordering::Acquire);
    log::info!(
        "[runtime] exit code {code}, uptime {} ms",
        engine.started_at().elapsed().as_millis()
    );
    Ok(code)
}

/// Загрузить bytecode-модуль QuickJS и выполнить его.
fn load_bytecode_module(ctx: &Ctx<'_>, bytes: &[u8]) -> rquickjs::Result<()> {
    use rquickjs::Module;
    // Safety: bytes — валидный bytecode, произведённый build.rs тем же QuickJS.
    let module = unsafe { Module::load(ctx.clone(), bytes)? };
    module.eval().map(|(_module, _promise)| ())
}

/// JS-прелюдия: адаптеры плоских хостовых функций в привычные объекты.
fn register_prelude<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    shared: &Shared,
) -> rquickjs::Result<()> {
    let core_object = globals.get::<_, Object<'js>>("core")?;
    let gpui = Object::new(ctx.clone())?;
    core_object.set("gpui", gpui.clone())?;

    // Колбэк рендерера хранится в JS: Rust его не вызывает.
    {
        let shared_for_create = shared.clone();
        gpui.set(
            "create",
            Function::new(ctx.clone(), move |callback: Function<'_>| -> u64 {
                let id = shared_for_create.engine.create();
                let callback_ctx = callback.ctx().clone();
                let persistent = Persistent::save(&callback_ctx, callback);
                shared_for_create.callbacks.borrow_mut().insert(id, persistent);
                id
            })?,
        )?;
        let shared_for_tick = shared.clone();
        gpui.set(
            "tick",
            Function::new(ctx.clone(), move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<bool> {
                let renderer_id = id as u64;
                let events = shared_for_tick
                    .engine
                    .drain_events(renderer_id)
                    .map_err(|error| throw(&ctx, error))?;
                for payload in events {
                    let Some(callback) = shared_for_tick.callbacks.borrow().get(&renderer_id).cloned() else {
                        continue;
                    };
                    let callback = callback.restore(&ctx)?;
                    if let Err(error) = callback.call::<_, ()>((payload.to_string(),)) {
                        log::error!("[runtime] UI event callback failed: {error}");
                        ctx.catch();
                    }
                }
                shared_for_tick
                    .engine
                    .ui_running(renderer_id)
                    .map_err(|error| throw(&ctx, error))
            })?,
        )?;
    }

    // Остальные функции окна — плоские, без JS-класса.
    register_window_functions(ctx, &gpui, shared)?;

    // core.assets: встроенные шрифты как base64.
    let assets = Object::new(ctx.clone())?;
    assets.set("fontRegular", Function::new(ctx.clone(), || {
        protewine_core::text::base64_encode(FONT_REGULAR)
    })?)?;
    assets.set("fontBold", Function::new(ctx.clone(), || {
        protewine_core::text::base64_encode(FONT_BOLD)
    })?)?;
    assets.set("icon", Function::new(ctx.clone(), || {
        protewine_core::text::base64_encode(APP_ICON)
    })?)?;
    core_object.set("assets", assets)?;

    // Прелюдия JS: класс ProcessHandle, байтовые адаптеры, core.path, core.fs/…
    ctx.eval::<Value, _>(include_str!("prelude.js")).map(|_| ())
}

fn register_window_functions<'js>(
    ctx: &Ctx<'js>,
    gpui: &Object<'js>,
    shared: &Shared,
) -> rquickjs::Result<()> {
    let gpui = gpui.clone();
    let engine = shared.engine.clone();

    gpui.set(
        "init",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, options_json: String| -> rquickjs::Result<()> {
                engine.init(id as u64, &options_json).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "applyBatch",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, json: String| -> rquickjs::Result<String> {
                let destroyed = engine.apply_batch(id as u64, &json).map_err(|error| throw(&ctx, error))?;
                Ok(serde_json::to_string(&destroyed).unwrap_or_else(|_| "[]".to_string()))
            }
        })?,
    )?;
    // Старт анимации: кадр нужен без мутации дерева.
    gpui.set(
        "requestFrame",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<()> {
                engine.request_frame(id as u64).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "getWindowSize",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<String> {
                let size = engine.get_window_size(id as u64).map_err(|error| throw(&ctx, error))?;
                Ok(serde_json::to_string(&size).unwrap_or_else(|_| "{}".to_string()))
            }
        })?,
    )?;
    gpui.set(
        "getWindowInsets",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<String> {
                let insets = engine.get_window_insets(id as u64).map_err(|error| throw(&ctx, error))?;
                Ok(serde_json::to_string(&insets).unwrap_or_else(|_| "{}".to_string()))
            }
        })?,
    )?;
    gpui.set(
        "setWindowTitle",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, title: String| -> rquickjs::Result<()> {
                engine.set_window_title(id as u64, &title).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;

    gpui.set(
        "setBackgroundShader",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, name: String| -> rquickjs::Result<()> {
                engine
                    .set_background_shader(id as u64, &name)
                    .map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;

    gpui.set(
        "getBackgroundShader",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<String> {
                engine
                    .get_background_shader(id as u64)
                    .map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;

    // Действия окна без параметров.
    fn action<'js>(
        ctx: &Ctx<'js>,
        gpui: &Object<'js>,
        name: &str,
        engine: Arc<Engine>,
        f: impl Fn(&Engine, u64) -> gpui_host::HostResult<()> + Send + Sync + 'static,
    ) -> rquickjs::Result<()> {
        gpui.set(
            name,
            Function::new(ctx.clone(), move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<()> {
                f(&engine, id as u64).map_err(|error| throw(&ctx, error))
            })?,
        )
    }
    action(ctx, &gpui, "activateWindow", engine.clone(), |engine, id| engine.activate_window(id))?;
    action(ctx, &gpui, "minimizeWindow", engine.clone(), |engine, id| engine.minimize_window(id))?;
    action(ctx, &gpui, "zoomWindow", engine.clone(), |engine, id| engine.zoom_window(id))?;
    action(ctx, &gpui, "toggleFullscreen", engine.clone(), |engine, id| engine.toggle_fullscreen(id))?;
    action(ctx, &gpui, "exitFullscreenToWindowed", engine.clone(), |engine, id| engine.exit_fullscreen_to_windowed(id))?;
    action(ctx, &gpui, "blur", engine.clone(), |engine, id| engine.blur(id))?;
    action(ctx, &gpui, "closeWindow", engine.clone(), |engine, id| engine.close_window(id))?;

    gpui.set(
        "isFullscreen",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<bool> {
                engine.is_fullscreen(id as u64).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;

    gpui.set(
        "focusElement",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, element_id: f64| -> rquickjs::Result<()> {
                engine.focus_element(id as u64, element_id as u64).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "focusNext",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<()> {
                engine.focus_next(id as u64).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "focusPrevious",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<()> {
                engine.focus_previous(id as u64).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "getFocusedElementId",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<String> {
                let focused = engine.get_focused_element_id(id as u64).map_err(|error| throw(&ctx, error))?;
                Ok(serde_json::to_string(&focused).unwrap_or_else(|_| "null".to_string()))
            }
        })?,
    )?;
    gpui.set(
        "setWindowKeyEvents",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, key_down: bool, key_up: bool, event_id: f64| -> rquickjs::Result<()> {
                engine
                    .set_window_key_events(id as u64, key_down, key_up, event_id as u64)
                    .map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "setWindowSelectionChange",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, enabled: bool, event_id: f64| -> rquickjs::Result<()> {
                engine
                    .set_window_selection_change(id as u64, enabled, event_id as u64)
                    .map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "getSelectedText",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<String> {
                let text = engine.get_selected_text(id as u64).map_err(|error| throw(&ctx, error))?;
                Ok(serde_json::to_string(&text).unwrap_or_else(|_| "null".to_string()))
            }
        })?,
    )?;
    gpui.set(
        "clearSelection",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<()> {
                engine.clear_selection(id as u64).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "writeToClipboard",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, text: String| -> rquickjs::Result<()> {
                engine.write_to_clipboard(id as u64, text).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "registerFont",
        Function::new(ctx.clone(), {
            let engine = engine.clone();
            move |ctx: Ctx<'_>, id: f64, bytes_base64: String| -> rquickjs::Result<()> {
                use base64::Engine as _;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(bytes_base64.as_bytes())
                    .map_err(|error| throw(&ctx, gpui_host::HostError::from_reason(error.to_string())))?;
                engine.register_font(id as u64, bytes).map_err(|error| throw(&ctx, error))
            }
        })?,
    )?;
    gpui.set(
        "setFrameWakeCallback",
        Function::new(ctx.clone(), {
            let shared = shared.clone();
            // JS передаёт `null`, чтобы снять будильник (`start_frame_loop.stop`).
            // `Opt<Function>` не принимает null: он видит аргумент и пытается
            // привести его к function. Поэтому принимаем `Value` и отдельно
            // разбираем null/undefined.
            move |_id: f64, callback: Opt<Value<'_>>| -> rquickjs::Result<bool> {
                match callback.0 {
                    None => {
                        shared.frame_wake.borrow_mut().take();
                    }
                    Some(value) if value.is_null() || value.is_undefined() => {
                        shared.frame_wake.borrow_mut().take();
                    }
                    Some(value) => {
                        let function = value.try_into_function().map_err(|value: Value<'_>| {
                            Error::new_from_js(value.type_name(), "function")
                        })?;
                        let function_ctx = function.ctx().clone();
                        let persistent = Persistent::save(&function_ctx, function);
                        *shared.frame_wake.borrow_mut() = Some(persistent);
                    }
                }
                // true: будильник есть на всех платформах; JS-потоку не нужно
                // ждать следующего тика таймера, чтобы разобрать события.
                Ok(true)
            }
        })?,
    )?;
    gpui.set("requiresTick", Function::new(ctx.clone(), |_id: f64| true)?)?;
    gpui.set("isInitialized", Function::new(ctx.clone(), |_id: f64| true)?)?;
    Ok(())
}

fn register_console<'js>(ctx: &Ctx<'js>, globals: &Object<'js>) -> rquickjs::Result<()> {
    let console = Object::new(ctx.clone())?;
    console.set("log", Function::new(ctx.clone(), |args: Rest<Value<'_>>| log::info!("{}", format_console_args(&args.0)))?)?;
    console.set("info", Function::new(ctx.clone(), |args: Rest<Value<'_>>| log::info!("{}", format_console_args(&args.0)))?)?;
    console.set("debug", Function::new(ctx.clone(), |args: Rest<Value<'_>>| log::debug!("{}", format_console_args(&args.0)))?)?;
    console.set("warn", Function::new(ctx.clone(), |args: Rest<Value<'_>>| log::warn!("{}", format_console_args(&args.0)))?)?;
    console.set("error", Function::new(ctx.clone(), |args: Rest<Value<'_>>| log::error!("{}", format_console_args(&args.0)))?)?;
    globals.set("console", console)?;
    Ok(())
}

fn format_console_args<'js>(args: &[Value<'js>]) -> String {
    let mut parts = Vec::with_capacity(args.len());
    for value in args {
        if value.is_undefined() {
            parts.push("undefined".to_string());
        } else if value.is_null() {
            parts.push("null".to_string());
        } else if let Some(text) = value.as_string() {
            match text.to_string() {
                Ok(text) => parts.push(text),
                Err(error) => parts.push(format!("<string error: {error}>")),
            }
        } else if let Some(number) = value.as_number() {
            parts.push(number.to_string());
        } else if let Some(flag) = value.as_bool() {
            parts.push(flag.to_string());
        } else if let Ok(Some(text)) = value.ctx().json_stringify(value.clone()) {
            parts.push(text.to_string().unwrap_or_else(|_| "<json>".to_string()));
        } else {
            parts.push("<value>".to_string());
        }
    }
    parts.join(" ")
}

fn register_timers<'js>(ctx: &Ctx<'js>, globals: &Object<'js>, shared: &Shared) -> rquickjs::Result<()> {
    {
        let shared = shared.clone();
        globals.set(
            "setTimeout",
            // По HTML/Node задержка необязательна: без неё таймер равен нулю.
            // Svelte в async-режиме вызывает `setTimeout(() => f())` из `tick()`
            // без второго аргумента; обязательный f64 отклонял бы Promise.
            Function::new(ctx.clone(), move |callback: Function<'_>, delay_ms: Opt<f64>| -> u64 {
                let delay = Duration::from_millis(delay_ms.0.unwrap_or(0.0).max(0.0) as u64);
                let callback_ctx = callback.ctx().clone();
                let persistent = Persistent::save(&callback_ctx, callback);
                shared.timers.borrow_mut().schedule(persistent, delay, None)
            })?,
        )?;
    }
    {
        let shared = shared.clone();
        globals.set(
            "setInterval",
            Function::new(ctx.clone(), move |callback: Function<'_>, delay_ms: Opt<f64>| -> u64 {
                let delay = Duration::from_millis(delay_ms.0.unwrap_or(1.0).max(1.0) as u64);
                let callback_ctx = callback.ctx().clone();
                let persistent = Persistent::save(&callback_ctx, callback);
                shared.timers.borrow_mut().schedule(persistent, delay, Some(delay))
            })?,
        )?;
    }
    {
        let shared = shared.clone();
        globals.set(
            "setImmediate",
            Function::new(ctx.clone(), move |callback: Function<'_>| -> u64 {
                let callback_ctx = callback.ctx().clone();
                let persistent = Persistent::save(&callback_ctx, callback);
                shared.timers.borrow_mut().schedule(persistent, Duration::ZERO, None)
            })?,
        )?;
    }
    {
        let shared = shared.clone();
        globals.set(
            "clearTimeout",
            Function::new(ctx.clone(), move |id: f64| {
                shared.timers.borrow_mut().clear(id as u64);
            })?,
        )?;
    }
    {
        let shared = shared.clone();
        globals.set(
            "clearInterval",
            Function::new(ctx.clone(), move |id: f64| {
                shared.timers.borrow_mut().clear(id as u64);
            })?,
        )?;
    }
    let _ = JobValue::Unit;
    Ok(())
}
