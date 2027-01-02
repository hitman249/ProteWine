<script lang="ts">
  import {onDestroy, onMount} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import {get_native, is_fullscreen, toggle_fullscreen, exit_fullscreen_to_windowed, type GpuixEvent, type ShadowNode} from 'gpuix-svelte';
  import type {CoreGamepadDescribeDevice} from '../../../types/core.ts';
  import type {
    CoreStreamingCapabilities,
    CoreStreamingClientConfig,
    CoreStreamingClientStatus,
    CoreStreamingFsrSettings,
    CoreStreamingProfile,
  } from '../../../types/core.ts';

  const api = client.getApi();
  const streaming = api.getStreaming();

  let capabilities: CoreStreamingCapabilities | undefined = $state();
  let profiles: CoreStreamingProfile[] = $state([]);
  let host: string = $state('127.0.0.1');
  let port: string = $state('8555');
  let invite_code: string = $state('');
  let player_name: string = $state('Player');

  let profile_id: number = $state(3);
  let fsr_enabled: boolean = $state(false);
  let fsr_sharpness: number = $state(0.5);
  let fsr_target_mode: string = $state('auto');
  let fsr_custom_width: number = $state(1920);
  let fsr_custom_height: number = $state(1080);

  let gamepads: Array<{id: string, name: string}> = $state([]);
  let gamepad_index: number = $state(-1);
  let gamepad_profiles_dir: string | undefined;

  let client_id: number | undefined = $state(undefined);
  let status: CoreStreamingClientStatus | undefined = $state();
  /** ShadowNode элемента `<img>`, в который Rust-ядро пишет кадры стрима. */
  let video_node: ShadowNode | undefined;
  /** Element id, уже привязанный к клиентской сессии. */
  let attached_video_id: number | undefined;
  /** Последний переданный размер экрана (`WxH`). */
  let attached_screen_size: string = '';
  let phase: string = $state('setup');
  let error: string | undefined = $state();
  let overlay_visible: boolean = $state(true);
  let diagnostics_open: boolean = $state(false);
  let overlay_timer: ReturnType<typeof setTimeout> | undefined;
  let poll_timer: ReturnType<typeof setInterval> | undefined;
  let overlay_timer_started: boolean = false;
  let fullscreen_handled: boolean = false;
  let destroyed: boolean = false;
  let native_keyboard_open: boolean = false;

  const SHARPNESS_CHOICES: Array<{label: string, value: number}> = [
    {label: '0%', value: 0},
    {label: '25%', value: 0.25},
    {label: '50%', value: 0.5},
    {label: '75%', value: 0.75},
    {label: '100%', value: 1},
  ];
  const FSR_TARGETS: Array<{label: string, mode: string, width: number, height: number}> = [
    {label: 'Auto (screen)', mode: 'auto', width: 0, height: 0},
    {label: '720p', mode: 'custom', width: 1280, height: 720},
    {label: '1080p', mode: 'custom', width: 1920, height: 1080},
  ];

  function format_error(prefix: string, thrown: unknown): string {
    const text: string = thrown instanceof Error ? thrown.message : String(thrown);
    return `${prefix}: ${text}`;
  }

  function profile_label(): string {
    const profile = profiles.find((item) => item.id === profile_id);
    return profile ? profile.label.toLowerCase() : '1080p60';
  }

  function fsr_settings(): CoreStreamingFsrSettings {
    return {
      enabled: fsr_enabled,
      sharpness: fsr_sharpness,
      target: 'auto' === fsr_target_mode
        ? {mode: 'auto'}
        : {mode: 'custom', width: fsr_custom_width, height: fsr_custom_height},
    };
  }

  function gamepad_id(): string {
    if (gamepad_index < 0 || !gamepads[gamepad_index]) {
      return '';
    }
    return gamepads[gamepad_index].id;
  }

  function clear_timers(): void {
    if (poll_timer) {
      clearInterval(poll_timer);
      poll_timer = undefined;
    }
    if (overlay_timer) {
      clearTimeout(overlay_timer);
      overlay_timer = undefined;
    }
  }

  function release_fullscreen(): void {
    if (fullscreen_handled && true === is_fullscreen()) {
      exit_fullscreen_to_windowed();
    }
    fullscreen_handled = false;
  }

  function stop_client(): void {
    clear_timers();
    if (undefined !== client_id) {
      try {
        streaming.clientStop(client_id);
      } catch (thrown: unknown) {
        console.warn('[ProteWine] streaming client stop failed:', thrown);
      }
      client_id = undefined;
    }
    attached_video_id = undefined;
    attached_screen_size = '';
    release_fullscreen();
  }

  function close_popup(): void {
    stop_client();
    if (client.getPopup().isOpen(PopupNames.STREAM_CLIENT)) {
      client.getPopup().back();
    }
  }

  function connect(): void {
    error = undefined;
    if (!capabilities) {
      capabilities = streaming.capabilities();
    }
    if (!capabilities.webrtc) {
      phase = 'error';
      error = capabilities.webrtcError || 'WebRTC (webrtcbin) unavailable: install GStreamer webrtcbin';
      return;
    }
    if (capabilities.decoder === 'none') {
      phase = 'error';
      error = capabilities.decoderReason || 'Hardware H.264 decoder unavailable';
      return;
    }
    const trimmed_host: string = host.trim();
    const trimmed_code: string = invite_code.trim().toUpperCase();
    if (!trimmed_host || !trimmed_code) {
      phase = 'error';
      error = 'Enter the Host address and invite code';
      return;
    }
    const parsed_port: number = Number.parseInt(port, 10);
    const config: CoreStreamingClientConfig = {
      host: trimmed_host,
      port: Number.isFinite(parsed_port) && parsed_port > 0 ? parsed_port : 8555,
      inviteCode: trimmed_code,
      name: player_name.trim() || 'Player',
      profile: profile_label(),
      gamepadId: gamepad_id() || undefined,
      gamepadProfilesDir: gamepad_profiles_dir || undefined,
      fsr: fsr_settings(),
      screenWidth: 1920,
      screenHeight: 1080,
      audio: true,
    };
    try {
      client_id = streaming.clientStart(config);
      attached_video_id = undefined;
      attached_screen_size = '';
      phase = 'connecting';
      overlay_visible = true;
      overlay_timer_started = false;
      diagnostics_open = false;
      poll_timer = setInterval(poll, 200);
      poll();
    } catch (thrown: unknown) {
      phase = 'error';
      error = format_error('Connection failed', thrown);
      client_id = undefined;
    }
  }

  function poll(): void {
    if (destroyed || undefined === client_id) {
      return;
    }
    try {
      const next = streaming.clientStatus(client_id);
      status = next;
      if (next.running) {
        attach_video();
      }
      if (!next.running) {
        clear_timers();
        if (next.error) {
          error = next.error;
        }
        if ('rejected' === next.state || 'kicked' === next.state || 'error' === next.state || 'disconnected' === next.state) {
          phase = 'error';
        } else {
          phase = 'ended';
        }
        overlay_visible = true;
        if (undefined !== client_id) {
          try {
            streaming.clientStop(client_id);
          } catch (thrown: unknown) {
            console.warn('[ProteWine] streaming client final stop failed:', thrown);
          }
          client_id = undefined;
          release_fullscreen();
        }
        return;
      }
      if ('connected' === next.state) {
        phase = next.videoDisplayed > 0 ? 'streaming' : 'connecting';
        if (!fullscreen_handled) {
          fullscreen_handled = true;
          if (true !== is_fullscreen()) {
            toggle_fullscreen();
          }
        }
        if (next.videoDisplayed > 0 && !overlay_timer_started && overlay_visible && !diagnostics_open) {
          overlay_timer_started = true;
          overlay_timer = setTimeout((): void => {
            if (!diagnostics_open) {
              overlay_visible = false;
            }
          }, 2500);
        }
      } else {
        phase = 'connecting';
      }
    } catch (thrown: unknown) {
      phase = 'error';
      error = format_error('Client session status', thrown);
      clear_timers();
      if (undefined !== client_id) {
        try {
          streaming.clientStop(client_id);
        } catch (stop_error: unknown) {
          console.warn('[ProteWine] streaming client stop failed:', stop_error);
        }
        client_id = undefined;
      }
      release_fullscreen();
    }
  }

  function set_profile(next_id: number): void {
    profile_id = next_id;
    if (undefined !== client_id) {
      try {
        streaming.clientSetQuality(client_id, profile_label());
      } catch (thrown: unknown) {
        error = format_error('Quality', thrown);
      }
    }
  }

  function apply_fsr(): void {
    if (undefined === client_id) {
      return;
    }
    try {
      streaming.clientSetFsr(client_id, fsr_settings());
    } catch (thrown: unknown) {
      error = format_error('FSR', thrown);
    }
  }

  function toggle_fsr(): void {
    fsr_enabled = !fsr_enabled;
    apply_fsr();
  }

  function set_sharpness(value: number): void {
    fsr_sharpness = value;
    apply_fsr();
  }

  function set_fsr_target(mode: string, width: number, height: number): void {
    fsr_target_mode = mode;
    if ('custom' === mode) {
      fsr_custom_width = width;
      fsr_custom_height = height;
    }
    apply_fsr();
  }

  function cycle_gamepad(): void {
    gamepad_index = gamepad_index + 1;
    if (gamepad_index >= gamepads.length) {
      gamepad_index = -1;
    }
    if (undefined !== client_id) {
      try {
        streaming.clientSetGamepad(client_id, gamepad_id());
      } catch (thrown: unknown) {
        error = format_error('Gamepad', thrown);
      }
    }
  }

  function toggle_diagnostics(): void {
    diagnostics_open = !diagnostics_open;
    if (diagnostics_open) {
      overlay_visible = true;
      if (overlay_timer) {
        clearTimeout(overlay_timer);
        overlay_timer = undefined;
      }
    }
    if (undefined !== client_id) {
      try {
        streaming.clientDiagnostics(client_id, diagnostics_open);
      } catch (thrown: unknown) {
        error = format_error('Diagnostics', thrown);
      }
    }
  }

  /**
   * Привязать `<img>` к клиентской сессии. `onlayout` на кастомном элементе
   * `<img>` в GPUI не приходит (layout-события подключены только у обычных
   * элементов), поэтому привязываем по `nativeId` из `{@attach}` при каждом
   * опросе статуса — идемпотентно, один раз на элемент.
   */
  function attach_video(): void {
    if (undefined === client_id || undefined === video_node) {
      return;
    }
    const element_id: number | null = video_node.nativeId;
    if (null === element_id) {
      return;
    }
    // В контракте npm-типов `GpuixRenderer` нет `nativeId()`, но реализация
    // (vendor/gpuix-svelte/src/host/native.ts) его предоставляет.
    const renderer = get_native() as unknown as {
      nativeId?: () => number,
      getWindowSize?: () => {width: number, height: number},
    } | null;
    if (!renderer || typeof renderer.nativeId !== 'function') {
      return;
    }
    try {
      const renderer_id: number = renderer.nativeId();
      if (element_id !== attached_video_id) {
        streaming.clientAttachVideo(client_id, renderer_id, element_id);
        attached_video_id = element_id;
      }
      const window_size: {width: number, height: number} | undefined =
        typeof renderer.getWindowSize === 'function' ? renderer.getWindowSize() : undefined;
      if (window_size) {
        const width: number = Math.round(window_size.width);
        const height: number = Math.round(window_size.height);
        const size_key: string = `${width}x${height}`;
        if (width > 0 && height > 0 && size_key !== attached_screen_size) {
          streaming.clientSetScreenSize(client_id, width, height);
          attached_screen_size = size_key;
        }
      }
    } catch (thrown: unknown) {
      error = format_error('Video attach', thrown);
    }
  }

  function input_key(event: GpuixEvent): void {
    if (event.key === 'escape') {
      event.preventDefault();
      keyboardWatch(KeyboardPressEvent.KEY_DOWN, KeyboardKey.ESC);
    }
  }

  const keyboardWatch = (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): void => {
    if (!client.getPopup().isOpen(PopupNames.STREAM_CLIENT)) {
      return;
    }
    if (KeyboardKey.ESC !== key && KeyboardKey.BACKSPACE !== key) {
      return;
    }
    if ('setup' === phase || 'error' === phase || 'ended' === phase) {
      close_popup();
      return;
    }
    overlay_visible = !overlay_visible;
    if (overlay_visible && overlay_timer) {
      clearTimeout(overlay_timer);
      overlay_timer = undefined;
      overlay_timer_started = true;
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
    api.getGamepads().getProfilesDir().then((dir: string): void => {
      if (!destroyed) {
        gamepad_profiles_dir = dir;
      }
    }).catch((thrown: unknown): void => {
      console.warn('[ProteWine] streaming gamepad profiles dir failed:', thrown);
    });
    try {
      capabilities = streaming.capabilities();
      profiles = streaming.profiles();
    } catch (thrown: unknown) {
      phase = 'error';
      error = format_error('Streaming component check', thrown);
    }
    api.getGamepads().getMapping().then((devices: CoreGamepadDescribeDevice[]): void => {
      if (destroyed) {
        return;
      }
      gamepads = devices.map((device: CoreGamepadDescribeDevice): {id: string, name: string} => ({
        id: device.id,
        name: device.name || device.deviceName || device.id,
      }));
    }).catch((thrown: unknown): void => {
      console.warn('[ProteWine] streaming gamepad list failed:', thrown);
    });
    api.getNativeKeyboard().open().then((): void => {
      native_keyboard_open = true;
    }).catch((thrown: unknown): void => {
      console.warn('[ProteWine] on-screen keyboard failed:', thrown);
    });
  });

  onDestroy(() => {
    destroyed = true;
    unbindEvents();
    client.getGamepad().setSyntheticEnabled(true);
    stop_client();
    if (native_keyboard_open) {
      api.getNativeKeyboard().close().catch((thrown: unknown): void => {
        console.warn('[ProteWine] on-screen keyboard close failed:', thrown);
      });
      native_keyboard_open = false;
    }
  });

  const stage_rows = $derived.by((): Array<{label: string, value: string}> => {
    const d = status?.diagnostics;
    if (!d) {
      return [];
    }
    const us = (value: number): string => `${(value / 1000).toFixed(1)} ms`;
    return [
      {label: 'Decode p50/p95', value: `${us(d.p50.decodeUs)} / ${us(d.p95.decodeUs)}`},
      {label: 'FSR p50/p95', value: `${us(d.p50.fsrUs)} / ${us(d.p95.fsrUs)}`},
      {label: 'Render p50/p95', value: `${us(d.p50.renderUs)} / ${us(d.p95.renderUs)}`},
      {label: 'Transport p50/p95', value: `${us(d.p50.transportUs)} / ${us(d.p95.transportUs)}`},
      {label: 'Input p50/p95', value: `${us(d.p50.inputUs)} / ${us(d.p95.inputUs)}`},
      {label: 'Network RTT/jitter/loss', value: `${d.network.rttMs.toFixed(1)} ms / ${d.network.jitterMs.toFixed(1)} ms / ${d.network.lossPercent.toFixed(1)}%`},
      {label: 'Frames/lost', value: `${d.samples} / ${d.droppedFrames} (queue ${d.network.queueFrames})`},
    ];
  });

  function gamepad_label(): string {
    if (gamepad_index >= 0 && gamepads[gamepad_index]) {
      return gamepads[gamepad_index].name;
    }
    return 'Auto (first available)';
  }
</script>

{#if undefined === client_id && (phase === 'setup' || phase === 'error' || phase === 'ended')}
  <PopupFrame header_left="Streaming Client" header_right="Connection">
    {#snippet children()}
      <div style="display: flex; flex-direction: column; width: 100%; height: 100%; padding: 12px 60px 0 60px; gap: 8px; color: #ffffff; font-family: sans-serif;">
        {#if phase === 'error' && error}
          <div style="width: 100%; padding: 8px 12px; border-radius: 8px; background-color: rgba(255, 90, 90, 0.2); border-width: 1px; border-style: solid; border-color: rgba(255,150,150,0.6);">
            <text style="font-size: 14px; line-height: 20px;">{error}</text>
          </div>
        {:else if phase === 'ended'}
          <div style="width: 100%; padding: 8px 12px; border-radius: 8px; background-color: rgba(255,255,255,0.1); border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.35);">
            <text style="font-size: 14px; line-height: 20px;">Host session ended{error ? `: ${error}` : ''}. You can reconnect with the same code while the Host session is active.</text>
          </div>
        {/if}
        <div style="display: flex; flex-direction: row; gap: 12px; width: 100%;">
          <div style="display: flex; flex-direction: column; gap: 3px; flex-grow: 1; min-width: 0;">
            <text style="font-size: 13px; line-height: 18px; opacity: 0.75;">Host address</text>
            <input
              value={host}
              onchange={(event) => (host = String(event.value ?? ''))}
              onkeydown={input_key}
              onsubmit={() => connect()}
              style="width: 100%; height: 38px; border-radius: 6px; padding-left: 12px; padding-right: 12px; font-size: 17px; line-height: 24px; border-width: 0; color: #000000; background-color: #ffffff;"
            />
          </div>
          <div style="display: flex; flex-direction: column; gap: 3px; width: 120px; flex-shrink: 0;">
            <text style="font-size: 13px; line-height: 18px; opacity: 0.75;">Port</text>
            <input
              value={port}
              onchange={(event) => (port = String(event.value ?? ''))}
              onkeydown={input_key}
              onsubmit={() => connect()}
              style="width: 100%; height: 38px; border-radius: 6px; padding-left: 12px; padding-right: 12px; font-size: 17px; line-height: 24px; border-width: 0; color: #000000; background-color: #ffffff;"
            />
          </div>
          <div style="display: flex; flex-direction: column; gap: 3px; width: 250px; flex-shrink: 0;">
            <text style="font-size: 13px; line-height: 18px; opacity: 0.75;">Invite code</text>
            <input
              value={invite_code}
              onchange={(event) => (invite_code = String(event.value ?? '').toUpperCase())}
              onkeydown={input_key}
              onsubmit={() => connect()}
              style="width: 100%; height: 38px; border-radius: 6px; padding-left: 12px; padding-right: 12px; font-size: 17px; line-height: 24px; border-width: 0; color: #000000; background-color: #ffffff;"
            />
          </div>
          <div style="display: flex; flex-direction: column; gap: 3px; width: 180px; flex-shrink: 0;">
            <text style="font-size: 13px; line-height: 18px; opacity: 0.75;">Player name</text>
            <input
              value={player_name}
              onchange={(event) => (player_name = String(event.value ?? ''))}
              onkeydown={input_key}
              onsubmit={() => connect()}
              style="width: 100%; height: 38px; border-radius: 6px; padding-left: 12px; padding-right: 12px; font-size: 17px; line-height: 24px; border-width: 0; color: #000000; background-color: #ffffff;"
            />
          </div>
        </div>

        <div style="height: 1px; width: 100%; background-color: rgba(255,255,255,0.3);"></div>

        <div style="display: flex; flex-direction: row; align-items: center; gap: 8px;">
          <text style="width: 130px; font-size: 14px; line-height: 20px; opacity: 0.8;">Quality:</text>
          {#each profiles as profile (profile.id)}
            <button
              onclick={() => set_profile(profile.id)}
              style="display: flex; align-items: center; justify-content: center; height: 28px; padding: 0 14px; border-radius: 14px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{profile.id === profile_id ? '0.9' : '0.35'}); background-color: rgba(255,255,255,{profile.id === profile_id ? '0.3' : '0.08'}); color: #ffffff; font-size: 13px; cursor: pointer;"
            >
              <text>{profile.label}</text>
            </button>
          {/each}
        </div>

        <div style="display: flex; flex-direction: row; align-items: center; gap: 8px;">
          <text style="width: 130px; font-size: 14px; line-height: 20px; opacity: 0.8;">Gamepad:</text>
          <button
            onclick={cycle_gamepad}
            style="display: flex; align-items: center; justify-content: center; height: 28px; padding: 0 14px; border-radius: 14px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.6); background-color: rgba(255,255,255,0.12); color: #ffffff; font-size: 13px; cursor: pointer;"
          >
            <text>{gamepad_label()}</text>
          </button>
          <text style="font-size: 12px; line-height: 17px; opacity: 0.55;">Click to cycle to the next one</text>
        </div>

        <div style="display: flex; flex-direction: row; align-items: center; gap: 8px;">
          <text style="width: 130px; font-size: 14px; line-height: 20px; opacity: 0.8;">FSR:</text>
          <button
            onclick={toggle_fsr}
            style="display: flex; align-items: center; justify-content: center; height: 28px; padding: 0 14px; border-radius: 14px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{fsr_enabled ? '0.9' : '0.35'}); background-color: rgba(255,255,255,{fsr_enabled ? '0.3' : '0.08'}); color: #ffffff; font-size: 13px; cursor: pointer;"
          >
            <text>{fsr_enabled ? 'Enabled' : 'Disabled'}</text>
          </button>
          {#if fsr_enabled}
            <text style="font-size: 13px; line-height: 18px; opacity: 0.75;">Sharpness:</text>
            {#each SHARPNESS_CHOICES as choice (choice.label)}
              <button
                onclick={() => set_sharpness(choice.value)}
                style="display: flex; align-items: center; justify-content: center; height: 26px; padding: 0 10px; border-radius: 13px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{Math.abs(choice.value - fsr_sharpness) < 0.01 ? '0.9' : '0.3'}); background-color: rgba(255,255,255,{Math.abs(choice.value - fsr_sharpness) < 0.01 ? '0.28' : '0.06'}); color: #ffffff; font-size: 12px; cursor: pointer;"
              >
                <text>{choice.label}</text>
              </button>
            {/each}
          {/if}
        </div>

        {#if fsr_enabled}
          <div style="display: flex; flex-direction: row; align-items: center; gap: 8px;">
            <text style="width: 130px; font-size: 14px; line-height: 20px; opacity: 0.8;">FSR target:</text>
            {#each FSR_TARGETS as target (target.label)}
              {@const selected: boolean = ('auto' === target.mode && 'auto' === fsr_target_mode) || ('custom' === target.mode && 'custom' === fsr_target_mode && target.width === fsr_custom_width && target.height === fsr_custom_height)}
              <button
                onclick={() => set_fsr_target(target.mode, target.width, target.height)}
                style="display: flex; align-items: center; justify-content: center; height: 26px; padding: 0 10px; border-radius: 13px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{selected ? '0.9' : '0.3'}); background-color: rgba(255,255,255,{selected ? '0.28' : '0.06'}); color: #ffffff; font-size: 12px; cursor: pointer;"
              >
                <text>{target.label}</text>
              </button>
            {/each}
          </div>
        {/if}

        {#if capabilities}
          <text style="font-size: 12px; line-height: 17px; opacity: 0.7;">
            Decoder: {capabilities.decoder} · Opus: {capabilities.opus ? 'yes' : 'no'} · FSR Vulkan: {capabilities.fsrDevice || capabilities.fsrError || 'CPU'} · Host {capabilities.encoder}
          </text>
        {/if}
      </div>
    {/snippet}
    {#snippet footer()}
      <div style="display: flex; flex-direction: row; align-items: center; justify-content: flex-end; width: 100%; padding: 0 30px 0 0; gap: 12px;">
        <button
          onclick={close_popup}
          style="display: flex; align-items: center; justify-content: center; height: 38px; padding: 0 22px; border-radius: 19px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.45); background-color: rgba(255,255,255,0.08); color: #ffffff; font-size: 16px; cursor: pointer;"
        >
          <text>Close</text>
        </button>
        <button
          onclick={connect}
          style="display: flex; align-items: center; justify-content: center; height: 38px; padding: 0 26px; border-radius: 19px; border-width: 1px; border-style: solid; border-color: rgba(140,255,180,0.8); background-color: rgba(70,210,130,0.28); color: #ffffff; font-size: 16px; cursor: pointer;"
        >
          <text>Connect</text>
        </button>
      </div>
    {/snippet}
  </PopupFrame>
{:else}
  <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; background-color: #000000; color: #ffffff; font-family: sans-serif;">
    <img
      alt=""
      objectFit="contain"
      {@attach (node: ShadowNode) => {
        video_node = node;
        attached_video_id = undefined;
        return () => {
          if (video_node === node) {
            video_node = undefined;
            attached_video_id = undefined;
          }
        };
      }}
      style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; background-color: #000000;"
    />

    {#if overlay_visible}
      <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; background-color: rgba(0, 0, 0, 0.62); display: flex; flex-direction: column; padding: 22px 50px; gap: 7px;">
        <div style="display: flex; flex-direction: row; align-items: flex-start; gap: 14px;">
          <div style="display: flex; flex-direction: column; gap: 3px; flex-grow: 1; min-width: 0;">
            <text style="font-size: 22px; line-height: 30px; font-weight: bold;">Streaming Client · {status?.state || phase}</text>
            {#if status}
              <text style="font-size: 13px; line-height: 18px;">
                Host {status.host}:{status.port} · slot {null === status.slot ? '—' : (status.slot as number) + 1} · ping {status.pingMs.toFixed(1)} ms · loss {status.lossPercent.toFixed(1)}% · jitter {status.jitterMs.toFixed(1)} ms · {status.bitrateKbps} kbps · {status.width}x{status.height}@{status.fps.toFixed(0)} fps
              </text>
              <text style="font-size: 13px; line-height: 18px;">
                Profile: {status.profile} ({status.profileRequested}) · decoder: {status.decoder} · FSR: {status.fsrEnabled ? `on (${status.fsrSharpness.toFixed(2)}, ${status.fsrTarget}, output ${status.fsrOutputWidth}x${status.fsrOutputHeight}${status.fsrUpscaled ? ' ↑' : ''})` : 'off'} · {status.fsrDevice || 'CPU fallback'}
              </text>
              <text style="font-size: 13px; line-height: 18px;">
                Audio: {status.audioOk ? (status.audioError || 'OK') : (status.audioError || 'none')} · Gamepad: {status.gamepadName || 'not found'} · input {status.inputChannelOpen ? 'OK' : 'off'} · control {status.controlChannelOpen ? 'OK' : 'off'} · frames: {status.videoDisplayed}
              </text>
            {/if}
            {#if error}
              <text style="font-size: 13px; line-height: 18px; color: #ffb4b4;">{error}</text>
            {/if}
          </div>
          <div style="display: flex; flex-direction: column; align-items: flex-end; gap: 6px; width: 220px; flex-shrink: 0;">
            <button
              onclick={toggle_diagnostics}
              style="display: flex; align-items: center; justify-content: center; width: 100%; height: 30px; border-radius: 15px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.55); background-color: rgba(255,255,255,0.12); color: #ffffff; font-size: 13px; cursor: pointer;"
            >
              <text>{diagnostics_open ? 'Hide diagnostics' : 'Diagnostics'}</text>
            </button>
            <button
              onclick={close_popup}
              style="display: flex; align-items: center; justify-content: center; width: 100%; height: 30px; border-radius: 15px; border-width: 1px; border-style: solid; border-color: rgba(255,140,140,0.75); background-color: rgba(255,90,90,0.2); color: #ffffff; font-size: 13px; cursor: pointer;"
            >
              <text>Disconnect</text>
            </button>
          </div>
        </div>

        {#if 'connecting' === phase}
          <div style="padding: 8px 12px; border-radius: 8px; background-color: rgba(255,255,255,0.08);">
            <text style="font-size: 15px; line-height: 21px;">
              Waiting for Host approval and the first video frame… Send the invite code to the Host and check the port.
            </text>
          </div>
        {/if}

        {#if diagnostics_open && status}
          <div style="display: flex; flex-direction: column; gap: 1px; padding: 6px 10px; border-radius: 8px; background-color: rgba(0,0,0,0.35);">
            {#each stage_rows as row (row.label)}
              <text style="font-size: 12px; line-height: 16px;">{row.label}: {row.value}</text>
            {/each}
            {#if status.diagnosticsExtended && status.diagnostics.extended.length > 0}
              <text style="font-size: 11px; line-height: 15px; opacity: 0.75; margin-top: 2px;">Recent stage marks:</text>
              {#each status.diagnostics.extended.slice(-8) as stamp}
                <text style="font-size: 10px; line-height: 14px; opacity: 0.7;">{stamp.stage} · {stamp.durationUs} µs · frame {stamp.frameId}</text>
              {/each}
            {/if}
          </div>
        {/if}

        {#if status && status.running}
          <div style="height: 1px; width: 100%; background-color: rgba(255,255,255,0.3);"></div>

          <div style="display: flex; flex-direction: row; align-items: center; gap: 8px;">
            <text style="width: 130px; font-size: 13px; line-height: 18px; opacity: 0.8;">Quality:</text>
            {#each profiles as profile (profile.id)}
              <button
                onclick={() => set_profile(profile.id)}
                style="display: flex; align-items: center; justify-content: center; height: 26px; padding: 0 12px; border-radius: 13px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{profile.id === profile_id ? '0.9' : '0.3'}); background-color: rgba(255,255,255,{profile.id === profile_id ? '0.3' : '0.06'}); color: #ffffff; font-size: 12px; cursor: pointer;"
              >
                <text>{profile.label}</text>
              </button>
            {/each}
          </div>

          <div style="display: flex; flex-direction: row; align-items: center; gap: 8px;">
            <text style="width: 130px; font-size: 13px; line-height: 18px; opacity: 0.8;">Gamepad:</text>
            <button
              onclick={cycle_gamepad}
              style="display: flex; align-items: center; justify-content: center; height: 26px; padding: 0 12px; border-radius: 13px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,0.6); background-color: rgba(255,255,255,0.12); color: #ffffff; font-size: 12px; cursor: pointer;"
            >
              <text>{gamepad_label()}</text>
            </button>
          </div>

          <div style="display: flex; flex-direction: row; align-items: center; gap: 8px;">
            <text style="width: 130px; font-size: 13px; line-height: 18px; opacity: 0.8;">FSR:</text>
            <button
              onclick={toggle_fsr}
              style="display: flex; align-items: center; justify-content: center; height: 26px; padding: 0 12px; border-radius: 13px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{fsr_enabled ? '0.9' : '0.3'}); background-color: rgba(255,255,255,{fsr_enabled ? '0.3' : '0.06'}); color: #ffffff; font-size: 12px; cursor: pointer;"
            >
              <text>{fsr_enabled ? 'Enabled' : 'Disabled'}</text>
            </button>
            {#if fsr_enabled}
              <text style="font-size: 12px; line-height: 17px; opacity: 0.75;">Sharpness:</text>
              {#each SHARPNESS_CHOICES as choice (choice.label)}
                <button
                  onclick={() => set_sharpness(choice.value)}
                  style="display: flex; align-items: center; justify-content: center; height: 24px; padding: 0 9px; border-radius: 12px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{Math.abs(choice.value - fsr_sharpness) < 0.01 ? '0.9' : '0.3'}); background-color: rgba(255,255,255,{Math.abs(choice.value - fsr_sharpness) < 0.01 ? '0.28' : '0.05'}); color: #ffffff; font-size: 11px; cursor: pointer;"
                >
                  <text>{choice.label}</text>
                </button>
              {/each}
            {/if}
          </div>

          {#if fsr_enabled}
            <div style="display: flex; flex-direction: row; align-items: center; gap: 8px;">
              <text style="width: 130px; font-size: 13px; line-height: 18px; opacity: 0.8;">FSR target:</text>
              {#each FSR_TARGETS as target (target.label)}
                {@const selected: boolean = ('auto' === target.mode && 'auto' === fsr_target_mode) || ('custom' === target.mode && 'custom' === fsr_target_mode && target.width === fsr_custom_width && target.height === fsr_custom_height)}
                <button
                  onclick={() => set_fsr_target(target.mode, target.width, target.height)}
                  style="display: flex; align-items: center; justify-content: center; height: 24px; padding: 0 9px; border-radius: 12px; border-width: 1px; border-style: solid; border-color: rgba(255,255,255,{selected ? '0.9' : '0.3'}); background-color: rgba(255,255,255,{selected ? '0.28' : '0.05'}); color: #ffffff; font-size: 11px; cursor: pointer;"
                >
                  <text>{target.label}</text>
                </button>
              {/each}
            </div>
          {/if}
        {/if}

        <div style="flex-grow: 1;"></div>
        <text style="font-size: 11px; line-height: 15px; opacity: 0.55;">Esc — hide/show panel · settings apply live without queuing frames</text>
      </div>
    {/if}
  </div>
{/if}
