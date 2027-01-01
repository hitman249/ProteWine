//! Импорт и экспорт реестра Wine напрямую в файлах prefix, без `wine regedit`.
//!
//! Импорт (`.reg` `REGEDIT4`/`Windows Registry Editor Version 5.00`/Win 3.1)
//! разбирается в `regfile`, затем операции применяются к трём ветвям
//! хранилища Wine (`system.reg`, `user.reg`, `userdef.reg`) в формате
//! `WINE REGISTRY Version 2`. Симлинки (`#link`, `CurrentControlSet`),
//! регистронезависимые ключи/значения и сортировка повторяют wineserver.
//!
//! Экспорт (`reg_export`) повторяет `regedit /E`: HKLM + HKU (или выбранный
//! корень) в формате regedit, UTF-16LE с BOM для 5.00 и ANSI для `REGEDIT4`.
//!
//! Запись файлов имеет смысл только при остановленном wineserver: он держит
//! реестр в памяти и при выходе перезаписывает ветви целиком. Поэтому при
//! живом wineserver применение не выполняется; вызывающий код останавливает
//! сервер и повторяет импорт, а не запускает `regedit /S`.

pub mod hive;
mod reg_export;
mod regfile;

pub use reg_export::{
    ExportOptions, ExportReport, QueryOptions, QueryReport, QueryValue, export, query,
};

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use hive::Key;
use regfile::{RegOp, Root};

/// Глубина разрешения цепочки симлинков: защита от цикла.
const MAX_SYMLINK_DEPTH: usize = 32;

/// Параметры применения. `files` применяются по порядку, как у regedit.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApplyOptions {
    /// Корень WINEPREFIX, где лежат `system.reg`/`user.reg`/`userdef.reg`.
    pub prefix_dir: String,
    /// Пути `.reg`-файлов в порядке применения.
    pub files: Vec<String>,
    /// Разобрать и применить в памяти, но не писать файлы реестра.
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReport {
    pub path: String,
    /// `REGEDIT`, `REGEDIT4`, `Windows Registry Editor Version 5.00` или
    /// `REGEDIT (fuzzy)`; `None` — заголовок не распознан.
    pub format: Option<String>,
    pub operations: usize,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReport {
    /// `false` — реестр не тронут: жив wineserver; его надо остановить и
    /// повторить импорт.
    pub applied: bool,
    /// Перезаписанные файлы реестра.
    pub writes: Vec<String>,
    pub files: Vec<FileReport>,
    /// PID wineserver, держащего блокировку prefix. `None` — сервер не запущен.
    pub wineserver_pid: Option<u32>,
    pub created_keys: usize,
    pub deleted_keys: usize,
    pub set_values: usize,
    pub deleted_values: usize,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hive {
    Machine,
    User,
    UserDef,
}

impl Hive {
    fn file_name(self) -> &'static str {
        match self {
            Hive::Machine => "system.reg",
            Hive::User => "user.reg",
            Hive::UserDef => "userdef.reg",
        }
    }

    fn all() -> [Hive; 3] {
        [Hive::Machine, Hive::User, Hive::UserDef]
    }
}

#[derive(Debug, Clone)]
struct Location {
    hive: Hive,
    path: Vec<String>,
}

/// Ветвь, загруженная из файла: исходные байты нужны, чтобы не переписывать
/// файл, если содержимое не изменилось.
struct Loaded {
    branch: hive::Branch,
    raw: Vec<u8>,
    dirty: bool,
}

struct Store {
    prefix: PathBuf,
    machine: Option<Loaded>,
    user: Option<Loaded>,
    userdef: Option<Loaded>,
    /// SID текущего пользователя из комментария `user.reg`.
    sid: Option<String>,
    now: u64,
    stats: Stats,
    problems: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Stats {
    created_keys: usize,
    deleted_keys: usize,
    set_values: usize,
    deleted_values: usize,
}

struct Locate {
    location: Option<Location>,
    created: usize,
    /// Ветви, где созданы ключи: их файлы нужно переписать.
    touched: Vec<Hive>,
    problems: Vec<String>,
}

impl Store {
    fn new(prefix: PathBuf) -> Self {
        Self {
            prefix,
            machine: None,
            user: None,
            userdef: None,
            sid: None,
            now: hive::now_ticks(),
            stats: Stats::default(),
            problems: Vec::new(),
        }
    }

    fn slot_mut(&mut self, hive: Hive) -> Option<&mut Loaded> {
        match hive {
            Hive::Machine => self.machine.as_mut(),
            Hive::User => self.user.as_mut(),
            Hive::UserDef => self.userdef.as_mut(),
        }
    }

    fn slot(&self, hive: Hive) -> Option<&Loaded> {
        match hive {
            Hive::Machine => self.machine.as_ref(),
            Hive::User => self.user.as_ref(),
            Hive::UserDef => self.userdef.as_ref(),
        }
    }

    fn set_slot(&mut self, hive: Hive, loaded: Loaded) {
        match hive {
            Hive::Machine => self.machine = Some(loaded),
            Hive::User => self.user = Some(loaded),
            Hive::UserDef => self.userdef = Some(loaded),
        }
    }

    /// Загрузить ветвь из файла prefix. Файл должен существовать: пустую ветвь
    /// вместо wineserver не создаём — это потеряло бы встроенные ключи Wine.
    fn load(&mut self, hive: Hive) -> Result<&mut Loaded> {
        if self.slot(hive).is_none() {
            let path = self.prefix.join(hive.file_name());
            let raw = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
            let text = decode_registry_text(&raw);
            let branch = hive::parse(&text).map_err(|error| {
                anyhow::anyhow!("{}:{}: {}", path.display(), error.line, error.message)
            })?;
            if hive == Hive::User {
                self.sid = branch_sid(&branch);
            }
            self.set_slot(
                hive,
                Loaded {
                    branch,
                    raw,
                    dirty: false,
                },
            );
        }
        self.slot_mut(hive).context("registry hive is not loaded")
    }

    fn root_mut(&mut self, hive: Hive) -> Result<&mut Key> {
        Ok(&mut self.load(hive)?.branch.root)
    }

    fn user_sid(&mut self) -> Result<Option<String>> {
        self.load(Hive::User)?;
        Ok(self.sid.clone())
    }

    /// Разрешить корневой ключ regedit в ветвь хранилища.
    fn map_root(&mut self, root: Root, path: Vec<String>) -> Result<Option<Location>> {
        let location = match root {
            Root::Machine => Location {
                hive: Hive::Machine,
                path,
            },
            Root::CurrentUser => Location {
                hive: Hive::User,
                path,
            },
            Root::ClassesRoot => Location {
                hive: Hive::Machine,
                path: prefixed(["Software", "Classes"], path),
            },
            Root::CurrentConfig => Location {
                hive: Hive::Machine,
                path: prefixed(
                    [
                        "System",
                        "CurrentControlSet",
                        "Hardware Profiles",
                        "Current",
                    ],
                    path,
                ),
            },
            Root::Users => return self.map_users(path),
            Root::DynData => {
                // `\Registry\DynData` — волатильная ветвь, wineserver её не пишет.
                self.problems
                    .push("HKEY_DYN_DATA is volatile and cannot be stored".to_string());
                return Ok(None);
            }
        };
        Ok(Some(location))
    }

    /// `HKEY_USERS`: `.Default` → `userdef.reg`, текущий SID → `user.reg`.
    fn map_users(&mut self, path: Vec<String>) -> Result<Option<Location>> {
        if path.is_empty() {
            // `[HKEY_USERS]` в экспорте regedit — открытие корня ветви: файла
            // для него нет, но и менять нечего. Значения на корне потерялись
            // бы (нет save-branch), о них сообщает apply_op.
            return Ok(None);
        }

        let mut rest = path;
        let head = rest.remove(0);

        if hive::ci_eq(&head, ".default") {
            return Ok(Some(Location {
                hive: Hive::UserDef,
                path: rest,
            }));
        }

        let sid = self.user_sid()?;
        if sid.as_deref().is_some_and(|sid| hive::ci_eq(sid, &head)) {
            return Ok(Some(Location {
                hive: Hive::User,
                path: rest,
            }));
        }

        self.problems.push(format!(
            "unknown user hive {head}: only .Default and the current user SID are stored"
        ));
        Ok(None)
    }

    /// Найти (и, если нужно, создать) ключ по пути. Симлинк на любом уровне
    /// разрешается в абсолютный путь `\Registry\...` и обход продолжается
    /// с цели — как `open_key` в wineserver.
    fn locate(
        &mut self,
        hive: Hive,
        path: &[String],
        create: bool,
        depth: usize,
    ) -> Result<Locate> {
        if depth > MAX_SYMLINK_DEPTH {
            return Ok(Locate {
                location: None,
                created: 0,
                touched: Vec::new(),
                problems: vec!["symbolic link chain is too deep".to_string()],
            });
        }

        let now = self.now;
        let mut created: usize = 0;
        let mut touched: Vec<Hive> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        let mut jump: Option<(String, usize)> = None;
        let mut index: usize = 0;

        {
            let mut current = self.root_mut(hive)?;
            while index < path.len() {
                let segment = &path[index];
                match current.find_subkey(segment) {
                    Some(position) => {
                        if current.subkeys[position].symlink {
                            match current.subkeys[position].symlink_target() {
                                Some(target) => {
                                    jump = Some((target, index + 1));
                                    break;
                                }
                                None => {
                                    problems.push(format!("broken symbolic link at {segment}"));
                                    break;
                                }
                            }
                        }
                        current = &mut current.subkeys[position];
                        index += 1;
                    }
                    None => {
                        if !create {
                            break;
                        }
                        created += 1;
                        touched.push(hive);
                        let position = current.insert_subkey(Key::new(segment, now));
                        current = &mut current.subkeys[position];
                        index += 1;
                    }
                }
            }
        }

        if !problems.is_empty() {
            return Ok(Locate {
                location: None,
                created,
                touched,
                problems,
            });
        }

        if let Some((target, next)) = jump {
            let Some((target_hive, target_path)) = self.absolute(&target)? else {
                problems.push(format!("symbolic link target is not stored: {target}"));
                return Ok(Locate {
                    location: None,
                    created,
                    touched,
                    problems,
                });
            };
            let mut full = target_path;
            full.extend_from_slice(&path[next..]);
            let nested = self.locate(target_hive, &full, create, depth + 1)?;
            created += nested.created;
            touched.extend(nested.touched);
            problems.extend(nested.problems);
            return Ok(Locate {
                location: nested.location,
                created,
                touched,
                problems,
            });
        }

        // Без `create` незавершённый путь означает отсутствующий ключ; но
        // проверять это нужно после перехода по симлинку: иначе удаление
        // значения/ключа через `CurrentControlSet` молча ничего не делало.
        if !create && index < path.len() {
            return Ok(Locate {
                location: None,
                created,
                touched,
                problems,
            });
        }

        Ok(Locate {
            location: Some(Location {
                hive,
                path: path.to_vec(),
            }),
            created,
            touched,
            problems,
        })
    }

    /// Абсолютный путь цели симлинка (`\Registry\Machine\...`,
    /// `\Registry\User\SID\...`, `\Registry\User\.Default\...`).
    fn absolute(&mut self, target: &str) -> Result<Option<(Hive, Vec<String>)>> {
        let segments: Vec<&str> = target
            .trim_start_matches('\\')
            .split('\\')
            .filter(|segment| !segment.is_empty())
            .collect();

        if segments.len() < 2 || !hive::ci_eq(segments[0], "Registry") {
            return Ok(None);
        }

        match segments[1].to_lowercase().as_str() {
            "machine" => Ok(Some((Hive::Machine, owned(&segments[2..])))),
            "user" => {
                if segments.len() < 3 {
                    return Ok(None);
                }
                if hive::ci_eq(segments[2], ".default") {
                    return Ok(Some((Hive::UserDef, owned(&segments[3..]))));
                }
                let sid = self.user_sid()?;
                if sid
                    .as_deref()
                    .is_some_and(|sid| hive::ci_eq(sid, segments[2]))
                {
                    return Ok(Some((Hive::User, owned(&segments[3..]))));
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn key_mut(&mut self, location: &Location) -> Result<&mut Key> {
        let mut current = self.root_mut(location.hive)?;
        for segment in &location.path {
            let Some(position) = current.find_subkey(segment) else {
                bail!("key disappeared while applying: {}", describe(location));
            };
            current = &mut current.subkeys[position];
        }
        Ok(current)
    }

    fn mark_dirty(&mut self, hives: &[Hive]) {
        for hive in hives {
            if let Some(loaded) = self.slot_mut(*hive) {
                loaded.dirty = true;
            }
        }
    }

    fn apply_op(&mut self, op: &RegOp) -> Result<()> {
        match op {
            RegOp::Open { root, path } => {
                let Some(location) = self.map_root(*root, path.clone())? else {
                    return Ok(());
                };
                let located = self.locate(location.hive, &location.path, true, 0)?;
                self.stats.created_keys += located.created;
                self.problems.extend(located.problems);
                self.mark_dirty(&located.touched);
            }
            RegOp::DeleteKey { root, path } => {
                let Some(location) = self.map_root(*root, path.clone())? else {
                    self.problems
                        .push(format!("cannot delete {root:?}: root is not stored"));
                    return Ok(());
                };
                let located = self.locate(location.hive, &location.path, false, 0)?;
                self.problems.extend(located.problems);

                let Some(target) = located.location else {
                    // RegDeleteTreeW на отсутствующем ключе молча игнорируется.
                    return Ok(());
                };
                if target.path.is_empty() {
                    self.problems
                        .push(format!("cannot delete hive root: {}", describe(&target)));
                    return Ok(());
                }

                let (last, parent_path) = split_last(&target.path);
                let parent_location = Location {
                    hive: target.hive,
                    path: parent_path,
                };
                let now = self.now;
                {
                    let parent = self.key_mut(&parent_location)?;
                    let Some(position) = parent.find_subkey(&last) else {
                        return Ok(());
                    };
                    let removed = count_keys(&parent.subkeys[position]);
                    parent.subkeys.remove(position);
                    parent.modif = now;
                    self.stats.deleted_keys += removed;
                }
                self.mark_dirty(&[parent_location.hive]);
            }
            RegOp::DeleteValue { root, path, name } => {
                let Some(location) = self.map_root(*root, path.clone())? else {
                    self.problems
                        .push(format!("cannot delete value under {root:?}: root is not stored"));
                    return Ok(());
                };
                let located = self.locate(location.hive, &location.path, false, 0)?;
                self.problems.extend(located.problems);

                let Some(target) = located.location else {
                    return Ok(());
                };
                let now = self.now;
                let deleted = {
                    let key = self.key_mut(&target)?;
                    let value_name = name.as_deref().unwrap_or("");
                    match key.find_value(value_name) {
                        Some(position) => {
                            key.values.remove(position);
                            key.modif = now;
                            true
                        }
                        None => false,
                    }
                };
                if deleted {
                    self.stats.deleted_values += 1;
                    self.mark_dirty(&[target.hive]);
                }
            }
            RegOp::SetValue {
                root,
                path,
                name,
                ty,
                data,
            } => {
                let Some(location) = self.map_root(*root, path.clone())? else {
                    self.problems
                        .push(format!("cannot set value under {root:?}: root is not stored"));
                    return Ok(());
                };
                let located = self.locate(location.hive, &location.path, true, 0)?;
                self.stats.created_keys += located.created;
                self.problems.extend(located.problems);

                let Some(target) = located.location else {
                    return Ok(());
                };
                let now = self.now;
                let changed = {
                    let key = self.key_mut(&target)?;
                    let value_name = name.as_deref().unwrap_or("");
                    match key.find_value(value_name) {
                        Some(position)
                            if key.values[position].ty == *ty
                                && key.values[position].data == *data =>
                        {
                            // Wine не трогает одинаковое значение.
                            false
                        }
                        Some(position) => {
                            key.values[position].ty = *ty;
                            key.values[position].data = data.clone();
                            key.modif = now;
                            true
                        }
                        None => {
                            key.insert_value(hive::Value {
                                name: value_name.to_string(),
                                ty: *ty,
                                data: data.clone(),
                            });
                            key.modif = now;
                            true
                        }
                    }
                };
                if changed {
                    self.stats.set_values += 1;
                }
                self.mark_dirty(&located.touched);
                if changed {
                    self.mark_dirty(&[target.hive]);
                }
            }
        }
        Ok(())
    }
}

pub fn apply(options: &ApplyOptions) -> Result<ApplyReport> {
    let prefix_text = options.prefix_dir.trim_end_matches('/');
    if prefix_text.is_empty() {
        bail!("registry.apply: prefixDir is empty");
    }
    let prefix = PathBuf::from(prefix_text);

    let wineserver_pid = wineserver_pid_of(&prefix);
    if wineserver_pid.is_some() {
        return Ok(ApplyReport {
            applied: false,
            writes: Vec::new(),
            files: Vec::new(),
            wineserver_pid,
            created_keys: 0,
            deleted_keys: 0,
            set_values: 0,
            deleted_values: 0,
            problems: vec![
                "wineserver is running: registry files would be overwritten on server exit"
                    .to_string(),
            ],
        });
    }

    let mut store = Store::new(prefix.clone());
    let mut files: Vec<FileReport> = Vec::new();
    let mut stopped = false;

    for path in &options.files {
        if stopped {
            break;
        }

        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                files.push(FileReport {
                    path: path.clone(),
                    format: None,
                    operations: 0,
                    problems: vec![format!("read {}: {error}", path)],
                });
                continue;
            }
        };

        let parsed = regfile::parse(&bytes);
        let mut problems = parsed.problems.clone();
        let operations = parsed.ops.len();

        for op in &parsed.ops {
            store.apply_op(op)?;
        }

        if parsed.stopped {
            problems.push("import stopped by regedit semantics".to_string());
            stopped = true;
        }

        files.push(FileReport {
            path: path.clone(),
            format: parsed.format.label().map(str::to_string),
            operations,
            problems,
        });
    }

    let mut writes: Vec<String> = Vec::new();
    if !options.dry_run {
        // Повторная проверка перед записью: сервер мог стартовать, пока шёл
        // разбор. Тогда изменения в памяти нельзя сохранять — отчёт
        // `applied=false`, вызывающий код откатывается на `regedit /S`.
        if let Some(pid) = wineserver_pid_of(&store.prefix) {
            let mut problems: Vec<String> = Vec::new();
            for file in &files {
                problems.extend(file.problems.iter().cloned());
            }
            problems.extend(store.problems.iter().cloned());
            problems.push(
                "wineserver started during apply: changes were not written".to_string(),
            );
            return Ok(ApplyReport {
                applied: false,
                writes: Vec::new(),
                files,
                wineserver_pid: Some(pid),
                created_keys: store.stats.created_keys,
                deleted_keys: store.stats.deleted_keys,
                set_values: store.stats.set_values,
                deleted_values: store.stats.deleted_values,
                problems,
            });
        }

        for hive in Hive::all() {
            let Some(loaded) = store.slot(hive) else {
                continue;
            };
            if !loaded.dirty {
                continue;
            }
            let text = hive::write(&loaded.branch);
            if text.as_bytes() == loaded.raw.as_slice() {
                continue;
            }
            let path = store.prefix.join(hive.file_name());
            write_atomic(&path, text.as_bytes())
                .with_context(|| format!("write {}", path.display()))?;
            writes.push(path.to_string_lossy().to_string());
        }
    }

    let mut problems: Vec<String> = Vec::new();
    for file in &files {
        problems.extend(file.problems.iter().cloned());
    }
    problems.extend(store.problems.iter().cloned());

    Ok(ApplyReport {
        applied: true,
        writes,
        files,
        wineserver_pid: None,
        created_keys: store.stats.created_keys,
        deleted_keys: store.stats.deleted_keys,
        set_values: store.stats.set_values,
        deleted_values: store.stats.deleted_values,
        problems,
    })
}

fn decode_registry_text(raw: &[u8]) -> String {
    if raw.starts_with(&[0xff, 0xfe]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(&raw[2..]);
        text.into_owned()
    } else {
        String::from_utf8_lossy(raw).into_owned()
    }
}

fn branch_sid(branch: &hive::Branch) -> Option<String> {
    if branch.path.len() != 3 || !hive::ci_eq(&branch.path[0], "Registry") {
        return None;
    }
    if !hive::ci_eq(&branch.path[1], "User") {
        return None;
    }
    Some(branch.path[2].clone())
}

fn prefixed<const N: usize>(prefix: [&str; N], path: Vec<String>) -> Vec<String> {
    let mut result: Vec<String> = prefix.iter().map(|segment| segment.to_string()).collect();
    result.extend(path);
    result
}

fn owned(segments: &[&str]) -> Vec<String> {
    segments.iter().map(|segment| segment.to_string()).collect()
}

fn split_last(path: &[String]) -> (String, Vec<String>) {
    let mut parent = path.to_vec();
    let last = parent.pop().unwrap_or_default();
    (last, parent)
}

fn describe(location: &Location) -> String {
    let hive = match location.hive {
        Hive::Machine => "HKEY_LOCAL_MACHINE",
        Hive::User => "HKEY_CURRENT_USER",
        Hive::UserDef => "HKEY_USERS\\.Default",
    };
    format!("{hive}\\{}", location.path.join("\\"))
}

fn count_keys(key: &Key) -> usize {
    let mut count = 1usize;
    for subkey in &key.subkeys {
        count += count_keys(subkey);
    }
    count
}

/// Жив ли wineserver для prefix. Wine держит блокировку
/// `/tmp/.wine-<uid>/server-<dev>-<ino>/lock` всё время жизни сервера:
/// `F_GETLK` возвращает PID владельца. Сокет-файл проверять нельзя — после
/// краха сервера остаётся stale-сокет, а `lock` освобождается вместе с pid.
fn wineserver_pid_of(prefix: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::metadata(prefix).ok()?;
    let uid = unsafe { libc::getuid() };
    let directory = format!(
        "/tmp/.wine-{uid}/server-{:x}-{:x}",
        metadata.dev(),
        metadata.ino()
    );
    let lock = Path::new(&directory).join("lock");
    let file = fs::File::open(&lock).ok()?;

    let mut request: libc::flock = unsafe { std::mem::zeroed() };
    request.l_type = libc::F_WRLCK as libc::c_short;
    request.l_whence = libc::SEEK_SET as libc::c_short;
    request.l_start = 0;
    request.l_len = 1;

    use std::os::unix::io::AsRawFd;
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut request) };
    if result == -1 {
        return None;
    }
    if request.l_type != libc::F_WRLCK as libc::c_short {
        return None;
    }
    Some(request.l_pid as u32)
}

/// Атомарная запись ветви: временный файл рядом, fsync, rename, fsync каталога.
/// Права копируются с существующего файла реестра.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "registry.reg".to_string());
    let temporary = path.with_file_name(format!("{file_name}.tmp"));

    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&temporary)
        .with_context(|| format!("open {}", temporary.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);

    if let Ok(metadata) = fs::metadata(path) {
        let _ = fs::set_permissions(&temporary, metadata.permissions());
    }

    fs::rename(&temporary, path)
        .with_context(|| format!("rename {} to {}", temporary.display(), path.display()))?;

    if let Some(directory) = path.parent() {
        if let Ok(handle) = fs::File::open(directory) {
            let _ = handle.sync_all();
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECONDS: u64 = 1_796_490_098;
    const TIME: &str = "#time=1dd84da4ac9c81c";

    fn temporary_prefix(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("protewine-registry-{name}-{}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path).unwrap();
        }
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Hex-данные UTF-16LE с терминатором — значение `SymbolicLinkValue` (REG_LINK).
    fn hex_utf16(value: &str) -> String {
        let mut units: Vec<u16> = value.encode_utf16().collect();
        units.push(0);
        units
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<String>>()
            .join(",")
    }

    fn link_section(target: &str) -> String {
        format!(
            "[System\\\\CurrentControlSet] {SECONDS}\n{TIME}\n#link\n\"SymbolicLinkValue\"=hex(6):{}\n",
            hex_utf16(target)
        )
    }

    fn write_prefix(prefix: &Path) {
        let system = format!(
            "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\Machine\n\
\n\
#arch=win64\n\
\n\
[Software\\\\Wine] {SECONDS}\n{TIME}\n\"Version\"=\"11.23\"\n\
\n\
{}\n\
[System\\\\ControlSet001\\\\Control\\\\ProductOptions] {SECONDS}\n{TIME}\n\"ProductType\"=\"WinNT\"\n",
            link_section("\\Registry\\Machine\\System\\ControlSet001")
        );
        let user = format!(
            "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\User\\\\S-1-5-21-0-0-0-1000\n\
\n\
#arch=win64\n\
\n\
[Software\\\\Wine\\\\DllOverrides] {SECONDS}\n{TIME}\n\"dxvk\"=\"native,builtin\"\n"
        );
        let userdef = format!(
            "WINE REGISTRY Version 2\n\
;; All keys relative to REGISTRY\\\\User\\\\.Default\n\
\n\
#arch=win64\n\
\n\
[Environment] {SECONDS}\n{TIME}\n\"TEMP\"=\"C:\\\\windows\\\\Temp\"\n"
        );

        fs::write(prefix.join("system.reg"), system).unwrap();
        fs::write(prefix.join("user.reg"), user).unwrap();
        fs::write(prefix.join("userdef.reg"), userdef).unwrap();
    }

    fn import_file(name: &str) -> String {
        let path = std::env::temp_dir().join(format!(
            "protewine-registry-{name}-{}.reg",
            std::process::id()
        ));
        let text = "Windows Registry Editor Version 5.00\n\
\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Control\\Windows]\n\
\"CSDVersion\"=\"Service Pack 1\"\n\
\"CSDVersionType\"=dword:00000300\n\
\n\
[HKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows NT\\CurrentVersion]\n\
\"CurrentBuildNumber\"=\"7601\"\n\
\n\
[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\n\
\"d3d12\"=\"native\"\n\
\"dxvk\"=-\n\
\"d3d12core\"=hex(1):6e,00\n\
\n\
[HKEY_CURRENT_USER\\Software\\Test]\n\
\"List\"=hex(7):61,00,62,00\n\
@=\"default\"\n\
\n\
[HKEY_CLASSES_ROOT\\.test]\n\
@=\"testfile\"\n\
\n\
[-HKEY_LOCAL_MACHINE\\Software\\Wine]\n\
\n\
[HKEY_USERS\\.Default]\n\
\"X\"=\"1\"\n";
        fs::write(&path, text).unwrap();
        path.to_string_lossy().to_string()
    }

    fn key<'a>(root: &'a Key, path: &[&str]) -> Option<&'a Key> {
        let mut current = root;
        for segment in path {
            let position = current.find_subkey(segment)?;
            current = &current.subkeys[position];
        }
        Some(current)
    }

    fn value<'a>(key: &'a Key, name: &str) -> Option<&'a hive::Value> {
        key.values.get(key.find_value(name)?)
    }

    fn utf16(text: &str) -> Vec<u8> {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
    }

    #[test]
    fn apply_maps_roots_and_follows_symlinks() {
        let prefix = temporary_prefix("apply");
        write_prefix(&prefix);
        let file = import_file("apply");

        let report = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![file],
            dry_run: false,
        })
        .expect("apply");

        assert!(report.applied);
        assert_eq!(report.wineserver_pid, None);
        assert_eq!(report.created_keys, 7);
        assert_eq!(report.deleted_keys, 1);
        assert_eq!(report.set_values, 9);
        assert_eq!(report.deleted_values, 1);
        assert_eq!(report.writes.len(), 3);
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        assert_eq!(report.files.len(), 1);
        assert_eq!(
            report.files[0].format.as_deref(),
            Some("Windows Registry Editor Version 5.00")
        );
        assert_eq!(report.files[0].operations, 17);

        let system = hive::parse(&fs::read_to_string(prefix.join("system.reg")).unwrap())
            .expect("system.reg");
        let machine = &system.root;

        let windows = key(machine, &["System", "ControlSet001", "Control", "Windows"])
            .expect("CurrentControlSet is allowed in ControlSet001");
        assert_eq!(
            value(windows, "CSDVersion").unwrap().data,
            utf16("Service Pack 1")
        );
        assert_eq!(
            value(windows, "CSDVersionType").unwrap().data,
            0x300u32.to_le_bytes().to_vec()
        );

        let version = key(
            machine,
            &["Software", "Microsoft", "Windows NT", "CurrentVersion"],
        )
        .expect("CurrentVersion");
        assert_eq!(
            value(version, "CurrentBuildNumber").unwrap().data,
            utf16("7601")
        );

        let classes = key(machine, &["Software", "Classes", ".test"]).expect("HKCR → Classes");
        assert_eq!(value(classes, "").unwrap().data, utf16("testfile"));

        assert!(
            key(machine, &["Software", "Wine"]).is_none(),
            "[-HKEY_LOCAL_MACHINE\\Software\\Wine] deletes the subtree"
        );

        let user =
            hive::parse(&fs::read_to_string(prefix.join("user.reg")).unwrap()).expect("user.reg");
        let overrides =
            key(&user.root, &["Software", "Wine", "DllOverrides"]).expect("DllOverrides");
        assert_eq!(value(overrides, "d3d12").unwrap().data, utf16("native"));
        assert!(value(overrides, "dxvk").is_none());
        let core = value(overrides, "d3d12core").expect("d3d12core");
        assert_eq!(core.ty, hive::REG_SZ);
        assert_eq!(core.data, utf16("n"));

        let test = key(&user.root, &["Software", "Test"]).expect("Test");
        assert_eq!(value(test, "").unwrap().data, utf16("default"));
        let list = value(test, "List").expect("List");
        assert_eq!(list.ty, hive::REG_MULTI_SZ);
        assert_eq!(list.data, utf16("a\0b"));

        let userdef = hive::parse(&fs::read_to_string(prefix.join("userdef.reg")).unwrap())
            .expect("userdef.reg");
        assert_eq!(value(&userdef.root, "X").unwrap().data, utf16("1"));
        assert_eq!(
            value(key(&userdef.root, &["Environment"]).unwrap(), "TEMP")
                .unwrap()
                .data,
            utf16("C:\\windows\\Temp")
        );
    }

    #[test]
    fn second_apply_is_idempotent_and_writes_nothing() {
        let prefix = temporary_prefix("idempotent");
        write_prefix(&prefix);
        let file = import_file("idempotent");

        let options = ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![file],
            dry_run: false,
        };

        let first = apply(&options).expect("first apply");
        assert_eq!(first.writes.len(), 3);

        let second = apply(&options).expect("second apply");
        assert!(second.applied);
        assert!(second.writes.is_empty(), "{:?}", second.writes);
        assert_eq!(second.created_keys, 0);
        assert_eq!(second.deleted_keys, 0);
        assert_eq!(second.set_values, 0);
        assert_eq!(second.deleted_values, 0);
    }

    #[test]
    fn dry_run_does_not_touch_files() {
        let prefix = temporary_prefix("dry-run");
        write_prefix(&prefix);
        let file = import_file("dry-run");

        let before: Vec<Vec<u8>> = ["system.reg", "user.reg", "userdef.reg"]
            .iter()
            .map(|name| fs::read(prefix.join(name)).unwrap())
            .collect();

        let report = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![file],
            dry_run: true,
        })
        .expect("dry run");

        assert!(report.applied);
        assert!(report.writes.is_empty());
        assert_eq!(report.created_keys, 7);

        let after: Vec<Vec<u8>> = ["system.reg", "user.reg", "userdef.reg"]
            .iter()
            .map(|name| fs::read(prefix.join(name)).unwrap())
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn missing_hive_fails_but_reports_registry_file() {
        let prefix = temporary_prefix("missing");
        write_prefix(&prefix);
        fs::remove_file(prefix.join("system.reg")).unwrap();
        let file = import_file("missing");

        let error = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![file],
            dry_run: false,
        })
        .expect_err("without system.reg HKLM cannot be applied");
        assert!(format!("{error:#}").contains("system.reg"));
    }

    #[test]
    fn wineserver_lock_detected() {
        let prefix = temporary_prefix("lock");

        use std::os::unix::fs::MetadataExt;
        let metadata = fs::metadata(&prefix).unwrap();
        let uid = unsafe { libc::getuid() };
        let directory = PathBuf::from(format!(
            "/tmp/.wine-{uid}/server-{:x}-{:x}",
            metadata.dev(),
            metadata.ino()
        ));
        fs::create_dir_all(&directory).unwrap();
        let lock = directory.join("lock");
        fs::write(&lock, "").unwrap();

        // POSIX-блокировку нельзя проверить из этого же процесса: F_GETLK не
        // сообщает о собственных блокировках. Держим её в отдельном процессе.
        // `flock(1)` не подходит — он ставит BSD-lock, а Wine использует fcntl.
        let Some(python) = ["/usr/bin/python3", "/bin/python3"]
            .iter()
            .find(|path| Path::new(path).exists())
            .map(|path| path.to_string())
        else {
            eprintln!("python3 missing: wineserver check skipped");
            fs::remove_dir_all(&directory).unwrap();
            return;
        };

        let script = "import fcntl,os,struct,sys,time\n\
f=os.open(sys.argv[1], os.O_RDWR)\n\
fcntl.fcntl(f, fcntl.F_SETLK, struct.pack('hhqqi', fcntl.F_WRLCK, os.SEEK_SET, 0, 1, 0))\n\
time.sleep(30)\n";
        let mut child = std::process::Command::new(python)
            .args(["-c", script])
            .arg(&lock)
            .spawn()
            .expect("spawn lock holder");

        let mut owner = None;
        for _ in 0..50 {
            owner = wineserver_pid_of(&prefix);
            if owner.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(owner, Some(child.id()), "lock is not visible");

        let report = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![],
            dry_run: false,
        })
        .expect("apply with live server");
        assert!(!report.applied);
        assert_eq!(report.wineserver_pid, Some(child.id()));
        assert!(report.writes.is_empty());

        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(wineserver_pid_of(&prefix), None);
        fs::remove_dir_all(&directory).unwrap();
    }

    fn write_reg_file(name: &str, text: &str) -> String {
        let path = std::env::temp_dir().join(format!(
            "protewine-registry-{name}-{}.reg",
            std::process::id()
        ));
        fs::write(&path, text).unwrap();
        path.to_string_lossy().to_string()
    }

    #[test]
    fn hku_default_and_current_sid_map_to_their_files() {
        let prefix = temporary_prefix("hku");
        write_prefix(&prefix);
        let file = write_reg_file(
            "hku",
            "Windows Registry Editor Version 5.00\n\
\n\
[HKEY_USERS]\n\
\n\
[HKEY_USERS\\S-1-5-21-0-0-0-1000\\Software\\Parity]\n\
\"Value\"=\"sid\"\n\
\n\
[HKEY_USERS\\.Default\\Software\\Parity]\n\
\"Value\"=\"default\"\n",
        );

        let report = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![file],
            dry_run: false,
        })
        .expect("apply");

        assert!(report.applied);
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        // В userdef.reg нет Software, поэтому создаются Software и Parity.
        assert_eq!(report.created_keys, 3);
        assert_eq!(report.set_values, 2);
        assert_eq!(report.writes.len(), 2);
        assert_eq!(
            value(key(&user_root(&prefix), &["Software", "Parity"]).unwrap(), "Value")
                .unwrap()
                .data,
            utf16("sid")
        );
        assert_eq!(
            value(key(&userdef_root(&prefix), &["Software", "Parity"]).unwrap(), "Value")
                .unwrap()
                .data,
            utf16("default")
        );
    }

    #[test]
    fn values_on_hku_root_are_reported() {
        let prefix = temporary_prefix("hku-root");
        write_prefix(&prefix);
        let file = write_reg_file(
            "hku-root",
            "Windows Registry Editor Version 5.00\n\
\n\
[HKEY_USERS]\n\
\"Value\"=\"x\"\n",
        );

        let report = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![file],
            dry_run: false,
        })
        .expect("apply");

        assert!(report.applied);
        assert!(report.writes.is_empty());
        assert_eq!(report.created_keys, 0);
        assert_eq!(report.set_values, 0);
        assert!(
            report
                .problems
                .iter()
                .any(|problem| problem.contains("cannot set value under Users")),
            "{:?}",
            report.problems
        );
    }

    #[test]
    fn delete_value_and_key_through_symlink() {
        let prefix = temporary_prefix("symlink-delete");
        write_prefix(&prefix);
        let mut system = fs::read_to_string(prefix.join("system.reg")).unwrap();
        system.push_str(&format!(
            "\n[System\\\\ControlSet001\\\\Services\\\\winebus] {SECONDS}\n{TIME}\n\"DisableHidraw\"=dword:00000001\n\"Keep\"=\"yes\"\n\n\
[System\\\\ControlSet001\\\\Services\\\\winebus\\\\Child] {SECONDS}\n{TIME}\n\"X\"=\"1\"\n"
        ));
        fs::write(prefix.join("system.reg"), system).unwrap();
        let file = write_reg_file(
            "symlink-delete",
            "Windows Registry Editor Version 5.00\n\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus]\n\
\"DisableHidraw\"=-\n\n\
[-HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus\\Child]\n",
        );

        let report = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![file],
            dry_run: false,
        })
        .expect("apply");

        assert!(report.applied);
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        assert_eq!(report.deleted_values, 1);
        assert_eq!(report.deleted_keys, 1);
        assert_eq!(report.writes.len(), 1);

        let system = hive::parse(&fs::read_to_string(prefix.join("system.reg")).unwrap())
            .expect("system.reg");
        let winebus = key(
            &system.root,
            &["System", "ControlSet001", "Services", "winebus"],
        )
        .expect("winebus");
        assert!(value(winebus, "DisableHidraw").is_none());
        assert_eq!(value(winebus, "Keep").unwrap().data, utf16("yes"));
        assert!(
            key(
                &system.root,
                &["System", "ControlSet001", "Services", "winebus", "Child"],
            )
            .is_none(),
            "[-HKEY_LOCAL_MACHINE\\...\\WineBus\\Child] deletes the connection through a symlink"
        );
    }

    #[test]
    fn apply_winebus_device_hidraw_and_cleanup_legacy_map() {
        let prefix = temporary_prefix("winebus-mapping");
        write_prefix(&prefix);

        // Сначала кладём старое значение WineBus\map, как прошлая версия
        // ProteWine (оно валит sdl_bus_load_mappings в Wine 10-12).
        let legacy = write_reg_file(
            "winebus-legacy-map",
            "Windows Registry Editor Version 5.00\n\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus\\map]\n\
\"ProteWine0_0\"=\"030000005e0400001907000000000000,Pad,a:b8,platform:Linux,\"\n",
        );
        let report = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![legacy],
            dry_run: false,
        })
        .expect("apply legacy");
        assert!(report.applied && report.problems.is_empty(), "{:?}", report.problems);

        let file = write_reg_file(
            "winebus-mapping",
            "Windows Registry Editor Version 5.00\n\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus]\n\
\"Enable SDL\"=dword:00000001\n\
\"Map Controllers\"=dword:00000001\n\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus\\map]\n\
\"ProteWine0_0\"=-\n\n\
[HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Services\\WineBus\\Devices\\045e/0719]\n\
\"Hidraw\"=dword:00000000\n",
        );

        let report = apply(&ApplyOptions {
            prefix_dir: prefix.to_string_lossy().to_string(),
            files: vec![file],
            dry_run: false,
        })
        .expect("apply");

        assert!(report.applied);
        assert!(report.problems.is_empty(), "{:?}", report.problems);

        let system = hive::parse(&fs::read_to_string(prefix.join("system.reg")).unwrap())
            .expect("system.reg");
        let winebus = key(
            &system.root,
            &["System", "ControlSet001", "Services", "WineBus"],
        )
        .expect("WineBus");
        assert_eq!(
            value(winebus, "Enable SDL").unwrap().data,
            1u32.to_le_bytes().to_vec()
        );

        let map = key(
            &system.root,
            &["System", "ControlSet001", "Services", "WineBus", "map"],
        )
        .expect("map");
        assert!(value(map, "ProteWine0_0").is_none(), "legacy map value must be deleted");

        let device = key(
            &system.root,
            &[
                "System",
                "ControlSet001",
                "Services",
                "WineBus",
                "Devices",
                "045e/0719",
            ],
        )
        .expect("WineBus\\Devices\\045e/0719");
        assert_eq!(
            value(device, "Hidraw").unwrap().data,
            0u32.to_le_bytes().to_vec()
        );
    }

    fn user_root(prefix: &Path) -> Key {
        hive::parse(&fs::read_to_string(prefix.join("user.reg")).unwrap())
            .expect("user.reg")
            .root
    }

    fn userdef_root(prefix: &Path) -> Key {
        hive::parse(&fs::read_to_string(prefix.join("userdef.reg")).unwrap())
            .expect("userdef.reg")
            .root
    }
}
