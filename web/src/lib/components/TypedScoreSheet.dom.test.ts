import { beforeAll, describe, expect, it, vi } from 'vitest';
import { ApiError } from '#lib/api.ts';
import { strings } from '#lib/strings.ts';
import { button, click, field, render, settle, textOf, type } from '#lib/test/dom.ts';
import { loadEngine } from '#lib/test/engine.ts';
import type { Format, Teams, TypedScore } from '#lib/types.ts';
import TypedScoreSheet from './TypedScoreSheet.svelte';

const t = strings.events.sheet;
const BEST_OF_3: Format = { sets: { deuce: 'golden_point', sets: 'best_of_3', deciding: 'super_tie_break' } };
const TIMED_DRAWS: Format = { timed: { deuce: 'golden_point', draws_allowed: true } };
const TIMED: Format = { timed: { deuce: 'golden_point', draws_allowed: false } };
const UNLIMITED: Format = { sets: { deuce: 'golden_point', sets: 'unlimited', deciding: 'full_set' } };
const teams: Teams = { a: ['Ana', 'Marta'], b: ['Rui', 'Joao'] };

beforeAll(loadEngine);

function sheet(format: Format, onsubmit = vi.fn(async (_s: TypedScore) => {}), title?: string) {
	const oncancel = vi.fn();
	const root = render(TypedScoreSheet, { format, teams, title, onsubmit, oncancel });
	return { root, onsubmit, oncancel, input: field(root, t.field) };
}

const feedback = (root: HTMLElement) => textOf(root.querySelector('[aria-live]')!);
const save = (root: HTMLElement) => button(root, t.save);
const submit = (root: HTMLElement) => root.querySelector('form')!.requestSubmit();

describe('TypedScoreSheet', () => {
	it('shows the hint and heading for the format, and saves nothing until a score is typed', () => {
		const { root } = sheet(BEST_OF_3, undefined, 'Result of Match 1');
		expect(textOf(root.querySelector('h3')!)).toBe('Result of Match 1');
		expect(textOf(root.querySelector('.hint')!)).toBe(t.hintSets);
		expect(field(root, t.field).placeholder).toBe(t.placeholderSets);
		expect(save(root).disabled).toBe(true);
		expect(feedback(root)).toBe('');
	});

	it('names the winner as the score is typed and sends it', async () => {
		const { root, onsubmit, input } = sheet(BEST_OF_3);
		type(input, '6-4 3-6 10-7');
		expect(feedback(root)).toBe(t.winner('Ana / Marta'));
		expect(save(root).disabled).toBe(false);
		submit(root);
		await settle();
		expect(onsubmit).toHaveBeenCalledWith({
			sets: [
				{ a: 6, b: 4, tiebreak: null },
				{ a: 3, b: 6, tiebreak: null },
				{ a: 1, b: 0, tiebreak: [10, 7] }
			]
		});
	});

	it('takes an unlimited match in games, draws included', async () => {
		const { root, onsubmit, input } = sheet(UNLIMITED);
		expect(textOf(root.querySelector('.hint')!)).toBe(t.hintTimed);
		expect(input.placeholder).toBe(t.placeholderTimed);
		type(input, '14-11');
		expect(feedback(root)).toBe(t.winner('Ana / Marta'));
		type(input, '9-9');
		expect(feedback(root)).toBe(t.draw);
		submit(root);
		await settle();
		expect(onsubmit).toHaveBeenCalledWith({ timed: { a: 9, b: 9, overtime_winner: null } });
	});

	it("explains a score the parser or the engine won't take", () => {
		const { root, input } = sheet(BEST_OF_3);
		type(input, '7-6');
		expect(feedback(root)).toBe(strings.events.parsed.needs_tiebreak);
		type(input, '6-4');
		expect(feedback(root)).toBe(strings.events.invalidScore.match_not_finished);
		expect(save(root).disabled).toBe(true);
	});

	it('asks who won the overtime game, and reads a draw where draws are allowed', () => {
		let s = sheet(TIMED);
		expect(textOf(s.root.querySelector('.hint')!)).toBe(t.hintTimed);
		type(s.input, '5-5');
		expect(textOf(s.root.querySelector('.overtime p')!)).toBe(t.overtime);
		expect(save(s.root).disabled).toBe(true);
		const rui = button(s.root, t.overtimeWon('Rui / Joao'));
		click(rui);
		expect(rui.getAttribute('aria-pressed')).toBe('true');
		expect(feedback(s.root)).toBe(t.winner('Rui / Joao'));

		s = sheet(TIMED_DRAWS);
		type(s.input, '4-4');
		expect(s.root.querySelector('.overtime')).toBeNull();
		expect(feedback(s.root)).toBe(t.draw);
	});

	it('shows a refusal in place and cancels on request', async () => {
		const { root, input, oncancel } = sheet(
			BEST_OF_3,
			vi.fn(async () => {
				throw new ApiError(409, 'conflict', 'conflict');
			})
		);
		type(input, '6-4 6-4');
		submit(root);
		await settle();
		expect(textOf(root.querySelector('[role="alert"]')!)).toBe(t.conflict);
		// Typing again clears it.
		type(input, '6-4 6-3');
		expect(root.querySelector('[role="alert"]')).toBeNull();
		click(button(root, t.cancel));
		expect(oncancel).toHaveBeenCalledTimes(1);
	});
});
