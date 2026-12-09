import type FileSystem from '../modules/file-system';

type DecodedImage = {
  width: number,
  height: number,
};

/**
 * Ресайз идёт через `core.image` (крейт image), а не pngjs/jpeg-js.
 * Контракт сохранён: одна сторона сохраняет пропорции, две дают точный размер,
 * `resize()` всегда пишет PNG.
 */
export default class Resizer {
  private readonly fs: FileSystem;
  private readonly src: string;
  private readonly dest: string;

  constructor(fs: FileSystem, src: string, dest: string) {
    this.fs = fs;
    this.src = src;
    this.dest = dest;
  }

  public static create(fs: FileSystem, src: string, dest: string): Resizer {
    return new Resizer(fs, src, dest);
  }

  private async decode(): Promise<DecodedImage> {
    const bytes: Uint8Array = await this.fs.fileGetContentsBuffer(this.src);
    const image = await core.image.decode(bytes);

    return {width: image.width, height: image.height};
  }

  /**
   * Проверяет, что файл действительно декодируется. Одного `size > 0` мало:
   * оборванная докачка или чужой файл с тем же именем попадали в кэш галереи
   * и роняли установку картинки уже внутри `resize()`.
   */
  public async isValid(): Promise<boolean> {
    try {
      await this.decode();
      return true;
    } catch {
      return false;
    }
  }

  private size(image: DecodedImage, w?: number, h?: number): {width: number, height: number} {
    let width: number = image.width;
    let height: number = image.height;

    if (w) {
      if (h) {
        width = w;
      } else if (image.height > image.width) {
        height = w;
        width = Math.round(image.width * w / image.height);
      } else {
        width = w;
        height = Math.round(image.height * w / image.width);
      }
    }

    if (h) {
      height = h;

      if (!w) {
        width = Math.round(image.width * h / image.height);
      }
    }

    return {width: Math.max(1, width), height: Math.max(1, height)};
  }

  public async resize(w?: number, h?: number): Promise<void> {
    const source: DecodedImage = await this.decode();
    const size = this.size(source, w, h);

    await core.image.resize(this.src, this.dest, size.width, size.height);
  }

  public async toJPEG(): Promise<void> {
    await core.image.toJpeg(this.src, this.dest, 80);
  }
}
