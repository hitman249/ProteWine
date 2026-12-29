<script lang="ts">
  import {onDestroy, onMount, tick} from 'svelte';
  import PopupFrame from './PopupFrame.svelte';
  import List from '../list/List.svelte';
  import Loader from '../Loader.svelte';
  import {StickerType} from '../stickers/index.ts';
  import {KeyboardKey, KeyboardPressEvent} from '../../modules/keyboard.ts';
  import {client} from '../../modules/runtime.ts';
  import Menu from '../../modules/menu.ts';
  import {PopupNames} from '../../modules/popup.ts';
  import type {
    CoreGamepadAction,
    CoreGamepadBinding,
    CoreGamepadDescribeDevice,
  } from '../../../types/core';

  type ListHandle = {
    changeIndex(index: number, animated?: boolean): void,
    getIndex(): number,
    getItem(): unknown,
    keyDown(): void,
    keyUp(): void,
    keyPageUp(): void,
    keyPageDown(): void,
  };

  type MappingItem = {
    kind: 'switch' | 'apply-all' | 'action' | 'reset',
    title: string,
    description: string,
    icon: string,
    action?: CoreGamepadAction,
  };

  const ACTION_TITLES: Record<CoreGamepadAction, string> = {
    up: 'Up',
    down: 'Down',
    left: 'Left',
    right: 'Right',
    leftShoulder: 'L1 (Left shoulder)',
    leftTrigger: 'L2 (Left trigger)',
    leftStick: 'L3 (Left stick click)',
    rightShoulder: 'R1 (Right shoulder)',
    rightTrigger: 'R2 (Right trigger)',
    rightStick: 'R3 (Right stick click)',
    accept: 'A (Confirm)',
    back: 'B (Back)',
    x: 'X',
    y: 'Y',
    leftStickX: 'Left Stick X (tilt)',
    leftStickY: 'Left Stick Y (tilt)',
    rightStickX: 'Right Stick X (tilt)',
    rightStickY: 'Right Stick Y (tilt)',
    start: 'Start',
    select: 'Select',
    guide: 'Guide',
  };

  const api = client.getApi();

  let viewport_width: number = $state(0);
  let viewport_height: number = $state(0);
  let list: ListHandle | undefined = $state();
  let devices: CoreGamepadDescribeDevice[] = $state([]);
  let device_index: number = $state(0);
  let data: MappingItem[] = $state([]);
  let loading: boolean = $state(true);
  let capturing: boolean = $state(false);
  let apply_all: boolean = $state(false);
  let status: string | undefined = $state();

  let destroyed: boolean = false;
  let request_generation: number = 0;
  let selected_index: number = 0;

  function on_resize(width: number, height: number): void {
    viewport_width = width;
    viewport_height = height;
  }

  /**
   * Несколько физических геймпадов одной модели имеют один ключ `vid:pid` и
   * общую раскладку (SDL различает устройства по GUID модели), поэтому в
   * списке перенастройки оставляем один пункт на ключ.
   */
  function normalize_devices(report: CoreGamepadDescribeDevice[]): CoreGamepadDescribeDevice[] {
    const seen: Set<string> = new Set();
    const result: CoreGamepadDescribeDevice[] = [];

    for (const device of report) {
      if (seen.has(device.key)) {
        continue;
      }
      seen.add(device.key);
      result.push(device);
    }

    return result;
  }

  function current_device(): CoreGamepadDescribeDevice | undefined {
    if (0 === devices.length) {
      return undefined;
    }

    return devices[Math.min(device_index, devices.length - 1)];
  }

  function header_right(): string {
    const device: CoreGamepadDescribeDevice | undefined = current_device();
    if (!device) {
      return '';
    }

    return devices.length > 1
      ? `${device_index + 1}/${devices.length} ${device.name}`
      : device.name;
  }

  function build_items(): MappingItem[] {
    const device: CoreGamepadDescribeDevice | undefined = current_device();

    if (!device) {
      return [];
    }

    const items: MappingItem[] = [];

    if (devices.length > 1) {
      const overridden: number = device.actions.filter(
        (item): boolean => item.overridden,
      ).length;
      const status: string = overridden > 0 ? ` (${overridden} remapped)` : ' (RetroArch defaults)';

      items.push({
        kind: 'switch',
        title: `Gamepad ${device_index + 1}/${devices.length}: ${device.name}${status}`,
        description: 'Press Enter to switch the active gamepad',
        icon: 'gamepad',
      });
      items.push({
        kind: 'apply-all',
        title: `Apply to all gamepads: ${apply_all ? 'Enable' : 'Disable'}`,
        description: 'Capture a button or axis once and assign it to every connected gamepad',
        icon: apply_all ? 'gamepad' : 'settings',
      });
    }

    for (const item of device.actions) {
      items.push({
        kind: 'action',
        action: item.action,
        title: ACTION_TITLES[item.action] || item.action,
        description: item.label + (item.overridden ? ` (default: ${item.defaultLabel})` : ''),
        icon: item.overridden ? 'gamepad' : 'settings',
      });
    }

    items.push({
      kind: 'reset',
      title: 'Reset to defaults',
      description: 'Restore the default RetroArch mapping for this gamepad',
      icon: 'reset',
    });

    return items;
  }

  async function load(): Promise<void> {
    const generation: number = ++request_generation;
    loading = true;

    try {
      const report: CoreGamepadDescribeDevice[] = await api.getGamepads().getMapping();

      if (destroyed || generation !== request_generation) {
        return;
      }

      devices = normalize_devices(report || []);

      if (device_index >= devices.length) {
        device_index = 0;
      }

      data = build_items();
      loading = false;

      await tick();

      if (destroyed || generation !== request_generation) {
        return;
      }

      const index: number = Math.min(selected_index, Math.max(0, data.length - 1));
      list?.changeIndex(index);
    } catch (error: unknown) {
      if (destroyed || generation !== request_generation) {
        return;
      }

      console.error('[ProteWine] gamepad mapping load failed:', error);
      devices = [];
      data = [];
      loading = false;
      status = `Load failed: ${String(error)}`;
    }
  }

  async function refresh_devices(report: CoreGamepadDescribeDevice[], keep_index: number): Promise<void> {
    const generation: number = ++request_generation;
    const current_key: string | undefined = current_device()?.key;
    devices = normalize_devices(report || []);

    const matched: number = undefined === current_key
      ? -1
      : devices.findIndex((device: CoreGamepadDescribeDevice): boolean => device.key === current_key);

    if (matched >= 0) {
      device_index = matched;
    } else if (device_index >= devices.length) {
      device_index = 0;
    }

    selected_index = keep_index;
    data = build_items();
    loading = false;

    await tick();

    if (destroyed || generation !== request_generation) {
      return;
    }

    const index: number = Math.min(keep_index, Math.max(0, data.length - 1));
    list?.changeIndex(index);
  }

  async function save_binding(
    key: string,
    action: CoreGamepadAction,
    binding: CoreGamepadBinding,
    keep_index: number,
  ): Promise<void> {
    status = 'Saving...';

    try {
      const report: CoreGamepadDescribeDevice[] = await api.getGamepads().setBinding(key, action, binding);

      if (destroyed) {
        return;
      }

      await refresh_devices(report, keep_index);

      if (!destroyed) {
        status = 'Button mapping saved';
      }
    } catch (error: unknown) {
      if (destroyed) {
        return;
      }

      console.error('[ProteWine] gamepad mapping save failed:', error);
      status = `Save failed: ${String(error)}`;
    }
  }

  async function save_binding_all(
    action: CoreGamepadAction,
    binding: CoreGamepadBinding,
    keep_index: number,
  ): Promise<void> {
    status = 'Saving...';

    try {
      const report: CoreGamepadDescribeDevice[] = await api.getGamepads().setBindingAll(action, binding);

      if (destroyed) {
        return;
      }

      await refresh_devices(report, keep_index);

      if (!destroyed) {
        status = 'Button mapping saved for all connected gamepads';
      }
    } catch (error: unknown) {
      if (destroyed) {
        return;
      }

      console.error('[ProteWine] gamepad mapping save-all failed:', error);
      status = `Save failed: ${String(error)}`;
    }
  }

  function start_capture(item: MappingItem): void {
    const device: CoreGamepadDescribeDevice | undefined = current_device();
    const action: CoreGamepadAction | undefined = item.action;

    if (!device || !action || capturing) {
      return;
    }

    const key: string = device.key;
    const keep_index: number = list?.getIndex() ?? selected_index;

    capturing = true;
    status = `Press a button or move an axis for "${item.title}"${apply_all ? ' (applies to all gamepads)' : ''} (Esc cancels)`;

    // Захват ограничен выбранным геймпадом: нажатие на другом подключённом
    // устройстве не переназначит чужую раскладку.
    client.getGamepad().beginCapture(action, (binding?: CoreGamepadBinding): void => {
      capturing = false;

      if (destroyed) {
        return;
      }

      if (!binding) {
        status = 'Capture canceled';
        return;
      }

      if (apply_all) {
        void save_binding_all(action, binding, keep_index);
      } else {
        void save_binding(key, action, binding, keep_index);
      }
    }, key);
  }

  async function reset_device(): Promise<void> {
    const device: CoreGamepadDescribeDevice | undefined = current_device();

    if (!device) {
      return;
    }

    status = 'Resetting...';

    try {
      const report: CoreGamepadDescribeDevice[] = await api.getGamepads().resetMapping(device.key);

      if (destroyed) {
        return;
      }

      await refresh_devices(report, list?.getIndex() ?? selected_index);

      if (!destroyed) {
        status = 'Defaults restored';
      }
    } catch (error: unknown) {
      if (destroyed) {
        return;
      }

      console.error('[ProteWine] gamepad mapping reset failed:', error);
      status = `Reset failed: ${String(error)}`;
    }
  }

  async function switch_device(): Promise<void> {
    if (devices.length < 2) {
      return;
    }

    device_index = (device_index + 1) % devices.length;
    await refresh_devices(devices.slice(), 0);
  }

  const keyboardWatch = async (event: KeyboardPressEvent.KEY_DOWN, key: KeyboardKey): Promise<void> => {
    if (!client.getPopup().isOpen(PopupNames.GAMEPAD_MAPPING)) {
      return;
    }

    if (capturing) {
      if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
        client.getGamepad().cancelCapture(true);
      }
      return;
    }

    if ((KeyboardKey.PAGE_UP === key || KeyboardKey.PAGE_DOWN === key) && list) {
      if (KeyboardKey.PAGE_UP === key) {
        list.keyPageUp();
      } else {
        list.keyPageDown();
      }
      return;
    }

    if (KeyboardKey.DOWN === key && list) {
      list.keyDown();
      return;
    }

    if (KeyboardKey.UP === key && list) {
      list.keyUp();
      return;
    }

    if (KeyboardKey.ENTER === key && list) {
      const item: MappingItem | undefined = list.getItem() as MappingItem | undefined;

      if (!item) {
        return;
      }

      if ('action' === item.kind) {
        start_capture(item);
      } else if ('reset' === item.kind) {
        await reset_device();
      } else if ('switch' === item.kind) {
        await switch_device();
      } else if ('apply-all' === item.kind) {
        apply_all = !apply_all;
        const keep_index: number = list?.getIndex() ?? selected_index;

        data = build_items();
        await tick();

        if (!destroyed) {
          const index: number = Math.min(keep_index, Math.max(0, data.length - 1));
          selected_index = index;
          list?.changeIndex(index);
        }
      }
      return;
    }

    if (KeyboardKey.ESC === key || KeyboardKey.BACKSPACE === key || KeyboardKey.LEFT === key) {
      unbindEvents();
      client.getPopup().back();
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
    void load();
  });

  onDestroy(() => {
    destroyed = true;
    unbindEvents();
    client.getGamepad().cancelCapture(false);
  });
</script>

<PopupFrame header_left="Gamepad buttons" header_right={header_right()} onresize={on_resize} content_style="justify-content: center;">
  {#snippet children()}
    {#if !loading && data.length > 0}
      <div style="position: absolute; top: 0; left: {Math.max(0, (viewport_width - 1000) / 2)}px; width: 1000px; height: 100%;">
        <List
          bind:this={list}
          items={data}
          headersDummy={Math.max(0, Math.trunc((viewport_height - Menu.ITEM_HEIGHT) / (Menu.ITEM_HEIGHT - 20) / 2) - 1)}
          paddingIndent={-30}
          itemSize={Menu.ITEM_HEIGHT - 20}
          itemSpace={40}
          itemCenter={true}
          horizontal={false}
          extendItemClass="vertical-item"
          type={StickerType.ITEM}
          dimInactive={capturing}
          hideFooterInactive={capturing}
          hideValue={capturing}
          style="opacity: 1;"
        />
      </div>
    {/if}

    {#if !loading && 0 === data.length}
      <div style="position: absolute; top: 0; left: 0; width: 100%; height: 100%; display: flex; justify-content: center; align-items: center; text-align: center; font-size: 20px; line-height: 30px;">
        Connect a gamepad and reopen this menu to remap its buttons
      </div>
    {/if}
  {/snippet}

  {#snippet footer()}
    {#if loading}
      <Loader style="margin-top: 10px;" />
    {:else if status}
      <text style="font-size: 18px; line-height: 27px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">{status}</text>
    {:else}
      <text style="font-size: 18px; line-height: 27px;">Enter: remap · Esc: close</text>
    {/if}
  {/snippet}
</PopupFrame>
