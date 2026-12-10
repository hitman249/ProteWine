import _ from 'lodash';
import Utils from './utils';
import EventListener from './event-listener';
import type {CoreWalkEntry} from '../../types/core';
import type {Progress} from '../modules/archiver';
import type FileSystem from '../modules/file-system';

export enum CopyDirEvent {
  PROGRESS = 'progress',
}

/** Тип записи обхода `core.fs.walk`; значения совпадают с `CoreWalkKind`. */
export enum ScanKind {
  FILE = 'file',
  DIR = 'dir',
  SYMLINK = 'symlink',
}

export type Options = {
  overwrite?: boolean,
  follow?: boolean,
};

export default class CopyDir extends EventListener {
  private readonly fs: FileSystem;
  private readonly src: string;
  private readonly dest: string;

  private entries: CoreWalkEntry[];

  constructor(fs: FileSystem, src: string, dest: string = '') {
    super();

    this.fs = fs;
    this.src = _.trimEnd(src, '/');
    this.dest = _.trimEnd(dest, '/');
  }

  public async move({overwrite = true}: Options = {}): Promise<void> {
    await core.fs.mv(this.src, this.dest, {overwrite});
  }

  public async copy({overwrite = true}: Options = {}): Promise<void> {
    await core.fs.cp(this.src, this.dest, {overwrite, recursive: true}, (progress: Progress): void => {
      this.fireEvent(CopyDirEvent.PROGRESS, {
        ...progress,
        success: progress.success ?? false,
        progress: progress.progress ?? 0,
        totalBytes: progress.totalBytes ?? 0,
        transferredBytes: progress.transferredBytes ?? 0,
        totalBytesFormatted: progress.totalBytesFormatted ?? Utils.convertBytes(progress.totalBytes ?? 0),
        transferredBytesFormatted: progress.transferredBytesFormatted ?? Utils.convertBytes(progress.transferredBytes ?? 0),
        path: progress.path ?? this.dest,
        name: this.fs.basename(progress.path ?? this.dest),
        itemsCount: progress.itemsCount ?? 0,
        itemsComplete: progress.itemsComplete ?? 0,
        event: progress.event ?? 'copy',
      } as Progress);
    });
  }

  /**
   * Записи дерева одним проходом `core.fs.walk`. Раньше это был
   * `glob(src + '/**')`: Rust-крейт `glob` для завершающего `**` отдаёт
   * только каталоги, поэтому файлы в снапшот слоя не попадали. Рекурсивный
   * шаблон с последней звёздочкой вернул бы файлы, но `glob` заходит в
   * каталоги-симлинки (`users/Default/Desktop` → домашний каталог хоста),
   * а `walk` — нет.
   */
  public async getEntries(): Promise<CoreWalkEntry[]> {
    if (undefined === this.entries) {
      this.entries = await this.fs.walk(this.src);
    }

    return this.entries;
  }
}