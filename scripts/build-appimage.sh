#!/usr/bin/env bash
# Один файл AppImage: внутри UPX-сжатый бинарь, .desktop и иконка (.DirIcon).
# Иконка путешествует вместе с приложением, а не лежит рядом отдельным PNG.
set -euo pipefail

cd "$(dirname "$0")/.."

ARCH="$(uname -m)"
if [ "$ARCH" != "x86_64" ]; then
  echo "[appimage] поддерживается только x86_64 (сейчас $ARCH)" >&2
  exit 1
fi

for tool in upx curl sha256sum; do
  if ! command -v "$tool" >/dev/null; then
    echo "[appimage] нужен $tool в PATH" >&2
    exit 1
  fi
done

# SKIP_BUILD=1 переиспользует уже собранный dist/protewine.
if [ "${SKIP_BUILD:-0}" != "1" ]; then
  bash scripts/build-binary.sh
fi

OUT_DIR=dist/appimage
APPDIR="$OUT_DIR/AppDir"
APPIMAGE="$OUT_DIR/protewine-x86_64.AppImage"
# appimagetool пишет файл на месте: если старый AppImage ещё запущен, запись
# получит ETXTBSY. Поэтому сборка идёт в .new, а финальный файл подменяется rename.
APPIMAGE_TMP="$APPIMAGE.new"
TOOL="$OUT_DIR/tools/appimagetool-x86_64.AppImage"
TOOL_URL="https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage"
# Тот же статический appimagetool 1.9.1: его рантайм не требует libfuse2.
TOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0

mkdir -p "$OUT_DIR/tools"
if ! echo "$TOOL_SHA256  $TOOL" | sha256sum -c --status >/dev/null 2>&1; then
  curl -fsSL -o "$TOOL" "$TOOL_URL"
  echo "$TOOL_SHA256  $TOOL" | sha256sum -c --quiet
fi
chmod +x "$TOOL"

rm -rf "$APPDIR"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/512x512/apps"

install -m755 dist/protewine "$APPDIR/usr/bin/protewine"
# UPX с теми же флагами, что в `yarn upx` (package.json). Пакуем копию внутри
# AppDir: dist/protewine остаётся несжатым для запуска и отладки.
upx --best --lzma "$APPDIR/usr/bin/protewine"

install -m644 packaging/protewine.desktop "$APPDIR/usr/share/applications/protewine.desktop"
ln -s usr/share/applications/protewine.desktop "$APPDIR/protewine.desktop"

install -m644 assets/icon.png "$APPDIR/usr/share/icons/hicolor/512x512/apps/protewine.png"
# appimagetool ищет `Icon=` из .desktop в корне AppDir, а не только в hicolor.
ln -s usr/share/icons/hicolor/512x512/apps/protewine.png "$APPDIR/protewine.png"
install -m644 assets/icon.png "$APPDIR/.DirIcon"

# AppRun — то, что запускает AppImage runtime; символическая ссылка на бинарь.
ln -s usr/bin/protewine "$APPDIR/AppRun"

# appimagetool сам собран как AppImage: extract-and-run работает без libfuse2.
rm -f "$APPIMAGE_TMP"
ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 \
  "$TOOL" --no-appstream "$APPDIR" "$APPIMAGE_TMP"
mv -f "$APPIMAGE_TMP" "$APPIMAGE"

printf '[appimage] %s: %s (payload %s)\n' \
  "$APPIMAGE" \
  "$(du -h "$APPIMAGE" | cut -f1)" \
  "$(du -h "$APPDIR/usr/bin/protewine" | cut -f1)"
