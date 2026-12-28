#!/usr/bin/env bash
# Сборка одного Linux-бинаря ProteWine.
# Node/esbuild работают только здесь; в бинарь попадают готовый ui.js,
# QuickJS, GPUI-хост, Rust-core, шрифты и иконка.
set -euo pipefail

cd "$(dirname "$0")/.."

# Версия приложения живёт только в package.json; Cargo.toml и lock-файл
# получают её копию, чтобы метаданные сборки не расходились с приложением.
node scripts/sync-version.mjs
node scripts/build-ui.mjs
bash scripts/build-xinput-shim.sh

if ! command -v "${ZIG:-zig}" >/dev/null; then
  echo '[build] нужен zig в PATH (сборка идёт через zig cc с glibc 2.39)' >&2
  exit 1
fi

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/pw-target}"
export LIBRARY_PATH="${LIBRARY_PATH:-/tmp/syslibs}"

# GPUI X11 линкуется с libxkbcommon-x11; в некоторых дистрибутивах есть
# только версионированный .so.0, а линкеру нужен .so.
if [ ! -e "$LIBRARY_PATH/libxkbcommon-x11.so" ] && [ -e /usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0 ]; then
  mkdir -p "$LIBRARY_PATH"
  ln -sf /usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0 "$LIBRARY_PATH/libxkbcommon-x11.so"
fi

# Сборка через Zig нацелена на glibc 2.39 (Ubuntu 24.04), а не на libc хоста:
# иначе бинарь требует GLIBC_2.40+ и не запускается на 24.04. Обёртка
# scripts/zig-cc.sh транслирует rust-трипл в трипл Zig и выбирает cc/c++ по
# имени symlink. Zig не читает LIBRARY_PATH, поэтому путь библиотек передаётся
# линкеру через -L native.
ZIG_WRAPPER_DIR="$PWD/.build/zig"
mkdir -p "$ZIG_WRAPPER_DIR"
ln -sfn "$PWD/scripts/zig-cc.sh" "$ZIG_WRAPPER_DIR/zigcc"
ln -sfn "$PWD/scripts/zig-cc.sh" "$ZIG_WRAPPER_DIR/zigcxx"
export CC_x86_64_unknown_linux_gnu="$ZIG_WRAPPER_DIR/zigcc"
export CXX_x86_64_unknown_linux_gnu="$ZIG_WRAPPER_DIR/zigcxx"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$ZIG_WRAPPER_DIR/zigcc"
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-L native=$LIBRARY_PATH"

mkdir -p dist
(cd rust && cargo +1.97.1 run --release -p bytecode -- ../dist/ui.js ../dist/ui.qjs)
(cd rust && cargo +1.97.1 build --release -p protewine)
cp "$CARGO_TARGET_DIR/release/protewine" dist/protewine
strip --strip-all dist/protewine 2>/dev/null || true

printf '[build] dist/protewine: %s\n' "$(du -h dist/protewine | cut -f1)"
