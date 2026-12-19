<script lang="ts">
  import type {GpuixEvent} from 'gpuix-svelte';
  import Utils from '../../server/helpers/utils';
  import type {CpuInfo} from '../../server/modules/system';
  import type {SystemInfoType} from '../../server/modules/system-info';
  import {client} from '../modules/runtime.ts';
  import {system_info, load_system_info} from '../modules/system-info.svelte.ts';
  import {is_occluded, type Rect} from '../modules/overlap.svelte.ts';

  type InfoRow = {label: string, value: string};

  /** Геометрия карточки: правый верхний угол, ширина 320 px. */
  const PANEL_TOP: number = 24;
  const PANEL_RIGHT: number = 24;
  const PANEL_WIDTH: number = 320;
  /**
   * Высота строки карточки. С D7VK, GXVK, NTSync и Proxy полный набор
   * достигает 15 строк, а карточка обязана остаться выше колонок меню:
   * 15 * 14 + 43 = 253 px, низ карточки 24 + 253 = 277 < 280.
   */
  const ROW_HEIGHT: number = 14;
  /**
   * Высота карточки при полном наборе полей (15 строк по 14px ≈ 253px):
   * 24 + 253 = 277, а колонки меню начинаются с 280
   * (`headersDummy * 110 + itemSpace`), поэтому карточка не задевает список
   * даже до точного `onlayout`.
   */
  const PANEL_GUESS_HEIGHT: number = 253;

  /**
   * Карточка привязана к правому краю окна, поэтому `onlayout` самой карточки
   * не помогает: при изменении ширины окна меняется только `x`, а `onlayout`
   * приходит лишь на изменение размера. Ширину окна сообщает прозрачная
   * обёртка размером 100% (`onlayout` срабатывает на resize), высоту
   * карточки — её собственный `onlayout`.
   *
   * До первого события ширина 0, значит `x = 0`: прямоугольник заведомо
   * пересекается с полосой меню и первый кадр не покажет карточку поверх
   * попапа.
   */
  let viewport_width: number = $state(0);
  let card_height: number = $state(PANEL_GUESS_HEIGHT);
  /** Последний живой статус прокси; `undefined` — используем снимок карточки. */
  let live_proxy: SystemInfoType['proxy'] | undefined = $state();

  function on_window_layout(event: GpuixEvent): void {
    viewport_width = event.width || 0;
  }

  function on_card_layout(event: GpuixEvent): void {
    card_height = event.height || PANEL_GUESS_HEIGHT;
  }

  const panel_rect: Rect = $derived({
    x: Math.max(0, viewport_width - PANEL_RIGHT - PANEL_WIDTH),
    y: PANEL_TOP,
    width: PANEL_WIDTH,
    height: card_height,
  });

  $effect((): void => {
    if (!system_info.enabled) {
      return;
    }

    void load_system_info();
  });

  /** Карточка гаснет, когда её прямоугольник занят меню, панелью выбора или попапом. */
  const visible: boolean = $derived(
    system_info.enabled && Boolean(system_info.data) && !is_occluded(panel_rect)
  );

  /**
   * Живой статус прокси. Полный снимок пересобирать каждые 3 s нельзя: он
   * читает CPU/GPU/Vulkan; дешёвый `core.proxy.status()` обновляет только
   * строку Proxy, пока карточка видима.
   */
  $effect((): (() => void) | undefined => {
    if (!visible) {
      return undefined;
    }

    let cancelled: boolean = false;

    const refresh = (): void => {
      client.getApi().getSystemInfo().getProxy().then((status: SystemInfoType['proxy']): void => {
        if (!cancelled) {
          live_proxy = status;
        }
      }).catch((error: unknown): void => {
        console.error('[ProteWine] proxy status failed:', error);
      });
    };

    refresh();
    const timer: ReturnType<typeof setInterval> = setInterval(refresh, 3000);

    return (): void => {
      cancelled = true;
      clearInterval(timer);
    };
  });

  /**
   * Убирает из модели хвосты, которые уже показаны отдельными строками:
   * `Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz` → `Intel Core i7-9700K`,
   * `AMD Ryzen 9 8945HS w/ Radeon 780M Graphics` → `AMD Ryzen 9 8945HS`
   * (частота — в строке Cores, видеоядро — в строке GPU).
   */
  function cpu_label(cpu: CpuInfo): string {
    const name: string = cpu.name
      .replace(/\s*\((?:R|TM)\)/gi, '')
      .replace(/\s+w\/\s+.*$/i, '')
      .replace(/\s+CPU @\s*[0-9.]+\s*GHz$/i, '')
      .replace(/\s+[0-9]+-Core Processor$/i, '')
      .replace(/\s+/g, ' ')
      .trim();

    return name || 'n/a';
  }

  /** `AMD Radeon RX 7900 XTX (RADV NAVI31)` → `AMD Radeon RX 7900 XTX`. */
  function gpu_label(name: string): string {
    const clean: string = name
      .replace(/\s*\([^)]*\)/g, '')
      .replace(/\s+/g, ' ')
      .trim();

    return clean || 'n/a';
  }

  function cores_label(cpu: CpuInfo): string {
    const parts: string[] = [];

    if (cpu.cores > 0) {
      parts.push(`${cpu.cores} ${1 === cpu.cores ? 'core' : 'cores'}`);
    }

    if (cpu.threads > 0 && cpu.threads !== cpu.cores) {
      parts.push(`${cpu.threads} threads`);
    }

    if (cpu.frequencyMHz > 0) {
      parts.push(`${(cpu.frequencyMHz / 1000).toFixed(2)} GHz`);
    }

    return parts.length > 0 ? parts.join(' · ') : 'n/a';
  }

  function ram_label(ram: SystemInfoType['ram']): string {
    if (ram.totalMB <= 0) {
      return 'n/a';
    }

    const total: string = Utils.convertBytes(ram.totalMB * 1024 ** 2);
    const free: string = Utils.convertBytes(Math.max(0, ram.freeMB) * 1024 ** 2);

    // `Ram.free` — это `total - used`, то есть объём, который система может
    // отдать процессам (колонка `available` в `free -m`), а не «free».
    return `${total} · ${free} available`;
  }

  function vram_label(bytes: number): string {
    return bytes > 0 ? Utils.convertBytes(bytes) : 'n/a';
  }

  /** Имя драйвера и его версия: `NVIDIA 550.78`, `radv Mesa 25.2.1`, `llvmpipe`. */
  function driver_label(gpu: SystemInfoType['gpu']): string {
    const name: string = gpu.driver.trim();
    const version: string = gpu.driverVersion
      .replace(/\s*\([^)]*\)/g, '')
      .replace(/\s+/g, ' ')
      .trim();

    if (!name && !version) {
      return 'n/a';
    }

    if (!version) {
      return name;
    }

    if (!name) {
      return version;
    }

    return version.toLowerCase().startsWith(name.toLowerCase()) ? version : `${name} ${version}`;
  }

  function runner_label(runner: SystemInfoType['runner']): string {
    return runner.version || runner.name || 'n/a';
  }

  /**
   * Прокси-подсистема: `off` — не запущена, `active` — есть живой upstream,
   * `scanning` — идёт автопоиск, `queued` — цель ждёт сканер, `idle` — сервер
   * жив, рабочих точек нет. `idle · N blocked` показывает, что проблемные
   * домены уже отмечены, а не что прокси «просто простаивает».
   * Живой статус обновляется отдельно от тяжёлого снимка CPU/GPU: автопоиск
   * запускается из нативного транспорта картинок без события в JS.
   */
  function proxy_label(proxy: SystemInfoType['proxy']): string {
    if (!proxy.running) {
      return 'off';
    }

    if (proxy.external) {
      return 'active · external';
    }

    if (proxy.upstreams > 0) {
      return `active · ${proxy.upstreams} upstream${1 === proxy.upstreams ? '' : 's'}`;
    }

    const discovery: string = proxy.discovery || '';
    const blocked: string = `${proxy.blockedDomains} blocked`;

    if (discovery.startsWith('scanning')) {
      return `scanning · ${blocked}`;
    }

    if (discovery.startsWith('queued')) {
      return `queued · ${blocked}`;
    }

    return proxy.blockedDomains > 0 ? `idle · ${blocked}` : 'idle';
  }

  const proxy_state: SystemInfoType['proxy'] | undefined = $derived(live_proxy || system_info.data?.proxy);

  const rows: InfoRow[] = $derived.by((): InfoRow[] => {
    const data: SystemInfoType | undefined = system_info.data;

    if (!data) {
      return [];
    }

    const result: InfoRow[] = [
      {label: 'CPU', value: cpu_label(data.cpu)},
      {label: 'Cores', value: cores_label(data.cpu)},
      {label: 'RAM', value: ram_label(data.ram)},
      {label: 'GPU', value: gpu_label(data.gpu.name)},
      {label: 'VRAM', value: vram_label(data.gpu.vramBytes)},
      {label: 'Driver', value: driver_label(data.gpu)},
      {label: 'Vulkan', value: data.vulkan || 'n/a'},
      {label: 'OpenGL', value: data.opengl || 'n/a'},
      // Активность ядерной синхронизации: модуль ntsync публикует /dev/ntsync.
      {label: 'NTSync', value: data.ntsync ? 'active' : 'inactive'},
    ];

    // Графические компоненты показываются только когда действительно установлены.
    if (data.dxvk) {
      result.push({label: 'DXVK', value: data.dxvk});
    }

    if (data.vkd3d) {
      result.push({label: 'VKD3D', value: data.vkd3d});
    }

    if (data.d7vk) {
      result.push({label: 'D7VK', value: data.d7vk});
    }

    if (data.gxvk) {
      result.push({label: 'GXVK', value: data.gxvk});
    }

    result.push({label: 'Runner', value: runner_label(data.runner)});
    result.push({label: 'Proxy', value: proxy_state ? proxy_label(proxy_state) : 'n/a'});

    return result;
  });
</script>

{#if system_info.data}
  <div
    class="system-info-viewport"
    onlayout={on_window_layout}
    style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; pointer-events: none;"
  >
    <div
      class="system-info"
      testid="system-info"
      onlayout={on_card_layout}
      motion={{initial: {opacity: 0}, animate: {opacity: visible ? 1 : 0}, transition: {duration: 0.22, ease: 'ease'}}}
      style="position: absolute; top: {PANEL_TOP}px; right: {PANEL_RIGHT}px; width: {PANEL_WIDTH}px; display: flex; flex-direction: column; padding: 10px 12px; background: linear-gradient(180deg, rgba(12, 22, 40, 0.66) 0%, rgba(12, 22, 40, 0.52) 100%); border-width: 1px; border-style: solid; border-color: rgba(255, 255, 255, 0.16); border-radius: 12px; pointer-events: none; font-family: sans-serif; color: #ffffff;"
    >
      <div style="display: flex; flex-direction: row; align-items: center; height: 12px; margin-bottom: 4px;">
        <text style="font-size: 10px; line-height: 12px; font-weight: bold; color: rgba(178, 214, 255, 0.62);">SYSTEM INFO</text>
      </div>

      <div style="height: 1px; margin-bottom: 6px; background: linear-gradient(90deg, rgba(255, 255, 255, 0.22) 0%, rgba(255, 255, 255, 0) 100%);"></div>

      {#each rows as row (row.label)}
        <div style="display: flex; flex-direction: row; align-items: center; height: {ROW_HEIGHT}px;">
          <text style="width: 58px; flex-shrink: 0; font-size: 10px; line-height: {ROW_HEIGHT}px; color: rgba(178, 214, 255, 0.55);">{row.label}</text>
          <text style="flex-grow: 1; flex-basis: 0; min-width: 0; font-size: 12px; line-height: {ROW_HEIGHT}px; text-align: right; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">{row.value}</text>
        </div>
      {/each}
    </div>
  </div>
{/if}
