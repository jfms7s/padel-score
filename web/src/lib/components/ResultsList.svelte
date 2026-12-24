<script lang="ts">
	// Finished matches as rows: cards on a phone, a table from 700px. The winning side's names take
	// that side's colour; a row with a link opens the final view.
	import ScoreParts from '#lib/components/ScoreParts.svelte';
	import type { ResultRowData } from '#lib/results.ts';
	import { strings } from '#lib/strings.ts';

	let { rows }: { rows: ResultRowData[] } = $props();

	const t = strings.results;
	const coverLabel = (row: ResultRowData) =>
		`${row.a} v ${row.b}, ${row.score}${row.winner ? `, ${t.winner} ${row.winner === 'a' ? row.a : row.b}` : ''}`;
	const CHIPS = { won: t.won, lost: t.lost, draw: t.draw, recorded: t.recordedChip };
</script>

{#snippet chip(row: ResultRowData)}
	<span class="chip {row.chip}">{CHIPS[row.chip]}</span>
{/snippet}

{#snippet score(row: ResultRowData)}
	<span class="num score">
		<ScoreParts score={row.score} />
	</span>
{/snippet}

{#snippet people(row: ResultRowData, side: 'a' | 'b')}
	{#each row.teams[side] as name, i (i)}
		{@const id = row.players?.[side][i]}
		{#if i > 0}{strings.teamNameSeparator}{/if}
		{#if id}<a class="player" href="/players/{encodeURIComponent(id)}">{name}</a>{:else}{name}{/if}
	{/each}
	{#if row.winner === side}<span class="visually-hidden">, {t.winner}</span>{/if}
{/snippet}

{#snippet open(row: ResultRowData, side: 'a' | 'b')}
	{#if row.players}
		{@render people(row, side)}
	{:else if row.href}
		<a class="open" href={row.href}>{@render people(row, side)}</a>
	{:else}
		{@render people(row, side)}
	{/if}
{/snippet}

<ul class="cards">
	{#each rows as row (row.id)}
		<li class="card">
			<div class="teams">
				{#if row.event}<span class="event">{row.event}</span>{/if}
				<span class="line a" class:win={row.winner === 'a'}>{@render people(row, 'a')}</span>
				<span class="line b" class:win={row.winner === 'b'}>{@render people(row, 'b')}</span>
				{#if row.href}<a class="cover" href={row.href} aria-label={coverLabel(row)}></a>{/if}
			</div>
			<div class="side">
				{@render score(row)}
				<time datetime={row.datetime}>{row.date}</time>
				{@render chip(row)}
			</div>
		</li>
	{/each}
</ul>

<div class="scroll">
	<table class="grid">
		<thead>
			<tr>
				<th>{t.columns.date}</th>
				<th>{t.columns.teamA}</th>
				<th>{t.columns.teamB}</th>
				<th class="right">{t.columns.score}</th>
				<th><span class="visually-hidden">{t.columns.result}</span></th>
			</tr>
		</thead>
		<tbody>
			{#each rows as row (row.id)}
				<tr>
					<td class="date">
						{#if row.players && row.href}
							<a class="open" href={row.href}><time datetime={row.datetime}>{row.date}</time></a>
						{:else}
							<time datetime={row.datetime}>{row.date}</time>
						{/if}
					</td>
					<td class="line a" class:win={row.winner === 'a'}>{@render open(row, 'a')}</td>
					<td class="line b" class:win={row.winner === 'b'}>{@render open(row, 'b')}</td>
					<td class="right">{@render score(row)}</td>
					<td>{@render chip(row)}</td>
				</tr>
			{/each}
		</tbody>
	</table>
</div>

<style>
	.cards {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: 8px;
	}
	.card {
		position: relative;
		display: flex;
		justify-content: space-between;
		gap: 12px;
		min-height: var(--tap);
		padding: 10px 14px;
		border: 1px solid var(--line);
		border-radius: 12px;
		background: var(--panel);
	}
	.teams {
		display: flex;
		flex-direction: column;
		min-width: 0;
	}
	.event {
		color: var(--muted);
		font-size: 13px;
		overflow-wrap: anywhere;
	}
	.line {
		overflow-wrap: anywhere;
	}
	.line.win {
		font-weight: 750;
	}
	.line.win.a {
		color: var(--a);
	}
	.line.win.b {
		color: var(--b);
	}
	.player {
		position: relative;
		z-index: 1;
		display: inline-flex;
		align-items: center;
		min-height: var(--tap);
		color: inherit;
		text-decoration: underline;
		text-decoration-color: var(--line);
		text-underline-offset: 3px;
	}
	.cover {
		position: absolute;
		inset: 0;
		border-radius: 12px;
	}
	.player:focus-visible,
	.cover:focus-visible,
	.open:focus-visible {
		outline: 2px solid var(--ink);
		outline-offset: 2px;
	}
	/* The score of a match with many sets wraps rather than squeezing the names. */
	.side {
		flex: none;
		max-width: 60%;
		display: flex;
		flex-direction: column;
		align-items: flex-end;
		gap: 4px;
	}
	.score {
		font-size: 24px;
		line-height: 1.1;
		text-align: right;
		/* The condensed numerals' space is too narrow to separate sets. */
		word-spacing: 0.35em;
	}
	time {
		color: var(--muted);
		font-size: 13px;
	}
	.chip {
		padding: 0 8px;
		border: 1px solid var(--line);
		border-radius: 999px;
		color: var(--muted);
		font-size: 13px;
		font-weight: 650;
		line-height: 22px;
	}
	.chip.won {
		border-color: transparent;
		background: var(--b-soft);
		color: var(--ink);
	}
	.chip.draw {
		border-color: transparent;
		background: var(--a-soft);
		color: var(--ink);
	}
	.scroll {
		display: none;
	}
	.open {
		color: inherit;
		text-decoration: none;
	}
	.open:hover {
		text-decoration: underline;
	}
	@media (min-width: 700px) {
		.cards {
			display: none;
		}
		.scroll {
			display: block;
			overflow-x: auto;
		}
		.grid {
			width: 100%;
			border-collapse: collapse;
		}
		th,
		td {
			padding: 10px 12px;
			border-bottom: 1px solid var(--line);
			text-align: left;
			vertical-align: middle;
		}
		th {
			color: var(--muted);
			font-size: 13px;
			font-weight: 650;
		}
		/* Room for three sets on one line. */
		.right {
			min-width: 8.75rem;
			text-align: right;
		}
		td {
			overflow-wrap: anywhere;
		}
		.date {
			color: var(--muted);
			white-space: nowrap;
		}
	}
</style>
