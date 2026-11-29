// Server-rendered, like ShareSheet.test.ts.
import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import RecordPlacings from './RecordPlacings.svelte';

describe('RecordPlacings', () => {
	it('labels each tile with its word, once, and no bare letters', () => {
		const html = render(RecordPlacings, { props: { record: { wins: 3, losses: 2, draws: 1 }, placings: [] } }).body;
		const dts = [...html.matchAll(/<dt[^>]*>(.*?)<\/dt>/gs)].map((m) => m[1]?.replace(/<!--.*?-->/g, '').trim());
		expect(dts).toEqual(['Won', 'Lost', 'Drawn']);
		expect(html).not.toContain('visually-hidden');
	});
});
