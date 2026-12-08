---
name: create-release
description: "Релиз ProteWine: поднять версию, собрать AppImage, закоммитить и запушить изменения, создать тег и GitHub-релиз через gh с ассетом start. Используй, когда нужно выпустить релиз, поднять версию приложения, собрать AppImage или опубликовать GitHub release."
argument-hint: "[версия | patch | minor | major]"
---

# Создание релиза ProteWine

Скилл выпускает ровно один релиз за запуск:

1. поднимает версию приложения;
2. собирает AppImage;
3. коммитит и пушит изменившиеся файлы с сообщением `Release X.Y.Z`;
4. создаёт тег `X.Y.Z` (без `v`) и GitHub-релиз `ProteWine X.Y.Z` с
   английским описанием изменений с прошлого релиза;
5. переименовывает собранный AppImage в `start` и прикрепляет к релизу.

Аргумент: точная версия `X.Y.Z` либо `patch` (по умолчанию), `minor`,
`major`. Ответ пользователю — на русском, тело релиза — на английском.

## Инварианты

- Версия только в формате `X.Y.Z`; тег — ровно эта версия, без приставки `v`.
- Название релиза — ровно `ProteWine X.Y.Z`.
- Ассет релиза — ровно один файл с именем `start`.
- Релиз создаётся через `gh`; GitHub сам создаёт тег из указанного коммита.
- Коммит содержит только изменившиеся tracked-файлы. `git add -A`,
  `git commit -a` и добавление `dist/` запрещены.
- В коммит попадают только изменения, относящиеся к релизу. Несвязанные
  правки и мусорные untracked-файлы остаются вне коммита.
- Сообщение коммита — ровно `Release X.Y.Z`, одна строка, без тела.
- Пуш — текущей ветки `main` в её upstream. Никаких `--force`,
  `--force-with-lease`, `--all`, `--tags`, удаления и перемещения тегов.
- Один релиз за запуск. На входе, если тег или релиз уже существует,
  остановись: не перезаписывай и не удаляй без явного указания.
  Восстановление после частичного сбоя — только по разделу ошибок.
- Описание релиза строится по реальному диффу с прошлого релиза. Нельзя
  выдумывать изменения или пересказывать имена файлов.

## 0. Предварительные проверки

Работай из корня репозитория:

```sh
root=$(git rev-parse --show-toplevel)
cd "$root"
```

Проверь ветку, индекс и синхронизацию с сервером:

```sh
git fetch origin --tags --prune
branch=$(git branch --show-current)
git status --short
git diff --cached --name-only
git fetch origin main
git merge-base --is-ancestor origin/main HEAD
git log --oneline origin/main..HEAD
```

Остановись, если:

- ветка не `main` или HEAD detached;
- в индексе уже есть staged-файлы (их состав не должен смешиваться с
  релизным коммитом);
- локальный `main` отстаёт от `origin/main`;
- среди неотправленных коммитов (`origin/main..HEAD`) есть не относящиеся
  к релизу: они попадут в пуш и в notes, поэтому сначала разберись с ними;
- идёт merge/rebase/cherry-pick (`.git/MERGE_HEAD`, `.git/rebase-*`);
- в `git status` есть untracked-файлы, которые нужны релизу: перечисли их
  и спроси пользователя, добавлять ли их явно. Игнорируемые `dist/`, логи
  и временные файлы не добавляй никогда;
- среди изменений есть секреты (`.env`, `*.pem`, `*.key`, `id_rsa*`,
  `credentials*`, маркеры `BEGIN ... PRIVATE KEY`, `ghp_`, `glpat-`, `AKIA`).
  Значения секретов не печатай.

Проверь `gh` и определи репозиторий:

```sh
gh auth status
repo=$(gh repo view --json nameWithOwner -q .nameWithOwner)
```

Требуются `gh`, `git`, `npm`, `node`, `jq`, `yarn`, `upx`, `curl`, `sha256sum`.

## 1. Рассчитай версию и проверь её уникальность

```sh
current=$(node -p "JSON.parse(require('node:fs').readFileSync('package.json','utf8')).version")
arg=${1:-patch}

if [[ $arg == patch || $arg == minor || $arg == major ]]; then
  version=$(node -e '
    const [major, minor, patch] = process.argv[1].split(".").map(Number);
    const kind = process.argv[2];
    if (kind === "major") console.log(`${major + 1}.0.0`);
    else if (kind === "minor") console.log(`${major}.${minor + 1}.0`);
    else console.log(`${major}.${minor}.${patch + 1}`);
  ' "$current" "$arg")
else
  version=$arg
fi
```

Проверь формат и рост версии:

```sh
[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || {
  echo "версия должна быть X.Y.Z без ведущих нулей"; exit 1;
}
[[ $version != "$current" ]] || { echo "версия не изменилась"; exit 1; }
[[ $(printf '%s\n%s\n' "$current" "$version" | sort -V | tail -n1) == "$version" ]] || {
  echo "новая версия должна быть больше текущей"; exit 1;
}
```

Тег и релиз не должны существовать ни локально, ни на GitHub:

```sh
git rev-parse -q --verify "refs/tags/$version" >/dev/null && { echo "тег уже есть"; exit 1; }
gh release view "$version" --repo "$repo" >/dev/null 2>&1 && { echo "релиз уже есть"; exit 1; }
```

Определи прошлый релиз для будущих notes:

```sh
prev=$(gh release list --repo "$repo" --exclude-drafts --exclude-pre-releases \
  --limit 1 --json tagName -q '.[0].tagName // empty')
if [[ -n $prev ]]; then
  git rev-parse -q --verify "refs/tags/$prev^{commit}" >/dev/null || {
    echo "тег прошлого релиза $prev не найден локально"; exit 1;
  }
  git merge-base --is-ancestor "$prev" HEAD || {
    echo "тег прошлого релиза $prev не является предком HEAD"; exit 1;
  }
fi
```

Если прошлого релиза нет (`prev` пуст), notes описывают всю историю
проекта, а `Full changelog` ведёт на `/commits`.

Если в рабочем дереве есть изменения кода, типов или Svelte-компонентов,
до коммита выполни проверку проекта и остановись при ошибках:

```sh
yarn run typecheck
```

## 2. Подними версию

```sh
bash .agents/skills/create-release/scripts/bump-version.sh "$version"
```

Скрипт обновляет `package.json`, `package-lock.json` и
`rust/app/Cargo.toml` из единственного источника версии. `rust/Cargo.lock`
обновит cargo во время сборки AppImage (шаг 3).

Проверь три синхронизированных файла:

```sh
jq -r .version package.json
jq -r '.packages[""].version' package-lock.json
awk -F'"' '/^\[package\]/{s=$0} s=="[package]" && /^version = /{print $2; exit}' rust/app/Cargo.toml
```

Все три значения должны совпасть с `$version`.

Посмотри дифф версии и убедись, что в файлах версии изменились только
строки версии:

```sh
git diff --stat
git diff -- package.json package-lock.json rust/app/Cargo.toml rust/Cargo.lock
```

## 3. Собери AppImage

```sh
yarn run build:appimage
```

Скрипт собирает `dist/protewine`, кладёт его в AppDir, сжимает UPX и
выпускает один файл:

```sh
appimage=dist/appimage/protewine-x86_64.AppImage
test -x "$appimage"
[[ $(stat -c %s "$appimage") -gt 1048576 ]] || { echo "AppImage подозрительно мал"; exit 1; }
sha256sum "$appimage"
du -h "$appimage"

# cargo переносит версию из Cargo.toml в Cargo.lock во время сборки.
awk -F'"' '/^\[\[package\]\]/{t=0} /^name = "protewine"/{t=1;next} t && /^version = /{print $2; exit}' rust/Cargo.lock

# Зашитая в бинарь версия должна совпасть с новой версией приложения.
./dist/protewine --version
```

Значение из `rust/Cargo.lock` и вывод `./dist/protewine --version`
(`ProteWine $version`) должны совпасть с `$version`. Если cargo не обновил
lock-файл — остановись и не коммить расходящиеся версии.

При падении сборки остановись: чинить и пересобирать, но не коммитить
версию и не создавать релиз с недособранным ассетом.

## 4. Закоммить и запушь изменившиеся файлы

Сначала посмотри, что изменилось:

```sh
git status --short
```

Если до bump дерево было чистым, ожидаемый набор — ровно четыре файла:
`package.json`, `package-lock.json`, `rust/app/Cargo.toml`,
`rust/Cargo.lock`. Любые другие tracked-изменения должны быть осознанной
частью релиза.

В коммит должны попасть только tracked-изменения, относящиеся к релизу.
Stage только их:

```sh
git add -u
```

Если пользователь подтвердил нужные новые файлы, добавь их явно по путям:

```sh
git add -- path/to/new-file.ts
```

Проверь состав индекса и отсутствие мусора/секретов:

```sh
git diff --cached --name-status
git diff --cached --stat
```

Если в индексе оказались несвязанные правки или `dist/` — остановись и
спроси пользователя, как разделить коммиты. Сообщение коммита пишется
ровно одной строкой:

```sh
git commit -m "Release $version"
```

Запушь текущую ветку `main` без force:

```sh
git push
```

Если upstream не настроен: `git push -u origin main`. Проверь, что пуш
прошёл и локальный HEAD совпал с сервером:

```sh
git fetch origin main --tags
[[ $(git rev-parse HEAD) == $(git rev-parse origin/main) ]] || {
  echo "HEAD не совпал с origin/main"; exit 1;
}
git log --oneline -1
git show --stat --oneline HEAD
```

При reject от сервера остановись, сделай `git fetch` и разберись с
расхождением через merge/rebase. Force-push запрещён.

## 5. Составь английские release notes

Диапазон изменений — от прошлого релиза до только что запушенного коммита:

```sh
if [[ -n $prev ]]; then
  git log --no-merges --format='%h %s' "$prev..HEAD"
  git diff --stat "$prev..HEAD"
else
  git log --no-merges --format='%h %s'
  git diff --stat "$(git rev-list --max-parents=0 HEAD)..HEAD"
fi
```

Прочитай содержательные диффы изменённых файлов. Коммит `Release $version`
игнорируй: он меняет только версию.

Notes пиши на английском в `dist/release/notes-$version.md`:

```sh
mkdir -p dist/release
```

Формат:

```markdown
Краткое описание релиза в одном-двух предложениях.

## Features
- Что появилось и зачем это пользователю.

## Fixes
- Что было сломано, как проявлялось и что исправлено.

## Docs
- Что обновлено в документации.

**Full changelog:** https://github.com/<owner>/<repo>/compare/<prev>...<version>
```

Правила:

- Только реальные изменения из `git log` и `git diff`; каждый пункт должен
  прослеживаться до коммита или диффа.
- Группируй по смыслу (Features, Graphics/Compatibility, Fixes, Docs,
  Internal — по необходимости), а не по файлам.
- Пиши пользовательский эффект: что изменилось, почему, какие ограничения.
- Отмечай заметные требования и несовместимости (например, обязательный
  runtime, миграцию настроек, новый размер загрузки).
- Не вставляй сырой список коммитов, не пиши «various improvements»,
  «minor changes», не добавляй эмодзи и упоминания AI.
- Не используй `gh release create --generate-notes`: автоматические notes
  перечисляют коммиты/PR, а не объясняют суть изменений.
- Если пользовательских изменений нет, честно напиши об этом и перечисли
  только внутренние изменения.
- Ссылка `Full changelog` — от тега прошлого релиза до тега нового:
  `https://github.com/<owner>/<repo>/compare/<prev>...<version>`.
  Для первого релиза вместо `compare` — `https://github.com/<owner>/<repo>/commits`.

## 6. Переименуй AppImage в `start`

```sh
mkdir -p dist/release
mv -f dist/appimage/protewine-x86_64.AppImage dist/release/start
test -x dist/release/start
local_size=$(stat -c %s dist/release/start)
sha256sum dist/release/start
```

Имя файла должно быть ровно `start`: `gh` берёт имя ассета из basename.

## 7. Создай тег и релиз, прикрепи `start`

Одна команда создаёт тег `$version` на текущем коммите, публикует релиз
с названием `ProteWine $version`, английским описанием и ассетом `start`:

```sh
commit=$(git rev-parse HEAD)

gh release create "$version" dist/release/start \
  --repo "$repo" \
  --target "$commit" \
  --title "ProteWine $version" \
  --notes-file "dist/release/notes-$version.md" \
  --latest
```

Не добавляй `--draft`, `--prerelease`, `--verify-tag`, `--generate-notes`
и приставку `v` к тегу.

## 8. Проверь релиз

Подтяни созданный тег и сверь его с запушенным коммитом:

```sh
git fetch --tags origin
[[ $(git rev-parse "$version^{commit}") == $(git rev-parse HEAD) ]] || {
  echo "тег указывает не на HEAD"; exit 1;
}
```

Проверь название, тег, флаги и ассеты:

```sh
gh release view "$version" --repo "$repo" \
  --json tagName,name,isDraft,isPrerelease,assets,body,url
```

Обязательные условия:

- `tagName` = `$version`, без `v`;
- `name` = `ProteWine $version`;
- `isDraft` = `false`, `isPrerelease` = `false`;
- в `assets` ровно один элемент с именем `start`;
- размер ассета совпадает с `local_size`;
- `body` не пустой и написан на английском.

Отдельно проверь, что GitHub считает релиз последним (`gh release view`
не отдаёт `isLatest`):

```sh
latest=$(gh api "repos/$repo/releases/latest" --jq .tag_name)
[[ $latest == "$version" ]] || { echo "релиз не стал latest"; exit 1; }
```

Сверка размера ассета:

```sh
remote_size=$(gh release view "$version" --repo "$repo" \
  --json assets --jq '.assets[] | select(.name == "start") | .size')
[[ $remote_size == "$local_size" ]] || { echo "размер start не совпал"; exit 1; }
```

## 9. Отчёт пользователю

Кратко, на русском:

- версия: `$current` → `$version`;
- хеш и заголовок релизного коммита, список вошедших файлов;
- ветка `main` → `origin/main`, результат пуша;
- тег и URL релиза;
- название релиза, факт `latest` (по `releases/latest`), ассет `start`
  и его размер;
- что осталось вне коммита (untracked/unstaged), если есть;
- какие проверки прошли (`typecheck`, сборка AppImage, сверка тега и ассета).

## Ошибки и восстановление

- **Версии разошлись** (`package.json`, `package-lock.json`,
  `rust/app/Cargo.toml`, `rust/Cargo.lock`): не коммить и не релизить.
  Перезапусти `bump-version.sh` и сборку, проверь дифф.
- **Сборка AppImage упала**: коммита и релиза нет. Исправь причину,
  пересобери, проверь размер и хеш.
- **Push отклонён**: не делай force-push. Сделай `git fetch`, покажи
  расхождение и предложи merge/rebase.
- **Тег уже существует**: остановись. Не удаляй и не перемещай тег.
  Если тег указывает на нужный HEAD, но релиза нет — создай только релиз
  без `--target`; если тег указывает на другой коммит — спроси пользователя.
- **Релиз создан, но `start` не загрузился**: не пересоздавай тег.
  Проверь релиз и повтори загрузку:
  `gh release upload "$version" dist/release/start --repo "$repo"`.
  `--clobber` — только по явному разрешению пользователя.
- **Notes пустые или не на английском**: исправь файл и обнови релиз:
  `gh release edit "$version" --repo "$repo" --notes-file "dist/release/notes-$version.md"`.
- **`gh release create` упал после создания тега**: тег может остаться.
  Проверь `git rev-parse "$version^{commit}"`; если это HEAD, повтори
  создание релиза с тем же тегом и ассетом. Не удаляй тег автоматически.
- **Не удалось определить прошлый релиз**: остановись и запроси тег
  у пользователя. Не подставляй «последний коммит» вместо релиза.
