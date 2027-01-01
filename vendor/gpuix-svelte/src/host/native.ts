/**
 * JS-адаптер GpuixRenderer поверх плоских функций `core.gpui.*`.
 *
 * Rust-класс в QuickJS не создаётся: адаптер хранит id рендерера и вызывает
 * типизированные функции хоста. Колбэк событий вызывается на JS-потоке
 * внутри `tick()`; UI-поток JS не вызывает никогда.
 */

/** Данные, которые Rust отправляет на каждое событие. */
export interface EventPayload {
	elementId: number;
	eventType: string;
	x?: number;
	y?: number;
	button?: number;
	clickCount?: number;
	isRightClick?: boolean;
	pressedButton?: number;
	key?: string;
	keyChar?: string;
	isHeld?: boolean;
	keystrokeId?: number;
	deltaX?: number;
	deltaY?: number;
	precise?: boolean;
	touchPhase?: string;
	hovered?: boolean;
	value?: string;
	oldLine?: string;
	newLine?: string;
	startIndex?: number;
	endIndex?: number;
	width?: number;
	height?: number;
	scrollX?: number;
	scrollY?: number;
	matchCount?: number;
	motionGeneration?: number;
	paths?: string[];
	detail?: unknown;
	modifiers?: { shift: boolean; ctrl: boolean; alt: boolean; cmd: boolean };
	/** Состояние окна в событии `windowState`. */
	windowActive?: boolean;
	windowMinimized?: boolean;
}

export interface WindowSize {
	width: number;
	height: number;
}

export interface EdgeInsets {
	top: number;
	right: number;
	bottom: number;
	left: number;
}

export interface WindowInsets {
	safeArea: EdgeInsets;
	ime: EdgeInsets;
	effective: EdgeInsets;
}

export interface WindowOptions {
	title?: string;
	width?: number;
	height?: number;
	minWidth?: number;
	minHeight?: number;
	resizable?: boolean;
	fullscreen?: boolean;
	titlebarTransparent?: boolean;
	focus?: boolean;
	show?: boolean;
	appId?: string;
	/** Активный фоновый шейдер на старте; `undefined` — случайный выбор. */
	background?: string;
	/**
	 * PNG-иконка окна в base64. Путь к файлу в собранном бинаре не существует:
	 * байты встроены в рантайм и приходят из `core.assets.icon()`.
	 */
	icon?: string;
	/** Скрыть курсор, если мышь не двигается в окне, через столько мс; 0 — не скрывать. */
	cursorAutoHideMs?: number;
}

export interface PathPromptOptions {
	files?: boolean;
	directories?: boolean;
	multiple?: boolean;
	prompt?: string;
}

export interface ElementBounds {
	x: number;
	y: number;
	width: number;
	height: number;
}

export interface HighlightMatch {
	elementId: number;
	index: number;
	text: string;
	start: number;
	end: number;
}

export interface DebugFrameOverlayStats {
	currentMs: number | null;
	p90Ms: number | null;
	p99Ms: number | null;
	maxMs: number | null;
	frames: number;
	samples: number;
}

interface CoreGpuiApi {
	create(callback: (payloadJson: string) => void): number;
	init(id: number, optionsJson: string): void;
	applyBatch(id: number, json: string): string;
	tick(id: number): boolean;
	isInitialized(id: number): boolean;
	requiresTick(id: number): boolean;
	setFrameWakeCallback(id: number, callback: (() => void) | null): boolean;
	/** Попросить кадр без изменения дерева: старт анимации (`requestAnimationFrame`). */
	requestFrame(id: number): void;
	getWindowSize(id: number): string;
	getWindowInsets(id: number): string;
	setWindowTitle(id: number, title: string): void;
	setBackgroundShader(id: number, name: string): void;
	getBackgroundShader(id: number): string;
	activateWindow(id: number): void;
	minimizeWindow(id: number): void;
	zoomWindow(id: number): void;
	toggleFullscreen(id: number): void;
	exitFullscreenToWindowed(id: number): void;
	isFullscreen(id: number): boolean;
	blur(id: number): void;
	closeWindow(id: number): void;
	focusElement(id: number, elementId: number): void;
	focusNext(id: number): void;
	focusPrevious(id: number): void;
	getFocusedElementId(id: number): string;
	setWindowKeyEvents(id: number, keyDown: boolean, keyUp: boolean, eventId: number): void;
	setWindowSelectionChange(id: number, enabled: boolean, eventId: number): void;
	getSelectedText(id: number): string;
	clearSelection(id: number): void;
	writeToClipboard(id: number, text: string): void;
	registerFont(id: number, bytesBase64: string): void;
}

interface CoreApi {
	gpui: CoreGpuiApi;
	quit(code: number): void;
	os: {
		getPid(): number;
		getOSFamily(): 'linux' | 'unknown';
		getArch(): 'amd64' | 'arm64';
	};
}

/** `core` регистрирует Rust-рантайм; в сборке это глобальный объект. */
const runtime_core = (globalThis as unknown as { core: CoreApi }).core;

/** Uint8Array → base64 без Node Buffer. */
function bytes_to_base64(bytes: Uint8Array): string {
	let binary = '';
	const chunk = 0x8000;
	for (let offset = 0; offset < bytes.length; offset += chunk) {
		binary += String.fromCharCode(...bytes.subarray(offset, offset + chunk));
	}
	return btoa(binary);
}

/** Подмножество host-API, которое нужно ProteWine и самому gpuix-svelte. */
export class GpuixRenderer {
	private readonly id: number;

	constructor(eventCallback?: ((err: Error | null, event: EventPayload) => void) | null) {
		this.id = runtime_core.gpui.create((payloadJson: string): void => {
			if (!eventCallback) return;
			try {
				eventCallback(null, JSON.parse(payloadJson) as EventPayload);
			} catch (error) {
				eventCallback(error as Error, undefined as unknown as EventPayload);
			}
		});
	}

	init(options?: WindowOptions | null): void {
		runtime_core.gpui.init(this.id, JSON.stringify(options ?? {}));
	}

	/** Идентификатор рендерера для нативных привязок (например, видео `<img>`). */
	nativeId(): number {
		return this.id;
	}

	applyBatch(json: string): number[] {
		return JSON.parse(runtime_core.gpui.applyBatch(this.id, json)) as number[];
	}

	tick(): boolean {
		return runtime_core.gpui.tick(this.id);
	}

	isInitialized(): boolean {
		return runtime_core.gpui.isInitialized(this.id);
	}

	requiresTick(): boolean {
		return runtime_core.gpui.requiresTick(this.id);
	}

	setFrameWakeCallback(callback?: (() => void) | null): boolean {
		return runtime_core.gpui.setFrameWakeCallback(this.id, callback ?? null);
	}

	/** Попросить кадр, не меняя дерево: старт анимации, которая ещё не изменила ни одного стиля. */
	requestFrame(): void {
		runtime_core.gpui.requestFrame(this.id);
	}

	getWindowSize(): WindowSize {
		return JSON.parse(runtime_core.gpui.getWindowSize(this.id)) as WindowSize;
	}

	getWindowInsets(): WindowInsets {
		return JSON.parse(runtime_core.gpui.getWindowInsets(this.id)) as WindowInsets;
	}

	setWindowTitle(title: string): void {
		runtime_core.gpui.setWindowTitle(this.id, title);
	}

	setBackgroundShader(name: string): void {
		runtime_core.gpui.setBackgroundShader(this.id, name);
	}

	getBackgroundShader(): string {
		return runtime_core.gpui.getBackgroundShader(this.id);
	}

	activateWindow(): void {
		runtime_core.gpui.activateWindow(this.id);
	}

	minimizeWindow(): void {
		runtime_core.gpui.minimizeWindow(this.id);
	}

	zoomWindow(): void {
		runtime_core.gpui.zoomWindow(this.id);
	}

	toggleFullscreen(): void {
		runtime_core.gpui.toggleFullscreen(this.id);
	}

	/** Выйти из fullscreen/maximize в обычный оконный режим (Esc). */
	exitFullscreenToWindowed(): void {
		runtime_core.gpui.exitFullscreenToWindowed(this.id);
	}

	isFullscreen(): boolean {
		return runtime_core.gpui.isFullscreen(this.id);
	}

	blur(): void {
		runtime_core.gpui.blur(this.id);
	}

	closeWindow(): void {
		runtime_core.gpui.closeWindow(this.id);
	}

	focusElement(elementId: number): void {
		runtime_core.gpui.focusElement(this.id, elementId);
	}

	focusNext(): void {
		runtime_core.gpui.focusNext(this.id);
	}

	focusPrevious(): void {
		runtime_core.gpui.focusPrevious(this.id);
	}

	getFocusedElementId(): number | null {
		return JSON.parse(runtime_core.gpui.getFocusedElementId(this.id)) as number | null;
	}

	setWindowKeyEvents(keyDown: boolean, keyUp: boolean, eventId: number): void {
		runtime_core.gpui.setWindowKeyEvents(this.id, keyDown, keyUp, eventId);
	}

	setWindowSelectionChange(enabled: boolean, eventId: number): void {
		runtime_core.gpui.setWindowSelectionChange(this.id, enabled, eventId);
	}

	getSelectedText(): string | null {
		return JSON.parse(runtime_core.gpui.getSelectedText(this.id)) as string | null;
	}

	clearSelection(): void {
		runtime_core.gpui.clearSelection(this.id);
	}

	writeToClipboard(text: string): void {
		runtime_core.gpui.writeToClipboard(this.id, text);
	}

	registerFont(bytes: Uint8Array): void {
		runtime_core.gpui.registerFont(this.id, bytes_to_base64(bytes));
	}
}

export function quit(code: number): void {
	runtime_core.quit(code);
}
