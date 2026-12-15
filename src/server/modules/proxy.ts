import {AbstractModule} from './abstract-module';
import Utils from '../helpers/utils';
import type AppFolders from './app-folders';
import type Settings from './settings';

export type ProxyStatus = {
  running: boolean,
  address: string | null,
  port: number,
  upstreams: number,
  external: boolean,
  directDomains: number,
  blockedDomains: number,
  discovery: string,
  batches: number,
  probes: number,
  added: number,
  currentProtocol: string | null,
};

export enum ProxyEnsureState {
  READY = 'ready',
  SCANNING = 'scanning',
  FAILED = 'failed',
  DIRECT = 'direct',
  DISABLED = 'disabled',
  INVALID = 'invalid',
}

export type ProxyEnsureReport = {
  target: string,
  domain: string,
  port: number,
  state: ProxyEnsureState,
  working: number,
  external: boolean,
};

/**
 * Сколько ждать готовности прокси после ошибки запроса. Поиск идёт фоном
 * (пачки по 500 с таймаутом 3 s), поэтому первый сбой домена может стоить
 * десятков секунд — это плата за работу в сети с фильтром провайдера.
 */
export const PROXY_WAIT_MS: number = 60_000;

/**
 * Прокси-подсистема: локальный SOCKS5 и автопоиск upstream'ов.
 *
 * Запускается до первого сетевого запроса. Внутренние HTTP-запросы Rust и
 * внешние процессы (`ALL_PROXY`) идут через сервер; он сам решает, когда
 * вести напрямую, а когда — через найденный прокси.
 */
export default class Proxy extends AbstractModule {
  private readonly appFolders: AppFolders;
  private readonly settings: Settings;
  private statusCache: ProxyStatus | undefined;

  constructor(appFolders: AppFolders, settings: Settings) {
    super();
    this.appFolders = appFolders;
    this.settings = settings;
  }

  public async init(): Promise<void> {
    if (!this.settings.isProxyEnabled()) {
      console.log('[proxy] disabled by settings');
      return;
    }

    try {
      const dir: string = `${await this.appFolders.getConfigsDir()}/proxy`;
      this.statusCache = await core.proxy.start({
        dir,
        port: this.settings.getProxyPort(),
      });
      console.log(
        `[proxy] local SOCKS5: ${this.statusCache.address}, upstreams=${this.statusCache.upstreams}, ` +
        `external=${this.statusCache.external}, cached blocked=${this.statusCache.blockedDomains}`,
      );
    } catch (error: unknown) {
      // Сбой прокси не должен валить запуск приложения: без него всё
      // работает как раньше — напрямую.
      console.error('[proxy] startup failed:', Utils.formatError(error));
    }
  }

  public async getStatus(): Promise<ProxyStatus> {
    const status: ProxyStatus = await core.proxy.status();
    this.statusCache = status;
    return status;
  }

  /**
   * Запустить поиск прокси для проблемного домена и подождать результат.
   * Вызывается после ошибки запроса; для неблокированного домена поиск не
   * начинается.
   */
  public async ensure(url: string, waitMs: number = PROXY_WAIT_MS): Promise<ProxyEnsureReport> {
    // Core отдаёт строковое состояние; enum — тот же набор значений.
    return await core.proxy.ensure(url, waitMs) as ProxyEnsureReport;
  }

  public async wait(url: string): Promise<ProxyEnsureReport> {
    return this.ensure(url, PROXY_WAIT_MS);
  }

  public async route(url: string): Promise<'direct' | 'proxy'> {
    return await core.proxy.route(url);
  }

  public async env(): Promise<{local: string | null, variables: {[key: string]: string}}> {
    return await core.proxy.env();
  }

  public async stop(): Promise<void> {
    await core.proxy.stop();
  }
}
