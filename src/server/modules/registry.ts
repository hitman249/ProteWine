import {AbstractModule} from './abstract-module';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import type Kernels from './kernels';
import type {Kernel} from './kernels';
import type {App} from '../app';
import type {CoreRegistryApplyReport, CoreRegistryQueryReport} from '../../types/core';

/** Тип значения, которое редактор умеет изменять. */
export type RegistryValueKind = 'string' | 'dword';

/** Формат DWORD: только десятичные цифры или `0x` + hex-цифры. */
const DWORD_DECIMAL = /^\d+$/;
const DWORD_HEX = /^0x[0-9a-f]+$/i;

/** Корни реестра, которые нельзя удалить целиком. */
const REGISTRY_ROOTS: string[] = [
  'HKEY_LOCAL_MACHINE',
  'HKEY_CURRENT_USER',
  'HKEY_CLASSES_ROOT',
  'HKEY_CURRENT_CONFIG',
  'HKEY_USERS',
];

/**
 * Редактор реестра пользователя поверх нативного Rust-реестра.
 *
 * Чтение идёт через `core.registry.query`; изменения собираются в обычный
 * `.reg` и применяются `core.registry.apply`. `regedit` не запускается.
 */
export default class RegistryEditor extends AbstractModule {
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly kernels: Kernels;
  private readonly app: App;

  constructor(appFolders: AppFolders, fs: FileSystem, kernels: Kernels, app: App) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.kernels = kernels;
    this.app = app;
  }

  public async init(): Promise<void> {
  }

  public async get(key?: string): Promise<CoreRegistryQueryReport> {
    const kernel: Kernel = this.kernels.getKernel();
    const prefixDir: string = await kernel.getPrefixDir();

    return await core.registry.query({prefixDir, key});
  }

  /**
   * Полный путь ключа обязан начинаться с одного из корней. `[` и `]`
   * запрещены: иначе значение попало бы в разбор заголовка `[...]`.
   */
  private validateKey(path: string): string {
    const value: string = path.trim();
    const root: string = value.split('\\')[0].toUpperCase();

    if (!value || !REGISTRY_ROOTS.includes(root)) {
      throw new Error('Invalid registry key');
    }

    if (value.includes(']') || value.includes('[')) {
      throw new Error('Registry key contains an unsupported character');
    }

    if ('HKEY_USERS' === root && root === value.toUpperCase()) {
      throw new Error('HKEY_USERS is a synthetic root; edit .Default or the current user SID');
    }

    return value;
  }

  /**
   * Имя нового подключа не должно нести собственные разделители команд
   * `.reg`: `\`, `[` или `]` сломали бы строку `[parent\name]`.
   */
  private validateKeyName(path: string): string {
    const value: string = path.trim();

    if (!value) {
      throw new Error('Registry key name is empty');
    }

    if (value.includes('\\') || value.includes(']') || value.includes('[')) {
      throw new Error('Registry key name contains an unsupported character');
    }

    return value;
  }

  private escapeString(value: string): string {
    return value
      .replace(/\\/g, '\\\\')
      .replace(/"/g, '\\"')
      .replace(/\r/g, '\\r')
      .replace(/\n/g, '\\n');
  }

  private valueName(name: string): string {
    return name ? `"${this.escapeString(name)}"` : '@';
  }

  private parseDword(value: string): number {
    const text: string = value.trim();
    const parsed: number = DWORD_HEX.test(text)
      ? Number.parseInt(text.slice(2), 16)
      : DWORD_DECIMAL.test(text)
        ? Number.parseInt(text, 10)
        : Number.NaN;

    if (!Number.isInteger(parsed) || parsed < 0 || parsed > 0xffffffff) {
      throw new Error('DWORD value must be an integer from 0 to 4294967295');
    }

    return parsed;
  }

  /**
   * Применить `.reg`-патч. При живом wineserver его ветви в памяти перекрыли
   * бы файлы, поэтому сервер останавливается и импорт повторяется. Игровую
   * сессию не трогаем: редактирование реестра во время игры откладывается.
   */
  private async applyPatch(text: string): Promise<CoreRegistryApplyReport> {
    const kernel: Kernel = this.kernels.getKernel();
    const runningGame = this.app.getGames().getRunningGame();

    if (runningGame) {
      throw new Error('Stop the game before editing the registry');
    }

    const prefixDir: string = await kernel.getPrefixDir();
    const cacheDir: string = await this.appFolders.getCacheDir();

    if (!await this.fs.exists(cacheDir)) {
      await this.fs.mkdir(cacheDir);
    }

    const path: string = `${cacheDir}/registry-editor.reg`;
    await this.fs.filePutContents(path, text);

    try {
      let report: CoreRegistryApplyReport = await core.registry.apply({
        prefixDir,
        files: [path],
      });

      if (!report.applied && report.wineserverPid !== null) {
        await kernel.stopWineserver();

        report = await core.registry.apply({
          prefixDir,
          files: [path],
        });
      }

      if (!report.applied) {
        throw new Error(`Registry apply failed: ${report.problems.join('; ') || 'unknown error'}`);
      }

      if (report.problems.length > 0) {
        console.warn('[ProteWine] registry editor apply:', report.problems.join('\n'));
      }

      return report;
    } finally {
      if (await this.fs.exists(path)) {
        await this.fs.rm(path).catch((error: unknown): void => {
          // Уборка временного файла не должна превращать успешную правку
          // реестра в ошибку: следующий вызов всё равно перезапишет файл.
          console.warn('[ProteWine] registry editor cleanup failed:', error);
        });
      }
    }
  }

  private patchHeader(): string {
    return 'Windows Registry Editor Version 5.00\n';
  }

  public setValue(key: string, name: string, kind: RegistryValueKind, value: string): Promise<CoreRegistryApplyReport> {
    const target: string = this.validateKey(key);

    const line: string = 'string' === kind
      ? `${this.valueName(name)}="${this.escapeString(value)}"`
      : `${this.valueName(name)}=dword:${this.parseDword(value).toString(16).padStart(8, '0')}`;

    return this.applyPatch(`${this.patchHeader()}\n[${target}]\n${line}\n`);
  }

  public addValue(key: string, name: string, value: string): Promise<CoreRegistryApplyReport> {
    return this.setValue(key, name, 'string', value);
  }

  public deleteValue(key: string, name: string): Promise<CoreRegistryApplyReport> {
    const target: string = this.validateKey(key);

    return this.applyPatch(`${this.patchHeader()}\n[${target}]\n${this.valueName(name)}=-\n`);
  }

  public addKey(parent: string, name: string): Promise<CoreRegistryApplyReport> {
    const base: string = this.validateKey(parent);
    const child: string = this.validateKeyName(name);

    return this.applyPatch(`${this.patchHeader()}\n[${base}\\${child}]\n`);
  }

  public async deleteKey(key: string): Promise<CoreRegistryApplyReport> {
    const target: string = this.validateKey(key);
    const root: string = target.split('\\')[0].toUpperCase();

    if (root === target.toUpperCase()) {
      throw new Error('Registry root cannot be deleted');
    }

    const parent: string = target.slice(0, target.lastIndexOf('\\')).toUpperCase();

    if ('HKEY_USERS' === parent) {
      throw new Error('User profile roots cannot be deleted');
    }

    /**
     * Импорт разрешает симлинки, поэтому `[-link]` удалил бы цель ссылки
     * (`ControlSet001`), а не саму ссылку. Редактор такие ключи не удаляет.
     */
    const report: CoreRegistryQueryReport = await this.get(target);

    if (report.symlink) {
      throw new Error('Symbolic link keys cannot be deleted');
    }

    return await this.applyPatch(`${this.patchHeader()}\n[-${target}]\n`);
  }
}
