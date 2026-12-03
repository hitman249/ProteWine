// Build-time компилятор Svelte для custom renderer. В рантайм не попадает.
import { compileModule } from 'svelte/compiler';

export { compile_source } from '../vendor/gpuix-svelte/src/compile-core.ts';

export function compile_module(source: string, path: string): string {
  const { js, warnings } = compileModule(source, {filename: path, generate: 'client'});

  for (const warning of warnings) {
    console.warn(`[gpuix-svelte] ${path}: ${warning.message}`);
  }

  return js.code;
}
