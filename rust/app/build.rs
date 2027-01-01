//! Версия приложения берётся из `package.json` в корне репозитория, а не из
//! `version` в `rust/app/Cargo.toml`: у Cargo это метаданные крейта, у
//! приложения единственный источник — `package.json`.
//!
//! `PROTEWINE_VERSION` зашивается в бинарь на этапе сборки и работает для любых
//! запусков cargo (`build`, `check`, `run`), не требуя переменных окружения.

use std::fs;

fn main() {
    // Корень репозитория: build.rs исполняется из каталога крейта `rust/app`.
    let manifest_path: &str = "../../package.json";

    println!("cargo:rerun-if-changed={manifest_path}");

    let source: String = fs::read_to_string(manifest_path)
        .expect("package.json must be in the repository root");
    let package: serde_json::Value = serde_json::from_str(&source)
        .expect("package.json must be valid JSON");
    let version: &str = package["version"]
        .as_str()
        .expect("package.json must contain a string version field");

    println!("cargo:rustc-env=PROTEWINE_VERSION={version}");
}
