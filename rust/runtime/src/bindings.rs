//! Регистрация `core.*` в QuickJS: диспетчеры операций и процессы.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};

use rquickjs::{
    Ctx, Exception, Function, Object, Persistent, Value,
    function::{Opt, Rest},
};
use serde::de::DeserializeOwned;
use serde_json::Value as Json;

use crate::jobs::{JobValue, Jobs, ProcessMessage};
use crate::Shared;

/// Процесс, запущенный `core.process.spawn`.
pub struct ProcessEntry {
    stdout_buf: String,
    stderr_buf: String,
    stdout_cb: Option<Persistent<Function<'static>>>,
    stderr_cb: Option<Persistent<Function<'static>>>,
    exit_cb: Option<Persistent<Function<'static>>>,
    pending_lines: Vec<(bool, String)>,
    exit_code: Option<Option<i32>>,
    text_waiters: Vec<Persistent<Function<'static>>>,
    wait_waiters: Vec<Persistent<Function<'static>>>,
}

impl ProcessEntry {
    fn new() -> Self {
        Self {
            stdout_buf: String::new(),
            stderr_buf: String::new(),
            stdout_cb: None,
            stderr_cb: None,
            exit_cb: None,
            pending_lines: Vec::new(),
            exit_code: None,
            text_waiters: Vec::new(),
            wait_waiters: Vec::new(),
        }
    }
}

type Work = Box<dyn FnOnce(&mut dyn FnMut(String)) -> std::result::Result<JobValue, String> + Send>;

fn arg(args: &[Json], index: usize, op: &str) -> std::result::Result<Json, String> {
    args.get(index)
        .cloned()
        .ok_or_else(|| format!("{op}: missing argument {index}"))
}

fn arg_str(args: &[Json], index: usize, op: &str) -> std::result::Result<String, String> {
    arg(args, index, op)?
        .as_str()
        .map(|value| value.to_string())
        .ok_or_else(|| format!("{op}: argument {index} must be a string"))
}

fn arg_f64(args: &[Json], index: usize, op: &str) -> std::result::Result<f64, String> {
    arg(args, index, op)?
        .as_f64()
        .ok_or_else(|| format!("{op}: argument {index} must be a number"))
}

fn arg_u32(args: &[Json], index: usize, op: &str) -> std::result::Result<u32, String> {
    let value = arg(args, index, op)?;
    let number = value
        .as_u64()
        .ok_or_else(|| format!("{op}: argument {index} must be an unsigned integer"))?;
    u32::try_from(number).map_err(|_| format!("{op}: argument {index} is out of u32 range"))
}

fn arg_opt<T: DeserializeOwned>(args: &[Json], index: usize, op: &str) -> std::result::Result<T, String> {
    match args.get(index) {
        Some(value) if !value.is_null() => serde_json::from_value(value.clone())
            .map_err(|error| format!("{op}: bad options: {error}")),
        _ => serde_json::from_value(Json::Object(Default::default()))
            .map_err(|error| format!("{op}: options: {error}")),
    }
}

fn json<T: serde::Serialize>(value: &T) -> std::result::Result<String, String> {
    serde_json::to_string(value).map_err(|error| error.to_string())
}

fn unit() -> JobValue {
    JobValue::Unit
}

/// Зарегистрировать диспетчер `core.internal.<name>(op, argsJson, progress?)`.
fn register_dispatcher<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    jobs: &Jobs,
    build: impl Fn(String, Vec<Json>) -> std::result::Result<Work, String> + 'static,
) -> rquickjs::Result<()> {
    let jobs = jobs.clone();
    object.set(
        name,
        Function::new(
            ctx.clone(),
            move |op: String,
                  args_json: String,
                  resolve: Function<'_>,
                  reject: Function<'_>,
                  progress: Opt<Function<'_>>|
                  -> rquickjs::Result<()> {
                let args: Vec<Json> = serde_json::from_str(&args_json).unwrap_or_default();
                let work = build(op.clone(), args).map_err(|error| Exception::throw_message(resolve.ctx(), &error))?;
                let resolve_ctx = resolve.ctx().clone();
                let reject_ctx = reject.ctx().clone();
                let resolve = Persistent::save(&resolve_ctx, resolve);
                let reject = Persistent::save(&reject_ctx, reject);
                let progress = progress.0.map(|function| {
                    let function_ctx = function.ctx().clone();
                    Persistent::save(&function_ctx, function)
                });
                jobs.start(resolve, reject, progress, move |report| work(report))
            },
        )?,
    )
}

pub fn register<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    shared: &Shared,
) -> rquickjs::Result<()> {
    let core = Object::new(ctx.clone())?;
    let internal = Object::new(ctx.clone())?;

    register_fs(ctx, &internal, &shared.jobs)?;
    register_iso(ctx, &internal, &shared.jobs)?;
    register_archive(ctx, &internal, &shared.jobs)?;
    register_net(ctx, &internal, &shared.jobs)?;
    register_image(ctx, &internal, &shared.jobs)?;
    register_text(ctx, &internal, &shared.jobs)?;
    register_link(ctx, &internal, &shared.jobs)?;
    register_hash(ctx, &internal, &shared.jobs)?;
    register_snapshot(ctx, &internal, &shared.jobs)?;
    register_registry(ctx, &internal, &shared.jobs)?;
    register_proxy(ctx, &internal, &shared.jobs)?;
    register_hash_sync(ctx, &core)?;
    register_os(ctx, &internal, &shared.jobs)?;
    register_env(ctx, &internal, &shared.jobs)?;
    register_window(ctx, &internal, &shared.jobs)?;

    core.set("internal", internal)?;
    register_os_sync(ctx, &core)?;
    register_gamepad_sync(ctx, &core)?;
    register_sound_sync(ctx, &core)?;
    register_folders(ctx, &core)?;
    register_env_sync(ctx, &core)?;
    register_sort(ctx, &core)?;
    register_process(ctx, &core, shared)?;
    register_quit(ctx, &core, shared)?;
    crate::streaming::register(ctx, &core, &shared.engine)?;

    globals.set("core", core)?;
    Ok(())
}

fn register_fs<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "fs", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "exists" => {
                let path = arg_str(&args, 0, "fs.exists")?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::fs::exists(&path))?)))
            }
            "stat" => {
                let path = arg_str(&args, 0, "fs.stat")?;
                Box::new(move |_| {
                    protewine_core::fs::stat(&path)
                        .map(|stat| JobValue::Json(json(&stat).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "isDirectory" => {
                let path = arg_str(&args, 0, "fs.isDirectory")?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::fs::is_directory(&path))?)))
            }
            "isFile" => {
                let path = arg_str(&args, 0, "fs.isFile")?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::fs::is_file(&path))?)))
            }
            "isSymbolicLink" => {
                let path = arg_str(&args, 0, "fs.isSymbolicLink")?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::fs::is_symlink(&path))?)))
            }
            "mkdir" => {
                let path = arg_str(&args, 0, "fs.mkdir")?;
                Box::new(move |_| protewine_core::fs::mkdir(&path).map(|()| unit()).map_err(|error| format!("{error:#}")))
            }
            "rm" => {
                let path = arg_str(&args, 0, "fs.rm")?;
                Box::new(move |_| protewine_core::fs::rm(&path).map(|()| unit()).map_err(|error| format!("{error:#}")))
            }
            "chmod" => {
                let path = arg_str(&args, 0, "fs.chmod")?;
                Box::new(move |_| protewine_core::fs::chmod(&path).map(|()| unit()).map_err(|error| format!("{error:#}")))
            }
            "mv" => {
                let from = arg_str(&args, 0, "fs.mv")?;
                let to = arg_str(&args, 1, "fs.mv")?;
                let options: MvOptions = arg_opt(&args, 2, "fs.mv")?;
                Box::new(move |report| {
                    protewine_core::fs::mv(&from, &to, options.overwrite)
                        .map_err(|error| format!("{error:#}"))?;
                    let mut progress = protewine_core::Progress::new("copy").with_bytes(0, 0);
                    progress.success = true;
                    progress.progress = 100.0;
                    report(json(&progress)?);
                    Ok(unit())
                })
            }
            "cp" | "copyTree" => {
                let src = arg_str(&args, 0, "fs.cp")?;
                let dest = arg_str(&args, 1, "fs.cp")?;
                let options: CopyOptions = arg_opt(&args, 2, "fs.cp")?;
                Box::new(move |report| {
                    let copy = protewine_core::fs::CopyOptions {
                        overwrite: options.overwrite,
                        follow: options.follow,
                        link: options.link,
                        recursive: options.recursive.unwrap_or(true),
                    };
                    let mut on_progress = |progress: protewine_core::Progress| {
                        if let Ok(payload) = json(&progress) {
                            report(payload);
                        }
                    };
                    protewine_core::fs::cp(&src, &dest, &copy, &mut on_progress)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "glob" => {
                let pattern = arg_str(&args, 0, "fs.glob")?;
                Box::new(move |_| {
                    protewine_core::fs::glob(&pattern)
                        .map(|paths| JobValue::Json(json(&paths).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "walk" => {
                let path = arg_str(&args, 0, "fs.walk")?;
                let options: protewine_core::fs::WalkOptions = arg_opt(&args, 1, "fs.walk")?;
                Box::new(move |_| {
                    protewine_core::fs::walk(&path, &options)
                        .map(|entries| JobValue::Json(json(&entries).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "readDir" => {
                let path = arg_str(&args, 0, "fs.readDir")?;
                Box::new(move |_| {
                    protewine_core::fs::read_dir(&path)
                        .map(|names| JobValue::Json(json(&names).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "readFile" => {
                let path = arg_str(&args, 0, "fs.readFile")?;
                Box::new(move |_| {
                    protewine_core::fs::read_file_text(&path)
                        .map(|text| JobValue::Json(json(&text).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "readFileBytes" => {
                let path = arg_str(&args, 0, "fs.readFileBytes")?;
                Box::new(move |_| {
                    protewine_core::fs::read_file_bytes(&path)
                        .map(JobValue::Bytes)
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "saveFileText" => {
                let path = arg_str(&args, 0, "fs.saveFileText")?;
                let text = arg_str(&args, 1, "fs.saveFileText")?;
                Box::new(move |_| {
                    protewine_core::fs::save_file(&path, text.as_bytes())
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "saveFileBytes" => {
                let path = arg_str(&args, 0, "fs.saveFileBytes")?;
                let bytes = decode_base64(&arg_str(&args, 1, "fs.saveFileBytes")?)?;
                Box::new(move |_| {
                    protewine_core::fs::save_file(&path, &bytes)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "appendFileText" => {
                let path = arg_str(&args, 0, "fs.appendFileText")?;
                let text = arg_str(&args, 1, "fs.appendFileText")?;
                Box::new(move |_| {
                    protewine_core::fs::append_file(&path, text.as_bytes())
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "appendFileBytes" => {
                let path = arg_str(&args, 0, "fs.appendFileBytes")?;
                let bytes = decode_base64(&arg_str(&args, 1, "fs.appendFileBytes")?)?;
                Box::new(move |_| {
                    protewine_core::fs::append_file(&path, &bytes)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "realpath" => {
                let path = arg_str(&args, 0, "fs.realpath")?;
                Box::new(move |_| {
                    protewine_core::fs::realpath(&path)
                        .map(|resolved| JobValue::Json(json(&resolved).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "readlink" => {
                let path = arg_str(&args, 0, "fs.readlink")?;
                Box::new(move |_| {
                    protewine_core::fs::readlink(&path)
                        .map(|link| JobValue::Json(json(&link).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "ln" => {
                let src = arg_str(&args, 0, "fs.ln")?;
                let link = arg_str(&args, 1, "fs.ln")?;
                Box::new(move |_| {
                    protewine_core::fs::ln(&src, &link)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "md5" => {
                let path = arg_str(&args, 0, "fs.md5")?;
                Box::new(move |_| {
                    protewine_core::fs::md5(&path)
                        .map(|hash| JobValue::Json(json(&hash).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "analyze" => {
                let path = arg_str(&args, 0, "fs.analyze")?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::fs::analyze(&path))?)))
            }
            "touch" => {
                let path = arg_str(&args, 0, "fs.touch")?;
                Box::new(move |_| protewine_core::fs::touch(&path).map(|()| unit()).map_err(|error| format!("{error:#}")))
            }
            "tmpDir" => Box::new(move |_| {
                Ok(JobValue::Json(json(&protewine_core::fs::tmp_dir()).unwrap_or_default()))
            }),
            other => return Err(format!("unknown fs operation {other}")),
        };
        Ok(work)
    })
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct CopyOptions {
    overwrite: bool,
    follow: bool,
    link: bool,
    recursive: Option<bool>,
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct MvOptions {
    overwrite: bool,
}

fn register_iso<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "iso", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "mount" => {
                let image = arg_str(&args, 0, "iso.mount")?;
                let mountpoint = arg_str(&args, 1, "iso.mount")?;
                Box::new(move |_| {
                    protewine_core::fuse_iso::mount_image(&image, &mountpoint)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "unmount" => {
                let mountpoint = arg_str(&args, 0, "iso.unmount")?;
                Box::new(move |_| {
                    protewine_core::fuse_iso::unmount_image(&mountpoint)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "isMounted" => {
                let mountpoint = arg_str(&args, 0, "iso.isMounted")?;
                Box::new(move |_| {
                    let mounted = protewine_core::fuse_iso::is_mounted(&mountpoint);
                    Ok(JobValue::Json(json(&mounted).unwrap_or_default()))
                })
            }
            other => return Err(format!("unknown iso operation {other}")),
        };
        Ok(work)
    })
}

fn register_archive<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "archive", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "extract" => {
                let path = arg_str(&args, 0, "archive.extract")?;
                let dest = arg_str(&args, 1, "archive.extract")?;
                Box::new(move |report| {
                    let mut on_progress = |progress: protewine_core::Progress| {
                        if let Ok(payload) = json(&progress) {
                            report(payload);
                        }
                    };
                    protewine_core::archive::extract(&path, &dest, &mut on_progress)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "pack" => {
                let dir = arg_str(&args, 0, "archive.pack")?;
                let dest = arg_str(&args, 1, "archive.pack")?;
                Box::new(move |report| {
                    let mut on_progress = |progress: protewine_core::Progress| {
                        if let Ok(payload) = json(&progress) {
                            report(payload);
                        }
                    };
                    protewine_core::archive::pack(&dir, &dest, &mut on_progress)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "isNative" => {
                let path = arg_str(&args, 0, "archive.isNative")?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::archive::is_native_archive(&path))?)))
            }
            "list" => {
                let path = arg_str(&args, 0, "archive.list")?;
                Box::new(move |_| {
                    protewine_core::archive::list(&path)
                        .map(|entries| JobValue::Json(json(&entries).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "readEntry" => {
                let path = arg_str(&args, 0, "archive.readEntry")?;
                let entry = arg_str(&args, 1, "archive.readEntry")?;
                Box::new(move |_| {
                    protewine_core::archive::read_entry(&path, &entry)
                        .map(JobValue::Bytes)
                        .map_err(|error| format!("{error:#}"))
                })
            }
            other => return Err(format!("unknown archive operation {other}")),
        };
        Ok(work)
    })
}

fn register_net<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "net", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "fetch" => {
                let url = arg_str(&args, 0, "net.fetch")?;
                let options: FetchOptions = arg_opt(&args, 1, "net.fetch")?;
                Box::new(move |_| {
                    let options = protewine_core::net::FetchOptions {
                        method: options.method.unwrap_or_default(),
                        headers: options.headers.unwrap_or_default(),
                        body: options.body.map(|body| decode_base64(&body).unwrap_or_default()),
                        ignore_cert: options.ignore_cert.unwrap_or(false),
                    };
                    protewine_core::net::fetch(&url, &options)
                        .map(|response| JobValue::Json(json(&response).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "download" => {
                let url = arg_str(&args, 0, "net.download")?;
                let dest = arg_str(&args, 1, "net.download")?;
                let options: DownloadOptions = arg_opt(&args, 2, "net.download")?;
                Box::new(move |report| {
                    let mut on_progress = |progress: protewine_core::Progress| {
                        if let Ok(payload) = json(&progress) {
                            report(payload);
                        }
                    };
                    protewine_core::net::download(
                        &url,
                        &dest,
                        options.md5.as_deref(),
                        options.ignore_cert.unwrap_or(false),
                        &mut on_progress,
                    )
                    .map(|()| unit())
                    .map_err(|error| format!("{error:#}"))
                })
            }
            "upload" => {
                let url = arg_str(&args, 0, "net.upload")?;
                let field = arg_str(&args, 1, "net.upload")?;
                let path = arg_str(&args, 2, "net.upload")?;
                let content_type = arg_str(&args, 3, "net.upload")?;
                Box::new(move |_| {
                    protewine_core::net::upload(&url, &field, &path, &content_type, false)
                        .map(|ok| JobValue::Json(json(&ok).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "isConnected" => Box::new(move |_| {
                Ok(JobValue::Json(json(&protewine_core::net::is_connected()).unwrap_or_default()))
            }),
            "setDownloadLimit" => {
                let limit = arg_f64(&args, 0, "net.setDownloadLimit")?;
                Box::new(move |_| {
                    protewine_core::net::set_download_limit(limit.max(0.0) as u64);
                    Ok(unit())
                })
            }
            "steamList" => {
                let apps = arg(&args, 0, "net.steamList")?
                    .as_array()
                    .ok_or_else(|| "net.steamList: argument 0 must be an array".to_string())?
                    .iter()
                    .map(|value| {
                        let number = value.as_u64().ok_or_else(|| "net.steamList: app id must be an integer".to_string())?;
                        u32::try_from(number).map_err(|_| "net.steamList: app id is out of u32 range".to_string())
                    })
                    .collect::<std::result::Result<Vec<u32>, String>>()?;
                if apps.is_empty() {
                    return Err("net.steamList: app id list is empty".to_string());
                }
                Box::new(move |_| {
                    protewine_core::steam::list(&apps)
                        .map(|builds| JobValue::Json(json(&builds).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "steamInstall" => {
                let app_id = arg_u32(&args, 0, "net.steamInstall")?;
                let branch = arg_str(&args, 1, "net.steamInstall")?;
                let dest = arg_str(&args, 2, "net.steamInstall")?;
                let temp = arg_str(&args, 3, "net.steamInstall")?;
                Box::new(move |report| {
                    let mut on_progress = |progress: protewine_core::Progress| {
                        if let Ok(payload) = json(&progress) {
                            report(payload);
                        }
                    };
                    protewine_core::steam::install(app_id, &branch, &dest, &temp, &mut on_progress)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            other => return Err(format!("unknown net operation {other}")),
        };
        Ok(work)
    })
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct FetchOptions {
    method: Option<String>,
    headers: Option<HashMap<String, String>>,
    body: Option<String>,
    ignore_cert: Option<bool>,
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct DownloadOptions {
    md5: Option<String>,
    ignore_cert: Option<bool>,
}

fn register_proxy<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "proxy", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "start" => {
                let options: protewine_core::proxy::StartOptions = arg_opt(&args, 0, "proxy.start")?;
                Box::new(move |_| {
                    protewine_core::proxy::start(options)
                        .map(|status: protewine_core::proxy::Status| JobValue::Json(json(&status).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "stop" => Box::new(|_| {
                protewine_core::proxy::stop();
                Ok(JobValue::Json(json(&protewine_core::proxy::status()).unwrap_or_default()))
            }),
            "status" => Box::new(|_| {
                Ok(JobValue::Json(json(&protewine_core::proxy::status()).unwrap_or_default()))
            }),
            "ensure" => {
                let target = arg_str(&args, 0, "proxy.ensure")?;
                let wait_ms = args.get(1).and_then(Json::as_u64).unwrap_or(0);
                Box::new(move |_| {
                    let report: protewine_core::proxy::EnsureReport =
                        protewine_core::proxy::ensure(&target, wait_ms);
                    Ok(JobValue::Json(json(&report).unwrap_or_default()))
                })
            }
            "route" => {
                let url = arg_str(&args, 0, "proxy.route")?;
                Box::new(move |_| {
                    Ok(JobValue::Json(json(&protewine_core::proxy::route_for_url(&url).as_str()).unwrap_or_default()))
                })
            }
            "env" => Box::new(|_| {
                Ok(JobValue::Json(json(&protewine_core::proxy::env_report()).unwrap_or_default()))
            }),
            other => return Err(format!("unknown proxy operation {other}")),
        };
        Ok(work)
    })
}

fn register_image<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "image", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "decode" => {
                let bytes = decode_base64(&arg_str(&args, 0, "image.decode")?)?;
                Box::new(move |_| {
                    protewine_core::image::decode(&bytes)
                        .map(|image| {
                            JobValue::Json(json(&serde_json::json!({
                                "width": image.width,
                                "height": image.height,
                                "rgba": protewine_core::text::base64_encode(&image.rgba),
                            })).unwrap_or_default())
                        })
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "resize" => {
                let src = arg_str(&args, 0, "image.resize")?;
                let dest = arg_str(&args, 1, "image.resize")?;
                let width = args.get(2).and_then(Json::as_f64).map(|value| value as u32);
                let height = args.get(3).and_then(Json::as_f64).map(|value| value as u32);
                Box::new(move |_| {
                    protewine_core::image::resize(&src, &dest, width, height)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "toJpeg" => {
                let src = arg_str(&args, 0, "image.toJpeg")?;
                let dest = arg_str(&args, 1, "image.toJpeg")?;
                let quality = args.get(2).and_then(Json::as_f64).unwrap_or(80.0) as u8;
                Box::new(move |_| {
                    protewine_core::image::to_jpeg(&src, &dest, quality)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "encodePng" => {
                let width = arg_f64(&args, 0, "image.encodePng")? as u32;
                let height = arg_f64(&args, 1, "image.encodePng")? as u32;
                let rgba = decode_base64(&arg_str(&args, 2, "image.encodePng")?)?;
                Box::new(move |_| {
                    protewine_core::image::encode_png(width, height, &rgba)
                        .map(JobValue::Bytes)
                        .map_err(|error| format!("{error:#}"))
                })
            }
            other => return Err(format!("unknown image operation {other}")),
        };
        Ok(work)
    })
}

fn register_text<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "text", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "decode" => {
                let bytes = decode_base64(&arg_str(&args, 0, "text.decode")?)?;
                let encoding = args.get(1).and_then(Json::as_str).map(|value| value.to_string());
                Box::new(move |_| {
                    Ok(JobValue::Json(json(&protewine_core::text::decode(&bytes, encoding.as_deref())).unwrap_or_default()))
                })
            }
            "encode" => {
                let text = arg_str(&args, 0, "text.encode")?;
                let encoding = args.get(1).and_then(Json::as_str).map(|value| value.to_string());
                Box::new(move |_| {
                    Ok(JobValue::Bytes(protewine_core::text::encode(&text, encoding.as_deref())))
                })
            }
            "base64Encode" => {
                let bytes = decode_base64(&arg_str(&args, 0, "text.base64Encode")?)?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::text::base64_encode(&bytes)).unwrap_or_default())))
            }
            "base64Decode" => {
                let text = arg_str(&args, 0, "text.base64Decode")?;
                Box::new(move |_| Ok(JobValue::Bytes(protewine_core::text::base64_decode(&text))))
            }
            "isUtf16" => {
                let bytes = decode_base64(&arg_str(&args, 0, "text.isUtf16")?)?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::text::is_utf16(&bytes))?)))
            }
            "isUtf8" => {
                let bytes = decode_base64(&arg_str(&args, 0, "text.isUtf8")?)?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::text::is_utf8(&bytes))?)))
            }
            other => return Err(format!("unknown text operation {other}")),
        };
        Ok(work)
    })
}

/// `core.link.parse(path, encoding?)` — разбор Windows `.lnk` в UTF-8.
fn register_link<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "link", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "parse" => {
                let path = arg_str(&args, 0, "link.parse")?;
                let encoding = args.get(1).and_then(Json::as_str).map(|value| value.to_string());
                Box::new(move |_| {
                    protewine_core::lnk::parse_file(&path, encoding.as_deref())
                        .map(|info| JobValue::Json(json(&info).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            other => return Err(format!("unknown link operation {other}")),
        };
        Ok(work)
    })
}

fn register_hash<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "hash", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "md5Text" => {
                let text = arg_str(&args, 0, "hash.md5Text")?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::hash::md5_bytes(text.as_bytes())).unwrap_or_default())))
            }
            "md5Bytes" => {
                let bytes = decode_base64(&arg_str(&args, 0, "hash.md5Bytes")?)?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::hash::md5_bytes(&bytes)).unwrap_or_default())))
            }
            "md5File" => {
                let path = arg_str(&args, 0, "hash.md5File")?;
                Box::new(move |_| {
                    protewine_core::hash::md5_file(&path)
                        .map(|hash| JobValue::Json(json(&hash).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "sha256Text" => {
                let text = arg_str(&args, 0, "hash.sha256Text")?;
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::hash::sha256_bytes(text.as_bytes())).unwrap_or_default())))
            }
            "sha256File" => {
                let path = arg_str(&args, 0, "hash.sha256File")?;
                Box::new(move |_| {
                    protewine_core::hash::sha256_file(&path)
                        .map(|hash| JobValue::Json(json(&hash).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            other => return Err(format!("unknown hash operation {other}")),
        };
        Ok(work)
    })
}

fn register_snapshot<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "snapshot", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "collect" => {
                let options: protewine_core::snapshot::CollectOptions = arg_opt(&args, 0, "snapshot.collect")?;
                Box::new(move |_| {
                    protewine_core::snapshot::collect(&options)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            "buildLayer" => {
                let options: protewine_core::snapshot::LayerOptions = arg_opt(&args, 0, "snapshot.buildLayer")?;
                Box::new(move |_| {
                    let report = protewine_core::snapshot::build_layer(&options)
                        .map_err(|error| format!("{error:#}"))?;
                    Ok(JobValue::Json(json(&report)?))
                })
            }
            other => return Err(format!("unknown snapshot operation {other}")),
        };
        Ok(work)
    })
}

/// `core.internal.registry.*` — импорт `.reg` в файлы реестра prefix и
/// экспорт в формате `regedit /E`, без запуска Wine.
fn register_registry<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "registry", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "apply" => {
                let options: protewine_core::registry::ApplyOptions = arg_opt(&args, 0, "registry.apply")?;
                Box::new(move |_| {
                    let report = protewine_core::registry::apply(&options)
                        .map_err(|error| format!("{error:#}"))?;
                    Ok(JobValue::Json(json(&report)?))
                })
            }
            "export" => {
                let options: protewine_core::registry::ExportOptions = arg_opt(&args, 0, "registry.export")?;
                Box::new(move |_| {
                    let report = protewine_core::registry::export(&options)
                        .map_err(|error| format!("{error:#}"))?;
                    Ok(JobValue::Json(json(&report)?))
                })
            }
            "query" => {
                let options: protewine_core::registry::QueryOptions = arg_opt(&args, 0, "registry.query")?;
                Box::new(move |_| {
                    let report = protewine_core::registry::query(&options)
                        .map_err(|error| format!("{error:#}"))?;
                    Ok(JobValue::Json(json(&report)?))
                })
            }
            other => return Err(format!("unknown registry operation {other}")),
        };
        Ok(work)
    })
}

fn register_hash_sync<'js>(ctx: &Ctx<'js>, core: &Object<'js>) -> rquickjs::Result<()> {
    let hash = Object::new(ctx.clone())?;
    hash.set("md5Text", Function::new(ctx.clone(), |text: String| {
        protewine_core::hash::md5_bytes(text.as_bytes())
    })?)?;
    hash.set("md5Bytes", Function::new(ctx.clone(), |bytes_base64: String| {
        let bytes = decode_base64(&bytes_base64).unwrap_or_default();
        protewine_core::hash::md5_bytes(&bytes)
    })?)?;
    hash.set("sha256Text", Function::new(ctx.clone(), |text: String| {
        protewine_core::hash::sha256_bytes(text.as_bytes())
    })?)?;
    core.set("hash", hash)?;
    Ok(())
}

fn register_os<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "os", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "getMachineId" => Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::os::machine_id()).unwrap_or_default()))),
            "getDistId" => Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::os::dist_id()).unwrap_or_default()))),
            "getMemoryTotal" => Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::os::memory_info().total_bytes)?))),
            "getMemoryUsed" => Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::os::memory_info().used_bytes)?))),
            "getMemoryProcessUsage" => Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::os::process_memory())?))),
            "getStorageTotal" => {
                let path = args.first().and_then(Json::as_str).unwrap_or("/").to_string();
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::os::storage_info(&path).total_bytes)?)))
            }
            "getStorageUsed" => {
                let path = args.first().and_then(Json::as_str).unwrap_or("/").to_string();
                Box::new(move |_| Ok(JobValue::Json(json(&protewine_core::os::storage_info(&path).used_bytes)?)))
            }
            other => return Err(format!("unknown os operation {other}")),
        };
        Ok(work)
    })
}

fn register_env<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "env", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "load" => {
                let path = arg_str(&args, 0, "env.load")?;
                Box::new(move |_| {
                    protewine_core::os::load_env(&path)
                        .map(|()| unit())
                        .map_err(|error| format!("{error:#}"))
                })
            }
            other => return Err(format!("unknown env operation {other}")),
        };
        Ok(work)
    })
}

/// `core.window.list()` — baseline видимых окон до запуска;
/// `core.window.forProcessTree(pid, executable?, ignoredIds)` — окна игры.
fn register_window<'js>(ctx: &Ctx<'js>, internal: &Object<'js>, jobs: &Jobs) -> rquickjs::Result<()> {
    register_dispatcher(ctx, internal, "window", jobs, |op, args| {
        let work: Work = match op.as_str() {
            "list" => Box::new(|_| {
                protewine_core::window::snapshot()
                    .map(|windows| JobValue::Json(json(&windows).unwrap_or_default()))
                    .map_err(|error| format!("{error:#}"))
            }),
            "forProcessTree" => {
                let pid = arg(&args, 0, "window.forProcessTree")?
                    .as_u64()
                    .ok_or_else(|| "window.forProcessTree: pid must be a number".to_string())? as u32;
                let executable: Option<String> = args
                    .get(1)
                    .and_then(|value| value.as_str())
                    .map(|value| value.to_string());
                let ignored: Vec<u32> = args
                    .get(2)
                    .and_then(|value| value.as_array())
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(|value| value.as_u64().map(|pid| pid as u32))
                            .collect()
                    })
                    .unwrap_or_default();

                Box::new(move |_| {
                    protewine_core::window::for_process_tree(pid, executable.as_deref(), &ignored)
                        .map(|windows| JobValue::Json(json(&windows).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            }
            other => return Err(format!("window: unknown operation {other}")),
        };
        Ok(work)
    })
}

/// Синхронный `core.gamepad`: опрос evdev каждые ~20 ms не должен создавать
/// worker-поток на каждый вызов. JSON разбирает прелюдия.
fn register_gamepad_sync<'js>(ctx: &Ctx<'js>, core: &Object<'js>) -> rquickjs::Result<()> {
    let gamepad = Object::new(ctx.clone())?;

    gamepad.set(
        "connect",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'_>, profiles_dir: String| -> rquickjs::Result<String> {
                protewine_core::gamepad::connect(&profiles_dir)
                    .map(|report| {
                        serde_json::to_string(&report)
                            .unwrap_or_else(|_| "{\"devices\":[]}".to_string())
                    })
                    .map_err(|error| Exception::throw_message(&ctx, &format!("{error:#}")))
            },
        )?,
    )?;
    gamepad.set(
        "disconnect",
        Function::new(ctx.clone(), |ctx: Ctx<'_>| -> rquickjs::Result<String> {
            let devices = protewine_core::gamepad::disconnect();
            serde_json::to_string(&devices)
                .map_err(|error| Exception::throw_message(&ctx, &error.to_string()))
        })?,
    )?;
    gamepad.set(
        "poll",
        Function::new(ctx.clone(), |ctx: Ctx<'_>| -> rquickjs::Result<String> {
            let report = protewine_core::gamepad::poll();
            serde_json::to_string(&report)
                .map_err(|error| Exception::throw_message(&ctx, &error.to_string()))
        })?,
    )?;
    gamepad.set(
        "reloadProfiles",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'_>, profiles_dir: String| -> rquickjs::Result<u32> {
                protewine_core::gamepad::reload_profiles(&profiles_dir)
                    .map_err(|error| Exception::throw_message(&ctx, &format!("{error:#}")))
            },
        )?,
    )?;
    gamepad.set(
        "setMapping",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'_>, json: String| -> rquickjs::Result<()> {
                protewine_core::gamepad::set_mapping(&json)
                    .map_err(|error| Exception::throw_message(&ctx, &format!("{error:#}")))
            },
        )?,
    )?;
    gamepad.set(
        "describe",
        Function::new(ctx.clone(), |ctx: Ctx<'_>| -> rquickjs::Result<String> {
            let report = protewine_core::gamepad::describe();
            serde_json::to_string(&report)
                .map_err(|error| Exception::throw_message(&ctx, &error.to_string()))
        })?,
    )?;
    gamepad.set(
        "captureStart",
        Function::new(
            ctx.clone(),
            |action: Opt<String>, device_key: Opt<String>| {
                protewine_core::gamepad::capture_start(
                    action.0.as_deref(),
                    device_key.0.as_deref(),
                )
            },
        )?,
    )?;
    gamepad.set(
        "captureCancel",
        Function::new(ctx.clone(), || protewine_core::gamepad::capture_cancel())?,
    )?;

    core.set("gamepad", gamepad)?;
    Ok(())
}

/// Синхронный `core.sound.play(kind, volume?)`: постановка звука в очередь
/// фонового аудио-потока, без блокировки JS-потока.
fn register_sound_sync<'js>(ctx: &Ctx<'js>, core: &Object<'js>) -> rquickjs::Result<()> {
    let sound = Object::new(ctx.clone())?;
    sound.set(
        "play",
        Function::new(
            ctx.clone(),
            |kind: String, volume: Opt<f64>| -> bool {
                let volume = volume
                    .0
                    .unwrap_or(protewine_core::sound::DEFAULT_VOLUME as f64) as f32;
                protewine_core::sound::play(&kind, volume)
            },
        )?,
    )?;
    core.set("sound", sound)?;
    Ok(())
}

fn register_os_sync<'js>(ctx: &Ctx<'js>, core: &Object<'js>) -> rquickjs::Result<()> {
    let os = Object::new(ctx.clone())?;
    os.set("getOSFamily", Function::new(ctx.clone(), || protewine_core::os::get_os_family())?)?;
    os.set("getArch", Function::new(ctx.clone(), || protewine_core::os::get_arch())?)?;
    os.set("getPid", Function::new(ctx.clone(), || protewine_core::os::get_pid())?)?;
    os.set("getDistId", Function::new(ctx.clone(), || protewine_core::os::dist_id())?)?;
    os.set("getMemoryTotal", Function::new(ctx.clone(), || protewine_core::os::memory_info().total_bytes)?)?;
    os.set("getMemoryUsed", Function::new(ctx.clone(), || protewine_core::os::memory_info().used_bytes)?)?;
    os.set("getStorageTotal", Function::new(ctx.clone(), |path: Opt<String>| {
        protewine_core::os::storage_info(path.0.as_deref().unwrap_or("/")).total_bytes
    })?)?;
    os.set("getStorageUsed", Function::new(ctx.clone(), |path: Opt<String>| {
        protewine_core::os::storage_info(path.0.as_deref().unwrap_or("/")).used_bytes
    })?)?;
    os.set("runGc", Function::new(ctx.clone(), |ctx: Ctx<'_>| ctx.run_gc())?)?;
    os.set("getArgv", Function::new(ctx.clone(), || -> Vec<String> {
        std::env::args().collect()
    })?)?;
    os.set("getExecPath", Function::new(ctx.clone(), || -> String {
        std::env::current_exe()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
    })?)?;

    // Корневые алиасы из core.d.ts.
    for name in ["getOSFamily", "getArch", "getPid", "getDistId", "getMemoryTotal", "getMemoryUsed", "getStorageTotal", "getStorageUsed", "runGc", "getArgv", "getExecPath"] {
        let function: Function<'js> = os.get(name)?;
        core.set(name, function)?;
    }
    core.set("os", os)?;
    Ok(())
}

fn register_folders<'js>(ctx: &Ctx<'js>, core: &Object<'js>) -> rquickjs::Result<()> {
    let folders = Object::new(ctx.clone())?;
    folders.set("getRoot", Function::new(ctx.clone(), || protewine_core::os::folders().root)?)?;
    folders.set("getCwd", Function::new(ctx.clone(), || protewine_core::os::folders().cwd)?)?;
    folders.set("getHome", Function::new(ctx.clone(), || protewine_core::os::folders().home)?)?;
    folders.set("getExecPath", Function::new(ctx.clone(), || protewine_core::os::folders().exec_path)?)?;
    folders.set("getStartFile", Function::new(ctx.clone(), || protewine_core::os::folders().start_file)?)?;
    folders.set("getArguments", Function::new(ctx.clone(), || {
        serde_json::to_string(&protewine_core::os::folders().args).unwrap_or_else(|_| "[]".to_string())
    })?)?;
    core.set("folders", folders)?;
    Ok(())
}

fn register_env_sync<'js>(ctx: &Ctx<'js>, core: &Object<'js>) -> rquickjs::Result<()> {
    let env = Object::new(ctx.clone())?;
    env.set("get", Function::new(ctx.clone(), |name: String| -> Option<String> { protewine_core::os::env_get(&name) })?)?;
    env.set("exists", Function::new(ctx.clone(), |name: String| protewine_core::os::env_exists(&name))?)?;
    env.set("set", Function::new(ctx.clone(), |name: String, value: String| {
        protewine_core::os::env_set(&name, &value)
    })?)?;
    core.set("env", env)?;
    Ok(())
}

fn register_sort<'js>(ctx: &Ctx<'js>, core: &Object<'js>) -> rquickjs::Result<()> {
    let sort = Object::new(ctx.clone())?;
    sort.set("naturalCompare", Function::new(ctx.clone(), |left: String, right: String| -> i32 {
        match protewine_core::sort::natural_compare(&left, &right) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        }
    })?)?;
    core.set("sort", sort)?;
    Ok(())
}

fn register_quit<'js>(ctx: &Ctx<'js>, core: &Object<'js>, shared: &Shared) -> rquickjs::Result<()> {
    let shared = shared.clone();
    core.set(
        "quit",
        Function::new(ctx.clone(), move |code: Rest<Value<'_>>| {
            let code = code.0.first().and_then(Value::as_int).unwrap_or(0);
            shared.quit_code.store(code, std::sync::atomic::Ordering::Release);
            shared.quit_requested.store(true, std::sync::atomic::Ordering::Release);
        })?,
    )?;
    Ok(())
}

/// Читает строки процесса побайтово: невалидные UTF-8 байты заменяются
/// U+FFFD (`from_utf8_lossy`), но поток не обрывается (в отличие от
/// `BufRead::lines()`, который на ошибке декодирования терял все следующие
/// строки).
fn spawn_process_reader<R>(reader: R, handle: u64, stdout: bool, sender: std::sync::mpsc::Sender<ProcessMessage>)
where
    R: std::io::Read + Send + 'static,
{
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) => break,
                Ok(_) => {
                    if buffer.last() == Some(&b'\n') {
                        buffer.pop();
                        if buffer.last() == Some(&b'\r') {
                            buffer.pop();
                        }
                    }
                    let line = String::from_utf8_lossy(&buffer).into_owned();
                    if sender.send(ProcessMessage::Line { handle, stdout, line }).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn register_process<'js>(ctx: &Ctx<'js>, core: &Object<'js>, shared: &Shared) -> rquickjs::Result<()> {
    let process = Object::new(ctx.clone())?;

    // spawn — синхронный старт процесса (быстрый); Promise создаёт прелюдия.
    {
        let shared = shared.clone();
        process.set(
            "spawn",
            Function::new(
                ctx.clone(),
                move |cmd: String,
                      args_json: String,
                      options_json: String,
                      resolve: Function<'_>,
                      reject: Function<'_>|
                      -> rquickjs::Result<()> {
                    let args: Vec<String> = serde_json::from_str(&args_json).unwrap_or_default();
                    let options: SpawnOptionsJson = serde_json::from_str(&options_json).unwrap_or_default();
                    let mut env: HashMap<String, String> = options.env.unwrap_or_default();
                    // Весь трафик внешних программ идёт через локальный SOCKS5;
                    // явные прокси-переменные вызывающего не перетираются.
                    protewine_core::proxy::inject_env(&mut env);
                    let options = protewine_core::process::SpawnOptions {
                        cwd: options.cwd,
                        env,
                        shell: options.shell.unwrap_or(false),
                        detached: options.detached.unwrap_or(true),
                        pdeathsig: options.pdeathsig.unwrap_or(false),
                    };
                    let spawned = match protewine_core::process::spawn(&cmd, &args, &options) {
                        Ok(spawned) => spawned,
                        Err(error) => {
                            let _ = reject.call::<_, ()>((format!("{error:#}"),));
                            return Ok(());
                        }
                    };
                    let handle = shared.next_process.get() + 1;
                    shared.next_process.set(handle);
                    let pid = spawned.pid;
                    let pgid = spawned.pgid;
                    let mut child = spawned.child;
                    let stdout = child.stdout.take();
                    let stderr = child.stderr.take();
                    let sender = shared.jobs.process_sender();

                    if let Some(stdout) = stdout {
                        spawn_process_reader(stdout, handle, true, sender.clone());
                    }
                    if let Some(stderr) = stderr {
                        spawn_process_reader(stderr, handle, false, sender.clone());
                    }
                    std::thread::spawn(move || {
                        let code = child.wait().ok().and_then(|status| status.code());
                        let _ = sender.send(ProcessMessage::Exit { handle, code });
                    });

                    shared
                        .processes
                        .borrow_mut()
                        .insert(handle, ProcessEntry::new());
                    let payload = serde_json::json!({ "id": handle, "pid": pid, "gid": pgid }).to_string();
                    let resolve_ctx = resolve.ctx().clone();
                    let value = resolve_ctx
                        .json_parse(payload)
                        .unwrap_or_else(|_| Value::new_undefined(resolve_ctx.clone()));
                    if let Err(error) = resolve.call::<_, ()>((value,)) {
                        let _ = reject.call::<_, ()>((format!("{error}"),));
                    }
                    while resolve_ctx.execute_pending_job() {}
                    Ok(())
                },
            )?,
        )?;
    }

    // Колбэки процесса.
    {
        let shared_for_stdout = shared.clone();
        process.set(
            "onStdout",
            Function::new(ctx.clone(), move |handle: f64, callback: Function<'_>| -> rquickjs::Result<()> {
                register_process_callback(&shared_for_stdout, handle as u64, true, callback)
            })?,
        )?;
        let shared_for_stderr = shared.clone();
        process.set(
            "onStderr",
            Function::new(ctx.clone(), move |handle: f64, callback: Function<'_>| -> rquickjs::Result<()> {
                register_process_callback(&shared_for_stderr, handle as u64, false, callback)
            })?,
        )?;
        let shared_for_exit = shared.clone();
        process.set(
            "onExit",
            Function::new(ctx.clone(), move |handle: f64, callback: Function<'_>| -> rquickjs::Result<()> {
                let handle = handle as u64;
                let callback_ctx = callback.ctx().clone();
                let persistent = Persistent::save(&callback_ctx, callback);
                let mut processes = shared_for_exit.processes.borrow_mut();
                let Some(entry) = processes.get_mut(&handle) else {
                    return Err(Exception::throw_message(&callback_ctx, "unknown process handle"));
                };
                entry.exit_cb = Some(persistent);
                if let Some(code) = entry.exit_code
                    && let Some(callback) = entry.exit_cb.clone()
                    && let Ok(function) = callback.restore(&callback_ctx)
                {
                    let value = match code {
                        Some(code) => callback_ctx
                            .json_parse(code.to_string())
                            .unwrap_or_else(|_| Value::new_null(callback_ctx.clone())),
                        None => Value::new_null(callback_ctx.clone()),
                    };
                    let _ = function.call::<_, ()>((value,));
                }
                Ok(())
            })?,
        )?;
    }

    // text/wait — Promise создаёт прелюдия, резолв при выходе процесса.
    {
        let shared_for_text = shared.clone();
        process.set(
            "text",
            Function::new(ctx.clone(), move |handle: f64, resolve: Function<'_>, reject: Function<'_>| -> rquickjs::Result<()> {
                process_wait_waiter(&shared_for_text, handle as u64, true, resolve, reject)
            })?,
        )?;
        let shared_for_wait = shared.clone();
        process.set(
            "wait",
            Function::new(ctx.clone(), move |handle: f64, resolve: Function<'_>, reject: Function<'_>| -> rquickjs::Result<()> {
                process_wait_waiter(&shared_for_wait, handle as u64, false, resolve, reject)
            })?,
        )?;
    }

    // kill / killTree.
    {
        process.set(
            "kill",
            Function::new(ctx.clone(), |handle: f64, signal: Opt<String>| -> bool {
                let signal = parse_signal(signal.0.as_deref().unwrap_or("SIGTERM"));
                protewine_core::process::kill(handle as u32, signal)
            })?,
        )?;
        process.set(
            "killTree",
            Function::new(ctx.clone(), |handle: f64| -> bool {
                protewine_core::process::kill_tree(handle as u32, libc::SIGKILL)
            })?,
        )?;
        let shared = shared.clone();
        process.set(
            "exists",
            Function::new(ctx.clone(), move |pid: f64| {
                let _ = shared;
                protewine_core::process::exists(pid as u32)
            })?,
        )?;
        let jobs = shared.jobs.clone();
        process.set(
            "exec",
            Function::new(ctx.clone(), move |cmd: String, resolve: Function<'_>, reject: Function<'_>| -> rquickjs::Result<()> {
                let resolve_ctx = resolve.ctx().clone();
                let reject_ctx = reject.ctx().clone();
                let resolve = Persistent::save(&resolve_ctx, resolve);
                let reject = Persistent::save(&reject_ctx, reject);
                jobs.start(resolve, reject, None, move |_| {
                    let mut env: HashMap<String, String> = HashMap::new();
                    protewine_core::proxy::inject_env(&mut env);
                    protewine_core::process::exec_env(&cmd, &env)
                        .map(|text| JobValue::Json(json(&text).unwrap_or_default()))
                        .map_err(|error| format!("{error:#}"))
                })
            })?,
        )?;
        let jobs = shared.jobs.clone();
        process.set(
            "execBytes",
            Function::new(ctx.clone(), move |cmd: String, resolve: Function<'_>, reject: Function<'_>| -> rquickjs::Result<()> {
                let resolve_ctx = resolve.ctx().clone();
                let reject_ctx = reject.ctx().clone();
                let resolve = Persistent::save(&resolve_ctx, resolve);
                let reject = Persistent::save(&reject_ctx, reject);
                jobs.start(resolve, reject, None, move |_| {
                    let mut env: HashMap<String, String> = HashMap::new();
                    protewine_core::proxy::inject_env(&mut env);
                    protewine_core::process::exec_bytes_env(&cmd, &env)
                        .map(JobValue::Bytes)
                        .map_err(|error| format!("{error:#}"))
                })
            })?,
        )?;
        process.set(
            "which",
            Function::new(ctx.clone(), |command: String| -> Option<String> {
                protewine_core::process::which(&command)
            })?,
        )?;
    }

    core.set("process", process)?;
    Ok(())
}

fn register_process_callback<'js>(
    shared: &Shared,
    handle: u64,
    stdout: bool,
    callback: Function<'js>,
) -> rquickjs::Result<()> {
    let callback_ctx = callback.ctx().clone();
    let persistent = Persistent::save(&callback_ctx, callback);
    let mut processes = shared.processes.borrow_mut();
    let Some(entry) = processes.get_mut(&handle) else {
        return Err(Exception::throw_message(&callback_ctx, "unknown process handle"));
    };
    // Строки могли прийти до регистрации колбэка: отдаём их сразу на JS-потоке.
    let pending: Vec<String> = entry
        .pending_lines
        .iter()
        .filter(|(line_stdout, _)| *line_stdout == stdout)
        .map(|(_, line)| line.clone())
        .collect();
    entry.pending_lines.retain(|(line_stdout, _)| *line_stdout != stdout);
    if stdout {
        entry.stdout_cb = Some(persistent.clone());
    } else {
        entry.stderr_cb = Some(persistent.clone());
    }
    if let Ok(function) = persistent.restore(&callback_ctx) {
        for line in pending {
            if let Err(error) = function.call::<_, ()>((line,)) {
                log::error!("[runtime] process callback failed: {error}");
                callback_ctx.catch();
            }
        }
    }
    Ok(())
}

fn process_wait_waiter<'r, 'j>(
    shared: &Shared,
    handle: u64,
    want_text: bool,
    resolve: Function<'r>,
    reject: Function<'j>,
) -> rquickjs::Result<()> {
    let mut processes = shared.processes.borrow_mut();
    let Some(entry) = processes.get_mut(&handle) else {
        let _ = reject.call::<_, ()>(("unknown process handle".to_string(),));
        return Ok(());
    };
    let resolve_ctx = resolve.ctx().clone();
    let persistent = Persistent::save(&resolve_ctx, resolve.clone());
    if entry.exit_code.is_some() {
        let value = if want_text {
            let text = entry.stdout_buf.clone();
            resolve_ctx
                .json_parse(json(&text).unwrap_or_default())
                .unwrap_or_else(|_| Value::new_undefined(resolve_ctx.clone()))
        } else {
            match entry.exit_code {
                Some(Some(code)) => resolve_ctx
                    .json_parse(code.to_string())
                    .unwrap_or_else(|_| Value::new_null(resolve_ctx.clone())),
                _ => Value::new_null(resolve_ctx.clone()),
            }
        };
        if let Err(error) = resolve.call::<_, ()>((value,)) {
            let _ = reject.call::<_, ()>((format!("{error}"),));
        }
    } else if want_text {
        entry.text_waiters.push(persistent);
    } else {
        entry.wait_waiters.push(persistent);
    }
    Ok(())
}

/// Обработать сообщения процессов на JS-потоке.
pub fn handle_process_messages<'js>(ctx: &Ctx<'js>, shared: &Shared, messages: Vec<ProcessMessage>) {
    for message in messages {
        match message {
            ProcessMessage::Line { handle, stdout, line } => {
                let mut processes = shared.processes.borrow_mut();
                let Some(entry) = processes.get_mut(&handle) else {
                    continue;
                };
                if stdout {
                    entry.stdout_buf.push_str(&line);
                    entry.stdout_buf.push('\n');
                } else {
                    entry.stderr_buf.push_str(&line);
                    entry.stderr_buf.push('\n');
                }
                let callback = if stdout { entry.stdout_cb.clone() } else { entry.stderr_cb.clone() };
                match callback {
                    Some(callback) => {
                        if let Ok(function) = callback.restore(ctx)
                            && let Err(error) = function.call::<_, ()>((line,))
                        {
                            log::error!("[runtime] process callback failed: {error}");
                            ctx.catch();
                        }
                    }
                    None => entry.pending_lines.push((stdout, line)),
                }
            }
            ProcessMessage::Exit { handle, code } => {
                let mut processes = shared.processes.borrow_mut();
                let Some(entry) = processes.get_mut(&handle) else {
                    continue;
                };
                entry.exit_code = Some(code);
                let exit_cb = entry.exit_cb.clone();
                if let Some(callback) = exit_cb
                    && let Ok(function) = callback.restore(ctx)
                {
                    let value = match code {
                        Some(code) => ctx.json_parse(code.to_string()).unwrap_or_else(|_| Value::new_null(ctx.clone())),
                        None => Value::new_null(ctx.clone()),
                    };
                    if let Err(error) = function.call::<_, ()>((value,)) {
                        log::error!("[runtime] exit callback failed: {error}");
                        ctx.catch();
                    }
                }
                let text = entry.stdout_buf.clone();
                let text_value = ctx.json_parse(json(&text).unwrap_or_default()).unwrap_or_else(|_| Value::new_undefined(ctx.clone()));
                for waiter in std::mem::take(&mut entry.text_waiters) {
                    if let Ok(function) = waiter.restore(ctx)
                        && let Err(error) = function.call::<_, ()>((text_value.clone(),))
                    {
                        log::error!("[runtime] text waiter failed: {error}");
                        ctx.catch();
                    }
                }
                let code_value = match code {
                    Some(code) => ctx.json_parse(code.to_string()).unwrap_or_else(|_| Value::new_null(ctx.clone())),
                    None => Value::new_null(ctx.clone()),
                };
                for waiter in std::mem::take(&mut entry.wait_waiters) {
                    if let Ok(function) = waiter.restore(ctx)
                        && let Err(error) = function.call::<_, ()>((code_value.clone(),))
                    {
                        log::error!("[runtime] wait waiter failed: {error}");
                        ctx.catch();
                    }
                }
            }
        }
    }
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct SpawnOptionsJson {
    cwd: Option<String>,
    env: Option<HashMap<String, String>>,
    shell: Option<bool>,
    detached: Option<bool>,
    pdeathsig: Option<bool>,
}

fn parse_signal(name: &str) -> i32 {
    match name.trim().to_ascii_uppercase().as_str() {
        "SIGKILL" | "KILL" | "9" => libc::SIGKILL,
        "SIGINT" | "INT" | "2" => libc::SIGINT,
        "SIGHUP" | "HUP" | "1" => libc::SIGHUP,
        _ => libc::SIGTERM,
    }
}

fn decode_base64(text: &str) -> std::result::Result<Vec<u8>, String> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(text.as_bytes())
        .map_err(|error| format!("invalid base64: {error}"))
}
