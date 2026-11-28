import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const css = readFileSync(new URL('../app.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');

/** The text between the braces of the first block whose selector text is exactly `selector`. */
function blockBody(source: string, selector: string): string {
	let from = 0;
	for (;;) {
		const at = source.indexOf(selector, from);
		if (at < 0) throw new Error(`no block for ${selector}`);
		from = at + selector.length;
		const before = source.slice(0, at);
		const startOfSelector = Math.max(before.lastIndexOf('}'), before.lastIndexOf('{'), before.lastIndexOf(';')) + 1;
		const open = source.indexOf('{', from);
		// The selector must be the whole prelude of the block, not part of a longer one.
		if (source.slice(startOfSelector, at).trim() !== '' || source.slice(from, open).trim() !== '') continue;
		let depth = 0;
		for (let i = open; i < source.length; i++) {
			if (source[i] === '{') depth++;
			if (source[i] === '}' && --depth === 0) return source.slice(open + 1, i);
		}
		throw new Error(`unclosed block for ${selector}`);
	}
}

function properties(body: string): Map<string, string> {
	const out = new Map<string, string>();
	for (const m of body.matchAll(/(--[\w-]+)\s*:\s*([^;{}]+);/g)) out.set(m[1]!, m[2]!.trim());
	return out;
}

const light = properties(blockBody(css, ':root'));
const mediaDark = properties(
	blockBody(blockBody(css, '@media (prefers-color-scheme: dark)'), ":root:not([data-theme='light'])")
);
const pinnedDark = properties(blockBody(css, ":root[data-theme='dark']"));
const dark = new Map([...light, ...pinnedDark]);

function channel(c: number): number {
	const s = c / 255;
	return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
}

function luminance(hex: string): number {
	const m = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(hex);
	if (!m) throw new Error(`not a hex colour: ${hex}`);
	let h = m[1]!;
	if (h.length === 3) h = [...h].map((c) => c + c).join('');
	const [r, g, b] = [0, 2, 4].map((i) => channel(parseInt(h.slice(i, i + 2), 16)));
	return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}

function contrast(a: string, b: string): number {
	const [la, lb] = [luminance(a), luminance(b)];
	return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function token(theme: Map<string, string>, name: string): string {
	const v = theme.get(name);
	if (v === undefined) throw new Error(`missing token ${name}`);
	return v;
}

const themes = [
	['light', light],
	['dark', dark]
] as const;

describe('theme contrast', () => {
	it('error_text_is_readable_in_both_themes', () => {
		for (const [name, theme] of themes) {
			for (const bg of ['--page', '--glass', '--panel']) {
				const ratio = contrast(token(theme, '--warn'), token(theme, bg));
				expect(ratio, `${name}: --warn on ${bg}`).toBeGreaterThanOrEqual(4.5);
			}
		}
	});

	it('muted_text_and_placeholders_are_readable_in_both_themes', () => {
		for (const [name, theme] of themes) {
			for (const bg of ['--page', '--glass', '--panel']) {
				const ratio = contrast(token(theme, '--muted'), token(theme, bg));
				expect(ratio, `${name}: --muted on ${bg}`).toBeGreaterThanOrEqual(4.5);
			}
		}
	});

	it('white_on_the_warn_fill_is_readable', () => {
		for (const [name, theme] of themes) {
			const ratio = contrast('#ffffff', token(theme, '--warn-fill'));
			expect(ratio, `${name}: white on --warn-fill`).toBeGreaterThanOrEqual(4.5);
		}
	});

	it('the_two_dark_blocks_are_identical', () => {
		expect(mediaDark.size).toBeGreaterThan(0);
		expect(pinnedDark.size).toBeGreaterThan(0);
		expect(Object.fromEntries(mediaDark)).toEqual(Object.fromEntries(pinnedDark));
	});

	it('placeholders_use_the_muted_colour', () => {
		const rule = blockBody(css, '::placeholder');
		expect(rule).toMatch(/(^|[\s;])color\s*:\s*var\(--muted\)\s*;/);
		expect(rule).toMatch(/(^|[\s;])opacity\s*:\s*1\s*;/);
	});
});
