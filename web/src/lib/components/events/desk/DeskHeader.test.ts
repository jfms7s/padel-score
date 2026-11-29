// Server-rendered: the Start button's state and the hint under it come straight from the markup.
import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import { startBlocker } from '#lib/desk.ts';
import { strings } from '#lib/strings.ts';
import { teamCountHint } from '#lib/tournament.ts';
import type { CourtOut, EventDetail, EventStatus, EventTeam } from '#lib/types.ts';
import DeskHeader from './DeskHeader.svelte';

const t = strings.events;

function detail(status: EventStatus, teamCount: number, courts: number): EventDetail {
	return {
		event: {
			id: 'e1',
			name: 'Friday cup',
			kind: 'tournament',
			format: { sets: { sets: 'best_of_3', deuce: 'golden_point', deciding: 'super_tiebreak' } },
			settings: {},
			status,
			created_at: 0,
			started_at: null,
			finished_at: null,
			team_count: teamCount,
			court_count: courts,
			schedule: { starts_at: null, place: null, signups: 'off', min_teams: 0, max_teams: null },
			cancelled_at: null,
			signups_closed_at: null
		},
		spectator_token: 'SPEC',
		join_token: null,
		teams: Array.from({ length: teamCount }, (_, i) => ({
			id: `t${i}`,
			name: 'A / B',
			custom_name: null,
			players: [{ name: 'A' }, { name: 'B' }]
		})) as unknown as EventTeam[],
		courts: Array.from({ length: courts }, (_, i) => ({
			id: `c${i}`,
			name: `Court ${i + 1}`,
			position: i + 1
		})) as CourtOut[],
		matches: [],
		places: [],
		places_computed: false,
		kind_data: null
	} as unknown as EventDetail;
}

const body = (d: EventDetail, busy = false): string =>
	render(DeskHeader, {
		props: { detail: d, busy, copied: null, copyFailed: null, oncopy: () => {}, onstart: () => {}, onfinish: () => {} }
	}).body;
const startTag = (html: string): string => new RegExp(`<button[^>]*>(?=${t.start}</button>)`).exec(html)?.[0] ?? '';
const hintText = (html: string): string => /<p id="start-hint"[^>]*>([^<]*)<\/p>/.exec(html)?.[1] ?? '';
const disabled = (tag: string): boolean => /\sdisabled(=|\s|>)/.test(tag);

describe('DeskHeader Start', () => {
	it('is disabled with the team-count hint when 3 teams make no bracket', () => {
		const d = detail('setup', 3, 1);
		const html = body(d);
		const tag = startTag(html);
		expect(tag).not.toBe('');
		expect(disabled(tag)).toBe(true);
		expect(tag).toContain('aria-describedby="start-hint"');
		expect(hintText(html)).toBe('3 teams don’t make a bracket: add 1 team to make 4.');
		expect(hintText(html)).toBe(startBlocker(d));
		expect(hintText(html)).toBe(teamCountHint(3));
		expect(html).not.toContain(t.startHint);
	});

	it('is enabled with the plain hint when 4 teams make a bracket', () => {
		const html = body(detail('setup', 4, 1));
		const tag = startTag(html);
		expect(tag).not.toBe('');
		expect(disabled(tag)).toBe(false);
		expect(tag).toContain('aria-describedby="start-hint"');
		expect(hintText(html)).toBe(t.startHint);
	});

	it('is disabled while busy even with nothing blocking', () => {
		const html = body(detail('setup', 4, 1), true);
		expect(disabled(startTag(html))).toBe(true);
		expect(hintText(html)).toBe(t.startHint);
	});

	it('has no Start button or hint once running', () => {
		const html = body(detail('running', 4, 1));
		expect(html).not.toContain('id="start-hint"');
		expect(html).not.toContain(`>${t.start}</button>`);
	});
});
