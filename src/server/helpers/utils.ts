import _ from 'lodash';
import array_filter from 'locutus/php/array/array_filter';
import type {Progress} from '../modules/archiver';

type CounterType = {count: number, codepage: string, str: string};

export type DecodedTextType = {
  text: string,
  encoding: string,
};

// @ts-ignore
const regexp: RegExp = /[\0\1\2\3\4\5\6\7\8\9abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZабвгдеёжзийклмнопрстуфхцчшщъыьэюяАБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ]/gm;

const CODEPAGES: string[] = ['cp1251', 'cp866', 'koi8-r'];

export default class Utils {
  private static readonly objectPrototype: any = Object.getPrototypeOf({});

  /**
   * Empty values:
   * null, undefined, NaN, '', {}, []
   */
  public static isEmpty(value: any): boolean {
    return Object.is(value, NaN) || '' === value || null === value || undefined === value ||
      (Array.isArray(value) && 0 === value.length) ||
      ('object' === typeof value && !Array.isArray(value) && 0 === Object.keys(value).length && Object.getPrototypeOf(value) === Utils.objectPrototype);
  }

  /**
   * Текст ошибки из любого брошенного значения. QuickJS отдаёт Error как
   * объект того же realm, но `console.error(error)` печатает его как `{}`,
   * поэтому сообщение нужно доставать явно.
   */
  public static formatError(error: unknown): string {
    if (error instanceof Error) {
      return error.message || error.name;
    }

    if ('string' === typeof error) {
      return error;
    }

    if (error && 'object' === typeof error) {
      const message: unknown = (error as {message?: unknown}).message;

      if ('string' === typeof message && message) {
        return message;
      }
    }

    return String(error);
  }

  public static jsonEncode(object: Object): string {
    return JSON.stringify(object, null, 4);
  }
  /** Разбор `.env` без Node dotenv: KEY=VALUE, комментарии и пустые строки. */
  public static parseEnv(text: string): {[key: string]: string} {
    const result: {[key: string]: string} = {};

    for (const rawLine of text.split(/\r?\n/)) {
      const line: string = rawLine.trim();

      if (!line || line.startsWith('#')) {
        continue;
      }

      const separator: number = line.indexOf('=');

      if (separator < 1) {
        continue;
      }

      const key: string = line.slice(0, separator).trim();
      let value: string = line.slice(separator + 1).trim();

      if ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'"))) {
        value = value.slice(1, -1);
      }

      result[key] = value;
    }

    return result;
  }

  public static jsonDecode(text: string): any {
    if (!text || 'string' !== typeof text || '' === text.trim()) {
      return undefined;
    }

    try {
      return JSON.parse(text);
    } catch (e) {
      return undefined;
    }
  }

  public static toArray(value: any): any[] {
    return Array.prototype.slice.call(value);
  }

  public static quote(...items: string[]): string {
    const unpack = (values: string[]): string[] => {
      let args: any[] = Utils.toArray(values);

      if (args.length === 1 && (Array.isArray(args[0]) || (!Array.isArray(args[0]) && 'object' === typeof args[0]))) {
        args = args[0];

        if (!Array.isArray(args) && 'object' === typeof args) {
          args = Utils.toArray(values);
        }
      }

      return args;
    };

    return unpack(unpack(items)).map((s: string) => `"${s}"`).join(' ');
  }

  public static findVersion(str: string = ''): string {
    let version: RegExpMatchArray = str.match('([0-9]{1,}.[0-9]{1,}.[0-9]{1,})');

    if (version) {
      return version[1];
    }

    version = str.match('([0-9]{1,}.[0-9]{1,})');

    if (version) {
      return version[1];
    }
  }

  /**
   * Сравнение версий по числовым сегментам: `1.0.25` > `1.0.24`, `v1.0.25`
   * равно `1.0.25`. Возвращает 1, 0 или -1. Самообновление использует это,
   * чтобы не предлагать откат, когда в релизах лежит сборка старее
   * установленной.
   */
  public static compareVersions(a: string = '', b: string = ''): number {
    const segments = (version: string): number[] => String(version)
      .trim()
      .replace(/^v/i, '')
      .split('.')
      .map((part: string): number => {
        const match: RegExpMatchArray | null = part.match(/^\d+/);
        return match ? parseInt(match[0], 10) : 0;
      });

    const left: number[] = segments(a);
    const right: number[] = segments(b);
    const count: number = Math.max(left.length, right.length);

    for (let index: number = 0; index < count; index += 1) {
      const first: number = left[index] ?? 0;
      const second: number = right[index] ?? 0;

      if (first !== second) {
        return first > second ? 1 : -1;
      }
    }

    return 0;
  }

  public static natsort(value: string[] = [], reverse: boolean = false): string[] {
    const result: string[] = value.slice().sort((a: string, b: string): number => core.sort.naturalCompare(a, b));

    if (reverse) {
      return _.reverse(result);
    }

    return result;
  }

  public static isUtf16(bytes: Uint8Array): boolean {
    if (bytes.length >= 2 && ((0xff === bytes[0] && 0xfe === bytes[1]) || (0xfe === bytes[0] && 0xff === bytes[1]))) {
      return true;
    }

    const sample: Uint8Array = bytes.subarray(0, Math.min(bytes.length, 256));
    let zerosEven: number = 0;
    let zerosOdd: number = 0;

    for (let index: number = 0; index < sample.length; index++) {
      if (0 !== sample[index]) {
        continue;
      }

      if (0 === index % 2) {
        zerosEven++;
      } else {
        zerosOdd++;
      }
    }

    const half: number = Math.floor(sample.length / 2);
    return half > 0 && (zerosEven > half || zerosOdd > half);
  }

  public static async normalize(bytes: Uint8Array): Promise<string> {
    if (Utils.isUtf16(bytes)) {
      return _.trim(await core.text.decode(bytes, 'utf-16'), '\r\n\t ');
    }

    // Валидный UTF-8 всегда побеждает эвристику однобайтовых кодировок:
    // иначе, например, «и» (D0 B8) в cp1251 считается «Рё» и получает
    // больший счёт совпадений, чем сам UTF-8.
    if (await core.text.isUtf8(bytes)) {
      const utf8: string = await core.text.decode(bytes, 'utf-8');
      return _.trim(utf8.split('\r').join(''), '\r\n\t ');
    }

    const result: CounterType[] = [];

    for (const codepage of CODEPAGES) {
      const str: string = await core.text.decode(bytes, codepage);
      const counter: CounterType = {
        codepage,
        count: _.uniq(str.match(regexp)).length,
        str,
      };

      result.push(counter);
    }

    result.sort((a: CounterType, b: CounterType): number => b.count - a.count);

    return _.trim(result[0].str.split('\r').join(''), '\r\n\t ');
  }

  public static async encode(value: Uint8Array | string, encoding: string = 'utf-8'): Promise<Uint8Array> {
    const text: string = 'string' === typeof value ? value : await core.text.decode(value, encoding);
    return await core.text.encode(text, encoding);
  }

  /**
   * Декодирование файла для просмотра и обратной записи: кодировка сохраняется,
   * чтобы редактор UTF-16 `.reg` не превращал файл в UTF-8. В отличие от
   * `normalize()` текст не обрезается и переводы строк не меняются.
   */
  public static async decodeTextBytes(bytes: Uint8Array): Promise<DecodedTextType> {
    if (bytes.length >= 2 && 0xff === bytes[0] && 0xfe === bytes[1]) {
      return {text: await core.text.decode(bytes.subarray(2), 'utf-16le'), encoding: 'utf-16le-bom'};
    }

    if (bytes.length >= 2 && 0xfe === bytes[0] && 0xff === bytes[1]) {
      return {text: await core.text.decode(bytes.subarray(2), 'utf-16be'), encoding: 'utf-16be-bom'};
    }

    if (Utils.isUtf16(bytes)) {
      const encoding: string = Utils.utf16ByteOrder(bytes) === 'be' ? 'utf-16be' : 'utf-16le';
      return {text: await core.text.decode(bytes, encoding), encoding};
    }

    if (await core.text.isUtf8(bytes)) {
      return {text: await core.text.decode(bytes, 'utf-8'), encoding: 'utf-8'};
    }

    const result: CounterType[] = [];

    for (const codepage of CODEPAGES) {
      const str: string = await core.text.decode(bytes, codepage);
      result.push({
        codepage,
        count: _.uniq(str.match(regexp)).length,
        str,
      });
    }

    result.sort((a: CounterType, b: CounterType): number => b.count - a.count);

    return {text: result[0].str, encoding: result[0].codepage};
  }

  /** Обратное кодирование текста редактора в исходную кодировку файла. */
  public static async encodeTextBytes(value: string, encoding: string): Promise<Uint8Array> {
    if ('utf-16le-bom' === encoding) {
      return Utils.withBom([0xff, 0xfe], await core.text.encode(value, 'utf-16le'));
    }

    if ('utf-16be-bom' === encoding) {
      return Utils.withBom([0xfe, 0xff], await core.text.encode(value, 'utf-16be'));
    }

    return await core.text.encode(value, encoding);
  }

  private static utf16ByteOrder(bytes: Uint8Array): 'le' | 'be' {
    const sample: Uint8Array = bytes.subarray(0, Math.min(bytes.length, 256));
    let zerosEven: number = 0;
    let zerosOdd: number = 0;

    for (let index: number = 0; index < sample.length; index++) {
      if (0 !== sample[index]) {
        continue;
      }

      if (0 === index % 2) {
        zerosEven++;
      } else {
        zerosOdd++;
      }
    }

    return zerosOdd >= zerosEven ? 'le' : 'be';
  }

  private static withBom(bom: number[], body: Uint8Array): Uint8Array {
    const bytes: Uint8Array = new Uint8Array(bom.length + body.length);
    bytes.set(bom, 0);
    bytes.set(body, bom.length);
    return bytes;
  }

  public static async decode(bytes: Uint8Array, encoding: string = 'utf-8'): Promise<string> {
    return await core.text.decode(bytes, encoding);
  }

  public static md5(str: string): string {
    return core.hash.md5(str);
  }

  public static rand(min: number, max: number): number {
    min = Math.ceil(min);
    max = Math.floor(max);

    return Math.floor(Math.random() * (max - min + 1)) + min;
  }

  public static toInt(value: string | number, _default: number = 0): number {
    value = Math.trunc(value as number);

    if (value === 0 || isNaN(value) || Object.is(value, NaN)) {
      return _default;
    }

    return value;
  }

  public static hashCode(str: string): number {
    return str.split('').reduce((a: number, b: string): number => {
      a = ((a << 5) - a) + b.charCodeAt(0);
      return a & a;
    }, 0);
  }

  public static array_filter(arr: {} | any[], func: Function): any[] {
    return array_filter(arr, func);
  }

  public static async sleep(ms: number): Promise<void> {
    return new Promise((resolve: () => void) => setTimeout(resolve, ms));
  }

  public static async base64FileEncode(path: string): Promise<string> {
    const bytes: Uint8Array = await core.fs.readFileBytes(path);
    return await core.text.base64Encode(bytes);
  }

  public static async base64FileDecode(base64: string, path: string): Promise<void> {
    const bytes: Uint8Array = await core.text.base64Decode(base64);
    await core.fs.saveFile(path, bytes);
  }

  public static startTruncate(str: string, len: number): string {
    // Array.from режет по code points, а не по UTF-16-единицам: иначе
    // эмодзи/не-BMP символ разрывается пополам.
    const chars: string[] = Array.from(str);
    const reverse: string = chars.slice().reverse().join('');
    const trunc: string = _.truncate(reverse, {length: len});

    if (reverse === trunc) {
      return str;
    }

    return Array.from(trunc).reverse().join('');
  }

  public static async isMsDos(path: string): Promise<boolean> {
    const bytes: Uint8Array = await core.fs.readFileBytes(path);
    const hex = (from: number, to: number): string => Array.from(bytes.subarray(from, to))
      .map((byte: number): string => byte.toString(16).padStart(2, '0'))
      .join('');

    const head: string = hex(0, 2);
    const sign: string = hex(69, 78);
    const sign2: string = hex(2, 5);

    return ['4d5a', '5a4d'].includes(head) && 'b409cd21b8014ccd21' !== sign && !['900003', '500002', '400001'].includes(sign2);
  }

  public static endsWith(str: string, targets: string | string[]): boolean {
    if (Array.isArray(targets)) {
      for (const target of targets) {
        if (target && _.endsWith(str, target)) {
          return true;
        }
      }
    } else if (_.endsWith(str, targets)) {
      return true;
    }

    return false;
  }

  public static includes(str: string, tags: any[] = []): boolean {
    for (const tag of tags) {
      if (-1 !== str.indexOf(tag)) {
        return true;
      }
    }

    return false;
  }

  public static findAssetArchive(assets: any[] = []): any {
    // У Soda в релизе лежит `*-symbols.tar.xz` больше самого раннера; это
    // только отладочные символы без bin/wine, устанавливать его нельзя.
    const skip: string[] = ['arm64', 'aarch64', 'x86_64_v2', 'x86_64_v3', 'x86_64_v4', 'x86_64_v5', '-symbols'];

    assets = _.sortBy(assets, 'size')
      .filter((item: any) => Utils.endsWith(item.name, ['.tar.gz', '.tar.xz', '.zip', '.tgz']) && !Utils.includes(item.name, skip));

    return _.last(assets);
  }

  public static convertBytes(bytes: number): string {
    const sizes: string[] = ['Bytes', 'KB', 'MB', 'GB', 'TB'];

    if (bytes === 0) {
      return 'n/a';
    }

    const i: number = parseInt(String(Math.floor(Math.log(bytes) / Math.log(1024))));

    if (i === 0) {
      return bytes + ' ' + sizes[i];
    }

    return (bytes / Math.pow(1024, i)).toFixed(1) + ' ' + sizes[i];
  }

  public static getFormattedDate(): string {
    const date: Date = new Date();

    const yyyy: number = date.getFullYear();
    const mm: string = _.padStart((date.getMonth() + 1).toString(), 2, '0');
    const dd: string = _.padStart(date.getDate().toString(), 2, '0');

    const timePart: string = [
      date.getHours(),
      date.getMinutes(),
      date.getSeconds(),
    ]
      .map((n: number) => _.padStart(n.toString(), 2, '0'))
      .join(':');

    return `${dd}.${mm}.${yyyy} ${timePart}`;
  }

  public static getFullProgress(event: Progress['event']): Progress {
    return {
      success: true,
      progress: 100,
      totalBytes: 0,
      transferredBytes: 0,
      totalBytesFormatted: '',
      transferredBytesFormatted: '',
      itemsCount: 0,
      itemsComplete: 0,
      path: '',
      name: '',
      event,
    } as Progress;
  }
}