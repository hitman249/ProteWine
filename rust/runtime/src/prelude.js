// Прелюдия JS: плоские функции хоста превращаются в привычные объекты.
// Node API здесь нет: только core.* и веб-подобные глобалы QuickJS.

(function () {
  // ── Веб-глобалы QuickJS ───────────────────────────────────────────
  // QuickJS не содержит WHATWG API; приложению нужны base64, UTF-8 и
  // URLSearchParams (Svelte reactivity). Node API здесь не появляется.

  function encodeBase64Bytes(bytes) {
    const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
    let result = '';
    for (let index = 0; index < bytes.length; index += 3) {
      const first = bytes[index];
      const second = bytes[index + 1] ?? 0;
      const third = bytes[index + 2] ?? 0;
      const chunk = (first << 16) | (second << 8) | third;
      result += alphabet[(chunk >> 18) & 63];
      result += alphabet[(chunk >> 12) & 63];
      result += index + 1 < bytes.length ? alphabet[(chunk >> 6) & 63] : '=';
      result += index + 2 < bytes.length ? alphabet[chunk & 63] : '=';
    }
    return result;
  }

  function decodeBase64Text(text) {
    const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
    const clean = String(text).replace(/[^A-Za-z0-9+/=]/g, '');
    const output = new Uint8Array(Math.floor(clean.length * 3 / 4));
    let length = 0;
    for (let index = 0; index < clean.length; index += 4) {
      const a = alphabet.indexOf(clean[index]);
      const b = alphabet.indexOf(clean[index + 1] ?? '=');
      const c = alphabet.indexOf(clean[index + 2] ?? '=');
      const d = alphabet.indexOf(clean[index + 3] ?? '=');
      const chunk = (a << 18) | (b << 12) | (c << 6) | d;
      output[length++] = (chunk >> 16) & 255;
      if (c !== -1) output[length++] = (chunk >> 8) & 255;
      if (d !== -1) output[length++] = chunk & 255;
    }
    return output.subarray(0, length);
  }

  if (typeof globalThis.btoa !== 'function') {
    globalThis.btoa = (binary) => encodeBase64Bytes(new Uint8Array(
      Array.prototype.map.call(String(binary), (char) => char.charCodeAt(0) & 255)
    ));
  }
  if (typeof globalThis.atob !== 'function') {
    globalThis.atob = (text) => {
      const bytes = decodeBase64Text(text);
      let binary = '';
      for (const byte of bytes) binary += String.fromCharCode(byte);
      return binary;
    };
  }

  class TextEncoderImpl {
    encode(text) {
      const output = [];
      for (const char of String(text)) {
        let code = char.codePointAt(0);
        // Одиночный суррогат по WHATWG заменяется на U+FFFD.
        if (code >= 0xd800 && code <= 0xdfff) code = 0xfffd;
        if (code < 0x80) output.push(code);
        else if (code < 0x800) output.push(0xc0 | (code >> 6), 0x80 | (code & 63));
        else if (code < 0x10000) output.push(
          0xe0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63)
        );
        else output.push(
          0xf0 | (code >> 18), 0x80 | ((code >> 12) & 63),
          0x80 | ((code >> 6) & 63), 0x80 | (code & 63)
        );
      }
      return new Uint8Array(output);
    }
  }

  class TextDecoderImpl {
    decode(bytes) {
      const input = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || []);
      const replacement = '\ufffd';
      let output = '';
      let index = 0;
      while (index < input.length) {
        const first = input[index];
        if (first < 0x80) {
          output += String.fromCharCode(first);
          index += 1;
          continue;
        }
        let needed = 0;
        let code = 0;
        let minimum = 0;
        if ((first & 0xe0) === 0xc0) {
          needed = 1; code = first & 0x1f; minimum = 0x80;
        } else if ((first & 0xf0) === 0xe0) {
          needed = 2; code = first & 0x0f; minimum = 0x800;
        } else if ((first & 0xf8) === 0xf0) {
          needed = 3; code = first & 0x07; minimum = 0x10000;
        } else {
          output += replacement;
          index += 1;
          continue;
        }
        let valid = true;
        for (let offset = 1; offset <= needed; offset += 1) {
          const next = input[index + offset];
          if (next === undefined || (next & 0xc0) !== 0x80) {
            valid = false;
            break;
          }
          code = (code << 6) | (next & 0x3f);
        }
        if (!valid || code < minimum || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) {
          output += replacement;
          index += 1;
          continue;
        }
        output += String.fromCodePoint(code);
        index += needed + 1;
      }
      return output;
    }
  }

  if (typeof globalThis.TextEncoder !== 'function') globalThis.TextEncoder = TextEncoderImpl;
  if (typeof globalThis.TextDecoder !== 'function') globalThis.TextDecoder = TextDecoderImpl;
  if (typeof globalThis.queueMicrotask !== 'function') {
    globalThis.queueMicrotask = (callback) => Promise.resolve().then(callback);
  }
  if (typeof globalThis.performance !== 'object') globalThis.performance = {now: () => Date.now()};

  if (typeof globalThis.URLSearchParams !== 'function') {
    globalThis.URLSearchParams = class URLSearchParams {
      constructor(init) {
        this._entries = [];
        if (typeof init === 'string' || init instanceof String) {
          const text = String(init).replace(/^\?/, '');
          if (text) {
            for (const pair of text.split('&')) {
              const parts = pair.split('=');
              this._entries.push([decodeURIComponent(parts[0] || ''), decodeURIComponent(parts[1] || '')]);
            }
          }
        } else if (Array.isArray(init)) {
          for (const pair of init) this._entries.push([String(pair[0]), String(pair[1])]);
        } else if (init && typeof init === 'object') {
          for (const key of Object.keys(init)) this._entries.push([key, String(init[key])]);
        }
      }
      _matches(name, value) {
        return value === undefined ? this._entries.some(([key]) => key === name)
          : this._entries.some(([key, item]) => key === name && item === value);
      }
      append(name, value) { this._entries.push([String(name), String(value)]); }
      delete(name, value) {
        if (value === undefined) this._entries = this._entries.filter(([key]) => key !== name);
        else this._entries = this._entries.filter(([key, item]) => !(key === name && item === value));
      }
      get(name) { return this._entries.find(([key]) => key === name)?.[1] ?? null; }
      getAll(name) { return this._entries.filter(([key]) => key === name).map(([, value]) => value); }
      has(name, value) { return this._matches(name, value); }
      set(name, value) {
        const index = this._entries.findIndex(([key]) => key === name);
        if (index === -1) this._entries.push([String(name), String(value)]);
        else {
          this._entries[index][1] = String(value);
          this._entries = this._entries.filter(([key], item) => key !== name || item === index);
        }
      }
      sort() { this._entries.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0); }
      keys() { return this._entries.map(([key]) => key)[Symbol.iterator](); }
      values() { return this._entries.map(([, value]) => value)[Symbol.iterator](); }
      entries() { return this._entries.map(([key, value]) => [key, value])[Symbol.iterator](); }
      forEach(callback, thisArg) {
        for (const [key, value] of this._entries) callback.call(thisArg, value, key, this);
      }
      toString() {
        return this._entries.map(([key, value]) =>
          `${encodeURIComponent(key)}=${encodeURIComponent(value)}`
        ).join('&');
      }
      get size() { return this._entries.length; }
      [Symbol.iterator]() { return this.entries(); }
    };
  }

  const internal = core.internal;

  function call(namespace, op, args, progress) {
    return new Promise((resolve, reject) => {
      if (progress === undefined) {
        namespace(op, JSON.stringify(args || []), resolve, reject);
      } else {
        namespace(op, JSON.stringify(args || []), resolve, reject, progress);
      }
    });
  }

  function bytesToBase64(bytes) {
    let binary = '';
    for (let offset = 0; offset < bytes.length; offset += 0x8000) {
      binary += String.fromCharCode.apply(null, bytes.subarray(offset, offset + 0x8000));
    }
    return btoa(binary);
  }

  function base64ToBytes(text) {
    const binary = atob(text);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) {
      bytes[index] = binary.charCodeAt(index);
    }
    return bytes;
  }

  // ── core.path ─────────────────────────────────────────────────────
  const SEP = '/';

  function normalise(path) {
    const parts = [];
    for (const part of path.split('/')) {
      if (part === '' || part === '.') continue;
      if (part === '..') {
        if (parts.length > 0 && parts[parts.length - 1] !== '..') parts.pop();
        else parts.push('..');
      } else {
        parts.push(part);
      }
    }
    return (path.startsWith('/') ? '/' : '') + parts.join('/');
  }

  core.path = {
    sep: SEP,
    join: function () {
      return normalise(Array.prototype.join.call(arguments, '/'));
    },
    dirname: (path) => {
      const trimmed = String(path).replace(/\/+$/, '');
      const index = trimmed.lastIndexOf('/');
      if (index < 0) return '.';
      if (index === 0) return '/';
      return trimmed.slice(0, index);
    },
    basename: (path) => {
      const trimmed = String(path).replace(/\/+$/, '');
      const index = trimmed.lastIndexOf('/');
      return index < 0 ? trimmed : trimmed.slice(index + 1);
    },
    resolve: function () {
      const values = [core.folders.getCwd()].concat(Array.prototype.slice.call(arguments));
      let path = '';
      for (const value of values) {
        const part = String(value);
        path = part.startsWith('/') ? part : `${path}/${part}`;
      }
      return normalise(path);
    },
    relative: (from, to) => {
      const absoluteFrom = core.path.resolve(from).split('/').filter((part) => part !== '');
      const absoluteTo = core.path.resolve(to).split('/').filter((part) => part !== '');
      let common = 0;
      while (
        common < absoluteFrom.length &&
        common < absoluteTo.length &&
        absoluteFrom[common] === absoluteTo[common]
      ) {
        common += 1;
      }
      const up = new Array(absoluteFrom.length - common).fill('..');
      return up.concat(absoluteTo.slice(common)).join('/') || '.';
    },
    extname: (path) => {
      const name = core.path.basename(path);
      const index = name.lastIndexOf('.');
      return index <= 0 ? '' : name.slice(index);
    }
  };

  // ── core.fs ───────────────────────────────────────────────────────
  const rawFs = internal.fs;
  const stat = (path) => call(rawFs, 'stat', [path]);

  core.fs = {
    exists: (path) => call(rawFs, 'exists', [path]),
    stat: stat,
    isDirectory: (path) => call(rawFs, 'isDirectory', [path]),
    isFile: (path) => call(rawFs, 'isFile', [path]),
    isSymbolicLink: (path) => call(rawFs, 'isSymbolicLink', [path]),
    mkdir: (path) => call(rawFs, 'mkdir', [path]),
    rm: (path) => call(rawFs, 'rm', [path]),
    chmod: (path) => call(rawFs, 'chmod', [path]),
    mv: function (from, to, options, onProgress) {
      return call(rawFs, 'mv', [from, to, options || {}], onProgress);
    },
    cp: function (src, dest, options, onProgress) {
      return call(rawFs, 'cp', [src, dest, options || {}], onProgress);
    },
    copyTree: function (src, dest, options, onProgress) {
      return call(rawFs, 'copyTree', [src, dest, options || {}], onProgress);
    },
    glob: (pattern) => call(rawFs, 'glob', [pattern]),
    walk: (path, options) => call(rawFs, 'walk', [path, options || {}]),
    readDir: (path) => call(rawFs, 'readDir', [path]),
    readFile: async (pathOrUrl) => {
      if (/^https?:\/\//i.test(pathOrUrl)) {
        const response = await core.net.fetch(pathOrUrl);
        return response.body;
      }
      return call(rawFs, 'readFile', [pathOrUrl]);
    },
    readFileBytes: async (pathOrUrl) => {
      if (/^https?:\/\//i.test(pathOrUrl)) {
        const text = await core.fs.readFile(pathOrUrl);
        return core.text.encode(text);
      }
      return call(rawFs, 'readFileBytes', [pathOrUrl]);
    },
    saveFile: (path, data) => {
      if (data instanceof Uint8Array) {
        return call(rawFs, 'saveFileBytes', [path, bytesToBase64(data)]);
      }
      return call(rawFs, 'saveFileText', [path, String(data)]);
    },
    appendFile: (path, data) => {
      if (data instanceof Uint8Array) {
        return call(rawFs, 'appendFileBytes', [path, bytesToBase64(data)]);
      }
      return call(rawFs, 'appendFileText', [path, String(data)]);
    },
    realpath: (path) => call(rawFs, 'realpath', [path]),
    readlink: (path) => call(rawFs, 'readlink', [path]),
    touch: (path) => call(rawFs, 'touch', [path]),
    ln: (src, link) => call(rawFs, 'ln', [src, link]),
    md5: (path) => call(rawFs, 'md5', [path]),
    analyze: (path) => call(rawFs, 'analyze', [path]),
    tmpDir: () => call(rawFs, 'tmpDir', []),
    size: async (path) => {
      const info = await stat(path);
      if (info.isDirectory) return (await call(rawFs, 'analyze', [path])).bytes;
      return info.size;
    },
    extension: (path) => core.path.extname(path),
    basename: (path) => core.path.basename(path),
    dirname: (path) => core.path.dirname(path)
  };

  // ── core.iso ──────────────────────────────────────────────────────
  const rawIso = internal.iso;
  core.iso = {
    mount: (image, mountpoint) => call(rawIso, 'mount', [image, mountpoint]),
    unmount: (mountpoint) => call(rawIso, 'unmount', [mountpoint]),
    isMounted: (mountpoint) => call(rawIso, 'isMounted', [mountpoint])
  };

  // ── core.archive ──────────────────────────────────────────────────
  const rawArchive = internal.archive;
  core.archive = {
    extract: function (path, dest, onProgress) {
      return call(rawArchive, 'extract', [path, dest], onProgress);
    },
    pack: function (dir, dest, onProgress) {
      return call(rawArchive, 'pack', [dir, dest], onProgress);
    },
    isNative: (path) => call(rawArchive, 'isNative', [path]),
    list: (path) => call(rawArchive, 'list', [path]),
    readEntry: (path, entry) => call(rawArchive, 'readEntry', [path, entry])
  };

  // ── core.net ──────────────────────────────────────────────────────
  const rawNet = internal.net;
  core.net = {
    fetch: function (url, options) {
      return call(rawNet, 'fetch', [url, options || {}]);
    },
    isConnected: () => call(rawNet, 'isConnected', []),
    download: function (url, dest, options, onProgress) {
      return call(rawNet, 'download', [url, dest, options || {}], onProgress);
    },
    upload: (url, field, path, contentType) =>
      call(rawNet, 'upload', [url, field, path, contentType]),
    setDownloadLimit: (bytesPerSecond) =>
      call(rawNet, 'setDownloadLimit', [bytesPerSecond]),
    steamList: (appIds) => call(rawNet, 'steamList', [appIds]),
    steamInstall: function (appId, branch, dest, temp, onProgress) {
      return call(rawNet, 'steamInstall', [appId, branch, dest, temp], onProgress);
    },
    setDnsServers: () => undefined
  };

  // ── core.proxy ────────────────────────────────────────────────────
  const rawProxy = internal.proxy;
  core.proxy = {
    start: (options) => call(rawProxy, 'start', [options || {}]),
    stop: () => call(rawProxy, 'stop', []),
    status: () => call(rawProxy, 'status', []),
    ensure: (target, waitMs) => call(rawProxy, 'ensure', [target, waitMs || 0]),
    route: (url) => call(rawProxy, 'route', [url]),
    env: () => call(rawProxy, 'env', [])
  };

  // ── core.image ────────────────────────────────────────────────────
  const rawImage = internal.image;
  core.image = {
    decode: async (bytes) => {
      const image = await call(rawImage, 'decode', [bytesToBase64(bytes)]);
      return {
        width: image.width,
        height: image.height,
        rgba: base64ToBytes(image.rgba)
      };
    },
    resize: (src, dest, width, height) =>
      call(rawImage, 'resize', [src, dest, width === undefined ? null : width, height === undefined ? null : height]),
    toJpeg: (src, dest, quality) =>
      call(rawImage, 'toJpeg', [src, dest, quality === undefined ? 80 : quality]),
    encodePng: (width, height, rgba) =>
      call(rawImage, 'encodePng', [width, height, bytesToBase64(rgba)])
  };

  // ── core.text ─────────────────────────────────────────────────────
  const rawText = internal.text;
  core.text = {
    decode: (bytes, encoding) =>
      call(rawText, 'decode', [bytesToBase64(bytes), encoding === undefined ? null : encoding]),
    encode: async (text, encoding) =>
      call(rawText, 'encode', [text, encoding === undefined ? null : encoding]),
    base64Encode: async (bytes) => call(rawText, 'base64Encode', [bytesToBase64(bytes)]),
    base64Decode: async (text) => call(rawText, 'base64Decode', [text]),
    isUtf16: async (bytes) => call(rawText, 'isUtf16', [bytesToBase64(bytes)]),
    isUtf8: async (bytes) => call(rawText, 'isUtf8', [bytesToBase64(bytes)])
  };

  // ── core.link ─────────────────────────────────────────────────────
  const rawLink = internal.link;
  core.link = {
    parse: (path, encoding) =>
      call(rawLink, 'parse', [path, encoding === undefined ? null : encoding])
  };

  // ── core.hash ─────────────────────────────────────────────────────
  const rawHashSync = core.hash;
  const rawHashJobs = internal.hash;
  core.hash = {
    md5: (data) =>
      typeof data === 'string'
        ? rawHashSync.md5Text(data)
        : rawHashSync.md5Bytes(bytesToBase64(data)),
    md5Text: (text) => rawHashSync.md5Text(text),
    md5Bytes: (bytes) => rawHashSync.md5Bytes(bytesToBase64(bytes)),
    md5File: (path) => call(rawHashJobs, 'md5File', [path]),
    sha256: async (data) =>
      typeof data === 'string'
        ? rawHashSync.sha256Text(data)
        : call(rawHashJobs, 'sha256File', [data]),
    sha256Text: (text) => rawHashSync.sha256Text(text),
    sha256File: (path) => call(rawHashJobs, 'sha256File', [path])
  };

  // ── core.snapshot ─────────────────────────────────────────────────
  // Тяжёлая часть снапшота живёт в Rust: обход дерева, хеши содержимого,
  // сравнение filelist/regedit и сборка слоя одним заданием.
  const rawSnapshot = internal.snapshot;
  core.snapshot = {
    collect: (options) => call(rawSnapshot, 'collect', [options || {}]),
    buildLayer: (options) => call(rawSnapshot, 'buildLayer', [options || {}])
  };

  // ── core.registry ────────────────────────────────────────────────
  // Импорт стандартных `.reg` (REGEDIT4 / Windows Registry Editor Version
  // 5.00 / Win 3.1) и экспорт `regedit /E` в Rust, без `wine regedit`.
  const rawRegistry = internal.registry;
  core.registry = {
    apply: (options) => call(rawRegistry, 'apply', [options || {}]),
    export: (options) => call(rawRegistry, 'export', [options || {}]),
    query: (options) => call(rawRegistry, 'query', [options || {}])
  };

  // ── core.gamepad ──────────────────────────────────────────────────
  // Синхронные вызовы evdev: опрос из таймера не создаёт поток на каждый тик.
  const rawGamepad = core.gamepad;
  core.gamepad = {
    connect: (profilesDir) => JSON.parse(rawGamepad.connect(String(profilesDir || ''))),
    disconnect: () => JSON.parse(rawGamepad.disconnect()),
    poll: () => JSON.parse(rawGamepad.poll()),
    reloadProfiles: (profilesDir) => rawGamepad.reloadProfiles(String(profilesDir || '')),
    setMapping: (json) => rawGamepad.setMapping(String(json || '')),
    describe: () => JSON.parse(rawGamepad.describe()),
    captureStart: (action, deviceKey) => {
      if (deviceKey === undefined) {
        return action === undefined
          ? rawGamepad.captureStart()
          : rawGamepad.captureStart(String(action));
      }
      // Явный `undefined` в позиционном аргументе rquickjs не превращает
      // строку в None, поэтому пустая строка означает «действие не задано».
      return rawGamepad.captureStart(
        action === undefined ? '' : String(action),
        String(deviceKey),
      );
    },
    captureCancel: () => rawGamepad.captureCancel()
  };

  // ── core.os / env ─────────────────────────────────────────────────
  const rawOs = internal.os;
  core.os.getMachineId = () => call(rawOs, 'getMachineId', []);
  core.os.getMemoryProcessUsage = () => call(rawOs, 'getMemoryProcessUsage', []);
  core.os.getStorageTotalAsync = () => call(rawOs, 'getStorageTotal', []);
  core.os.getStorageUsedAsync = () => call(rawOs, 'getStorageUsed', []);
  core.env.load = (path) => call(internal.env, 'load', [path]);

  // ── core.window ───────────────────────────────────────────────────
  const rawWindow = internal.window;
  core.window = {
    list: () => call(rawWindow, 'list', []),
    forProcessTree: (pid, executable, ignoredIds) =>
      call(rawWindow, 'forProcessTree', [pid, executable === undefined ? null : executable, ignoredIds || []])
  };

  // ── core.process ──────────────────────────────────────────────────
  const rawProcess = core.process;

  class ProcessHandle {
    constructor(info) {
      this.pid = info.pid;
      this.gid = info.gid;
      this.handleId = info.id;
      this.out = [];
      this.err = [];
      this.exitCode = null;
    }

    stdout(callback) {
      rawProcess.onStdout(this.handleId, (line) => {
        this.out.push(line);
        callback(line);
      });
      return this;
    }

    stderr(callback) {
      rawProcess.onStderr(this.handleId, (line) => {
        this.err.push(line);
        callback(line);
      });
      return this;
    }

    exit(callback) {
      rawProcess.onExit(this.handleId, (code) => {
        this.exitCode = code;
        callback(code);
      });
      return this;
    }

    text() {
      return new Promise((resolve, reject) => rawProcess.text(this.handleId, resolve, reject));
    }

    error() {
      return this.text().then(() => this.err.join('\n'));
    }

    wait() {
      return new Promise((resolve, reject) => rawProcess.wait(this.handleId, resolve, reject)).then(
        () => undefined
      );
    }

    kill(signal) {
      return Promise.resolve(
        signal === undefined ? rawProcess.kill(this.pid) : rawProcess.kill(this.pid, signal)
      );
    }

    killTree() {
      return Promise.resolve(rawProcess.killTree(this.pid));
    }

    isFinish() {
      return this.exitCode !== null;
    }
  }

  core.process = {
    spawn: async (cmd, args, options) =>
      new ProcessHandle(
        await new Promise((resolve, reject) =>
          rawProcess.spawn(cmd, JSON.stringify(args || []), JSON.stringify(options || {}), resolve, reject)
        )
      ),
    exec: (cmd) => new Promise((resolve, reject) => rawProcess.exec(cmd, resolve, reject)),
    execBytes: (cmd) => new Promise((resolve, reject) => rawProcess.execBytes(cmd, resolve, reject)),
    exists: async (pid) => rawProcess.exists(pid),
    which: async (command) => rawProcess.which(command),
    kill: (pid, signal) => Promise.resolve(rawProcess.kill(pid, signal)),
    killTree: (pid) => Promise.resolve(rawProcess.killTree(pid))
  };
})();
