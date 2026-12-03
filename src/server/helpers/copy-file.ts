import EventListener from './event-listener';
import type {Progress} from '../modules/archiver';
import type FileSystem from '../modules/file-system';
import type {Options} from './copy-dir';
import Utils from './utils';

export enum CopyFileEvent {
  PROGRESS = 'progress',
}

export default class CopyFile extends EventListener {
  private readonly fs: FileSystem;
  private readonly src: string;
  private readonly dest: string;
  private size: number;

  constructor(fs: FileSystem, src: string, dest: string = '') {
    super();

    this.fs = fs;
    this.src = src;
    this.dest = dest;
  }

  public async move({overwrite = true}: Options = {}): Promise<void> {
    await core.fs.mv(this.src, this.dest, {overwrite});
  }

  public async copy({overwrite = true, follow = false}: Options = {}): Promise<void> {
    await core.fs.cp(this.src, this.dest, {overwrite, follow}, (progress: Progress): void => {
      this.fireEvent(CopyFileEvent.PROGRESS, {
        ...progress,
        success: progress.success ?? false,
        progress: progress.progress ?? 0,
        totalBytes: progress.totalBytes ?? 0,
        transferredBytes: progress.transferredBytes ?? 0,
        totalBytesFormatted: progress.totalBytesFormatted ?? Utils.convertBytes(progress.totalBytes ?? 0),
        transferredBytesFormatted: progress.transferredBytesFormatted ?? Utils.convertBytes(progress.transferredBytes ?? 0),
        path: progress.path ?? this.dest,
        name: this.fs.basename(progress.path ?? this.dest),
        itemsCount: progress.itemsCount ?? 1,
        itemsComplete: progress.itemsComplete ?? 1,
        event: progress.event ?? 'copy',
      } as Progress);
    });
  }

  public async getSize(): Promise<number> {
    if (undefined !== this.size) {
      return this.size;
    }

    const stat = await core.fs.stat(this.src);
    this.size = stat.size;
    return this.size;
  }
}
