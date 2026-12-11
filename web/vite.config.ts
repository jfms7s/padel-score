import { defineConfig } from 'vitest/config';
import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';

export default defineConfig({
	plugins: [
		sveltekit({
			compilerOptions: {
				runes: ({ filename }) => (filename.split(/[/\\]/).includes('node_modules') ? undefined : true)
			},
			// Pure SPA: the Rust server embeds build/ and serves index.html for unknown paths.
			adapter: adapter({ pages: 'build', assets: 'build', fallback: 'index.html' }),
			// An open page asks for a new deploy every minute (and on focus); see #lib/update.ts.
			version: { pollInterval: 60_000 },
			// Kit hashes its one inline bootstrap script into a <meta> CSP at build time (the app
			// is static, so there is no response to carry a header). Framing is refused by the
			// server's headers instead: frame-ancestors is ignored in a <meta>.
			csp: {
				mode: 'hash',
				directives: {
					'default-src': ['self'],
					// The scoring engine is WebAssembly.
					'script-src': ['self', 'wasm-unsafe-eval'],
					// Svelte sets inline style attributes and transitions.
					'style-src': ['self', 'unsafe-inline'],
					'img-src': ['self'],
					'font-src': ['self'],
					'connect-src': ['self'],
					'manifest-src': ['self'],
					'worker-src': ['self'],
					'object-src': ['none'],
					'base-uri': ['self'],
					'form-action': ['self']
				}
			}
		})
	],
	server: {
		proxy: {
			'/api': 'http://localhost:8080'
		}
	},
	test: {
		projects: [
			{
				extends: true,
				test: {
					name: 'node',
					include: ['src/**/*.{test,spec}.ts'],
					exclude: ['src/**/*.svelte.test.ts', 'src/**/*.dom.test.ts'],
					environment: 'node'
				}
			},
			{
				// Rune tests take Svelte's client runtime, so their effects actually run.
				extends: true,
				resolve: { conditions: ['browser'] },
				test: {
					name: 'runes',
					include: ['src/**/*.svelte.test.ts'],
					environment: './vitest-client-env.ts'
				}
			},
			{
				// Component tests: mounted with Svelte's client runtime in a happy-dom document.
				extends: true,
				resolve: { conditions: ['browser'] },
				test: {
					name: 'dom',
					include: ['src/**/*.dom.test.ts'],
					environment: 'happy-dom'
				}
			}
		]
	}
});
