//! Мост `core.streaming.*`: настройки и статистика стриминга для JS.
//! Видеокадры не проходят через JavaScript: клиентский декодер отдаёт кадр
//! напрямую в нативный GPUI-рендерер через `Engine::set_live_image_pixels`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_host::Engine;
use protewine_core::streaming::diagnostics::stream_error;
use protewine_core::streaming::fsr::{FsrFrame, FsrSettings};
use protewine_core::streaming::session::{
    self, ClientConfig, ClientSession, HostConfig, HostSession,
};
use rquickjs::{Ctx, Exception, Function, Object};
use serde::Deserialize;
use serde::Serialize;

struct ClientEntry {
    session: ClientSession,
    target: Arc<Mutex<Option<(u64, u64)>>>,
}

struct StreamingRegistry {
    next_id: u64,
    hosts: HashMap<u64, HostSession>,
    clients: HashMap<u64, ClientEntry>,
}

impl StreamingRegistry {
    fn new() -> Self {
        Self {
            next_id: 1,
            hosts: HashMap::new(),
            clients: HashMap::new(),
        }
    }

    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }
}

fn throw(ctx: &Ctx<'_>, message: String) -> rquickjs::Error {
    Exception::throw_message(ctx, &message)
}

fn id_from(value: f64, op: &str) -> Result<u64, String> {
    if !value.is_finite() || value < 0.0 {
        return Err(format!("{op}: invalid session id"));
    }
    Ok(value as u64)
}

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct QualityRequest {
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    bitrate_kbps: Option<u32>,
    #[serde(default)]
    fps: Option<u32>,
}

pub fn register<'js>(
    ctx: &Ctx<'js>,
    core: &Object<'js>,
    engine: &Arc<Engine>,
) -> rquickjs::Result<()> {
    let object = Object::new(ctx.clone())?;
    let registry = Rc::new(RefCell::new(StreamingRegistry::new()));

    object.set(
        "capabilities",
        Function::new(ctx.clone(), || -> String {
            json(&session::streaming_capabilities())
        })?,
    )?;
    object.set(
        "profiles",
        Function::new(ctx.clone(), || -> String {
            json(&session::streaming_profiles())
        })?,
    )?;

    {
        let registry = registry.clone();
        object.set(
            "hostStart",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, config_json: String| -> rquickjs::Result<f64> {
                    let config: HostConfig = serde_json::from_str(&config_json)
                        .map_err(|error| throw(&ctx, format!("hostStart: {error}")))?;
                    let host = HostSession::start(config)
                        .map_err(|error| throw(&ctx, error))?;
                    let id = registry.borrow_mut().allocate_id();
                    registry.borrow_mut().hosts.insert(id, host);
                    Ok(id as f64)
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "hostStatus",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<String> {
                    let id = id_from(id, "hostStatus").map_err(|e| throw(&ctx, e))?;
                    let registry = registry.borrow();
                    let host = registry
                        .hosts
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "host session not found".to_string()))?;
                    Ok(json(&host.status()))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "hostAccept",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>,
                      id: f64,
                      client_id: String,
                      slot: f64|
                      -> rquickjs::Result<()> {
                    let id = id_from(id, "hostAccept").map_err(|e| throw(&ctx, e))?;
                    let slot = if slot.is_finite() && slot >= 0.0 {
                        if slot > 3.0 {
                            return Err(throw(&ctx, "hostAccept: slot out of range 0..3".to_string()));
                        }
                        Some(slot as u8)
                    } else {
                        None
                    };
                    let registry = registry.borrow();
                    let host = registry
                        .hosts
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "host session not found".to_string()))?;
                    host.accept(&client_id, slot).map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "hostReject",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, client_id: String| -> rquickjs::Result<()> {
                    let id = id_from(id, "hostReject").map_err(|e| throw(&ctx, e))?;
                    let registry = registry.borrow();
                    let host = registry
                        .hosts
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "host session not found".to_string()))?;
                    host.reject(&client_id).map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "hostKick",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, client_id: String| -> rquickjs::Result<()> {
                    let id = id_from(id, "hostKick").map_err(|e| throw(&ctx, e))?;
                    let registry = registry.borrow();
                    let host = registry
                        .hosts
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "host session not found".to_string()))?;
                    host.kick(&client_id).map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "hostReassign",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, client_id: String, slot: f64| -> rquickjs::Result<()> {
                    let id = id_from(id, "hostReassign").map_err(|e| throw(&ctx, e))?;
                    if !slot.is_finite() || slot < 0.0 || slot > 3.0 {
                        return Err(throw(&ctx, "hostReassign: slot out of range 0..3".to_string()));
                    }
                    let registry = registry.borrow();
                    let host = registry
                        .hosts
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "host session not found".to_string()))?;
                    host.reassign(&client_id, slot as u8)
                        .map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "hostNewInvite",
            Function::new(ctx.clone(), move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<String> {
                let id = id_from(id, "hostNewInvite").map_err(|e| throw(&ctx, e))?;
                let registry = registry.borrow();
                let host = registry
                    .hosts
                    .get(&id)
                    .ok_or_else(|| throw(&ctx, "host session not found".to_string()))?;
                host.new_invite_code().map_err(|error| throw(&ctx, error))
            })?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "hostDiagnostics",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, extended: bool| -> rquickjs::Result<()> {
                    let id = id_from(id, "hostDiagnostics").map_err(|e| throw(&ctx, e))?;
                    let registry = registry.borrow();
                    let host = registry
                        .hosts
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "host session not found".to_string()))?;
                    host.set_diagnostics_extended(extended)
                        .map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "hostStop",
            Function::new(ctx.clone(), move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<()> {
                let id = id_from(id, "hostStop").map_err(|e| throw(&ctx, e))?;
                if let Some(host) = registry.borrow_mut().hosts.remove(&id) {
                    host.stop();
                }
                Ok(())
            })?,
        )?;
    }
    {
        let registry = registry.clone();
        let engine = engine.clone();
        object.set(
            "clientStart",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, config_json: String| -> rquickjs::Result<f64> {
                    let config: ClientConfig = serde_json::from_str(&config_json)
                        .map_err(|error| throw(&ctx, format!("clientStart: {error}")))?;
                    let target: Arc<Mutex<Option<(u64, u64)>>> = Arc::new(Mutex::new(None));
                    let target_sink = target.clone();
                    let engine_sink = engine.clone();
                    let sink: session::VideoSink = Box::new(move |frame: FsrFrame| -> bool {
                        let target = match *target_sink
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                        {
                            Some(target) => target,
                            None => return false,
                        };
                        match engine_sink.set_live_image_pixels(
                            target.0,
                            target.1,
                            frame.width,
                            frame.height,
                            frame.data,
                            false,
                        ) {
                            Ok(()) => true,
                            Err(error) => {
                                stream_error("display", &error.message().to_string());
                                false
                            }
                        }
                    });
                    let session = ClientSession::start(config, sink)
                        .map_err(|error| throw(&ctx, error))?;
                    let id = registry.borrow_mut().allocate_id();
                    registry.borrow_mut().clients.insert(
                        id,
                        ClientEntry {
                            session,
                            target,
                        },
                    );
                    Ok(id as f64)
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "clientStatus",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<String> {
                    let id = id_from(id, "clientStatus").map_err(|e| throw(&ctx, e))?;
                    let registry = registry.borrow();
                    let entry = registry
                        .clients
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "client session not found".to_string()))?;
                    Ok(json(&entry.session.status()))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "clientAttachVideo",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>,
                      id: f64,
                      renderer_id: f64,
                      element_id: f64|
                      -> rquickjs::Result<()> {
                    let id = id_from(id, "clientAttachVideo").map_err(|e| throw(&ctx, e))?;
                    if !renderer_id.is_finite()
                        || renderer_id < 0.0
                        || !element_id.is_finite()
                        || element_id < 0.0
                    {
                        return Err(throw(
                            &ctx,
                            "clientAttachVideo: invalid renderer or element id".to_string(),
                        ));
                    }
                    let registry = registry.borrow();
                    let entry = registry
                        .clients
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "client session not found".to_string()))?;
                    *entry
                        .target
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) =
                        Some((renderer_id as u64, element_id as u64));
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "clientSetFsr",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, settings_json: String| -> rquickjs::Result<()> {
                    let id = id_from(id, "clientSetFsr").map_err(|e| throw(&ctx, e))?;
                    let settings: FsrSettings = serde_json::from_str(&settings_json)
                        .map_err(|error| throw(&ctx, format!("clientSetFsr: {error}")))?;
                    let registry = registry.borrow();
                    let entry = registry
                        .clients
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "client session not found".to_string()))?;
                    entry.session.set_fsr(settings).map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "clientSetQuality",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, request_json: String| -> rquickjs::Result<()> {
                    let id = id_from(id, "clientSetQuality").map_err(|e| throw(&ctx, e))?;
                    let request: QualityRequest = serde_json::from_str(&request_json)
                        .map_err(|error| throw(&ctx, format!("clientSetQuality: {error}")))?;
                    let registry = registry.borrow();
                    let entry = registry
                        .clients
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "client session not found".to_string()))?;
                    entry
                        .session
                        .set_quality(request.profile.as_deref(), request.bitrate_kbps, request.fps)
                        .map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "clientSetGamepad",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, device_id: String| -> rquickjs::Result<()> {
                    let id = id_from(id, "clientSetGamepad").map_err(|e| throw(&ctx, e))?;
                    let value = if device_id.trim().is_empty() {
                        None
                    } else {
                        Some(device_id)
                    };
                    let registry = registry.borrow();
                    let entry = registry
                        .clients
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "client session not found".to_string()))?;
                    entry.session.set_gamepad(value).map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "clientSetScreenSize",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, width: f64, height: f64| -> rquickjs::Result<()> {
                    let id = id_from(id, "clientSetScreenSize").map_err(|e| throw(&ctx, e))?;
                    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                        return Err(throw(&ctx, "clientSetScreenSize: invalid size".to_string()));
                    }
                    let registry = registry.borrow();
                    let entry = registry
                        .clients
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "client session not found".to_string()))?;
                    entry
                        .session
                        .set_screen_size(width.round() as u32, height.round() as u32)
                        .map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "clientDiagnostics",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, id: f64, extended: bool| -> rquickjs::Result<()> {
                    let id = id_from(id, "clientDiagnostics").map_err(|e| throw(&ctx, e))?;
                    let registry = registry.borrow();
                    let entry = registry
                        .clients
                        .get(&id)
                        .ok_or_else(|| throw(&ctx, "client session not found".to_string()))?;
                    entry
                        .session
                        .set_diagnostics_extended(extended)
                        .map_err(|error| throw(&ctx, error))
                },
            )?,
        )?;
    }
    {
        let registry = registry.clone();
        object.set(
            "clientStop",
            Function::new(ctx.clone(), move |ctx: Ctx<'_>, id: f64| -> rquickjs::Result<()> {
                let id = id_from(id, "clientStop").map_err(|e| throw(&ctx, e))?;
                if let Some(entry) = registry.borrow_mut().clients.remove(&id) {
                    entry.session.stop();
                }
                Ok(())
            })?,
        )?;
    }

    core.set("streaming", object)?;
    Ok(())
}
