/**
 * Глобальный `core.*` — типизированный контракт Rust-рантайма.
 * Node API здесь нет: всё, что приложению нужно от ОС, объявлено явно.
 */

export type CoreProgress = {
  success?: boolean,
  progress?: number,
  totalBytes?: number,
  transferredBytes?: number,
  totalBytesFormatted?: string,
  transferredBytesFormatted?: string,
  path?: string,
  name?: string,
  itemsCount?: number,
  itemsComplete?: number,
  event?: 'copy' | 'extract' | 'packing' | 'download' | 'prefix',
};

export type CoreRegistryApplyOptions = {
  /** Корень WINEPREFIX: там лежат system.reg/user.reg/userdef.reg. */
  prefixDir: string,
  /** `.reg`-файлы (REGEDIT4 / Windows Registry Editor Version 5.00) по порядку. */
  files: string[],
  /** Разобрать и применить в памяти, но не писать файлы реестра. */
  dryRun?: boolean,
};
export type CoreRegistryFileReport = {
  path: string,
  /** Распознанный заголовок файла, `null` — заголовок невалиден. */
  format: string | null,
  operations: number,
  problems: string[],
};
export type CoreRegistryApplyReport = {
  /** false — реестр не тронут: жив wineserver; его надо остановить и повторить. */
  applied: boolean,
  writes: string[],
  files: CoreRegistryFileReport[],
  /** PID wineserver, держащего блокировку prefix; `null` — сервер не запущен. */
  wineserverPid: number | null,
  createdKeys: number,
  deletedKeys: number,
  setValues: number,
  deletedValues: number,
  problems: string[],
};
export type CoreRegistryExportOptions = {
  /** Корень WINEPREFIX: там лежат system.reg/user.reg/userdef.reg. */
  prefixDir: string,
  /** Куда записать `.reg`. */
  file: string,
  /** Корневой ключ; пусто — весь реестр (HKLM + HKU), как `regedit /E file`. */
  key?: string,
  /** `5.00` (UTF-16LE, по умолчанию) или `REGEDIT4` (ANSI). */
  format?: string,
};
export type CoreRegistryExportReport = {
  /** false — файл не создан: корень не найден или ветвь недоступна. */
  exported: boolean,
  file: string,
  format: string,
  encoding: 'utf-16le' | 'ansi',
  roots: string[],
  keys: number,
  values: number,
  bytes: number,
  /** PID wineserver: файлы могли отставать от памяти сервера. */
  wineserverPid: number | null,
  problems: string[],
};

export type CoreRegistryQueryOptions = {
  /** Корень WINEPREFIX: там лежат system.reg/user.reg/userdef.reg. */
  prefixDir: string,
  /** Ключ; пусто — список корней HKLM/HKCU/HKCR/HKCC/HKU. */
  key?: string,
};
export type CoreRegistryQueryValue = {
  /** Пустое имя — значение по умолчанию (`@`). */
  name: string,
  typeName: string,
  display: string,
  /** Начальное значение для редактора; `null` — тип не редактируется. */
  editValue: string | null,
  editable: boolean,
  size: number,
};
export type CoreRegistryQueryReport = {
  found: boolean,
  /** Текущий путь; пусто, когда запрошены корни. */
  key: string,
  roots: string[],
  /** Текущий ключ — симлинк; удаление затронуло бы цель, а не ссылку. */
  symlink: boolean,
  subkeys: string[],
  values: CoreRegistryQueryValue[],
  wineserverPid: number | null,
  problems: string[],
};

export type CoreSnapshotCollectOptions = {
  /** Корень drive_c prefix. */
  driveC: string,
  folders: string[],
  /** Каталог внутри drive_c, который не попадает в снапшот (игры). */
  exclude?: string,
  outFile: string,
};
export type CoreSnapshotLayerOptions = {
  driveC: string,
  layerDir: string,
  beforeDir: string,
  afterDir: string,
  /** Каталог пользователя в снапшоте, например users/neiron. */
  userFolder: string,
  /** Куда переименовать его в слое, например users/default. */
  userFolderReplace: string,
  /** Замены масок в changes.reg по порядку: (значение, маска). */
  replacements: Array<[string, string]>,
};
export type CoreSnapshotLayerReport = {
  files: number,
  registry: boolean,
  overrides: number,
};

export type CoreStat = {
  size: number,
  mtimeMs: number,
  mode: number,
  isFile: boolean,
  isDirectory: boolean,
  isSymbolicLink: boolean,
};

export type CoreAnalysis = {files: number, dirs: number, bytes: number};
/** Тип записи обхода дерева: симлинк не разворачивается в цель. */
export type CoreWalkKind = 'file' | 'dir' | 'symlink';
export type CoreWalkEntry = {path: string, kind: CoreWalkKind, size: number};
/** Запись содержимого архива; путь нормализован к прямым слэшам. */
export type CoreArchiveEntry = {path: string, directory: boolean, size: number};
export type CoreWalkOptions = {follow?: boolean};
export type CoreDecodedImage = {width: number, height: number, rgba: Uint8Array};
/**
 * Разобранный Windows `.lnk` в UTF-8. `ansi` — путь или аргументы берутся из
 * ANSI-полей (тогда можно перепробовать другую системную кодировку).
 */
export type CoreShortcutInfo = {
  path: string | null,
  arguments: string | null,
  workingDirectory: string | null,
  relativePath: string | null,
  name: string | null,
  ansi: boolean,
};
export type CoreFetchResponse = {status: number, headers: {[name: string]: string}, body: string};
/**
 * Прокси-подсистема: локальный SOCKS5 + автопоиск upstream'ов.
 * `discovery` — человекочитаемое состояние сканера, `upstreams` — сколько
 * точек в пуле (кеш + найденные в этом запуске).
 */
export type CoreProxyStartOptions = {
  /** Каталог кеша: списки, пул и политика доменов. */
  dir?: string,
  /** Порт локального SOCKS5, по умолчанию 11088. */
  port?: number,
  /** Порог остановки сканирования, по умолчанию 10. */
  minWorking?: number,
  /** Потолок рабочих прокси, по умолчанию 48. */
  maxWorking?: number,
  /** Размер пачки опроса, по умолчанию 500. */
  batchSize?: number,
  /** Таймаут одной проверки, мс; по умолчанию 3000. */
  probeTimeoutMs?: number,
  /** Параллельных проверок, по умолчанию 500 (размер пачки). */
  workers?: number,
  /** Сколько часов живёт кеш списков, по умолчанию 12. */
  listTtlHours?: number,
};
export type CoreProxyStatus = {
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
export type CoreProxyEnsureReport = {
  target: string,
  domain: string,
  port: number,
  /** ready — есть рабочий прокси; scanning — идёт поиск; failed — поиск исчерпан. */
  state: 'ready' | 'scanning' | 'failed' | 'direct' | 'disabled' | 'invalid',
  working: number,
  external: boolean,
};
export type CoreProxyEnvReport = {
  local: string | null,
  variables: {[name: string]: string},
};
export type CoreSteamBuild = {
  appId: number,
  name: string,
  branch: string,
  buildId: number,
  timeUpdated: number,
  size: number,
};
export type CoreFetchOptions = {
  method?: string,
  headers?: {[name: string]: string},
  body?: Uint8Array,
  ignoreCert?: boolean,
};
export type CoreCopyOptions = {
  overwrite?: boolean,
  follow?: boolean,
  link?: boolean,
  recursive?: boolean,
};

export type CoreWindowInfo = {
  id: number,
  pid: number,
  title: string,
  class: string,
  width: number,
  height: number,
};

export type CoreGamepadAction =
  | 'up' | 'down' | 'left' | 'right'
  | 'leftShoulder' | 'leftTrigger' | 'leftStick'
  | 'rightShoulder' | 'rightTrigger' | 'rightStick'
  | 'accept' | 'back' | 'x' | 'y'
  | 'leftStickX' | 'leftStickY' | 'rightStickX' | 'rightStickY'
  | 'start' | 'select' | 'guide';

export type CoreSoundEffect = 'enter' | 'select';

export type CoreGamepadBinding =
  | {type: 'button', code: number}
  | {type: 'axis', code: number, sign: number};

export type CoreGamepadDevice = {
  /** Стабильный id устройства (путь evdev). */
  id: string,
  /** Стабильный ключ пользовательской раскладки (`vid:pid` или имя). */
  key: string,
  /** Отображаемое имя из раскладки RetroArch или само имя устройства. */
  name: string,
  /** Имя, которое вернуло устройство (`EVIOCGNAME`). */
  deviceName: string,
  /** Имя совпавшего `.cfg` или `null`, когда сработал встроенный fallback. */
  profile: string | null,
  path: string,
  vendorId: number,
  productId: number,
  busType: number,
  versionId: number,
  fallback: boolean,
};

export type CoreGamepadChange = {
  kind: 'connected' | 'disconnected',
  device: CoreGamepadDevice,
};

export type CoreGamepadActionEvent = {
  deviceId: string,
  action: CoreGamepadAction,
  pressed: boolean,
};

export type CoreGamepadConnectReport = {
  devices: CoreGamepadDevice[],
};

export type CoreGamepadCapturedBinding = {
  deviceId: string,
  binding: CoreGamepadBinding,
};

export type CoreGamepadPollReport = {
  events: CoreGamepadActionEvent[],
  changes: CoreGamepadChange[],
  /** Идёт захват следующей нажатой кнопки для переназначения. */
  capturing: boolean,
  /** Захваченная кнопка; приходит один раз в ответе, завершающем захват. */
  captured?: CoreGamepadCapturedBinding,
};

export type CoreGamepadActionBindingReport = {
  action: CoreGamepadAction,
  label: string,
  defaultLabel: string,
  overridden: boolean,
  binding?: CoreGamepadBinding | null,
  defaultBinding?: CoreGamepadBinding | null,
};

export type CoreGamepadDescribeDevice = {
  id: string,
  key: string,
  name: string,
  deviceName: string,
  profile: string | null,
  fallback: boolean,
  vendorId: number,
  productId: number,
  busType: number,
  versionId: number,
  actions: CoreGamepadActionBindingReport[],
  sdlMappings: string[],
};

export type CoreGamepadDescribeReport = {
  devices: CoreGamepadDescribeDevice[],
};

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

export type CoreSpawnOptions = {cwd?: string, env?: {[name: string]: string}, shell?: boolean, detached?: boolean, pdeathsig?: boolean};


export type CoreStreamingStageMetrics = {
  captureUs: number,
  encodeUs: number,
  transportUs: number,
  decodeUs: number,
  fsrUs: number,
  renderUs: number,
  inputUs: number,
};

export type CoreStreamingNetworkMetrics = {
  rttMs: number,
  jitterMs: number,
  lossPercent: number,
  availableKbps: number,
  framesPerSecond: number,
  bitrateKbps: number,
  queueFrames: number,
};

export type CoreStreamingStageTimestamp = {
  stage: string,
  atUs: number,
  durationUs: number,
  frameId: number,
};

export type CoreStreamingDiagnostics = {
  stages: CoreStreamingStageMetrics,
  p50: CoreStreamingStageMetrics,
  p95: CoreStreamingStageMetrics,
  network: CoreStreamingNetworkMetrics,
  samples: number,
  droppedFrames: number,
  extended: CoreStreamingStageTimestamp[],
};

export type CoreStreamingProfile = {
  id: number,
  label: string,
  width: number,
  height: number,
  fps: number,
  defaultBitrateKbps: number,
  maxBitrateKbps: number,
};

export type CoreStreamingCapabilities = {
  webrtc: boolean,
  webrtcError: string | null,
  encoder: string,
  encoderReason: string | null,
  decoder: string,
  decoderReason: string | null,
  opus: boolean,
  pipewire: boolean,
  waylandSession: boolean,
  captureBackends: string[],
  gamepadUinput: boolean,
  fsrDevice: string | null,
  fsrError: string | null,
  icePorts: string,
  stunServer: string | null,
  profiles: CoreStreamingProfile[],
};

export type CoreStreamingFsrSettings = {
  enabled: boolean,
  sharpness: number,
  target: {mode: 'auto'} | {mode: 'custom', width: number, height: number},
};

export type CoreStreamingCaptureTarget =
  | {kind: 'x11Window', id: number}
  | {kind: 'x11Monitor', index: number}
  | {kind: 'portalScreen', preferWindow?: boolean}
  | {kind: 'gameWindow', pid: number, executable: string, allowMonitorFallback?: boolean};

export type CoreStreamingHostConfig = {
  target?: CoreStreamingCaptureTarget,
  width?: number,
  height?: number,
  fps?: number,
  port?: number,
  inviteCode?: string | null,
  audio?: boolean,
  stunServer?: string | null,
  turnServer?: string | null,
  maxUploadKbps?: number | null,
  preferDmabuf?: boolean,
};

export type CoreStreamingPendingClient = {
  clientId: string,
  name: string,
  address: string,
  version: string,
  profile: string,
  requestedAtMs: number,
};

export type CoreStreamingHostClientStatus = {
  clientId: string,
  name: string,
  address: string,
  slot: number | null,
  state: string,
  pingMs: number,
  lossPercent: number,
  jitterMs: number,
  bitrateKbps: number,
  width: number,
  height: number,
  fps: number,
  profile: string,
  profileId: number,
  inputReady: boolean,
  inputEvents: number,
  inputError: string | null,
  error: string | null,
  connectedAtMs: number,
  statsAgeMs: number,
};

export type CoreStreamingHostStatus = {
  running: boolean,
  sessionId: string,
  inviteCode: string,
  port: number,
  addresses: string[],
  encoder: string,
  captureWidth: number,
  captureHeight: number,
  captureTarget: string,
  audioOk: boolean,
  audioError: string | null,
  uinputAvailable: boolean,
  webrtcAvailable: boolean,
  pending: CoreStreamingPendingClient[],
  clients: CoreStreamingHostClientStatus[],
  lastError: string | null,
  diagnostics: CoreStreamingDiagnostics,
};

export type CoreStreamingClientConfig = {
  host: string,
  port?: number,
  inviteCode: string,
  name?: string,
  clientId?: string,
  version?: string,
  profile?: string,
  gamepadId?: string | null,
  gamepadProfilesDir?: string | null,
  fsr?: CoreStreamingFsrSettings,
  screenWidth?: number,
  screenHeight?: number,
  audio?: boolean,
};

export type CoreStreamingClientStatus = {
  running: boolean,
  state: string,
  clientId: string,
  name: string,
  host: string,
  port: number,
  sessionId: string,
  slot: number | null,
  pingMs: number,
  lossPercent: number,
  jitterMs: number,
  bitrateKbps: number,
  fps: number,
  width: number,
  height: number,
  profile: string,
  profileId: number,
  profileRequested: string,
  decoder: string,
  decoderAvailable: boolean,
  fsrEnabled: boolean,
  fsrSharpness: number,
  fsrTarget: string,
  fsrOutputWidth: number,
  fsrOutputHeight: number,
  fsrUpscaled: boolean,
  fsrDevice: string | null,
  audioOk: boolean,
  audioError: string | null,
  gamepadId: string | null,
  gamepadName: string | null,
  inputChannelOpen: boolean,
  controlChannelOpen: boolean,
  videoDisplayed: number,
  diagnosticsExtended: boolean,
  error: string | null,
  diagnostics: CoreStreamingDiagnostics,
};

export type CoreStreamingApi = {
  capabilities(): string,
  profiles(): string,
  hostStart(configJson: string): number,
  hostStatus(id: number): string,
  hostAccept(id: number, clientId: string, slot: number): void,
  hostReject(id: number, clientId: string): void,
  hostKick(id: number, clientId: string): void,
  hostReassign(id: number, clientId: string, slot: number): void,
  hostNewInvite(id: number): string,
  hostDiagnostics(id: number, extended: boolean): void,
  hostStop(id: number): void,
  clientStart(configJson: string): number,
  clientStatus(id: number): string,
  clientAttachVideo(id: number, rendererId: number, elementId: number): void,
  clientSetFsr(id: number, settingsJson: string): void,
  clientSetQuality(id: number, requestJson: string): void,
  clientSetGamepad(id: number, deviceId: string): void,
  clientSetScreenSize(id: number, width: number, height: number): void,
  clientDiagnostics(id: number, extended: boolean): void,
  clientStop(id: number): void,
};

export type CoreGpuiApi = {
  create(callback: (payloadJson: string) => void): number,
  init(id: number, optionsJson: string): void,
  applyBatch(id: number, json: string): string,
  tick(id: number): boolean,
  isInitialized(id: number): boolean,
  requiresTick(id: number): boolean,
  setFrameWakeCallback(id: number, callback: (() => void) | null): boolean,
  /** Попросить кадр без изменения дерева: старт анимации (`requestAnimationFrame`). */
  requestFrame(id: number): void,
  getWindowSize(id: number): string,
  getWindowInsets(id: number): string,
  setWindowTitle(id: number, title: string): void,
  setBackgroundShader(id: number, name: string): void,
  getBackgroundShader(id: number): string,
  activateWindow(id: number): void,
  minimizeWindow(id: number): void,
  zoomWindow(id: number): void,
  toggleFullscreen(id: number): void,
  /** Esc из fullscreen: снять fullscreen и maximize, вернуть окно в оконный режим. */
  exitFullscreenToWindowed(id: number): void,
  /** Текущее состояние fullscreen окна. */
  isFullscreen(id: number): boolean,
  blur(id: number): void,
  closeWindow(id: number): void,
  focusElement(id: number, elementId: number): void,
  focusNext(id: number): void,
  focusPrevious(id: number): void,
  getFocusedElementId(id: number): string,
  setWindowKeyEvents(id: number, keyDown: boolean, keyUp: boolean, eventId: number): void,
  setWindowSelectionChange(id: number, enabled: boolean, eventId: number): void,
  getSelectedText(id: number): string,
  clearSelection(id: number): void,
  registerFont(id: number, bytesBase64: string): void,
};

export type CoreApi = {
  gpui: CoreGpuiApi,
  streaming: CoreStreamingApi,
  gamepad: {
    connect(profilesDir: string): CoreGamepadConnectReport,
    disconnect(): CoreGamepadDevice[],
    poll(): CoreGamepadPollReport,
    reloadProfiles(profilesDir: string): number,
    /** JSON пользовательской раскладки кнопок (файл `data/configs/gamepads/mapping.json`). */
    setMapping(json: string): void,
    describe(): CoreGamepadDescribeReport,
    /** Захват следующего ввода; `deviceKey` ограничивает захват одним геймпадом. */
    captureStart(action?: CoreGamepadAction, deviceKey?: string): void,
    captureCancel(): void,
  },
  /** Короткие звуковые эффекты меню; громкость 0..100% только внутри приложения. */
  sound: {
    play(effect: CoreSoundEffect, volume?: number): boolean,
  },
  quit(code: number): void,
  /** Встроенные в бинарь ассеты: base64 без data-URI-префикса. */
  assets: {
    fontRegular(): string,
    fontBold(): string,
    icon(): string,
  },
  path: {
    sep: string,
    join(...parts: string[]): string,
    dirname(path: string): string,
    basename(path: string): string,
    resolve(...parts: string[]): string,
    relative(from: string, to: string): string,
    extname(path: string): string,
  },
  folders: {
    getCwd(): string,
    getRoot(): string,
    getHome(): string,
    getExecPath(): string,
    getStartFile(): string,
    getArguments(): string,
  },
  env: {
    get(name: string): string | undefined,
    exists(name: string): boolean,
    set(name: string, value: string): void,
    load(path: string): Promise<void>,
  },
  fs: {
    exists(path: string): Promise<boolean>,
    stat(path: string): Promise<CoreStat>,
    isDirectory(path: string): Promise<boolean>,
    isFile(path: string): Promise<boolean>,
    isSymbolicLink(path: string): Promise<boolean>,
    mkdir(path: string): Promise<void>,
    rm(path: string): Promise<void>,
    chmod(path: string): Promise<void>,
    touch(path: string): Promise<void>,
    mv(from: string, to: string, options?: {overwrite?: boolean}, onProgress?: (progress: CoreProgress) => void): Promise<void>,
    cp(src: string, dest: string, options?: CoreCopyOptions, onProgress?: (progress: CoreProgress) => void): Promise<void>,
    copyTree(src: string, dest: string, options?: CoreCopyOptions, onProgress?: (progress: CoreProgress) => void): Promise<void>,
    glob(pattern: string): Promise<string[]>,
    walk(path: string, options?: CoreWalkOptions): Promise<CoreWalkEntry[]>,
    readDir(path: string): Promise<string[]>,
    readFile(path: string): Promise<string>,
    readFileBytes(path: string): Promise<Uint8Array>,
    saveFile(path: string, data: string | Uint8Array): Promise<void>,
    appendFile(path: string, data: string | Uint8Array): Promise<void>,
    realpath(path: string): Promise<string>,
    readlink(path: string): Promise<string>,
    ln(src: string, link: string): Promise<void>,
    md5(path: string): Promise<string>,
    analyze(path: string): Promise<CoreAnalysis>,
    tmpDir(): Promise<string>,
    size(path: string): Promise<number>,
    extension(path: string): string,
    basename(path: string): string,
    dirname(path: string): string,
  },
  iso: {
    mount(image: string, mountpoint: string): Promise<void>,
    unmount(mountpoint: string): Promise<void>,
    isMounted(mountpoint: string): Promise<boolean>,
  },
  archive: {
    extract(path: string, dest: string, onProgress?: (progress: CoreProgress) => void): Promise<void>,
    pack(dir: string, dest: string, onProgress?: (progress: CoreProgress) => void): Promise<void>,
    isNative(path: string): Promise<boolean>,
    list(path: string): Promise<CoreArchiveEntry[]>,
    readEntry(path: string, entry: string): Promise<Uint8Array>,
  },
  net: {
    fetch(url: string, options?: CoreFetchOptions): Promise<CoreFetchResponse>,
    isConnected(): Promise<boolean>,
    download(url: string, dest: string, options?: {md5?: string, ignoreCert?: boolean}, onProgress?: (progress: CoreProgress) => void): Promise<void>,
    steamList(appIds: number[]): Promise<CoreSteamBuild[]>,
    steamInstall(appId: number, branch: string, dest: string, temp: string, onProgress?: (progress: CoreProgress) => void): Promise<void>,
    upload(url: string, field: string, path: string, contentType: string): Promise<boolean>,
    setDownloadLimit(bytesPerSecond: number): Promise<void>,
    setDnsServers(servers: string[]): void,
  },
  proxy: {
    start(options?: CoreProxyStartOptions): Promise<CoreProxyStatus>,
    stop(): Promise<CoreProxyStatus>,
    status(): Promise<CoreProxyStatus>,
    /** Запустить поиск для проблемного домена и подождать до `waitMs`. */
    ensure(target: string, waitMs?: number): Promise<CoreProxyEnsureReport>,
    /** Текущий маршрут URL: напрямую или через прокси. */
    route(url: string): Promise<'direct' | 'proxy'>,
    env(): Promise<CoreProxyEnvReport>,
  },
  image: {
    decode(bytes: Uint8Array): Promise<CoreDecodedImage>,
    resize(src: string, dest: string, width?: number | null, height?: number | null): Promise<void>,
    toJpeg(src: string, dest: string, quality?: number): Promise<void>,
    encodePng(width: number, height: number, rgba: Uint8Array): Promise<Uint8Array>,
  },
  link: {
    /** Разбор `.lnk`; `encoding` — ANSI-кодировка (windows-1251, ...). */
    parse(path: string, encoding?: string | null): Promise<CoreShortcutInfo>,
  },
  text: {
    decode(bytes: Uint8Array, encoding?: string): Promise<string>,
    encode(text: string, encoding?: string): Promise<Uint8Array>,
    base64Encode(bytes: Uint8Array): Promise<string>,
    base64Decode(text: string): Promise<Uint8Array>,
    isUtf16(bytes: Uint8Array): Promise<boolean>,
    isUtf8(bytes: Uint8Array): Promise<boolean>,
  },
  hash: {
    md5(data: string | Uint8Array): string,
    md5Text(text: string): string,
    md5Bytes(bytes: Uint8Array): string,
    md5File(path: string): Promise<string>,
    sha256(data: string | Uint8Array): string | Promise<string>,
    sha256Text(text: string): string,
    sha256File(path: string): Promise<string>,
  },
  sort: {naturalCompare(a: string, b: string): number},
  snapshot: {
    collect(options: CoreSnapshotCollectOptions): Promise<void>,
    buildLayer(options: CoreSnapshotLayerOptions): Promise<CoreSnapshotLayerReport>,
  },
  registry: {
    apply(options: CoreRegistryApplyOptions): Promise<CoreRegistryApplyReport>,
    export(options: CoreRegistryExportOptions): Promise<CoreRegistryExportReport>,
    query(options: CoreRegistryQueryOptions): Promise<CoreRegistryQueryReport>,
  },
  window: {
    list(): Promise<CoreWindowInfo[]>,
    forProcessTree(pid: number, executable?: string, ignoredIds?: number[]): Promise<CoreWindowInfo[]>,
  },
  os: {
    getPid(): number,
    getOSFamily(): 'linux' | 'unknown',
    getArch(): 'amd64' | 'arm64',
    getDistId(): string,
    getMachineId(): Promise<string>,
    getMemoryTotal(): number,
    getMemoryUsed(): number,
    getMemoryProcessUsage(): Promise<number>,
    getStorageTotal(path?: string): number,
    getStorageUsed(path?: string): number,
    getStorageTotalAsync(): Promise<number>,
    getStorageUsedAsync(): Promise<number>,
    getArgv(): string[],
    getExecPath(): string,
    runGc(): void,
  },
  process: {
    spawn(cmd: string, args?: string[], options?: CoreSpawnOptions): Promise<CoreProcessHandle>,
    exec(cmd: string): Promise<string>,
    execBytes(cmd: string): Promise<Uint8Array>,
    exists(pid: number): Promise<boolean>,
    which(command: string): Promise<string | undefined>,
    kill(pid: number, signal?: string): Promise<boolean>,
    killTree(pid: number): Promise<boolean>,
  },
};

declare global {
  const core: CoreApi;
}
