import _ from 'lodash';
import type FileSystem from '../file-system';
import Utils from '../../helpers/utils';

/** Пункт меню `Storage → Games`, которым запущена игра. */
export enum GameLaunchMode {
  PLAY = 'Play',
  PLAY_FPS = 'Play & FPS',
  DEBUG = 'Debug',
}

export type GameLaunchLogInfo = {
  mode: GameLaunchMode,
  title: string,
  executable: string,
  arguments: string,
  command: string,
};

const LOG_FILE_EXTENSION: string = '.log';
const LAUNCH_FILE_SUFFIX: string = '_launch';
const MAX_NAME_CHARS: number = 48;
const INVALID_NAME_CHARS: RegExp = /[\\/:*?"<>|\u0000-\u001f]+/g;
const FLUSH_THRESHOLD_BYTES: number = 64 * 1024;
/** Пока игра работает, накопленный хвост уходит в файл раз в секунду. */
const FLUSH_INTERVAL_MS: number = 1000;

function pad(value: number, width: number = 2): string {
  return _.padStart(String(value), width, '0');
}

/** Метка времени для заголовка журнала: читаемая локальная дата с миллисекундами. */
function headerStamp(date: Date): string {
  return `${pad(date.getDate())}.${pad(date.getMonth() + 1)}.${date.getFullYear()} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}.${pad(date.getMilliseconds(), 3)}`;
}

/** Безопасная часть имени файла из названия игры. */
function fileNameSlug(title: string): string {
  const slug: string = String(title || '')
    .replace(INVALID_NAME_CHARS, '-')
    .replace(/\s+/g, ' ')
    .trim()
    .replace(/^[.\s-]+|[.\s-]+$/g, '')
    .slice(0, MAX_NAME_CHARS);

  return slug || 'game';
}

/**
 * Журнал запуска игры: заголовок, команда, весь stdout/stderr процесса
 * без ограничения числа строк и итог запуска. Пишется в `data/logs` файлом
 * по имени игры; каждый новый запуск перезаписывает журнал этой игры.
 *
 * Записи в файл идут батчами через `appendFile`, одна запись в полёте
 * сохраняет порядок: строка из кадра процесса не должна ждать отдельного
 * fs-вызова на каждую строку и тормозить кадровый цикл ProteWine. Ошибка
 * записи журнала не должна обрывать сам запуск игры.
 */
export default class GameLaunchLog {
  private readonly fs: FileSystem;
  private readonly path: string;

  private buffer: string[] = [];
  private bufferBytes: number = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private pending: Promise<void> = Promise.resolve();
  private flushing: boolean = false;
  private closed: boolean = false;
  private writeErrorLogged: boolean = false;

  private constructor(fs: FileSystem, path: string) {
    this.fs = fs;
    this.path = path;
  }

  public static async create(
    fs: FileSystem,
    logsDir: string,
    info: GameLaunchLogInfo,
  ): Promise<GameLaunchLog> {
    if (!await fs.mkdir(logsDir)) {
      throw new Error(`Cannot create logs directory: ${logsDir}`);
    }

    const path: string = `${logsDir}/${fileNameSlug(info.title)}${LAUNCH_FILE_SUFFIX}${LOG_FILE_EXTENSION}`;
    const log: GameLaunchLog = new GameLaunchLog(fs, path);
    const now: Date = new Date();
    const header: string = [
      '[ProteWine] Game launch log',
      `Date: ${headerStamp(now)}`,
      `Mode: ${info.mode}`,
      `Game: ${info.title || 'game'}`,
      `Executable: ${info.executable || ''}`,
      `Arguments: ${info.arguments || ''}`,
      `Command: ${info.command || ''}`,
      '--- launch ---',
      '',
    ].join('\n');

    await fs.filePutContents(path, header);

    return log;
  }

  public getPath(): string {
    return this.path;
  }

  private pushLine(line: string): void {
    const chunk: string = `${line}\n`;
    this.buffer.push(chunk);
    this.bufferBytes += chunk.length;
  }

  /**
   * Сброс накопленного буфера одной записью. Пока предыдущая запись в полёте,
   * новые строки только копятся: после её окончания весь накопленный хвост
   * уходит одним `appendFile`, а не отдельной задачей на каждый порог 64 KB.
   * Так длинный debug-лог не создаёт очередь из сотен кадров на закрытие.
   */
  private flush(): void {
    if (undefined !== this.timer) {
      clearTimeout(this.timer);
      this.timer = undefined;
    }

    if (this.flushing || 0 === this.buffer.length) {
      return;
    }

    this.flushing = true;
    const chunk: string = this.buffer.join('');
    this.buffer = [];
    this.bufferBytes = 0;

    this.pending = (async (): Promise<void> => {
      try {
        await this.fs.appendFile(this.path, chunk);
      } catch (error: unknown) {
        if (!this.writeErrorLogged) {
          this.writeErrorLogged = true;
          console.error('[ProteWine] launch log write failed:', Utils.formatError(error), this.path);
        }
      } finally {
        this.flushing = false;
        this.flush();
      }
    })();
  }

  /** Добавить строку журнала; порядок строк сохраняется. */
  public append(line: string): void {
    if (this.closed) {
      return;
    }

    this.pushLine(line);

    if (this.bufferBytes >= FLUSH_THRESHOLD_BYTES) {
      this.flush();
      return;
    }

    if (undefined === this.timer) {
      this.timer = setTimeout((): void => {
        this.timer = undefined;
        this.flush();
      }, FLUSH_INTERVAL_MS);
    }
  }

  /** Завершить журнал: дописать последнюю строку и сбросить остаток. */
  public async close(summary?: string): Promise<void> {
    if (this.closed) {
      while (this.flushing) {
        await this.pending;
      }
      return;
    }

    if (summary) {
      this.pushLine(summary);
    }

    this.closed = true;
    this.flush();

    while (this.flushing || 0 < this.buffer.length) {
      await this.pending;
    }
  }
}
