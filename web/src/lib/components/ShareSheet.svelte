<script lang="ts">
	// The "Viewing" QR code (read only) comes first, with a copy-link button. "Scoring" (a second
	// phone or a watch can keep score) sits below in a disclosure that is closed unless there is
	// no viewing link to show.
	import QrCode from '#lib/components/QrCode.svelte';
	import { strings } from '#lib/strings.ts';

	let {
		open = $bindable(false),
		scoring,
		viewing
	}: { open?: boolean; scoring: string; viewing: string | null } = $props();

	const s = strings.share;
	let dialog: HTMLDialogElement | undefined = $state();
	let details: HTMLDetailsElement | undefined = $state();
	let copied = $state<'scoring' | 'viewing' | null>(null);
	let copyFailed = $state(false);

	$effect(() => {
		if (!dialog) return;
		if (open && !dialog.open) {
			// The dialog stays mounted, so reset the disclosure on every open.
			if (details) details.open = viewing === null;
			dialog.showModal();
		}
		if (!open && dialog.open) dialog.close();
	});

	async function copy(which: 'scoring' | 'viewing', link: string) {
		copyFailed = false;
		try {
			await navigator.clipboard.writeText(link);
			copied = which;
			setTimeout(() => {
				if (copied === which) copied = null;
			}, 2000);
		} catch {
			copyFailed = true;
		}
	}
</script>

{#snippet figure(key: 'scoring' | 'viewing', label: string, hint: string, link: string)}
	<figure class="qr">
		<div class="code"><QrCode text={link} label={s.qr(label)} /></div>
		<figcaption>
			<strong>{label}</strong>
			<span class="hint">{hint}</span>
			<input class="link" readonly value={link} aria-label={label} onclick={(e) => e.currentTarget.select()} />
			<button type="button" class="copy" onclick={() => copy(key, link)}>
				{copied === key ? s.copied : s.copy}
			</button>
		</figcaption>
	</figure>
{/snippet}

<dialog bind:this={dialog} onclose={() => (open = false)} aria-labelledby="share-title">
	<div class="sheet">
		<header>
			<h2 id="share-title">{s.title}</h2>
			<form method="dialog">
				<button class="close" type="submit">{s.close}</button>
			</form>
		</header>
		<div class="codes">
			{#if viewing}
				{@render figure('viewing', s.viewing, s.viewingHint, viewing)}
			{:else}
				<figure class="qr">
					<figcaption>
						<strong>{s.viewing}</strong>
						<span class="hint">{s.noViewing}</span>
					</figcaption>
				</figure>
			{/if}
			<details bind:this={details} open={viewing === null}>
				<summary>{s.scoringMore}</summary>
				{@render figure('scoring', s.scoring, s.scoringHint, scoring)}
			</details>
		</div>
		{#if copyFailed}<p class="hint" role="alert">{s.copyFailed}</p>{/if}
	</div>
</dialog>

<style>
	dialog {
		width: min(100vw - 32px, 40rem);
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
		padding: 20px 18px;
	}
	header {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 12px;
		margin-bottom: 14px;
	}
	h2 {
		margin: 0;
		font-size: 22px;
		font-weight: 750;
		font-variation-settings: 'wdth' 85;
	}
	.codes {
		display: flex;
		flex-direction: column;
		gap: 16px;
	}
	summary {
		display: flex;
		align-items: center;
		justify-content: space-between;
		list-style: none;
		min-height: var(--tap);
		padding: 0 14px;
		border: 1px solid var(--line);
		border-radius: 16px;
		background: var(--glass);
		font-weight: 650;
		cursor: pointer;
	}
	summary::-webkit-details-marker {
		display: none;
	}
	summary::after {
		content: '';
		width: 8px;
		height: 8px;
		border-right: 2px solid currentColor;
		border-bottom: 2px solid currentColor;
		transform: rotate(45deg);
		margin-right: 4px;
	}
	details[open] summary::after {
		transform: rotate(-135deg);
	}
	details[open] summary {
		margin-bottom: 10px;
	}
	.qr {
		margin: 0;
		display: flex;
		flex-direction: column;
		gap: 10px;
		border: 1px solid var(--line);
		border-radius: 16px;
		padding: 14px;
		background: var(--glass);
	}
	.code {
		display: flex;
		justify-content: center;
	}
	figcaption {
		display: flex;
		flex-direction: column;
		gap: 6px;
	}
	.hint {
		font-size: 13px;
		color: var(--muted);
	}
	.link {
		min-height: var(--tap);
		width: 100%;
		font-size: 13px;
		padding: 0 10px;
		border: 1px solid var(--line);
		border-radius: 10px;
		background: var(--panel);
	}
	.copy,
	.close {
		border-radius: 12px;
		font-weight: 650;
		padding: 0 16px;
	}
	.copy {
		border: 0;
		background: var(--ink);
		color: var(--glass);
	}
	.close {
		background: transparent;
		color: var(--ink);
		border: 1px solid var(--line);
	}
</style>
