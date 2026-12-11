import { flushSync } from 'svelte';
import { describe, expect, it, vi } from 'vitest';
import { strings } from '#lib/strings.ts';
import { button, click, field, hasButton, render, textOf, type } from '#lib/testing/dom.ts';
import type { EventDetail, EventStatus, EventTeam, Player } from '#lib/types.ts';
import TeamsTab from './TeamsTab.svelte';

const t = strings.events;

const team = (id: string, a: string, b: string, custom_name: string | null = null): EventTeam => ({
	id,
	name: custom_name ?? `${a} / ${b}`,
	custom_name,
	players: [
		{ id: `${id}-0`, name: a },
		{ id: `${id}-1`, name: b }
	]
});

const player = (id: string, name: string): Player => ({
	id,
	name,
	archived: false,
	created_at: 0,
	record: { wins: 0, losses: 0, draws: 0 },
	link: null,
	pending_claims: 0
});

const detail = (status: EventStatus, teams: EventTeam[]): EventDetail =>
	({
		event: { id: 'e1', kind: 'non_stop', status },
		teams,
		courts: [],
		matches: []
	}) as unknown as EventDetail;

function tab(
	opts: { status?: EventStatus; teams?: EventTeam[]; players?: Player[] | null; playersFailed?: boolean } = {}
) {
	const calls = {
		onfail: vi.fn(),
		onadd: vi.fn(),
		onrename: vi.fn(),
		onremove: vi.fn(),
		onplayer: vi.fn()
	};
	const root = render(TeamsTab, {
		detail: detail(opts.status ?? 'setup', opts.teams ?? [team('t1', 'Ana', 'Marta', 'Smash')]),
		players: opts.players === undefined ? [player('p1', 'Rui'), player('p2', 'Joao')] : opts.players,
		playersFailed: opts.playersFailed ?? false,
		busy: false,
		failure: undefined,
		...calls
	});
	return { root, ...calls };
}

/** Pick `name` in the picker labelled `label`. */
function pick(root: HTMLElement, label: string, name: string) {
	type(field(root, label), name);
	click([...root.querySelectorAll('[role="option"]')].find((o) => textOf(o).startsWith(name))!);
}

describe('TeamsTab', () => {
	it('lists the teams, with the players under a custom name', () => {
		const { root } = tab({ teams: [team('t1', 'Ana', 'Marta', 'Smash'), team('t2', 'Rui', 'Joao')] });
		expect([...root.querySelectorAll('li.row .what')].map(textOf)).toEqual(['Smash Ana / Marta', 'Rui / Joao']);
		expect(hasButton(root, t.removeLabel('Smash'))).toBe(true);
	});

	it('says when there are no teams, and offers no changes once finished', () => {
		expect(textOf(tab({ teams: [] }).root)).toContain(t.noTeams);
		const { root } = tab({ status: 'finished' });
		expect(root.querySelectorAll('button')).toHaveLength(0);
		expect(root.querySelector('form')).toBeNull();
	});

	it('keeps rename but not remove or the add form while running', () => {
		const { root } = tab({ status: 'running' });
		expect(hasButton(root, t.renameLabel('Smash'))).toBe(true);
		expect(hasButton(root, t.removeLabel('Smash'))).toBe(false);
		expect(root.querySelector('.add-team')).toBeNull();
	});

	it('renames a team and removes one', () => {
		const { root, onrename, onremove, onfail } = tab();
		click(button(root, t.renameLabel('Smash')));
		expect(onfail).toHaveBeenCalledWith(null);
		const input = field(root, t.newTeamName('Smash'));
		expect(input.value).toBe('Smash');
		type(input, '  Lobs ');
		root.querySelector<HTMLFormElement>('form.inline')!.requestSubmit();
		expect(onrename).toHaveBeenCalledWith(expect.objectContaining({ id: 't1' }), 'Lobs', expect.any(Function));
		// The page calls `done` once saved: the field closes.
		onrename.mock.calls[0][2]();
		flushSync();
		expect(root.querySelector('form.inline')).toBeNull();
		click(button(root, t.removeLabel('Smash')));
		expect(onremove).toHaveBeenCalledWith(expect.objectContaining({ id: 't1' }));
	});

	it('adds a team of two picked players, and asks for two different ones', () => {
		const { root, onadd, onfail } = tab();
		const form = root.querySelector<HTMLFormElement>('form.add-team')!;
		form.requestSubmit();
		expect(onfail).toHaveBeenLastCalledWith(t.pickBoth);
		pick(root, t.teamPlayer(1), 'Rui');
		pick(root, t.teamPlayer(2), 'Joao');
		type(field(root, t.teamName), ' Net ');
		form.requestSubmit();
		expect(onadd).toHaveBeenCalledWith(['p1', 'p2'], 'Net', expect.any(Function));
		onadd.mock.calls[0][2]();
		flushSync();
		expect(field(root, t.teamPlayer(1)).value).toBe('');
		expect(field(root, t.teamName).value).toBe('');
	});

	it('says why the add form is missing', () => {
		expect(textOf(tab({ players: null, playersFailed: true }).root)).toContain(strings.players.listFailed);
		expect(textOf(tab({ players: null }).root)).toContain(strings.auth.loading);
		expect(textOf(tab({ players: [] }).root)).toContain(t.noPlayers);
	});
});
