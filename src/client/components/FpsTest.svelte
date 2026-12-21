<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import type {GpuixEvent} from 'gpuix-svelte';
  import {fps_test_window} from '../modules/fps-test.ts';

  /**
   * Отдельное окно Test: всю сцену рисует фоновый WGSL-шейдер `fps_test`,
   * подключённый к Vulkan-инстансу wgpu; поверх него MangoHud рисует HUD.
   * Компонент передаёт окну ввод: клавиатуру/геймпад (закрытие) и двойной
   * клик мышью (переключение fullscreen).
   */
  onMount(() => {
    fps_test_window.start();
  });

  onDestroy(() => {
    fps_test_window.shutdown();
  });

  function on_click(event: GpuixEvent): void {
    fps_test_window.onClick(event);
  }
</script>

<div
  hitbox="self"
  onclick={on_click}
  style="position: relative; width: 100%; height: 100%;"
></div>
