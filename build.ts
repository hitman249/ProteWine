import {build} from 'gpuix-svelte/build';

const archive: boolean = process.argv.includes('--archive');

const result = await build({
  entry: './standalone.ts',
  archive,
});

console.log('[build]', result.output);
