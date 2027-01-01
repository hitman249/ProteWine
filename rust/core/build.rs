//! Сборка C-мостов, динамически загружающих системные мультимедийные
//! библиотеки (VA-API, NVENC, NVDEC, PipeWire, D-Bus). В бинарь попадают
//! только сами мосты; драйверы и библиотеки остаются внешними.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let native = manifest_dir.join("src/streaming/native");
    let include = native.join("include");
    let sources = [
        "portal_shim.c",
        "pw_shim.c",
        "va_shim.c",
        "nvenc_shim.c",
        "nvdec_shim.c",
        "webrtc_shim.c",
    ];
    let mut build = cc::Build::new();
    build
        .include(&include)
        .include(include.join("dbus-1.0"))
        .include(include.join("dbus-arch"))
        .flag_if_supported("-std=gnu11")
        .flag_if_supported("-fPIC")
        .flag_if_supported("-fno-strict-aliasing")
        .warnings(false)
        .opt_level(2);
    for source in sources {
        let path = native.join(source);
        println!("cargo:rerun-if-changed={}", path.display());
        build.file(path);
    }
    println!("cargo:rerun-if-changed={}", include.display());
    build.compile("pws_shims");
}
