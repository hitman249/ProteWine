/**
 * The shapes shared between the renderer, its helpers and the test harness, and
 * what consumers import from `gpuix-svelte` to type an `{@attach}` or an event.
 */

import type { EventPayload, GpuixRenderer, WindowOptions } from './host/native.ts';
import type { LinearGradientBackground } from './host/host.ts';
import type { Component } from 'svelte';

/** Any component at all: a `Component<{ a: 1 }>` is not a `Component<{}>`, so a mixed set has no other common type. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type AnyComponent = Component<any, any, any>;

export type NodeKind = 'fragment' | 'element' | 'text' | 'comment';

/** Raw attribute values as Svelte set them; `style`/`hover`/`active` are CSS text. */
export type ShadowAttrs = Record<string, unknown>;

export type EventHandler = (this: ShadowNode, event: GpuixEvent) => void;

/** A node of the JS shadow tree the renderer projects onto GPUI. */
export interface ShadowNode {
	kind: NodeKind;
	/** The tag for elements, `''` otherwise. */
	name: string;
	/** Text or comment content. */
	data: string;
	attrs: ShadowAttrs;
	/** GPUI-spelled event → handlers; survives a native destroy so a re-materialise can re-emit. */
	listeners: Map<string, EventHandler[]>;
	/** Allocated lazily, when the node first becomes reachable from the root. */
	nativeId: number | null;
	/** The inner native node holding a text node's string, when `nativeId` is the `text` around it. */
	textId: number | null;
	/** Its style read a `var()`, so a change to the variables has to restyle it. */
	uses_vars: boolean;
	/** One of its rules sits under an `@media` query, so a window resize has to restyle it. */
	uses_media: boolean;
	/** Its resolved `color`, so a restyle that leaves it alone need not visit the `<svg>`s inheriting it. */
	own_color: GpuiStyle[string];
	/** Reachable from the designated GPUI root. */
	live: boolean;
	/** Currently appended to its native parent. */
	attached: boolean;
	parent: ShadowNode | null;
	first: ShadowNode | null;
	last: ShadowNode | null;
	prev: ShadowNode | null;
	next: ShadowNode | null;
}

export type StyleValue = number | string | boolean;

/** GPUI models paint as structs, which a CSS declaration can still describe: the parser builds them. */
export type PaintStruct = LinearGradientBackground;

/** What `setStyle` ships: camelCase keys, bare-number lengths, `hover`/`active`/`focusVisible` nested. */
export interface GpuiStyle {
	[key: string]: StyleValue | GpuiStyle | PaintStruct | undefined;
	hover?: GpuiStyle;
	active?: GpuiStyle;
	focusVisible?: GpuiStyle;
}

export type Pseudo = 'hover' | 'active' | 'focusVisible' | null;

/**
 * One `<style>` rule's declarations. A block that reads a `var()` ships as CSS text
 * and is re-parsed whenever the variables change; the rest is parsed at compile time.
 */
export type StyleRule = { pseudo: Pseudo } & (
	| { style: GpuiStyle; css?: undefined }
	| { css: string; style?: undefined; generation?: number; resolved?: GpuiStyle }
);

/**
 * A `StyleRule` with the selector `compile.ts` accepted: classes and at most one tag. `media` holds the
 * `@media` preludes the rule sits under, outermost first, every one of which has to hold for it to apply.
 */
export type ClassRule = StyleRule & { classes: string[]; tag: string | null; media?: string[] };

/**
 * One `:root` rule's custom properties, named without the `--`. `important` holds the ones declared
 * `!important`, which outrank `set_css_vars()` as they outrank an inline style in a browser; `media` is a `ClassRule`'s.
 */
export interface RootRule {
	vars: Record<string, string>;
	important?: Record<string, string>;
	media?: string[];
}

/** What `media_query()` returns: `current` is reactive wherever a template or effect reads it. */
export interface MediaQueryState {
	readonly current: boolean;
}

/** One entry of the batch `applyBatch` receives. */
export type Mutation =
	| ['createElement', number, string]
	| ['destroyElement', number]
	| ['appendChild', number, number]
	| ['insertBefore', number, number, number]
	| ['setStyle', number, GpuiStyle]
	| ['setText', number, string]
	| ['setEventListener', number, string, boolean]
	| ['setRoot', number]
	| ['setKeyboardFocusDim', boolean]
	| ['setCustomProp', number, string, unknown];

/** What a handler receives: the native payload plus the DOM-shaped fields Svelte and app code read. */
export interface GpuixEvent extends EventPayload {
	type: string;
	target: ShadowNode;
	currentTarget: ShadowNode;
	/** A text field has focus and is getting the same key. */
	editing: boolean;
	defaultPrevented: boolean;
	cancelBubble: boolean;
	preventDefault(): void;
	stopPropagation(): void;
	stopImmediatePropagation(): void;
	composedPath(): never[];
}

export type WindowKeyType = 'keydown' | 'keyup';

/** One open overlay on the window's stack: a popover, a menu, a tooltip or a modal. */
export interface DismissLayer {
	/** Escape reached the window, no key handler called `preventDefault()`, and this is the top layer. */
	onEscape: () => void;
	/** From `dismiss_scope()`, so a layer opened in the same commit as one mounted inside it goes under that one. */
	scope?: DismissScope;
}

/** Where an overlay sits among the ones mounted inside it; opaque. */
export interface DismissScope {
	readonly parent: DismissScope | null;
}

/** The least the renderer needs from a native: `test/lifecycle.ts` hands in a stub this small. */
export interface NativeSink {
	applyBatch(json: string): number[];
	setWindowKeyEvents?(keyDown: boolean, keyUp: boolean, eventId: number): void;
	setWindowSelectionChange?(enabled: boolean, eventId: number): void;
}

export type Native = GpuixRenderer;

/** Вызовы окна; необязательные, потому что окно может уже закрыться. */
export type WindowNative = Partial<
	Pick<
		GpuixRenderer,
		| 'setWindowTitle'
		| 'setBackgroundShader'
		| 'getBackgroundShader'
		| 'activateWindow'
		| 'blur'
		| 'focusElement'
		| 'minimizeWindow'
		| 'zoomWindow'
		| 'toggleFullscreen'
		| 'exitFullscreenToWindowed'
		| 'isFullscreen'
		| 'closeWindow'
		| 'getFocusedElementId'
		| 'focusNext'
		| 'focusPrevious'
		| 'getSelectedText'
		| 'clearSelection'
		| 'writeToClipboard'
		| 'registerFont'
		| 'getWindowSize'
		| 'getWindowInsets'
		| 'requestFrame'
	>
>;

/**
 * What `gpuix-svelte/build` packages the executable with: the `.app` bundle on macOS, the
 * version info on Windows. At runtime `name` is the window title's fallback and the name in macOS's
 * Hide and Quit menu items, and `identifier` the app id Linux desktops see; nothing else is read.
 */
export interface AppOptions {
	/** Имя приложения: фолбэк заголовка окна. */
	name?: string;
	/** Reverse-DNS идентификатор: appId окна, если не задан явно. */
	identifier?: string;
	/** Версия приложения для метаданных сборки. */
	version?: string;
	/** PNG-иконка; путь относительно entry-файла. */
	icon?: string | URL;
	description?: string;
}

export interface RenderOptions extends WindowOptions {
	props?: Record<string, unknown>;
	/** Read by `gpuix-svelte/build`; the window takes only its title fallback, macOS menu name and app id from it. See `AppOptions`. */
	app?: AppOptions;
	rootStyle?: GpuiStyle;
	onEvent?: (event: EventPayload) => void;
	/** `on_window_key` handlers kept across remounts. */
	onKeyDown?: (event: GpuixEvent) => void;
	onKeyUp?: (event: GpuixEvent) => void;
	/** `on_selection_change` kept across remounts. */
	onSelectionChange?: (event: GpuixEvent) => void;
	/** Native 0.11's 40% dim of every other focusable while one has keyboard focus; off unless this is true. */
	keyboardFocusDim?: boolean;
	/** Tab and Shift+Tab move focus unless a key handler calls `preventDefault()`; false leaves Tab to the app. */
	tabNavigation?: boolean;
	/**
	 * A title bar (title, minimise, maximise, close) above the app. The default `'auto'` draws it only on
	 * GNOME under Wayland, which gives a GPUI window none; `false` never draws it and `true` always does.
	 * It can't be dragged, since native has no window move.
	 */
	titlebar?: boolean | 'auto';
}
