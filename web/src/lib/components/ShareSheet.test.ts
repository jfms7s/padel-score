// Server-rendered: closed <dialog> and <details> still put their content in the output.
import { render } from 'svelte/server';
import { describe, expect, it } from 'vitest';
import { strings } from '#lib/strings.ts';
import ShareSheet from './ShareSheet.svelte';

const s = strings.share;

const body = (viewing: string | null): string =>
	render(ShareSheet, { props: { scoring: 'https://x/s/SCORE', viewing } }).body;
const detailsTag = (html: string): string => /<details[^>]*>/.exec(html)?.[0] ?? '';

describe('ShareSheet', () => {
	it('shows the viewing link first and keeps scoring in a closed disclosure', () => {
		const html = body('https://x/v/VIEW');
		const at = html.indexOf('<details');
		expect(at).toBeGreaterThan(-1);
		expect(html.slice(0, at)).toContain('https://x/v/VIEW');
		expect(html.slice(at)).toContain('https://x/s/SCORE');
		expect(html.slice(0, at)).not.toContain('https://x/s/SCORE');
		expect(html).not.toContain(s.noViewing);
		expect(html).toContain(s.scoringMore);
		expect(detailsTag(html)).toMatch(/^<details/);
		expect(detailsTag(html)).not.toMatch(/\bopen\b/);
	});

	it('opens the scoring disclosure when there is no viewing link', () => {
		const html = body(null);
		expect(detailsTag(html)).toMatch(/\sopen(=|\s|>)/);
		expect(html).toContain(s.noViewing);
		expect(html.indexOf(s.noViewing)).toBeLessThan(html.indexOf('<details'));
		expect(html).toContain('https://x/s/SCORE');
	});
});
