import { describe, expect, it } from 'vitest';
import { strings } from '#lib/strings.ts';
import { button, click, hasButton, render, serve, settle, textOf, type Sent } from '#lib/test/dom.ts';
import type { BracketNode, TournamentData } from '#lib/tournament.ts';
import type { EventDetail, EventMatch, EventStatus, EventTeam } from '#lib/types.ts';
import TournamentPanel from './TournamentPanel.svelte';

const t = strings.tournament;
const ev = strings.events;

const team = (id: string, name: string): EventTeam => {
	const [a = '', b = ''] = name.split(' / ');
	return {
		id,
		name,
		custom_name: null,
		players: [
			{ id: `${id}-0`, name: a },
			{ id: `${id}-1`, name: b }
		]
	};
};
const TEAMS = [team('t1', 'Ana / Rui'), team('t2', 'Bea / Tom'), team('t3', 'Eva / Max'), team('t4', 'Ines / Luis')];

const node = (place_from: number, size: number, idx: number, label: string, over: Partial<BracketNode> = {}) =>
	({
		place_from,
		size,
		idx,
		label,
		teams: [null, null],
		from: [null, null],
		match_id: null,
		held: false,
		...over
	}) as BracketNode;

const match = (id: string, label: string, a: string, b: string, over: Partial<EventMatch> = {}) =>
	({
		id,
		label,
		ordinal: 1,
		team_a: a,
		team_b: b,
		court_id: null,
		state: 'waiting',
		locked: false,
		winner: null,
		result: null,
		live: null,
		scorer_token: `sc-${id}`,
		spectator_token: `sp-${id}`,
		...over
	}) as EventMatch;

/**
 * Four teams: semi-final 1 was played and its result is held (the final started meanwhile),
 * semi-final 2 waits for a court, and court 1 is free.
 */
const BRACKET: TournamentData = {
	full_placement: false,
	teams: 4,
	can_redraw: true,
	places: null,
	nodes: [
		node(1, 4, 0, 'Semi-final 1', {
			teams: ['t1', 't2'],
			match_id: 'm1',
			held: true,
			replay_discards: ['Final']
		}),
		node(1, 4, 1, 'Semi-final 2', { teams: ['t3', 't4'], match_id: 'm2' }),
		node(1, 2, 0, 'Final', { match_id: 'm3' }),
		node(3, 2, 0, '3rd place')
	]
};

const MATCHES = [
	match('m1', 'Semi-final 1', 't1', 't2', { state: 'finished', winner: 'a' }),
	match('m2', 'Semi-final 2', 't3', 't4'),
	match('m3', 'Final', 't1', 't3', { state: 'live', court_id: 'c2' })
];

const COURTS = [
	{ id: 'c1', name: 'Court 1', position: 1, current: null, queue: [] },
	{ id: 'c2', name: 'Court 2', position: 2, current: 'm3', queue: [] }
];

function event(status: EventStatus, over: Partial<EventDetail> = {}): EventDetail {
	return {
		event: { id: 'e1', kind: 'tournament', status, settings: { full_placement: false } },
		teams: TEAMS,
		courts: COURTS,
		matches: MATCHES,
		kind_data: status === 'setup' ? null : BRACKET,
		...over
	} as unknown as EventDetail;
}

function panel(e: EventDetail, audience: 'coordinator' | 'spectator' = 'coordinator', fail?: [number, unknown]) {
	const sent: Sent[] = serve(() => fail ?? [200, e]);
	const root = render(TournamentPanel, { event: e, audience });
	return { root, sent };
}

const posts = (sent: Sent[]) => sent.map((r) => [r.method, r.path, r.body]);

describe('TournamentPanel', () => {
	it('in setup, switches "Losers keep playing" and says what the team count makes', async () => {
		const { root, sent } = panel(event('setup', { teams: TEAMS.slice(0, 3) }));
		expect(textOf(root.querySelector('h2')!)).toBe(t.settingsHeading);
		expect(textOf(root)).toContain(t.fullPlacementState(false));
		expect(textOf(root)).toContain(t.fullPlacementOff);
		expect(textOf(root)).toContain(t.teamCountHint(3, null, 4));
		click(button(root, t.change));
		expect(button(root, t.saving).disabled).toBe(true);
		await settle();
		expect(posts(sent)).toEqual([['PATCH', '/api/events/e1', { settings: { full_placement: true } }]]);
	});

	it('in setup, shows a spectator nothing and the coordinator a failed save', async () => {
		expect(panel(event('setup'), 'spectator').root.querySelector('section')).toBeNull();
		const { root } = panel(event('setup'), 'coordinator', [500, { error: 'internal' }]);
		expect(textOf(root)).toContain(t.teamCounts);
		click(button(root, t.change));
		await settle();
		expect(textOf(root.querySelector('[role="alert"]')!)).toBe(strings.serverError(500));
	});

	it('shows a spectator the bracket by round, and no controls', () => {
		const { root } = panel(event('running'), 'spectator');
		expect(textOf(root.querySelector('h2')!)).toBe(t.bracket);
		expect(textOf(root.querySelector('p.hint')!)).toBe(t.teamsAndCourts(4, 2));
		expect([...root.querySelectorAll('h4')].map(textOf)).toEqual([t.semiFinals, t.finalAndThird]);
		// The held result is marked on its match, without the coordinator's card.
		expect(textOf(root.querySelector('a.match.held')!)).toContain(t.held);
		expect(root.querySelector('div.held[role="group"]')).toBeNull();
		expect(root.querySelectorAll('button')).toHaveLength(0);
	});

	it('lets the coordinator replay or keep a held result, after a confirm for Replay', async () => {
		const { root, sent } = panel(event('running'));
		const held = root.querySelector('div.held[role="group"]')!;
		expect(held.getAttribute('aria-label')).toBe('Semi-final 1');
		// The final has started: the warning names it.
		expect(textOf(held.querySelector('.warn')!)).toBe(t.heldWarning('Semi-final 1', 'Final'));
		click(button(held, t.replay));
		expect(textOf(held.querySelector('.confirm p')!)).toBe(t.replayDiscards(['Final']));
		click(button(held, ev.cancel));
		expect(held.querySelector('.confirm')).toBeNull();
		click(button(held, t.replay));
		click(button(held, ev.confirm));
		await settle();
		click(button(held, t.keep));
		await settle();
		expect(posts(sent)).toEqual([
			['POST', '/api/events/e1/bracket/decisions/m1', { choice: 'replay' }],
			['POST', '/api/events/e1/bracket/decisions/m1', { choice: 'keep' }]
		]);
		expect(textOf(held)).toContain(t.keepNote('Semi-final 1'));
	});

	it('fills the free courts and redraws after a confirm', async () => {
		const { root, sent } = panel(event('running'));
		expect(textOf(root)).toContain(t.redrawHint);
		click(button(root, t.fillCourts));
		await settle();
		click(button(root, t.redraw));
		expect(textOf(root.querySelector('[aria-label="Redraw"] p')!)).toBe(t.redrawConfirm);
		expect(textOf(root)).not.toContain(t.redrawHint);
		click(button(root, ev.cancel));
		click(button(root, t.redraw));
		click(button(root.querySelector('[aria-label="Redraw"]')!, ev.confirm));
		await settle();
		expect(posts(sent)).toEqual([
			['POST', '/api/events/e1/bracket/fill-courts', undefined],
			['POST', '/api/events/e1/bracket/redraw', undefined]
		]);
		// Done: the confirm closed.
		expect(root.querySelector('[aria-label="Redraw"]')).toBeNull();
	});

	it('says why a redraw failed', async () => {
		const { root } = panel(event('running'), 'coordinator', [409, { error: 'play_started' }]);
		click(button(root, t.redraw));
		click(button(root.querySelector('[aria-label="Redraw"]')!, ev.confirm));
		await settle();
		expect(textOf(root.querySelector('[role="alert"]')!)).toBe(ev.errors.play_started);
	});

	it('once finished, offers only Keep on a held result and no bracket controls', () => {
		const { root } = panel(event('finished'));
		const held = root.querySelector('div.held[role="group"]')!;
		expect(textOf(held)).toContain(t.heldFinished);
		expect(hasButton(held, t.replay)).toBe(false);
		expect(hasButton(held, t.keep)).toBe(true);
		expect(hasButton(root, t.redraw)).toBe(false);
		expect(hasButton(root, t.fillCourts)).toBe(false);
	});
});
