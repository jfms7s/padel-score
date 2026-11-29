import { randomUUID } from 'node:crypto';
import os from 'node:os';
import path from 'node:path';
import { defineConfig, devices } from '@playwright/test';

// The smoke test drives the built app through the real server binary (build web/ and
// `cargo build -p padel-score-server` first). The server's database lives in a fresh directory
// under os.tmpdir() (the server creates it), so nothing is written elsewhere; global-teardown.ts
// removes it. The config is loaded again by workers and by tools such as knip, so it only picks
// a name here and creates nothing; workers inherit the variable instead of picking another.
const dataDir = (process.env.PADEL_E2E_DATA_DIR ??= path.join(os.tmpdir(), `padel-e2e-${randomUUID()}`));

// The server binds 0.0.0.0, so while the test runs the setup code below is reachable from the LAN.
const origin = 'http://127.0.0.1:8099';

export default defineConfig({
	testDir: 'e2e',
	retries: 0,
	forbidOnly: !!process.env.CI,
	reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
	globalTeardown: './e2e/global-teardown.ts',
	use: {
		baseURL: origin,
		trace: 'retain-on-failure'
	},
	projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
	webServer: {
		command: '../target/debug/padel-score',
		url: `${origin}/api/health`,
		reuseExistingServer: false,
		env: {
			PORT: '8099',
			DATA_DIR: dataDir,
			SECURE_COOKIES: 'false',
			SETUP_TOKEN: 'e2e-setup-code',
			// Playwright passes the shell's environment through. Blank these so a developer's own
			// DATABASE_URL (which wins over DATA_DIR) or origin settings can't reach the test server;
			// the server treats an empty value as unset.
			DATABASE_URL: '',
			PUBLIC_ORIGIN: '',
			TRUSTED_PROXIES: ''
		}
	}
});
