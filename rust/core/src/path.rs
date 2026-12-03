//! Пути: тонкая обёртка над std::path с семантикой Node `path`.

use std::path::{Component, Path, PathBuf};

pub const SEP: &str = "/";

pub fn join(parts: &[String]) -> String {
    parts.iter().fold(PathBuf::new(), |acc, part| acc.join(part)).to_string_lossy().into_owned()
}

pub fn dirname(path: &str) -> String {
    Path::new(path)
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_else(|| ".".to_string())
}

pub fn basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn resolve(path: &str) -> String {
    match std::fs::canonicalize(path) {
        Ok(resolved) => resolved.to_string_lossy().into_owned(),
        Err(_) => absolute_lexical(path).to_string_lossy().into_owned(),
    }
}

/// Абсолютный путь без обращения к ФС: `..` разворачивается лексически.
fn absolute_lexical(path: &str) -> PathBuf {
    let path = Path::new(path);
    let base = if path.is_absolute() {
        PathBuf::new()
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
    };
    let mut out: Vec<Component> = Vec::new();
    let joined = base.join(path);
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out.iter().collect()
}

pub fn relative(from: &str, to: &str) -> String {
    let from = absolute_lexical(from);
    let to = absolute_lexical(to);
    let from_parts: Vec<_> = from.components().collect();
    let to_parts: Vec<_> = to.components().collect();
    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(left, right)| left == right)
        .count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_parts.len() {
        parts.push("..".to_string());
    }
    for component in &to_parts[common..] {
        parts.push(component.as_os_str().to_string_lossy().into_owned());
    }
    if parts.is_empty() {
        return ".".to_string();
    }
    parts.join(SEP)
}

pub fn extname(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default()
}
