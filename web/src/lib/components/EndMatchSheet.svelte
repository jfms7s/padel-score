<script lang="ts">
	// "End the match?" on an unlimited match: what the result would be, then it asks. Undo takes
	// an end back, so this is only a check against a stray tap.
	import { endPreview } from '#lib/fence.ts';
	import type { Replay } from '#lib/queue.ts';
	import { strings } from '#lib/strings.ts';
	import type { MatchView } from '#lib/types.ts';

	let {
		view,
		replay,
		onconfirm,
		onclose
	}: {
		/** The score on screen, taps not on the server yet included. */
		view: MatchView;
		/** Null without a local engine: the sheet then only asks. */
		replay: Replay | null;
		onconfirm: () => void;
		onclose: () => void;
	} = $props();

	const s = strings.endMatch;
	let dialog: HTMLDialogElement | undefined = $state();
	const preview = $derived(endPreview(view, replay));

	$effect(() => {
		dialog?.showModal();
	});
</script>

<dialog class="end" bind:this={dialog} {onclose} aria-labelledby="end-title">
	<div class="sheet">
		<h2 id="end-title">{s.title}</h2>
		{#if preview}
			<p><strong>{preview.result}</strong></p>
			<p class="summary">{preview.summary}</p>
			{#if preview.unfinished}<p class="hint">{s.unfinished}</p>{/if}
		{/if}
		<p class="hint">{s.undoHint}</p>
		<div class="actions">
			<button class="primary" type="button" onclick={onconfirm}>{s.open}</button>
			<form method="dialog">
				<button class="secondary" type="submit">{s.cancel}</button>
			</form>
		</div>
	</div>
</dialog>

<style>
	dialog {
		width: min(100vw - 32px, 28rem);
		max-height: calc(100dvh - 32px);
		padding: 0;
		border: 1px solid var(--line);
		border-radius: 18px;
		background: var(--panel);
		color: var(--ink);
	}
	dialog::backdrop {
		background: rgba(5, 11, 18, 0.55);
	}
	.sheet {
		display: flex;
		flex-direction: column;
		gap: 10px;
		padding: 20px 18px;
	}
	h2 {
		margin: 0;
		font-size: 22px;
		font-weight: 750;
		font-variation-settings: 'wdth' 85;
	}
	p {
		margin: 0;
		overflow-wrap: anywhere;
	}
	.summary {
		font-feature-settings: 'tnum';
	}
	.hint {
		font-size: 14px;
		color: var(--muted);
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.actions form {
		display: contents;
	}
	button {
		min-height: var(--tap);
		padding: 0 18px;
		border-radius: 12px;
		font-weight: 650;
		font-size: 16px;
	}
	.primary {
		border: 0;
		background: var(--ink);
		color: var(--glass);
	}
	.secondary {
		border: 1px solid var(--line);
		background: transparent;
		color: var(--ink);
	}
</style>
