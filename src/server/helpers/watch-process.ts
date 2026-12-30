import EventListener from './event-listener';

type ResolveType = (text: string) => void;
type RejectType = (err: Error) => void;

/** Контракт `core.process.spawn` из прелюдии рантайма. */
export type CoreProcessHandle = {
  pid: number,
  gid: number,
  handleId: number,
  exitCode: number | null,
  stdout: (callback: (line: string) => void) => CoreProcessHandle,
  stderr: (callback: (line: string) => void) => CoreProcessHandle,
  exit: (callback: (code: number | null) => void) => CoreProcessHandle,
  text: () => Promise<string>,
  error: () => Promise<string>,
  wait: () => Promise<void>,
  kill: (signal?: string) => Promise<boolean>,
  killTree: () => Promise<boolean>,
  isFinish: () => boolean,
};

export enum WatchProcessEvent {
  STDOUT = 'stdout',
  STDERR = 'stderr',
  LOG = 'log',
}

function completed_handle(): CoreProcessHandle {
  const handle: CoreProcessHandle = {
    pid: 0,
    gid: 0,
    handleId: 0,
    exitCode: null,
    stdout: () => handle,
    stderr: () => handle,
    exit: () => handle,
    text: async () => '',
    error: async () => '',
    wait: async () => undefined,
    kill: async () => false,
    killTree: async () => false,
    isFinish: () => true,
  };

  return handle;
}

export default class WatchProcess extends EventListener {
  /** Процесс, который завершится вместе с фоновым Promise (нативные архивы). */
  public static fromPromise(task: Promise<void>): WatchProcess {
    const watch = new WatchProcess(completed_handle());

    task.then(
      () => watch.resolve(''),
      (error: Error) => watch.reject(error),
    );

    return watch;
  }

  private finish: boolean = false;
  private exitCodeValue: number | null = null;
  private readonly promise: Promise<string>;
  public resolve: ResolveType;
  private reject: RejectType;

  private readonly pid: number;
  private readonly gid: number;

  private readonly watch: CoreProcessHandle;

  private outChunks: string[] = [];
  private errorChunks: string[] = [];

  constructor(watch: CoreProcessHandle) {
    super();

    this.onStdout = this.onStdout.bind(this);
    this.onStderr = this.onStderr.bind(this);

    this.pid = watch.pid;
    this.gid = watch.gid;

    this.promise = new Promise((resolve: ResolveType, reject: RejectType): void => {
      this.resolve = (text: string): void => {
        this.finish = true;
        resolve(text);
      };

      this.reject = (err: Error): void => {
        this.finish = true;
        reject(err);
      };
    });

    this.watch = watch;

    watch.stdout(this.onStdout);
    watch.stderr(this.onStderr);

    watch.exit((code: number | null): void => {
      this.exitCodeValue = code;
      this.resolve(this.outChunks.join('\n'));
    });
  }

  public getPID(): number {
    return this.pid;
  }

  public getGID(): number {
    return this.gid;
  }

  /** Код завершения процесса; `null`, пока процесс не завершился. */
  public getExitCode(): number | null {
    return this.exitCodeValue;
  }

  private onStdout(line: string): void {
    this.outChunks.push(line);

    this.fireEvent(WatchProcessEvent.STDOUT, line);
    this.fireEvent(WatchProcessEvent.LOG, line);
  }

  private onStderr(line: string): void {
    this.errorChunks.push(line);

    this.fireEvent(WatchProcessEvent.STDERR, line);
    this.fireEvent(WatchProcessEvent.LOG, line);
  }

  public async kill(): Promise<boolean> {
    this.finish = true;

    return await this.watch.killTree();
  }

  public async wait(): Promise<void> {
    return this.promise.then((): void => undefined, (): void => undefined);
  }

  public async text(): Promise<string> {
    return this.promise.then(() => this.outChunks.join('\n'));
  }

  public async error(): Promise<string> {
    return this.promise.then(() => this.errorChunks.join('\n'));
  }

  public isFinish(): boolean {
    return this.finish;
  }
}
