<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import type {GpuixEvent} from 'gpuix-svelte';

  let {
    infinite = false,
    value = 0,
    style = '',
  }: {
    infinite?: boolean,
    value?: number,
    style?: string,
  } = $props();

  let width: number = $state(0);
  let phase: number = $state(0);
  let timer: ReturnType<typeof setInterval> | undefined;

  function on_layout(event: GpuixEvent): void {
    width = event.width || 0;
  }

  onMount(() => {
    if (!infinite) {
      return;
    }

    timer = setInterval((): void => {
      phase = (phase + 0.02) % 1;
    }, 40);

    (timer as unknown as {unref?: () => void}).unref?.();
  });

  onDestroy(() => {
    if (timer) {
      clearInterval(timer);
    }
  });

  const infinite_left: number = $derived(-0.4 * width + phase * 1.8 * width);
</script>

<div
  style="position: relative; margin-top: 10px; background-color: rgba(255,255,255,0.4); width: 80%; height: 6px; border-radius: 6px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.4); overflow: hidden; box-sizing: border-box; {style}"
  onlayout={on_layout}
>
  <div
    style="position: absolute; top: 0; bottom: 0; height: 100%; background-color: #ffffff; {infinite ? `left: ${infinite_left}px; width: 40%;` : `left: 0; width: ${value.toFixed(2)}%;`}"
  ></div>
</div>
