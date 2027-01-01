import AbstractKernel, {SessionType, type KernelGetCmdOptions} from './abstract-kernel';
import {wrapProtonPluginLaunch} from './proton-plugin-launcher';
import type System from '../system';
import type WatchProcess from '../../helpers/watch-process';
import type {App} from '../../app';
import type Environment from './environment';
import type {EnvType} from './environment';
import type Network from '../network';
import type Config from '../games/config';

export default class Proton extends AbstractKernel {
  protected innerPrefix: string = '/pfx';
  private steamDirs: string[] = [
    '/.steam',
    '/.local/share/Steam',
  ];

  private env: Environment;

  constructor(path: string, system: System, app: App) {
    super(path, system, app);
  }

  public async init(): Promise<any> {
    await super.init();

    if (this.env) {
      return;
    }

    this.env = await this.app.createEnv();
    this.env.set('STEAM_COMPAT_CLIENT_INSTALL_PATH', await this.getSteamDir());
    // Xalia — оверлей-подсказки Proton для лончеров Steam/Uplay/EA. ProteWine
    // запускает игры напрямую, а при DXVK на llvmpipe xalia.exe падает с
    // «No displays available» (DXGI не находит монитор у lavapipe) и обрывает
    // запуск игры, поэтому отключаем его.
    this.env.set('PROTON_USE_XALIA', '0');
    await this.env.fixDriver();
  }

  private async getSteamDir(): Promise<string> {
    const homeDir: string = await this.system.getHomeDir();

    for await (const path of this.steamDirs) {
      const steamDir: string = `${homeDir}${path}`;

      if (await this.fs.isDirectory(steamDir)) {
        return steamDir;
      }
    }

    // Steam-клиента нет, но Proton обращается к переменной безусловно
    // (`setup_prefix` падает с KeyError, если её не установить, а значение
    // "undefined" создаёт битую ссылку T:-диска). Берём корень приложения:
    // каталог реально существует, и T: указывает на переносимый корень.
    return await this.appFolders.getRootDir();
  }

  public async createPrefix(env: EnvType = {}): Promise<WatchProcess> {
    const prefix: string = await this.appFolders.getPrefixDir();

    if (!(await this.fs.exists(prefix))) {
      await this.fs.mkdir(prefix);
    }

    return this.run('getcompatpath ""', SessionType.PROTON, Object.assign({WINEDEBUG: 'fixme-all'}, env));
  }

  public async getCmd(
    cmd: string = '',
    session: SessionType = SessionType.RUN,
    env: {[field: string]: string} = {},
    options: KernelGetCmdOptions = {},
  ): Promise<string> {
    const proton: string = await this.appFolders.getProtonFile();
    const config: Config = this.app.getGames().getRunningGame();
    const desktop: string = config ? await config.getDesktop() : '';
    const targetCommand: string = [desktop, this.getLaunchMethod(cmd), cmd]
      .filter((chunk: string): boolean => chunk.length > 0)
      .join(' ');
    let launchTarget: string = targetCommand;

    // Proton setup_prefix при каждом `run` перезаписывает DXVK/VKD3D/NVAPI и
    // ddraw в prefix. Если плагины оставили restore-манифесты, запускаем игру
    // через prefix-only VBS-обёртку, которая возвращает их DLL после setup.
    if (SessionType.RUN === session) {
      const wrapped: string | undefined = await wrapProtonPluginLaunch(
        this.fs,
        await this.getDriveCDir(),
        targetCommand,
        options.pluginLaunchFileHost,
      );

      if (wrapped) {
        launchTarget = wrapped;
      }
    }

    return await this.container.getCmd(this.envToCmd(`"${proton}" ${session} ${launchTarget}`, Object.assign({}, this.env.toObject(), env)));
  }

  public async run(cmd: string = '', session: SessionType = SessionType.RUN, env: {[field: string]: string} = {}): Promise<WatchProcess> {
    let gameDir: string = await this.workDirPrefix(session);

    // Запасной путь для запусков без runningGame (установщики из C:\Games):
    // переход в каталог игры, как раньше.
    if (!gameDir && SessionType.RUN === session) {
      const regex: RegExp = /["']?C:[/\\]Games[/\\]([^/\\]+)/i;
      const match: RegExpMatchArray = cmd.match(regex);

      if (match) {
        gameDir = `cd "${await this.getGamesDir()}/${match[1]}" && `;
      }
    }

    return this.commandHandler(gameDir + await this.getCmd(cmd, session, env));
  }

  public async winetricks(cmd: string): Promise<WatchProcess> {
    const wineDir: string = await this.findWineDir();
    const prefix: string = await this.appFolders.getPrefixDir();
    const wineTricks: string = await this.appFolders.getWineTricksFile();

    const network: Network = this.app.getNetwork();
    const isBlockedRegion: boolean = await network.isBlockedRegion();
    const torify: string = (isBlockedRegion && await network.isTorify()) ? '--torify' : '';

    const env: Environment = await this.app.createEnv();
    env.addPath(`${wineDir}/bin`);
    env.set('WINEPREFIX', `${prefix}/pfx`);
    env.set('WINESERVER', `${wineDir}/bin/wineserver`);

    // `-q` обязателен: без него winetricks показывает GUI-диалоги внутри
    // wine (например, VC6RedistSetup_deu.exe при mfc42) и ждёт ответа вечно.
    const container: string = await this.container.getCmd(this.envToCmd(`"${wineTricks}" ${torify} -q ${cmd}`, env.toObject()));

    return this.commandHandler(container);
  }

  public async kill(): Promise<void> {
    await this.process?.kill();
  }

  public async regsvr32(filename: string): Promise<WatchProcess> {
    return await this.run(`regsvr32 "${filename}"`, SessionType.RUN_IN_PREFIX);
  }

  public async version(): Promise<string> {
    if (this.kernelVersion) {
      return this.kernelVersion;
    }

    const wineDir: string = await this.appFolders.getWineDir();
    const versionFile: string = `${wineDir}/version`;
    const runnerFile: string = `${wineDir}/runner`;

    if (await this.fs.exists(runnerFile)) {
      return await this.fs.fileGetContents(runnerFile);
    }

    if (await this.fs.exists(versionFile)) {
      const version: string = await this.fs.fileGetContents(versionFile);

      if (version) {
        const versionChunks: string[] = version.trim().split(' ');

        if (versionChunks[1]) {
          this.kernelVersion = 'Proton ' + versionChunks[1];
          return this.kernelVersion;
        }

        if (versionChunks[0]) {
          this.kernelVersion = versionChunks[0];
          return this.kernelVersion;
        }
      }
    }

    const process: WatchProcess = await this.run('--version', SessionType.RUN_IN_PREFIX);
    await process.wait();

    const version: string = (await process.text()).trim();

    if (version) {
      this.kernelVersion = version;
      return version;
    }
  }

  public async getUserName(): Promise<string> {
    return 'steamuser';
  }

  public async findWineDir(): Promise<string> {
    let wineDir: string = await this.appFolders.getWineDir();

    for (let name of ['wine', 'wine64']) {
      let path: string = `${wineDir}/bin/${name}`;

      if ((await this.fs.exists(path)) && (await this.fs.isFile(path))) {
        return wineDir;
      }

      for await (let path of await this.fs.glob(`${wineDir}/*`)) {

        let find: string = `${path}/bin/${name}`;

        if ((await this.fs.exists(find)) && (await this.fs.isFile(find))) {
          return path;
        }

        for await (let subPath of await this.fs.glob(`${path}/*`)) {

          let find: string = `${subPath}/bin/${name}`;

          if ((await this.fs.exists(find)) && (await this.fs.isFile(find))) {
            return subPath;
          }
        }
      }
    }

    return wineDir;
  }
}