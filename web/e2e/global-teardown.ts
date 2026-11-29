import fs from 'node:fs';

// Removes the temp data directory playwright.config.ts made for the server.
export default function globalTeardown() {
	const dir = process.env.PADEL_E2E_DATA_DIR;
	if (dir) fs.rmSync(dir, { recursive: true, force: true });
}
