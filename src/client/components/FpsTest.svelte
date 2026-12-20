<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import {fps_test_window} from '../modules/fps-test.ts';

  /**
   * Отдельное окно Test: всю сцену рисует фоновый WGSL-шейдер `fps_test`,
   * подключённый к Vulkan-инстансу wgpu; поверх него MangoHud рисует HUD.
   * Компонент только передаёт фокус окна обработчику клавиатуры и геймпада.
   */
  onMount(() => {
    fps_test_window.start();
  });

  onDestroy(() => {
    fps_test_window.shutdown();
  });
</script>

<div style="position: relative; width: 100%; height: 100%;"></div>
