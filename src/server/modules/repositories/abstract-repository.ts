import {AbstractModule} from '../abstract-module';
import type AppFolders from '../app-folders';
import type FileSystem from '../file-system';
import type Network from '../network';
import type System from '../system';
import type {ItemType} from './index';

export default abstract class AbstractRepository extends AbstractModule {
  protected abstract readonly name: string;
  /**
   * Короткая подпись источника для карточки Runner repositories. Она живёт
   * в одном месте с `name`, поэтому новый репозиторий нельзя добавить без
   * описания: пустое поле — ошибка компиляции, а не пустая строка в UI.
   */
  protected abstract readonly description: string;

  protected readonly appFolders: AppFolders;
  protected readonly fs: FileSystem;
  protected readonly network: Network;
  protected readonly system: System;

  constructor(appFolders: AppFolders, fs: FileSystem, network: Network, system: System) {
    super();

    this.appFolders = appFolders;
    this.fs = fs;
    this.network = network;
    this.system = system;
  }

  public getName(): string {
    return this.name;
  }

  public getDescription(): string {
    return this.description;
  }

  /**
   * Натуральная сортировка по убыванию: `GE-Proton11-17` выше `GE-Proton10-34`.
   * Все сборки в Runner change показываются от новых к старым.
   */
  protected sortItems(items: ItemType[]): ItemType[] {
    return items.slice().sort((left: ItemType, right: ItemType): number => {
      return core.sort.naturalCompare(right.name, left.name);
    });
  }

  public abstract getList(): Promise<ItemType[]>;
}