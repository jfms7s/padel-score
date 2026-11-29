// Server-rendered, like RecordPlacings.test.ts.
import { render } from 'svelte/server';
import { describe, expect, it, vi } from 'vitest';
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/new/match'), params: {} } }));
vi.mock('#lib/session.ts', async () => {
	const { readable } = await import('svelte/store');
	return {
		session: readable({ status: 'signed_in', me: {} }),
		requireSignedIn: () => new Promise(() => {})
	};
});

import MatchForm from './MatchForm.svelte';

const HINT =
	"Typed names aren't saved as players. Pick a player, or choose “Add ‘…’ to my players”, to count the match in their results.";

describe('MatchForm', () => {
	it('explains that typed names are not saved when playing now', () => {
		const html = render(MatchForm, { props: { mode: 'now' } }).body;
		expect(html).toContain('id="h-typed"');
		expect(html).toContain(HINT);
		expect(html).toContain('aria-describedby="h-typed"');
	});

	it('leaves the hint out when planning a match for later', () => {
		const html = render(MatchForm, { props: { mode: 'later' } }).body;
		expect(html).not.toContain('h-typed');
		expect(html).toContain('id="h-open"');
	});
});
