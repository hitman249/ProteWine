import {AbstractModule} from './abstract-module';
import type AppFolders from './app-folders';
import type Kernels from './kernels';
import type {Kernel} from './kernels';
import type FileSystem from './file-system';
import type Replaces from './replaces';
import type {CoreRegistryExportReport, CoreSnapshotLayerReport} from '../../types/core';

export enum Step {
  BEFORE = 'before',
  AFTER = 'after',
}

/**
 * Снапшот prefix: `before` — состояние до игровой операции, `after` — после.
 *
 * Тяжёлая часть живёт в Rust (`core.snapshot`): обход дерева, хеши содержимого,
 * построчное сравнение filelist/regedit и сборка слоя. Раньше каждый файл стоил
 * отдельного вызова моста (`walk` + `md5File`), а сравнение шло через внешний
 * `diff` с разбором вывода в JS и квадратичным `indexOf` — на десятках тысяч
 * файлов это и было причиной долгого создания снапшота.
 */
export default class Snapshot extends AbstractModule {
  private readonly appFolders: AppFolders;
  private readonly kernels: Kernels;
  private readonly fs: FileSystem;
  private readonly replaces: Replaces;

  private readonly folders: string[] = [
    'Program Files',
    'Program Files (x86)',
    'ProgramData',
    'metadata',
    'users',
    'windows',
  ];

  private readonly snapshotDir: string = '/snapshot';

  constructor(appFolders: AppFolders, fs: FileSystem, kernels: Kernels, replaces: Replaces) {
    super();

    this.appFolders = appFolders;
    this.kernels = kernels;
    this.fs = fs;
    this.replaces = replaces;
  }

  public async init(): Promise<any> {
  }

  private async getSnapshotDir(type: Step = Step.BEFORE): Promise<string> {
    return `${await this.appFolders.getCacheDir()}${this.snapshotDir}/${type}`;
  }

  private async getSnapshotFile(type: Step = Step.BEFORE): Promise<string> {
    return `${await this.getSnapshotDir(type)}/filelist`;
  }

  private async getSnapshotRegeditFile(type: Step = Step.BEFORE): Promise<string> {
    return `${await this.getSnapshotDir(type)}/regedit.reg`;
  }

  public async getLayerDir(): Promise<string> {
    return `${await this.appFolders.getCacheDir()}${this.snapshotDir}/layer`;
  }

  public async clear(): Promise<void> {
    const before: string = await this.getSnapshotDir(Step.BEFORE);
    const after: string = await this.getSnapshotDir(Step.AFTER);

    if (await this.fs.exists(before)) {
      await this.fs.rm(before);
    }

    if (await this.fs.exists(after)) {
      await this.fs.rm(after);
    }
  }

  /**
   * Создать filelist и экспорт реестра для шага снапшота.
   *
   * Обход, хеширование и запись filelist — одно задание Rust. Каталог игр
   * исключается из обхода, симлинки пропускаются: цель ссылки может быть вне
   * prefix (`users/Default/Desktop` → домашний каталог хоста).
   *
   * Экспорт реестра — второе задание Rust (`core.registry.export`): он пишет
   * `regedit.reg` прямо из ветвей prefix за доли секунды. Раньше здесь
   * запускался `wine regedit /E`, который поднимал wineserver и стоил
   * несколько секунд на большом prefix. Два задания идут параллельно: обход
   * дерева и разбор реестра не ждут друг друга.
   */
  private async create(type: Step = Step.BEFORE): Promise<void> {
    const kernel: Kernel = this.kernels.getKernel();
    const driveC: string = await kernel.getDriveCDir();
    const prefixDir: string = await kernel.getPrefixDir();

    const dir: string = await this.getSnapshotDir(type);
    const file: string = await this.getSnapshotFile(type);
    const reg: string = await this.getSnapshotRegeditFile(type);

    const relativeGamesFolder: string = await this.fs.relativePath(await kernel.getGamesDir(), driveC);

    if (await this.fs.exists(dir)) {
      await this.fs.rm(dir);
    }

    await this.fs.mkdir(dir);

    const [, report]: [void, CoreRegistryExportReport] = await Promise.all([
      core.snapshot.collect({
        driveC,
        folders: this.folders,
        exclude: relativeGamesFolder,
        outFile: file,
      }),
      core.registry.export({prefixDir, file: reg}),
    ]);

    if (!report.exported || 0 < report.problems.length) {
      console.warn('[ProteWine] snapshot registry export:', report.problems.join('\n'));
    }

    // Экспорт читает файлы ветвей: жив wineserver может держать в памяти
    // изменения, ещё не записанные в prefix. Для снапшота это предупреждение,
    // а не ошибка: слой собирается по сохранённому состоянию реестра.
    if (report.wineserverPid !== null) {
      console.warn('[ProteWine] snapshot registry export: wineserver is running, pid=', report.wineserverPid);
    }
  }

  public async createBefore(): Promise<void> {
    await this.create(Step.BEFORE);
  }

  /**
   * Создать `after` и собрать из пары снапшотов слой.
   *
   * `core.snapshot.buildLayer` выполняет всё сравнение и копирование одним
   * заданием: Myers-дифф реестра вместо внешнего `diff`, разность множеств для
   * filelist, параллельное копирование изменённых файлов с переименованием
   * каталога пользователя и `override-dll.reg` для библиотек слоя.
   *
   * Возвращает отчёт сборки: вызывающий решает, есть ли в слое реальные
   * изменения (`files`/`registry`), или каталог пуст и его нужно удалить.
   */
  public async createAfter(): Promise<CoreSnapshotLayerReport> {
    await this.create(Step.AFTER);

    const kernel: Kernel = this.kernels.getKernel();
    const driveC: string = await kernel.getDriveCDir();
    const username: string = await kernel.getUserName();

    const layer: string = await this.getLayerDir();

    if (await this.fs.exists(layer)) {
      await this.fs.rm(layer);
    }

    await this.fs.mkdir(layer);

    const report: CoreSnapshotLayerReport = await core.snapshot.buildLayer({
      driveC,
      layerDir: layer,
      beforeDir: await this.getSnapshotDir(Step.BEFORE),
      afterDir: await this.getSnapshotDir(Step.AFTER),
      userFolder: `users/${username}`,
      userFolderReplace: 'users/default',
      replacements: await this.replaces.getTemplateReplaces(),
    });

    if (report.files > 0) {
      const pathFiles: string = `${layer}/files`;

      if ((await this.fs.exists(pathFiles)) && (await this.fs.pack(pathFiles))) {
        await this.fs.rm(pathFiles);
      }
    }

    return report;
  }
}
