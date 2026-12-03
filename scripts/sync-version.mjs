/**
 * Единственный источник версии приложения — `package.json`.
 *
 * `rust/app/Cargo.toml` и `package-lock.json` держат собственную копию версии.
 * Скрипт переносит в них значение из `package.json`, чтобы версия крейта и
 * lock-файла не расходились с приложением при подъёме версии в одном месте.
 *
 * Runtime-версия Rust отсюда не берётся: `rust/app/build.rs` читает
 * `package.json` напрямую и зашивает значение в `PROTEWINE_VERSION`.
 */
import {existsSync, readFileSync, writeFileSync} from 'node:fs';
import {dirname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const packagePath = join(root, 'package.json');
const version = JSON.parse(readFileSync(packagePath, 'utf8')).version;

if (typeof version !== 'string' || version.length === 0) {
  throw new Error(`${packagePath}: отсутствует строковое поле version`);
}

/** Первое `version = "..."` в Cargo.toml — версия крейта, метаданные сборки. */
function syncCargoToml() {
  const path = join(root, 'rust/app/Cargo.toml');
  const source = readFileSync(path, 'utf8');
  const pattern = /^version\s*=\s*"[^"]*"$/m;

  if (!pattern.test(source)) {
    throw new Error(`${path}: не найдено поле version`);
  }

  const updated = source.replace(pattern, `version = "${version}"`);

  if (updated !== source) {
    writeFileSync(path, updated);
  }
}

/** npm пишет версию корневого пакета в двух местах lock-файла. */
function syncPackageLock() {
  const path = join(root, 'package-lock.json');

  if (!existsSync(path)) {
    return;
  }

  const source = readFileSync(path, 'utf8');
  const lock = JSON.parse(source);
  lock.version = version;

  if (lock.packages && lock.packages['']) {
    lock.packages[''].version = version;
  }

  const updated = `${JSON.stringify(lock, null, 2)}\n`;

  if (updated !== source) {
    writeFileSync(path, updated);
  }
}

syncCargoToml();
syncPackageLock();
console.log(`[sync-version] ${version}`);
