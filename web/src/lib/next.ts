// Where to go after signing in: `/login?next=<path>`. Only a path on this site is kept, so a
// crafted sign-in link can't send someone elsewhere once they have typed their password.

const HOME = '/';
const MAX_NEXT = 2048;
/** Any base works: a path that stays on it is same-site, whatever the real origin. */
const BASE = 'https://padel-score.invalid';

/**
 * Does `raw` look like a same-site path before it is parsed? It must start with one `/` (not `//`
 * or `/\`, which browsers read as another host), stay short, and hold no whitespace, control
 * character or backslash (browsers strip or rewrite those, so `/\t/evil` turns into `//evil`),
 * and no dot segment, plain or percent-encoded (they resolve away, and `/.//evil` resolves to
 * `//evil`).
 */
function isPlainPath(raw: string | null | undefined): raw is string {
	if (typeof raw !== 'string' || raw.length > MAX_NEXT) return false;
	if (!raw.startsWith('/') || raw.startsWith('//')) return false;
	if (/[\s\\\u0000-\u001f\u007f]/.test(raw)) return false;
	return !/%2e/i.test(raw) && !hasDotSegment(raw);
}

/**
 * `raw` when it is a same-site path, else `/`. The checks of `isPlainPath` come first; then the
 * path is parsed against a made-up origin and must stay on it. The fragment is dropped: it can
 * carry a secret code. Sign-in itself is never a destination.
 */
export function safeNext(raw: string | null | undefined): string {
	if (!isPlainPath(raw)) return HOME;
	let url: URL;
	try {
		url = new URL(raw, BASE);
	} catch {
		return HOME;
	}
	if (url.origin !== BASE) return HOME;
	if (url.pathname.startsWith('//') || url.pathname.startsWith('/\\')) return HOME;
	if (url.pathname === '/login') return HOME;
	return url.pathname + url.search;
}

/** Whether the path part has a `.` or `..` segment. */
function hasDotSegment(raw: string): boolean {
	const path = raw.split(/[?#]/, 1)[0] ?? '';
	return path.split('/').some((seg) => seg === '.' || seg === '..');
}

/** The sign-in page, coming back to `next` (when it is worth keeping) afterwards. */
export function loginPath(next: string): string {
	const target = safeNext(next);
	return target === HOME ? '/login' : `/login?next=${encodeURIComponent(target)}`;
}
