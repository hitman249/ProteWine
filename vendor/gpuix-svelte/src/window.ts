/**
 * Функции окна, которые вызывает приложение и сам рендерер.
 *
 * Все они необязательны на уровне типа: на Linux окно живёт в UI-потоке и
 * отвечает синхронно, но вызов может прийти уже после закрытия окна.
 */

import { get_native, node_of, with_native_id } from './renderer.ts';
import { set_titlebar_title } from './titlebar.ts';
import { observeSelectedText } from './host/host-runtime.ts';
import type { ShadowNode, Native, WindowNative } from './types.ts';
import { createSubscriber } from 'svelte/reactivity';

const win = (): WindowNative | null => get_native() as WindowNative | null;

/** Вызов может прийти в момент закрытия окна; это не ошибка приложения. */
function answered<T>(call: () => T): T | null {
	try {
		return call();
	} catch (error) {
		if (/^renderer is not initialized|GPUI UI thread/.test((error as Error).message)) return null;
		throw error;
	}
}

/** Чтение, которое ждёт UI-поток: null, когда окна уже нет. */
export function read_native<T>(read: (native: Native) => T): T | null {
	const native = get_native();
	if (!native) return null;
	return answered(() => read(native));
}

export function set_window_title(title: string): void {
	win()?.setWindowTitle?.(title);
	set_titlebar_title(title);
}

/** Переключить активный фоновый шейдер окна (`breathe`, `5-100`, `random`, ...). */
export function set_background(name: string): void {
	win()?.setBackgroundShader?.(name);
}

/** Стабильное имя активного фонового шейдера. */
export function get_background(): string | null {
	return read_native((native: Native) => (native as WindowNative).getBackgroundShader?.() ?? null);
}

export const activate_window = (): void => win()?.activateWindow?.();
export const minimize_window = (): void => win()?.minimizeWindow?.();
export const zoom_window = (): void => win()?.zoomWindow?.();
export const toggle_fullscreen = (): void => win()?.toggleFullscreen?.();
/** Esc из fullscreen: снять fullscreen и maximize, вернуть окно в оконный режим. */
export const exit_fullscreen_to_windowed = (): void => win()?.exitFullscreenToWindowed?.();
/** Текущее состояние fullscreen; null, когда окна уже нет. */
export const is_fullscreen = (): boolean | null =>
	read_native((native: Native) => (native as WindowNative).isFullscreen?.() ?? false);
export const blur = (): void => win()?.blur?.();

export function focus_element(node: { nativeId?: number | null } | null | undefined): void {
	with_native_id(node, (id: number) => win()?.focusElement?.(id));
}

export const focused_element = (): ShadowNode | null =>
	node_of(read_native((native: Native) => (native as WindowNative).getFocusedElementId?.()));

export const focus_next = (): void => win()?.focusNext?.();
export const focus_previous = (): void => win()?.focusPrevious?.();

const selection_host = {
	getSelectedText: (): string | null =>
		read_native((native: Native) => (native as WindowNative).getSelectedText?.() ?? null)
};

let selection: string | null = null;
let selection_live = false;

const selection_read = createSubscriber((update) => {
	const stop = observeSelectedText(selection_host, () => {}, (text: string | null) => {
		selection = text;
		if (selection_live) update();
	});
	selection_live = true;
	return () => {
		stop();
		selection_live = false;
	};
});

/** Выделенный текст окна в порядке документа или null. */
export function selected_text(): string | null {
	selection_read();
	return selection_live ? selection : selection_host.getSelectedText();
}

export const clear_selection = (): void => win()?.clearSelection?.();

/**
 * Записать текст в системный буфер обмена. `false`, если окно уже закрыто
 * или нативный рендерер не поддерживает запись в буфер.
 */
export function write_to_clipboard(text: string): boolean {
	const native = win();
	if (!native?.writeToClipboard) return false;
	try {
		native.writeToClipboard(text);
		return true;
	} catch (error) {
		console.error('[gpuix-svelte] write_to_clipboard failed:', error);
		return false;
	}
}
