// Every recorded server and engine sample must match the TS wire types exactly (strict guards).

import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { isEvent, isFormat, isHistoryPage, isMatchView, isPlayerList, isPlayerPage, isScore } from './guards';
import { asView } from './fixtures/load';

const STRICT = { strict: true } as const;

const all = import.meta.glob<{ default: unknown }>('./fixtures/*.json', { eager: true });
const fixture = (name: string) => all[`./fixtures/${name}.json`]!.default;
const views = Object.keys(all).filter((p) => /\/view-.*\.json$/.test(p));

describe('fixtures match the wire types', () => {
	it('has the recorded views', () => {
		expect(views.length).toBeGreaterThanOrEqual(21);
	});

	it.each(views)('%s is a MatchView', (path) => {
		expect(isMatchView(all[path]!.default, STRICT)).toBe(true);
	});

	it('the conflict, replace and SSE bodies carry MatchViews', () => {
		expect(isMatchView((fixture('commands-409-conflict') as { view: unknown }).view, STRICT)).toBe(true);
		expect(isMatchView(fixture('replace-200'), STRICT)).toBe(true);
		const frame = readFileSync(new URL('./fixtures/stream-state.txt', import.meta.url), 'utf8');
		const data = frame
			.split('\n')
			.find((l) => l.startsWith('data: '))!
			.slice(6);
		expect(isMatchView(JSON.parse(data), STRICT)).toBe(true);
	});

	it('the player list, history and player page samples match', () => {
		expect(isPlayerList(fixture('players-list'), STRICT)).toBe(true);
		expect(isHistoryPage(fixture('history-page'), STRICT)).toBe(true);
		expect(isPlayerPage(fixture('player-page'), STRICT)).toBe(true);
		const drifted = structuredClone(fixture('player-page')) as { items: Record<string, unknown>[] };
		drifted.items[0]!.outcome = 'won';
		expect(isPlayerPage(drifted)).toBe(false);
	});

	it('the engine sample is a Score', () => {
		expect(isScore((fixture('replay-ok-three-points') as { ok: unknown }).ok, STRICT)).toBe(true);
	});

	it('asView refuses a sample that drifted', () => {
		const good = structuredClone(fixture('view-new')) as Record<string, unknown>;
		expect(() => asView(good)).not.toThrow();
		const renamed = { ...good, headSeq: good.head_seq };
		delete (renamed as Record<string, unknown>).head_seq;
		expect(() => asView(renamed)).toThrow();
	});
});

describe('guards', () => {
	it('accept every variant and reject unknown ones', () => {
		expect(isEvent({ point: 'a' }, STRICT)).toBe(true);
		expect(isEvent('time_up', STRICT)).toBe(true);
		expect(isEvent({ point: 'c' }, STRICT)).toBe(false);
		expect(isEvent({ time_up: null }, STRICT)).toBe(false);
		expect(isFormat({ timed: { deuce: 'star_point', draws_allowed: true } }, STRICT)).toBe(true);
		expect(isFormat({ timed: { deuce: 'star_point' } }, STRICT)).toBe(false);
		expect(isFormat({ sets: { deuce: 'advantage', sets: 'best_of_5', deciding: 'full_set' } }, STRICT)).toBe(false);
	});

	it('knows the unlimited sets format', () => {
		for (const name of ['view-unlimited', 'view-unlimited-ended']) {
			expect(isFormat((fixture(name) as { format: unknown }).format, STRICT)).toBe(true);
		}
	});

	it('view events require an integer at', () => {
		const view = structuredClone(fixture('view-one-point')) as { events: Record<string, unknown>[] };
		expect(isMatchView(view, STRICT)).toBe(true);
		delete view.events[0]!.at;
		expect(isMatchView(view, STRICT)).toBe(false);
		expect(isMatchView({ ...view, events: [{ seq: 1, event: { point: 'a' }, at: 1.5 }] }, STRICT)).toBe(false);
	});

	it('reject an extra or mistyped field', () => {
		const score = structuredClone((fixture('view-tiebreak') as { score: Record<string, unknown> }).score);
		expect(isScore(score, STRICT)).toBe(true);
		expect(isScore({ ...score, extra: 1 }, STRICT)).toBe(false);
		expect(isScore({ ...score, games: [6, '6'] }, STRICT)).toBe(false);
		expect(isScore({ ...score, status: { finished: {} } }, STRICT)).toBe(false);
	});
});
