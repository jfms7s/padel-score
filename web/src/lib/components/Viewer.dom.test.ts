import { beforeEach, describe, expect, it, vi } from 'vitest';
import { LAYOUT_KEY } from '#lib/fence.ts';
import { asView } from '#lib/fixtures/load.ts';
import newJson from '#lib/fixtures/view-new.json';
import onePointJson from '#lib/fixtures/view-one-point.json';
import finishedJson from '#lib/fixtures/view-finished.json';
import meJson from '#lib/fixtures/me-user.json';
import { saveView } from '#lib/lastview.ts';
import { bootSession } from '#lib/session.ts';
import { strings } from '#lib/strings.ts';
import { button, click, hasButton, render, serve, settle, sseResponse, textOf, type Sent } from '#lib/test/dom.ts';
import type { MatchView, SlotState } from '#lib/types.ts';
import Viewer from './Viewer.svelte';

const f = strings.fence;
const l = strings.linking;
const fresh = asView(newJson);
const onePoint = asView(onePointJson);
const finished = asView(finishedJson);

beforeEach(() => localStorage.clear());

interface Server {
	/** The view read: a view, or a status and error body. */
	view?: MatchView | [number, unknown];
	/** What the stream sends; a number is its status. */
	stream?: MatchView[] | number;
	slots?: SlotState[];
}

/** A fake server for one viewing link, `sp`, keyed "METHOD path"; the requests sent are returned. */
function server(s: Server): Sent[] {
	const routes: Record<string, () => [number, unknown] | Response> = {
		'GET /api/view/sp': () => (Array.isArray(s.view) ? s.view : [200, s.view ?? fresh]),
		'GET /api/view/sp/stream': () =>
			typeof s.stream === 'number' ? [s.stream, { error: 'not_found' }] : sseResponse(s.stream ?? []),
		'GET /api/auth/me': () => [200, meJson],
		'GET /api/view/sp/slots': () => [200, { items: s.slots ?? [] }]
	};
	return serve((path, method) => routes[`${method} ${path}`]?.() ?? [404, { error: 'not_found' }]);
}

async function viewer(s: Server = {}, props: { claims?: boolean; back?: boolean } = {}, landscape = false) {
	vi.stubGlobal('matchMedia', () => ({ matches: landscape, addEventListener() {}, removeEventListener() {} }));
	const sent = server(s);
	const root = render(Viewer, { token: 'sp', ...props });
	await settle();
	return { root, sent };
}

const slot = (team: 'a' | 'b', position: number, name: string, state: SlotState['state']): SlotState => ({
	team,
	position,
	name,
	state
});

describe('Viewer', () => {
	it('shows the score read only, live from the stream', async () => {
		const { root } = await viewer({ stream: [onePoint] });
		expect(document.title).toBe('Ana / Rui v João / Marta');
		expect(textOf(root.querySelector('.sync')!)).toBe(f.live);
		// The stream's newer view is the one shown; there is nothing to tap.
		expect(textOf(root.querySelector('[aria-live="polite"]')!)).toBe('Ana / Rui 15, João / Marta 0.');
		expect(root.querySelector('button.btn')).toBeNull();
		expect(hasButton(root, f.undoLabel)).toBe(false);
		// Seen views are kept for a cold open without a line.
		expect(localStorage.length).toBe(1);
	});

	it('shows the last view this phone saw when the server cannot be reached', async () => {
		saveView(localStorage, 'sp', onePoint);
		const { root } = await viewer({ view: [503, {}], stream: 503 });
		expect(textOf(root.querySelector('[aria-live="polite"]')!)).toBe('Ana / Rui 15, João / Marta 0.');
		expect(textOf(root.querySelector('.sync')!)).toBe(f.offlineView);
	});

	it('says when the match is gone or did not load', async () => {
		const gone = await viewer({ view: [404, { error: 'not_found' }] });
		expect(textOf(gone.root.querySelector('.message p')!)).toBe(f.gone);
		const failed = await viewer({ view: [400, { error: 'bad_request' }] });
		expect(textOf(failed.root.querySelector('.message p')!)).toBe(f.loadFailed);
		const purged = await viewer({ stream: 404 });
		expect(textOf(purged.root.querySelector('.message p')!)).toBe(f.gone);
		expect(purged.root.querySelector('.message a')?.getAttribute('href')).toBe('/');
	});

	it('shows the winner of a finished match', async () => {
		const { root } = await viewer({ view: finished });
		expect(textOf(root.querySelector('.winner')!)).toBe(f.wins('Ana / Rui'));
	});

	it('switches layout and keeps the choice', async () => {
		const { root } = await viewer({}, {}, true);
		expect(root.querySelector('main')?.classList.contains('court')).toBe(true);
		click(button(root, f.layout.auto));
		click(button(root, f.layout.court));
		expect(localStorage.getItem(LAYOUT_KEY)).toBe('board');
		expect(root.querySelector('main')?.classList.contains('board')).toBe(true);
	});

	it('offers a signed-in viewer "That’s me" on the players still to claim', async () => {
		serve((path) => (path === '/api/auth/me' ? [200, meJson] : [404, {}]));
		await bootSession();
		const slots = [
			slot('a', 0, 'Ana', 'claimable'),
			slot('a', 1, 'Rui', 'pending'),
			slot('b', 0, 'João', 'yours'),
			slot('b', 1, 'Marta', 'linked')
		];
		const { root, sent } = await viewer({ slots }, { claims: true, back: true });
		expect(sent.map((r) => r.path)).toContain('/api/view/sp/slots');
		const rows = [...root.querySelectorAll('.claims li')].map(textOf);
		expect(rows).toEqual([`Ana ${l.thatsMe}`, `Rui ${l.claimSentShort}`, `João ${l.you}`]);
		// One player left to claim: the bar opens the sheet for them.
		click(root.querySelector<HTMLButtonElement>('.bar button')!);
		await settle();
		expect(sent.find((r) => r.path === '/api/claims/preview')?.body).toEqual({
			kind: 'match_slot',
			spectator_token: 'sp',
			team: 'a',
			position: 0
		});
		// A home link for the signed-in viewer of the match's own link.
		expect(root.querySelector('a[href="/"]')).not.toBeNull();
	});

	it('asks which one when more than one player is still to claim', async () => {
		const slots = [slot('a', 0, 'Ana', 'claimable'), slot('b', 1, 'Marta', 'claimable')];
		const { root } = await viewer({ slots }, { claims: true });
		const bar = root.querySelector<HTMLButtonElement>('.bar button')!;
		expect(textOf(bar)).toBe(l.barMany);
		click(bar);
		expect(document.activeElement).toBe(root.querySelector('.claims'));
		click(button(root, l.thatsMeLabel('Marta')));
		expect(document.querySelector('dialog')).not.toBeNull();
	});
});
