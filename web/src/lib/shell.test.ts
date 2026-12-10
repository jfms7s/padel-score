import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { NAV_TIMEOUT_MS, cacheFirst, navigate, swRoute } from './shell';

const request = () => new Request('https://fence.test/m/abc');
const shellPage = () => new Response('<!doctype html>shell', { status: 200 });
const page = (status = 200) => new Response('<!doctype html>network', { status });

/** A fetch that accepts the connection and never answers, unless it is aborted. */
function stalledFetch() {
	const seen: { signal?: AbortSignal } = {};
	const fn = vi.fn(
		(_r: Request, init?: RequestInit) =>
			new Promise<Response>((_resolve, reject) => {
				seen.signal = init?.signal ?? undefined;
				init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
			})
	);
	return { fn, seen };
}

beforeEach(() => {
	vi.useFakeTimers();
});

afterEach(() => {
	vi.useRealTimers();
});

describe('navigate', () => {
	it('serves_the_cached_shell_when_the_network_does_not_answer_in_time', async () => {
		const shell = shellPage();
		const { fn, seen } = stalledFetch();
		const answer = navigate(request(), fn, async () => shell);

		await vi.advanceTimersByTimeAsync(NAV_TIMEOUT_MS - 1);
		let settled = false;
		void answer.then(() => (settled = true));
		await Promise.resolve();
		expect(settled).toBe(false);

		await vi.advanceTimersByTimeAsync(1);
		expect(await answer).toBe(shell);
		expect(seen.signal?.aborted).toBe(true);
		expect(vi.getTimerCount()).toBe(0);
	});

	it('passes_a_timely_answer_through', async () => {
		const res = page();
		let signal: AbortSignal | undefined;
		const fn = vi.fn(async (_r: Request, init?: RequestInit) => {
			signal = init?.signal ?? undefined;
			return res;
		});
		expect(await navigate(request(), fn, async () => shellPage())).toBe(res);
		expect(vi.getTimerCount()).toBe(0);
		// The body is still streaming: the timer must not abort it once headers are in.
		await vi.advanceTimersByTimeAsync(NAV_TIMEOUT_MS * 2);
		expect(signal?.aborted).toBe(false);
	});

	it('serves_the_shell_on_a_gateway_error', async () => {
		for (const status of [502, 503, 504]) {
			const shell = shellPage();
			expect(
				await navigate(
					request(),
					async () => page(status),
					async () => shell
				)
			).toBe(shell);
		}
		// Any other error is the server's real answer.
		const notFound = page(404);
		expect(
			await navigate(
				request(),
				async () => notFound,
				async () => shellPage()
			)
		).toBe(notFound);
		expect(vi.getTimerCount()).toBe(0);
	});

	it('serves_the_shell_when_the_fetch_fails', async () => {
		const shell = shellPage();
		const fn = vi.fn(async () => {
			throw new TypeError('Failed to fetch');
		});
		expect(await navigate(request(), fn, async () => shell)).toBe(shell);
		expect(vi.getTimerCount()).toBe(0);
	});

	it('waits_for_the_network_when_no_shell_is_cached', async () => {
		let answer: (r: Response) => void = () => {};
		const fn = vi.fn(
			(_r: Request, init?: RequestInit) =>
				new Promise<Response>((resolve) => {
					expect(init?.signal).toBeUndefined();
					answer = resolve;
				})
		);
		const pending = navigate(request(), fn, async () => undefined);

		await vi.advanceTimersByTimeAsync(NAV_TIMEOUT_MS * 10);
		const res = page();
		answer(res);
		expect(await pending).toBe(res);
	});

	it('returns_a_network_error_when_no_shell_is_cached_and_the_fetch_fails', async () => {
		const fn = vi.fn(async () => {
			throw new TypeError('Failed to fetch');
		});
		const res = await navigate(request(), fn, async () => undefined);
		expect(res.type).toBe('error');
	});

	it('passes_a_gateway_error_through_when_no_shell_is_cached', async () => {
		const res = page(503);
		expect(
			await navigate(
				request(),
				async () => res,
				async () => undefined
			)
		).toBe(res);
	});

	it('waits_for_the_network_when_the_cache_cannot_be_read', async () => {
		const res = page();
		const fn = vi.fn(async () => res);
		const broken = async (): Promise<Response | undefined> => {
			throw new DOMException('broken', 'UnknownError');
		};
		expect(await navigate(request(), fn, broken)).toBe(res);
	});
});

describe('swRoute', () => {
	const ORIGIN = 'https://fence.test';
	const precached = new Set(['/index.html', '/_app/immutable/app.js']);
	const route = (url: string, init: { method?: string; mode?: RequestMode } = {}) =>
		swRoute({ method: init.method ?? 'GET', mode: init.mode ?? 'cors', url }, ORIGIN, precached);

	it('ignores anything that is not a GET', () => {
		expect(route(`${ORIGIN}/_app/immutable/app.js`, { method: 'POST' })).toBe('ignore');
		expect(route(`${ORIGIN}/m/abc`, { method: 'HEAD', mode: 'navigate' })).toBe('ignore');
	});

	it('ignores other origins, even for precached paths and page loads', () => {
		expect(route('https://other.test/_app/immutable/app.js')).toBe('ignore');
		expect(route('https://other.test/m/abc', { mode: 'navigate' })).toBe('ignore');
		expect(route('http://fence.test/m/abc', { mode: 'navigate' })).toBe('ignore');
	});

	it('leaves /api and everything under it to the network', () => {
		expect(route(`${ORIGIN}/api`)).toBe('ignore');
		expect(route(`${ORIGIN}/api/`, { mode: 'navigate' })).toBe('ignore');
		expect(route(`${ORIGIN}/api/matches/abc/stream`)).toBe('ignore');
		expect(route(`${ORIGIN}/api?x=1`)).toBe('ignore');
	});

	it('does not mistake a path that only starts with api for the API', () => {
		expect(route(`${ORIGIN}/apix`, { mode: 'navigate' })).toBe('navigate');
		expect(route(`${ORIGIN}/api-docs`)).toBe('ignore');
	});

	it('answers a page load as a navigation, before the precache is looked at', () => {
		expect(route(`${ORIGIN}/m/abc`, { mode: 'navigate' })).toBe('navigate');
		expect(route(`${ORIGIN}/index.html`, { mode: 'navigate' })).toBe('navigate');
	});

	it('answers a precached path from the cache and ignores the rest', () => {
		expect(route(`${ORIGIN}/_app/immutable/app.js`)).toBe('precached');
		expect(route(`${ORIGIN}/_app/immutable/app.js?v=2`)).toBe('precached');
		expect(route(`${ORIGIN}/elsewhere.js`)).toBe('ignore');
	});
});

describe('cacheFirst', () => {
	it('answers from the cache on a hit, without the network', async () => {
		const hit = shellPage();
		const fetchFn = vi.fn();
		const res = await cacheFirst(request(), () => Promise.resolve(hit), fetchFn);
		expect(res).toBe(hit);
		expect(fetchFn).not.toHaveBeenCalled();
	});

	it('goes to the network on a miss', async () => {
		const req = request();
		const net = page();
		const fetchFn = vi.fn().mockResolvedValue(net);
		const res = await cacheFirst(req, () => Promise.resolve(undefined), fetchFn);
		expect(res).toBe(net);
		expect(fetchFn).toHaveBeenCalledWith(req);
	});
});
