#!/usr/bin/env bash
# Сборка крошечных DLL-шимов xinput1_1..1_4 и xinput9_1_0 для XInput-плагина.
# Шим грузит xinputemu из C:\ProgramData\ProteWine\xinput\payload\<arch> и
# переживает FreeLibrary со стороны игры (поток xinputemu не теряет код).
# Требуется zig: он даёт mingw-таргеты x86/x64 без установленного mingw-w64.
set -euo pipefail

cd "$(dirname "$0")/.."

ZIG="${ZIG:-zig}"

if ! command -v "$ZIG" >/dev/null; then
  echo '[xinput-shim] нужен zig в PATH' >&2
  exit 1
fi

SRC_DIR="scripts/xinput-shim"
OUT_DIR="assets/xinput-shim"
LIBS=(xinput1_1 xinput1_2 xinput1_3 xinput1_4 xinput9_1_0)

mkdir -p "$OUT_DIR/x86" "$OUT_DIR/x64"

# -nostdlib/-ffreestanding убирают зависимость от UCRT: шим импортирует
# только KERNEL32. На x86 точка входа DllMain — stdcall с 12 байтами
# аргументов, поэтому у символа есть декорация @12.
for lib in "${LIBS[@]}"; do
  "$ZIG" cc -target x86-windows-gnu -shared -Os -s -nostdlib -ffreestanding \
    -Wl,--entry,DllMain@12 -lkernel32 \
    -o "$OUT_DIR/x86/$lib.dll" "$SRC_DIR/shim.c" "$SRC_DIR/$lib.def"
  "$ZIG" cc -target x86_64-windows-gnu -shared -Os -s -nostdlib -ffreestanding \
    -Wl,--entry,DllMain -lkernel32 \
    -o "$OUT_DIR/x64/$lib.dll" "$SRC_DIR/shim.c" "$SRC_DIR/$lib.def"
done

# lld кладёт рядом import-библиотеку shim.lib — в поставке она не нужна.
rm -f "$OUT_DIR/x86/shim.lib" "$OUT_DIR/x64/shim.lib"

printf '[xinput-shim] %s: %s\n' "$OUT_DIR" "$(du -sh "$OUT_DIR" | cut -f1)"
