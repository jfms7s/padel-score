import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { beforeAll, describe, expect, it } from 'vitest';
import {
	ballPosition,
	changeEndsLine,
	endPreview,
	offersEnd,
	LAYOUT_KEY,
	latestView,
	loadLayout,
	nextLayout,
	overlayTaps,
	saveLayout,
	setsSummary,
	shareLinks,
	spectatorFromHash
} from './fence';
import { initEngineSync, replayLocal } from './engine';
import { fenceModel } from './view';
import { strings } from './strings';
import { asView as v } from './fixtures/load';
import type { MatchView } from './types';
import type { StorageLike } from './setup';
import newMatch from './fixtures/view-new.json';
import onePoint from './fixtures/view-one-point.json';
import goldenPoint from './fixtures/view-golden-point-40-40.json';
import changeEnds from './fixtures/view-change-ends.json';
import thirdGame from './fixtures/view-third-game.json';
import finished from './fixtures/view-finished.json';
import tiebreak from './fixtures/view-tiebreak.json';
import timed from './fixtures/view-timed.json';
import superTiebreakFinished from './fixtures/view-super-tiebreak-finished.json';
import unlimited from './fixtures/view-unlimited.json';
import unlimitedEnded from './fixtures/view-unlimited-ended.json';

beforeAll(() => {
	const wasm = fileURLToPath(new URL('./wasm/padel_scoring_wasm_bg.wasm', import.meta.url));
	initEngineSync(readFileSync(wasm));
});

const withRevision = (view: MatchView, revision: number): MatchView => ({ ...view, revision });

function fakeStorage(init: Record<string, string> = {}): StorageLike & { data: Record<string, string> } {
	const data = { ...init };
	return {
		data,
		getItem: (k) => data[k] ?? null,
		setItem: (k, val) => void (data[k] = val),
		removeItem: (k) => void delete data[k]
	};
}

describe('latestView', () => {
	const base = v(onePoint);

	it('takes the first view', () => {
		expect(latestView(null, base)).toBe(base);
	});

	it('takes a newer revision and ignores an older one', () => {
		const newer = withRevision(base, base.revision + 1);
		expect(latestView(base, newer)).toBe(newer);
		expect(latestView(newer, base)).toBe(newer);
	});

	it('keeps the view in hand for the same revision', () => {
		const same = withRevision(base, base.revision);
		expect(latestView(base, same)).toBe(base);
	});
});

describe('ballPosition', () => {
	it('puts the ball on the server side of the serving team', () => {
		expect(ballPosition(fenceModel(v(newMatch)))).toEqual({ team: 'a', side: 'right' });
		expect(ballPosition(fenceModel(v(onePoint)))).toEqual({ team: 'a', side: 'left' });
		expect(ballPosition(fenceModel(v(changeEnds)))).toEqual({ team: 'b', side: 'right' });
	});

	it('centres the ball when the receiver chooses', () => {
		expect(ballPosition(fenceModel(v(goldenPoint)))).toEqual({ team: 'a', side: 'centre' });
	});

	it('has no ball once the match is over', () => {
		expect(ballPosition(fenceModel(v(finished)))).toBeNull();
	});
});

describe('changeEndsLine', () => {
	it('says who leads in the set', () => {
		const m = fenceModel(v(changeEnds));
		expect(changeEndsLine(m)).toBe('Change ends. Ana / Rui lead 1–0 in set 1.');
	});

	it('says who took the set when a new one starts', () => {
		const m = fenceModel(v(changeEnds));
		m.a.sets = [3, 0];
		m.b.sets = [6, 0];
		m.a.games = 0;
		m.b.games = 0;
		expect(changeEndsLine(m)).toBe('Change ends. João / Marta took set 1 6–3.');
	});

	it('uses the tie-break points in a tie-break', () => {
		const m = fenceModel(v(tiebreak));
		expect(changeEndsLine(m)).toBe('Change ends. Ana / Rui lead 2–1 in the tie-break.');
		m.b.points = '2';
		expect(changeEndsLine(m)).toBe('Change ends. 2–2 in the tie-break.');
	});

	it('has no set number in a timed match', () => {
		const m = fenceModel(v(timed));
		m.b.games = 2;
		expect(changeEndsLine(m)).toBe('Change ends. João / Marta lead 2–1.');
	});
});

describe('setsSummary', () => {
	it('lists the set scores with tie-break and super tie-break points', () => {
		expect(setsSummary(fenceModel(v(finished)))).toBe('6–0');
		expect(setsSummary(fenceModel(v(superTiebreakFinished)))).toBe('6–0, 0–6, 10–0');
		const tb = v(finished);
		const won: MatchView = {
			...tb,
			score: {
				...tb.score,
				sets: [
					{ a: 6, b: 7, tiebreak: [5, 7] },
					{ a: 6, b: 2, tiebreak: null }
				]
			}
		};
		expect(setsSummary(fenceModel(won))).toBe('6–7 (5), 6–2');
	});

	it('is empty for a match counted in games', () => {
		expect(setsSummary(fenceModel(v(timed)))).toBe('');
		expect(setsSummary(fenceModel(v(unlimitedEnded)))).toBe('');
	});
});

describe('ending an unlimited match', () => {
	const running = v(unlimited);

	it('is offered only on an unlimited match in progress with something in it', () => {
		expect(offersEnd(running)).toBe(true);
		expect(offersEnd({ ...running, locked: true })).toBe(false);
		expect(offersEnd({ ...running, events: [] })).toBe(false);
		expect(offersEnd(v(unlimitedEnded))).toBe(false);
		expect(offersEnd(v(onePoint))).toBe(false);
		expect(offersEnd(v(timed))).toBe(false);
	});

	it('previews a draw, and says the game in progress will not count', () => {
		expect(endPreview(running, replayLocal)).toEqual({
			result: strings.fence.draw,
			summary: '7–7',
			unfinished: true
		});
	});

	it('previews the winner and the games, warning only while a game has points', () => {
		const ended = v(unlimitedEnded);
		/** The recorded match as it stood after `count` of its points, before the end. */
		const after = (count: number) => {
			const events = ended.events.slice(0, count);
			const out = replayLocal(
				ended.format,
				ended.start,
				events.map((e) => e.event)
			);
			if (!('ok' in out)) throw new Error('replay');
			return endPreview({ ...ended, events, score: out.ok }, replayLocal);
		};
		const points = ended.events.length - 1;
		expect(after(points)).toEqual({ result: strings.fence.wins('Ana / Rui'), summary: '8–7', unfinished: true });
		// Two points earlier the fifteenth game had just been won.
		expect(after(points - 2)).toEqual({ result: strings.fence.wins('Ana / Rui'), summary: '8–7', unfinished: false });
	});

	it('says where the running count stands at a change of ends', () => {
		expect(changeEndsLine(fenceModel(running))).toBe(strings.changeEnds.level(7, 7));
	});

	it('has no preview without an engine that can score it', () => {
		expect(endPreview(running, null)).toBeNull();
		expect(
			endPreview(running, () => {
				throw new Error('not loaded');
			})
		).toBeNull();
		expect(endPreview(running, () => ({ err: { kind: 'bad_json', message: '' } }))).toBeNull();
	});
});

describe('layout', () => {
	it('defaults to auto and remembers a choice', () => {
		const st = fakeStorage();
		expect(loadLayout(st)).toBe('auto');
		saveLayout(st, 'board');
		expect(st.data[LAYOUT_KEY]).toBe('board');
		expect(loadLayout(st)).toBe('board');
		expect(loadLayout(fakeStorage({ [LAYOUT_KEY]: 'sideways' }))).toBe('auto');
	});

	it('cycles auto, court, board', () => {
		expect(nextLayout('auto')).toBe('court');
		expect(nextLayout('court')).toBe('board');
		expect(nextLayout('board')).toBe('auto');
	});

	it('survives a store that throws', () => {
		const bad: StorageLike = {
			getItem: () => {
				throw new Error('blocked');
			},
			setItem: () => {
				throw new Error('full');
			},
			removeItem: () => {
				throw new Error('blocked');
			}
		};
		expect(loadLayout(bad)).toBe('auto');
		expect(() => saveLayout(bad, 'court')).not.toThrow();
	});
});

describe('share links', () => {
	it('reads the spectator token from the fragment', () => {
		expect(spectatorFromHash('#v=abc_-9')).toBe('abc_-9');
		expect(spectatorFromHash('')).toBeNull();
		expect(spectatorFromHash('#x=1')).toBeNull();
		expect(spectatorFromHash('#v=')).toBeNull();
	});

	it('builds absolute scoring and viewing links', () => {
		expect(shareLinks('https://p.example', 'sc/1', 'sp')).toEqual({
			scoring: 'https://p.example/s/sc%2F1#v=sp',
			viewing: 'https://p.example/v/sp'
		});
		expect(shareLinks('https://p.example', 'sc', null)).toEqual({
			scoring: 'https://p.example/s/sc',
			viewing: null
		});
	});
});

describe('overlayTaps', () => {
	const view = v(onePoint);
	const r = view.revision;
	const point = (team: 'a' | 'b') => ({ kind: 'point' as const, team });
	const tap = (team: 'a' | 'b', base: number, sent: boolean) => ({
		intent: point(team),
		base,
		sent
	});

	it('lays every unsent tap over any view', () => {
		expect(overlayTaps(withRevision(view, r + 5), [tap('a', r, false), tap('b', r, false)])).toEqual([
			point('a'),
			point('b')
		]);
	});

	it('an echo of the head removes only the head', () => {
		const pending = [tap('a', r, true), tap('b', r, false)];
		expect(overlayTaps(view, pending)).toEqual([point('a'), point('b')]);
		expect(overlayTaps(withRevision(view, r + 1), pending)).toEqual([point('b')]);
	});

	it('ignores undos and keeps an end in its place', () => {
		const other = (kind: 'undo' | 'end') => ({ intent: { kind }, base: r, sent: false });
		expect(overlayTaps(view, [other('undo'), tap('b', r, false), other('end')])).toEqual([
			{ kind: 'point', team: 'b' },
			{ kind: 'end' }
		]);
	});
});

describe('locked note', () => {
	it('locked_dropped_note_counts_taps', () => {
		expect(strings.fence.lockedDropped(2)).toBe('The coordinator entered the result. 2 queued taps dropped.');
		expect(strings.fence.lockedDropped(1)).toBe('The coordinator entered the result. 1 queued tap dropped.');
	});
});
