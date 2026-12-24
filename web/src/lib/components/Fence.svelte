<script lang="ts">
	// The fence screen for the scorer: the live score, big enough to read from 10 m, with the
	// whole team half (sideways) or the point buttons (upright) as the scoring remote.
	//
	// Used by a match's scoring link (/s/{token}) and by the court phone, which passes a `banner`
	// (court, match, what's next), `extraActions` (typing the final score) and `finishedAction`
	// (the next match). A new `token`
	// starts over: a fresh load, stream and queue, keyed by token, so an old match's taps never
	// go to the new one.
	import { untrack, type Snippet } from 'svelte';
	import { ApiError, getScore, postCommands, replace, streamUrl } from '#lib/api.ts';
	import { unlockAudio } from '#lib/audio.ts';
	import { engineReady, initEngine, replayLocal } from '#lib/engine.ts';
	import { holdUpdates } from '#lib/holds.svelte.ts';
	import { newClientId } from '#lib/ids.ts';
	import {
		latestView,
		loadLayout,
		nextLayout,
		offersEnd,
		saveLayout,
		setsSummary,
		shareLinks,
		spectatorFromHash,
		type Layout
	} from '#lib/fence.ts';
	import { createQueue, localView, type Dropped, type Problem, type Queue, type QueueState } from '#lib/queue.ts';
	import { loadView, saveView } from '#lib/lastview.ts';
	import { matchLabel, recentSpectator, removeRecent } from '#lib/setup.ts';
	import { session } from '#lib/session.ts';
	import { safeStorage } from '#lib/storage.ts';
	import { openStream, type StreamStatus } from '#lib/stream.ts';
	import { strings } from '#lib/strings.ts';
	import type { ErrorKind, MatchView, Team } from '#lib/types.ts';
	import { fenceModel } from '#lib/view.ts';
	import { keepAwake, type Awake } from '#lib/wakelock.ts';
	import BoardView from '#lib/components/BoardView.svelte';
	import ConflictSheet from '#lib/components/ConflictSheet.svelte';
	import CourtView from '#lib/components/CourtView.svelte';
	import EndMatchSheet from '#lib/components/EndMatchSheet.svelte';
	import HomeTool from '#lib/components/HomeTool.svelte';
	import LayoutGlyph from '#lib/components/LayoutGlyph.svelte';
	import ShareSheet from '#lib/components/ShareSheet.svelte';
	import UndoButton from '#lib/components/UndoButton.svelte';

	type Tone = 'court' | 'board';

	let {
		token,
		banner,
		extraActions,
		finishedAction,
		back = false
	}: {
		token: string;
		/** Shown above the score. */
		banner?: Snippet;
		/** More buttons beside share and layout, styled for the layout's tone. */
		extraActions?: Snippet<[Tone]>;
		/** In place of the finished card's "New match" and "Home" links (the court phone's next match). */
		finishedAction?: Snippet;
		/** A way back to Home, for a signed-in scorer (the match's own link, not the court phone). */
		back?: boolean;
	} = $props();

	const f = strings.fence;

	let view = $state.raw<MatchView | null>(null);
	let loadError = $state<string | null>(null);
	let stream = $state<StreamStatus | null>(null);
	const idle: QueueState = {
		pending: [],
		queued: [],
		sending: 0,
		base: null,
		offline: false,
		conflict: null,
		resolving: false,
		problem: null,
		unsaved: false
	};
	let sending = $state.raw<QueueState>(idle);
	let engine = $state(engineReady());
	let notice = $state<string | null>(null);
	let layoutPref = $state<Layout>('auto');
	let landscape = $state(false);
	let shareOpen = $state(false);
	let endOpen = $state(false);
	const signedIn = $derived($session.status === 'signed_in');
	let spectator = $state<string | null>(null);
	let origin = $state('');

	let sender: Queue | null = null;
	let awake: Awake | null = null;
	let noticeTimer: ReturnType<typeof setTimeout> | null = null;

	// Optimistic taps: the points still on their way, and the ones queued offline, laid over the
	// server's view until a newer view comes in (which already holds them, or tells otherwise).
	const shown = $derived(view && engine ? localView(view, sending, replayLocal) : view);
	const model = $derived(shown ? fenceModel(shown) : null);
	const layout = $derived(layoutPref === 'auto' ? (landscape ? 'court' : 'board') : layoutPref);
	const offline = $derived(sending.offline || stream === 'offline');
	const pending = $derived(sending.pending.length > 0 || sending.queued.length > 0);
	const syncLabel = $derived(offline ? f.offline : stream === null ? f.connecting : f.synced);
	const links = $derived(shareLinks(origin, token, spectator));
	// The coordinator typed the result: this link can't change it any more.
	const locked = $derived(view?.locked === true);
	// A pending tap can always be taken back (locally, if it hasn't gone yet).
	const canUndo = $derived(
		!locked &&
			((!!shown && shown.events.length > 0) ||
				sending.pending.some((p) => p.intent.kind !== 'undo') ||
				sending.queued.some((p) => p.kind !== 'undo'))
	);
	const canEnd = $derived(!!shown && offersEnd(shown));
	// The match finished or locked while the sheet was asking: close it, and don't bring it back.
	$effect(() => {
		if (!canEnd) endOpen = false;
	});
	const problemText = $derived(sending.problem ? problemLine(sending.problem) : null);

	function accept(incoming: MatchView) {
		view = latestView(view, incoming);
		saveView(safeStorage(), token, view);
		sender?.viewArrived();
	}

	function say(message: string) {
		notice = message;
		if (noticeTimer !== null) clearTimeout(noticeTimer);
		noticeTimer = setTimeout(() => (notice = null), 3500);
	}

	function rejectedLine(e: ErrorKind) {
		return typeof e === 'string' ? f.rejected[e] : f.rejected.invalid_rules;
	}

	function problemLine(p: Problem): string {
		return strings.queue.failed(p.kind === 'rejected' ? rejectedLine(p.error) : p.message);
	}

	function dropped(d: Dropped) {
		switch (d.reason.kind) {
			case 'rejected':
				say(rejectedLine(d.reason.error));
				break;
			case 'conflict':
				say(f.undoConflict);
				break;
			case 'nothing':
				say(f.nothingToUndo);
				break;
			case 'full':
				say(strings.queue.full);
				break;
			case 'failed':
				say(f.failed(d.reason.message));
				break;
			case 'locked':
				say(f.lockedDropped(d.reason.count));
				break;
		}
	}

	/**
	 * A send made outside the fence (a typed final score) was answered 409 locked: take the
	 * server's view and drop this phone's waiting taps, as a locked tap does.
	 */
	export function lockedOut(incoming: MatchView) {
		if (sender) sender.locked(incoming);
		else accept(incoming);
	}

	$effect(() => {
		const t = token;
		origin = location.origin;
		spectator = spectatorFromHash(location.hash) ?? recentSpectator(safeStorage(), t);
		view = null;
		loadError = null;
		stream = null;

		let live = true;
		const s = openStream(
			streamUrl('score', t),
			(v) => live && accept(v),
			(st) => {
				if (!live) return;
				stream = st;
				if (st === 'gone') loadError = f.gone;
				// The stream back means the line is: send what was queued.
				else sender?.connection(st);
			}
		);
		getScore(t).then(
			(v) => live && accept(v),
			(e: unknown) => {
				if (!live) return;
				// A retryable failure is just offline: the stream catches up once it is back.
				if (e instanceof ApiError && e.retryable) {
					// Cold open without a line: the last view this device saw, so scoring goes on
					// (taps queue against it; if the server moved meanwhile, the sheet asks).
					const stored = loadView(safeStorage(), t);
					if (stored) {
						view = latestView(view, stored);
						stream ??= 'offline';
						sender?.viewArrived();
					}
					return;
				}
				const gone = e instanceof ApiError && e.code === 'not_found';
				// This match is no more: it leaves this device's recent list (a retryable failure
				// keeps it, above).
				if (gone) removeRecent(safeStorage(), t);
				loadError = gone ? f.notFound : f.loadFailed;
				s.close();
			}
		);
		// Untracked: nothing the queue reads while it starts (the view, say) may become a
		// dependency of this effect, or every new view would tear the queue down and rebuild it.
		const q = untrack(() =>
			createQueue(t, safeStorage(), { post: postCommands, replace }, replayLocal, {
				view: () => view,
				newClientId: () => newClientId(),
				setTimeout: (fn, ms) => setTimeout(fn, ms),
				clearTimeout: (id) => clearTimeout(id),
				onView: (v) => live && accept(v),
				onDropped: (d) => live && dropped(d),
				onState: (st) => {
					if (live) sending = st;
				}
			})
		);
		sender = q;
		untrack(() => {
			sending = q.state();
			if (q.discardedOnLoad) say(strings.queue.lost);
		});
		const online = () => q.reconnect();
		const offline = () => q.connection('offline');
		addEventListener('online', online);
		addEventListener('offline', offline);
		const lock = keepAwake(navigator, document);
		awake = lock;
		return () => {
			live = false;
			s.close();
			removeEventListener('online', online);
			removeEventListener('offline', offline);
			q.stop();
			sender = null;
			lock.release();
			awake = null;
			sending = idle;
		};
	});

	// A new deploy waits until every tap here is on the server.
	$effect(() => {
		if (sending.unsaved) return holdUpdates();
	});

	$effect(() => {
		initEngine().then(
			() => {
				engine = true;
				// A conflict sheet opened before the engine loaded has no preview of this phone's
				// score: look again, so "Keep this phone's score" works.
				if (sender) sending = sender.state();
				sender?.viewArrived();
			},
			() => {
				// No local engine: taps still score, without the instant preview.
			}
		);
		layoutPref = loadLayout(safeStorage());
		const mq = matchMedia('(orientation: landscape)');
		landscape = mq.matches;
		const onChange = () => (landscape = mq.matches);
		mq.addEventListener('change', onChange);
		return () => {
			mq.removeEventListener('change', onChange);
			if (noticeTimer !== null) clearTimeout(noticeTimer);
		};
	});

	/** A tap is a user gesture: the moment to unlock audio and ask again for a refused wake lock. */
	function gesture() {
		unlockAudio();
		awake?.retry();
	}

	function point(team: Team) {
		gesture();
		if (model?.finished || locked) return;
		// A second tap within TAP_DEBOUNCE_MS is ignored by the queue as a double tap.
		sender?.point(team);
	}

	function undoLast() {
		gesture();
		if (locked) return;
		sender?.undo();
	}

	function endMatch() {
		gesture();
		endOpen = false;
		if (canEnd) sender?.end();
	}

	function keepServer() {
		sender?.keepServer();
	}

	function keepMine() {
		void sender?.keepMine();
	}

	function toggleLayout() {
		layoutPref = nextLayout(layoutPref);
		saveLayout(safeStorage(), layoutPref);
	}

	const title = $derived(view ? matchLabel(view.teams) : strings.appName);
	const announce = $derived.by(() => {
		if (!model) return '';
		if (model.finished) return model.finished.winner ? f.wins(model[model.finished.winner].name) : f.draw;
		const { a, b } = model;
		return `${a.name} ${a.points}, ${b.name} ${b.points}. ${model.callout ?? ''}`;
	});
</script>

<svelte:window
	onbeforeunload={(e) => {
		// Taps not yet on the server are kept on this device and sent after a reload, but warn
		// before the page goes with any still waiting.
		if (sending.unsaved) {
			e.preventDefault();
			e.returnValue = '';
		}
	}}
/>

<svelte:head>
	<title>{title}</title>
</svelte:head>

{#snippet sync(tone: Tone)}
	<span class="sync {tone}" class:off={offline} role="status">
		{#if pending}<span class="dot" aria-hidden="true"></span><span class="visually-hidden">{f.sending}</span>{/if}
		{syncLabel}
	</span>
{/snippet}

{#snippet end(tone: Tone)}
	{#if canEnd}
		<button type="button" class="tool {tone} end" onclick={() => (endOpen = true)}>{strings.endMatch.open}</button>
	{/if}
{/snippet}

{#snippet tools(tone: Tone)}
	{#if back && signedIn && tone === 'board'}<HomeTool {tone} />{/if}
	{@render extraActions?.(tone)}
	<button type="button" class="tool {tone}" aria-label={f.share} title={f.share} onclick={() => (shareOpen = true)}>
		<svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
			<path
				d="M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h2v2h-2zM18 18h2v2h-2zM14 18h2v2h-2zM18 14h2v2h-2z"
				fill="currentColor"
			/>
		</svg>
	</button>
	<button
		type="button"
		class="tool {tone}"
		aria-label={f.layout[layoutPref]}
		title={f.layoutHint}
		onclick={toggleLayout}
	>
		<LayoutGlyph layout={layoutPref} />
	</button>
{/snippet}

{#snippet finishedBanner()}
	{#if model?.finished}
		{@const w = model.finished.winner}
		<div class="finished">
			<p class="winner">{w ? f.wins(model[w].name) : f.draw}</p>
			{#if setsSummary(model)}<p class="summary">{setsSummary(model)}</p>{/if}
			{#if finishedAction}
				{@render finishedAction()}
			{:else}
				<div class="finished-actions">
					<a class="new" href="/new/match">{f.newMatch}</a>
					<a class="new secondary" href="/">{f.home}</a>
				</div>
			{/if}
		</div>
	{/if}
{/snippet}

<main class="fence {layout}" class:with-banner={!!banner}>
	{#if banner}<div class="fence-banner">{@render banner()}</div>{/if}
	{#if loadError}
		<div class="message">
			<p>{loadError}</p>
			<a class="new" href="/">{f.home}</a>
		</div>
	{:else if !model}
		<div class="message">
			<p>{f.loading}</p>
			<!-- Opened from the cached shell with no line: the score can't load until it is back. -->
			{#if offline}<p class="sync board off" role="status">{f.offline}</p>{/if}
		</div>
	{:else if layout === 'court'}
		<CourtView {model} onpoint={point} pack={back && signedIn} banner={model.finished ? finishedBanner : undefined}>
			{#snippet controls()}
				<div class="court-left">
					{#if back && signedIn}<HomeTool tone="court" />{/if}
					<UndoButton onundo={undoLast} disabled={!canUndo} tone="court" />
				</div>
				<div class="court-centre">
					{@render end('court')}
					{@render sync('court')}
				</div>
				<div class="court-right">{@render tools('court')}</div>
			{/snippet}
		</CourtView>
	{:else}
		<BoardView {model} onpoint={point} banner={model.finished ? finishedBanner : undefined}>
			{#snippet meta()}
				{@render sync('board')}
				{@render tools('board')}
				{@render end('board')}
			{/snippet}
			{#snippet undo()}
				<UndoButton onundo={undoLast} disabled={!canUndo} tone="board" />
			{/snippet}
		</BoardView>
	{/if}

	{#if notice}<p class="notice" role="alert">{notice}</p>{/if}
	{#if problemText}
		<div class="problem" role="alert">
			<p>{problemText}</p>
			<button type="button" onclick={() => sender?.discard()}>{strings.queue.discard}</button>
		</div>
	{/if}
	<p class="visually-hidden" aria-live="polite">{announce}</p>
</main>

{#if endOpen && shown}
	<EndMatchSheet
		view={shown}
		replay={engine ? replayLocal : null}
		onconfirm={endMatch}
		onclose={() => (endOpen = false)}
	/>
{/if}
<ShareSheet bind:open={shareOpen} scoring={links.scoring} viewing={links.viewing} />
<ConflictSheet
	conflict={sending.conflict}
	resolving={sending.resolving}
	onkeepserver={keepServer}
	onkeepmine={keepMine}
/>

<style>
	.fence {
		position: relative;
		background: var(--glass);
	}
	.fence.court {
		height: 100vh;
		height: 100dvh;
		overflow: hidden;
	}
	.fence.board {
		min-height: 100vh;
		min-height: 100dvh;
		display: flex;
		flex-direction: column;
	}
	.fence.board > :global(.board) {
		flex: 1;
	}
	/* With a banner the court view takes what is left of the screen below it. */
	.fence.court.with-banner {
		display: flex;
		flex-direction: column;
	}
	.fence.court.with-banner > :global(.court) {
		flex: 1;
		min-height: 0;
		height: auto;
	}
	.fence-banner {
		flex: none;
	}
	.message {
		min-height: 100dvh;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 12px;
		padding: 16px;
		text-align: center;
		color: var(--muted);
	}
	.sync {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		font-size: 12px;
		padding: 3px 10px;
		border-radius: 999px;
		white-space: nowrap;
	}
	.sync.court {
		color: #fff;
		background: rgba(5, 11, 18, 0.55);
	}
	.sync.board {
		color: var(--muted);
		border: 1px solid var(--line);
	}
	.sync.off {
		color: #fff;
		background: var(--warn-fill);
		border-color: var(--warn-fill);
	}
	.dot {
		width: 7px;
		height: 7px;
		border-radius: 50%;
		background: var(--ball);
		box-shadow: 0 0 0 1px rgba(5, 11, 18, 0.4);
	}
	.court-left,
	.court-right {
		display: flex;
		gap: 8px;
	}
	.court-left {
		justify-content: flex-end;
	}
	/* End match floats above the sync state: on a small phone the row of buttons has no room for it. */
	.court-centre {
		position: relative;
		align-self: stretch;
		display: flex;
		align-items: center;
	}
	.court-centre .end {
		position: absolute;
		bottom: calc(100% + 8px);
		left: 50%;
		transform: translateX(-50%);
	}
	.tool.end {
		padding: 0 14px;
		font-size: 14px;
		font-weight: 650;
		white-space: nowrap;
	}
	.finished {
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: 6px;
		padding: 18px 20px;
		border-radius: 18px;
		background: var(--panel);
		color: var(--ink);
		border: 1px solid var(--line);
		box-shadow: 0 20px 40px -24px rgba(11, 34, 54, 0.45);
		text-align: center;
	}
	.winner {
		margin: 0;
		font-size: clamp(22px, 4vw, 36px);
		font-weight: 800;
		font-variation-settings: 'wdth' 75;
		line-height: 1.1;
	}
	.summary {
		margin: 0;
		color: var(--muted);
		font-feature-settings: 'tnum';
	}
	.new {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		min-height: var(--tap);
		padding: 0 22px;
		margin-top: 6px;
		border-radius: 14px;
		background: var(--ink);
		color: var(--glass);
		font-weight: 650;
		text-decoration: none;
	}
	.finished-actions {
		display: flex;
		flex-wrap: wrap;
		justify-content: center;
		gap: 10px;
	}
	.new.secondary {
		background: transparent;
		color: var(--ink);
		border: 1px solid var(--line);
	}
	.problem {
		position: fixed;
		left: 16px;
		right: 16px;
		bottom: 16px;
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 10px;
		margin: 0 auto;
		max-width: 40rem;
		padding: 12px 14px;
		border-radius: 14px;
		background: var(--warn-fill);
		color: #fff;
		z-index: 2;
	}
	.problem p {
		flex: 1 1 14rem;
		margin: 0;
	}
	.problem button {
		min-height: var(--tap);
		padding: 0 16px;
		border-radius: 12px;
		border: 0;
		background: #fff;
		/* The button is white in both themes, so its text stays dark (--ink is light in dark). */
		color: #0b2236;
		font-weight: 650;
	}
	.notice {
		position: fixed;
		left: 50%;
		top: 16px;
		transform: translateX(-50%);
		max-width: calc(100vw - 32px);
		margin: 0;
		padding: 8px 14px;
		border-radius: 12px;
		background: var(--ink);
		color: var(--glass);
		font-size: 14px;
		z-index: 2;
	}
</style>
