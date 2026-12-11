import { describe, expect, it } from 'vitest';
import { strings } from '#lib/strings.ts';
import { button, click, field, render, serve, settle, textOf, type Sent } from '#lib/testing/dom.ts';
import type { MyClaim, MyLink, Privacy } from '#lib/types.ts';
import PrivacyLinks from './PrivacyLinks.svelte';

const l = strings.linking;
const t = l.profile;

const link: MyLink = { player_id: 'p1', name: 'Rui', coordinator_name: 'Ana', linked_at: 1761400000 };
const claim = (id: string, status: MyClaim['status']): MyClaim => ({
	id,
	status,
	preview: { name: `Player ${id}`, coordinator_name: 'Bea', matches: 1, events: 0, first_at: null, last_at: null },
	created_at: 1761400000,
	decided_at: null
});

interface Server {
	links: MyLink[];
	claims: MyClaim[];
	privacy: Privacy;
	/** Answers that override the state above, by "METHOD path". */
	fail?: Record<string, [number, unknown]>;
}

/**
 * A fake server for the /api/me routes this section uses, keyed "METHOD path"; the sent requests
 * are returned. A privacy save always makes the profile public (the one choice these tests make).
 */
function server(s: Server): Sent[] {
	const routes: Record<string, () => [number, unknown]> = {
		'GET /api/me/links': () => [200, { items: s.links }],
		'GET /api/me/claims': () => [200, { items: s.claims }],
		'GET /api/me/privacy': () => [200, s.privacy],
		'PUT /api/me/privacy': () => [200, (s.privacy = { visibility: 'public', profile_url: '/p/new' })],
		'POST /api/me/privacy/rotate': () => [200, (s.privacy = { ...s.privacy, profile_url: '/p/rotated' })],
		'DELETE /api/me/links/p1': () => [204, (s.links = [])],
		'DELETE /api/me/claims/c1': () => [
			204,
			(s.claims = s.claims.map((c) => (c.id === 'c1' ? { ...c, status: 'withdrawn' } : c)))
		]
	};
	return serve((path, method) => {
		const key = `${method} ${path}`;
		return s.fail?.[key] ?? routes[key]?.() ?? [404, { error: 'not_found' }];
	});
}

const mutations = (sent: Sent[]) => sent.filter((r) => r.method !== 'GET').map((r) => `${r.method} ${r.path}`);

async function section(s: Server) {
	const sent = server(s);
	const root = render(PrivacyLinks, {});
	await settle();
	return { root, sent };
}

describe('PrivacyLinks', () => {
	it('lists the linked entries, the claims and the privacy setting', async () => {
		const { root } = await section({
			links: [link],
			claims: [claim('c1', 'pending'), claim('c2', 'declined')],
			privacy: { visibility: 'coordinators', profile_url: null }
		});
		expect([...root.querySelectorAll('h3')].map(textOf)).toEqual([t.linkedEntries, t.claimsTitle, t.privacyTitle]);
		expect(textOf(root)).toContain(t.linkedEntry('Rui', 'Ana'));
		const claims = [...root.querySelectorAll(`[aria-label="${t.claimsTitle}"] li`)].map(textOf);
		expect(claims).toEqual([
			`${t.claimLine('Player c1', 'Bea')} ${t.claimStatus.pending} ${t.withdraw}`,
			`${t.claimLine('Player c2', 'Bea')} ${t.claimStatus.declined}`
		]);
		const checked = root.querySelector<HTMLInputElement>('input[type="radio"]:checked');
		expect(checked?.value).toBe('coordinators');
		// No profile link unless public.
		expect(root.querySelector('.rotate')).toBeNull();
	});

	it('unlinks an entry after asking, then reloads the lists', async () => {
		const { root, sent } = await section({
			links: [link],
			claims: [],
			privacy: { visibility: 'private', profile_url: null }
		});
		click(button(root, t.unlinkLabel('Rui', 'Ana')));
		expect(textOf(root.querySelector('.confirm')!)).toBe(t.unlinkConfirm('Rui'));
		click(button(root, l.keep));
		expect(root.querySelector('.confirm')).toBeNull();
		click(button(root, t.unlinkLabel('Rui', 'Ana')));
		click(button(root, l.unlinkYes));
		await settle();
		expect(mutations(sent)).toEqual(['DELETE /api/me/links/p1']);
		expect(textOf(root)).not.toContain(t.linkedEntry('Rui', 'Ana'));
	});

	it('withdraws a pending claim', async () => {
		const { root, sent } = await section({
			links: [],
			claims: [claim('c1', 'pending')],
			privacy: { visibility: 'private', profile_url: null }
		});
		click(button(root, t.withdrawLabel('Player c1')));
		await settle();
		expect(mutations(sent)).toEqual(['DELETE /api/me/claims/c1']);
		expect(textOf(root)).toContain(t.claimStatus.withdrawn);
		expect(root.querySelector(`[aria-label="${t.withdrawLabel('Player c1')}"]`)).toBeNull();
	});

	it('saves a new privacy setting, then makes a new profile link after asking', async () => {
		const { root, sent } = await section({
			links: [],
			claims: [],
			privacy: { visibility: 'private', profile_url: null }
		});
		const radio = root.querySelector<HTMLInputElement>('input[value="public"]')!;
		click(radio);
		await settle();
		expect(sent.find((r) => r.method === 'PUT')).toEqual({
			path: '/api/me/privacy',
			method: 'PUT',
			body: { visibility: 'public' }
		});
		expect(textOf(root.querySelector('[role="status"]')!)).toBe(t.privacySaved);
		expect(field(root, t.profileLink).value).toBe(`${location.origin}/p/new`);
		click(button(root, t.newLink));
		expect(textOf(root.querySelector('.confirm')!)).toBe(t.newLinkConfirm);
		click(button(root, t.newLinkYes));
		await settle();
		expect(mutations(sent)).toEqual(['PUT /api/me/privacy', 'POST /api/me/privacy/rotate']);
		expect(field(root, t.profileLink).value).toBe(`${location.origin}/p/rotated`);
	});

	it('puts the old setting back when the save fails, and says why a part did not load', async () => {
		const { root } = await section({
			links: [],
			claims: [],
			privacy: { visibility: 'private', profile_url: null },
			fail: {
				'GET /api/me/claims': [500, { error: 'internal' }],
				'PUT /api/me/privacy': [409, { error: 'history_private' }]
			}
		});
		expect(textOf(root.querySelector('[role="alert"]')!)).toBe(strings.serverError(500));
		click(root.querySelector<HTMLInputElement>('input[value="public"]')!);
		await settle();
		expect(textOf(root)).toContain(l.errors.history_private);
		expect(root.querySelector<HTMLInputElement>('input[type="radio"]:checked')?.value).toBe('private');
	});
});
