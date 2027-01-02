<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import Icon from '../icons/Icon.svelte';
  import {write_to_clipboard} from 'gpuix-svelte';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import type FormData from '../../models/form-data.ts';
  import type {MenuItem} from '../../modules/menu.ts';
  import type Config from '../../models/config.ts';
  import type {
    CoreStreamingCapabilities,
    CoreStreamingCaptureTarget,
    CoreStreamingHostConfig,
    CoreStreamingHostStatus,
  } from '../../../types/core.ts';

  const api = client.getApi();
  const streaming = api.getStreaming();
  const formData: FormData<MenuItem> | undefined = client.getPopup().getData();
  const menuItem: MenuItem | undefined = formData?.getData?.();
  const game: Config | undefined = menuItem?.item as Config | undefined;
  const isGameLaunch: boolean = Boolean(game && typeof game.id === 'string' && game.path);

  let capabilities: CoreStreamingCapabilities | undefined = $state();
  let status: CoreStreamingHostStatus | undefined = $state();
  let phase: string = $state('starting');
  let error: string | undefined = $state();
  let action_error: string | undefined = $state();
  let action_status: string = $state('');
  let diagnostics_open: boolean = $state(false);
  let host_id: number | undefined;
  let poll_timer: ReturnType<typeof setInterval> | undefined;
  let destroyed: boolean = false;
  let abort_launch: boolean = false;
  let skip_window_wait: boolean = false;
  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  function sleep(ms: number): Promise<void> {
    return new Promise((resolve) => setTimeout(resolve, ms));
  }

  function basename(path: string): string {
    const parts: string[] = path.split(/[\\/]/);
    return parts[parts.length - 1] || path;
  }

  function format_error(prefix: string, thrown: unknown): string {
    const text: string = thrown instanceof Error ? thrown.message : String(thrown);
    return `${prefix}: ${text}`;
  }

  function portal_capture_backend(): boolean {
    const backends: string[] = capabilities?.captureBackends || [];
    return Boolean(capabilities?.waylandSession)
      && backends.some((item: string): boolean => item.includes('PipeWire'));
  }

  function default_screen_target(): CoreStreamingCaptureTarget {
    const backends: string[] = capabilities?.captureBackends || [];
    const has_x11: boolean = backends.some((item: string): boolean => item.includes('X11'));
    const has_pipewire: boolean = backends.some((item: string): boolean => item.includes('PipeWire'));
    if (has_pipewire && (portal_capture_backend() || !has_x11)) {
      return {kind: 'portalScreen', preferWindow: false};
    }
    return {kind: 'x11Monitor', index: 0};
  }

  async function capture_window_baseline(): Promise<number[]> {
    try {
      const windows = await core.window.list();
      return windows.map((window): number => window.id);
    } catch (thrown: unknown) {
      console.warn('[ProteWine] streaming window baseline failed:', thrown);
      return [];
    }
  }

  async function resolve_target(): Promise<CoreStreamingCaptureTarget> {
    if (!isGameLaunch || !game) {
      return default_screen_target();
    }
    const existing = await api.getGames().getRunningGame();
    let window_baseline: number[] = [];
    if (!existing) {
      // Baseline до запуска: иначе любой уже открытый крупный top-level
      // X11-окно (включая InputOnly/helper Wine) принимается за окно игры.
      window_baseline = await capture_window_baseline();
      await api.getGames().runById(game.id, false, true);
    }
    const pid: number | undefined = await api.getGames().getRunningPid();
    if (!pid) {
      return default_screen_target();
    }
    const executable: string = basename(game.path);
    // Ждём окно игры; если Wine ещё стартует, захват монитора — безопасный
    // фолбэк, который всё равно показывает игру на полный экран.
    for (let attempt = 0; attempt < 15 && !abort_launch && !destroyed && !skip_window_wait; attempt += 1) {
      try {
        const windows = await core.window.forProcessTree(pid, executable, window_baseline);
        if (windows.length > 0) {
          // В Wayland-сессии окно игры (включая XWayland) захватываем через
          // PipeWire/portal: X11 root не содержит Wayland-сцену и GPU-кадры.
          if (portal_capture_backend()) {
            return {kind: 'portalScreen', preferWindow: false};
          }
          const best = windows.reduce((a, b) => {
            return (a.width * a.height >= b.width * b.height) ? a : b;
          });
          if (best && best.id > 0) {
            return {kind: 'x11Window', id: best.id};
          }
        }
      } catch (thrown: unknown) {
        console.warn('[ProteWine] game window lookup failed:', thrown);
      }
      await sleep(400);
    }
    return default_screen_target();
  }

  async function start_host(): Promise<void> {
    if (destroyed) {
      return;
    }
    phase = 'starting';
    error = undefined;
    action_error = undefined;
    action_status = '';
    capabilities = streaming.capabilities();
    if (!capabilities.webrtc) {
      phase = 'error';
      error = capabilities.webrtcError || 'WebRTC (webrtcbin) unavailable: install GStreamer webrtcbin';
      return;
    }
    if (capabilities.encoder === 'none') {
      phase = 'error';
      error = capabilities.encoderReason || 'Hardware H.264 encoder unavailable';
      return;
    }
    try {
      const target: CoreStreamingCaptureTarget = await resolve_target();
      if (destroyed || abort_launch) {
        return;
      }
      const config: CoreStreamingHostConfig = {
        target,
        width: 1920,
        height: 1080,
        fps: 60,
        port: 8555,
        audio: true,
        preferDmabuf: false,
      };
      host_id = streaming.hostStart(config);
      phase = 'running';
      poll_timer = setInterval(poll, 250);
      poll();
    } catch (thrown: unknown) {
      if (!destroyed) {
        phase = 'error';
        error = format_error('Failed to start Host session', thrown);
      }
    }
  }

  function poll(): void {
    if (destroyed || undefined === host_id) {
      return;
    }
    try {
      const next = streaming.hostStatus(host_id);
      status = next;
      if (!next.running) {
        phase = 'stopped';
        if (poll_timer) {
          clearInterval(poll_timer);
          poll_timer = undefined;
        }
      }
    } catch (thrown: unknown) {
      phase = 'error';
      error = format_error('Host session status', thrown);
      if (poll_timer) {
        clearInterval(poll_timer);
        poll_timer = undefined;
      }
    }
  }

  function with_action(callback: () => void, ok_text: string): void {
    if (undefined === host_id) {
      return;
    }
    try {
      callback();
      action_error = undefined;
      action_status = ok_text;
      poll();
    } catch (thrown: unknown) {
      action_error = format_error('Host action', thrown);
    }
  }

  function accept(clientId: string): void {
    with_action(() => streaming.hostAccept(host_id as number, clientId, -1), 'Client accepted');
  }

  function reject(clientId: string): void {
    with_action(() => streaming.hostReject(host_id as number, clientId), 'Client rejected');
  }

  function kick(clientId: string): void {
    with_action(() => streaming.hostKick(host_id as number, clientId), 'Client disconnected');
  }

  function reassign(clientId: string, slot: number): void {
    with_action(() => streaming.hostReassign(host_id as number, clientId, slot), `Client reassigned to slot ${slot + 1}`);
  }

  function copy_invite_code(): void {
    if (!status) {
      return;
    }
    if (write_to_clipboard(status.inviteCode)) {
      action_error = undefined;
      action_status = 'Invite code copied to clipboard';
    } else {
      action_status = '';
      action_error = 'Failed to copy invite code to clipboard';
    }
  }

  function new_invite(): void {
    if (undefined === host_id) {
      return;
    }
    try {
      streaming.hostNewInvite(host_id);
      action_error = undefined;
      action_status = 'New invite code created';
      poll();
    } catch (thrown: unknown) {
      action_error = format_error('New invite code', thrown);
    }
  }

  function toggle_diagnostics(): void {
    diagnostics_open = !diagnostics_open;
    if (undefined !== host_id) {
      try {
        streaming.hostDiagnostics(host_id, diagnostics_open);
        poll();
      } catch (thrown: unknown) {
        action_error = format_error('Diagnostics', thrown);
      }
    }
  }

  function stop_host(): void {
    if (poll_timer) {
      clearInterval(poll_timer);
      poll_timer = undefined;
    }
    if (undefined !== host_id) {
      try {
        streaming.hostStop(host_id);
      } catch (thrown: unknown) {
        console.warn('[ProteWine] host stop failed:', thrown);
      }
      host_id = undefined;
    }
  }

  function close_popup(): void {
    stop_host();
    if (client.getPopup().isOpen(PopupNames.STREAM_HOST)) {
      client.getPopup().back();
    }
  }

  function retry(): void {
    stop_host();
    abort_launch = false;
    skip_window_wait = false;
    void start_host();
  }

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.STREAM_HOST)) {
      return;
    }
    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key) {
      close_popup();
    }
  };

  export function bindEvents(): void {
    client.getKeyboard().on(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  export function unbindEvents(): void {
    client.getKeyboard().off(KeyboardPressEvent.KEY_DOWN, keyboardWatch);
  }

  onMount(() => {
    bindEvents();
    client.getGamepad().setSyntheticEnabled(false);
    void start_host();
  });

  onDestroy(() => {
    destroyed = true;
    abort_launch = true;
    unbindEvents();
    client.getGamepad().setSyntheticEnabled(true);
    stop_host();
  });

  const stage_rows = $derived.by((): Array<{label: string, value: string}> => {
    const d = status?.diagnostics;
    if (!d) {
      return [];
    }
    const us = (value: number): string => `${(value / 1000).toFixed(1)} ms`;
    return [
      {label: 'Capture p50/p95', value: `${us(d.p50.captureUs)} / ${us(d.p95.captureUs)}`},
      {label: 'Encode p50/p95', value: `${us(d.p50.encodeUs)} / ${us(d.p95.encodeUs)}`},
      {label: 'Transport p50/p95', value: `${us(d.p50.transportUs)} / ${us(d.p95.transportUs)}`},
      {label: 'Input p50/p95', value: `${us(d.p50.inputUs)} / ${us(d.p95.inputUs)}`},
      {label: 'Network RTT/jitter/loss', value: `${d.network.rttMs.toFixed(1)} ms / ${d.network.jitterMs.toFixed(1)} ms / ${d.network.lossPercent.toFixed(1)}%`},
      {label: 'Frames/lost', value: `${d.samples} / ${d.droppedFrames} (queue ${d.network.queueFrames})`},
    ];
  });

  function client_line(item: {
    name: string, clientId: string, address: string, slot: number | null, state: string,
    pingMs: number, lossPercent: number, jitterMs: number, bitrateKbps: number,
    width: number, height: number, fps: number, inputEvents: number, inputReady: boolean,
    inputError: string | null, error: string | null,
  }): string {
    const slot_label: string = null === item.slot ? 'waiting for slot' : `slot ${(item.slot as number) + 1}`;
    const input_label: string = item.inputReady
      ? `input: ${item.inputEvents}`
      : `input: ${item.inputError || 'no channel'}`;
    return `${slot_label} · ${item.name} (${item.clientId}) · ${item.state} · ping ${item.pingMs.toFixed(1)} ms · loss ${item.lossPercent.toFixed(1)}% · jitter ${item.jitterMs.toFixed(1)} ms · ${item.bitrateKbps} kbps · ${item.width}x${item.height}@${item.fps} · ${input_label}${item.error ? ` · ${item.error}` : ''}`;
  }
</script>

<PopupFrame header_left={isGameLaunch ? 'Play & Stream' : 'Host session'} header_right="Host" onresize={on_resize}>
  {#snippet children()}
    <div style="display: flex; flex-direction: column; width: 100%; height: 100%; padding: 10px 60px 0 60px; gap: 5px; color: #ffffff; font-family: sans-serif;">
      {#if phase === 'starting'}
        <div style="display: flex; flex-direction: column; align-items: center; justify-content: center; height: 100%; gap: 10px;">
          <text style="font-size: 22px; line-height: 30px;">Launching the game and preparing capture…</text>
          {#if capabilities}
            <text style="font-size: 14px; line-height: 20px; opacity: 0.8;">Encoder: {capabilities.encoder} · Decoder: {capabilities.decoder} · Opus: {capabilities.opus ? 'yes' : 'no'}</text>
          {/if}
          {#if isGameLaunch}
            <button
              onclick={() => { skip_window_wait = true; }}
              style="display: flex; align-items: center; justify-content: center; height: 34px; padding: 0 18px; border-radius: 17px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.6); background-color: rgba(255,255,255,0.12); color: #ffffff; font-size: 14px; cursor: pointer;"
            >
              <text>Capture monitor now</text>
            </button>
          {/if}
        </div>
      {:else if phase === 'error'}
        <div style="display: flex; flex-direction: column; align-items: center; justify-content: center; height: 100%; gap: 14px;">
          <text style="font-size: 18px; line-height: 26px; color: #ffb4b4; text-align: center;">{error}</text>
          <div style="display: flex; flex-direction: row; gap: 12px;">
            <button
              onclick={retry}
              style="display: flex; align-items: center; justify-content: center; height: 38px; padding: 0 20px; border-radius: 19px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.7); background-color: rgba(255,255,255,0.18); color: #ffffff; font-size: 16px; cursor: pointer;"
            >
              <text>Retry</text>
            </button>
            <button
              onclick={close_popup}
              style="display: flex; align-items: center; justify-content: center; height: 38px; padding: 0 20px; border-radius: 19px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.5); background-color: rgba(255,255,255,0.08); color: #ffffff; font-size: 16px; cursor: pointer;"
            >
              <text>Close</text>
            </button>
          </div>
        </div>
      {:else if phase === 'stopped'}
        <div style="display: flex; flex-direction: column; align-items: center; justify-content: center; height: 100%; gap: 12px;">
          <text style="font-size: 20px; line-height: 28px;">Streaming session ended</text>
          <button
            onclick={close_popup}
            style="display: flex; align-items: center; justify-content: center; height: 38px; padding: 0 24px; border-radius: 19px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.7); background-color: rgba(255,255,255,0.15); color: #ffffff; font-size: 16px; cursor: pointer;"
          >
            <text>Back to menu</text>
          </button>
        </div>
      {:else}
        {#if status}
          <div style="display: flex; flex-direction: row; align-items: flex-start; justify-content: space-between; gap: 16px;">
            <div style="display: flex; flex-direction: column; gap: 3px; flex-grow: 1; min-width: 0;">
              <text style="font-size: 14px; line-height: 20px; opacity: 0.75;">Invite code</text>
              <div style="display: flex; flex-direction: row; align-items: center; gap: 12px;">
                <text style="font-size: 34px; line-height: 42px; font-weight: bold; letter-spacing: 2px;">{status.inviteCode}</text>
                <button
                  onclick={copy_invite_code}
                  aria-label="Copy invite code"
                  testid="copy-invite-code"
                  style="display: flex; align-items: center; justify-content: center; width: 34px; height: 34px; border-radius: 8px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.35); background-color: rgba(255,255,255,0.08); cursor: pointer; flex-shrink: 0;"
                  hover="background-color: rgba(255,255,255,0.22); border-color: rgba(255,255,255,0.7);"
                  active="background-color: rgba(255,255,255,0.3);"
                >
                  <Icon icon="copy" size={22} status="plain" />
                </button>
              </div>
              <text style="font-size: 14px; line-height: 20px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">
                Address: {status.addresses.length > 0 ? status.addresses.join(', ') : 'localhost'}:{status.port}
              </text>
              {#if capabilities}
                <text style="font-size: 12px; line-height: 17px; opacity: 0.8;">
                  Forward to Host: TCP {status.port} (invite) · UDP/TCP {capabilities.icePorts} (media) · STUN: {capabilities.stunServer || 'off'}
                </text>
              {/if}
              <text style="font-size: 12px; line-height: 17px; opacity: 0.8;">
                {status.encoder} · capture {status.captureWidth}x{status.captureHeight} · audio: {status.audioOk ? 'OK' : (status.audioError || 'none')} · uinput: {status.uinputAvailable ? 'OK' : 'no permission'} · clients: {status.clients.length}/4
              </text>
              {#if status.lastError}
                <text style="font-size: 12px; line-height: 17px; color: #ffc0c0;">{status.lastError}</text>
              {/if}
              {#if action_error}
                <text style="font-size: 12px; line-height: 17px; color: #ffb4b4;">{action_error}</text>
              {:else if action_status}
                <text style="font-size: 12px; line-height: 17px; color: #b9ffd0;">{action_status}</text>
              {/if}
            </div>
            <div style="display: flex; flex-direction: column; align-items: flex-end; gap: 5px; width: 230px; flex-shrink: 0;">
              <button
                onclick={new_invite}
                style="display: flex; align-items: center; justify-content: center; width: 100%; height: 28px; border-radius: 14px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.6); background-color: rgba(255,255,255,0.12); color: #ffffff; font-size: 13px; cursor: pointer;"
              >
                <text>New invite code</text>
              </button>
              <button
                onclick={toggle_diagnostics}
                style="display: flex; align-items: center; justify-content: center; width: 100%; height: 28px; border-radius: 14px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.5); background-color: rgba(255,255,255,0.08); color: #ffffff; font-size: 13px; cursor: pointer;"
              >
                <text>{diagnostics_open ? 'Hide diagnostics' : 'Show diagnostics'}</text>
              </button>
              <button
                onclick={close_popup}
                style="display: flex; align-items: center; justify-content: center; width: 100%; height: 28px; border-radius: 14px; border-width: 1px; border-style: solid; border-color: rgba(255,130,130,0.65); background-color: rgba(255,90,90,0.14); color: #ffffff; font-size: 13px; cursor: pointer;"
              >
                <text>End session</text>
              </button>
            </div>
          </div>

          {#if diagnostics_open}
            <div style="display: flex; flex-direction: column; gap: 1px; padding: 5px 8px; border-radius: 8px; background-color: rgba(0,0,0,0.25);">
              {#each stage_rows as row (row.label)}
                <text style="font-size: 11px; line-height: 15px;">{row.label}: {row.value}</text>
              {/each}
              {#if status.diagnostics.extended.length > 0}
                {#each status.diagnostics.extended.slice(-8) as stamp}
                  <text style="font-size: 10px; line-height: 14px; opacity: 0.7;">{stamp.stage} · {stamp.durationUs} µs · frame {stamp.frameId}</text>
                {/each}
              {/if}
            </div>
          {/if}

          <div style="height: 1px; width: 100%; background-color: rgba(255,255,255,0.35); margin: 1px 0;"></div>

          <text style="font-size: 13px; line-height: 18px; opacity: 0.85;">Connection requests ({status.pending.length})</text>
          {#if status.pending.length === 0}
            <text style="font-size: 12px; line-height: 17px; opacity: 0.55;">No pending clients</text>
          {:else}
            <div style="display: flex; flex-direction: column; gap: 3px;">
              {#each status.pending as pending (pending.clientId)}
                <div style="display: flex; flex-direction: row; align-items: center; gap: 6px; min-height: 24px;">
                  <text style="flex-grow: 1; min-width: 0; font-size: 12px; line-height: 17px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">
                    {pending.name} ({pending.clientId}) · {pending.address} · profile {pending.profile}
                  </text>
                  <button
                    onclick={() => accept(pending.clientId)}
                    style="display: flex; align-items: center; justify-content: center; height: 22px; padding: 0 10px; border-radius: 11px; border-width: 1px; border-style: solid; border-color: rgba(130,255,170,0.7); background-color: rgba(80,220,120,0.2); color: #ffffff; font-size: 12px; cursor: pointer; flex-shrink: 0;"
                  >
                    <text>Accept</text>
                  </button>
                  <button
                    onclick={() => reject(pending.clientId)}
                    style="display: flex; align-items: center; justify-content: center; height: 22px; padding: 0 10px; border-radius: 11px; border-width: 1px; border-style: solid; border-color: rgba(255,140,140,0.7); background-color: rgba(255,90,90,0.16); color: #ffffff; font-size: 12px; cursor: pointer; flex-shrink: 0;"
                  >
                    <text>Reject</text>
                  </button>
                </div>
              {/each}
            </div>
          {/if}

          <div style="height: 1px; width: 100%; background-color: rgba(255,255,255,0.35); margin: 1px 0;"></div>

          <text style="font-size: 13px; line-height: 18px; opacity: 0.85;">Connected clients ({status.clients.length}/4)</text>
          {#if status.clients.length === 0}
            <text style="font-size: 12px; line-height: 17px; opacity: 0.55;">No clients connected yet — share the code and address with players</text>
          {:else}
            <div style="display: flex; flex-direction: column; gap: 4px;">
              {#each status.clients as item (item.clientId)}
                <div style="display: flex; flex-direction: column; gap: 2px; padding: 3px 6px; border-radius: 6px; background-color: rgba(0,0,0,0.2);">
                  <text style="font-size: 11px; line-height: 15px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">{client_line(item)}</text>
                  <div style="display: flex; flex-direction: row; align-items: center; gap: 4px;">
                    {#each [0, 1, 2, 3] as slot}
                      <button
                        onclick={() => reassign(item.clientId, slot)}
                        style="display: flex; align-items: center; justify-content: center; height: 20px; padding: 0 8px; border-radius: 10px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{item.slot === slot ? '0.85' : '0.35'}); background-color: rgba(255,255,255,{item.slot === slot ? '0.26' : '0.07'}); color: #ffffff; font-size: 11px; cursor: pointer;"
                      >
                        <text>Slot {slot + 1}</text>
                      </button>
                    {/each}
                    <div style="flex-grow: 1;"></div>
                    <button
                      onclick={() => kick(item.clientId)}
                      style="display: flex; align-items: center; justify-content: center; height: 20px; padding: 0 10px; border-radius: 10px; border-width: 1px; border-style: solid; border-color: rgba(255,140,140,0.7); background-color: rgba(255,90,90,0.18); color: #ffffff; font-size: 11px; cursor: pointer;"
                    >
                      <text>Kick</text>
                    </button>
                  </div>
                </div>
              {/each}
            </div>
          {/if}
        {:else}
          <text style="font-size: 18px; line-height: 26px;">Fetching status…</text>
        {/if}
      {/if}
    </div>
  {/snippet}
  {#snippet footer()}
    <div style="display: flex; flex-direction: row; align-items: center; width: 100%; padding: 0 30px 0 0; gap: 12px; font-size: 12px; line-height: 17px; color: rgba(255,255,255,0.65);">
      <text style="flex-grow: 1;">ESC — close the panel and end the session</text>
      <button
        onclick={close_popup}
        style="display: flex; align-items: center; justify-content: center; height: 34px; padding: 0 18px; border-radius: 17px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.65); background-color: rgba(255,255,255,0.12); color: #ffffff; font-size: 14px; cursor: pointer;"
      >
        <text>Close</text>
      </button>
    </div>
  {/snippet}
</PopupFrame>
