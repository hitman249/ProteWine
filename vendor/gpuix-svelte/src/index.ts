/**
 * Публичный API форка gpuix-svelte для рантайма ProteWine.
 * DOM/web/automation/update-пути удалены: bundle не тянет Node API.
 */

export const IS_GPUIX: boolean = true;

export { render } from './render.ts';
export {
	default as renderer,
	set_native,
	get_native,
	create_root,
	commit,
	is_dirty,
	set_auto_commit,
	dispatch,
	set_css_vars,
	set_keyboard_focus_dim,
	on_window_key,
	on_selection_change,
	on_animation_frame,
	animations_running,
	dismiss_layer
} from './renderer.ts';
export { dismiss_scope } from './layers.ts';
export { parse_css_text, build_style } from './style.ts';
export { to_gpui_event, GPUI_EVENTS } from './events.ts';
export {
	set_window_title,
	set_background,
	get_background,
	activate_window,
	minimize_window,
	zoom_window,
	toggle_fullscreen,
	exit_fullscreen_to_windowed,
	is_fullscreen,
	read_native,
	blur,
	focus_element,
	focused_element,
	focus_next,
	focus_previous,
	register_font,
	selected_text,
	clear_selection,
	write_to_clipboard
} from './window.ts';

export type {
	ShadowNode,
	ShadowAttrs,
	NodeKind,
	EventHandler,
	GpuixEvent,
	GpuiStyle,
	StyleValue,
	StyleRule,
	ClassRule,
	Mutation,
	NativeSink,
	Native,
	RenderOptions,
	AppOptions,
	WindowKeyType,
	DismissLayer,
	DismissScope,
	AnyComponent
} from './types.ts';

export type { GpuixTheme, HighlightSpec, MotionProps } from './host/host.ts';
export type { WindowSize, WindowInsets, EdgeInsets } from './host/native.ts';
