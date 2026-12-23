<script lang="ts">
  import type ListSearch from '../../modules/list-search.svelte.ts';

  let {
    search,
  }: {
    search: ListSearch,
  } = $props();
</script>

<!-- Полупрозрачный тёмный блок с уже введёнными буквами; не перехватывает ввод. -->
{#if search.visible}
  <div
    class="popup-list-search"
    style="position: absolute; left: 0; right: 0; bottom: 22px; display: flex; flex-direction: row; justify-content: center;"
  >
    <div
      style="display: flex; align-items: center; justify-content: center; min-width: 72px; max-width: 70%; padding: 8px 26px; border-radius: 12px; background-color: rgba(0, 0, 0, 0.55);"
    >
      <text style="font-size: 24px; line-height: 32px; color: #ffffff; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">{search.buffer}</text>
    </div>
  </div>
{/if}
