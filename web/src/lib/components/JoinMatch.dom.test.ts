// What a click on the scheduled match page does (JoinPage.test.ts covers the server-rendered
// sign-in and loading states).
import { describe, expect, it, vi } from 'vitest';
import { strings } from '#lib/strings.ts';
import { button, click, field, hasButton, render, settle, textOf, type } from '#lib/test/dom.ts';
import type { ScheduledChange, ScheduledMe, ScheduledView } from '#lib/types.ts';
import JoinMatch from './JoinMatch.svelte';

const t = strings.scheduled;
const NOW = Math.floor(Date.now() / 1000);
const NAMES = ['Ana', 'Rui', 'Bea', 'Tom'];

function match(over: Partial<ScheduledView> = {}): ScheduledView {
	return {
		id: 'm',
		join_token: 'tok',
		owner_name: 'Ana',
		// Ten minutes from now: Start match is open.
		starts_at: NOW + 600,
		place: null,
		listing: 'private',
		format: { sets: { deuce: 'golden_point', sets: 'one', deciding: 'full_set' } },
		places: NAMES.map((name, slot) => ({ slot, name, user_id: `u${slot}` })),
		line: [],
		state: 'full',
		match_spectator_token: null,
		me: null,
		...over
	};
}

const owner: ScheduledMe = { owner: true, slot: 0, in_line: false };

function page(view: ScheduledView, opts: { signedIn?: boolean; working?: boolean; saved?: boolean } = {}) {
	const calls = {
		onjoin: vi.fn(),
		onleave: vi.fn(),
		onsignin: vi.fn(),
		onshare: vi.fn(),
		onstart: vi.fn(),
		oncancel: vi.fn(),
		onremove: vi.fn(),
		onedit: vi.fn(async (_: ScheduledChange) => opts.saved ?? true)
	};
	const root = render(JoinMatch, {
		view,
		origin: 'https://padel.example',
		signedIn: opts.signedIn ?? true,
		sessionLoading: false,
		working: opts.working ?? false,
		error: null,
		note: null,
		...calls
	});
	return { root, ...calls };
}

const places = (root: HTMLElement) =>
	[...root.querySelectorAll(`ul[aria-label="${t.placesListLabel}"] strong, .open`)].map(textOf);

describe('JoinMatch', () => {
	it('lets the organiser remove a player after asking, with the focus kept in place', async () => {
		const { root, onremove } = page(match({ me: owner }));
		expect(places(root)).toEqual([`1. Ana ${t.you}`, '2. Rui', '3. Bea', '4. Tom']);
		expect(textOf(root.querySelector('.status')!)).toBe(t.youAreIn(1));
		const remove = button(root, t.removeLabel('Rui'));
		click(remove);
		const confirm = root.querySelector('.confirm')!;
		expect(textOf(confirm.querySelector('p')!)).toBe(t.removeConfirm('Rui'));
		expect(document.activeElement).toBe(confirm);
		click(button(confirm, t.keep));
		await settle();
		expect(root.querySelector('.confirm')).toBeNull();
		expect(document.activeElement).toBe(remove);
		click(remove);
		click(button(root.querySelector('.confirm')!, t.removeYes));
		expect(onremove).toHaveBeenCalledWith(1);
		expect(document.activeElement).toBe(root.querySelector('#h-places'));
	});

	it('starts the match and shares its link', () => {
		const { root, onstart, onshare } = page(match({ me: owner }));
		expect(textOf(root.querySelector('code.url')!)).toBe('https://padel.example/j/tok');
		click(button(root, t.start));
		expect(onstart).toHaveBeenCalledTimes(1);
		click(button(root, t.shareLink));
		expect(onshare).toHaveBeenCalledWith(
			'https://padel.example/j/tok',
			t.shareTitle(textOf(root.querySelector('.when')!))
		);
	});

	it('says why Start match is not on offer', () => {
		const short = match({
			me: owner,
			state: 'open',
			places: match().places.map((p) => (p.slot === 3 ? { ...p, name: null } : p))
		});
		const shortRoot = page(short).root;
		expect(textOf(shortRoot)).toContain(t.short(1));
		expect(textOf(shortRoot)).toContain(t.startNeedsFour);
		expect(textOf(page(match({ me: owner, starts_at: NOW + 7200 })).root)).toContain(t.startOpens);
		expect(textOf(page(match({ me: owner, starts_at: NOW - 7200 })).root)).toContain(t.pastBanner);
	});

	it('edits the place, and closes the form with no change', async () => {
		const { root, onedit } = page(match({ me: owner }));
		click(button(root, t.edit));
		expect(textOf(root.querySelector('form h3')!)).toBe(t.editTitle);
		click(button(root, t.save));
		await settle();
		expect(onedit).not.toHaveBeenCalled();
		expect(root.querySelector('form')).toBeNull();

		click(button(root, t.edit));
		type(field(root, t.place), 'Club Norte');
		click(button(root, t.save));
		await settle();
		expect(onedit).toHaveBeenCalledWith({ place: 'Club Norte' });
		expect(root.querySelector('form')).toBeNull();
	});

	it('keeps the edit form open when the save fails, and closes it on Cancel', async () => {
		const { root, onedit } = page(match({ me: owner }), { saved: false });
		click(button(root, t.edit));
		type(field(root, t.place), 'Club Sul');
		click(button(root, t.save));
		await settle();
		expect(onedit).toHaveBeenCalledWith({ place: 'Club Sul' });
		expect(root.querySelector('form')).not.toBeNull();
		click(button(root, t.cancelEdit));
		expect(root.querySelector('form')).toBeNull();
	});

	it('cancels the match only after asking', async () => {
		const { root, oncancel } = page(match({ me: owner }));
		const cancel = button(root, t.cancelMatch);
		click(cancel);
		expect(textOf(root)).toContain(t.cancelConfirm);
		click(button(root, t.cancelNo));
		await settle();
		expect(document.activeElement).toBe(button(root, t.cancelMatch));
		click(button(root, t.cancelMatch));
		click(button(root, t.cancelYes));
		expect(oncancel).toHaveBeenCalledTimes(1);
		expect(document.activeElement).toBe(root.querySelector('h1'));
	});

	it('joins the waiting list of a full match, and leaves it after asking', async () => {
		const joining = page(match({ me: { owner: false, slot: null, in_line: false } }));
		expect(hasButton(joining.root, t.remove)).toBe(false);
		click(button(joining.root, t.joinLine));
		expect(joining.onjoin).toHaveBeenCalledTimes(1);

		const line = [
			{ slot: 4, name: 'Eva', user_id: null },
			{ slot: 5, name: 'Max', user_id: 'u5' }
		];
		const { root, onleave } = page(match({ line, me: { owner: false, slot: null, in_line: true } }));
		expect([...root.querySelectorAll(`ul[aria-label="${t.lineTitle}"] strong`)].map(textOf)).toEqual([
			'1. Eva',
			`2. Max ${t.you}`
		]);
		expect(textOf(root.querySelector('.status')!)).toBe(t.youAreOnLine(2));
		click(button(root, t.leave));
		expect(textOf(root)).toContain(t.leaveConfirm);
		click(button(root, t.keep));
		await settle();
		expect(document.activeElement).toBe(button(root, t.leave));
		click(button(root, t.leave));
		click(root.querySelector<HTMLButtonElement>('.actions button.danger')!);
		expect(onleave).toHaveBeenCalledTimes(1);
	});

	it('asks a signed-out visitor to sign in, and says how a closed match ended', () => {
		const { root, onsignin } = page(match({ state: 'open' }), { signedIn: false });
		click(button(root, t.signInToJoin));
		expect(onsignin).toHaveBeenCalledTimes(1);

		const started = page(match({ state: 'started', match_spectator_token: 'sp' })).root;
		expect(textOf(started.querySelector('.banner')!)).toBe(t.startedBanner);
		expect(started.querySelector('a.watch')?.getAttribute('href')).toBe('/v/sp');
		expect(started.querySelector('code.url')).toBeNull();
		expect(textOf(page(match({ state: 'cancelled' })).root.querySelector('.banner')!)).toBe(t.cancelledBanner);
		expect(textOf(page(match({ state: 'past' })).root.querySelector('.banner')!)).toBe(t.pastBanner);
	});
});
