import { describe, expect, it, vi } from 'vitest';
import { joinLink } from '#lib/signups.ts';
import { strings } from '#lib/strings.ts';
import { button, click, field, hasButton, render, textOf } from '#lib/testing/dom.ts';
import type { EventDetail, EventStatus, Schedule, SignupList, SignupTeam, TakeReport } from '#lib/types.ts';
import SignupsTab from './SignupsTab.svelte';

const t = strings.signups;
const ORIGIN = 'https://padel.example';
const FUTURE = Math.floor(Date.now() / 1000) + 7 * 86400;

const entry = (id: string, names: string[], extra: Partial<SignupTeam> = {}): SignupTeam => ({
	id,
	players: names.map((name, i) => ({ id: `${id}-${i}`, name })) as SignupTeam['players'],
	complete_at: null,
	auto_paired: false,
	held: false,
	partner_pending: false,
	...extra
});

const LIST: SignupList = {
	hand_added: 1,
	teams: [entry('s1', ['Ana', 'Marta'], { auto_paired: true })],
	line: [entry('s2', ['Rui', 'Joao'])],
	solos: [entry('s3', ['Bea'], { held: true }), entry('s4', ['Ines']), entry('s5', ['Tiago'])],
	pending: [entry('s6', ['Luis'])]
};

const SCHEDULE: Schedule = {
	starts_at: FUTURE,
	place: null,
	signups: 'private',
	min_teams: 4,
	max_teams: 8,
	deadline_at: null
};

function tab(
	opts: {
		status?: EventStatus;
		schedule?: Partial<Schedule>;
		list?: SignupList | null;
		report?: TakeReport | null;
	} = {}
) {
	const calls = {
		onsave: vi.fn(),
		onremove: vi.fn(),
		onsplit: vi.fn(),
		onpair: vi.fn(),
		ontake: vi.fn(),
		oncancel: vi.fn(),
		onshare: vi.fn(),
		oncopy: vi.fn()
	};
	const detail = {
		event: {
			id: 'e1',
			kind: 'non_stop',
			status: opts.status ?? 'setup',
			schedule: { ...SCHEDULE, ...opts.schedule },
			signups_closed_at: null
		},
		join_token: 'jt',
		teams: [],
		courts: [],
		matches: []
	} as unknown as EventDetail;
	const root = render(SignupsTab, {
		detail,
		list: opts.list === undefined ? LIST : opts.list,
		origin: ORIGIN,
		legs: 1,
		busy: false,
		failure: undefined,
		report: opts.report ?? null,
		copied: null,
		copyFailed: null,
		...calls
	});
	return { root, ...calls };
}

const groupRows = (root: HTMLElement, title: string) =>
	[...root.querySelectorAll(`ul[aria-label="${title}"] .what`)].map(textOf);

describe('SignupsTab', () => {
	it('lists everyone signed up by group, with the summary and the join link', () => {
		const { root, oncopy, onshare } = tab();
		expect(textOf(root)).toContain(`${t.summary(2, 8)} · ${t.handAdded(1)}`);
		expect(groupRows(root, t.groups.teams)).toEqual([`1. Ana / Marta ${t.autoPaired}`]);
		expect(groupRows(root, t.groups.line)).toEqual(['1. Rui / Joao']);
		expect(groupRows(root, t.groups.solos)).toEqual([`Bea ${t.held}`, 'Ines', 'Tiago']);
		expect(groupRows(root, t.groups.pending)).toEqual(['Luis']);
		const link = joinLink(ORIGIN, 'jt');
		expect(textOf(root.querySelector('code.url')!)).toBe(link);
		click(button(root, t.copyLink));
		click(button(root, t.shareLink));
		expect(oncopy).toHaveBeenCalledWith(link);
		expect(onshare).toHaveBeenCalledWith(link);
	});

	it('removes, splits and pairs sign-ups', () => {
		const { root, onremove, onsplit, onpair } = tab();
		click(button(root, t.removeLabel('Rui / Joao')));
		expect(onremove).toHaveBeenCalledWith(expect.objectContaining({ id: 's2' }));
		click(button(root, t.splitLabel('Ana / Marta')));
		expect(onsplit).toHaveBeenCalledWith(expect.objectContaining({ id: 's1' }));
		const pairButton = button(root, t.pair);
		expect(pairButton.disabled).toBe(true);
		// A third pick replaces the oldest: two at most.
		for (const name of ['Bea', 'Ines', 'Tiago']) click(field(root, t.pickForPair(name)));
		expect(textOf(root.querySelector('#h-pair')!)).toBe(`${t.pairHint} ${t.pairPicked(2)}`);
		click(pairButton);
		expect(onpair).toHaveBeenCalledWith(expect.objectContaining({ id: 's4' }), expect.objectContaining({ id: 's5' }));
	});

	it('takes teams and cancels the event only after asking', () => {
		const { root, ontake, oncancel } = tab({ report: { taken: 3, skipped: ['x'], left_on_line: 2 } });
		expect(textOf(root.querySelector('.ok')!)).toBe(t.takeReport(3, 1, 2));
		click(button(root, t.takeTeams));
		expect(textOf(root.querySelector('[role="alertdialog"]')!)).toContain(t.takeConfirm);
		click(button(root, t.keepOpen));
		expect(ontake).not.toHaveBeenCalled();
		click(button(root, t.takeTeams));
		click(button(root, t.takeTeams));
		expect(ontake).toHaveBeenCalledTimes(1);

		click(button(root, t.cancelEvent));
		expect(textOf(root.querySelector('[role="alertdialog"]')!)).toContain(t.cancelConfirm);
		click(button(root, t.keepEvent));
		click(button(root, t.cancelEvent));
		click(root.querySelector('.danger-zone button.danger')!);
		expect(oncancel).toHaveBeenCalledTimes(1);
	});

	it('shows the closed and cancelled notes, and no changes once not in setup', () => {
		expect(textOf(tab({ schedule: { deadline_at: 1 } }).root.querySelector('[role="status"]')!)).toBe(t.closedNote);
		const { root } = tab({ status: 'cancelled' });
		expect(textOf(root.querySelector('[role="status"]')!)).toBe(t.cancelledNote);
		expect(root.querySelector('code.url')).toBeNull();
		expect(hasButton(root, t.removeLabel('Rui / Joao'))).toBe(false);
		expect(root.querySelector('form')).toBeNull();
	});

	it('asks for a date when sign-ups are off and undated, and says when nobody signed up', () => {
		const empty: SignupList = { hand_added: 0, teams: [], line: [], solos: [], pending: [] };
		const off = tab({ schedule: { signups: 'off', starts_at: null }, list: empty });
		expect(textOf(off.root)).toContain(t.undated);
		expect(textOf(off.root)).not.toContain(t.none);
		expect(textOf(tab({ list: empty }).root)).toContain(t.none);
		expect(textOf(tab({ list: null }).root)).toContain(strings.auth.loading);
	});
});
