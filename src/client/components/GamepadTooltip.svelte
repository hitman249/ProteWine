<script lang="ts">
  import {gamepad_tooltip, type GamepadNotice} from '../modules/gamepad-tooltip.svelte.ts';
</script>

<!-- Левый нижний угол: подсказки о подключении/отключении геймпада поверх меню и попапов. -->
<div
  class="gamepad-tooltips"
  testid="gamepad-tooltips"
  style="position: absolute; left: 24px; bottom: 24px; display: flex; flex-direction: column; align-items: flex-start; gap: 10px; pointer-events: none;"
>
  {#each gamepad_tooltip.notices as notice (notice.id)}
    <div
      class="gamepad-tooltip"
      motion={{initial: {opacity: 0, left: -18}, animate: {opacity: notice.leaving ? 0 : 1, left: notice.leaving ? -18 : 0}, transition: {duration: 0.22, ease: 'ease'}}}
      style="position: relative; padding: 8px 14px; border-radius: 10px; border-width: 1px; border-style: solid; border-color: rgba(255, 255, 255, 0.18); background: linear-gradient(180deg, rgba(12, 22, 40, 0.84) 0%, rgba(12, 22, 40, 0.72) 100%); color: #ffffff; font-family: sans-serif; font-size: 13px; line-height: 20px; white-space: nowrap;"
    >
      <text>{notice.text}</text>
    </div>
  {/each}
</div>
