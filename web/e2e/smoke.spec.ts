import { expect, test } from '@playwright/test';

// The 700 ms tap debounce (TAP_DEBOUNCE_MS in src/lib/queue.ts) batches rapid taps into one
// request, so each tap waits this long after its score showed up before the next tap.
const TAP_GAP_MS = 800;
// Undo is a 600 ms press-and-hold (UndoButton.svelte).
const UNDO_HOLD_MS = 700;

test('set up, sign in, score a match, undo, reload', async ({ page }) => {
	const problems: string[] = [];
	page.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
	// The one expected console error: before the admin exists the app asks who is signed in and
	// the server answers 401, which Chromium logs as "Failed to load resource". That probe is
	// normal on the sign-in pages, so only this URL and status are let through, and only until
	// the admin is signed in; any other error, or the same one later, fails the test.
	let signedIn = false;
	page.on('console', (m) => {
		if (m.type() !== 'error') return;
		const sessionProbe = !signedIn && m.location().url.endsWith('/api/auth/me') && m.text().includes('status of 401');
		if (!sessionProbe) problems.push(`console.error: ${m.text()} (${m.location().url})`);
	});

	// The page's CSP is a <meta> tag; a violation (a blocked script, wasm, style or request) is
	// reported as a DOM event, which the console does not always echo. The init script runs again
	// in every new document, so each one reports to this list rather than keeping its own.
	const cspViolations: string[] = [];
	await page.exposeBinding('reportCspViolation', (_source, v: string) => cspViolations.push(v));
	await page.addInitScript(() => {
		const w = window as unknown as { reportCspViolation: (v: string) => void };
		document.addEventListener('securitypolicyviolation', (e) => {
			w.reportCspViolation(`${e.violatedDirective} blocked ${e.blockedURI} on ${location.pathname}`);
		});
	});

	await page.goto('/setup');
	await page.getByLabel('Setup code').fill('e2e-setup-code');
	await page.getByLabel('Your name').fill('E2E Admin');
	await page.getByLabel('Email').fill('admin@example.test');
	await page.getByLabel('Password').fill('e2e-password-123');
	await page.getByRole('button', { name: 'Create the admin account' }).click();
	await expect(page).toHaveURL(/\/account$/);
	signedIn = true;

	await page.goto('/new/match');
	await page.getByRole('button', { name: 'Start match' }).click();
	await expect(page).toHaveURL(/\/s\/[^/]+$/);

	const teamA = page.getByRole('button', { name: /^Point to Player 1/ });
	// The scorer's live region announces the whole score; a team's points can't be mistaken
	// for another number (30 vs 0) in it.
	const score = (a: string, b: string) =>
		page.getByText(`Player 1 / Player 2 ${a}, Player 3 / Player 4 ${b}.`, { exact: true });
	const teamB = page.getByRole('button', { name: /^Point to Player 3/ });
	await expect(score('0', '0')).toBeAttached();

	await teamA.click();
	await expect(score('15', '0')).toBeAttached();
	await page.waitForTimeout(TAP_GAP_MS);
	await teamA.click();
	await expect(score('30', '0')).toBeAttached();
	await page.waitForTimeout(TAP_GAP_MS);
	await teamB.click();
	await expect(score('30', '15')).toBeAttached();

	// The sync badge reads "Sending Synced" (a hidden "Sending") while a tap is pending and plain
	// "Synced" once the server has it; toHaveText matches the whole text, so this waits for that.
	const synced = () => expect(page.getByRole('status').first()).toHaveText('Synced');
	// Let the last tap's batch reach the server before the undo.
	await synced();

	// Undo needs a real press-and-hold.
	await page.getByRole('button', { name: 'Undo last point' }).hover();
	await page.mouse.down();
	await page.waitForTimeout(UNDO_HOLD_MS);
	await page.mouse.up();
	await expect(score('30', '0')).toBeAttached();
	await synced();

	await page.reload();
	await expect(score('30', '0')).toBeAttached();

	expect(cspViolations).toEqual([]);
	expect(problems).toEqual([]);
});
