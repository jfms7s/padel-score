import { createRawSnippet } from 'svelte';
import { describe, expect, it } from 'vitest';
import { asView } from '#lib/fixtures/load.ts';
import timedJson from '#lib/fixtures/view-timed-finished.json';
import endedJson from '#lib/fixtures/view-unlimited-ended.json';
import { render, textOf } from '#lib/test/dom.ts';
import { fenceModel } from '#lib/view.ts';
import BoardView from './BoardView.svelte';
import CourtView from './CourtView.svelte';

const meta = createRawSnippet(() => ({ render: () => '<span></span>' }));
const texts = (root: Element, selector: string) => [...root.querySelectorAll(selector)].map(textOf);

describe.each([
	['an unlimited match', endedJson, ['8', '7']],
	['a timed match', timedJson, ['1', '0']]
])('the scoreboard of %s, which has no sets', (_name, json, games) => {
	const model = fenceModel(asView(json));

	it('upright has one Games column with each team’s games', () => {
		const root = render(BoardView, { model, meta });
		expect(texts(root, '.col')).toEqual(games.map((g) => `Games ${g}`));
	});

	it('sideways tallies the games and no sets', () => {
		const root = render(CourtView, { model });
		expect(texts(root, '.tally')).toEqual(games.map((g) => `Games ${g}`));
	});
});
