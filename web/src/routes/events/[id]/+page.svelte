<script lang="ts">
	// The coordinator's event desk: a header, a tab bar and the open tab (see desk.ts). The page
	// loads the event, follows its stream (offering a reload when it is lost) and runs every
	// call; the tabs only show and ask.
	import { onDestroy, onMount, tick } from 'svelte';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import BackLink from '#lib/components/BackLink.svelte';
	import KindPanel from '#lib/components/events/KindPanel.svelte';
	import CourtsTab from '#lib/components/events/desk/CourtsTab.svelte';
	import DeskHeader from '#lib/components/events/desk/DeskHeader.svelte';
	import DeskTabs from '#lib/components/events/desk/DeskTabs.svelte';
	import FinishTab from '#lib/components/events/desk/FinishTab.svelte';
	import LiveTab from '#lib/components/events/desk/LiveTab.svelte';
	import MatchesTab from '#lib/components/events/desk/MatchesTab.svelte';
	import SignupsTab from '#lib/components/events/desk/SignupsTab.svelte';
	import TeamsTab from '#lib/components/events/desk/TeamsTab.svelte';
	import { defaultTab, deskTabs, resolveTab, type DeskTab } from '#lib/desk.ts';
	import {
		addCourt,
		addTeam,
		advanceCourt,
		assignMatch,
		cancelEvent,
		createEventMatch,
		deleteTeam,
		eventLink,
		eventMessage,
		eventStreamUrl,
		finishEvent,
		getEvent,
		isEventDetail,
		postEventResult,
		rotateCourt,
		startEvent,
		updateEvent,
		updateTeam
	} from '#lib/events.ts';
	import { listPlayers } from '#lib/players.ts';
	import { requireSignedIn, session } from '#lib/session.ts';
	import { shareLink } from '#lib/share.ts';
	import { getSignups, pairSignups, removeSignup, signupMessage, splitSignup, takeTeams } from '#lib/signups.ts';
	import { openSseStream, type StreamStatus } from '#lib/stream.ts';
	import { strings } from '#lib/strings.ts';
	import type {
		CourtOut,
		EventDetail,
		EventMatch,
		EventTeam,
		NewEventMatch,
		Place,
		Player,
		ScheduleInput,
		SignupList,
		SignupTeam,
		TakeReport,
		TypedScore
	} from '#lib/types.ts';

	const t = strings.events;

	const id = $derived(page.params.id ?? '');
	const origin = $derived(page.url.origin);

	let detail = $state<EventDetail | null>(null);
	let loadFailure = $state<string | null>(null);
	let streamStatus = $state<StreamStatus | null>(null);
	let stream: { close(): void } | null = null;

	/** The signed-in user's players, for adding teams; null until loaded or if unreadable. */
	let players = $state<Player[] | null>(null);
	let playersFailed = $state(false);

	type Section = 'teams' | 'signups' | 'courts' | 'matches' | 'lifecycle';
	let busy = $state(false);
	let failures = $state<Partial<Record<Section, string>>>({});

	const ev = $derived(detail?.event ?? null);
	const status = $derived(ev?.status ?? 'setup');
	const teams = $derived(detail?.teams ?? []);
	const courts = $derived(detail?.courts ?? []);
	const matches = $derived([...(detail?.matches ?? [])].sort((x, y) => x.ordinal - y.ordinal));

	onMount(() => {
		void load();
	});
	onDestroy(() => stream?.close());

	async function load() {
		const s = await requireSignedIn();
		if (s.status === 'unavailable') loadFailure = strings.networkError;
		if (s.status !== 'signed_in') return;
		try {
			detail = await getEvent(id);
		} catch (e) {
			loadFailure = eventMessage(e);
			return;
		}
		stream = openSseStream(
			eventStreamUrl(id),
			{ type: 'event', accept: isEventDetail },
			(d) => (detail = d),
			(st) => (streamStatus = st)
		);
		try {
			players = await listPlayers({ quiet: true });
		} catch {
			playersFailed = true;
		}
	}

	async function refresh() {
		detail = await getEvent(id);
	}

	/** Run one action at a time; its failure shows in its own section. */
	async function act(section: Section, run: () => Promise<void>): Promise<boolean> {
		if (busy) return false;
		busy = true;
		failures = {};
		try {
			await run();
			return true;
		} catch (e) {
			failures = { [section]: section === 'signups' ? signupMessage(e) : eventMessage(e) };
			return false;
		} finally {
			busy = false;
		}
	}

	// ---- copying links ---------------------------------------------------------------------

	let copied = $state<string | null>(null);
	/** The key of the link that couldn't be copied: its own place says so. */
	let copyFailed = $state<string | null>(null);

	async function copy(key: string, link: string) {
		copyFailed = null;
		try {
			await navigator.clipboard.writeText(link);
			copied = key;
			setTimeout(() => {
				if (copied === key) copied = null;
			}, 2000);
		} catch {
			copyFailed = key;
		}
	}

	/** Show a message in one section, or clear them all with null. */
	function fail(section: Section, message: string | null) {
		failures = message === null ? {} : { [section]: message };
	}

	async function share(link: string) {
		copyFailed = null;
		const result = await shareLink(link, strings.signups.shareTitle(ev?.name ?? ''));
		if (result === 'failed') copyFailed = 'join';
		else if (result === 'copied') {
			copied = 'join';
			setTimeout(() => {
				if (copied === 'join') copied = null;
			}, 2000);
		}
	}

	// ---- tabs ------------------------------------------------------------------------------

	/** A non-stop has nothing to show in its kind tab until it starts. */
	const tabs = $derived(
		deskTabs(status).filter((tab) => !(tab === 'kind' && ev?.kind === 'non_stop' && status === 'setup'))
	);
	const active = $derived.by(() => {
		const tab = resolveTab(page.url.searchParams.get('tab'), status);
		return tabs.includes(tab) ? tab : defaultTab(status);
	});

	/** Swap the tab in place: no new history entry, and scroll and focus stay put. */
	function select(tab: DeskTab): Promise<void> {
		// A lifecycle error belongs to the tab it came from; the other failures stay put.
		const { lifecycle: _gone, ...rest } = failures;
		failures = rest;
		return goto(`?tab=${tab}`, { replace: true, reset: false });
	}

	// ---- teams -----------------------------------------------------------------------------

	function added(player: Player) {
		if (!players) return;
		players = [...players.filter((p) => p.id !== player.id), player];
	}

	// A form's `done` runs as soon as its call succeeds, before the refresh: a failed refresh
	// must not leave the form filled in, where a retry would repeat the call.

	function newTeam(pair: [string, string], name: string, done: () => void) {
		void act('teams', async () => {
			await addTeam(id, name === '' ? { players: pair } : { players: pair, name });
			done();
			await refresh();
		});
	}

	function renameTeam(team: EventTeam, name: string, done: () => void) {
		void act('teams', async () => {
			await updateTeam(id, team.id, { name: name === '' ? null : name });
			done();
			await refresh();
		});
	}

	function removeTeam(team: EventTeam) {
		void act('teams', async () => {
			await deleteTeam(id, team.id);
			await refresh();
		});
	}

	// ---- sign-ups --------------------------------------------------------------------------

	let signups = $state<SignupList | null>(null);
	let takeReport = $state<TakeReport | null>(null);
	/** A response only counts if nothing newer was asked for since. */
	let latestSignups = 0;
	/** A non-stop's legs set how many teams fit. */
	const legs = $derived(typeof ev?.settings.legs === 'number' ? ev.settings.legs : 1);

	async function loadSignups() {
		const mine = ++latestSignups;
		try {
			const next = await getSignups(id);
			if (mine === latestSignups) signups = next;
		} catch (e) {
			if (mine === latestSignups) failures = { signups: signupMessage(e) };
		}
	}

	// The list is read when the tab opens and again on each event-stream message (a person
	// signing up or leaving tells the stream) and after the organiser's own changes.
	$effect(() => {
		if (active === 'signups' && detail) void loadSignups();
	});

	function saveSchedule(schedule: ScheduleInput, done: () => void) {
		void act('signups', async () => {
			detail = await updateEvent(id, { schedule });
			done();
		});
	}

	function cancel() {
		void act('signups', async () => {
			detail = await cancelEvent(id);
			takeReport = null;
		});
	}

	/** A change to one entry; the list it returns replaces ours. */
	function changeEntry(run: () => Promise<SignupList | void>) {
		void act('signups', async () => {
			const next = await run();
			if (next) {
				latestSignups += 1;
				signups = next;
			} else await loadSignups();
		});
	}

	const removeEntry = (entry: SignupTeam) => changeEntry(() => removeSignup(id, entry.id));
	const splitEntry = (entry: SignupTeam) => changeEntry(() => splitSignup(id, entry.id));
	const pairEntries = (a: SignupTeam, b: SignupTeam) => changeEntry(() => pairSignups(id, a.id, b.id));

	function take() {
		void act('signups', async () => {
			takeReport = await takeTeams(id);
			await refresh();
			await loadSignups();
		});
	}

	// ---- courts ----------------------------------------------------------------------------

	function rotate(court: CourtOut, done: () => void) {
		void act('courts', async () => {
			await rotateCourt(id, court.id);
			done();
			await refresh();
		});
	}

	function nextMatch(court: CourtOut) {
		void act('courts', async () => {
			detail = await advanceCourt(id, court.id);
		});
	}

	function newCourt() {
		void act('courts', async () => {
			await addCourt(id);
			await refresh();
		});
	}

	// ---- matches ---------------------------------------------------------------------------

	function newMatch(body: NewEventMatch, done: () => void) {
		void act('matches', async () => {
			await createEventMatch(id, body);
			done();
			await refresh();
		});
	}

	function move(match: EventMatch, courtId: string) {
		void act('matches', async () => {
			await assignMatch(id, match.id, courtId === '' ? null : courtId);
			await refresh();
		});
	}

	async function saveResult(match: EventMatch, score: TypedScore, clientId: string) {
		// Throws to the caller, which explains a refusal in place.
		await postEventResult(id, match.id, { client_id: clientId, score });
		await refresh().catch(() => {
			// The stream brings the change too.
		});
	}

	// ---- start and finish ------------------------------------------------------------------

	function start() {
		void act('lifecycle', async () => {
			detail = await startEvent(id);
		});
	}

	/** With the places, or with none when the kind computes them (see KindFinish). */
	function finish(places?: Place[]) {
		void act('lifecycle', async () => {
			detail = await finishEvent(id, places);
		}).then(async (finished) => {
			if (!finished) return;
			// The Finish tab goes with its button: the cursor moves to the Live tab.
			await select('live');
			await tick();
			document.getElementById('tab-live')?.focus();
		});
	}
</script>

<main class="acct page-wide">
	<BackLink />
	{#if loadFailure}
		<p class="error" role="alert">{loadFailure}</p>
	{:else if $session.status === 'signed_in' && detail && ev}
		<DeskHeader
			{detail}
			{busy}
			{copied}
			{copyFailed}
			oncopy={() => copy('spectator', eventLink(origin, detail?.spectator_token ?? ''))}
			onstart={start}
			onfinish={() => void select('finish')}
		/>
		{#if failures.lifecycle && active !== 'finish'}<p class="error" role="alert">{failures.lifecycle}</p>{/if}

		{#if streamStatus === 'offline' || streamStatus === 'gone'}
			<div class="lost" role="status">
				<span>{t.streamLost}</span>
				<button class="secondary" type="button" onclick={() => location.reload()}>{t.reload}</button>
			</div>
		{/if}

		<DeskTabs {tabs} {active} kind={ev.kind} onselect={select} />

		<div id="desk-panel" role="tabpanel" aria-labelledby="tab-{active}">
			{#if active === 'teams'}
				<TeamsTab
					{detail}
					{players}
					{playersFailed}
					{busy}
					failure={failures.teams}
					onfail={(message) => fail('teams', message)}
					onadd={newTeam}
					onrename={renameTeam}
					onremove={removeTeam}
					onplayer={added}
				/>
			{:else if active === 'signups'}
				<SignupsTab
					{detail}
					list={signups}
					{origin}
					{legs}
					{busy}
					failure={failures.signups}
					report={takeReport}
					{copied}
					{copyFailed}
					onsave={saveSchedule}
					onremove={removeEntry}
					onsplit={splitEntry}
					onpair={pairEntries}
					ontake={take}
					oncancel={cancel}
					onshare={share}
					oncopy={(link) => copy('join', link)}
				/>
			{:else if active === 'courts'}
				<CourtsTab
					{detail}
					{matches}
					{origin}
					{busy}
					failure={failures.courts}
					{copied}
					{copyFailed}
					oncopy={copy}
					onrotate={rotate}
					onnext={nextMatch}
					onaddcourt={newCourt}
				/>
			{:else if active === 'matches'}
				<MatchesTab
					{detail}
					{matches}
					{busy}
					failure={failures.matches}
					onfail={(message) => fail('matches', message)}
					oncreate={newMatch}
					onmove={move}
					onsave={saveResult}
				/>
			{:else if active === 'finish'}
				<FinishTab
					{detail}
					{matches}
					{busy}
					failure={failures.lifecycle}
					onopen={() => fail('lifecycle', null)}
					onfinish={finish}
				/>
			{:else if active === 'kind'}
				<KindPanel event={detail} audience="coordinator" parts={ev.kind === 'non_stop' ? 'tables' : 'all'} />
			{:else}
				<LiveTab {detail} {matches} {busy} failure={failures.courts} onnext={nextMatch} onsave={saveResult} />
			{/if}
		</div>
	{:else}
		<p class="hint">{t.loading}</p>
	{/if}
</main>

<style>
	.lost {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		margin-top: 12px;
		padding: 8px 12px;
		border: 1px solid var(--warn);
		border-radius: 12px;
		color: var(--warn);
	}
	p.error {
		margin-top: 12px;
	}
</style>
