// The week grid's presses: taps, drags, keys and the trim sheet (WeekGrid.test.ts covers the
// server-rendered first paint). happy-dom lays nothing out, so the grid is in its narrow,
// days-across layout here.
import { flushSync } from 'svelte';
import { describe, expect, it, vi } from 'vitest';
vi.mock('#lib/dates.ts', async (original) => ({
	...(await original<typeof import('#lib/dates.ts')>()),
	browserTimeZone: () => 'UTC'
}));

import { dayLabel, timeRange, timeText } from '#lib/dates.ts';
import { strings } from '#lib/strings.ts';
import { button, choose, click, field, hasButton, press, render, textOf } from '#lib/test/dom.ts';
import type { BoardView, GameOut } from '#lib/types.ts';
import WeekGrid from './WeekGrid.svelte';

const t = strings.boards;
const H = 3600;
const DAY0 = Date.UTC(2026, 10, 2) / 1000; // Monday
const at = (day: number, hour: number) => DAY0 + day * 86400 + hour * H;

const game: GameOut = {
	id: 'g1',
	start: at(1, 20),
	end: at(1, 21.5),
	version: 1,
	moved: false,
	state: 'short',
	players: [{ user_id: 'u2', name: 'Rui', guest: false }],
	line: [],
	match_spectator_token: null
};

/** Ana (me) is free on Monday 19-21, Rui 18-22 and the guest Gus 19-20; Rui has a game on Tuesday. */
const VIEW: BoardView = {
	board: {
		id: 'b',
		token: 't',
		title: 'Thursday padel',
		place: null,
		time_zone: 'UTC',
		starts_at: DAY0,
		ends_at: DAY0 + 7 * 86400,
		creator_user_id: 'u1',
		creator_name: 'Ana',
		over: false,
		allow_guests: true
	},
	me: { user_id: 'u1', member: true, creator: true, guest: false },
	members: [
		{ user_id: 'u1', name: 'Ana', guest: false, joined_at: 0 },
		{ user_id: 'u2', name: 'Rui', guest: false, joined_at: 1 },
		{ user_id: 'g', name: 'Gus', guest: true, joined_at: 2 }
	],
	pieces: [
		{ user_id: 'u1', start: at(0, 19), end: at(0, 21), created_at: 0 },
		{ user_id: 'u2', start: at(0, 18), end: at(0, 22), created_at: 1 },
		{ user_id: 'g', start: at(0, 19), end: at(0, 20), created_at: 2 }
	],
	games: [game],
	holds: [],
	requests: []
};

function grid(readonly = false) {
	const calls = { onadd: vi.fn(), onremove: vi.fn(), ongame: vi.fn() };
	const root = render(WeekGrid, { view: VIEW, me: 'u1', readonly, ...calls });
	return { root, ...calls };
}

const cell = (root: HTMLElement, secs: number) => root.querySelector<HTMLButtonElement>(`[data-t="${secs}"]`)!;
const when = (secs: number) => `${dayLabel(secs, 'UTC')} ${timeText(secs, 'UTC')}`;
const rangeText = (start: number, end: number) => `${dayLabel(start, 'UTC')} ${timeRange(start, end, 'UTC')}`;
const freeList = (root: HTMLElement) => [...root.querySelectorAll('.free li')].map(textOf);

function pointer(type: string, el: Element, init: PointerEventInit = {}) {
	el.dispatchEvent(new PointerEvent(type, { bubbles: true, button: 0, pointerId: 1, pointerType: 'mouse', ...init }));
	flushSync();
}

describe('WeekGrid presses', () => {
	it('shows who is free at a tapped half hour, then adds the range to a second tap', () => {
		const { root, onadd } = grid();
		expect(textOf(root.querySelector('p.hint')!)).toBe(t.gridHint);
		expect(cell(root, at(0, 19)).getAttribute('aria-label')).toBe(t.cellLabel(when(at(0, 19)), 2));
		// A keyboard press is a click with no pointer.
		click(cell(root, at(0, 19.5)));
		expect(cell(root, at(0, 19.5)).getAttribute('aria-pressed')).toBe('true');
		expect(textOf(root.querySelector('.free h3')!)).toBe(t.freeAt(when(at(0, 19.5))));
		// Svelte trims the space at the start of the "(you)" and "(guest)" spans.
		expect(freeList(root)).toEqual([`Ana(${t.you})`, 'Rui', `Gus(${t.guestMark})`]);
		expect(textOf(root)).toContain(t.tapAnother);
		click(cell(root, at(0, 17)));
		expect(onadd).toHaveBeenCalledWith(at(0, 17), at(0, 20));
		expect(root.querySelector('.free h3')).toBeNull();
	});

	it('says when nobody is free, and lets go of the half hour on a second tap or Escape', () => {
		const { root, onadd } = grid();
		// Rui is in his game on Tuesday at 20:00.
		click(cell(root, at(1, 20)));
		expect(textOf(root.querySelector('.free')!)).toContain(t.nobodyFree);
		click(cell(root, at(1, 20)));
		expect(root.querySelector('.free h3')).toBeNull();
		click(cell(root, at(1, 20)));
		press(document.body, 'Escape');
		expect(root.querySelector('.free h3')).toBeNull();
		// A tap on another day starts over there instead of adding.
		click(cell(root, at(1, 20)));
		click(cell(root, at(2, 20)));
		expect(onadd).not.toHaveBeenCalled();
		expect(textOf(root.querySelector('.free h3')!)).toBe(t.freeAt(when(at(2, 20))));
	});

	it('adds the range dragged over with a mouse, and taps on a press that did not move', () => {
		const { root, onadd } = grid();
		const from = cell(root, at(3, 18));
		const to = cell(root, at(3, 19.5));
		document.elementsFromPoint = () => [to];
		pointer('pointerdown', from);
		pointer('pointermove', from, { clientX: 50, clientY: 80 });
		expect(to.classList.contains('pending')).toBe(true);
		expect(cell(root, at(3, 19)).classList.contains('pending')).toBe(true);
		pointer('pointerup', to);
		expect(onadd).toHaveBeenCalledWith(at(3, 18), at(3, 20));
		expect(root.querySelector('.pending')).toBeNull();

		pointer('pointerdown', from);
		pointer('pointerup', from);
		expect(from.getAttribute('aria-pressed')).toBe('true');
	});

	it('scrolls with a finger that moves, and drags only after a long press', () => {
		vi.useFakeTimers();
		try {
			const { root, onadd } = grid();
			const from = cell(root, at(4, 18));
			const to = cell(root, at(4, 19));
			document.elementsFromPoint = () => [to];
			// Moved before the long press: a scroll, nothing happens.
			pointer('pointerdown', from, { pointerType: 'touch', clientX: 0, clientY: 0 });
			pointer('pointermove', from, { pointerType: 'touch', clientX: 0, clientY: 40 });
			pointer('pointerup', from, { pointerType: 'touch' });
			expect(from.getAttribute('aria-pressed')).toBe('false');

			pointer('pointerdown', from, { pointerType: 'touch', clientX: 0, clientY: 0 });
			vi.advanceTimersByTime(350);
			pointer('pointermove', from, { pointerType: 'touch', clientX: 0, clientY: 40 });
			pointer('pointerup', to, { pointerType: 'touch' });
			expect(onadd).toHaveBeenCalledWith(at(4, 18), at(4, 19.5));
		} finally {
			vi.useRealTimers();
		}
	});

	it('moves the focus between half hours and days with the arrow keys', async () => {
		const { root } = grid();
		const start = cell(root, at(0, 19));
		start.focus();
		press(start, 'ArrowDown');
		await Promise.resolve();
		expect(document.activeElement).toBe(cell(root, at(0, 19.5)));
		press(document.activeElement!, 'ArrowRight');
		await Promise.resolve();
		expect(document.activeElement).toBe(cell(root, at(1, 19.5)));
		expect(cell(root, at(1, 19.5)).tabIndex).toBe(0);
		expect(start.tabIndex).toBe(-1);
	});

	it('trims a range of mine from either end, or removes it', () => {
		const { root, onremove } = grid();
		const range = rangeText(at(0, 19), at(0, 21));
		click(button(root, t.editRange(range)));
		const dialog = root.ownerDocument.querySelector('dialog')!;
		expect(dialog.open).toBe(true);
		const from = field<HTMLSelectElement>(dialog, t.trimFrom);
		expect([...from.options].map(textOf)).toEqual([19, 19.5, 20, 20.5].map((h) => when(at(0, h))));
		choose(from, String(at(0, 20)));
		const to = field<HTMLSelectElement>(dialog, t.trimTo);
		expect([...to.options].map((o) => Number(o.value))).toEqual([at(0, 20.5), at(0, 21)]);
		choose(to, String(at(0, 20.5)));
		click(button(dialog, t.save));
		expect(onremove.mock.calls).toEqual([
			[at(0, 19), at(0, 20)],
			[at(0, 20.5), at(0, 21)]
		]);
		expect(dialog.open).toBe(false);

		onremove.mockClear();
		click(button(root, t.editRange(range)));
		click(button(dialog, t.trimRemove));
		click(button(root, t.removeRange(range)));
		expect(onremove.mock.calls).toEqual([
			[at(0, 19), at(0, 21)],
			[at(0, 19), at(0, 21)]
		]);
	});

	it('opens a game, and unfolds the early hours on the button', () => {
		const { root, ongame } = grid();
		click(button(root, t.gameLabel(rangeText(game.start, game.end), t.gameState.short)));
		expect(ongame).toHaveBeenCalledWith('g1');
		expect(cell(root, at(0, 6))).toBeNull();
		click(button(root, t.earlierHours));
		expect(cell(root, at(0, 6))).not.toBeNull();
		click(button(root, t.hideEarlierHours));
		expect(cell(root, at(0, 6))).toBeNull();
	});

	it('read only: shows my ranges as text and never adds', () => {
		const { root, onadd } = grid(true);
		expect(root.querySelector('p.hint')).toBeNull();
		expect(hasButton(root, t.editRange(rangeText(at(0, 19), at(0, 21))))).toBe(false);
		expect(textOf(root.querySelector('.mine')!)).toBe(timeRange(at(0, 19), at(0, 21), 'UTC'));
		click(cell(root, at(0, 19)));
		click(cell(root, at(0, 20)));
		expect(onadd).not.toHaveBeenCalled();
		expect(root.querySelector('.free')?.textContent).not.toContain(t.tapAnother);
	});
});
