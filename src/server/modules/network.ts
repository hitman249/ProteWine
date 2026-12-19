import Utils from '../helpers/utils';
import _ from 'lodash';
import * as cookieParser from 'cookie';
import Command from './command';
import type WatchProcess from '../helpers/watch-process';
import {AbstractModule} from './abstract-module';
import type {Progress} from './archiver';
import type Proxy from './proxy';
import type {CoreFetchResponse} from '../../types/core';
import type {ProxyEnsureReport} from './proxy';
import {ProxyEnsureState, PROXY_WAIT_MS} from './proxy';

type KeyValue = {[key: string]: string};
type KeyValueAny = {[key: string]: any};
type RequestOptions = {headers: KeyValue};

/** HTTP-коды, которые чаще всего означают провайдерский/сайтовый фильтр. */
const HTTP_FORBIDDEN: number = 403;
const HTTP_UNAVAILABLE_FOR_LEGAL_REASONS: number = 451;
/** Сколько разных upstream'ов пробуем на один запрос через прокси. */
const PROXY_RETRY_ATTEMPTS: number = 5;
/**
 * Общий бюджет одного `Network.fetch`. Rust ограничивает каждый запрос, но
 * цепочка «direct → ожидание прокси → повтор» без потолка складывалась в
 * минуты ожидания на заблокированном домене.
 */
const FETCH_BUDGET_MS: number = 180_000;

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
  /** Прокси-подсистема; `undefined`, пока App не связал модули. */
  private proxy: Proxy | undefined;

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

  public setProxy(proxy: Proxy): void {
    this.proxy = proxy;
  }

  public async isConnected(): Promise<void> {
    if (true === this.connected) {
      return;
    }

    if (!await core.net.isConnected()) {
      // Провайдер может резать пробные TCP-адреса, но пускать настоящие
      // запросы. Живой локальный SOCKS5 получает запрос и сам запускает
      // автопоиск при фильтре, поэтому его `running` достаточно; требовать
      // уже найденный upstream нельзя — на старте пул ещё пуст.
      let proxyAlive: boolean = false;
      try {
        if (this.proxy) {
          proxyAlive = (await this.proxy.getStatus()).running;
        }
      } catch (error: unknown) {
        console.warn('[network] proxy status failed:', Utils.formatError(error));
      }
      if (!proxyAlive) {
        throw new Error('offline');
      }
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

  /**
   * Запустить поиск прокси для проблемного домена и дождаться готовности.
   * Возвращает отчёт; повторяем запрос только при `state === 'ready'`.
   */
  private async waitForProxy(url: string, waitMs: number = PROXY_WAIT_MS): Promise<ProxyEnsureReport | undefined> {
    if (!this.proxy) {
      return undefined;
    }

    try {
      return await this.proxy.ensure(url, waitMs);
    } catch (error: unknown) {
      console.error('[network] proxy ensure failed:', Utils.formatError(error));
      return undefined;
    }
  }

  private async fetchOnce(url: string, headers: KeyValue): Promise<CoreFetchResponse> {
    return await core.net.fetch(url, {headers});
  }

  /**
   * Запрос с одним повтором через прокси.
   *
   * Rust внутри `core.net.fetch` уже помечает домен как проблемный и
   * запускает сканер. Здесь мы даём сканеру больше времени и повторяем
   * запрос, когда появился хотя бы один рабочий upstream. Иначе заблокированный
   * домен никогда не дождётся постера/иконки.
   */
  public async fetch(url: string, headers: KeyValue): Promise<CoreFetchResponse> {
    await this.isConnected();

    const deadline: number = Date.now() + FETCH_BUDGET_MS;
    /** Остаток бюджета; ноль означает, что новые попытки уже не начинаем. */
    const remaining = (): number => Math.max(0, deadline - Date.now());

    try {
      let response: CoreFetchResponse = await this.fetchOnce(url, headers);

      // 403/451 от цели/провайдера: Rust уже пометил домен и запустил поиск,
      // но возвращает ответ, а не ошибку. Дожидаемся прокси и пробуем разные
      // upstream'ы: бесплатные прокси часто забанены Cloudflare, но не все.
      if (HTTP_FORBIDDEN === response.status || HTTP_UNAVAILABLE_FOR_LEGAL_REASONS === response.status) {
        for (let attempt: number = 0; attempt < PROXY_RETRY_ATTEMPTS && 0 < remaining(); attempt += 1) {
          const report: ProxyEnsureReport | undefined = await this.waitForProxy(url, Math.min(PROXY_WAIT_MS, remaining()));
          if (!report || ProxyEnsureState.READY !== report.state || 0 === remaining()) {
            break;
          }
          const retry: CoreFetchResponse = await this.fetchOnce(url, headers);
          if (HTTP_FORBIDDEN !== retry.status && HTTP_UNAVAILABLE_FOR_LEGAL_REASONS !== retry.status) {
            return retry;
          }
          response = retry;
        }
      }

      return response;
    } catch (error: unknown) {
      let message: string = Utils.formatError(error);

      for (let attempt: number = 0; attempt < PROXY_RETRY_ATTEMPTS && 0 < remaining(); attempt += 1) {
        const report: ProxyEnsureReport | undefined = await this.waitForProxy(url, Math.min(PROXY_WAIT_MS, remaining()));
        if (!report || ProxyEnsureState.READY !== report.state || 0 === remaining()) {
          break;
        }
        try {
          return await this.fetchOnce(url, headers);
        } catch (retryError: unknown) {
          message = Utils.formatError(retryError);
        }
      }

      // ureq уже включает URL в текст транспортной ошибки; добавляем его
      // только если источник URL не назвал (JSON-разбор, локальные сбои).
      throw new Error(message.includes(url) ? message : `${url}: ${message}`);
    }
  }

  public async request(url: string, headers: KeyValue): Promise<string> {
    const response: CoreFetchResponse = await this.fetch(url, headers);
    return response.body;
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

    try {
      await this.downloadOnce(url, filepath, progress);
    } catch (error: unknown) {
      let message: string = Utils.formatError(error);

      // Несколько попыток через разные upstream'ы: цель может банить часть
      // прокси, но пропускать другую.
      for (let attempt: number = 0; attempt < PROXY_RETRY_ATTEMPTS; attempt += 1) {
        const report: ProxyEnsureReport | undefined = await this.waitForProxy(url, 0 === attempt ? PROXY_WAIT_MS : 0);
        if (!report || ProxyEnsureState.READY !== report.state) {
          break;
        }
        // Частичный файл от первой попытки не должен остаться под именем
        // готового: удаляем перед повтором.
        await core.fs.rm(filepath).catch((): void => undefined);
        try {
          await this.downloadOnce(url, filepath, progress);
          return;
        } catch (retryError: unknown) {
          message = Utils.formatError(retryError);
        }
      }

      throw new Error(message);
    }
  }

  private async downloadOnce(url: string, filepath: string, progress?: (value: Progress) => void): Promise<void> {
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

  public async isProxyActive(): Promise<boolean> {
    if (!this.proxy) {
      return false;
    }
    const status: {running: boolean, upstreams: number, external: boolean} = await this.proxy.getStatus();
    // Живой сервер без upstream'ов не доказывает доступность сети.
    return status.running && (0 < status.upstreams || status.external);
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