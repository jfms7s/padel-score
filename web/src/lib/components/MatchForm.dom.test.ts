// Mounted, like Fence.dom.test.ts: picking the number of sets changes the form.
import { describe, expect, it, vi } from 'vitest';
import { strings } from '#lib/strings.ts';
import { button, click, render, textOf } from '#lib/test/dom.ts';

vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/new/match'), params: {} } }));
vi.mock('#lib/session.ts', async () => {
	const { readable } = await import('svelte/store');
	return {
		session: readable({ status: 'signed_in', me: {} }),
		requireSignedIn: () => new Promise(() => {})
	};
});

import MatchForm from './MatchForm.svelte';

const t = strings.setup;

describe('MatchForm sets', () => {
	it('explains an unlimited match and keeps the deciding set for best of 3', () => {
		const root = render(MatchForm, { mode: 'now' });
		const decider = () => button(root, t.decidingOptions.super_tie_break).disabled;
		expect(textOf(root)).not.toContain(t.unlimitedHint);
		click(button(root, t.setsOptions.unlimited));
		expect(textOf(root)).toContain(t.unlimitedHint);
		expect(decider()).toBe(true);
		click(button(root, t.setsOptions.best_of_3));
		expect(textOf(root)).not.toContain(t.unlimitedHint);
		expect(decider()).toBe(false);
	});
});
