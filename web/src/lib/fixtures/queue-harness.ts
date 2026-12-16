// Test helper: a queue wired to scripted server answers, fake timers and an in-memory store.

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { vi } from 'vitest';
import { ApiError, type CommandOutcome } from '../api';
import { engineReady, initEngineSync, replayLocal } from '../engine';
import { latestView } from '../fence';
import { createQueue, type Dropped, type QueueState } from '../queue';
import type { CommandRequest, MatchView, ReplaceRequest, Team, ViewEvent } from '../types';
import type { StorageLike } from '../setup';

/** Recorded time of the first point the harness adds, Unix seconds; later points are 20 s apart. */
const T0 = 1793000000;

// The real engine scores the views these tests build and this phone's side of a conflict.
if (!engineReady()) {
	initEngineSync(readFileSync(fileURLToPath(new URL('../wasm/padel_scoring_wasm_bg.wasm', import.meta.url))));
}

export type Answer<R> = (req: R) => Promise<CommandOutcome>;

export class MemoryStorage implements StorageLike {
	readonly map = new Map<string, string>();
	getItem(key: string) {
		return this.map.get(key) ?? null;
	}
	setItem(key: string, value: string) {
		this.map.set(key, value);
	}
	removeItem(key: string) {
		this.map.delete(key);
	}
}

export const TOKEN = 'tok';
export const KEY = `padel-score:queue:${TOKEN}`;

interface HarnessOptions {
	view?: MatchView | null;
	storage?: MemoryStorage;
	replace?: Answer<ReplaceRequest>[];
	/** Client ids start after this many (a second queue on the same store must not reuse ids). */
	idsFrom?: number;
	/** The queue's clock for the double-tap guard. Default: each reading 1 s after the last, so
	 *  taps in a row are never taken for a double tap. */
	now?: () => number;
	/** Client ids; default `id-1`, `id-2`, ... */
	newClientId?: () => string;
}

/** A fake server endpoint: it records a copy of each request and answers from the script, in order. */
function scripted<R>(label: string, answers: Answer<R>[], log: R[]) {
	return vi.fn(async (_token: string, req: R) => {
		log.push(structuredClone(req));
		const answer = answers.shift();
		if (!answer) throw new Error(`no ${label}answer queued`);
		return answer(req);
	});
}

/**
 * The page side of the queue: the view it shows (a newer view replaces it, a stale one doesn't)
 * and a record of what the queue told it.
 */
function page(initial: MatchView | null) {
	let view = initial;
	let viewReads = 0;
	const views: MatchView[] = [];
	const dropped: Dropped[] = [];
	const states: QueueState[] = [];
	return {
		views,
		dropped,
		states,
		hooks: {
			view: () => {
				viewReads++;
				return view;
			},
			onView: (v2: MatchView) => {
				views.push(v2);
				// As the page does: a view older than the one shown is stale.
				view = latestView(view, v2);
			},
			onDropped: (d: Dropped) => dropped.push(d),
			onState: (s: QueueState) => states.push(s)
		},
		setView: (v2: MatchView) => (view = v2),
		view: () => view,
		/** How many times the queue has asked for the page's view. */
		viewReads: () => viewReads
	};
}

/** The queue's client ids and clock: the options' own, or `id-1`, `id-2`, ... and 1 s steps. */
function idsAndClock(opts: HarnessOptions) {
	let ids = opts.idsFrom ?? 0;
	let clock = 0;
	return {
		newClientId: opts.newClientId ?? (() => `id-${++ids}`),
		now: opts.now ?? (() => (clock += 1000))
	};
}

export function harness(answers: Answer<CommandRequest>[], opts: HarnessOptions = {}) {
	const shown = page(opts.view === undefined ? null : opts.view);
	const storage = opts.storage ?? new MemoryStorage();
	const sent: CommandRequest[] = [];
	const replaced: ReplaceRequest[] = [];
	const post = scripted('', answers, sent);
	const replace = scripted('replace ', opts.replace ?? [], replaced);
	const queue = createQueue(TOKEN, storage, { post, replace }, replayLocal, {
		...shown.hooks,
		...idsAndClock(opts),
		setTimeout: (f, ms) => setTimeout(f, ms),
		clearTimeout: (t) => clearTimeout(t)
	});
	return {
		queue,
		/** The name the live-sending tests use for it. */
		sender: queue,
		storage,
		sent,
		replaced,
		views: shown.views,
		dropped: shown.dropped,
		states: shown.states,
		post,
		replace,
		setView: shown.setView,
		view: shown.view,
		viewReads: shown.viewReads
	};
}

export const applied = (view: MatchView) => async (): Promise<CommandOutcome> => ({ status: 'applied', view });
export const conflict = (view: MatchView) => async (): Promise<CommandOutcome> => ({ status: 'conflict', view });
/** The coordinator typed the result: the match is locked to this phone. */
export const locked = (view: MatchView) => async (): Promise<CommandOutcome> => ({ status: 'locked', view });
export const offline = async (): Promise<CommandOutcome> => {
	throw new ApiError(0, 'network', 'down', true);
};
export const hang = () => new Promise<CommandOutcome>(() => {});
export const tick = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

/**
 * `view` with `teams` points appended as new events (seqs past head_seq) and `revisions` more
 * applied commands, scored by the real engine.
 */
export function grow(view: MatchView, teams: Team[], revisions = teams.length): MatchView {
	let seq = view.head_seq;
	const events: ViewEvent[] = [
		...view.events,
		...teams.map((t) => ({ seq: ++seq, event: { point: t }, at: T0 + seq * 20 }))
	];
	return rescore({ ...view, events, head_seq: seq, revision: view.revision + revisions });
}

/** `view` with its last effective event undone (one more revision; head_seq unchanged). */
export function undone(view: MatchView): MatchView {
	return rescore({ ...view, events: view.events.slice(0, -1), revision: view.revision + 1 });
}

function rescore(view: MatchView): MatchView {
	const out = replayLocal(
		view.format,
		view.start,
		view.events.map((e) => e.event)
	);
	if (!('ok' in out)) throw new Error(JSON.stringify(out));
	return { ...view, score: out.ok };
}

/** The teams of a view's effective points, in order. */
export const points = (view: MatchView | null) =>
	(view?.events ?? []).map((e) => (typeof e.event === 'string' ? e.event : e.event.point));
