import {AbstractModule} from './abstract-module';
import {readVdf, writeVdf} from '../helpers/vdf';
import type Config from './games/config';
import type AppFolders from './app-folders';
import type FileSystem from './file-system';
import type System from './system';
import Resizer from '../helpers/resizer';

export default class Steam extends AbstractModule {
  /** CRC32 без Node Buffer: таблица считается один раз. */
  private static crc_table: Uint32Array | null = null;

  private static crc32(text: string): number {
    if (!Steam.crc_table) {
      const table: Uint32Array = new Uint32Array(256);

      for (let index: number = 0; index < 256; index++) {
        let value: number = index;

        for (let bit: number = 0; bit < 8; bit++) {
          value = (value & 1) ? (0xedb88320 ^ (value >>> 1)) : (value >>> 1);
        }

        table[index] = value >>> 0;
      }

      Steam.crc_table = table;
    }

    let crc: number = 0xffffffff;
    const bytes: Uint8Array = new TextEncoder().encode(text);

    for (const byte of bytes) {
      crc = Steam.crc_table[(crc ^ byte) & 0xff] ^ (crc >>> 8);
    }

    return (crc ^ 0xffffffff) >>> 0;
  }
  private shortcutsPaths: string[] = [];

  private readonly config: Config;
  private readonly appFolders: AppFolders;
  private readonly fs: FileSystem;
  private readonly system: System;

  constructor(config: Config, appFolders: AppFolders, fs: FileSystem, system: System) {
    super();

    this.config = config;
    this.appFolders = appFolders;
    this.fs = fs;
    this.system = system;
  }

  public async init(): Promise<any> {
    const home: string = await this.system.getHomeDir();
    this.shortcutsPaths = await this.fs.glob(`${home}/.steam/steam/userdata/*/config/shortcuts.vdf`);
  }

  public async create(): Promise<void> {
    for await (const path of this.shortcutsPaths) {
      await this.createByPath(path);
    }
  }

  public async remove(): Promise<void> {
    for await (const path of this.shortcutsPaths) {
      await this.removeByPath(path);
    }
  }

  public async exist(): Promise<boolean> {
    for await (const path of this.shortcutsPaths) {
      if (await this.existByPath(path)) {
        return true;
      }
    }

    return false;
  }
  public async getAppId(): Promise<number> {
    return (Steam.crc32(`${await this.appFolders.getStartFile()}${this.config.title}`) | 0x80000000) >> 32 >>> 0;
  }

  private async createByPath(shortcutsPath: string): Promise<void> {
    await this.config.updateSteam();

    const appId: number = await this.getAppId();

    const template: any = await this.getTemplate();
    const buffer: Uint8Array = await this.readFile(shortcutsPath);
    const shortcuts: any = readVdf(buffer);

    const index: number = Object.keys(shortcuts['shortcuts'] || {}).findIndex((index: string) => shortcuts['shortcuts'][index]['appid'] === appId);

    if (-1 !== index) {
      for (const field of Object.keys(template)) {
        shortcuts['shortcuts'][index][field] = template[field];
      }
    } else {
      const result: any = {};
      let i: number = 0;

      for (const index of Object.keys(shortcuts['shortcuts'])) {
        result[i] = shortcuts['shortcuts'][index];
        i++;
      }

      result[i] = template;
      shortcuts['shortcuts'] = result;
    }

    await this.writeFile(shortcutsPath, writeVdf(shortcuts));

    const poster: string = await this.config.getPoster();
    const grid: string = `${this.fs.dirname(shortcutsPath)}/grid`;

    if (!await this.fs.exists(grid)) {
      await this.fs.mkdir(grid);
    }

    if (poster) {
      const posterSteam: string = `${grid}/${appId}p.jpg`;

      if (await this.fs.exists(posterSteam)) {
        await this.fs.rm(posterSteam);
      }

      await Resizer.create(this.fs, poster, posterSteam).toJPEG();
    }
  }

  private async removeByPath(shortcutsPath: string): Promise<void> {
    const appId: number = await this.getAppId();
    const buffer: Uint8Array = await this.readFile(shortcutsPath);
    const shortcuts: any = readVdf(buffer);

    const result: any = {};
    let i: number = 0;
    let exist: boolean = false;

    for (const key of Object.keys(shortcuts['shortcuts'] || {})) {
      if (appId !== shortcuts['shortcuts'][key]['appid']) {
        result[i] = shortcuts['shortcuts'][key];
        i++;
      } else {
        exist = true;
      }
    }

    shortcuts['shortcuts'] = result;

    if (exist) {
      await this.writeFile(shortcutsPath, writeVdf(shortcuts));
    }

    const grid: string = `${this.fs.dirname(shortcutsPath)}/grid`;
    const posterSteam: string = `${grid}/${appId}p.jpg`;
    const heroSteam: string = `${grid}/${appId}_hero.jpg`;
    const logoSteam: string = `${grid}/${appId}_logo.jpg`;

    for await (const image of [posterSteam, heroSteam, logoSteam]) {
      if (await this.fs.exists(image)) {
        await this.fs.rm(image);
      }
    }
  }

  private async existByPath(shortcutsPath: string): Promise<boolean> {
    const appId: number = await this.getAppId();
    const buffer: Uint8Array = await this.readFile(shortcutsPath);
    const shortcuts: any = readVdf(buffer);

    for (const key of Object.keys(shortcuts['shortcuts'] || {})) {
      if (appId === shortcuts['shortcuts'][key]['appid']) {
        return true;
      }
    }

    return false;
  }

  private async getTemplate(): Promise<any> {
    return {
      appid: await this.getAppId(),
      AppName: this.config.title,
      Exe: `"${this.config.getSteamPath()}"`,
      StartDir: `${await this.appFolders.getRootDir()}`,
      icon: (await this.config.getIcon()) || '',
      ShortcutPath: '',
      LaunchOptions: '',
      IsHidden: 0,
      AllowDesktopConfig: 1,
      AllowOverlay: 1,
      OpenVR: 0,
      Devkit: 0,
      DevkitGameID: '',
      DevkitOverrideAppID: 0,
      LastPlayTime: 0,
      FlatpakAppID: '',
      tags: {},
    };
  }

  private async readFile(filepath: string): Promise<Uint8Array> {
    return await core.fs.readFileBytes(filepath);
  }

  private async writeFile(filepath: string, buffer: Uint8Array): Promise<void> {
    await core.fs.saveFile(filepath, buffer);
  }
}