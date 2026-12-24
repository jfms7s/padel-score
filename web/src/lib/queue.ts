// The fence screen's taps on their way to the server, and the ones that wait for it.
//
// Online, each tap is a live command, sent one at a time in tap order (two in flight could land
// swapped). A request that never reached the server is resent unchanged, same client_id, with
// backoff: client_id makes the resend idempotent.
//
// Once a send fails on the network (or the stream reports offline) taps are queued instead, on
// top of the last server view seen (the base). On reconnect the whole queue goes as one batch
// that must land on that base revision. If the server moved meanwhile (the watch kept scoring)
// it answers with a conflict, and nothing is merged silently: the page shows both scores and
// someone picks one. "Keep this phone's score" replaces the server's events so it ends at
// exactly the score the sheet showed for this phone.
//
// Once the coordinator types the result, the match is locked to scoring links: any send answered
// 409 locked drops every tap still waiting here (they can't apply), takes the server's view and
// says how many went. It never opens the choice: the coordinator's result is the score.
//
// Everything here is kept in the store under `padel-score:queue:{token}` after every change, so
// a reload loses nothing: a request already out is resent with its client_id.

import { ApiError, type CommandOutcome } from './api';
import { overlayTaps } from './fence';
import { strings } from './strings';
import { isEvent } from './guards';
import { backoffDelay } from './stream';
import type {
	Command,
	CommandRequest,
	ErrorKind,
	Event,
	Format,
	MatchView,
	ReplaceRequest,
	ReplayResult,
	Start,
	Team,
	ViewEvent
} from './types';
import type { StorageLike } from './setup';

export type Intent = { kind: 'point'; team: Team } | { kind: 'end' } | { kind: 'undo' };
/** An intent that adds an event; an undo takes one back. */
type Tap = Exclude<Intent, { kind: 'undo' }>;

const tapCommand = (tap: Tap): Command =>
	tap.kind === 'end' ? { kind: 'time_up' } : { kind: 'point', team: tap.team };

/** A live tap on its way (or about to be). */
export interface Pending {
	intent: Intent;
	/** The revision this tap was made on, or once sent, its request's base_revision. */
	base: number;
	/** It has gone to the server at least once, so a server view may already hold it. */
	sent: boolean;
}

export type DropReason =
	| { kind: 'rejected'; error: ErrorKind }
	| { kind: 'conflict' }
	| { kind: 'nothing' }
	/** An undo queued behind a tap that was dropped: it would undo the wrong point. */
	| { kind: 'cancelled' }
	/** More taps queued offline than one request can carry. */
	| { kind: 'full' }
	/** The coordinator entered the result: this tap and the `count` waiting with it (all). */
	| { kind: 'locked'; count: number }
	| { kind: 'failed'; message: string };

export interface Dropped {
	intent: Intent;
	reason: DropReason;
}

/** Why the queued taps can't go as they are. They stay until discarded or changed. */
export type Problem = { kind: 'rejected'; error: ErrorKind } | { kind: 'failed'; message: string };

export interface Conflict {
	/** The score on the server. */
	server: MatchView;
	/** The score on this phone: the last view it saw (the base), then its taps. Null when the
	 *  engine can't score them (not loaded, or it refuses a tap). */
	mine: MatchView | null;
}

export interface QueueState {
	/** Live taps, in order. */
	pending: Pending[];
	/** Taps made offline, in order, waiting for the batch. */
	queued: Intent[];
	/** How many of `queued` (from the front) are in the request on its way. */
	sending: number;
	/** The revision the queued taps were made on. */
	base: number | null;
	/** Taps are being queued rather than sent live. */
	offline: boolean;
	/** The server moved while this phone was offline: someone has to pick a score. */
	conflict: Conflict | null;
	/** "Keep this phone's score" is on its way. */
	resolving: boolean;
	problem: Problem | null;
	/** Something here isn't settled on the server yet (kept in the store; warn on unload). */
	unsaved: boolean;
}

type FlushOutcome =
	| { status: 'idle' }
	| { status: 'applied' }
	| { status: 'conflict'; conflict: Conflict }
	| { status: 'rejected'; problem: Problem }
	/** The coordinator entered the result: the queue was dropped. */
	| { status: 'locked' }
	/** It didn't reach the server; it is being retried. */
	| { status: 'offline' };

interface QueueApi {
	post(token: string, req: CommandRequest): Promise<CommandOutcome>;
	replace(token: string, req: ReplaceRequest): Promise<CommandOutcome>;
}

export type Replay = (format: Format, start: Start, events: Event[]) => ReplayResult;

type Timer = ReturnType<typeof setTimeout>;

interface QueueHost {
	/** The latest server view the page holds. */
	view(): MatchView | null;
	newClientId(): string;
	/** A monotonic clock in ms for the double-tap guard (default `performance.now`). */
	now?(): number;
	setTimeout(f: () => void, ms: number): Timer;
	clearTimeout(t: Timer): void;
	/** A view the server answered with (applied or conflict). */
	onView(view: MatchView): void;
	onDropped(dropped: Dropped): void;
	onState(state: QueueState): void;
}

/**
 * The server takes at most this many commands in one request (crates/server MAX_COMMANDS). A
 * batch and a replace each go whole, so no more taps than this are queued.
 */
export const MAX_COMMANDS = 1000;
/** A point tap this soon after the last one counted is a bounce or a double tap: ignored. */
export const TAP_DEBOUNCE_MS = 700;
/** A live point that conflicts is resent fresh this many times before it is given up. */
const MAX_CONFLICTS = 3;

export const queueKey = (token: string) => `padel-score:queue:${token}`;

interface Simulated {
	events: ViewEvent[];
	commands: Command[];
	/** Undos that found nothing left to undo. */
	skipped: number;
}

/**
 * Play `intents` over `events` the way the server would: a point or end appends with the next seq
 * past `headSeq` (seqs are never reused), an undo takes back the latest event, whatever made it.
 * The commands are what to send for that: an undo names the seq it takes back.
 */
function simulate(events: ViewEvent[], headSeq: number, intents: Intent[]): Simulated {
	const out = [...events];
	const commands: Command[] = [];
	let next = headSeq;
	let skipped = 0;
	for (const intent of intents) {
		if (intent.kind !== 'undo') {
			const event: Event = intent.kind === 'end' ? 'time_up' : { point: intent.team };
			// A local guess; the server's answer replaces it with the recorded time.
			out.push({ seq: ++next, event, at: Math.floor(Date.now() / 1000) });
			commands.push(tapCommand(intent));
			continue;
		}
		const last = out.pop();
		if (last) commands.push({ kind: 'undo', target_seq: last.seq });
		else skipped++;
	}
	return { events: out, commands, skipped };
}

function scored(view: MatchView, events: ViewEvent[], replay: Replay): MatchView | null {
	try {
		const out = replay(
			view.format,
			view.start,
			events.map((e) => e.event)
		);
		return 'ok' in out ? { ...view, events, score: out.ok } : null;
	} catch {
		// The engine isn't loaded.
		return null;
	}
}

/**
 * What to show: the server's view with the taps not in it yet laid over. Live taps as
 * `overlayTaps` decides; the queued ones replayed on top. The taps of a batch on its way
 * are left out once a view newer than their base is in, since it holds them (or the conflict
 * choice is coming), and all of them while that choice is open. Falls back to the server's view when the engine can't score.
 */
export function localView(server: MatchView, state: QueueState, replay: Replay): MatchView {
	const live = overlayTaps(server, state.pending);
	const held = state.base !== null && server.revision > state.base ? state.sending : 0;
	// While the choice is open the screen shows the server's score; the sheet shows both.
	const queued = state.conflict ? [] : state.queued.slice(held);
	const intents = [...live, ...queued];
	if (intents.length === 0) return server;
	const sim = simulate(server.events, server.head_seq, intents);
	return scored(server, sim.events, replay) ?? server;
}

/** The events this phone wants: what it saw last (the base), then its own taps. */
function target(base: Base, intents: Intent[]): ViewEvent[] {
	return simulate(base.events, base.head_seq, intents).events;
}

/** The score on this phone in a conflict, as the phone had it: the base, then `intents`. */
export function mineView(server: MatchView, base: Base, intents: Intent[], replay: Replay): MatchView | null {
	return scored(server, target(base, intents), replay);
}

/**
 * The replace that turns the server's effective events into `wanted`, exactly: keep the
 * longest run both agree on (the same rows, so the same seqs, and only rows from the base:
 * this phone's own taps have no seq yet), then put the rest of `wanted` back as new events.
 * Null when they are already the same.
 */
function replacePlan(
	server: ViewEvent[],
	wanted: ViewEvent[],
	baseHead: number
): { base_seq: number; commands: Command[] } | null {
	let k = 0;
	while (k < server.length && k < wanted.length && wanted[k]!.seq <= baseHead && server[k]!.seq === wanted[k]!.seq) k++;
	if (k === wanted.length) {
		if (k === server.length) return null;
		// Mine is a prefix of the server's. A replace needs a command, so with nothing of mine
		// left undo the first event; otherwise put the last agreed one back.
		if (k === 0) return { base_seq: server[0]!.seq, commands: [{ kind: 'undo', target_seq: server[0]!.seq }] };
		k -= 1;
	}
	const commands = wanted
		.slice(k)
		.map((e): Command => (e.event === 'time_up' ? { kind: 'time_up' } : { kind: 'point', team: e.event.point }));
	return { base_seq: k === 0 ? 0 : wanted[k - 1]!.seq, commands };
}

interface Base {
	revision: number;
	head_seq: number;
	events: ViewEvent[];
}

interface StoredJob {
	id: number;
	intent: Intent;
	base: number;
	req: CommandRequest | null;
	after: number | null;
	target: number | 'none' | null;
	conflicts: number;
	offline?: boolean;
}

interface Outstanding {
	kind: 'batch' | 'replace';
	/** How many of the queued taps (from the front) it carries. */
	count: number;
	req: CommandRequest | ReplaceRequest;
}

interface QueuedItem {
	intent: Intent;
	/** For an undo made while a live tap was still on its way: that tap's job id. */
	after: number | null;
}

interface Stored {
	v: 1;
	next: number;
	jobs: StoredJob[];
	queued: QueuedItem[];
	/** Live taps that landed on top of someone else's: on the server already, but part of mine. */
	carried: Intent[];
	base: Base | null;
	outstanding: Outstanding | null;
}

type Check = (v: unknown) => boolean;
const obj = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);
const int: Check = (v) => Number.isInteger(v) && (v as number) >= 0;
const str: Check = (v) => typeof v === 'string';
const arr =
	(c: Check): Check =>
	(v) =>
		Array.isArray(v) && v.every(c);
const nul =
	(c: Check): Check =>
	(v) =>
		v === null || c(v);
const team: Check = (v) => v === 'a' || v === 'b';
const bare: Check = (v) => v === 'end' || v === 'undo';
const intent: Check = (v) =>
	obj(v) && ((v.kind === 'point' && team(v.team)) || (bare(v.kind) && Object.keys(v).length === 1));
const command: Check = (v) =>
	obj(v) && ((v.kind === 'point' && team(v.team)) || v.kind === 'time_up' || (v.kind === 'undo' && int(v.target_seq)));
const request: Check = (v) =>
	obj(v) &&
	str(v.client_id) &&
	int(v.base_revision) &&
	arr(command)(v.commands) &&
	(typeof v.batch === 'boolean' || int(v.base_seq));
const baseShape: Check = (v) =>
	obj(v) && int(v.revision) && int(v.head_seq) && arr((e) => obj(e) && int(e.seq) && isEvent(e.event))(v.events);
const job: Check = (v) =>
	obj(v) &&
	int(v.id) &&
	intent(v.intent) &&
	int(v.base) &&
	nul(request)(v.req) &&
	nul(int)(v.after) &&
	(v.target === null || v.target === 'none' || int(v.target)) &&
	int(v.conflicts) &&
	// Missing in queues stored before the flag existed: not offline.
	(v.offline === undefined || typeof v.offline === 'boolean');
const stored: Check = (v) =>
	obj(v) &&
	v.v === 1 &&
	int(v.next) &&
	arr(job)(v.jobs) &&
	arr((q) => obj(q) && intent(q.intent) && nul(int)(q.after))(v.queued) &&
	arr(intent)(v.carried) &&
	nul(baseShape)(v.base) &&
	nul((o) => obj(o) && (o.kind === 'batch' || o.kind === 'replace') && int(o.count) && request(o.req))(v.outstanding);

/** What was stored for a token; `raw` is the string as read. */
type Loaded = { kind: 'none' } | { kind: 'ok'; value: Stored; raw: string } | { kind: 'discarded'; raw: string };

function load(storage: StorageLike, key: string): Loaded {
	let raw: string | null;
	try {
		raw = storage.getItem(key);
	} catch {
		return { kind: 'none' };
	}
	if (raw === null) return { kind: 'none' };
	try {
		const value: unknown = JSON.parse(raw);
		if (stored(value)) return { kind: 'ok', value: value as Stored, raw };
	} catch {
		// Unreadable: discarded below.
	}
	return { kind: 'discarded', raw };
}

/**
 * The taps a stopped queue left in `storage` for `token`, whose match has left this court (its
 * old scorer token now answers 404, so they can never be sent). Removes them and returns how
 * many there were: live ones never answered and queued ones. 0 when nothing (or nothing
 * readable) was stored, or the store can't be read. Never throws.
 */
export function takeAbandoned(storage: StorageLike, token: string): number {
	const key = queueKey(token);
	const loaded = load(storage, key);
	if (loaded.kind === 'none') return 0;
	try {
		storage.removeItem(key);
	} catch {
		// Blocked: nothing to report either way.
		return 0;
	}
	return loaded.kind === 'ok' ? loaded.value.jobs.length + loaded.value.queued.length : 0;
}

interface Job {
	id: number;
	intent: Intent;
	base: number;
	/** Fixed at the first send so a resend is the same request. */
	req: CommandRequest | null;
	/** For an undo: the job queued just ahead of it. If that one is dropped, so is this. */
	after: Job | null;
	/** For an undo behind a job that landed: the seq that job's answer ended on ('none': nothing). */
	target: number | 'none' | null;
	attempt: number;
	conflicts: number;
	/** It was out when the line dropped: where it lands decides whether it was merged. */
	offline: boolean;
}

type Mode = 'live' | 'offline' | 'conflict' | 'rejected';

export function createQueue(token: string, storage: StorageLike, api: QueueApi, replay: Replay, host: QueueHost) {
	const key = queueKey(token);
	let jobs: Job[] = [];
	let queued: QueuedItem[] = [];
	let carried: Intent[] = [];
	let base: Base | null = null;
	let outstanding: Outstanding | null = null;
	let nextId = 1;
	let mode: Mode = 'live';
	let conflictView: MatchView | null = null;
	let problem: Problem | null = null;
	/** Whether to try the batch: the line is believed up. */
	let online = true;
	let busy = false;
	let stopped = false;
	let retry: Timer | null = null;
	let attempt = 0;
	let waiters: ((o: FlushOutcome) => void)[] = [];
	/** When the last point tap that counted came in (host.now). */
	let lastPoint: number | null = null;
	const now = () => (host.now ? host.now() : performance.now());

	const loaded = load(storage, key);
	/**
	 * The stored string this queue last read or wrote. Another tab on the same token shares the
	 * key: a queue removes only what it put there (or found there), never that tab's taps.
	 */
	let ours: string | null = loaded.kind === 'none' ? null : loaded.raw;
	if (loaded.kind === 'ok') {
		const s = loaded.value;
		const byId = new Map<number, Job>();
		jobs = s.jobs.map((j) => {
			const restored: Job = {
				...j,
				after: j.after === null ? null : (byId.get(j.after) ?? null),
				attempt: 0,
				offline: j.offline ?? false
			};
			byId.set(j.id, restored);
			return restored;
		});
		queued = s.queued;
		carried = s.carried;
		base = s.base;
		outstanding = s.outstanding;
		nextId = Math.max(s.next, ...s.jobs.map((j) => j.id + 1));
		// Anything that can still end in the choice keeps the queue out of live sending.
		if (queued.length > 0 || outstanding !== null || carried.length > 0 || jobs.some((j) => j.offline)) {
			mode = 'offline';
		}
	} else if (loaded.kind === 'discarded') {
		forget();
	}

	function forget() {
		try {
			const current = storage.getItem(key);
			// Someone else's taps (another tab's): theirs to keep. Two tabs that both hold taps
			// stay last-writer-wins; only an idle queue holds back.
			if (current !== null && current !== ours) return;
			storage.removeItem(key);
			ours = null;
		} catch {
			// Nothing to keep anyway.
		}
	}

	function persist() {
		if (!unsaved()) return forget();
		const s: Stored = {
			v: 1,
			next: nextId,
			jobs: jobs.map((j) => ({
				id: j.id,
				intent: j.intent,
				base: j.base,
				req: j.req,
				after: j.after?.id ?? null,
				target: j.target,
				conflicts: j.conflicts,
				offline: j.offline
			})),
			queued,
			carried,
			base,
			outstanding
		};
		try {
			const raw = JSON.stringify(s);
			storage.setItem(key, raw);
			ours = raw;
		} catch {
			// A full or blocked store: the queue still lives as long as the page.
		}
	}

	function conflictOf(): Conflict | null {
		if (mode !== 'conflict' || !conflictView) return null;
		return { server: conflictView, mine: mineView(conflictView, base ?? snapshot(conflictView), mine(), replay) };
	}

	/** Taps not settled on the server yet: worth keeping in the store, and a warning on unload. */
	const unsaved = () => jobs.length > 0 || queued.length > 0 || carried.length > 0 || outstanding !== null;

	const mine = (): Intent[] => [...carried, ...queued.map((q) => q.intent)];

	const state = (): QueueState => ({
		pending: jobs.map((j) => ({ intent: j.intent, base: j.base, sent: j.req !== null })),
		queued: queued.map((q) => q.intent),
		sending: outstanding?.count ?? 0,
		base: base?.revision ?? null,
		offline: mode !== 'live',
		conflict: conflictOf(),
		resolving: outstanding?.kind === 'replace',
		problem,
		unsaved: unsaved()
	});

	/** After every change: keep it, tell the page. */
	function changed() {
		persist();
		host.onState(state());
	}

	function resolve(o: FlushOutcome) {
		const w = waiters;
		waiters = [];
		for (const f of w) f(o);
	}

	function snapshot(view: MatchView): Base {
		return { revision: view.revision, head_seq: view.head_seq, events: view.events };
	}

	/** Back to live sending once nothing waits for a batch and the line is up. */
	function settle() {
		if (mode !== 'offline' || !online || outstanding !== null) return;
		if (queued.length > 0 || carried.length > 0) return;
		// A tap out since the line dropped decides once it lands.
		if (jobs.some((j) => j.offline)) return;
		mode = 'live';
		base = null;
		carried = [];
	}

	/** The queue changed by a tap: a stuck queue gets another go. */
	function retake() {
		if (mode === 'rejected') {
			mode = 'offline';
			problem = null;
		}
	}

	function enqueueLive(intent: Intent, after: Job | null = null) {
		jobs.push({
			id: nextId++,
			intent,
			base: host.view()?.revision ?? 0,
			req: null,
			after,
			target: null,
			attempt: 0,
			conflicts: 0,
			offline: false
		});
		changed();
		void pump();
	}

	function queue(item: QueuedItem): boolean {
		if (!base) {
			const view = host.view();
			if (!view) return false;
			base = snapshot(view);
		}
		if (queued.length >= MAX_COMMANDS) {
			host.onDropped({ intent: item.intent, reason: { kind: 'full' } });
			return true;
		}
		queued.push(item);
		retake();
		changed();
		void pump();
		return true;
	}

	/**
	 * A point tap. Returns false when it is ignored: the queue is stopped, or it came within
	 * TAP_DEBOUNCE_MS of the last point that counted (for either team), as a bounce or a fat
	 * finger does. Each tap gets its own client_id, so the server can't tell those apart.
	 */
	function point(team: Team): boolean {
		if (stopped) return false;
		const t = now();
		// A clock that went back counts as a fresh start rather than a long silence.
		if (lastPoint !== null && t >= lastPoint && t - lastPoint < TAP_DEBOUNCE_MS) return false;
		lastPoint = t;
		send({ kind: 'point', team });
		return true;
	}

	function send(intent: Tap) {
		if (mode === 'live' || !queue({ intent, after: null })) enqueueLive(intent);
	}

	/** End the match. Never debounced: it was confirmed, and a point right after it is no bounce. */
	function end() {
		if (stopped) return;
		// A second end would have the server refuse the whole batch (match_over), points and all.
		const newest = queued.at(-1) ?? jobs.at(-1);
		if (newest?.intent.kind === 'end') return;
		lastPoint = null;
		send({ kind: 'end' });
	}

	function undo() {
		if (stopped) return;
		// Undo is never debounced, and a point right after it is a correction, not a bounce.
		lastPoint = null;
		if (mode === 'live') return undoLive();
		if (takeBackQueuedTap()) return;
		if (queued.length === 0 && jobs.length > 0) return undoBehindLiveTaps();
		queueUndo();
	}

	/** Offline undo of the newest queued point or end, if it isn't in the request on its way. */
	function takeBackQueuedTap(): boolean {
		const tail = queued.at(-1);
		if (!tail || tail.intent.kind === 'undo' || queued.length <= (outstanding?.count ?? 0)) return false;
		queued.pop();
		retake();
		settle();
		changed();
		void pump();
		return true;
	}

	/** Undo with only live taps outstanding: take back one not sent yet, else wait behind the last. */
	function undoBehindLiveTaps() {
		const last = jobs.at(-1);
		if (last && last.intent.kind !== 'undo' && last.req === null) {
			jobs.pop();
			changed();
			return;
		}
		// It undoes the live tap still on its way, once that one lands.
		if (!queue({ intent: { kind: 'undo' }, after: last?.id ?? null })) undoLive();
	}

	/** Queue an undo for the batch, or refuse it when there is nothing left to undo. */
	function queueUndo() {
		const on = base ?? (host.view() ? snapshot(host.view() as MatchView) : null);
		const all = [...queued.map((q) => q.intent), { kind: 'undo' } as Intent];
		if (!on || simulate(on.events, on.head_seq, all).skipped > 0) {
			host.onDropped({ intent: { kind: 'undo' }, reason: { kind: 'nothing' } });
			return;
		}
		queue({ intent: { kind: 'undo' }, after: null });
	}

	/**
	 * Online undo: a tap still waiting to be sent is simply taken back here and never
	 * sent; otherwise the undo waits behind whatever is queued and names the latest event when
	 * its turn comes.
	 */
	function undoLive() {
		const tail = jobs.at(-1);
		if (tail && tail.intent.kind !== 'undo' && tail.req === null) {
			jobs.pop();
			changed();
			return;
		}
		enqueueLive({ kind: 'undo' }, tail ?? null);
	}

	function drop(job: Job, reason: DropReason) {
		const i = jobs.indexOf(job);
		if (i < 0) return;
		jobs.splice(i, 1);
		host.onDropped({ intent: job.intent, reason });
		for (const j of jobs.filter((q) => q.after === job)) drop(j, { kind: 'cancelled' });
		const bound = queued.filter((q) => q.after === job.id);
		if (bound.length > 0) {
			queued = queued.filter((q) => q.after !== job.id);
			for (const q of bound) host.onDropped({ intent: q.intent, reason: { kind: 'cancelled' } });
		}
		settle();
		changed();
	}

	function scheduleRetry() {
		retry = host.setTimeout(() => {
			retry = null;
			online = true;
			void pump();
		}, backoffDelay(attempt++));
	}

	/** What the pump does next, or null to wait (a view, a retry, new taps). */
	type Step = { do: 'live'; job: Job } | { do: 'replace' | 'carried' | 'batch' };

	function nextStep(): Step | null {
		const job = jobs[0];
		if (job) return liveStep(job);
		if (outstanding?.kind === 'replace') return { do: 'replace' };
		return mode === 'offline' && online ? offlineStep() : null;
	}

	function liveStep(job: Job): Step | null {
		// An undo that names the latest event needs a view to find it: wait for one
		// (viewArrived) rather than drop it as having nothing to undo.
		const needsView = job.req === null && job.intent.kind === 'undo' && job.target === null;
		return needsView && !host.view() ? null : { do: 'live', job };
	}

	/** The line is up and nothing is live: ask about carried taps, or send the queue as a batch. */
	function offlineStep(): Step | null {
		if (!outstanding && queued.length === 0 && carried.length > 0) {
			// No view to ask against yet: nothing changes, so stop here rather than pump again
			// (that would recurse without end). viewArrived() comes back once there is one.
			return host.view() ? { do: 'carried' } : null;
		}
		if (outstanding !== null || (base !== null && queued.length > 0)) return { do: 'batch' };
		return null;
	}

	async function runStep(step: Step) {
		if (step.do === 'live') return sendLive(step.job);
		if (step.do === 'carried') return askAboutCarried();
		if (step.do === 'batch') buildBatch();
		await sendOutstanding();
	}

	async function pump(): Promise<void> {
		if (busy || stopped || retry !== null) return;
		busy = true;
		try {
			const step = nextStep();
			if (!step) return;
			await runStep(step);
		} catch (e) {
			// Never a job left silently unsent: whatever threw (making a client id, say), what
			// was going out is still queued, and goes again after the backoff.
			console.error('queue: sending failed, will retry', e);
			if (!stopped && retry === null) scheduleRetry();
			return;
		} finally {
			busy = false;
		}
		void pump();
	}

	function command(job: Job): Command | null {
		if (job.intent.kind !== 'undo') return tapCommand(job.intent);
		if (job.target === 'none') return null;
		if (job.target !== null) return { kind: 'undo', target_seq: job.target };
		const last = host.view()?.events.at(-1);
		return last ? { kind: 'undo', target_seq: last.seq } : null;
	}

	/** Fix the request a live tap goes as. Drops the tap and returns null when it names nothing. */
	function prepareLive(job: Job): CommandRequest | null {
		if (job.req) return job.req;
		const cmd = command(job);
		if (!cmd) {
			drop(job, { kind: 'nothing' });
			return null;
		}
		job.req = {
			client_id: host.newClientId(),
			batch: false,
			base_revision: host.view()?.revision ?? 0,
			commands: [cmd]
		};
		// Once out, the tap shows until a view newer than the one it was sent on.
		job.base = job.req.base_revision;
		changed();
		return job.req;
	}

	async function sendLive(job: Job) {
		const req = prepareLive(job);
		if (!req) return;
		let out: CommandOutcome;
		try {
			out = await api.post(token, req);
		} catch (e) {
			if (stopped) return;
			return liveFailed(job, e);
		}
		if (stopped) return;
		job.attempt = 0;
		attempt = 0;
		online = true;
		switch (out.status) {
			case 'locked':
				return lockedOut(out.view);
			case 'applied':
				return liveApplied(job, out.view);
			case 'conflict':
				return liveConflict(job, out.view);
			case 'rejected':
				return drop(job, { kind: 'rejected', error: out.kind });
		}
	}

	/** A live send threw: a lost line goes offline and retries the same request, anything else drops the tap. */
	function liveFailed(job: Job, e: unknown) {
		if (e instanceof ApiError && e.retryable) {
			goOffline();
			changed();
			attempt = job.attempt;
			scheduleRetry();
			job.attempt = attempt;
			return;
		}
		return drop(job, failure(e));
	}

	function liveApplied(job: Job, view: MatchView) {
		host.onView(view);
		jobs.shift();
		// The taps behind this one were made on top of it.
		for (const j of jobs) j.base = Math.max(j.base, view.revision);
		// An undo bound behind it undoes what it made: its answer's latest event.
		const landed = view.events.at(-1)?.seq ?? 'none';
		for (const j of jobs) if (j.after === job) j.target = landed;
		if (job.offline) adopt(job, view);
		settle();
		changed();
	}

	function liveConflict(job: Job, view: MatchView) {
		host.onView(view);
		// A live point or end appends whatever the score: send it again as a new command. An undo
		// named an event that is no longer the latest, so it no longer means what was asked.
		if (job.intent.kind !== 'undo' && job.conflicts++ < MAX_CONFLICTS) {
			job.req = null;
			job.base = view.revision;
			changed();
			return;
		}
		return drop(job, { kind: 'conflict' });
	}

	/** A send that failed for good, as the reason shown for it. */
	function failure(e: unknown): { kind: 'failed'; message: string } {
		return { kind: 'failed', message: e instanceof Error ? e.message : String(e) };
	}

	/**
	 * A live tap that was out when the line dropped has landed. If it landed straight on the
	 * revision it was sent on, the queue builds on its answer. If someone else's commands got in
	 * first, the queue stays on the old base (so nothing merges silently) and the tap is carried
	 * into "mine" for the choice, which opens even with nothing else queued.
	 */
	function adopt(job: Job, view: MatchView) {
		if (!base || view.revision <= base.revision) return;
		if (view.revision > job.base + 1) carried.push(job.intent);
		else base = snapshot(view);
	}

	/**
	 * The line dropped. The queue's base is the last view seen; a tap that never went joins the
	 * queue on it (sent later, it would land live on whatever the server has by then), and the
	 * one still out is marked so where it lands gets checked.
	 */
	function goOffline() {
		online = false;
		if (mode === 'live') mode = 'offline';
		if (!base) {
			const view = host.view();
			if (view) base = snapshot(view);
		}
		if (!base) return;
		const out: Job[] = [];
		for (const j of jobs) {
			if (j.req === null) {
				requeue(j);
				continue;
			}
			j.offline = true;
			out.push(j);
		}
		jobs = out;
	}

	/** A live tap that never went out joins the offline queue (or is dropped when it is full). */
	function requeue(j: Job) {
		const after = j.after && j.after.req !== null && jobs.includes(j.after) ? j.after.id : null;
		if (queued.length < MAX_COMMANDS) queued.push({ intent: j.intent, after });
		else host.onDropped({ intent: j.intent, reason: { kind: 'full' } });
	}

	/** Only carried taps: they are on the server, but landed on someone else's. Ask. */
	function askAboutCarried() {
		const view = host.view();
		if (!view) return;
		conflictView = view;
		mode = 'conflict';
		openChoice();
	}

	/** The server's and this phone's scores are both on show: tell the page, and whoever flushed. */
	function openChoice() {
		changed();
		const c = conflictOf();
		if (c) resolve({ status: 'conflict', conflict: c });
	}

	function buildBatch() {
		if (outstanding || !base) return;
		const count = queued.length;
		const sim = simulate(
			base.events,
			base.head_seq,
			queued.slice(0, count).map((q) => q.intent)
		);
		if (sim.commands.length === 0) {
			queued.splice(0, count);
			settle();
			changed();
			resolve({ status: 'idle' });
			return;
		}
		outstanding = {
			kind: 'batch',
			count,
			req: { client_id: host.newClientId(), batch: true, base_revision: base.revision, commands: sim.commands }
		};
		changed();
	}

	async function sendOutstanding() {
		const o = outstanding;
		if (!o) return;
		let out: CommandOutcome;
		try {
			out =
				o.kind === 'batch'
					? await api.post(token, o.req as CommandRequest)
					: await api.replace(token, o.req as ReplaceRequest);
		} catch (e) {
			if (stopped) return;
			return outstandingFailed(e);
		}
		if (stopped) return;
		attempt = 0;
		online = true;
		switch (out.status) {
			case 'locked':
				return lockedOut(out.view);
			case 'applied':
				return outstandingApplied(o, out.view);
			case 'conflict':
				return outstandingConflict(out.view);
			case 'rejected':
				return stuck({ kind: 'rejected', error: out.kind });
		}
	}

	/** A batch or replace threw: a lost line retries later, anything else leaves the queue stuck. */
	function outstandingFailed(e: unknown) {
		if (e instanceof ApiError && e.retryable) {
			online = false;
			changed();
			scheduleRetry();
			resolve({ status: 'offline' });
			return;
		}
		return stuck(failure(e));
	}

	function outstandingApplied(o: Outstanding, view: MatchView) {
		host.onView(view);
		queued.splice(0, o.count);
		outstanding = null;
		carried = [];
		conflictView = null;
		base = queued.length > 0 ? snapshot(view) : null;
		mode = 'offline';
		settle();
		changed();
		resolve({ status: 'applied' });
	}

	function outstandingConflict(view: MatchView) {
		host.onView(view);
		// Never saved by the server: the next try gets a fresh client_id.
		outstanding = null;
		conflictView = view;
		mode = 'conflict';
		openChoice();
	}

	/**
	 * The match is locked (the coordinator typed the result): no tap here can apply. Drop them
	 * all, live and queued, and report them as one; the server's view is the score.
	 */
	function lockedOut(view: MatchView) {
		const all = [...jobs.map((j) => j.intent), ...queued.map((q) => q.intent)];
		jobs = [];
		queued = [];
		carried = [];
		base = null;
		outstanding = null;
		conflictView = null;
		problem = null;
		online = true;
		mode = 'live';
		if (retry !== null) {
			host.clearTimeout(retry);
			retry = null;
		}
		host.onView(view);
		const first = all[0];
		if (first) host.onDropped({ intent: first, reason: { kind: 'locked', count: all.length } });
		changed();
		resolve({ status: 'locked' });
	}

	/** The server won't take the queue as it stands. It stays, for the scorer to change or drop. */
	function stuck(p: Problem) {
		outstanding = null;
		conflictView = null;
		problem = p;
		mode = 'rejected';
		changed();
		resolve({ status: 'rejected', problem: p });
	}

	function wait(): Promise<FlushOutcome> {
		return new Promise((r) => waiters.push(r));
	}

	/** The line is (maybe) back: try now rather than after the backoff. */
	function reconnect() {
		if (stopped) return;
		online = true;
		if (retry !== null) {
			host.clearTimeout(retry);
			retry = null;
		}
		settle();
		changed();
		void pump();
	}

	function clear() {
		queued = [];
		carried = [];
		base = null;
		outstanding = null;
		conflictView = null;
		problem = null;
		mode = online ? 'live' : 'offline';
		changed();
		void pump();
	}

	// Taps left from before a reload go now, but not inside this call: a page that creates the
	// queue in an effect would otherwise take whatever pump reads (host.view()) as one of the
	// effect's dependencies, and rebuild the queue on every new view.
	if (loaded.kind === 'ok')
		queueMicrotask(() => {
			if (!stopped) void pump();
		});

	return {
		point,
		end,
		undo,
		state,
		/** Whether a stored queue couldn't be read and was dropped (say so). */
		discardedOnLoad: loaded.kind === 'discarded',
		/** The stream's view of the line. */
		connection(status: 'live' | 'offline') {
			if (status === 'live') return reconnect();
			if (stopped) return;
			goOffline();
			changed();
		},
		reconnect,
		/** The page has a new server view: a choice that waited for one can open now. */
		viewArrived() {
			if (!stopped && !busy) void pump();
		},
		/** Send the queue now; resolves with what came of it. */
		flush(): Promise<FlushOutcome> {
			if (mode === 'conflict') {
				const c = conflictOf();
				return Promise.resolve(c ? { status: 'conflict', conflict: c } : { status: 'idle' });
			}
			if (mode === 'rejected' && problem) return Promise.resolve({ status: 'rejected', problem });
			if (queued.length === 0 && outstanding === null) return Promise.resolve({ status: 'idle' });
			const done = wait();
			reconnect();
			return done;
		},
		/** The screen with the taps not on the server yet. */
		localView: (server: MatchView) => localView(server, state(), replay),
		/** Conflict: drop this phone's taps, keep the server's score. */
		keepServer() {
			if (mode !== 'conflict' || outstanding) return;
			clear();
		},
		/** Conflict: put this phone's taps in place of the server's after the base seq. */
		keepMine(): Promise<FlushOutcome> {
			if (mode !== 'conflict' || !conflictView || outstanding) return Promise.resolve({ status: 'idle' });
			const from = base ?? snapshot(conflictView);
			// The server ends at exactly the score the sheet showed for this phone.
			const plan = replacePlan(conflictView.events, target(from, mine()), from.head_seq);
			if (!plan) {
				// Both scores are the same already.
				clear();
				return Promise.resolve({ status: 'applied' });
			}
			if (plan.commands.length > MAX_COMMANDS) {
				stuck({ kind: 'failed', message: strings.queue.tooMany });
				return Promise.resolve({ status: 'rejected', problem: { kind: 'failed', message: strings.queue.tooMany } });
			}
			let clientId: string;
			try {
				clientId = host.newClientId();
			} catch (e) {
				console.error('queue: could not make a client id', e);
				return Promise.resolve({ status: 'idle' });
			}
			outstanding = {
				kind: 'replace',
				count: queued.length,
				req: {
					client_id: clientId,
					base_revision: conflictView.revision,
					base_seq: plan.base_seq,
					commands: plan.commands
				}
			};
			changed();
			const done = wait();
			void pump();
			return done;
		},
		/** A typed final score was answered 409 locked: drop the taps as a locked send does. */
		locked(view: MatchView) {
			if (stopped) return;
			lockedOut(view);
		},
		/** A stuck queue: drop the taps. */
		discard() {
			if (mode !== 'rejected') return;
			clear();
		},
		/** Stop sending (the page is closing). What is queued stays in the store. */
		stop() {
			stopped = true;
			if (retry !== null) host.clearTimeout(retry);
			retry = null;
		}
	};
}

export type Queue = ReturnType<typeof createQueue>;
