import app from '../../server/app';
import Utils from '../../server/helpers/utils';
import {FileType as KernelFileType, KernelOperation, SessionType} from '../../server/modules/kernels/abstract-kernel';
import {IsoEvents, type IsoData} from '../../server/modules/iso';
import {ValueLabels, ValueTypes} from './value';
import Config from '../models/config';
import File, {type FileInfo, FileType} from '../models/file';
import type {ItemType} from '../../server/modules/repositories';
import type {ImageType} from '../../server/modules/gallery';
import type {LinkInfoData} from '../../server/modules/link-info';
import type {LayerDatabaseItemType, LayerPresenceItemType, LayerType} from '../../server/modules/layers/layer';
import type {LayerArchiveItem} from '../../server/modules/layers';
import type ServerFileSystem from '../../server/modules/file-system';
import type {MenuItemType} from './menu';
import type AbstractPlugin from '../../server/modules/plugins/abstract-plugin';
import type {PluginType} from '../../server/modules/plugins/abstract-plugin';
import type {WineTrickItemType} from '../../server/modules/winetricks';
import type {SettingsType} from '../../server/modules/settings';
import type {RegistryValueKind} from '../../server/modules/registry';
import type {
  CoreGamepadAction,
  CoreGamepadBinding,
  CoreGamepadDescribeDevice,
  CoreRegistryQueryReport,
  CoreStreamingCapabilities,
  CoreStreamingClientConfig,
  CoreStreamingClientStatus,
  CoreStreamingFsrSettings,
  CoreStreamingHostConfig,
  CoreStreamingHostStatus,
  CoreStreamingProfile,
} from '../../types/core';
import type {SystemInfoType} from '../../server/modules/system-info';
import type {ProxyStatus} from '../../server/modules/proxy';
import type {GamepadProfilesSync} from '../../server/modules/gamepads';
import type {FpsMenuItem} from '../../server/modules/mangohud';
import type {ConfigType} from '../../server/modules/games/config';
import type {GameEnv} from '../../server/modules/games';
import type Tasks from '../../server/modules/tasks';
import type Iso from '../../server/modules/iso';
import {BusModule} from '../../server/modules/tasks/types.ts';

export enum UpdateCode {
  PROTEWINE = 'protewine',
  DXVK = 'dxvk',
  VKD3D_PROTON = 'vkd3d-proton',
  D7VK = 'd7vk',
  GXVK = 'gxvk',
}

export type UpdateItem = {
  code: UpdateCode,
  name: string,
  version: string,
  remoteVersion: string,
};

/** Контракт плагина, который умеет сообщить установленную и последнюю версию. */
type UpdatePlugin = {
  isInstalled(): Promise<boolean>,
  getVersion(): Promise<string>,
  getRemoteVersion(): Promise<string>,
  /**
   * Смена варианта сборки (DXVK: upstream ↔ Sarek по версии Vulkan, либо
   * async-пара SAO ↔ GPLALL и вариант под наборы инструкций CPU). Даже при
   * совпадающих номерах версий такой плагин нужно переустановить.
   */
  isVariantChanged?(): Promise<boolean>,
  /** Версия с уточнением варианта для строки `Update` (`1.14.1 (Sarek)`). */
  getVersionLabel?(): Promise<string>,
  getRemoteVersionLabel?(): Promise<string>,
};

/**
 * Список файлов каталога. Вынесено из `FileSystemApi.ls`, чтобы тот же
 * разбор и сортировка использовались просмотром слоя с проверкой пути.
 */
async function listFiles(fs: ServerFileSystem, path: string): Promise<File[]> {
  // Каталог перечисляется через readDir, а не glob: шаблонные символы
  // (`[`, `]`, `{`, `*`, `?`) в самом пути не должны трактоваться как
  // маска. Иначе папки вида `Game [City (Автор)]` выглядят пустыми.
  const names: string[] = await fs.readDir(path);
  const list: string[] = names.map((name: string): string => core.path.join(path, name));
  const result: FileInfo[] = [];

  for await (const pathfile of list) {
    const directory: boolean = await fs.isDirectory(pathfile);
    const size: number = directory ? 0 : await fs.size(pathfile);

    result.push({
      path: pathfile,
      directory,
      size,
      sizeFormat: directory ? '' : Utils.convertBytes(size),
      extension: fs.extension(pathfile).toLowerCase(),
      basename: fs.basename(pathfile),
      dirname: fs.dirname(pathfile),
    });
  }

  const compare: (x: string, y: string) => number =
    (x: string, y: string): number => core.sort.naturalCompare(x, y);

  result.sort((a: FileInfo, b: FileInfo): number => {
    if (b.directory && !a.directory) {
      return 1;
    }

    if (a.directory && !b.directory) {
      return -1;
    }

    const ext: number = compare(a.extension, b.extension);

    if (-1 === ext || 1 === ext) {
      return ext;
    }

    return compare(a.path, b.path);
  });

  return result.map((file: FileInfo): File => new File(file));
}

class FileSystemApi {
  public async init(): Promise<void> {
  }

  public async ls(path: string): Promise<File[]> {
    return await listFiles(app.getFileSystem(), path);
  }

  public async cp(src: string, dest: string): Promise<void> {
    return app.getTasks().cp(src, dest);
  }

  public async mv(src: string, dest: string): Promise<void> {
    return app.getTasks().mv(src, dest);
  }

  public async ln(src: string, dest: string): Promise<void> {
    return app.getTasks().ln(src, dest);
  }

  public async basename(path: string): Promise<string> {
    return app.getFileSystem().basename(path);
  }

  public async dirname(path: string): Promise<string> {
    return app.getFileSystem().dirname(path);
  }

  public async getStorages(): Promise<File[]> {
    const fs = app.getFileSystem();
    const system = app.getSystem();
    const storages: string[] = [];
    const media: string[] = [
      `/media/${await system.getUserName()}`,
      '/mnt',
      '/run/media',
    ];

    for await (const path of media) {
      if (await fs.exists(path)) {
        const entries: string[] = await fs.glob(`${path}/*`);
        const dirs: string[] = [];

        for await (const entry of entries) {
          if (await fs.isDirectory(entry)) {
            dirs.push(entry);
          }
        }

        if (dirs.length > 0) {
          storages.push(path);
        }
      }
    }

    storages.push(await system.getHomeDir());
    storages.push('/');

    return storages.map((path: string): File => {
      const storage: File = new File({
        path,
        directory: true,
        size: 0,
        sizeFormat: '',
        extension: '',
        basename: fs.basename(path),
        dirname: fs.dirname(path),
      });
      storage.setStorage(true);

      if ('/' === storage.path) {
        storage.setType(FileType.ROOT);
      } else if (0 === storage.path.indexOf('/home/')) {
        storage.setType(FileType.HOME);
      } else {
        storage.setType(FileType.STORAGE);
      }

      return storage;
    });
  }
}

class KernelApi {
  public async init(): Promise<void> {
  }

  public async version(): Promise<string> {
    return app.getKernels().getKernel().version();
  }

  public async getLauncherByFileType(type?: KernelFileType | string): Promise<string> {
    return app.getKernels().getKernel().getLauncherByFileType(type as KernelFileType);
  }

  public async run(cmd: string): Promise<void> {
    await app.getTasks().kernel(cmd, KernelOperation.RUN);
  }

  public async install(cmd: string): Promise<void> {
    await app.getTasks().kernel(cmd, KernelOperation.INSTALL, SessionType.RUN, {}, {autoLayer: true});
  }

  public async winetricks(cmd: string): Promise<void> {
    await app.getTasks().kernel(cmd, KernelOperation.WINETRICKS, SessionType.RUN, {}, {autoLayer: true, layerTitle: cmd});
  }

  public async config(): Promise<void> {
    await app.getTasks().kernel('winecfg', KernelOperation.RUN, SessionType.RUN_IN_PREFIX, {}, {autoLayer: true});
  }

  public async gamepad(): Promise<void> {
    await app.getTasks().kernel('control joy.cpl', KernelOperation.RUN, SessionType.RUN_IN_PREFIX, {}, {autoLayer: true});
  }

  public async hasDgVoodoo2(): Promise<boolean> {
    return await app.getKernels().getKernel().hasDgVoodooCpl();
  }

  public async dgVoodoo2(): Promise<void> {
    const command: string | undefined = await app.getKernels().getKernel().findDgVoodooCpl();

    if (!command) {
      return;
    }

    await app.getTasks().kernel(command, KernelOperation.RUN, SessionType.RUN_IN_PREFIX, {}, {autoLayer: true});
  }
}

class GamesApi {
  public async init(): Promise<void> {
  }

  public async getList(): Promise<Config[]> {
    const list: ConfigType[] = await app.getGames().getList();
    return list.map((config: ConfigType): Config => new Config(config));
  }

  public async getById(id: number | string): Promise<Config | undefined> {
    const configs: Config[] = await this.getList();
    return configs.find((config: Config): boolean => config.id === String(id));
  }

  public async create(data: ConfigType['game']): Promise<void> {
    return app.getGames().create(data);
  }

  public async removeById(id: string | number): Promise<void> {
    return app.getGames().removeById(id);
  }

  public async getInfoById(id: string | number): Promise<Config> {
    const config: ConfigType = await app.getGames().getInfoById(id);
    return new Config(config);
  }

  public async runById(id: string | number, fps: boolean = false, keepWindow: boolean = false): Promise<void> {
    await app.getGames().runById(id, KernelOperation.RUN, fps, keepWindow);
  }

  public async debugById(id: string | number): Promise<void> {
    await app.getGames().debugById(id);
  }

  public async kill(): Promise<void> {
    await app.getGames().kill();
  }

  public async getRunningGame(): Promise<Config | undefined> {
    const config = app.getGames().getRunningGame();

    if (!config) {
      return undefined;
    }

    return new Config(await config.getConfig());
  }

  /** PID запущенного процесса игры (для Play & Stream). */
  public async getRunningPid(): Promise<number | undefined> {
    return app.getGames().getRunningPid();
  }

  public async updateImage(image: ImageType, id: string, type: 'poster' | 'icon'): Promise<void> {
    return app.getGames().updateImage(image, id, type);
  }

  public async updateExe(id: string, path: string): Promise<void> {
    return app.getGames().updateExeById(id, path);
  }

  public async updateWorkDir(id: string, path: string): Promise<void> {
    return app.getGames().updateWorkDirById(id, path);
  }

  public async updateArguments(id: string, cmd: string): Promise<void> {
    return app.getGames().updateArgumentsById(id, cmd);
  }

  public async getEnv(id: string | number): Promise<GameEnv> {
    return app.getGames().getEnvById(id);
  }

  public async updateEnv(id: string | number, text: string): Promise<void> {
    return app.getGames().updateEnvById(id, text);
  }

  public async updateTitle(id: string, title: string): Promise<void> {
    return app.getGames().updateTitleById(id, title);
  }

  public async createIcon(id: string, menuOrDesktop: boolean = false): Promise<void> {
    return app.getGames().createIconById(id, menuOrDesktop);
  }

  public async removeIcon(id: string, menuOrDesktop: boolean = false): Promise<void> {
    return app.getGames().removeIconsById(id, menuOrDesktop);
  }

  public async createSteamIcon(id: string): Promise<void> {
    return app.getGames().createSteamIconById(id);
  }

  public async removeSteamIcon(id: string): Promise<void> {
    return app.getGames().removeSteamIconById(id);
  }

  public async updateConfig(id: string, path: string, value: string | boolean | number): Promise<void> {
    return app.getGames().updateConfig(id, path, value);
  }

  public async findLinks(): Promise<LinkInfoData[]> {
    return app.getLinkInfo().findLinks();
  }
}

/** The IPC route kept one mounted ISO alive; in a single process the API owns it. */
class IsoApi {
  private iso: Iso | undefined;

  public async init(): Promise<void> {
  }

  private bind(iso: Iso): void {
    iso.on(IsoEvents.MOUNT, this.onEvent);
    iso.on(IsoEvents.UNMOUNT, this.onEvent);
    iso.on(IsoEvents.ERROR_UNMOUNT, this.onEvent);
  }

  private unbind(): void {
    if (!this.iso) {
      return;
    }

    this.iso.off(IsoEvents.MOUNT, this.onEvent);
    this.iso.off(IsoEvents.UNMOUNT, this.onEvent);
    this.iso.off(IsoEvents.ERROR_UNMOUNT, this.onEvent);
  }

  private onEvent = (event: IsoEvents, data: IsoData): void => {
    app.getTasks().sendBus({event, module: BusModule.ISO, value: data});
  };

  public async mount(path: string): Promise<string> {
    if (this.iso) {
      await this.iso.unmount();
      this.unbind();
    }

    this.iso = await app.createIso(path);
    this.bind(this.iso);
    await this.iso.mount();

    return this.iso.getFolderInPrefix();
  }

  public async unmount(): Promise<void> {
    if (this.iso) {
      await this.iso.unmount();
      this.unbind();
      this.iso = undefined;
    }
  }
}

class PrefixApi {
  public async init(): Promise<void> {
  }

  public async create(): Promise<void> {
    return app.getPrefix().create();
  }

  public async refresh(): Promise<void> {
    return app.getPrefix().refresh();
  }

  public async isExist(): Promise<boolean> {
    return app.getPrefix().isExist();
  }

  public async isProcessed(): Promise<boolean> {
    return app.getPrefix().isProcessed();
  }

  public async sendLastProgress(): Promise<void> {
    app.getPrefix().sendLastProgress();
  }
}

class AppFoldersApi {
  public async init(): Promise<void> {
  }

  public async getGamesDir(): Promise<string> {
    return app.getAppFolders().getGamesDir();
  }
}

class GalleryApi {
  public async init(): Promise<void> {
  }

  public async findPortraits(name: string): Promise<ImageType[]> {
    return app.getGallery().findPortraits(name);
  }

  public async findIcons(name: string): Promise<ImageType[]> {
    return app.getGallery().findIcons(name);
  }
}

class WineTricksApi {
  public async init(): Promise<void> {
  }

  public async getList(): Promise<WineTrickItemType[]> {
    return app.getWineTricks().getList();
  }
}

class RepositoriesApi {
  public async init(): Promise<void> {
  }

  public async getList(): Promise<ItemType[]> {
    return app.getRepositories().getList();
  }

  public async getListByName(name: string): Promise<ItemType[]> {
    return app.getRepositories().getListByName(name);
  }

  public async installRunner(url: string): Promise<void> {
    await app.getTasks().installRunner(url);
  }
}

class SettingsApi {
  public async init(): Promise<void> {
  }

  public async get(): Promise<SettingsType> {
    return app.getSettings().toConfig();
  }

  /** Режим автослоёв нужен меню при сборке раздела Layers. */
  public async getAutoLayers(): Promise<boolean> {
    return app.getSettings().isAutoLayers();
  }

  public async set(path: string, value: string | boolean | number): Promise<void> {
    return app.getSettings().set(path, value);
  }
}

class PluginsApi {
  public async init(): Promise<void> {
  }

  public async install(): Promise<void> {
    const process = await app.getTasks().installPlugins();
    await process.wait();
  }

  public async getList(id?: string): Promise<PluginType[]> {
    return app.getPlugins().getList(id);
  }

  private async getListByType(type: PluginType['type'], id?: string): Promise<MenuItemType[]> {
    const items: PluginType[] = await this.getList(id);
    const result: MenuItemType[] = [];

    for await (const item of items) {
      if (type === item.type) {
        result.push({
          id: item.code,
          title: item.name,
          description: item.description,
          type: item.type,
          icon: 'settings',
          value: {
            value: item.value,
            labels: item.template as unknown as ValueLabels,
            type: ValueTypes.SELECT,
            hidden: false,
          },
        });
      }
    }

    return result;
  }

  public async getPlugins(id?: string): Promise<MenuItemType[]> {
    return this.getListByType('plugin', id);
  }

  public async getConfigs(id?: string): Promise<MenuItemType[]> {
    return this.getListByType('config', id);
  }

  public async getSettings(id?: string): Promise<MenuItemType[]> {
    return this.getListByType('settings', id);
  }
}

class SystemApi {
  public async init(): Promise<void> {
  }

  public async appExit(): Promise<void> {
    await app.getHost().quit();
  }
}

/** Снимок для карточки `Settings → Info`: CPU, RAM, GPU, Vulkan/OpenGL, NTSync, DXVK/VKD3D и раннер. */
class SystemInfoApi {
  public async init(): Promise<void> {
  }

  public async get(): Promise<SystemInfoType> {
    return app.getSystemInfo().get();
  }

  /** Живое состояние прокси: только его карточка обновляет чаще полного снимка. */
  public async getProxy(): Promise<ProxyStatus> {
    return app.getProxy().getStatus();
  }
}

class UpdateApi {
  public async init(): Promise<void> {
  }

  public async appVersion(): Promise<string> {
    return app.getUpdate().getVersion();
  }

  public async getList(): Promise<MenuItemType[]> {
    const result: UpdateItem[] = [];
    const update = app.getUpdate();
    const selfVersion: string = update.getVersion();
    const selfRemoteVersion: string = await update.getRemoteVersion();

    // Пункт появляется только при строгом старшинстве релиза: 1.0.24 в
    // репозитории не должен предлагаться как «обновление» для 1.0.25.
    const selfUpdateAvailable: boolean = await update.isUpdateAvailable()
      && await update.isSelfUpdateSupported();

    if (selfUpdateAvailable) {
      result.push({
        code: UpdateCode.PROTEWINE,
        name: 'ProteWine',
        version: selfVersion,
        remoteVersion: selfRemoteVersion,
      });
    }

    const plugins = app.getPlugins();
    const settings = app.getSettings();
    const checks: Array<Promise<UpdateItem | undefined>> = [
      this.getPluginUpdate(UpdateCode.DXVK, 'DXVK', plugins.getDxvk(), settings.isDxvk()),
      this.getPluginUpdate(UpdateCode.VKD3D_PROTON, 'VKD3D Proton', plugins.getVkd3dProton(), settings.isVkd3dProton()),
      this.getPluginUpdate(UpdateCode.D7VK, 'D7VK', plugins.getD7vk(), settings.isD7vk()),
      this.getPluginUpdate(UpdateCode.GXVK, 'GXVK', plugins.getGxvk(), settings.isGxvk()),
    ];
    // Один недоступный GitHub-репозиторий не должен обнулять весь список:
    // раньше `Promise.all` отклонялся целиком и Updates оставался пустым.
    const pluginUpdates: Array<UpdateItem | undefined> = await Promise.all(
      checks.map((check: Promise<UpdateItem | undefined>): Promise<UpdateItem | undefined> => {
        return check.catch((error: unknown): UpdateItem | undefined => {
          console.error('[ProteWine] plugin update check failed:', Utils.formatError(error));
          return undefined;
        });
      }),
    );

    result.push(...pluginUpdates.filter((item: UpdateItem | undefined): item is UpdateItem => Boolean(item)));

    return result.map((item: UpdateItem): MenuItemType => ({
      id: item.code,
      title: item.name,
      description: `Update ${item.version} -> ${item.remoteVersion}`,
      type: 'update',
      icon: UpdateCode.PROTEWINE === item.code ? 'update-self' : 'update-layer',
      item: {...item, type: 'update'},
      value: {
        value: '',
        labels: ValueLabels.FILE_MANAGER,
        type: ValueTypes.SELECT,
        hidden: false,
      },
    }));
  }

  /**
   * Пункт обновления общий для всех графических плагинов. Метаданные
   * удалять нельзя: установщик пишет версию сам только после успешного
   * копирования DLL. Сбой сети должен оставить прежнюю версию и прежние DLL,
   * а не пустую строку в `metadata/plugins.*`.
   */
  private async getPluginUpdate(
    code: UpdateCode,
    name: string,
    plugin: UpdatePlugin,
    enabled: boolean,
  ): Promise<UpdateItem | undefined> {
    // Выключенный плагин не переустанавливается (`isRequired()` = false),
    // поэтому `Updates` не должен предлагать пункт и тем более удалять его
    // метаданные без установки новой версии.
    if (!enabled || !await plugin.isInstalled()) {
      return undefined;
    }

    const version: string = await plugin.getVersion();
    const remoteVersion: string = await plugin.getRemoteVersion();

    if (!version || !remoteVersion) {
      return undefined;
    }

    const variantChanged: boolean = plugin.isVariantChanged
      ? await plugin.isVariantChanged()
      : false;

    if (version === remoteVersion && !variantChanged) {
      return undefined;
    }

    const versionLabel: string = plugin.getVersionLabel
      ? await plugin.getVersionLabel()
      : version;
    const remoteVersionLabel: string = plugin.getRemoteVersionLabel
      ? await plugin.getRemoteVersionLabel()
      : remoteVersion;

    return {code, name, version: versionLabel, remoteVersion: remoteVersionLabel};
  }

  private getPluginByUpdateCode(code: string): AbstractPlugin | undefined {
    const plugins = app.getPlugins();

    switch (code) {
      case UpdateCode.DXVK:
        return plugins.getDxvk();
      case UpdateCode.VKD3D_PROTON:
        return plugins.getVkd3dProton();
      case UpdateCode.D7VK:
        return plugins.getD7vk();
      case UpdateCode.GXVK:
        return plugins.getGxvk();
      default:
        return undefined;
    }
  }

  public async update(code: string): Promise<void> {
    if (UpdateCode.PROTEWINE === code) {
      const process = await app.getTasks().updateSelf();
      await process.wait();
      return;
    }

    const plugin: AbstractPlugin | undefined = this.getPluginByUpdateCode(code);

    if (!plugin) {
      return;
    }

    // Принудительная установка только выбранного плагина: остальные
    // установленные модули не перекачиваются и не могут заблокировать
    // обновление своим сетевым сбоем.
    const process = await app.getTasks().installPlugins([], [plugin.getCode()]);
    await process.wait();
  }
}

class LayersApi {
  public async init(): Promise<void> {
  }

  public async layerBefore(): Promise<void> {
    const process = await app.getTasks().layerBefore();
    await process.wait();
  }

  public async layerAfter(): Promise<void> {
    const process = await app.getTasks().layerAfter();
    await process.wait();
  }

  public async cancel(): Promise<void> {
    return app.getLayers().cancel();
  }

  public async remove(id: string): Promise<void> {
    const layer = await app.getLayers().getById(id);

    if (layer) {
      await layer.remove();
    }
  }

  public async updateTitle(id: string, title: string): Promise<void> {
    const layer = await app.getLayers().getById(id);

    if (layer) {
      await layer.setTitle(title);
    }
  }

  public async updateActive(id: string, value: boolean): Promise<void> {
    const layer = await app.getLayers().getById(id);

    if (layer) {
      layer.set('active', value);
      await layer.save();
    }
  }

  public async isProcessed(): Promise<boolean> {
    return app.getLayers().isProcessed();
  }

  public async exist(id: string): Promise<boolean> {
    const layer = await app.getLayers().database.getById(id);

    if (layer) {
      return app.getLayers().exist(layer);
    }

    return false;
  }

  public async dbList(): Promise<LayerDatabaseItemType[]> {
    return app.getLayers().database.getListWithPresence();
  }

  public async dbAdd(id: string): Promise<void> {
    const layer = await app.getLayers().getById(id);

    if (layer) {
      await app.getLayers().database.addLayer(layer);
    }
  }

  public async dbRemove(id: string): Promise<void> {
    const layer = await app.getLayers().database.getById(id);

    if (layer) {
      await app.getLayers().database.removeLayer(layer);
    }
  }

  public async dbExist(id: string): Promise<boolean> {
    const layer = await app.getLayers().getById(id);

    if (layer) {
      return app.getLayers().database.exist(layer);
    }

    return false;
  }

  public async layerAdd(id: string): Promise<void> {
    const layer = await app.getLayers().database.getById(id);

    if (layer) {
      await app.getLayers().addLayer(layer);
    }
  }

  public async layerRemove(id: string): Promise<void> {
    const layer = await app.getLayers().database.getById(id);

    if (layer) {
      await app.getLayers().removeLayer(layer);
    }
  }

  /** Список каталога внутри папки слоя; корень и путь проверяются на сервере. */
  public async listView(root: string, path: string): Promise<File[]> {
    const view: {folder: string, target: string} = await app.getLayers().getViewPath(root, path);

    return await listFiles(app.getFileSystem(), view.target);
  }

  /** Текст файла слоя для редактора. */
  public async readText(root: string, path: string): Promise<string> {
    return app.getLayers().readViewText(root, path);
  }

  /** Сохранение отредактированного текста в исходной кодировке файла. */
  public async writeText(root: string, path: string, text: string): Promise<void> {
    return app.getLayers().writeViewText(root, path, text);
  }

  /** Содержимое архива слоя (список записей). */
  public async archiveList(root: string, path: string): Promise<LayerArchiveItem[]> {
    return app.getLayers().listViewArchive(root, path);
  }

  /** Текст записи архива слоя для просмотра. */
  public async archiveRead(root: string, path: string, entry: string): Promise<string> {
    return app.getLayers().readViewArchiveEntry(root, path, entry);
  }

  /**
   * Список Layers и признак присутствия в БД приезжают вместе.
   * `database.getDirnames()` — один `glob`, он идёт параллельно обходу активного
   * каталога, так что загрузка списка не удлиняется. Раньше признак считался
   * в `dbExist()` на каждое нажатие Right: два обхода каталогов и десятки
   * `await core.fs.*` задерживали выезд меню действий и разрывали его анимацию.
   */
  public async getList(): Promise<MenuItemType[]> {
    const [items, databaseDirnames] = await Promise.all([
      app.getLayers().getList(),
      app.getLayers().database.getDirnames(),
    ]);

    return items.map((layer): MenuItemType => {
      const item: LayerType = layer.toObject();
      const id: string = item.id || `layer-${item.createdAt}`;
      const layer_item: LayerPresenceItemType = {
        ...item,
        present: databaseDirnames.has(layer.getDirname()),
        folder: core.path.resolve(layer.getFolder()),
      };

      return {
        id,
        title: item.title,
        description: item.sizeFormatted,
        type: 'layers',
        icon: 'layers-list',
        item: {...layer_item, type: 'layers'},
        value: {
          value: '',
          labels: ValueLabels.LAYER,
          type: ValueTypes.SELECT,
          hidden: true,
        },
      };
    });
  }
}

class RegistryApi {
  public async init(): Promise<void> {
  }

  public async get(key?: string): Promise<CoreRegistryQueryReport> {
    return await app.getRegistryEditor().get(key);
  }

  public async setValue(key: string, name: string, kind: RegistryValueKind, value: string): Promise<void> {
    await app.getRegistryEditor().setValue(key, name, kind, value);
  }

  public async addValue(key: string, name: string, value: string): Promise<void> {
    await app.getRegistryEditor().addValue(key, name, value);
  }

  public async deleteValue(key: string, name: string): Promise<void> {
    await app.getRegistryEditor().deleteValue(key, name);
  }

  public async addKey(parent: string, name: string): Promise<void> {
    await app.getRegistryEditor().addKey(parent, name);
  }

  public async deleteKey(key: string): Promise<void> {
    await app.getRegistryEditor().deleteKey(key);
  }
}

class NativeKeyboardApi {
  public async init(): Promise<void> {
  }

  public async open(): Promise<void> {
    return app.getNativeKeyboard().open();
  }

  public async close(): Promise<void> {
    return app.getNativeKeyboard().close();
  }
}

class GamepadsApi {
  public async init(): Promise<void> {
  }

  /** Каталог со скачанным снимком раскладок RetroArch для `core.gamepad`. */
  public async getProfilesDir(): Promise<string> {
    return app.getGamepads().getProfilesDir();
  }

  /** Ручная синхронизация раскладок (обычно идёт фоном при старте). */
  public async syncProfiles(): Promise<GamepadProfilesSync> {
    return app.getGamepads().syncProfiles();
  }

  /** Подключённые геймпады с текущими назначениями действий. */
  public async getMapping(): Promise<CoreGamepadDescribeDevice[]> {
    return app.getGamepads().getMappingState();
  }

  /** Переназначить действие и применить SDL-раскладку (файл + Hidraw=0). */
  public async setBinding(
    key: string,
    action: CoreGamepadAction,
    binding: CoreGamepadBinding,
  ): Promise<CoreGamepadDescribeDevice[]> {
    const devices: CoreGamepadDescribeDevice[] = await app.getGamepads().setBinding(key, action, binding);
    await this.applyRegistry();
    return devices;
  }

  /** Переназначить действие сразу на всех подключённых геймпадах. */
  public async setBindingAll(
    action: CoreGamepadAction,
    binding: CoreGamepadBinding,
  ): Promise<CoreGamepadDescribeDevice[]> {
    const devices: CoreGamepadDescribeDevice[] = await app.getGamepads().setBindingAll(action, binding);
    await this.applyRegistry();
    return devices;
  }

  /** Вернуть стандартные привязки устройства (RetroArch) и очистить реестр. */
  public async resetMapping(key: string): Promise<CoreGamepadDescribeDevice[]> {
    const devices: CoreGamepadDescribeDevice[] = await app.getGamepads().resetDevice(key);
    await this.applyRegistry();
    return devices;
  }

  /**
   * Применить настройку ProteWine Input из Settings: пересобрать SDL-файл,
   * реестр WineBus и `steam.sh` при переключении Enable/Disable.
   */
  public async applySettings(): Promise<void> {
    await app.getGamepads().syncInputConfig();
    await this.applyRegistry();
    // Если запись реестра пропущена из-за запущенной игры, следующая игра
    // применит актуальные строки WineBus, а не оставит прежние.
    app.getGames().resetGamepadRegistry();
  }

  /** Сбой реестра не должен терять уже сохранённый mapping.json. */
  private async applyRegistry(): Promise<void> {
    try {
      await app.getPlugins().applyExtraRegistry(await app.getGamepads().getRegistry());
    } catch (error: unknown) {
      console.warn('[ProteWine] gamepad registry apply failed:', Utils.formatError(error));
    }

    try {
      await app.getGames().updateSteamScripts();
    } catch (error: unknown) {
      console.warn('[ProteWine] gamepad steam scripts update failed:', Utils.formatError(error));
    }
  }
}

/** Настройки MangoHud и окно Test из раздела `Prefix → FPS Settings`. */
class StreamingApi {
  public async init(): Promise<void> {
  }

  public capabilities(): CoreStreamingCapabilities {
    return JSON.parse(core.streaming.capabilities()) as CoreStreamingCapabilities;
  }

  public profiles(): CoreStreamingProfile[] {
    return JSON.parse(core.streaming.profiles()) as CoreStreamingProfile[];
  }

  public hostStart(config: CoreStreamingHostConfig): number {
    return core.streaming.hostStart(JSON.stringify(config));
  }

  public hostStatus(id: number): CoreStreamingHostStatus {
    return JSON.parse(core.streaming.hostStatus(id)) as CoreStreamingHostStatus;
  }

  public hostAccept(id: number, clientId: string, slot: number = -1): void {
    core.streaming.hostAccept(id, clientId, slot);
  }

  public hostReject(id: number, clientId: string): void {
    core.streaming.hostReject(id, clientId);
  }

  public hostKick(id: number, clientId: string): void {
    core.streaming.hostKick(id, clientId);
  }

  public hostReassign(id: number, clientId: string, slot: number): void {
    core.streaming.hostReassign(id, clientId, slot);
  }

  public hostNewInvite(id: number): string {
    return core.streaming.hostNewInvite(id);
  }

  public hostDiagnostics(id: number, extended: boolean): void {
    core.streaming.hostDiagnostics(id, extended);
  }

  public hostStop(id: number): void {
    core.streaming.hostStop(id);
  }

  public clientStart(config: CoreStreamingClientConfig): number {
    return core.streaming.clientStart(JSON.stringify(config));
  }

  public clientStatus(id: number): CoreStreamingClientStatus {
    return JSON.parse(core.streaming.clientStatus(id)) as CoreStreamingClientStatus;
  }

  public clientAttachVideo(id: number, rendererId: number, elementId: number): void {
    core.streaming.clientAttachVideo(id, rendererId, elementId);
  }

  public clientSetFsr(id: number, settings: CoreStreamingFsrSettings): void {
    core.streaming.clientSetFsr(id, JSON.stringify(settings));
  }

  public clientSetQuality(id: number, profile: string, bitrateKbps?: number, fps?: number): void {
    core.streaming.clientSetQuality(id, JSON.stringify({profile, bitrateKbps, fps}));
  }

  public clientSetGamepad(id: number, deviceId: string): void {
    core.streaming.clientSetGamepad(id, deviceId);
  }

  public clientSetScreenSize(id: number, width: number, height: number): void {
    core.streaming.clientSetScreenSize(id, width, height);
  }

  public clientDiagnostics(id: number, extended: boolean): void {
    core.streaming.clientDiagnostics(id, extended);
  }

  public clientStop(id: number): void {
    core.streaming.clientStop(id);
  }
}

class FpsApi {
  public async init(): Promise<void> {
  }

  public async getSettings(): Promise<MenuItemType[]> {
    const items: FpsMenuItem[] = app.getMangoHud().getMenuItems();

    return items.map((item: FpsMenuItem): MenuItemType => {
      const menuItem: MenuItemType = {
        id: item.id,
        title: item.title,
        description: item.description,
        icon: item.icon,
        type: item.type,
      };

      if (item.value) {
        menuItem.value = {
          value: item.value.value,
          labels: item.value.labels as unknown as ValueLabels,
          type: ValueTypes.SELECT,
          hidden: item.value.hidden,
        };
      }

      return menuItem;
    });
  }

  public async set(id: string, value: string | boolean | number): Promise<void> {
    await app.getMangoHud().setMenuItemValue(id, value);
  }

  public async test(fullscreen: boolean = false): Promise<void> {
    await app.getMangoHud().openTest(fullscreen);
  }

  public async getVersion(): Promise<string> {
    return app.getMangoHud().getVersion();
  }
}

export default class Api {
  private readonly FILE_SYSTEM: FileSystemApi = new FileSystemApi();
  private readonly KERNEL: KernelApi = new KernelApi();
  private readonly GAMES: GamesApi = new GamesApi();
  private readonly ISO: IsoApi = new IsoApi();
  private readonly PREFIX: PrefixApi = new PrefixApi();
  private readonly APP_FOLDERS: AppFoldersApi = new AppFoldersApi();
  private readonly GALLERY: GalleryApi = new GalleryApi();
  private readonly WINETRICKS: WineTricksApi = new WineTricksApi();
  private readonly REPOSITORIES: RepositoriesApi = new RepositoriesApi();
  private readonly SETTINGS: SettingsApi = new SettingsApi();
  private readonly PLUGINS: PluginsApi = new PluginsApi();
  private readonly SYSTEM: SystemApi = new SystemApi();
  private readonly SYSTEM_INFO: SystemInfoApi = new SystemInfoApi();
  private readonly UPDATE: UpdateApi = new UpdateApi();
  private readonly LAYERS: LayersApi = new LayersApi();
  private readonly NATIVE_KEYBOARD: NativeKeyboardApi = new NativeKeyboardApi();
  private readonly GAMEPADS: GamepadsApi = new GamepadsApi();
  private readonly REGISTRY: RegistryApi = new RegistryApi();
  private readonly FPS: FpsApi = new FpsApi();
  private readonly STREAMING: StreamingApi = new StreamingApi();

  public async init(): Promise<void> {
    const modules: Array<{init(): Promise<void>}> = [
      this.FILE_SYSTEM,
      this.KERNEL,
      this.GAMES,
      this.ISO,
      this.PREFIX,
      this.APP_FOLDERS,
      this.GALLERY,
      this.WINETRICKS,
      this.REPOSITORIES,
      this.SETTINGS,
      this.PLUGINS,
      this.SYSTEM,
      this.SYSTEM_INFO,
      this.UPDATE,
      this.LAYERS,
      this.NATIVE_KEYBOARD,
      this.GAMEPADS,
      this.FPS,
      this.STREAMING,
      this.REGISTRY,
    ];

    for await (const module of modules) {
      await module.init();
    }
  }

  public getFileSystem(): FileSystemApi { return this.FILE_SYSTEM; }
  public getKernel(): KernelApi { return this.KERNEL; }
  public getTasks(): Tasks { return app.getTasks(); }
  public getGames(): GamesApi { return this.GAMES; }
  public getIso(): IsoApi { return this.ISO; }
  public getPrefix(): PrefixApi { return this.PREFIX; }
  public getGallery(): GalleryApi { return this.GALLERY; }
  public getWineTricks(): WineTricksApi { return this.WINETRICKS; }
  public getRepositories(): RepositoriesApi { return this.REPOSITORIES; }
  public getSettings(): SettingsApi { return this.SETTINGS; }
  public getPlugins(): PluginsApi { return this.PLUGINS; }
  public getSystem(): SystemApi { return this.SYSTEM; }
  public getSystemInfo(): SystemInfoApi { return this.SYSTEM_INFO; }
  public getUpdate(): UpdateApi { return this.UPDATE; }
  public getLayers(): LayersApi { return this.LAYERS; }
  public getNativeKeyboard(): NativeKeyboardApi { return this.NATIVE_KEYBOARD; }
  public getGamepads(): GamepadsApi { return this.GAMEPADS; }
  public getRegistry(): RegistryApi { return this.REGISTRY; }
  public getAppFolders(): AppFoldersApi { return this.APP_FOLDERS; }
  public getFps(): FpsApi { return this.FPS; }
  public getStreaming(): StreamingApi { return this.STREAMING; }
}
