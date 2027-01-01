#!/usr/bin/env bash
# Обёртка компилятора C/C++ и линкера для сборки ProteWine через Zig.
# Цель — glibc 2.39 (Ubuntu 24.04), чтобы бинарь не требовал более новую libc.
# cc-rs передаёт rust-трипл --target=x86_64-unknown-linux-gnu, который Zig не
# понимает; заменяем его на собственный трипл Zig с версией glibc.
set -euo pipefail

target="${PROTEWINE_ZIG_TARGET:-x86_64-linux-gnu.2.39}"
mode="cc"
case "${0##*/}" in
  *cxx*|*c++*) mode="c++" ;;
esac

# cc-rs определяет семейство компилятора через `zigcc --version`. Zig 0.14.1
# в этом режиме не принимает versioned-цель (`x86_64-linux-gnu.2.39`) и пишет
# ложный warning, поэтому для такой информационной команды цель не добавляем.
if [ "$#" -eq 1 ] && [ "$1" = "--version" ]; then
  exec "${ZIG:-zig}" "$mode" --version
fi

args=()
skip_target=0
for arg in "$@"; do
  if [ "$skip_target" = 1 ]; then
    skip_target=0
    continue
  fi
  case "$arg" in
    --target=*) continue ;;
    --target) skip_target=1; continue ;;
  esac
  args+=("$arg")
done

exec "${ZIG:-zig}" "$mode" -target "$target" "${args[@]}"
