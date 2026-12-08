#!/usr/bin/env bash
# Поднимает версию ProteWine из одного источника — package.json.
# package-lock.json и rust/app/Cargo.toml синхронизирует scripts/sync-version.mjs.
# rust/Cargo.lock обновляет cargo во время сборки AppImage (шаг 3 скилла).
#
# Использование: bash bump-version.sh <X.Y.Z>
# Скрипт не коммитит, не создаёт тег и не трогает индекс.
set -euo pipefail

version=${1:?укажите версию в формате X.Y.Z}

# Тег и название релиза не должны содержать приставку v или ведущие нули.
if [[ ! $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
  printf 'неверная версия: %s (нужен X.Y.Z без приставки v и ведущих нулей)\n' "$version" >&2
  exit 1
fi

root=$(git rev-parse --show-toplevel 2>/dev/null) || {
  echo 'не git-репозиторий' >&2
  exit 1
}
cd "$root"

required_files=(package.json package-lock.json rust/app/Cargo.toml scripts/sync-version.mjs)
for file in "${required_files[@]}"; do
  [[ -f $file ]] || { printf 'нет файла: %s\n' "$file" >&2; exit 1; }
done

current=$(node -p "JSON.parse(require('node:fs').readFileSync('package.json','utf8')).version")
if [[ ! $current =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
  printf 'текущая версия в package.json не X.Y.Z: %s\n' "$current" >&2
  exit 1
fi

if [[ $version == "$current" ]]; then
  printf 'версия не изменилась: %s\n' "$version" >&2
  exit 1
fi

# sort -V даёт корректное сравнение числовых компонентов версии.
if [[ $(printf '%s\n%s\n' "$current" "$version" | sort -V | tail -n1) != "$version" ]]; then
  printf 'новая версия %s должна быть больше текущей %s\n' "$version" "$current" >&2
  exit 1
fi

# npm обновляет package.json и package-lock.json без коммита и git-тега.
npm version "$version" --no-git-tag-version --ignore-scripts >/dev/null

# Единственный источник версии — package.json. Скрипт проекта переносит её
# в rust/app/Cargo.toml и в два места package-lock.json.
node scripts/sync-version.mjs >/dev/null

package_version=$(node -p "JSON.parse(require('node:fs').readFileSync('package.json','utf8')).version")
lock_version=$(node -p "JSON.parse(require('node:fs').readFileSync('package-lock.json','utf8')).packages[''].version")
cargo_version=$(awk -F'"' '
  /^\[/ { section = $0 }
  section == "[package]" && /^version[[:space:]]*=/ { print $2; exit }
' rust/app/Cargo.toml)

if [[ $package_version != "$version" || $lock_version != "$version" || $cargo_version != "$version" ]]; then
  printf 'версии разошлись: package.json=%s package-lock.json=%s Cargo.toml=%s, ожидалось %s\n' \
    "$package_version" "$lock_version" "$cargo_version" "$version" >&2
  exit 1
fi

printf '[bump-version] %s → %s\n' "$current" "$version"
git diff --stat -- package.json package-lock.json rust/app/Cargo.toml
