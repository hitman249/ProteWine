import type AppFolders from '../app-folders';
import Command from '../command';
import Driver, {GPU} from '../driver';

export type EnvType = {[field: string]: string};

export default class Environment {
  protected appFolders: AppFolders;
  protected command: Command;
  protected driver: Driver;

  protected PATH: string[] = [];
  protected env: EnvType = {};

  constructor(appFolders: AppFolders, command: Command, driver: Driver) {
    this.appFolders = appFolders;
    this.command = command;
    this.driver = driver;
  }

  public async init(): Promise<void> {
    const prefix: string = await this.appFolders.getPrefixDir();

    const path: string = await this.appFolders.getBinDir();

    if (-1 === this.PATH.indexOf(path)) {
      this.PATH.push(path);
    }

    const locale: string = await this.command.getLocale();

    this.set('LC_ALL', locale);
    this.set('HOST_LC_ALL', locale);

    this.set('WINEDEBUG', '-all');
    this.set('WINEPREFIX', prefix);
    this.set('WINEARCH', 'win64');
    this.set('STEAM_COMPAT_DATA_PATH', prefix);
    this.set('XDG_CACHE_HOME', await this.appFolders.getCacheDir());
    // appwiz.cpl ищет готовые wine-mono/wine-gecko MSI в
    // $WINE_HOST_XDG_CACHE_HOME/wine. Кэш переносимого дерева делает
    // установку addon'ов автоматической, без окна «Wine Mono Installer».
    this.set('WINE_HOST_XDG_CACHE_HOME', await this.appFolders.getCacheDir());
    // Пустой компонент в VK_LAYER_PATH (`:$dir`, когда на хосте переменная не
    // задана) pressure-vessel считает текущим каталогом и грузит package.json и
    // tsconfig.json как Vulkan-слои. Собираем значение без пустого сегмента.
    const implicitLayers: string = await this.appFolders.getCacheImplicitLayerDir();
    // Манифесты MangoHud лежат в переносимой установке. Это implicit-слой,
    // поэтому в явный `VK_LAYER_PATH` его не добавляем: иначе загрузчик видит
    // дубликат манифеста и не включает слой как implicit по `enable_environment`.
    // Пока MangoHud не установлен, каталога просто нет.
    const mangohudLayers: string = await this.appFolders.getMangohudImplicitLayerDir();
    // Слой DXVK-NVAPI Reflex ставится плагином NVAPI уже после создания
    // окружения; путь добавляется заранее, загрузчик Vulkan игнорирует
    // несуществующий каталог, а после установки находит манифест.
    const nvapiLayers: string = await this.appFolders.getDxvkNvapiImplicitLayerDir();
    const implicitLayerDirs: string = `${mangohudLayers}:${nvapiLayers}`;
    const hostLayers: string | undefined = core.env.get('VK_LAYER_PATH');
    this.set('VK_LAYER_PATH', hostLayers ? `${hostLayers}:${implicitLayers}` : implicitLayers);
    // pressure-vessel выставляет в контейнере свой VK_IMPLICIT_LAYER_PATH, а
    // загрузчик игнорирует VK_ADD_IMPLICIT_LAYER_PATH. Пути MangoHud и
    // DXVK-NVAPI добавляются к существующему значению внутри контейнера:
    // `${VAR:+...}` не оставляет пустой сегмент, если переменная не задана.
    this.set('VK_IMPLICIT_LAYER_PATH', `\${VK_IMPLICIT_LAYER_PATH:+$VK_IMPLICIT_LAYER_PATH:}${implicitLayerDirs}`);
    const hostAddImplicit: string | undefined = core.env.get('VK_ADD_IMPLICIT_LAYER_PATH');
    this.set('VK_ADD_IMPLICIT_LAYER_PATH', hostAddImplicit ? `${hostAddImplicit}:${implicitLayerDirs}` : implicitLayerDirs);
    // this.set('LD_LIBRARY_PATH', `$LD_LIBRARY_PATH:${await this.appFolders.getLib64Dir()}`);
  }

  public set(field: string, value: string | number): void {
    this.env[field] = String(value);
  }

  public get(field: string): string {
    return this.env[field];
  }

  public toObject(): EnvType {
    return Object.assign({}, this.env, {
      PATH: `$PATH:${this.PATH.join(':')}`,
    });
  }

  public extend(env: EnvType): void {
    for (const field of Object.keys(this.env)) {
      this.set(field, this.env[field]);
    }
  }

  public addPath(path: string): void {
    if (-1 === this.PATH.indexOf(path)) {
      this.PATH.push(path);
    }
  }

  public async fixDriver(): Promise<void> {
    const gpu: GPU | false = (await this.driver.getVersion());

    if (gpu && gpu.driver === 'nvidia') {
      this.set('__NV_PRIME_RENDER_OFFLOAD', 1);
      this.set('__GLX_VENDOR_LIBRARY_NAME', 'nvidia');
      this.set('__GL_SYNC_TO_VBLANK', 0);
      this.set('__GL_SHADER_DISK_CACHE_PATH', await this.appFolders.getCacheDir());
      this.set('__GL_SHADER_DISK_CACHE_SIZE', 512 * 1024 * 1024);
      this.set('__GL_THREADED_OPTIMIZATIONS', 0);
      this.set('__GL_SHARPEN_IGNORE_FILM_GRAIN', 0);
      this.set('__GL_LOG_MAX_ANISO', 0);
      this.set('__GL_ALLOW_FXAA_USAGE', 0);
      this.set('__GL_SHARPEN_ENABLE', 0);
      this.set('__GL_SHARPEN_VALUE', 0);
    } else {
      this.set('vblank_mode', 0);
      this.set('mesa_glthread', 'true');
    }
  }
}