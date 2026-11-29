<script lang="ts">
	// The way back to the app from the scorer and spectator screens, styled as their round tools.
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

<style>
	/* The same round tool as the buttons beside it (their parents style `.tool` button-wise;
	   a link also needs the box and no underline). */
	.tool {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		min-width: var(--tap);
		min-height: var(--tap);
		padding: 0;
		border-radius: 999px;
		text-decoration: none;
		touch-action: manipulation;
		pointer-events: auto;
	}
	.tool.court {
		color: #fff;
		background: rgba(5, 11, 18, 0.55);
	}
	.tool.board {
		border: 1px solid var(--line);
		color: var(--muted);
		background: transparent;
	}
</style>
