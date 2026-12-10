import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

type State = 'suspended' | 'running' | 'closed';

/** A fake AudioContext that records how it was made and resumed. */
function fakeContext(initial: State, resume: () => Promise<void> = () => Promise.resolve()) {
	const made: FakeContext[] = [];
	class FakeContext {
		state: State = initial;
		resume = vi.fn(resume);
		constructor() {
			made.push(this);
		}
	}
	return { Ctor: FakeContext, made };
}

/** The module afresh, since it keeps its AudioContext in a module-level variable. */
async function load() {
	vi.resetModules();
	return import('./audio');
}

const g = globalThis as { AudioContext?: unknown; webkitAudioContext?: unknown };

describe('audio', () => {
	beforeEach(() => {
		vi.stubGlobal('AudioContext', undefined);
		vi.stubGlobal('webkitAudioContext', undefined);
	});

	afterEach(() => {
		vi.unstubAllGlobals();
		delete g.AudioContext;
		delete g.webkitAudioContext;
	});

	it('has no context and is not ready before a tap', async () => {
		const audio = await load();
		expect(audio.audioContext()).toBeNull();
		expect(audio.audioReady()).toBe(false);
	});

	it('returns null when the browser has no AudioContext at all', async () => {
		const audio = await load();
		expect(audio.unlockAudio()).toBeNull();
		expect(audio.audioContext()).toBeNull();
	});

	it('creates one context, resumes it when suspended and reuses it on later taps', async () => {
		const { Ctor, made } = fakeContext('suspended');
		vi.stubGlobal('AudioContext', Ctor);
		const audio = await load();
		const first = audio.unlockAudio();
		expect(first).toBe(made[0]);
		expect(made).toHaveLength(1);
		expect(made[0]?.resume).toHaveBeenCalledTimes(1);
		expect(audio.unlockAudio()).toBe(first);
		expect(made).toHaveLength(1);
		expect(audio.audioContext()).toBe(first);
		expect(made[0]?.resume).toHaveBeenCalledTimes(2);
	});

	it('does not resume a context that is already running', async () => {
		const { Ctor, made } = fakeContext('running');
		vi.stubGlobal('AudioContext', Ctor);
		const audio = await load();
		expect(audio.unlockAudio()).toBe(made[0]);
		expect(made[0]?.resume).not.toHaveBeenCalled();
		expect(audio.audioReady()).toBe(true);
	});

	it('falls back to webkitAudioContext', async () => {
		const { Ctor, made } = fakeContext('running');
		vi.stubGlobal('webkitAudioContext', Ctor);
		const audio = await load();
		expect(audio.unlockAudio()).toBe(made[0]);
		expect(made).toHaveLength(1);
	});

	it('prefers AudioContext over webkitAudioContext', async () => {
		const standard = fakeContext('running');
		const legacy = fakeContext('running');
		vi.stubGlobal('AudioContext', standard.Ctor);
		vi.stubGlobal('webkitAudioContext', legacy.Ctor);
		const audio = await load();
		audio.unlockAudio();
		expect(standard.made).toHaveLength(1);
		expect(legacy.made).toHaveLength(0);
	});

	it('returns null and keeps no context when the constructor throws', async () => {
		vi.stubGlobal(
			'AudioContext',
			class {
				constructor() {
					throw new Error('blocked');
				}
			}
		);
		const audio = await load();
		expect(audio.unlockAudio()).toBeNull();
		expect(audio.audioContext()).toBeNull();
		expect(audio.audioReady()).toBe(false);
	});

	it('still returns the context when resume rejects, without an unhandled rejection', async () => {
		const { Ctor, made } = fakeContext('suspended', () => Promise.reject(new Error('not allowed')));
		vi.stubGlobal('AudioContext', Ctor);
		const unhandled = vi.fn();
		process.on('unhandledRejection', unhandled);
		try {
			const audio = await load();
			expect(audio.unlockAudio()).toBe(made[0]);
			await new Promise((resolve) => setTimeout(resolve, 0));
			expect(unhandled).not.toHaveBeenCalled();
		} finally {
			process.off('unhandledRejection', unhandled);
		}
	});

	it('returns null when reading the context state throws', async () => {
		class Throwing {
			get state(): State {
				throw new Error('gone');
			}
		}
		vi.stubGlobal('AudioContext', Throwing);
		const audio = await load();
		expect(audio.unlockAudio()).toBeNull();
	});

	it('is ready only while the context is running', async () => {
		const { Ctor, made } = fakeContext('suspended');
		vi.stubGlobal('AudioContext', Ctor);
		const audio = await load();
		audio.unlockAudio();
		expect(audio.audioReady()).toBe(false);
		if (made[0]) made[0].state = 'running';
		expect(audio.audioReady()).toBe(true);
		if (made[0]) made[0].state = 'closed';
		expect(audio.audioReady()).toBe(false);
	});

	it('is not ready when the state cannot be read', async () => {
		const audio = await load();
		// A context whose state reads once for unlockAudio, then throws.
		let reads = 0;
		vi.stubGlobal(
			'AudioContext',
			class {
				get state(): State {
					if (reads++ > 0) throw new Error('gone');
					return 'running';
				}
			}
		);
		expect(audio.unlockAudio()).not.toBeNull();
		expect(audio.audioReady()).toBe(false);
	});
});
