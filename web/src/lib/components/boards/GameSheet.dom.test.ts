import { describe, expect, it, vi } from 'vitest';
vi.mock('$app/navigation', () => ({ goto: vi.fn(async () => {}) }));

import { goto } from '$app/navigation';
import { dayLabel, timeRange, timeText } from '#lib/dates.ts';
import { strings } from '#lib/strings.ts';
import { button, choose, click, field, hasButton, render, serve, settle, textOf, type Sent } from '#lib/test/dom.ts';
import type { BoardView, GameOut, PieceOut, RequestOut, StartPlayers } from '#lib/types.ts';
import GameSheet from './GameSheet.svelte';

const t = strings.gameSheet;
const tb = strings.boards;
const H = 3600;
const T0 = Date.UTC(2026, 10, 2) / 1000; // Monday 2026-11-02 00:00 UTC
/** Wednesday 20:00 UTC: game g1. */
const G = T0 + 2 * 86400 + 20 * H;
const GUESTS = new Set(['gus']);

const person = (id: string) => ({ user_id: id, name: id.toUpperCase(), guest: GUESTS.has(id) });

function game(id: string, start: number, players: string[], over: Partial<GameOut> = {}): GameOut {
	return {
		id,
		start,
		end: start + 1.5 * H,
		version: 3,
		moved: false,
		state: players.length === 4 ? 'full' : 'short',
		players: players.map(person),
		line: [],
		match_spectator_token: null,
		...over
	};
}

const piece = (user_id: string, start: number, end: number): PieceOut => ({ user_id, start, end, created_at: 0 });

/**
 * Ana's game g1 on Wednesday at 20:00, with Zoe and the guest Gus in line. Zoe plays g2 an hour
 * later and is free for g1; Ana is free for g2, so the two could swap.
 */
function view(over: Partial<BoardView> = {}, g1: Partial<GameOut> = {}): BoardView {
	const games = [
		game('g1', G, ['ana', 'rui', 'marta', 'joana'], { line: ['zoe', 'gus'], ...g1 }),
		game('g2', G + H, ['zoe', 'tom', 'eva', 'max'])
	];
	const ids = ['ana', 'rui', 'marta', 'joana', 'zoe', 'tom', 'eva', 'max', 'gus'];
	return {
		board: {
			id: 'b',
			token: 'tok',
			title: 'Thursday padel',
			place: null,
			time_zone: 'UTC',
			starts_at: T0,
			ends_at: T0 + 7 * 86400,
			creator_user_id: 'ana',
			creator_name: 'Ana',
			over: false,
			allow_guests: true
		},
		me: { user_id: 'ana', member: true, creator: true, guest: false },
		members: ids.map((id, i) => ({ ...person(id), joined_at: i })),
		pieces: [piece('zoe', G, G + 1.5 * H), piece('ana', G + H, G + 2.5 * H)],
		games,
		holds: [],
		requests: [],
		...over
	};
}

const request = (id: string, kind: RequestOut['kind'], from: string, game_id: string): RequestOut => ({
	id,
	kind,
	from: person(from),
	game_id,
	other_game_id: kind === 'swap' ? 'g2' : null,
	new_start: kind === 'time' ? G + 86400 : null,
	new_end: kind === 'time' ? G + 86400 + 1.5 * H : null,
	needs_my_answer: false
});

const when = (start: number, end: number) => `${dayLabel(start, 'UTC')} · ${timeRange(start, end, 'UTC')}`;

/** The sheet two hours before g1, with `run` calling each job at once. */
function sheet(opts: { view?: BoardView; now?: number; working?: boolean; game?: string } = {}) {
	const jobs: Promise<BoardView | null>[] = [];
	const onclose = vi.fn();
	const root = render(GameSheet, {
		view: opts.view ?? view(),
		gameId: opts.game ?? 'g1',
		token: 'tok',
		now: opts.now ?? G - 2 * H,
		zone: 'UTC',
		working: opts.working ?? false,
		run: (job: () => Promise<BoardView | null>) => void jobs.push(job()),
		onclose
	});
	return { root, jobs, onclose };
}

/** Answer every game call with the board, and a start with `started`. */
function server(started?: StartPlayers): Sent[] {
	return serve((path) => (path.endsWith('/start') ? [200, started] : [200, view()]));
}

const actionButtons = (root: HTMLElement) => [...root.querySelectorAll('.acts button')].map(textOf);
const listed = (root: HTMLElement, label: string) =>
	[...root.querySelectorAll(`ol[aria-label="${label}"] li`)].map(textOf);

describe('GameSheet', () => {
	it('shows the game, its players, its line and what a player can do', () => {
		const { root, onclose } = sheet();
		expect(textOf(root.querySelector('h2')!)).toBe(when(G, G + 1.5 * H));
		expect(textOf(root.querySelector('p.hint')!)).toBe(tb.gameState.full);
		expect(listed(root, t.playersLabel)).toEqual([`ANA (${t.you})`, 'RUI', 'MARTA', 'JOANA']);
		expect(listed(root, t.line)).toEqual(['ZOE', `GUS (${tb.guestMark})`]);
		expect(actionButtons(root)).toEqual([t.give, t.swap, t.time, t.leave]);
		expect(textOf(root)).toContain(t.leaveNote);
		expect(root.querySelector('a.secondary')).toBeNull();
		click(button(root, tb.closeGame));
		expect(onclose).toHaveBeenCalledTimes(1);
	});

	it('marks a moved game, links its match and notes the requests waiting on it', () => {
		const v = view(
			{ requests: [request('r1', 'swap', 'ana', 'g1'), request('r2', 'time', 'rui', 'g1')] },
			{
				moved: true,
				line: [],
				match_spectator_token: 'sp1',
				players: ['ana', 'rui', 'gus'].map(person),
				state: 'short'
			}
		);
		const { root } = sheet({ view: v });
		expect(root.querySelector('.badge.moved')?.getAttribute('title')).toBe(t.movedHint);
		expect(listed(root, t.playersLabel)).toEqual([`ANA (${t.you})`, 'RUI', `GUS (${tb.guestMark})`]);
		expect(textOf(root)).toContain(t.lineEmpty);
		expect([...root.querySelectorAll('[role="status"]')].map(textOf)).toEqual([t.asked.swap, t.asked.accepted]);
		expect(root.querySelector('a.secondary')?.getAttribute('href')).toBe('/v/sp1');
	});

	it('puts one space before each hint when a guest sees their own name', () => {
		const v = view(
			{ me: { user_id: 'gus', member: true, creator: false, guest: true } },
			{ players: ['ana', 'gus'].map(person) }
		);
		const { root } = sheet({ view: v });
		const items = [...root.querySelectorAll(`ol[aria-label="${t.playersLabel}"] li`)];
		// The raw text, not textOf, so a doubled or missing space shows.
		expect(items.map((li) => li.textContent?.trim())).toEqual(['ANA', `GUS (${tb.guestMark}) (${t.you})`]);
	});

	it('leaves and gives the place away with the version the player saw', async () => {
		const sent = server();
		const { root, jobs } = sheet();
		click(button(root, t.leave));
		click(button(root, t.give));
		await Promise.all(jobs);
		expect(sent.map((r) => [r.method, r.path, r.body])).toEqual([
			['POST', '/api/boards/tok/games/g1/leave', { version: 3 }],
			['POST', '/api/boards/tok/games/g1/give', { version: 3 }]
		]);
	});

	it('greys out what cannot work, with the reason, and every button while working', () => {
		// Nobody in line and no overlapping game: Give and Swap have no taker.
		const alone = view({ games: [game('g1', G, ['ana', 'rui', 'marta', 'joana'])] });
		const { root } = sheet({ view: alone });
		const give = button(root, t.give);
		expect(give.disabled).toBe(true);
		expect(textOf(root.querySelector(`#${give.getAttribute('aria-describedby')}`)!)).toBe(t.reasons.give);
		expect(button(root, t.swap).disabled).toBe(true);
		expect(button(root, t.leave).disabled).toBe(false);

		const busy = sheet({ working: true }).root;
		expect(actionButtons(busy)).toHaveLength(4);
		expect([...busy.querySelectorAll<HTMLButtonElement>('.acts button')].every((b) => b.disabled)).toBe(true);
	});

	it('asks a player of an overlapping game to swap', async () => {
		const sent = server();
		const { root, jobs } = sheet();
		const swap = button(root, t.swap);
		click(swap);
		expect(swap.getAttribute('aria-expanded')).toBe('true');
		const select = field<HTMLSelectElement>(root, t.swapPick);
		expect([...select.options].map(textOf)).toEqual([t.swapPlayer('ZOE', when(G + H, G + 2.5 * H))]);
		// Cancel closes the form; Swap opens it again.
		click(button(root, t.cancel));
		expect(root.querySelector('form')).toBeNull();
		click(swap);
		click(button(root, t.swapSend));
		await Promise.all(jobs);
		expect(sent).toEqual([
			{
				path: '/api/boards/tok/games/g1/swap',
				method: 'POST',
				body: { version: 3, other_game_id: 'g2', other_user_id: 'zoe' }
			}
		]);
		expect(root.querySelector('form')).toBeNull();
		expect(swap.getAttribute('aria-expanded')).toBe('false');
	});

	it('proposes a new time, or moves the game at once when the players agreed', async () => {
		const sent = server();
		const { root, jobs } = sheet();
		click(button(root, t.time));
		const start = field<HTMLSelectElement>(root, t.timeStart);
		// The first start is an hour from now, on the half hour.
		const first = G - H;
		expect(textOf(start.options[0])).toBe(`${dayLabel(first, 'UTC')} ${timeText(first, 'UTC')}`);
		expect(start.value).toBe(String(first));
		click(button(root, t.timeSend));
		await Promise.all(jobs);
		expect(sent.at(-1)?.body).toEqual({ version: 3, start: first, end: first + H, agreed: false });

		// 1 h 30 from the second start, agreed in the chat.
		click(button(root, t.time));
		const length = field<HTMLSelectElement>(root, t.timeLength);
		choose(length, '90');
		const second = Number(field<HTMLSelectElement>(root, t.timeStart).options[1].value);
		const pick = field<HTMLSelectElement>(root, t.timeStart);
		choose(pick, String(second));
		click(field(root, t.timeAgreed));
		expect(textOf(root)).toContain(t.timeAgreedHint);
		click(button(root, t.timeApply));
		await Promise.all(jobs);
		expect(sent.at(-1)).toEqual({
			path: '/api/boards/tok/games/g1/time',
			method: 'POST',
			body: { version: 3, start: second, end: second + 1.5 * H, agreed: true }
		});
		// The form closed and forgot the agreement.
		click(button(root, t.time));
		expect(field<HTMLInputElement>(root, t.timeAgreed).checked).toBe(false);
	});

	it('offers the open place of a short game to someone free then, and only to them', async () => {
		const sent = server();
		const short = (me: string) =>
			view(
				{ me: { user_id: me, member: true, creator: false, guest: false } },
				{ players: ['ana', 'rui', 'marta'].map(person), state: 'short' }
			);
		const free = sheet({ view: short('joana') });
		expect(actionButtons(free.root)).toEqual([t.take]);
		click(button(free.root, t.take));
		await Promise.all(free.jobs);
		expect(sent).toEqual([{ path: '/api/boards/tok/games/g1/take', method: 'POST', body: { version: 3 } }]);

		// Zoe plays g2 at that time.
		const busy = sheet({ view: short('zoe') }).root;
		expect(button(busy, t.take).disabled).toBe(true);
		expect(textOf(busy.querySelector('#why-take')!)).toBe(t.reasons.take);
	});

	it('starts the match and hands its players to New match', async () => {
		const started: StartPlayers = {
			players: [
				{ player_id: 'p1', name: 'Ana' },
				{ player_id: 'p2', name: 'Rui' }
			],
			format: null,
			from: { kind: 'game', id: 'g1' }
		};
		const sent = server(started);
		const { root, jobs } = sheet({ now: G - 600 });
		expect(actionButtons(root)).toEqual([t.start, t.give, t.swap, t.time, t.leave]);
		click(button(root, t.start));
		expect(await Promise.all(jobs)).toEqual([null]);
		expect(sent).toEqual([{ path: '/api/boards/tok/games/g1/start', method: 'POST', body: undefined }]);
		expect(goto).toHaveBeenCalledWith('/new/match?from=game%3Ag1');
		expect(JSON.parse(sessionStorage.getItem('padel-score:start:game:g1')!)).toEqual(started);
	});

	it('shows nothing for a game that is not on the board, and no actions once it is played', () => {
		expect(sheet({ game: 'nope' }).root.querySelector('section')).toBeNull();
		const played = sheet({ view: view({}, { state: 'played' }) }).root;
		expect(played.querySelector('.acts')).toBeNull();
		expect(hasButton(played, tb.closeGame)).toBe(true);
	});
});
