import { afterEach, describe, expect, it, vi } from 'vitest';
import {
	PENDING_LINK_KEY,
	acceptLinkCode,
	approveClaim,
	createClaim,
	createLinkCode,
	declineClaim,
	getEventSlots,
	getPrivacy,
	getProfile,
	getSlots,
	linkedHistory,
	linkMe,
	linkMessage,
	listClaims,
	lookupLinkCode,
	myClaims,
	myLinks,
	myResults,
	previewClaim,
	rotateProfile,
	setPrivacy,
	unlink,
	unlinkMe,
	withdrawClaim,
	claimBadgeCount,
	codeDeadline,
	linkLabel,
	outcomeText,
	previewText,
	stashLinkCode,
	takeStashedLinkCode,
	STASH_TTL_MS
} from './linking';
import { ApiError } from './api';
import { strings } from './strings';
import type { ClaimPreview, Player } from './types';

const at = (iso: string) => Math.floor(Date.parse(iso) / 1000);

const preview = (over: Partial<ClaimPreview> = {}): ClaimPreview => ({
	name: 'Rui',
	coordinator_name: 'Ana',
	matches: 5,
	events: 2,
	first_at: at('2026-03-15T12:00:00Z'),
	last_at: at('2026-10-15T12:00:00Z'),
	...over
});

const player = (link: Player['link']): Player => ({
	id: 'p1',
	name: 'Rui',
	archived: false,
	created_at: 1761400000,
	record: { wins: 0, losses: 0, draws: 0 },
	link,
	pending_claims: 0
});

class MemoryStorage {
	private data = new Map<string, string>();
	getItem = (k: string) => this.data.get(k) ?? null;
	setItem = (k: string, v: string) => void this.data.set(k, v);
	removeItem = (k: string) => void this.data.delete(k);
}

afterEach(() => {
	vi.useRealTimers();
	vi.unstubAllGlobals();
});

describe('previewText', () => {
	it('preview_text_counts_and_range', () => {
		expect(previewText(preview())).toBe('5 matches · 2 events · Mar 2026 – Oct 2026');
	});

	it('preview_text_same_month', () => {
		const p = preview({
			matches: 1,
			events: 0,
			first_at: at('2026-03-02T12:00:00Z'),
			last_at: at('2026-03-20T12:00:00Z')
		});
		expect(previewText(p)).toBe('1 match · Mar 2026');
		expect(
			previewText(
				preview({ matches: 3, events: 1, first_at: at('2026-03-02T12:00:00Z'), last_at: at('2026-03-20T12:00:00Z') })
			)
		).toBe('3 matches · 1 event · Mar 2026');
	});

	it('preview_text_nothing_yet', () => {
		expect(previewText(preview({ matches: 0, events: 0, first_at: null, last_at: null }))).toBe(
			'No finished matches yet'
		);
	});
});

describe('linkLabel', () => {
	it('link_label_me_linked_none', () => {
		expect(linkLabel(player({ display_name: 'Rui Costa', linked_at: 1, is_me: true, automatic: false }))).toBe('You');
		expect(linkLabel(player({ display_name: 'Rui Costa', linked_at: 1, is_me: false, automatic: false }))).toBe(
			'Linked · Rui Costa'
		);
		expect(linkLabel(player(null))).toBeNull();
	});
});

describe('the stashed link code', () => {
	it('stash_round_trip_and_expiry', () => {
		const store = new MemoryStorage();
		vi.stubGlobal('sessionStorage', store);
		vi.useFakeTimers();
		vi.setSystemTime(new Date('2026-10-25T10:00:00Z'));

		stashLinkCode('abc');
		expect(store.getItem(PENDING_LINK_KEY)).not.toBeNull();
		expect(takeStashedLinkCode()).toBe('abc');
		// A read clears it.
		expect(takeStashedLinkCode()).toBeNull();
		expect(store.getItem(PENDING_LINK_KEY)).toBeNull();

		stashLinkCode('old');
		vi.setSystemTime(Date.now() + STASH_TTL_MS + 1000);
		expect(takeStashedLinkCode()).toBeNull();
		expect(store.getItem(PENDING_LINK_KEY)).toBeNull();

		stashLinkCode('fresh');
		vi.setSystemTime(Date.now() + STASH_TTL_MS - 1000);
		expect(takeStashedLinkCode()).toBe('fresh');
	});

	it('stash_survives_storage_errors', () => {
		const boom = () => {
			throw new Error('blocked');
		};
		vi.stubGlobal('sessionStorage', { getItem: boom, setItem: boom, removeItem: boom });
		expect(() => stashLinkCode('abc')).not.toThrow();
		expect(takeStashedLinkCode()).toBeNull();
		// Merely touching the global throws.
		vi.unstubAllGlobals();
		Object.defineProperty(globalThis, 'sessionStorage', { get: boom, configurable: true });
		try {
			expect(takeStashedLinkCode()).toBeNull();
		} finally {
			Reflect.deleteProperty(globalThis, 'sessionStorage');
		}
	});
});

describe('outcomeText', () => {
	it('outcome_text_win_loss_draw', () => {
		expect(outcomeText({ outcome: 'win' })).toBe('Won');
		expect(outcomeText({ outcome: 'loss' })).toBe('Lost');
		expect(outcomeText({ outcome: 'draw' })).toBe('Drawn');
	});
});

describe('claimBadgeCount', () => {
	it('sums pending claims over the list', () => {
		expect(claimBadgeCount([])).toBe(0);
		expect(claimBadgeCount([{ pending_claims: 1 }, { pending_claims: 0 }, { pending_claims: 2 }])).toBe(3);
	});
});

describe('codeDeadline', () => {
	const ttl = 600;
	it('counts the server-reported time from when the response arrived', () => {
		const received = Date.parse('2026-10-25T12:00:00Z');
		expect(codeDeadline(ttl, received)).toBe(received + 600_000);
	});
	it('gives a full code lifetime however wrong the client clock is', () => {
		for (const skew of [15 * 60_000, -15 * 60_000]) {
			const received = Date.now() + skew;
			const deadline = codeDeadline(ttl, received);
			// Fresh at arrival (not already expired), and ten minutes of it left.
			expect(deadline).toBeGreaterThan(received);
			expect(deadline - received).toBe(600_000);
		}
	});
	it('never lies in the past for a bad value', () => {
		expect(codeDeadline(-5, 1000)).toBe(1000);
	});
});

describe('requests', () => {
	afterEach(() => vi.unstubAllGlobals());

	/** Answer every fetch with `status` and `body`; the mock records the calls. */
	function stubFetch(status: number, body: unknown) {
		const fetch = vi.fn(async () => new Response(status === 204 ? null : JSON.stringify(body), { status }));
		vi.stubGlobal('fetch', fetch);
		return fetch;
	}

	it('each call sends its method, path and body, and unwraps item lists', async () => {
		const target = { player_id: 'p1' } as never;
		const calls: [() => Promise<unknown>, number, string, string, unknown][] = [
			[() => createLinkCode('p/1'), 201, 'POST', '/api/players/p%2F1/link-code', undefined],
			[() => lookupLinkCode('abc'), 200, 'POST', '/api/link-codes/lookup', { code: 'abc' }],
			[() => acceptLinkCode('abc'), 200, 'POST', '/api/link-codes/accept', { code: 'abc' }],
			[() => linkMe('p1'), 204, 'POST', '/api/players/p1/link-me', undefined],
			[() => unlink('p1'), 204, 'DELETE', '/api/players/p1/link', undefined],
			[() => getSlots('sp'), 200, 'GET', '/api/view/sp/slots', undefined],
			[() => getEventSlots('ev'), 200, 'GET', '/api/event-view/ev/slots', undefined],
			[() => previewClaim(target), 200, 'POST', '/api/claims/preview', { player_id: 'p1' }],
			[() => createClaim(target), 201, 'POST', '/api/claims', { player_id: 'p1' }],
			[() => listClaims(), 200, 'GET', '/api/claims', undefined],
			[() => approveClaim('c1'), 204, 'POST', '/api/claims/c1/approve', undefined],
			[() => declineClaim('c1'), 204, 'POST', '/api/claims/c1/decline', undefined],
			[() => myClaims(), 200, 'GET', '/api/me/claims', undefined],
			[() => withdrawClaim('c1'), 204, 'DELETE', '/api/me/claims/c1', undefined],
			[() => myLinks(), 200, 'GET', '/api/me/links', undefined],
			[() => unlinkMe('p1'), 204, 'DELETE', '/api/me/links/p1', undefined],
			[() => myResults(), 200, 'GET', '/api/me/results', undefined],
			[() => myResults('c 2'), 200, 'GET', '/api/me/results?before=c%202', undefined],
			[() => linkedHistory('p1', 'c2'), 200, 'GET', '/api/players/p1/linked-history?before=c2', undefined],
			[() => getPrivacy(), 200, 'GET', '/api/me/privacy', undefined],
			[() => setPrivacy('public'), 200, 'PUT', '/api/me/privacy', { visibility: 'public' }],
			[() => rotateProfile(), 200, 'POST', '/api/me/privacy/rotate', undefined],
			[() => getProfile('tok'), 200, 'GET', '/api/profiles/tok', undefined]
		];
		for (const [run, status, method, path, body] of calls) {
			const fetch = stubFetch(status, { items: [{ id: 'x' }] });
			await run();
			const [sentPath, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
			expect({
				path: sentPath,
				method: init.method,
				body: init.body ? JSON.parse(init.body as string) : undefined
			}).toEqual({
				path,
				method,
				body
			});
		}
	});

	it('the list calls answer with the items', async () => {
		for (const run of [() => getSlots('sp'), () => getEventSlots('ev'), listClaims, myClaims, myLinks]) {
			stubFetch(200, { items: [{ id: 'x' }] });
			expect(await run()).toEqual([{ id: 'x' }]);
		}
	});

	it('words a linking error, or falls back to the player wording', () => {
		expect(linkMessage(new ApiError(409, 'claim_declined', 'x'))).toBe(strings.linking.errors.claim_declined);
		expect(linkMessage(new ApiError(409, 'player_exists', 'x'))).toBe(strings.players.errors.player_exists);
	});
});
