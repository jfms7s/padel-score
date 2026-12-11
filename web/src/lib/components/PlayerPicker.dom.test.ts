import { flushSync } from 'svelte';
import { describe, expect, it, vi } from 'vitest';
import { strings } from '#lib/strings.ts';
import { click, field, press, render, serve, settle, textOf, type } from '#lib/testing/dom.ts';
import type { Player } from '#lib/types.ts';
import PlayerPicker from './PlayerPicker.svelte';

const t = strings.players;
const LABEL = 'Team A player 1';

const player = (id: string, name: string, archived = false): Player => ({
	id,
	name,
	archived,
	created_at: 1761400000,
	record: { wins: 3, losses: 1, draws: 0 },
	link: null,
	pending_claims: 0
});
const players = [player('p1', 'Ana'), player('p2', 'Anabela'), player('p3', 'Rui'), player('p4', 'Antonio', true)];

function picker(opts: { taken?: string[]; pickOnly?: boolean } = {}) {
	const onadd = vi.fn();
	const root = render(PlayerPicker, {
		value: '',
		playerId: null,
		players,
		taken: opts.taken ?? [],
		placeholder: 'Name',
		label: LABEL,
		pickOnly: opts.pickOnly,
		onadd
	});
	const input = field(root, LABEL);
	return { root, input, onadd };
}

const options = (root: HTMLElement) => [...root.querySelectorAll('[role="option"]')].map(textOf);

describe('PlayerPicker', () => {
	it('suggests the active players that match, minus the ones taken, then offers to add the name', () => {
		const { root, input } = picker({ taken: ['p2'] });
		type(input, 'an');
		expect(input.getAttribute('aria-expanded')).toBe('true');
		expect(options(root)).toEqual([`Ana ${t.record(3, 1, 0)}`, t.addToList('an')]);
		// An exact name offers no add.
		type(input, 'rui');
		expect(options(root)).toEqual([`Rui ${t.record(3, 1, 0)}`]);
	});

	it('picks a suggestion with the keys and marks it as from the list', () => {
		const { root, input } = picker();
		type(input, 'ana');
		press(input, 'ArrowDown');
		expect(input.getAttribute('aria-activedescendant')).toBe(root.querySelectorAll('[role="option"]')[0].id);
		press(input, 'ArrowUp');
		// Up from the first wraps round to the last option (Anabela; "Add" is not offered for an exact name).
		expect(root.querySelector('[aria-selected="true"]')!.textContent).toContain('Anabela');
		press(input, 'Enter');
		expect(input.value).toBe('Anabela');
		expect(textOf(root.querySelector('.visually-hidden')!)).toBe(t.fromList);
		expect(input.getAttribute('aria-expanded')).toBe('false');
		// Typing again drops the pick.
		type(input, 'Anabel');
		expect(root.querySelector('.tick')).toBeNull();
		press(input, 'Escape');
		expect(input.getAttribute('aria-expanded')).toBe('false');
	});

	it('adds a typed name to the list and picks the new player', async () => {
		const sent = serve(() => [201, player('p9', 'Bea')]);
		const { root, input, onadd } = picker();
		type(input, 'Bea');
		click(root.querySelector('li.add')!);
		await settle();
		expect(sent).toEqual([{ path: '/api/players', method: 'POST', body: { name: 'Bea' } }]);
		expect(onadd).toHaveBeenCalledWith(player('p9', 'Bea'));
		expect(input.value).toBe('Bea');
		expect(root.querySelector('.tick')).not.toBeNull();
	});

	it('explains a failed add', async () => {
		serve(() => [409, { error: 'player_exists' }]);
		const { root, input, onadd } = picker();
		type(input, 'Bea');
		click(root.querySelector('li.add')!);
		await settle();
		expect(textOf(root.querySelector('[role="alert"]')!)).toBe(t.errors.player_exists);
		expect(onadd).not.toHaveBeenCalled();
	});

	it('clears free text on leaving when only a listed player counts', () => {
		const { input } = picker({ pickOnly: true });
		type(input, 'Somebody');
		input.dispatchEvent(new FocusEvent('blur'));
		flushSync();
		expect(input.value).toBe('');
	});
});
