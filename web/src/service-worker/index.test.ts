// The service worker's handlers, run against a fake worker scope, cache storage and network.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { strings } from '#lib/strings.ts';

type Listener = (event: never) => void;

const sw = vi.hoisted(() => ({
	listeners: new Map<string, (event: unknown) => void>(),
	addEventListener(type: string, listener: (event: unknown) => void) {
		this.listeners.set(type, listener);
	},
	skipWaiting: vi.fn(async () => {}),
	location: { origin: 'https://padel.example' },
	clients: { claim: vi.fn(async () => {}), matchAll: vi.fn(), openWindow: vi.fn(async () => null) },
	registration: { showNotification: vi.fn(async () => {}) }
}));

vi.mock('$app/env', () => ({ version: 'v2' }));
vi.mock('$app/manifest', () => ({
	immutable: [{ path: '_app/immutable/app.js' }],
	assets: [{ path: 'icons/icon-192.png' }, { path: '/index.html' }]
}));
vi.mock('$app/service-worker', () => ({ self: sw }));

const cache = { addAll: vi.fn(async () => {}) };
const caches = {
	open: vi.fn(async () => cache),
	keys: vi.fn(async () => ['shell-v1', 'shell-v2', 'other']),
	delete: vi.fn(async () => true),
	match: vi.fn(async (_: unknown): Promise<Response | undefined> => undefined)
};
vi.stubGlobal('caches', caches);
const network = vi.fn(async (_: unknown) => new Response('network'));
vi.stubGlobal('fetch', network);

await import('./index');

/** An event with `waitUntil` and `respondWith` that keep what they were given. */
function fire(type: string, fields: object = {}) {
	const waits: Promise<unknown>[] = [];
	const answers: Promise<Response>[] = [];
	const event = {
		...fields,
		waitUntil: (p: Promise<unknown>) => waits.push(p),
		respondWith: (p: Promise<Response>) => answers.push(p)
	};
	(sw.listeners.get(type) as Listener)(event as never);
	return { done: () => Promise.all(waits), answers };
}

const get = (path: string, mode = 'cors') => ({
	request: { method: 'GET', mode, url: `https://padel.example${path}` }
});

beforeEach(() => vi.clearAllMocks());

describe('service worker', () => {
	it('caches the shell, the built app and the static files on install', async () => {
		await fire('install').done();
		expect(caches.open).toHaveBeenCalledWith('shell-v2');
		expect(cache.addAll).toHaveBeenCalledWith(['/index.html', '/_app/immutable/app.js', '/icons/icon-192.png']);
		expect(sw.skipWaiting).toHaveBeenCalled();
	});

	it('drops the caches of other versions on activate', async () => {
		await fire('activate').done();
		expect(caches.delete.mock.calls).toEqual([['shell-v1'], ['other']]);
		expect(sw.clients.claim).toHaveBeenCalled();
	});

	it('answers precached files from the cache, page loads from the network, and leaves the API alone', async () => {
		caches.match.mockResolvedValueOnce(new Response('cached'));
		const file = fire('fetch', get('/_app/immutable/app.js'));
		expect(await (await file.answers[0]!).text()).toBe('cached');

		const page = fire('fetch', get('/events/e1', 'navigate'));
		expect(await (await page.answers[0]!).text()).toBe('network');
		expect(caches.match).toHaveBeenLastCalledWith('/index.html');

		expect(fire('fetch', get('/api/score/tok')).answers).toEqual([]);
		expect(fire('fetch', { request: { method: 'POST', mode: 'cors', url: 'https://padel.example/' } }).answers).toEqual(
			[]
		);
	});

	it('shows a push as a notice that opens its page', async () => {
		const data = { json: () => ({ kind: 'nope', url: '/b/tok' }) };
		await fire('push', { data }).done();
		expect(sw.registration.showNotification).toHaveBeenCalledWith(strings.appName, {
			body: strings.notices.fallback,
			tag: 'nope:/b/tok:',
			data: { url: '/b/tok' },
			icon: '/icons/icon-192.png'
		});
	});

	it('on a notice click, takes an open window of the app to its page', async () => {
		const open = { url: 'https://padel.example/', focus: vi.fn(async () => {}), navigate: vi.fn(async () => ({})) };
		const other = { url: 'https://elsewhere.example/', focus: vi.fn(), navigate: vi.fn() };
		sw.clients.matchAll.mockResolvedValue([other, open]);
		const notification = { close: vi.fn(), data: { url: '/b/tok' } };
		await fire('notificationclick', { notification }).done();
		expect(notification.close).toHaveBeenCalled();
		expect(open.focus).toHaveBeenCalled();
		expect(open.navigate).toHaveBeenCalledWith('/b/tok');
		expect(other.navigate).not.toHaveBeenCalled();
		expect(sw.clients.openWindow).not.toHaveBeenCalled();
	});

	it('opens a new window when no window can go there, and never leaves the app', async () => {
		const closing = {
			url: 'https://padel.example/',
			focus: vi.fn(async () => Promise.reject(new Error('gone'))),
			navigate: vi.fn(async () => Promise.reject(new Error('closing')))
		};
		sw.clients.matchAll.mockResolvedValue([closing]);
		await fire('notificationclick', { notification: { close() {}, data: { url: '//evil.example' } } }).done();
		expect(closing.navigate).toHaveBeenCalledWith('/');
		expect(sw.clients.openWindow).toHaveBeenCalledWith('/');

		sw.clients.matchAll.mockResolvedValue([]);
		await fire('notificationclick', { notification: { close() {}, data: null } }).done();
		expect(sw.clients.openWindow).toHaveBeenLastCalledWith('/');
	});
});
