import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '#lib/api.ts';
import { strings } from '#lib/strings.ts';
import { button, click, field, hasButton, press, render, settle, textOf, type } from '#lib/testing/dom.ts';
import type { EventTeam, EventViewCourt, EventViewMatch, Format, TypedScore } from '#lib/types.ts';
import MatchList from './MatchList.svelte';

const te = strings.events;
const t = strings.desk;
const ONE_SET: Format = { sets: { deuce: 'advantage', sets: 'one', deciding: 'full_set' } };
const TIMED: Format = { timed: { deuce: 'golden_point', draws_allowed: false } };

const team = (id: string, a: string, b: string): EventTeam => ({
	id,
	name: `${a} / ${b}`,
	custom_name: null,
	players: [
		{ id: `${id}-0`, name: a },
		{ id: `${id}-1`, name: b }
	]
});
const teams = [team('t1', 'Ana', 'Marta'), team('t2', 'Rui', 'Joao')];
const courts: EventViewCourt[] = [{ id: 'c1', name: 'Court 1' } as EventViewCourt];

const match = (id: string, extra: Partial<EventViewMatch> = {}): EventViewMatch => ({
	id,
	label: `Match ${id}`,
	ordinal: 1,
	team_a: 't1',
	team_b: 't2',
	court_id: null,
	state: 'waiting',
	locked: false,
	winner: null,
	result: null,
	live: null,
	spectator_token: `sp-${id}`,
	...extra
});

const finished = match('3', {
	state: 'finished',
	winner: 'a',
	locked: true,
	result: {
		sets: [{ a: 6, b: 4, tiebreak: null }],
		games: [6, 4],
		regulation_games: [6, 4],
		overtime: false,
		timed: false
	}
});

type Save = (m: EventViewMatch, score: TypedScore, clientId: string) => Promise<void>;

function list(opts: { mode: 'view' | 'entry' | 'manage'; format?: Format; onsave?: Save; onmove?: () => void }) {
	return render(MatchList, {
		matches: [match('1', { court_id: 'c1', state: 'live' }), match('2'), finished],
		courts,
		teams,
		format: opts.format ?? ONE_SET,
		mode: opts.mode,
		onsave: opts.onsave,
		onmove: opts.onmove
	});
}

const headings = (root: HTMLElement) => [...root.querySelectorAll('h3')].map(textOf);

describe('MatchList', () => {
	it('groups the matches and reads each row out for a spectator', () => {
		const root = list({ mode: 'view' });
		expect(headings(root)).toEqual([t.onCourt, t.waiting, t.finishedGroup]);
		const rows = [...root.querySelectorAll('li')].map((li) => textOf(li.querySelector('.row-main')!));
		expect(rows).toEqual([
			`Match 1 · Court 1 Ana / Marta v Rui / Joao ${te.matchState.live}`,
			`Match 2 Ana / Marta v Rui / Joao ${t.nextFree}`,
			// The spectator does not see who typed the result.
			`Match 3 Ana / Marta v Rui / Joao ${te.sheet.winner('Ana / Marta')} 6-4`
		]);
		// Read-only: no row buttons and no key help, but a View link per match.
		expect(root.querySelectorAll('button')).toHaveLength(0);
		expect(root.querySelector('.keys')).toBeNull();
		expect([...root.querySelectorAll('a.view')].map((a) => a.getAttribute('href'))).toEqual([
			'/v/sp-1',
			'/v/sp-2',
			'/v/sp-3'
		]);
	});

	it('shows the coordinator which results they typed, and moves a match to a court', () => {
		const onmove = vi.fn();
		const root = list({ mode: 'manage', onsave: async () => {}, onmove });
		expect(textOf(root)).toContain(`${te.sheet.winner('Ana / Marta')} · ${te.enteredByYou}`);
		// A court select on each unfinished match only.
		const selects = root.querySelectorAll('select');
		expect(selects).toHaveLength(2);
		selects[1].value = 'c1';
		selects[1].dispatchEvent(new Event('change', { bubbles: true }));
		expect(onmove).toHaveBeenCalledWith(expect.objectContaining({ id: '2' }), 'c1');
	});

	it('saves a typed result and moves on to the next unfinished match', async () => {
		const onsave = vi.fn<Save>(async () => {});
		const root = list({ mode: 'entry', onsave });
		expect(root.querySelector('a.view')).toBeNull();
		click(root.querySelectorAll('button.row-main')[0]);
		const input = field(root, t.typeResult('Match 1'));
		type(input, '6-3');
		press(input, 'Enter');
		await settle();
		expect(onsave).toHaveBeenCalledTimes(1);
		const [m, score, clientId] = onsave.mock.calls[0];
		expect(m.id).toBe('1');
		expect(score).toEqual({ sets: [{ a: 6, b: 3, tiebreak: null }] });
		expect(clientId).toMatch(/.+/);
		// The field moved on to match 2, empty.
		const next = field(root, t.typeResult('Match 2'));
		expect(next.value).toBe('');
	});

	it('explains a score it cannot read, and a refusal from the server, in place', async () => {
		const onsave = vi.fn<Save>(async () => {
			throw new ApiError(409, 'locked', 'locked');
		});
		const root = list({ mode: 'entry', onsave });
		click(root.querySelectorAll('button.row-main')[1]);
		const input = field(root, t.typeResult('Match 2'));
		type(input, 'six love');
		press(input, 'Enter');
		expect(textOf(root.querySelector('[role="alert"]')!)).toBe(te.parsed.syntax);
		expect(onsave).not.toHaveBeenCalled();
		// Typing again clears the message.
		type(input, '6-0');
		expect(root.querySelector('[role="alert"]')).toBeNull();
		press(input, 'Enter');
		await settle();
		expect(textOf(root.querySelector('[role="alert"]')!)).toBe(te.sheet.locked);
		// Esc closes the field.
		press(input, 'Escape');
		await settle();
		expect(root.querySelector('input.result')).toBeNull();
	});

	it('asks who won the overtime game of a level timed score', async () => {
		const onsave = vi.fn<Save>(async () => {});
		const root = list({ mode: 'entry', format: TIMED, onsave });
		click(root.querySelectorAll('button.row-main')[1]);
		const input = field(root, t.typeResult('Match 2'));
		type(input, '4-4');
		press(input, 'Enter');
		expect(textOf(root.querySelector('.overtime p')!)).toBe(te.sheet.overtime);
		expect(onsave).not.toHaveBeenCalled();
		click(button(root, te.sheet.overtimeWon('Rui / Joao')));
		await settle();
		expect(onsave).toHaveBeenCalledTimes(1);
		expect(onsave.mock.calls[0][1]).toEqual({ timed: { a: 4, b: 4, overtime_winner: 'b' } });
	});

	it('opens the first unfinished match on `/` and moves between rows with the arrows', () => {
		const root = list({ mode: 'entry', onsave: async () => {} });
		const rows = root.querySelectorAll<HTMLButtonElement>('button.row-main');
		rows[0].focus();
		press(rows[0], 'ArrowDown');
		expect(document.activeElement).toBe(rows[1]);
		press(rows[1], 'ArrowUp');
		expect(document.activeElement).toBe(rows[0]);
		press(root.querySelector('.matches')!, '/');
		expect(field(root, t.typeResult('Match 1'))).toBeTruthy();
		expect(hasButton(root, te.sheet.overtimeWon('Ana / Marta'))).toBe(false);
	});
});
