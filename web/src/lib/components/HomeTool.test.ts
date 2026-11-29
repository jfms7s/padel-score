import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import { strings } from '#lib/strings.ts';
import HomeTool from './HomeTool.svelte';

describe('HomeTool', () => {
	it('links to Home with the existing back wording and the tone class', () => {
		for (const tone of ['court', 'board'] as const) {
			const html = render(HomeTool, { props: { tone } }).body;
			expect(html).toMatch(/<a[^>]*href="\/"/);
			expect(html).toContain(`aria-label="${strings.nav.back(strings.nav.home)}"`);
			expect(html).toMatch(new RegExp(`class="[^"]*\\btool\\b[^"]*\\b${tone}\\b`));
		}
	});
});
