import _ from 'lodash';
import Utils from './utils';
import EventListener from './event-listener';
import type {Progress} from '../modules/archiver';
import type FileSystem from '../modules/file-system';
import CopyFile, {CopyFileEvent} from './copy-file';

export enum CopyDirEvent {
  PROGRESS = 'progress',
}

export type Options = {
  overwrite?: boolean,
  follow?: boolean,
};

type Source = {
  src: string,
  dest: string,
};

export default class CopyDir extends EventListener {
  private readonly fs: FileSystem;
  private readonly src: string;
  private readonly srcLen: number;
  private readonly dest: string;

  private files: string[];
  private filesLen: number;
  private symlinks: string[];
  private symlinksLen: number;
  private dirs: string[];
  private dirsLen: number;

  private size: number;
  private count: number;

  constructor(fs: FileSystem, src: string, dest: string = '') {
    super();

    this.fs = fs;
    this.src = _.trimEnd(src, '/');
    this.dest = _.trimEnd(dest, '/');
    this.srcLen = this.src.length;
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

  private prepareSrc(src: string): Source {
    return {
      src,
      dest: this.dest + src.substring(this.srcLen),
    };
  }

  private async scan(): Promise<void> {
    if (undefined !== this.size) {
      return;
    }

    this.size = 0;
    this.files = [];
    this.symlinks = [];
    this.dirs = [];

    for await (const path of await this.fs.glob(this.src + '/**')) {
      if (await this.fs.isSymbolicLink(path)) {
        this.symlinks.push(path);
      } else if (await this.fs.isDirectory(path)) {
        this.dirs.push(path);
      } else {
        this.files.push(path);
        this.size += await new CopyFile(this.fs, path).getSize();
      }
    }

    this.filesLen = this.files.length;
    this.symlinksLen = this.symlinks.length;
    this.dirsLen = this.dirs.length;
    this.count = this.filesLen + this.symlinksLen + this.dirsLen;
  }

  public async getSize(): Promise<number> {
    await this.scan();
    return this.size;
  }

  public async getFiles(): Promise<string[]> {
    await this.scan();
    return this.files;
  }

  public async getSymlinks(): Promise<string[]> {
    await this.scan();
    return this.symlinks;
  }

  public async getDirs(): Promise<string[]> {
    await this.scan();
    return this.dirs;
  }
}