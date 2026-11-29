import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import type { Layout } from '#lib/fence.ts';
import LayoutGlyph from './LayoutGlyph.svelte';

const html = (layout: Layout): string => render(LayoutGlyph, { props: { layout } }).body;

describe('LayoutGlyph', () => {
	it('draws a different glyph for each layout', () => {
		const all = [html('auto'), html('court'), html('board')];
		expect(new Set(all).size).toBe(3);
		for (const h of all) expect(h).toContain('aria-hidden="true"');
	});

	it('draws auto as a phone with a turn arrow, not the old refresh arrows', () => {
		const auto = html('auto');
		expect(auto).not.toContain('M4 9a8 8 0 0 1 14-4');
		expect(auto).toContain('<rect');
		expect(auto).toContain('<path');
	});
});
