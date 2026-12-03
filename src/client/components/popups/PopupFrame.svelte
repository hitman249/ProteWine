<script lang="ts">
  import type {Snippet} from 'svelte';
  import type {GpuixEvent} from 'gpuix-svelte';

  let {
    header_left = '',
    header_right = '',
    content_style = '',
    onresize = undefined,
    children,
    footer = undefined,
  }: {
    header_left?: string,
    header_right?: string,
    content_style?: string,
    onresize?: ((width: number, height: number) => void) | undefined,
    children: Snippet,
    footer?: Snippet | undefined,
  } = $props();

  let width: number = $state(0);

  function on_layout(event: GpuixEvent): void {
    width = event.width || 0;
    onresize?.(width, event.height || 0);
  }
</script>

<div
  class="popup"
  testid="popup"
  style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; display: flex; flex-direction: column; color: #ffffff; font-family: sans-serif;"
  onlayout={on_layout}
>
  <div style="display: flex; align-items: end; justify-content: end; height: 97px; width: {Math.max(0, width - 100)}px; margin-left: 50px; padding-bottom: 3px; border-bottom-width: 1px; border-bottom-style: solid; border-color: rgba(255,255,255,0.8); font-size: 18px; line-height: 27px;">
    <text style="flex-grow: 1; flex-basis: 0; min-width: 0; text-align: left; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">{header_left}</text>
    <text style="width: 250px; flex-shrink: 0; text-align: right;">{header_right}</text>
  </div>

  <div
    class="content"
    style="position: relative; display: flex; flex-direction: column; flex-grow: 1; flex-basis: 0; min-height: 0; width: 100%; {content_style}"
  >
    {@render children()}
  </div>

  <div style="display: flex; align-items: center; justify-content: end; height: 100px; width: {Math.max(0, width - 100)}px; margin-left: 50px; border-top-width: 1px; border-top-style: solid; border-color: rgba(255,255,255,0.8);">
    {@render footer?.()}
  </div>
</div>
