import { describe, expect, it } from 'vitest';
import { asView } from '#lib/fixtures/load.ts';
import unlimitedJson from '#lib/fixtures/view-unlimited.json';
import endedJson from '#lib/fixtures/view-unlimited-ended.json';
import { strings } from '#lib/strings.ts';
import { render, textOf } from '#lib/test/dom.ts';
import ConflictSheet from './ConflictSheet.svelte';

const q = strings.queue;

describe('ConflictSheet', () => {
	it('says which of the two scores has ended the match', () => {
		const root = render(ConflictSheet, {
			conflict: { server: asView(unlimitedJson), mine: asView(endedJson) },
			onkeepserver: () => {},
			onkeepmine: () => {}
		});
		const side = (title: string) => textOf(root.querySelector(`section[aria-label="${title}"]`)!);
		expect(side(q.mine)).toContain(strings.matchOver);
		expect(side(q.server)).not.toContain(strings.matchOver);
	});

	it('shows the games of a match without sets', () => {
		const mine = asView(endedJson);
		const root = render(ConflictSheet, {
			conflict: { server: asView(unlimitedJson), mine },
			onkeepserver: () => {},
			onkeepmine: () => {}
		});
		const cells = root.querySelectorAll(`section[aria-label="${q.mine}"] .games`);
		expect([...cells].map(textOf)).toEqual(mine.score.games.map(String));
	});
});
