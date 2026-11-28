// Server-rendered first paint of the week grid (no DOM is available, so the button press and
// the live-update unfold are not covered here). The server render is the wide layout.
import { render } from 'svelte/server';
import { describe, expect, it, vi } from 'vitest';
import { strings } from '#lib/strings.ts';
import type { BoardView } from '#lib/types.ts';
import WeekGrid from './WeekGrid.svelte';

vi.mock('#lib/dates.ts', async (original) => ({
	...(await original<typeof import('#lib/dates.ts')>()),
	browserTimeZone: () => 'UTC'
}));

const t = strings.boards;
const H = 3600;
const DAY0 = Date.UTC(2026, 10, 2) / 1000;

const view = (hours: [number, number][]): BoardView => ({
	board: {
		id: 'b',
		token: 't',
		title: 'Thursday padel',
		place: null,
		time_zone: 'UTC',
		starts_at: DAY0,
		ends_at: DAY0 + 7 * 24 * H,
		creator_user_id: 'u1',
		creator_name: 'Ana',
		over: false,
		allow_guests: false
	},
	me: null,
	members: [{ user_id: 'u1', name: 'Ana', guest: false, joined_at: 0 }],
	pieces: hours.map(([a, b]) => ({ user_id: 'u1', start: DAY0 + a * H, end: DAY0 + b * H, created_at: 0 })),
	games: [],
	requests: []
});

const html = (v: BoardView) =>
	render(WeekGrid, { props: { view: v, me: 'u1', readonly: false, onadd() {}, onremove() {}, ongame() {} } }).body;
const hasCell = (body: string, hour: number) => body.includes(`data-t="${DAY0 + hour * H}"`);
const mineStyles = (body: string) =>
	[...body.matchAll(/class="mine[^"]*"[^>]*style="([^"]*)"/g)].map((m) => m[1] ?? '');

describe('WeekGrid early hours', () => {
	it('folds 00:00-07:00 when nothing is painted there', () => {
		const body = html(view([]));
		expect(body).toContain(t.earlierHours);
		expect(body).toContain('aria-expanded="false"');
		expect(hasCell(body, 0)).toBe(false);
		expect(hasCell(body, 6.5)).toBe(false);
		expect(hasCell(body, 7)).toBe(true);
	});

	it('starts unfolded when a piece is before 07:00', () => {
		const body = html(view([[6, 8]]));
		expect(body).toContain(t.hideEarlierHours);
		expect(body).toContain('aria-expanded="true"');
		expect(hasCell(body, 0)).toBe(true);
		expect(hasCell(body, 6.5)).toBe(true);
	});

	it('places a 19:00 piece 14 lines earlier folded than unfolded (wide: columns)', () => {
		expect(mineStyles(html(view([[19, 20]])))).toEqual([
			expect.stringContaining(`grid-column: ${19 * 2 - 14 + 2} / span 2`)
		]);
		// A second piece before 07:00 unfolds the grid.
		const unfolded = mineStyles(
			html(
				view([
					[19, 20],
					[5, 6]
				])
			)
		);
		expect(unfolded[1]).toContain(`grid-column: ${19 * 2 + 2} / span 2`);
	});
});
