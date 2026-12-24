// The fence screen's pure helpers: which view to show, where the serve ball goes, the change
// of ends line, the layout choice and the share links.

import { strings } from './strings';
import { fenceModel, type FenceModel, type SetDetail, type TeamModel } from './view';
import type { Event, Format, MatchView, ReplayResult, Start, Team } from './types';
import type { StorageLike } from './setup';
import type { Intent, Pending, Replay } from './queue';

/**
 * The view to show next. Revisions only grow, so an incoming view older than the one shown is
 * stale (a late SSE frame, a replayed response) and is ignored: the fence never steps back.
 */
export function latestView(current: MatchView | null, incoming: MatchView): MatchView {
	if (current === null || incoming.revision > current.revision) return incoming;
	return current;
}

interface BallPosition {
	team: Team;
	/** From the server's own point of view; `centre` when the receiver picks the side. */
	side: 'right' | 'left' | 'centre';
}

/** Where the serve ball sits: behind the server's baseline, on the side they serve from. */
export function ballPosition(model: FenceModel): BallPosition | null {
	if (model.serveSide === null) return null;
	const team: Team = model.a.serving ? 'a' : 'b';
	const side = model.serveSide === 'receiver_chooses' ? 'centre' : model.serveSide;
	return { team, side };
}

const c = strings.changeEnds;

/** Change ends in a tie-break: the points, level or who leads. */
function tieBreakEndsLine(a: TeamModel, b: TeamModel): string {
	const pa = Number(a.points);
	const pb = Number(b.points);
	if (pa === pb) return c.tieBreakLevel(pa, pb);
	return pa > pb ? c.tieBreakLead(a.name, pa, pb) : c.tieBreakLead(b.name, pb, pa);
}

/** Change ends in a timed match, which has no sets: games across the whole match. */
function timedEndsLine(a: TeamModel, b: TeamModel): string {
	if (a.games === b.games) return c.level(a.games, b.games);
	return a.games > b.games ? c.lead(a.name, a.games, b.games) : c.lead(b.name, b.games, a.games);
}

/** Change ends at the start of set `set`: who took the set just played. */
function tookSetLine(a: TeamModel, b: TeamModel, set: number): string {
	const ga = a.sets[set - 2] ?? 0;
	const gb = b.sets[set - 2] ?? 0;
	return ga > gb ? c.tookSet(a.name, set - 1, ga, gb) : c.tookSet(b.name, set - 1, gb, ga);
}

/** Change ends in set `set`: who took the set before when a new one has not begun, else the games in this one. */
function setEndsLine(a: TeamModel, b: TeamModel, set: number): string {
	if (a.games === 0 && b.games === 0 && set > 1) return tookSetLine(a, b, set);
	if (a.games === b.games) return c.levelInSet(a.games, b.games, set);
	return a.games > b.games ? c.leadInSet(a.name, a.games, b.games, set) : c.leadInSet(b.name, b.games, a.games, set);
}

/** "Change ends. Ana / Rui lead 5–3 in set 2." */
export function changeEndsLine(model: FenceModel): string {
	const { a, b } = model;
	if (model.inTieBreak) return tieBreakEndsLine(a, b);
	const set = a.sets.length;
	return set === 0 ? timedEndsLine(a, b) : setEndsLine(a, b, set);
}

/** One set's games, with a tie-break loser's points or a super tie-break's own. */
function setText(da: SetDetail, db: SetDetail): string {
	if (da.superTieBreak && da.tiebreak !== null && db.tiebreak !== null) return `${da.tiebreak}–${db.tiebreak}`;
	const loser = da.tiebreak ?? db.tiebreak;
	return loser === null ? `${da.games}–${db.games}` : `${da.games}–${db.games} (${loser})`;
}

/**
 * The sets as "7–6 (5), 6–3": games, a tie-break loser's points, a super tie-break's points. A set
 * the end of the match cut short says so.
 */
export function setsSummary(model: FenceModel): string {
	const { a, b } = model;
	return a.setDetails
		.map((da, i) => {
			const db = b.setDetails[i];
			if (!db) return '';
			const text = setText(da, db);
			return model.finished && da.won === null ? strings.unfinishedSet(text) : text;
		})
		.filter((s) => s !== '')
		.join(', ');
}

interface ScoreColumn {
	label: string;
	a: SetDetail;
	b: SetDetail;
}

/** More sets than this don't fit upright: the older ones give way to a tally. */
const MAX_SET_COLUMNS = 3;
const RECENT_SET_COLUMNS = 2;

/** A column holding one plain number for each team. */
function countColumn(label: string, a: number, b: number): ScoreColumn {
	const cell = (games: number): SetDetail => ({ games, tiebreak: null, superTieBreak: false, won: null });
	return { label, a: cell(a), b: cell(b) };
}

/**
 * The scoreboard's columns upright: one per set, without the super tie-break in progress (its
 * points are the big figure), or the games of a timed match. Past three sets, the sets won and
 * the last two.
 */
export function scoreColumns({ a, b }: FenceModel): ScoreColumn[] {
	if (a.sets.length === 0) return [countColumn(strings.fence.games, a.games, b.games)];
	const out = a.setDetails.flatMap((da, i) => {
		const db = b.setDetails[i];
		if (!db || (da.superTieBreak && da.won === null)) return [];
		return [{ label: strings.fence.set(i + 1), a: da, b: db }];
	});
	if (out.length <= MAX_SET_COLUMNS) return out;
	return [countColumn(strings.fence.sets, a.setsWon, b.setsWon), ...out.slice(-RECENT_SET_COLUMNS)];
}

// ---- ending an unlimited match -------------------------------------------------------------

/** Whether a scorer can end this match: unlimited sets, still going, with something to count. */
export function offersEnd({ format, score, events, locked }: MatchView): boolean {
	const unlimited = 'sets' in format && format.sets.sets === 'unlimited';
	return unlimited && score.status === 'in_progress' && events.length > 0 && !locked;
}

interface EndPreview {
	/** "Ana / Rui win" or "Draw". */
	result: string;
	summary: string;
	/** The set in progress has games, which won't count. */
	unfinished: boolean;
}

/** The result ending `view` now would give; null when the engine can't say. */
export function endPreview(view: MatchView, replay: Replay | null): EndPreview | null {
	if (!replay) return null;
	let out: ReplayResult;
	try {
		out = replay(view.format, view.start, [...view.events.map((e) => e.event), 'time_up']);
	} catch {
		// The engine isn't loaded.
		return null;
	}
	if (!('ok' in out)) return null;
	const model = fenceModel({ ...view, score: out.ok });
	const winner = model.finished?.winner;
	const last = model.a.setDetails.at(-1);
	return {
		result: winner ? strings.fence.wins(model[winner].name) : strings.fence.draw,
		summary: setsSummary(model),
		unfinished: last?.won === null && model.a.games + model.b.games > 0
	};
}

/** The team's own label on a tap button: "Point Ana". */
export function pointButtonLabel(team: TeamModel): string {
	return strings.fence.pointShort(team.name.split(' / ')[0] ?? team.name);
}

// ---- layout ------------------------------------------------------------------------------

export type Layout = 'auto' | 'court' | 'board';
export const LAYOUT_KEY = 'padel-score:layout';
const LAYOUTS: Layout[] = ['auto', 'court', 'board'];

export function loadLayout(storage: StorageLike): Layout {
	try {
		const raw = storage.getItem(LAYOUT_KEY);
		return LAYOUTS.find((l) => l === raw) ?? 'auto';
	} catch {
		return 'auto';
	}
}

export function saveLayout(storage: StorageLike, layout: Layout): void {
	try {
		storage.setItem(LAYOUT_KEY, layout);
	} catch {
		// Not remembered: storage may be blocked, and the layout is only a preference.
	}
}

export function nextLayout(layout: Layout): Layout {
	return LAYOUTS[(LAYOUTS.indexOf(layout) + 1) % LAYOUTS.length] ?? 'auto';
}

// ---- sharing -----------------------------------------------------------------------------

/** The spectator token from the scorer page's fragment (`#v=...`). */
export function spectatorFromHash(hash: string): string | null {
	const v = new URLSearchParams(hash.replace(/^#/, '')).get('v');
	return v ? v : null;
}

/** Absolute links for the share sheet. The scoring link carries the viewing token along. */
export function shareLinks(
	origin: string,
	scorer: string,
	spectator: string | null
): { scoring: string; viewing: string | null } {
	const enc = encodeURIComponent;
	return {
		scoring: `${origin}/s/${enc(scorer)}${spectator ? `#v=${enc(spectator)}` : ''}`,
		viewing: spectator ? `${origin}/v/${enc(spectator)}` : null
	};
}

// ---- optimistic taps ---------------------------------------------------------------------

/**
 * The pending points and ends to lay over `view`, in order. A tap not yet sent can't be in any
 * server view, so it always shows. A sent one (the head, in flight) may already be in a view the
 * stream delivered before its HTTP answer: it shows only while the view is no newer than the one
 * it was made on.
 */
export function overlayTaps(view: MatchView, pending: Pending[]): Exclude<Intent, { kind: 'undo' }>[] {
	return pending.flatMap((p) => (p.intent.kind !== 'undo' && (!p.sent || p.base >= view.revision) ? [p.intent] : []));
}
