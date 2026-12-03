import type {ImageType} from '../../server/modules/gallery';

export default class Image {
  public readonly thumb: string;
  public readonly url: string;
  public readonly type: ImageType['type'];
  /**
   * Натуральные пиксели картинки (`0` — размер неизвестен, например у
   * локального файла). Галерея показывает постер в натуральную величину,
   * ужимая его только до блока 210×194, как CSS `max-width`/`max-height`.
   */
  public readonly width: number;
  public readonly height: number;

  constructor(params: ImageType) {
    this.thumb = params.thumb;
    this.url = params.url;
    this.type = params.type || 'url';
    this.width = params.width || 0;
    this.height = params.height || 0;
  }

  public isFile(): boolean {
    return 'file' === this.type;
  }

  public toObject(): ImageType {
    return {
      type: this.type,
      thumb: this.thumb,
      url: this.url,
      width: this.width,
      height: this.height,
    };
  }
}
