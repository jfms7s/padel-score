// Test helper: load the real scoring engine from its wasm file, once per test file.

import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { engineReady, initEngineSync } from '../engine';

export function loadEngine(): void {
	if (engineReady()) return;
	// From web/, where vitest runs: in a DOM test `import.meta.url` is not a file URL.
	initEngineSync(readFileSync(join(process.cwd(), 'src/lib/wasm/padel_scoring_wasm_bg.wasm')));
}
