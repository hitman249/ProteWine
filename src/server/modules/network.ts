import Utils from '../helpers/utils';
import _ from 'lodash';
import * as cookieParser from 'cookie';
import Command from './command';
import type WatchProcess from '../helpers/watch-process';
import {AbstractModule} from './abstract-module';
import type {Progress} from './archiver';

type KeyValue = {[key: string]: string};
type KeyValueAny = {[key: string]: any};
type RequestOptions = {headers: KeyValue};

/**
 * Браузерный профиль запросов. Версия Chrome должна совпадать с
 * `CHROME_USER_AGENT` в `rust/http-profile`: расхождение версии в
 * `Sec-CH-UA` и `User-Agent` — явный признак подделки для anti-bot.
 */
const CHROME_USER_AGENT: string = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36';

/**
 * Заголовки fetch/XHR из Chrome. Профиль дублирует их в Rust для download
 * и GPUI-картинок; здесь они нужны, чтобы `core.net.fetch` получал тот же
 * набор с явным `Accept` от приложения.
 */
const CHROME_HEADERS: KeyValue = {
  'User-Agent': CHROME_USER_AGENT,
  'Accept': '*/*',
  'Accept-Language': 'en-US,en;q=0.9',
  'Sec-CH-UA': '"Chromium";v="136", "Google Chrome";v="136", "Not.A/Brand";v="99"',
  'Sec-CH-UA-Mobile': '?0',
  'Sec-CH-UA-Platform': '"Linux"',
  'Sec-Fetch-Site': 'cross-site',
  'Sec-Fetch-Mode': 'cors',
  'Sec-Fetch-Dest': 'empty',
  'Priority': 'u=1, i',
  'Connection': 'keep-alive',
};

export default class Network extends AbstractModule {
  private readonly repository: string = 'https://raw.githubusercontent.com/hitman249/ProteWine/main';
  /**
   * Кешируется только успешная проверка. Раньше сбой на старте (сеть ещё не
   * поднялась после перезапуска приложения) записывал `false` навсегда, и все
   * последующие запросы отклонялись как `offline`, хотя сеть уже работала.
   */
  private connected: boolean | undefined;
  private torify: boolean;
  private blockedRegion: boolean;

  private readonly fileSettings: KeyValueAny = {
    flags: 'w',
    encoding: 'utf8',
    fd: null,
    mode: 0o755,
    autoClose: false,
  };

  private readonly options: RequestOptions = {
    headers: Object.assign({}, CHROME_HEADERS),
  };

  public async init(): Promise<any> {
  }

  public async isConnected(): Promise<void> {
    if (true === this.connected) {
      return;
    }

    if (!await core.net.isConnected()) {
      throw new Error('offline');
    }

    this.connected = true;
  }

  private cookieParse(cookie: string | string[]): KeyValue {
    let result: KeyValue = {};

    if (Array.isArray(cookie)) {
      _.forEach(cookie, (line: string) => {
        result = Object.assign(result, cookieParser.parse(line));
      });

      return result;
    }

    return cookieParser.parse(cookie);
  }

  public cookieStringify(cookie: KeyValue): string {
    return _.map(cookie, (value: string, name: string) => cookieParser.serialize(name, value)).join('; ');
  }

  public headersParse(headers: KeyValue): KeyValue {
    const result: KeyValue = {};

    _.forEach(headers, (value: string, key: string) => {
      result[key] = value;
    });

    return result;
  }

  private async request(url: string, headers: KeyValue): Promise<string> {
    await this.isConnected();

    try {
      const response = await core.net.fetch(url, {headers});
      return response.body;
    } catch (error: unknown) {
      const message: string = Utils.formatError(error);
      // ureq уже включает URL в текст транспортной ошибки; добавляем его
      // только если источник URL не назвал (JSON-разбор, локальные сбои).
      throw new Error(message.includes(url) ? message : `${url}: ${message}`);
    }
  }

  public async get(url: string): Promise<string> {
    return await this.request(url, this.options.headers);
  }

  public async getJSON(url: string): Promise<any> {
    const headers: KeyValue = Object.assign({}, this.options.headers, {
      'Accept': 'application/json',
    });
    const text: string = await this.request(url, headers);

    try {
      return JSON.parse(text);
    } catch (error: unknown) {
      throw new Error(`Invalid JSON response from ${url}: ${Utils.formatError(error)}`);
    }
  }

  /**
   * Признаки RU-региона проверяются через ipinfo. JSON-эндпоинт обязан быть
   * явным: без `/json` (или без `Accept: application/json`) ipinfo отвечает
   * HTML-страницей сайта, и `JSON.parse` падает.
   */
  public async isBlockedRegion(): Promise<boolean> {
    if (undefined !== this.blockedRegion) {
      return this.blockedRegion;
    }

    try {
      const ip: string = (await this.get('https://ipinfo.io/ip')).trim();

      if (!ip) {
        this.blockedRegion = false;
      } else {
        const info: any = await this.getJSON(`https://ipinfo.io/${ip}/json`);
        this.blockedRegion = (info?.country || '').toLowerCase() === 'ru';
      }
    } catch (error: unknown) {
      // Геолокация — вспомогательная проверка для torify: её сбой не должен
      // валить всю инициализацию prefix.
      console.error('[network] region detection failed:', Utils.formatError(error));
      this.blockedRegion = false;
    }

    return this.blockedRegion;
  }

  public async isTorify(): Promise<boolean> {
    if (undefined === this.torify) {
      this.torify = Boolean(await this.exec('command -v torify'));
    }

    return this.torify;
  }

  public async download(url: string, filepath: string, progress?: (value: Progress) => void): Promise<void> {
    await this.isConnected();

    const name: string = core.path.basename(url);

    progress?.({
      success: false,
      progress: 0,
      totalBytes: 0,
      transferredBytes: 0,
      totalBytesFormatted: Utils.convertBytes(0),
      transferredBytesFormatted: Utils.convertBytes(0),
      path: url,
      name,
      itemsComplete: 1,
      itemsCount: 1,
      event: 'download',
    });

    await core.net.download(url, filepath, {ignoreCert: false}, (value: Progress): void => {
      progress?.({
        ...value,
        success: value.success ?? false,
        progress: value.progress ?? 0,
        totalBytes: value.totalBytes ?? 0,
        transferredBytes: value.transferredBytes ?? 0,
        totalBytesFormatted: value.totalBytesFormatted ?? Utils.convertBytes(value.totalBytes ?? 0),
        transferredBytesFormatted: value.transferredBytesFormatted ?? Utils.convertBytes(value.transferredBytes ?? 0),
        path: value.path ?? url,
        name: value.name ?? name,
        itemsComplete: value.itemsComplete ?? 1,
        itemsCount: value.itemsCount ?? 1,
        event: 'download',
      });
    });

    progress?.(Utils.getFullProgress('download'));
  }

  public getRepo(postfix: string = ''): string {
    return this.repository + postfix;
  }

  private async exists(path: string): Promise<boolean> {
    return await core.fs.exists(_.trimEnd(path, '/'));
  }

  private async exec(cmd: string): Promise<string> {
    return Command.create().exec(cmd);
  }

  private async watch(cmd: string): Promise<WatchProcess> {
    return Command.create().watch(cmd);
  }

  public async downloadTarGz(url: string, filepath: string, progress: (value: Progress) => void): Promise<void> {
    await this.download(url, filepath, progress);

    if (!await this.exists(filepath)) {
      throw new Error(`Downloaded archive is missing: ${filepath}`);
    }

    await core.archive.extract(filepath, core.path.dirname(filepath));
    await core.fs.rm(filepath);
  }

  public async downloadTarZst(url: string, filepath: string, progress: (value: Progress) => void): Promise<void> {
    await this.download(url, filepath, progress);

    if (!await this.exists(filepath)) {
      throw new Error(`Downloaded archive is missing: ${filepath}`);
    }

    await core.archive.extract(filepath, core.path.dirname(filepath));
    await core.fs.rm(filepath);
  }
}