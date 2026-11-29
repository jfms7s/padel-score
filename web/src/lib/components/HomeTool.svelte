<script lang="ts">
	// The way back to the app from the scorer and spectator screens, styled as their round tools (global `.tool`).
	import { strings } from '#lib/strings.ts';

	let { tone }: { tone: 'court' | 'board' } = $props();
</script>

<a class="tool {tone}" href="/" aria-label={strings.nav.back(strings.nav.home)}>
	<svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
		<path
			d="M15 5l-7 7 7 7"
			fill="none"
			stroke="currentColor"
			stroke-width="2.5"
			stroke-linecap="round"
			stroke-linejoin="round"
		/>
	</svg>
</a>
