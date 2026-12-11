import { beforeEach, describe, expect, it, vi } from 'vitest';
import { LAYOUT_KEY } from '#lib/fence.ts';
import { asView } from '#lib/fixtures/load.ts';
import newJson from '#lib/fixtures/view-new.json';
import onePointJson from '#lib/fixtures/view-one-point.json';
import finishedJson from '#lib/fixtures/view-finished.json';
import undoBeforeJson from '#lib/fixtures/view-undo-before.json';
import afterUndoJson from '#lib/fixtures/view-after-undo.json';
import { saveView } from '#lib/lastview.ts';
import { strings } from '#lib/strings.ts';
import { loadEngine } from '#lib/test/engine.ts';
import { button, click, field, render, serve, settle, sseResponse, textOf, type Sent } from '#lib/test/dom.ts';
import type { MatchView } from '#lib/types.ts';
import Fence from './Fence.svelte';

const f = strings.fence;
const fresh = asView(newJson);
const onePoint = asView(onePointJson);
const finished = asView(finishedJson);
const undoBefore = asView(undoBeforeJson);
const afterUndo = asView(afterUndoJson);

loadEngine();

beforeEach(() => {
	localStorage.clear();
	location.hash = '';
});

/** Upright (portrait) unless `landscape`. */
function orientation(landscape: boolean) {
	vi.stubGlobal('matchMedia', () => ({ matches: landscape, addEventListener() {}, removeEventListener() {} }));
}

interface Server {
	/** The score read: a view, or a status and error body. */
	score?: MatchView | [number, unknown];
	/** What the stream sends; a number is its status. */
	stream?: MatchView[] | number;
	/** The answer to a command batch. */
	commands?: [number, unknown];
}

/** A fake server for one scoring link, `tok`, keyed "METHOD path"; the requests sent are returned. */
function server(s: Server): Sent[] {
	const routes: Record<string, () => [number, unknown] | Response> = {
		'GET /api/score/tok': () => (Array.isArray(s.score) ? s.score : [200, s.score ?? fresh]),
		'GET /api/score/tok/stream': () =>
			typeof s.stream === 'number' ? [s.stream, { error: 'not_found' }] : sseResponse(s.stream ?? []),
		'POST /api/score/tok/commands': () => s.commands ?? [200, onePoint]
	};
	// Anything else, such as the engine's wasm file (already loaded), is not found.
	return serve((path, method) => routes[`${method} ${String(path)}`]?.() ?? [404, {}]);
}

const commands = (sent: Sent[]) => sent.filter((r) => r.method === 'POST').map((r) => r.body);

async function fence(s: Server = {}, landscape = false) {
	orientation(landscape);
	const sent = server(s);
	const root = render(Fence, { token: 'tok' });
	await settle();
	return { root, sent };
}

describe('Fence', () => {
	it('loads the score upright, with the point buttons and the sync state', async () => {
		const { root } = await fence({ stream: [fresh] });
		expect(document.title).toBe('Ana / Rui v João / Marta');
		expect(button(root, f.pointShort('Ana'))).toBeTruthy();
		expect(button(root, f.pointShort('João'))).toBeTruthy();
		expect(textOf(root.querySelector('.sync')!)).toBe(f.synced);
		// Nothing to undo yet.
		expect(button(root, f.undoLabel).disabled).toBe(true);
	});

	it('sends a tapped point and shows the answer', async () => {
		const { root, sent } = await fence({ stream: [fresh] });
		click(button(root, f.pointShort('Ana')));
		await settle();
		expect(commands(sent)).toEqual([
			expect.objectContaining({ batch: false, commands: [{ kind: 'point', team: 'a' }] })
		]);
		expect(button(root, f.undoLabel).disabled).toBe(false);
		expect(textOf(root.querySelector('[aria-live="polite"]')!)).toContain('Ana / Rui 15');
	});

	it('takes the last point back on undo', async () => {
		const { root, sent } = await fence({ score: undoBefore, stream: [undoBefore], commands: [200, afterUndo] });
		const announced = () => textOf(root.querySelector('[aria-live="polite"]')!);
		expect(announced()).toBe('Ana / Rui 30, João / Marta 0.');
		// A screen reader's press: a click with no pointer or key down.
		click(button(root, f.undoLabel));
		await settle();
		expect(commands(sent)).toEqual([expect.objectContaining({ commands: [{ kind: 'undo', target_seq: 2 }] })]);
		expect(announced()).toBe('Ana / Rui 15, João / Marta 0.');
	});

	it('says why a tap was refused', async () => {
		const { root } = await fence({
			stream: [fresh],
			commands: [422, { error: 'rejected', kind: 'match_over', index: 0 }]
		});
		click(button(root, f.pointShort('João')));
		await settle();
		expect(textOf(root.querySelector('.notice')!)).toBe(f.rejected.match_over);
	});

	it('says when a tap could not be sent', async () => {
		const { root } = await fence({ stream: [fresh], commands: [400, { error: 'bad_request' }] });
		click(button(root, f.pointShort('Ana')));
		await settle();
		expect(textOf(root.querySelector('.notice')!)).toMatch(/^Couldn't send that\. /);
	});

	it('says when the match does not exist, or failed to load', async () => {
		const gone = await fence({ score: [404, { error: 'not_found' }] });
		expect(textOf(gone.root.querySelector('.message p')!)).toBe(f.notFound);
		expect(gone.root.querySelector('.message a')?.getAttribute('href')).toBe('/');

		const failed = await fence({ score: [400, { error: 'bad_request' }] });
		expect(textOf(failed.root.querySelector('.message p')!)).toBe(f.loadFailed);

		const purged = await fence({ stream: 404 });
		expect(textOf(purged.root.querySelector('.message p')!)).toBe(f.gone);
	});

	it('scores from the last view this phone saw when the server cannot be reached', async () => {
		saveView(localStorage, 'tok', onePoint);
		const { root } = await fence({ score: [503, {}], stream: 503 });
		expect(button(root, f.pointShort('Ana'))).toBeTruthy();
		expect(textOf(root.querySelector('.sync')!)).toBe(f.offline);
		// A tap made offline waits on this phone, and leaving the page asks first.
		click(button(root, f.pointShort('Ana')));
		const leave = new Event('beforeunload', { cancelable: true });
		dispatchEvent(leave);
		expect(leave.defaultPrevented).toBe(true);
		expect(textOf(root.querySelector('.sync')!)).toBe(`${f.sending} ${f.offline}`);
	});

	it('shows the winner and the way on once the match is over', async () => {
		const { root } = await fence({ score: finished, stream: [finished] });
		expect(textOf(root.querySelector('.winner')!)).toBe(f.wins('Ana / Rui'));
		expect([...root.querySelectorAll('.finished-actions a')].map((a) => [textOf(a), a.getAttribute('href')])).toEqual([
			[f.newMatch, '/new/match'],
			[f.home, '/']
		]);
		expect(root.querySelector('button.btn')).toBeNull();
	});

	it('switches layout on the button and keeps the choice', async () => {
		const { root } = await fence({ stream: [fresh] }, true);
		// Auto and sideways: the court layout.
		expect(root.querySelector('main.fence')?.classList.contains('court')).toBe(true);
		click(button(root, f.layout.auto));
		expect(localStorage.getItem(LAYOUT_KEY)).toBe('court');
		click(button(root, f.layout.court));
		expect(localStorage.getItem(LAYOUT_KEY)).toBe('board');
		expect(root.querySelector('main.fence')?.classList.contains('board')).toBe(true);
	});

	it('shares the scoring link, and the viewing link the page was opened with', async () => {
		location.hash = '#v=sp1';
		const { root } = await fence({ stream: [fresh] });
		click(button(root, f.share));
		expect(document.querySelector('dialog')?.open).toBe(true);
		expect(field(document.body, strings.share.viewing).value).toBe(`${location.origin}/v/sp1`);
		expect(field(document.body, strings.share.scoring).value).toBe(`${location.origin}/s/tok#v=sp1`);
	});
});
