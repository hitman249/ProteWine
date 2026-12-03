//! Асинхронные задачи: Rust-операции на worker-потоках, Promise на JS-потоке.
//!
//! Worker отправляет сообщения в std::sync::mpsc. JS-поток вычитывает их в
//! драйвере и вызывает resolve/reject/progress — только на JS-потоке.
//! Никаких таймаутов и ожиданий UI-потока: только каналы.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};

use std::rc::Rc;

use rquickjs::{Ctx, Function, Persistent, TypedArray, Value};

/// Сколько строк процесса отдаём JS за один тик драйвера.
///
/// Вывод длинной команды может быть сколь угодно большим, а обработка каждой
/// строки идёт на JS-потоке синхронно. Если вычитать канал целиком, кадровый
/// цикл и таймеры не исполняются, пока не разобран весь поток вывода — окно
/// замирает на одном кадре. Остаток строк остаётся в канале и обрабатывается
/// следующими тиками, поэтому кадры продолжают идти.
const PROCESS_LINES_PER_TICK: usize = 512;

/// Результат задачи. Байты едут как Uint8Array, остальное — JSON.
#[derive(Debug)]
pub enum JobValue {
    Json(String),
    Bytes(Vec<u8>),
    Unit,
}

/// События задач, которые worker присылает на JS-поток.
#[derive(Debug)]
pub enum JobMessage {
    Progress { job: u64, payload: String },
    Done {
        job: u64,
        value: Option<JobValue>,
        error: Option<String>,
    },
}

/// Процессные события, которые драйвер передаёт обработчику процессов.
#[derive(Debug)]
pub enum ProcessMessage {
    Line {
        handle: u64,
        stdout: bool,
        line: String,
    },
    Exit {
        handle: u64,
        code: Option<i32>,
    },
}

struct JobHandles {
    resolve: Persistent<Function<'static>>,
    reject: Persistent<Function<'static>>,
    progress: Option<Persistent<Function<'static>>>,
}

#[derive(Clone)]
pub struct Jobs {
    next: Rc<Cell<u64>>,
    handles: Rc<RefCell<HashMap<u64, JobHandles>>>,
    sender: Sender<JobMessage>,
    receiver: Rc<RefCell<Receiver<JobMessage>>>,
    /// Строки процессов идут отдельным каналом, чтобы завершения задач не
    /// стояли в очереди за многотысячным выводом команды.
    process_sender: Sender<ProcessMessage>,
    process_receiver: Rc<RefCell<Receiver<ProcessMessage>>>,
}

impl Jobs {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        let (process_sender, process_receiver) = mpsc::channel();
        Self {
            next: Rc::new(Cell::new(0)),
            handles: Rc::new(RefCell::new(HashMap::new())),
            sender,
            receiver: Rc::new(RefCell::new(receiver)),
            process_sender,
            process_receiver: Rc::new(RefCell::new(process_receiver)),
        }
    }

    pub fn process_sender(&self) -> Sender<ProcessMessage> {
        self.process_sender.clone()
    }

    /// Запустить работу на отдельном потоке; Promise создаёт JS-прелюдия.
    pub fn start<F>(
        &self,
        resolve: Persistent<Function<'static>>,
        reject: Persistent<Function<'static>>,
        progress: Option<Persistent<Function<'static>>>,
        work: F,
    ) -> rquickjs::Result<()>
    where
        F: FnOnce(&mut dyn FnMut(String)) -> std::result::Result<JobValue, String>
            + Send
            + 'static,
    {
        let job_id = self.next.get() + 1;
        self.next.set(job_id);
        self.handles.borrow_mut().insert(
            job_id,
            JobHandles {
                resolve,
                reject,
                progress,
            },
        );

        let sender = self.sender.clone();
        std::thread::Builder::new()
            .name(format!("core-job-{job_id}"))
            .spawn(move || {
                let mut report = |payload: String| {
                    let _ = sender.send(JobMessage::Progress { job: job_id, payload });
                };
                let result = work(&mut report);
                match result {
                    Ok(value) => {
                        let _ = sender.send(JobMessage::Done {
                            job: job_id,
                            value: Some(value),
                            error: None,
                        });
                    }
                    Err(error) => {
                        let _ = sender.send(JobMessage::Done {
                            job: job_id,
                            value: None,
                            error: Some(error),
                        });
                    }
                }
            })
            .map_err(|error| rquickjs::Error::new_from_js_message("host", "job", error.to_string()))?;

        Ok(())
    }

    /// Вычитать завершения задач и очередную порцию строк процесса.
    ///
    /// Прогресс одной задачи схлопывается до последнего сообщения: это снимок
    /// состояния, а не журнал, поэтому тысяча отчётов не превращается в тысячу
    /// вызовов JS. Строки процесса ограничены порцией `PROCESS_LINES_PER_TICK`,
    /// иначе вывод длинной команды занимает JS-поток целиком и кадровый цикл
    /// перестаёт тикать до самого завершения команды.
    pub fn drain(&self, ctx: &Ctx<'_>) -> Vec<ProcessMessage> {
        let (done, latest_progress): (Vec<(u64, Option<JobValue>, Option<String>)>, HashMap<u64, String>) = {
            let receiver = self.receiver.borrow();
            let mut done = Vec::new();
            let mut latest_progress = HashMap::new();
            for message in receiver.try_iter() {
                match message {
                    JobMessage::Progress { job, payload } => {
                        latest_progress.insert(job, payload);
                    }
                    JobMessage::Done { job, value, error } => done.push((job, value, error)),
                }
            }
            (done, latest_progress)
        };

        // Сначала отдаём последний снимок прогресса. После удаления handles
        // завершённой задачи его уже некуда вызвать, и финальные 100% потерялись
        // бы, если задача успела прислать Done в том же тике.
        for (job, payload) in latest_progress {
            let callback = self
                .handles
                .borrow()
                .get(&job)
                .and_then(|handles| handles.progress.clone());
            if let Some(callback) = callback
                && let Ok(function) = callback.restore(ctx)
            {
                let value = ctx.json_parse(payload).unwrap_or_else(|_| Value::new_undefined(ctx.clone()));
                if let Err(error) = function.call::<_, ()>((value,)) {
                    log::error!("[runtime] progress callback failed: {error}");
                    ctx.catch();
                }
            }
        }

        // Завершения обрабатываем после прогресса, но всегда целиком: операция
        // должна завершиться даже если канал прогресса успел накопить отчёты.
        for (job, value, error) in done {
            let Some(handles) = self.handles.borrow_mut().remove(&job) else {
                continue;
            };
            let resolve = match handles.resolve.restore(ctx) {
                Ok(function) => function,
                Err(error) => {
                    log::error!("[runtime] promise resolve restore failed: {error}");
                    continue;
                }
            };
            let reject = handles.reject.restore(ctx).ok();
            match error {
                Some(message) => {
                    if let Some(reject) = reject
                        && let Err(error) = reject.call::<_, ()>((message,))
                    {
                        log::error!("[runtime] promise reject failed: {error}");
                        ctx.catch();
                    }
                }
                None => {
                    let value = match value {
                        Some(JobValue::Json(json)) => {
                            ctx.json_parse(json).unwrap_or_else(|_| Value::new_undefined(ctx.clone()))
                        }
                        Some(JobValue::Bytes(bytes)) => TypedArray::new(ctx.clone(), bytes)
                            .map(|array| array.into_value())
                            .unwrap_or_else(|_| Value::new_undefined(ctx.clone())),
                        Some(JobValue::Unit) | None => Value::new_undefined(ctx.clone()),
                    };
                    if let Err(error) = resolve.call::<_, ()>((value,)) {
                        log::error!("[runtime] promise resolve failed: {error}");
                        ctx.catch();
                    }
                }
            }
        }

        let mut process_messages = Vec::new();
        {
            let receiver = self.process_receiver.borrow();
            let mut lines = 0usize;
            while let Ok(message) = receiver.try_recv() {
                match message {
                    ProcessMessage::Exit { .. } => process_messages.push(message),
                    ProcessMessage::Line { .. } => {
                        process_messages.push(message);
                        lines += 1;
                        if lines >= PROCESS_LINES_PER_TICK {
                            break;
                        }
                    }
                }
            }
        }

        // Реакции .then() выполняются здесь же, на JS-потоке.
        while ctx.execute_pending_job() {}
        process_messages
    }

    /// Погасить Persistent-ссылки перед уничтожением runtime.
    pub fn clear(&self) {
        self.handles.borrow_mut().clear();
    }

}
