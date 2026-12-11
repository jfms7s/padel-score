// Test helper for `*.dom.test.ts`: mount a component in the happy-dom document, find what a user
// would find (by text or label) and act on it, flushing Svelte's updates after each step.

import { flushSync, mount, unmount, type Component } from 'svelte';
import { afterEach, vi } from 'vitest';

const mounted: (() => void)[] = [];

afterEach(() => {
	for (const destroy of mounted.splice(0)) destroy();
	vi.unstubAllGlobals();
});

/** Mount `component` with `props` into a fresh element on the page; it is removed after the test. */
export function render<P extends Record<string, unknown>, X extends Record<string, unknown>>(
	component: Component<P, X>,
	props: P
): HTMLElement {
	const target = document.createElement('div');
	document.body.append(target);
	const instance = mount(component, { target, props });
	flushSync();
	mounted.push(() => {
		void unmount(instance);
		target.remove();
	});
	return target;
}

/** The element's text with runs of whitespace made single spaces. */
export function textOf(el: Element): string {
	return (el.textContent ?? '').replace(/\s+/g, ' ').trim();
}

/** The one button whose text or aria-label is `name`; throws when there is none. */
export function button(root: Element, name: string): HTMLButtonElement {
	const found = [...root.querySelectorAll('button')].find(
		(b) => textOf(b) === name || b.getAttribute('aria-label') === name
	);
	if (!found) throw new Error(`no button "${name}" in: ${textOf(root)}`);
	return found;
}

/** Whether a button whose text or aria-label is `name` is on show. */
export function hasButton(root: Element, name: string): boolean {
	return [...root.querySelectorAll('button')].some((b) => textOf(b) === name || b.getAttribute('aria-label') === name);
}

/** The form control labelled `label` (by aria-label or a wrapping or `for` label). */
export function field<E extends HTMLElement = HTMLInputElement>(root: Element, label: string): E {
	const byAria = root.querySelector(`[aria-label="${CSS.escape(label)}"]`);
	if (byAria) return byAria as E;
	for (const l of root.querySelectorAll('label')) {
		if (!textOf(l).startsWith(label)) continue;
		const target = l.htmlFor
			? root.querySelector(`#${CSS.escape(l.htmlFor)}`)
			: l.querySelector('input, select, textarea');
		if (target) return target as E;
	}
	throw new Error(`no field "${label}" in: ${textOf(root)}`);
}

export function click(el: Element): void {
	(el as HTMLElement).click();
	flushSync();
}

/** Type `value` into an input or textarea, as one `input` event. */
export function type(el: HTMLInputElement | HTMLTextAreaElement, value: string): void {
	el.value = value;
	el.dispatchEvent(new Event('input', { bubbles: true }));
	flushSync();
}

/** Pick `value` in a select, as one `change` event. */
export function choose(el: HTMLSelectElement, value: string): void {
	el.value = value;
	el.dispatchEvent(new Event('change', { bubbles: true }));
	flushSync();
}

export function press(el: Element, key: string): void {
	el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
	flushSync();
}

/** Let pending promises (a mocked API call and what follows it) settle, then flush. */
export async function settle(): Promise<void> {
	for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0));
	flushSync();
}

/** One request the page sent: its path, method and JSON body. */
export interface Sent {
	path: string;
	method: string;
	body: unknown;
}

/**
 * Answer every `fetch` with `answer(path, method)` (a status and a JSON body; 204 has none, or a
 * whole `Response`, say a stream) and record what was sent. Unstubbed after the test.
 */
export function serve(answer: (path: string, method: string) => [number, unknown] | Response): Sent[] {
	const sent: Sent[] = [];
	vi.stubGlobal(
		'fetch',
		vi.fn(async (path: string, init: RequestInit = {}) => {
			const method = init.method ?? 'GET';
			sent.push({ path, method, body: init.body ? JSON.parse(init.body as string) : undefined });
			const answered = answer(path, method);
			if (answered instanceof Response) return answered;
			const [status, body] = answered;
			return new Response(status === 204 ? null : JSON.stringify(body), { status });
		})
	);
	return sent;
}

/** An open SSE stream that sends `views` as `state` events and then stays quiet. */
export function sseResponse(views: unknown[]): Response {
	const text = views.map((v) => `event: state\ndata: ${JSON.stringify(v)}\n\n`).join('');
	const body = new ReadableStream<Uint8Array>({
		start(controller) {
			controller.enqueue(new TextEncoder().encode(text));
		}
	});
	return new Response(body, { status: 200, headers: { 'content-type': 'text/event-stream' } });
}
