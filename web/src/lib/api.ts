// The match API (crates/server/src/matches/api.rs). Paths are relative: in production the same binary
// serves the app and the API, and in dev vite proxies /api to it.

import { int, isMatchView, isObj, str } from './guards';
import { loginPath } from './next';
import { strings } from './strings';
import type {
	ApiErrorBody,
	CommandRequest,
	CreatedMatch,
	CreateMatchRequest,
	ErrorKind,
	FinalRequest,
	InvalidScore,
	MatchView,
	ReplaceRequest,
	Start
} from './types';

/** What some refusals add: the field a 422 names, the wait a 429 asks for, the engine's reason. */
interface ErrorDetail {
	field?: string;
	retryAfterSecs?: number;
	/** A 422 `invalid_score`: why the engine refused a typed score. */
	reason?: InvalidScore;
}

/**
 * A request that failed. `retryable` means the server may never have seen or answered it (no
 * connection, a gateway error while it restarts, a dropped body), so a command should be queued
 * and resent; the server's `client_id` idempotency makes a resend safe. Such failures have
 * `code: 'network'` (`status` 0 when there was no response at all).
 */
export class ApiError extends Error {
	readonly field?: string;
	readonly retryAfterSecs?: number;
	readonly reason?: InvalidScore;

	constructor(
		readonly status: number,
		readonly code: ApiErrorBody['error'] | 'network',
		message: string,
		readonly retryable = false,
		detail: ErrorDetail = {}
	) {
		super(message);
		this.name = 'ApiError';
		if (detail.field !== undefined) this.field = detail.field;
		if (detail.retryAfterSecs !== undefined) this.retryAfterSecs = detail.retryAfterSecs;
		if (detail.reason !== undefined) this.reason = detail.reason;
	}
}

// ---- the signed-out redirect -------------------------------------------------------------

/** Send the browser to sign-in, coming back here after. Not from sign-in itself. */
function goToSignIn(): void {
	const loc = globalThis.location;
	if (!loc || loc.pathname === '/login') return;
	// The fragment stays out: on /invite and /reset it is a secret code. Replaced, not pushed:
	// Back from sign-in must not land on the page that needed a user.
	loc.replace(loginPath(loc.pathname + loc.search));
}

let onUnauthorized: () => void = goToSignIn;

/** Send the browser to sign-in now, as a signed-in call's 401 does (a page that needs a user). */
export function redirectToSignIn(): void {
	onUnauthorized();
}

/** Replace what a signed-in call does on a 401 (tests); returns the undo. */
export function setUnauthorizedHandler(handler: () => void): () => void {
	const previous = onUnauthorized;
	onUnauthorized = handler;
	return () => {
		onUnauthorized = previous;
	};
}

/**
 * What became of a command or replace request. A 409 or 422 is an answer, not a failure.
 * `locked`: the coordinator typed the result, so a scoring link can't change the match.
 */
export type CommandOutcome =
	| { status: 'applied'; view: MatchView }
	| { status: 'conflict'; view: MatchView }
	| { status: 'locked'; view: MatchView }
	| { status: 'rejected'; kind: ErrorKind; index: number };

/** What became of a typed final score: as a command, or the engine's reason it can't be. */
export type FinalOutcome =
	| { status: 'applied'; view: MatchView }
	| { status: 'conflict'; view: MatchView }
	| { status: 'locked'; view: MatchView }
	| { status: 'invalid_score'; reason: InvalidScore };

/** What became of choosing who serves first. */
type StartOutcome = { status: 'applied'; view: MatchView } | { status: 'locked'; view: MatchView };

const enc = encodeURIComponent;

/** Proxy answers while the server is down or restarting. */
const GATEWAY = new Set([502, 503, 504]);

const unreachable = (status: number) => new ApiError(status, 'network', strings.networkError, true);

/** How long a read or a command may take before it counts as lost (and a command is resent). */
export const REQUEST_TIMEOUT_MS = 10_000;

/**
 * A signal that aborts after `ms`. The same as `AbortSignal.timeout`, but built on the global
 * `setTimeout` so tests with fake timers can drive it; `done()` clears the timer.
 */
function deadline(ms: number): { signal: AbortSignal; done: () => void } {
	const ctrl = new AbortController();
	const timer = setTimeout(() => ctrl.abort(new DOMException('request timed out', 'TimeoutError')), ms);
	return { signal: ctrl.signal, done: () => clearTimeout(timer) };
}

interface Answer {
	status: number;
	body: unknown;
	/** The `Retry-After` header in seconds, when a 429 sends one. */
	retryAfter?: number;
}

async function call(path: string, init?: RequestInit, timeoutMs?: number): Promise<Answer> {
	const limit = timeoutMs === undefined ? null : deadline(timeoutMs);
	try {
		return await exchange(path, { ...init, signal: limit?.signal });
	} finally {
		limit?.done();
	}
}

function retryAfterHeader(res: Response): number | undefined {
	const secs = Number(res.headers.get('retry-after') ?? '');
	return Number.isInteger(secs) && secs >= 0 && res.headers.has('retry-after') ? secs : undefined;
}

/** One request; a timeout aborts it like a dropped connection, so it is retryable. */
async function exchange(path: string, init: RequestInit): Promise<Answer> {
	const res = await fetchResponse(path, init);
	return answerOf(res, await bodyText(res));
}

/** The response, or a retryable error when the request never got one or a proxy answered for a down server. */
async function fetchResponse(path: string, init: RequestInit): Promise<Response> {
	let res: Response;
	try {
		const headers: Record<string, string> = { ...(init.headers as Record<string, string> | undefined) };
		if (init.body) headers['content-type'] = 'application/json';
		res = await fetch(path, {
			...init,
			headers: Object.keys(headers).length > 0 ? headers : undefined
		});
	} catch {
		throw unreachable(0);
	}
	if (GATEWAY.has(res.status)) throw unreachable(res.status);
	return res;
}

async function bodyText(res: Response): Promise<string> {
	try {
		return await res.text();
	} catch {
		// The connection dropped mid-body: whatever the status, the answer never arrived.
		throw unreachable(res.status);
	}
}

/** The status and parsed body of a response whose text was read. */
function answerOf(res: Response, text: string): Answer {
	// The account routes answer some requests with no content (204, or a 202 with no body).
	if (res.status === 204) return { status: 204, body: null };
	if (res.status === 202 && text === '') return { status: 202, body: null };
	try {
		const answer: Answer = { status: res.status, body: JSON.parse(text) };
		const retryAfter = retryAfterHeader(res);
		if (retryAfter !== undefined) answer.retryAfter = retryAfter;
		return answer;
	} catch {
		// The server only sends JSON, so an unreadable success was cut short or rewritten on the
		// way; an unreadable error page came from something in between.
		if (res.ok) throw unreachable(res.status);
		throw new ApiError(res.status, 'internal', strings.serverError(res.status));
	}
}

function failure(status: number, body: unknown, retryAfter?: number): ApiError {
	const b = body as Partial<{
		error: ApiErrorBody['error'];
		message: string;
		field: string;
		retry_after_secs: number;
		reason: InvalidScore;
	}> | null;
	const code = typeof b?.error === 'string' ? b.error : 'internal';
	const message = typeof b?.message === 'string' ? b.message : strings.serverError(status);
	const detail: ErrorDetail = {};
	if (typeof b?.field === 'string') detail.field = b.field;
	const wait = Number.isInteger(b?.retry_after_secs) ? b?.retry_after_secs : retryAfter;
	if (wait !== undefined) detail.retryAfterSecs = wait;
	if (b?.error === 'invalid_score' && b.reason !== undefined) detail.reason = b.reason;
	return new ApiError(status, code, message, false, detail);
}

async function request<T>(
	path: string,
	ok: number,
	init?: RequestInit,
	timeoutMs?: number,
	guard?: (v: unknown) => v is T
): Promise<T> {
	const { status, body, retryAfter } = await call(path, init, timeoutMs);
	if (status !== ok) throw failure(status, body, retryAfter);
	if (guard && !guard(body)) throw new ApiError(status, 'internal', strings.serverError(status));
	return body as T;
}

/**
 * An answer to a send whose body is not the shape its status promises (an old cached app against
 * a newer server, a proxy rewriting the body). It is a server error and not retryable: a resend
 * with the same client_id gets the same saved answer back, so retrying it would never end. The
 * server may have applied the send, so the message says it may have counted.
 */
function malformed(status: number): ApiError {
	return new ApiError(status, 'internal', strings.unreadableAnswer);
}

/** `v` when it passes the (lenient) view guard, so newer servers may add keys; else a server error. */
function matchView(status: number, v: unknown): MatchView {
	if (!isMatchView(v)) throw malformed(status);
	return v;
}

/** One key, `key`, whose value passes `check`: the externally tagged variants of ErrorKind and InvalidScore. */
const variant = (v: unknown, key: string, check: (x: unknown) => boolean): boolean =>
	isObj(v) && Object.keys(v).length === 1 && check(v[key]);
const atIndex = (x: unknown) => isObj(x) && int(x.index);

/** ErrorKind: a unit variant is a string (an unknown one from a newer server is allowed). */
const isErrorKind = (v: unknown): boolean => str(v) || variant(v, 'invalid_rules', str);

/** InvalidScore: a unit variant is a string, the others the one-key objects in types.ts. */
const isInvalidScore = (v: unknown): boolean =>
	str(v) ||
	variant(v, 'invalid_rules', str) ||
	variant(v, 'impossible_set', atIndex) ||
	variant(v, 'missing_tie_break', atIndex);

/**
 * A request to a route that needs no account (a court or viewing link): any status but `ok`
 * throws an ApiError, and a 401 never sends the browser to sign-in.
 */
export function plainRequest<T>(path: string, ok = 200, init?: RequestInit): Promise<T> {
	return request(path, ok, init, REQUEST_TIMEOUT_MS);
}

function post(body: unknown): RequestInit {
	return { method: 'POST', body: JSON.stringify(body) };
}

/** Account calls run argon2 on the server, so they get longer than a score read. */
const ACCOUNT_TIMEOUT_MS = 20_000;

interface AccountCall {
	method?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';
	body?: unknown;
	/** The success status, or the statuses that all mean success: 200 unless given. */
	ok?: number | readonly number[];
	/**
	 * The call needs the user signed in, so a 401 means the session ended (expired, revoked,
	 * disabled) and the browser goes to sign-in. A 401 `invalid_credentials` is a wrong password,
	 * an answer, and never redirects. Leave it off for the quiet boot check, the sign-in routes and
	 * the public code routes.
	 */
	signedIn?: boolean;
	/** Extra request headers, sent next to `content-type`. */
	headers?: Record<string, string>;
	/** The answer's shape; one that fails it is a server error. */
	guard?: (v: unknown) => boolean;
}

/** A request to an account, device or owned-match route (see ./auth). */
export async function accountRequest<T>(path: string, opts: AccountCall = {}): Promise<T> {
	const init: RequestInit = { method: opts.method ?? 'GET' };
	if (opts.body !== undefined) init.body = JSON.stringify(opts.body);
	if (opts.headers) init.headers = opts.headers;
	const { status, body, retryAfter } = await call(path, init, ACCOUNT_TIMEOUT_MS);
	const ok = opts.ok ?? 200;
	if (typeof ok === 'number' ? status !== ok : !ok.includes(status)) {
		const err = failure(status, body, retryAfter);
		if (status === 401 && opts.signedIn && err.code !== 'invalid_credentials') onUnauthorized();
		throw err;
	}
	if (opts.guard && !opts.guard(body)) throw new ApiError(status, 'internal', strings.serverError(status));
	return body as T;
}

/** A command-like send: 200 and 409 conflict or locked are answers; a 5xx is retryable. */
async function answerTo(path: string, init: RequestInit): Promise<{ status: number; body: unknown }> {
	let answer: { status: number; body: unknown };
	try {
		answer = await call(path, init, REQUEST_TIMEOUT_MS);
	} catch (e) {
		// A server error page on a command: whatever it was, a resend with the same client_id
		// is safe, so it is retryable like any other lost answer.
		if (e instanceof ApiError && e.status >= 500) throw unreachable(e.status);
		throw e;
	}
	if (answer.status >= 500) throw unreachable(answer.status);
	return answer;
}

/**
 * The view a 200, a 409 conflict or a 409 locked carries; null for any other answer. A view that
 * fails its guard throws a non-retryable `internal` ApiError.
 */
function viewOutcome(status: number, body: unknown): Exclude<CommandOutcome, { status: 'rejected' }> | null {
	if (status === 200) return { status: 'applied', view: matchView(status, body) };
	const error = isObj(body) ? body.error : undefined;
	if (status === 409 && (error === 'conflict' || error === 'locked')) {
		return { status: error, view: matchView(status, (body as { view?: unknown }).view) };
	}
	return null;
}

async function outcome(path: string, req: unknown): Promise<CommandOutcome> {
	const { status, body } = await answerTo(path, post(req));
	const known = viewOutcome(status, body);
	if (known) return known;
	if (status === 422 && isObj(body) && body.error === 'rejected') {
		const { kind, index } = body;
		if (!isErrorKind(kind) || !int(index)) throw malformed(status);
		return { status: 'rejected', kind: kind as ErrorKind, index: index as number };
	}
	throw failure(status, body);
}

/**
 * A typed final score's answer, from a scoring link or the coordinator. A view or reason that is
 * not the right shape throws a non-retryable `internal` ApiError.
 */
function finalOutcome(status: number, body: unknown): FinalOutcome | null {
	const known = viewOutcome(status, body);
	if (known) return known;
	if (status === 422 && isObj(body) && body.error === 'invalid_score') {
		if (!isInvalidScore(body.reason)) throw malformed(status);
		return { status: 'invalid_score', reason: body.reason as InvalidScore };
	}
	return null;
}

export function createMatch(req: CreateMatchRequest): Promise<CreatedMatch> {
	return accountRequest('/api/matches', { method: 'POST', body: req, ok: 201, signedIn: true });
}

/** The scorer's view; the token must be a scoring token. */
export function getScore(token: string): Promise<MatchView> {
	return request(`/api/score/${enc(token)}`, 200, undefined, REQUEST_TIMEOUT_MS, isMatchView);
}

/** The read-only view; either token works. */
export function getView(token: string): Promise<MatchView> {
	return request(`/api/view/${enc(token)}`, 200, undefined, REQUEST_TIMEOUT_MS, isMatchView);
}

export function postCommands(token: string, req: CommandRequest): Promise<CommandOutcome> {
	return outcome(`/api/score/${enc(token)}/commands`, req);
}

/** "Keep mine" after a conflict. */
export function replace(token: string, req: ReplaceRequest): Promise<CommandOutcome> {
	return outcome(`/api/score/${enc(token)}/replace`, req);
}

/**
 * Type the final score from a scoring link: the server's events become exactly that score.
 * `base_revision` is the view the score was typed on; a log that moved since is a conflict.
 */
export async function postFinal(token: string, req: FinalRequest): Promise<FinalOutcome> {
	const { status, body } = await answerTo(`/api/score/${enc(token)}/final`, post(req));
	const out = finalOutcome(status, body);
	if (out) return out;
	throw failure(status, body);
}

/**
 * Choose who serves first, before the first point. A match already started throws an
 * ApiError `already_started`.
 */
export async function putStart(token: string, start: Start): Promise<StartOutcome> {
	const { status, body } = await answerTo(`/api/score/${enc(token)}/start`, {
		method: 'PUT',
		body: JSON.stringify({ start })
	});
	const out = viewOutcome(status, body);
	if (out && out.status !== 'conflict') return out;
	throw failure(status, body);
}

/**
 * Delete a match started by mistake. `deleted` once it is gone (a match already gone counts);
 * `finished` when it is kept because it has a result. An event's match throws an ApiError
 * `event_match`.
 */
export async function deleteMatch(token: string): Promise<'deleted' | 'finished'> {
	const { status, body } = await call(`/api/score/${enc(token)}`, { method: 'DELETE' }, REQUEST_TIMEOUT_MS);
	if (status === 204 || status === 404) return 'deleted';
	if (status === 409 && (body as ApiErrorBody | null)?.error === 'finished') return 'finished';
	throw failure(status, body);
}

/** A court link's API path: `/api/court/{token}`, then `rest` (say `/advance`). */
export function courtUrl(token: string, rest = ''): string {
	return `/api/court/${enc(token)}${rest}`;
}

/** The SSE stream of `state` events (each a MatchView) for a scoring or viewing token. */
export function streamUrl(kind: 'score' | 'view', token: string): string {
	return `/api/${kind}/${enc(token)}/stream`;
}
