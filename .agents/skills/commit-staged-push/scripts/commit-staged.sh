#!/usr/bin/env bash
# Коммит только проиндексированных файлов и пуш текущей ветки в её upstream.
# Использование: bash commit-staged.sh <файл-сообщения>
#
# Скрипт ничего не добавляет в индекс и не трогает unstaged/untracked файлы.
# Сообщение коммита читает из файла (первая строка — заголовок, остальное — тело).
set -euo pipefail

msg_file=${1:?укажите файл сообщения коммита}
[[ -s $msg_file ]] || { printf 'сообщение коммита пустое: %s\n' "$msg_file" >&2; exit 1; }

subject=$(sed -n '1p' "$msg_file")
[[ -n ${subject//[[:space:]]/} ]] || { echo 'первая строка сообщения пуста' >&2; exit 1; }
(( ${#subject} <= 72 )) || printf 'предупреждение: заголовок длиннее 72 символов (%d)\n' "${#subject}" >&2

git rev-parse --is-inside-work-tree >/dev/null 2>&1 || { echo 'не git-репозиторий' >&2; exit 1; }

staged_list=$(git diff --cached --name-only -z | tr '\0' '\n' | sed '/^$/d' | sort)
if [[ -z $staged_list ]]; then
  echo 'в индексе нет изменений — коммитить нечего' >&2
  exit 1
fi

branch=$(git branch --show-current)
if [[ -z $branch ]]; then
  echo 'detached HEAD: сначала переключитесь на ветку' >&2
  exit 1
fi

case $branch in
  main | master) printf 'предупреждение: пуш в %s; защищённая ветка может отклонить push\n' "$branch" >&2 ;;
esac

# Индекс фиксируется в коммите как есть; -a и дополнительные git add запрещены.
if ! git commit -F "$msg_file"; then
  echo 'коммит не создан; сообщение сохранено в файле для повторной попытки' >&2
  exit 1
fi

# Хуки могли изменить индекс. Коммит должен содержать ровно staged-файлы.
committed_list=$(git show --pretty=format: --name-only -z HEAD | tr '\0' '\n' | sed '/^$/d' | sort)
if [[ $committed_list != "$staged_list" ]]; then
  echo 'состав коммита не совпал с индексом — пуш не выполнен' >&2
  diff <(printf '%s\n' "$staged_list") <(printf '%s\n' "$committed_list") >&2 || true
  exit 1
fi

if git rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1; then
  git push
else
  git push -u origin HEAD
fi

upstream=$(git rev-parse --abbrev-ref --symbolic-full-name '@{u}')
if [[ $(git rev-parse HEAD) != $(git rev-parse "$upstream") ]]; then
  printf 'после push HEAD не совпал с %s\n' "$upstream" >&2
  exit 1
fi

echo '----'
echo "коммит: $(git log --oneline -1)"
echo "ветка: $branch → $upstream"
echo 'файлы коммита:'
printf '%s\n' "$committed_list" | sed 's/^/  /'
remaining=$(git status --short)
if [[ -n $remaining ]]; then
  echo 'вне коммита (unstaged/untracked):'
  printf '%s\n' "$remaining"
fi
