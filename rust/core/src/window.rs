//! Окна X11/XWayland: поиск окна, принадлежащего дереву процессов игры.
//!
//! Wine/Proton запускают игру как X11-клиент (даже в Wayland-сессии — через
//! XWayland), поэтому появление настоящего игрового окна можно определить
//! через `_NET_WM_PID`. Это нужно, чтобы сразу свернуть ProteWine: иначе его
//! окно иногда остаётся активным и перехватывает Esc у игры.

use std::collections::HashSet;

use serde::Serialize;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, MapState, Window};

use crate::process;

/// Окно верхнего уровня, которое может быть окном запущенной игры.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub id: u32,
    /// `_NET_WM_PID`; `0`, если клиент его не выставил.
    pub pid: u32,
    pub title: String,
    pub class: String,
    pub width: u32,
    pub height: u32,
}

fn intern(conn: &impl Connection, name: &[u8]) -> Option<Atom> {
    conn.intern_atom(false, name).ok()?.reply().ok().map(|reply| reply.atom)
}

/// Окна верхнего уровня: `_NET_CLIENT_LIST` плюс прямые дети root.
///
/// Список WM не содержит override-redirect окна (например, полноэкранные
/// окна wine), поэтому дополнительно обходим дерево root. Дубликаты
/// отбрасываются.
fn top_level_windows(conn: &impl Connection, root: Window) -> Vec<Window> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();

    if let Some(list_atom) = intern(conn, b"_NET_CLIENT_LIST") {
        if let Ok(cookie) = conn.get_property(false, root, list_atom, AtomEnum::WINDOW, 0, u32::MAX) {
            if let Ok(reply) = cookie.reply() {
                if let Some(values) = reply.value32() {
                    for window in values {
                        if seen.insert(window) {
                            result.push(window);
                        }
                    }
                }
            }
        }
    }

    if let Ok(cookie) = conn.query_tree(root) {
        if let Ok(reply) = cookie.reply() {
            for window in reply.children {
                if seen.insert(window) {
                    result.push(window);
                }
            }
        }
    }

    result
}

/// Значение свойства как строка. Берём `_NET_WM_NAME` (UTF-8), затем `WM_NAME`.
fn window_title(conn: &impl Connection, window: Window, net_wm_name: Option<Atom>) -> String {
    let mut atoms = Vec::new();
    if let Some(atom) = net_wm_name {
        atoms.push(atom);
    }
    if let Some(atom) = intern(conn, b"WM_NAME") {
        atoms.push(atom);
    }

    for atom in atoms {
        if let Ok(cookie) = conn.get_property(false, window, atom, AtomEnum::ANY, 0, 1024) {
            if let Ok(reply) = cookie.reply() {
                if reply.format == 8 && !reply.value.is_empty() {
                    return String::from_utf8_lossy(&reply.value).trim_end_matches('\0').to_string();
                }
            }
        }
    }

    String::new()
}

/// `WM_CLASS` — два NUL-разделённых имени: instance и class.
fn window_class(conn: &impl Connection, window: Window) -> (String, String) {
    let Some(atom) = intern(conn, b"WM_CLASS") else {
        return (String::new(), String::new());
    };

    let Ok(cookie) = conn.get_property(false, window, atom, AtomEnum::ANY, 0, 1024) else {
        return (String::new(), String::new());
    };
    let Ok(reply) = cookie.reply() else {
        return (String::new(), String::new());
    };
    if reply.format != 8 {
        return (String::new(), String::new());
    }

    let mut parts = reply.value.split(|byte| *byte == 0);
    let instance = parts
        .next()
        .map(|part| String::from_utf8_lossy(part).to_string())
        .unwrap_or_default();
    let class = parts
        .next()
        .map(|part| String::from_utf8_lossy(part).to_string())
        .unwrap_or_default();

    (instance, class)
}

fn window_pid(conn: &impl Connection, window: Window, net_wm_pid: Option<Atom>) -> u32 {
    let Some(atom) = net_wm_pid else {
        return 0;
    };
    let Ok(cookie) = conn.get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1) else {
        return 0;
    };
    let Ok(reply) = cookie.reply() else {
        return 0;
    };

    reply.value32().and_then(|mut values| values.next()).unwrap_or(0)
}

/// Минимальный размер настоящего окна приложения. Wine создаёт 1×1
/// служебные окна (IME/helper), а игровые диалоги/сплэши заметно больше.
const MIN_GAME_WINDOW_SIZE: u16 = 64;

/// Все видимые окна верхнего уровня. Нужен как baseline перед запуском:
/// окно игры получает новый X11 id, даже если его `_NET_WM_PID` попал в
/// отдельный PID namespace контейнера.
pub fn snapshot() -> anyhow::Result<Vec<WindowInfo>> {
    scan(0, None, &[])
}

/// Найти видимые окна игры для дерева процессов `root_pid`.
///
/// Окно считается игровым, если:
/// - его `_NET_WM_PID` — потомок `root_pid`; или
/// - `WM_CLASS` совпадает с именем exe (Wine может запускать игру из
///   заранее созданного wineserver); или
/// - это новое окно после baseline достаточно крупного размера. Последнее
///   покрывает PID namespace pressure-vessel: `_NET_WM_PID` внутри
///   контейнера не совпадает с host PID, а `WM_CLASS` может быть от
///   launcher'а, а не от exe из конфига.
///
/// `ignored` — id окон, снятых до запуска; старые окна не считаются игрой.
pub fn for_process_tree(
    root_pid: u32,
    executable: Option<&str>,
    ignored: &[u32],
) -> anyhow::Result<Vec<WindowInfo>> {
    if root_pid == 0 {
        return Ok(Vec::new());
    }

    scan(root_pid, executable, ignored)
}

/// Можно ли использовать окно как источник кадра захвата.
/// InputOnly-окна X11 имеют depth = 0 и не являются drawable: XGetImage /
/// XShmGetImage для них невозможен, поэтому детектор игры их игнорирует.
fn is_drawable_game_window(depth: u8, width: u16, height: u16, viewable: bool) -> bool {
    viewable && depth != 0 && width > 1 && height > 1
}

fn scan(root_pid: u32, executable: Option<&str>, ignored: &[u32]) -> anyhow::Result<Vec<WindowInfo>> {
    if std::env::var_os("DISPLAY").is_none() {
        return Ok(Vec::new());
    }

    let tree: HashSet<u32> = if root_pid == 0 {
        HashSet::new()
    } else {
        process::descendants(root_pid).into_iter().collect()
    };
    let ignored: HashSet<u32> = ignored.iter().copied().collect();
    let expected_class: Option<String> = executable
        .map(|name| name.trim().to_lowercase())
        .filter(|name| !name.is_empty());

    let (conn, screen_num) = match x11rb::connect(None) {
        Ok(connection) => connection,
        Err(error) => {
            log::debug!("[window] X11 connect failed: {error}");
            return Ok(Vec::new());
        }
    };
    let root = conn.setup().roots[screen_num].root;

    let net_wm_pid = intern(&conn, b"_NET_WM_PID");
    let net_wm_name = intern(&conn, b"_NET_WM_NAME");
    let mut result = Vec::new();

    for window in top_level_windows(&conn, root) {
        let Some(attributes) = conn
            .get_window_attributes(window)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        else {
            continue;
        };
        let Some(geometry) = conn
            .get_geometry(window)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        else {
            continue;
        };

        // `MapState::VIEWABLE` — окно реально на экране. 1×1 — служебные
        // окна wine (IME, helper) с тем же WM_CLASS, что у игры.
        let viewable = MapState::VIEWABLE == attributes.map_state;
        if !is_drawable_game_window(geometry.depth, geometry.width, geometry.height, viewable) {
            continue;
        }

        if root_pid != 0 && ignored.contains(&window) {
            continue;
        }

        let pid = window_pid(&conn, window, net_wm_pid);
        let (instance, class) = window_class(&conn, window);
        let belongs_by_pid = pid != 0 && tree.contains(&pid);

        let belongs_by_class = expected_class.as_deref().is_some_and(|expected| {
            // Wine выставляет в WM_CLASS имя exe; instance и class обычно
            // совпадают, но сравниваем оба на случай разных регистров.
            instance.eq_ignore_ascii_case(expected) || class.eq_ignore_ascii_case(expected)
        });

        let new_large_window = root_pid != 0
            && geometry.width >= MIN_GAME_WINDOW_SIZE
            && geometry.height >= MIN_GAME_WINDOW_SIZE;

        // `snapshot()` (root_pid=0) отдаёт все видимые окна; детектор игры
        // принимает совпадение по PID/class либо новое крупное окно.
        if root_pid != 0 && !belongs_by_pid && !belongs_by_class && !new_large_window {
            continue;
        }

        result.push(WindowInfo {
            id: window,
            pid,
            title: window_title(&conn, window, net_wm_name),
            class,
            width: u32::from(geometry.width),
            height: u32::from(geometry.height),
        });
    }

    result.sort_by_key(|window| window.id);
    Ok(result)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_only_windows_are_not_game_candidates() {
        assert!(!is_drawable_game_window(0, 1920, 1080, true));
        assert!(is_drawable_game_window(24, 1920, 1080, true));
        assert!(is_drawable_game_window(32, 800, 600, true));
        assert!(!is_drawable_game_window(24, 1, 1, true));
        assert!(!is_drawable_game_window(24, 800, 600, false));
    }
}
