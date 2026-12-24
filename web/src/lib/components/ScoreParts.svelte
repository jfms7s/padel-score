<script lang="ts">
	// A score that only wraps between its parts: a set such as "6-4" is never split across lines.
	let { score }: { score: string } = $props();
</script>

{#each score.split(' ') as part, i (i)}{i > 0 ? ' ' : ''}<span class="set">{part}</span>{/each}

<style>
	.set {
		white-space: nowrap;
	}
</style>
