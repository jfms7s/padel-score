import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { defineConfig, devices } from '@playwright/test';

// The smoke test drives the built app through the real server binary (build web/ and
// `cargo build -p padel-score-server` first). The server's database lives in a fresh temp
// directory, so nothing is written outside os.tmpdir(); global-teardown.ts removes it.
// The config is loaded again in every worker; they inherit the variable instead of making another.
const dataDir = (process.env.PADEL_E2E_DATA_DIR ??= fs.mkdtempSync(path.join(os.tmpdir(), 'padel-e2e-')));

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
			SETUP_TOKEN: 'e2e-setup-code'
		}
	}
});
