/**
 * Build-time сборка JS-приложения в один файл `dist/ui.js`.
 *
 * Node/esbuild работают только здесь. Рантайм получает уже готовый script и
 * исполняет его в QuickJS: ни Node API, ни внешних модулей в бинаре нет.
 */
import {build, transformSync} from 'esbuild';
import {existsSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import {dirname, join, resolve} from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const svelteDir = join(root, 'vendor/gpuix-svelte/node_modules/svelte');
const gpuixDir = join(root, 'vendor/gpuix-svelte/src');
const workDir = join(root, '.build');

mkdirSync(workDir, {recursive: true});
mkdirSync(join(root, 'dist'), {recursive: true});

/** `svelte`-субпуть → файл из vendored custom-renderer сборки. */
function resolveSvelte(path) {
  const manifest = JSON.parse(readFileSync(join(svelteDir, 'package.json'), 'utf8'));
  const key = path === 'svelte' ? '.' : `./${path.slice('svelte/'.length)}`;
  const target = manifest.exports[key];

  if (!target) return null;

  const selected = typeof target === 'string'
    ? target
    : target['custom-renderer'] ?? target.browser ?? target.default;

  return selected ? join(svelteDir, selected) : null;
}

const alias = {
  name: 'protewine-aliases',
  setup(build) {
    build.onResolve({filter: /^svelte(\/|$)/}, (args) => {
      const path = resolveSvelte(args.path);
      return path ? {path} : undefined;
    });

    build.onResolve({filter: /^gpuix-svelte(\/|$)/}, (args) => {
      const suffix = args.path === 'gpuix-svelte' ? 'index' : args.path.slice('gpuix-svelte/'.length);
      const base = join(gpuixDir, suffix);
      const candidates = [base, `${base}.ts`, `${base}.svelte`, `${base}.js`, join(base, 'index.ts')];
      const found = candidates.find((path) => existsSync(path));

      if (!found) throw new Error(`gpuix-svelte: cannot resolve ${args.path}`);
      return {path: found};
    });
  }
};

// Компилятор Svelte собирается отдельно и грузится как обычный ESM.
await build({
  entryPoints: [join(root, 'scripts/compiler-entry.ts')],
  outfile: join(workDir, 'compiler.mjs'),
  bundle: true,
  format: 'esm',
  platform: 'node',
  target: 'node20',
  plugins: [alias],
  logLevel: 'warning'
});

const compiler = await import(pathToFileURL(join(workDir, 'compiler.mjs')).href);

const sveltePlugin = {
  name: 'protewine-svelte',
  setup(build) {
    build.onLoad({filter: /\.svelte$/}, (args) => ({
      contents: compiler.compile_source(readFileSync(args.path, 'utf8'), args.path, 'gpuix-svelte/renderer'),
      loader: 'js'
    }));

    build.onLoad({filter: /\.svelte\.ts$/}, (args) => {
      // Svelte runes-модуль сначала теряет TypeScript-типы, потом компилируется.
      const source = transformSync(readFileSync(args.path, 'utf8'), {loader: 'ts'}).code;
      return {contents: compiler.compile_module(source, args.path), loader: 'js'};
    });
  }
};

const result = await build({
  entryPoints: [join(root, 'app.ts')],
  outfile: join(root, 'dist/ui.js'),
  bundle: true,
  format: 'esm',
  platform: 'node',
  mainFields: ['module', 'main'],
  conditions: ['import', 'default'],
  target: 'es2022',
  minify: true,
  charset: 'utf8',
  plugins: [alias, sveltePlugin],
  logLevel: 'warning'
});

const size = readFileSync(join(root, 'dist/ui.js')).length;
console.log(`[build-ui] dist/ui.js ${(size / 1024).toFixed(1)} KiB`);
