// The text of a push notification, made on the phone: the server sends a kind and data (see
// crates/server/src/push/mod.rs `Payload`), and the service worker turns it into words here, in the
// device's own time zone. The service worker imports this file, so it may use no DOM API.

import { dayLabel, timeRange, timeText } from './dates';
import { strings } from './strings';
import type { NoticePayload } from './types';

const t = strings.notices;
const HOME = '/';

interface NoticeText {
	title: string;
	body: string;
	url: string;
	tag: string;
}

/**
 * A same-origin path to open on tap, or Home. A single leading `/` and nothing that a
 * browser reads as another host (`//x`, `/\x`) or a scheme.
 */
export function safeNoticeUrl(url: unknown): string {
	if (typeof url !== 'string' || !url.startsWith('/')) return HOME;
	if (url.startsWith('//') || url.startsWith('/\\')) return HOME;
	// Control characters are stripped by URL parsers, so `/\t/evil` could become `//evil`.
	// eslint-disable-next-line no-control-regex
	if (/[\u0000-\u001f\u007f\\]/.test(url)) return HOME;
	return url;
}

/**
 * The payload of a push event. `read` is the event's `data.json()`. Data that is not JSON, or not
 * an object, still gives the generic notice: a push that shows nothing can get the subscription
 * revoked by the browser.
 */
export function pushPayload(read: () => unknown): NoticePayload {
	try {
		const data = read();
		if (data && typeof data === 'object') return { kind: 'unknown', ...data };
	} catch {
		// Not JSON: the fallback text.
	}
	return { kind: 'unknown' };
}

interface NoticeOptions {
	/** The device's zone; the phone's own when left out. */
	timeZone?: string;
	locale?: string;
}

/** "Wed 4 · 20:00–21:30 · Thursday padel", leaving out what the payload lacks. */
function gameBody(p: NoticePayload, opts: NoticeOptions, moved = false): string {
	// The kinds that move a game say where it is now (`new_*`), when the payload has it.
	const start = moved && p.new_start !== undefined ? p.new_start : p.start;
	const end = moved && p.new_start !== undefined ? p.new_end : p.end;
	const parts: string[] = [];
	if (start !== undefined) {
		parts.push(dayLabel(start, opts.timeZone, opts.locale));
		if (end !== undefined) parts.push(timeRange(start, end, opts.timeZone, opts.locale));
	}
	if (p.title) parts.push(p.title);
	return parts.join(' · ');
}

/** "Wed 4 20:00 · tail": when something starts and one more detail, leaving out what is missing. */
function startBody(p: NoticePayload, opts: NoticeOptions, tail: string | undefined): string {
	const parts: string[] = [];
	if (p.start !== undefined) {
		parts.push(`${dayLabel(p.start, opts.timeZone, opts.locale)} ${timeText(p.start, opts.timeZone, opts.locale)}`);
	}
	if (tail) parts.push(tail);
	return parts.join(' · ');
}

/** "Wed 4 20:00 · Sunday cup": when an event starts and its name. */
function eventBody(p: NoticePayload, opts: NoticeOptions): string {
	return startBody(p, opts, p.title);
}

/** "Wed 4 20:00 · Ana": when a scheduled match starts and who organises it. */
function matchBody(p: NoticePayload, opts: NoticeOptions): string {
	return startBody(p, opts, p.name);
}

type Words = [title: string, body: string];
type Maker = (p: NoticePayload, opts: NoticeOptions) => Words;

/** A game-board notice whose body is the game's day and time. */
const game =
	(title: (p: NoticePayload) => string, moved = false): Maker =>
	(p, opts) => [title(p), gameBody(p, opts, moved)];
const event =
	(title: (p: NoticePayload) => string): Maker =>
	(p, opts) => [title(p), eventBody(p, opts)];
const match =
	(title: (p: NoticePayload) => string): Maker =>
	(p, opts) => [title(p), matchBody(p, opts)];

/** One game formed, or several: the server then sends one notice with the count and the earliest time. */
const gameFormed: Maker = (p, opts) => {
	if (Number.isInteger(p.count) && (p.count ?? 0) > 1) {
		return [t.gamesFormed(p.count ?? 0), t.firstGame(gameBody(p, opts))];
	}
	return [t.gameFormed, gameBody(p, opts)];
};

/** The words of each kind of notice, as a title and a body. */
const MAKERS: Record<string, Maker> = {
	test: () => [t.test.title, t.test.body],
	game_formed: gameFormed,
	moved_in: game(() => t.movedIn),
	player_left: game((p) => t.playerLeft(p.name)),
	board_deleted: game(() => t.boardDeleted),
	place_given: game((p) => t.placeGiven(p.name), true),
	swap_asked: game((p) => t.swapAsked(p.name)),
	swap_answered: game((p) => (p.accepted === false ? t.swapAnswered.declined : t.swapAnswered.accepted)),
	time_asked: game((p) => t.timeAsked(p.name), true),
	time_answered: game((p) => (p.accepted === false ? t.timeAnswered.declined : t.timeAnswered.accepted)),
	time_changed: game(() => t.timeChanged, true),
	event_cancelled: event(() => t.eventCancelled),
	event_changed: event(() => t.eventChanged),
	team_complete: event(() => t.teamComplete),
	moved_up: event(() => t.movedUp),
	moved_down: event(() => t.movedDown),
	partner_left: event((p) => t.partnerLeft(p.name)),
	no_place: event(() => t.noPlace),
	place_opened: match(() => t.placeOpened),
	match_changed: match(() => t.matchChanged),
	match_cancelled: match(() => t.matchCancelled),
	removed_from_match: match(() => t.removedFromMatch),
	match_short: match(() => t.matchShort),
	short_game: game(() => t.shortGame),
	event_soon: event(() => t.eventSoon)
};

/** Words for a push payload; `opts` sets the zone and locale instants are printed in. */
export function noticeText(p: NoticePayload, opts: NoticeOptions = {}): NoticeText {
	const url = safeNoticeUrl(p.url);
	// The start keeps two notices from one board from replacing each other on the phone.
	const tag = `${String(p.kind)}:${url}:${p.start ?? ''}`;
	// Only a string kind names a maker: an array like `['test']` would stringify to one.
	const make = typeof p.kind === 'string' && Object.hasOwn(MAKERS, p.kind) ? MAKERS[p.kind] : undefined;
	const [title, body] = make ? make(p, opts) : [t.appName, t.fallback];
	return { title, body, url, tag };
}
