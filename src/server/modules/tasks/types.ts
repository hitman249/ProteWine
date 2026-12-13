import type {Progress} from '../archiver';

export enum TaskEvent {
  RUN = 'task:run',
  LOG = 'task:log',
  ERROR = 'task:error',
  PROGRESS = 'task:progress',
  BUS = 'task:bus',
  EXIT = 'task:exit',
}

/** Значения поля `module` в BodyBus. */
export enum BusModule {
  PREFIX = 'prefix',
  ISO = 'iso',
  LAYERS = 'layers',
}

/** События списка Layers, которые приходят через TaskEvent.BUS. */
export enum LayersEvent {
  CHANGED = 'changed',
}

/** События жизненного цикла prefix, которые приходят через TaskEvent.BUS. */
export enum PrefixEvent {
  CREATING = 'creating',
  CREATED = 'created',
  FAILED = 'failed',
  WARNING = 'warning',
}

export enum TaskType {
  ARCHIVER = 'archiver',
  KERNEL = 'kernel',
  WATCH_PROCESS = 'watch-process',
  CALLBACK = 'callback',
  FILE_SYSTEM = 'fs',
  REPOSITORIES = 'repositories',
  STEAM_RUNTIME = 'steam-runtime',
  PLUGINS = 'plugins',
  UPDATES = 'updates',
  LAYERS = 'layers',
}

export type BodyBus = {
  module: string,
  event: string,
  value: any,
  date?: string,
}

export type TaskRunEvent = {type: TaskType, cmd: string, date: string};
export type TaskLogEvent = {type: TaskType, line: string, date: string};
export type TaskErrorEvent = {type: TaskType, error: string, date: string};
export type TaskProgressEvent = {type: TaskType, progress: Progress, date: string};
export type TaskExitEvent = {type: TaskType, date: string};
