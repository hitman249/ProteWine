<script lang="ts">
  let {
    percent = 0,
    item = undefined,
  }: {
    dummy?: boolean,
    percent?: number,
    item?: unknown,
  } = $props();

  const SKIP: string[] = [':err:wineboot:', ':err:ntoskrnl:', ':err:ole:'];
  const text: string = $derived(String(item || ''));

  function is_skipped(): boolean {
    for (const skip of SKIP) {
      if (-1 !== text.indexOf(skip)) {
        return true;
      }
    }

    return false;
  }

  const color: string = $derived.by((): string => {
    if (!text) {
      return '#ffffff';
    }

    if (-1 !== text.indexOf(':err:') && !is_skipped()) {
      return 'rgb(247,255,0)';
    }

    return '#ffffff';
  });
  /** `.item` в эталоне: строка ошибки получает `text-shadow: 0 0 2px red`. */
  const shadow: string = $derived.by((): string => {
    if (!text) {
      return '';
    }

    if (-1 !== text.indexOf(':err:') && !is_skipped()) {
      return '0 0 2px red';
    }

    return '';
  });
</script>

<text
  style="display: flex; align-items: center; width: 100%; height: 100%; padding: 0; font-size: 17px; line-height: 26px; font-family: sans-serif; color: {color}; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; border-bottom-width: 1px; border-bottom-style: solid; border-color: rgba(255,255,255,{0.5 * percent / 100}); text-shadow: {shadow};"
>{text}</text>
