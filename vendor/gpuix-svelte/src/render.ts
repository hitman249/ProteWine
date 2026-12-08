/**
 * Монтирование Svelte-компонента в GPUI-окно и кадровый цикл JS.
 *
 * Цикл живёт на JS-потоке: `commit()` отправляет батч мутаций, `tick()` читает
 * очередь событий UI и возвращает `ui_running`. Когда окно закрылось,
 * приложение завершается через `core.quit(0)` — Node API не используется.
 */

import { GpuixRenderer, quit, type EventPayload, type WindowOptions } from './host/native.ts';
import { mount, unmount, flushSync } from 'svelte';
import renderer, {
	set_native,
	set_tab_navigation,
	commit,
	is_dirty,
	dispatch,
	set_on_dirty,
	keep_frames_running,
	animations_running,
	queue_destroy,
	on_window_key,
	on_selection_change
} from './renderer.ts';
import { create_window_root, wants_titlebar } from './titlebar.ts';
import type { AnyComponent, AppOptions, RenderOptions, ShadowNode } from './types.ts';

/** Ниже 60 Гц: кадры GPUI рисует UI-поток, тик только читает события. */
const FRAME_MS = 8;

/** Столько подряд падений tick означают, что окно умерло. */
const TICK_FAILURES = 100;

/** События отрисовки, которые не означают активности пользователя. */
const PAINT_EVENTS = new Set(['frame', 'layout', 'scrollChange', 'motionComplete', 'highlight', 'visibleRange']);

interface Host {
	native: GpuixRenderer | null;
	root: ShadowNode | null;
	component: Record<string, unknown> | null;
	loop: { stop(): void } | null;
	keys: Array<() => void>;
	focus_dim?: boolean;
}

function host(): Host {
	const slots = globalThis as unknown as { __gpuix_svelte_host?: Host };
	return (slots.__gpuix_svelte_host ??= {
		native: null,
		root: null,
		component: null,
		loop: null,
		keys: []
	});
}

/**
 * Ошибка в обработчике не должна ломать кадровый цикл: `commit` уже
 * запланирован, поэтому исключение ловится и логируется.
 */
export function handle_event(event: EventPayload, onEvent?: (event: EventPayload) => void): void {
	if (!PAINT_EVENTS.has(event.eventType)) running_loop?.input();
	try {
		dispatch(event);
		flushSync();
		// Батч стилей — это и есть просьба о следующем кадре.
		const mutated = is_dirty();
		commit();
		// Кадровая анимация: шаг без единой мутации (округлённое положение
		// совпало с предыдущим) иначе оставил бы окно чистым и замер бы.
		if (event.eventType === 'frame' && !mutated) keep_frames_running();
	} catch (error) {
		const failure = error as Error;
		console.error('[gpuix-svelte] event handler failed:', failure?.message, failure?.stack, String(failure));
	}
	try {
		onEvent?.(event);
	} catch (error) {
		console.error('[gpuix-svelte] onEvent failed:', error);
	}
}

const frame_waiters: Array<() => void> = [];

let running_loop: { soon(): void; input(): void } | null = null;

/** Резолвится после следующего `tick()`. */
export function next_frame(): Promise<void> {
	return new Promise((resolve) => {
		if (!running_loop) {
			setTimeout(resolve, FRAME_MS);
			return;
		}
		frame_waiters.push(resolve);
		running_loop.soon();
	});
}

export function start_frame_loop(
	native: Pick<GpuixRenderer, 'requiresTick' | 'tick' | 'setFrameWakeCallback'>
): { stop(): void } {
	let stopped = false;
	let failing = 0;
	let timer: ReturnType<typeof setTimeout> | null = null;

	const stop = (): void => {
		stopped = true;
		running_loop = null;
		set_on_dirty(null);
		native.setFrameWakeCallback(null);
		if (timer !== null) clearTimeout(timer);
		timer = null;
		for (const resolve of frame_waiters.splice(0)) resolve();
	};

	const schedule = (delay: number): void => {
		if (stopped) return;
		if (timer !== null) clearTimeout(timer);
		timer = setTimeout(loop, delay);
	};

	const soon = (): void => schedule(FRAME_MS);

	function loop(): void {
		if (stopped) return;
		if (timer !== null) clearTimeout(timer);
		timer = null;

		try {
			if (is_dirty()) commit();
		} catch (error) {
			console.error('[gpuix-svelte] commit failed:', error);
		}

		let open = true;
		try {
			open = native.tick();
			failing = 0;
		} catch (error) {
			if (failing === 0) console.error('[gpuix-svelte] tick failed:', error);
			failing += 1;
			if (failing >= TICK_FAILURES) {
				console.error(`[gpuix-svelte] tick failed ${TICK_FAILURES} times in a row, giving up`);
				stop();
				quit(1);
				return;
			}
		}

		if (open === false) {
			stop();
			quit(0);
			return;
		}

		for (const resolve of frame_waiters.splice(0)) resolve();
		schedule(FRAME_MS);
	}

	running_loop = { soon, input: soon };
	set_on_dirty(soon);
	// Хост зовёт этот колбэк сразу, как только UI положил события: тик не ждёт
	// своего таймера. Для анимации это критично — шаг обработчика кадра обязан
	// попасть в дерево до того, как композитор заберёт следующий кадр.
	native.setFrameWakeCallback(loop);
	loop();

	return { stop };
}

/** Идентификатор приложения — это appId, по которому Linux сопоставляет окно с .desktop. */
export function window_options_for(options: WindowOptions, app: AppOptions | undefined): WindowOptions {
	const merged: WindowOptions = { ...options };
	if (merged.title == null && app?.name) merged.title = app.name;
	if (merged.appId == null && app?.identifier) merged.appId = app.identifier;
	return merged;
}

/** Закрытие окна кнопкой титлбара завершает приложение так же, как закрытие окна. */
function close(slot: Host): void {
	try {
		if (slot.component) unmount(slot.component);
	} finally {
		quit(0);
	}
}

/** Монтирует компонент в окно, создавая его при первом вызове. */
export function render(Component: AnyComponent, options: RenderOptions = {}): Record<string, unknown> {
	const {
		props = {},
		rootStyle,
		onEvent,
		onKeyDown,
		onKeyUp,
		onSelectionChange,
		keyboardFocusDim,
		tabNavigation = true,
		titlebar,
		app,
		...own_window_options
	} = options;
	const window_options: WindowOptions = window_options_for(own_window_options, app);
	const slot = host();

	if (!slot.native) {
		slot.native = new GpuixRenderer((err: Error | null, event: EventPayload) => {
			if (err) {
				console.error('[gpuix-svelte] native event error:', err);
				return;
			}
			if (!event) return;
			handle_event(event, onEvent);
		});
		slot.native.init(window_options);
		console.log('[gpuix-svelte] created native window');
	}

	if (slot.component) {
		try {
			unmount(slot.component);
		} catch {
			// Компонент принадлежит прошлому модулю; его GPUI-поддерево всё равно разрушается ниже.
		}
		slot.component = null;
	}

	let retiring: number | null = null;
	if (slot.root && slot.root.nativeId !== null) {
		commit();
		retiring = slot.root.nativeId;
	}

	set_native(slot.native);
	set_tab_navigation(tabNavigation);

	for (const off of slot.keys) off();
	slot.keys = [];
	if (onKeyDown) slot.keys.push(on_window_key('keydown', onKeyDown));
	if (onKeyUp) slot.keys.push(on_window_key('keyup', onKeyUp));
	if (onSelectionChange) slot.keys.push(on_selection_change(onSelectionChange));

	const bar = wants_titlebar(titlebar)
		? { title: window_options.title ?? '', on_close: () => close(slot) }
		: null;
	const { root, target } = create_window_root(
		rootStyle,
		keyboardFocusDim ?? false,
		bar
	);
	slot.focus_dim = keyboardFocusDim ?? false;

	if (retiring !== null) queue_destroy(retiring);
	const anchor = renderer.createComment('');
	renderer.insert(target, anchor, null);

	slot.root = root;
	const component = mount(Component, { renderer, target, anchor, props });
	slot.component = component;

	flushSync();
	commit();

	if (!slot.loop) slot.loop = start_frame_loop(slot.native);

	console.log('[gpuix-svelte] mount complete');
	return component;
}
