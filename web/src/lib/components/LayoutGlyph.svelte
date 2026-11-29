<script lang="ts">
	// The layout button's icon: the court (sideways), the board (upright), or auto (a phone that turns).
	import type { Layout } from '#lib/fence.ts';

	let { layout }: { layout: Layout } = $props();
</script>

<svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
	{#if layout === 'court'}
		<rect x="2" y="6" width="20" height="12" rx="2" fill="none" stroke="currentColor" stroke-width="2" />
		<path d="M12 6v12" stroke="currentColor" stroke-width="2" />
	{:else if layout === 'board'}
		<rect x="6" y="2" width="12" height="20" rx="2" fill="none" stroke="currentColor" stroke-width="2" />
		<path d="M6 12h12" stroke="currentColor" stroke-width="2" />
	{:else}
		<rect x="3" y="2" width="10" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="2" />
		<path
			d="M9.5 21.5h7a4 4 0 0 0 4-4V13.5M18.3 15.7l2.2-2.2 2.2 2.2"
			fill="none"
			stroke="currentColor"
			stroke-width="2"
			stroke-linecap="round"
			stroke-linejoin="round"
		/>
	{/if}
</svg>
