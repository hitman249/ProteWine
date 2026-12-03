<script lang="ts">
  import {onDestroy, onMount} from 'svelte';

  let {style = ''}: {style?: string} = $props();

  let phase: number = $state(0);
  let timer: ReturnType<typeof setInterval> | undefined;

  onMount(() => {
    timer = setInterval((): void => {
      phase = (phase + 0.014) % 1;
    }, 30);

    (timer as unknown as {unref?: () => void}).unref?.();
  });

  onDestroy(() => {
    if (timer) {
      clearInterval(timer);
    }
  });

  function ring_size(offset: number): number {
    const local: number = (phase + offset) % 1;
    return 32 * (0.2 + 0.8 * local);
  }

  function ring_opacity(offset: number): number {
    return Math.max(0, 1 - ((phase + offset) % 1));
  }
</script>

<div style="position: relative; width: 32px; height: 32px; display: flex; justify-content: center; align-items: center; {style}">
  <div style="position: absolute; width: {ring_size(0)}px; height: {ring_size(0)}px; left: {(32 - ring_size(0)) / 2}px; top: {(32 - ring_size(0)) / 2}px; border-width: 2px; border-style: solid; border-color: rgba(255,255,255,{ring_opacity(0)}); border-radius: {ring_size(0) / 2}px;"></div>
  <div style="position: absolute; width: {ring_size(0.5)}px; height: {ring_size(0.5)}px; left: {(32 - ring_size(0.5)) / 2}px; top: {(32 - ring_size(0.5)) / 2}px; border-width: 2px; border-style: solid; border-color: rgba(255,255,255,{ring_opacity(0.5)}); border-radius: {ring_size(0.5) / 2}px;"></div>
</div>
