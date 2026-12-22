<script lang="ts">
	/**
	 * The left list of the Traces tab, laid out like Glowroot's: a sort
	 * picker on top, "All <type> Transactions" at 100 %, then each name with
	 * its share, ten at a time behind "Show more". Aggregated from the stored
	 * traces, so a name is never folded into a "limit exceeded" bucket.
	 */
	import type { NameSummary } from "$lib/api/glowroot";
	import { prefs, select, view, type NameSort } from "$lib/glowroot-traces.svelte";

	const PAGE = 10;
	const num = new Intl.NumberFormat();
	const pct = new Intl.NumberFormat(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
	const ms = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });

	const sortLabel: Record<NameSort, string> = {
		total: "By total time (%)",
		average: "By average time (ms)",
		count: "By trace count",
		max: "By max time (ms)",
	};

	function measure(n: NameSummary, sort: NameSort): number {
		switch (sort) {
			case "total":
				return n.totalNanos;
			case "count":
				return n.count;
			case "average":
				return n.count === 0 ? 0 : n.totalNanos / n.count;
			case "max":
				return n.maxNanos;
		}
	}

	const names = $derived(view.transactions?.names ?? []);
	const sorted = $derived(
		names.toSorted(
			(a, b) => measure(b, prefs.sort.value) - measure(a, prefs.sort.value) || a.name.localeCompare(b.name),
		),
	);

	/** the "All" row: every stored trace in the scope */
	const all = $derived.by((): NameSummary => {
		let count = 0;
		let totalNanos = 0;
		let maxNanos = 0;
		let errorCount = 0;
		for (const n of names) {
			count += n.count;
			totalNanos += n.totalNanos;
			maxNanos = Math.max(maxNanos, n.maxNanos);
			errorCount += n.errorCount;
		}
		return { name: "", count, totalNanos, maxNanos, errorCount };
	});

	function shown(n: NameSummary): string {
		const sort = prefs.sort.value;
		const v = measure(n, sort);
		if (sort === "total") return `${pct.format(all.totalNanos > 0 ? (v / all.totalNanos) * 100 : 0)} %`;
		if (sort === "count") return num.format(v);
		return ms.format(v / 1e6);
	}

	/** share of the largest, for the faint bar under each row */
	const top = $derived(sorted.length > 0 ? measure(sorted[0], prefs.sort.value) : 0);

	let limit = $state(PAGE);
	// a new type, agent or sort starts from the first page again
	$effect(() => {
		void [prefs.transactionType.value, prefs.agentId.value, prefs.sort.value];
		limit = PAGE;
	});
	const visible = $derived(sorted.slice(0, limit));
	const unnamed = $derived(view.transactions?.unnamed ?? 0);
	const sel = $derived(view.selection);

	function tip(n: NameSummary): string {
		const avg = n.count === 0 ? 0 : n.totalNanos / n.count;
		return [
			n.name,
			`${num.format(n.count)} traces · avg ${ms.format(avg / 1e6)} ms · max ${ms.format(n.maxNanos / 1e6)} ms`,
			n.errorCount > 0 ? `${num.format(n.errorCount)} with errors` : "",
		]
			.filter(Boolean)
			.join("\n");
	}
</script>

<div class="tree">
	<label class="sort">
		<select bind:value={prefs.sort.value} aria-label="Sort transactions">
			{#each Object.entries(sortLabel) as [id, label] (id)}
				<option value={id}>{label}</option>
			{/each}
		</select>
		<span class="caret" aria-hidden="true"></span>
	</label>

	<ul>
		<li>
			<button
				type="button"
				class="row all"
				class:active={sel.kind === "all"}
				onclick={() => select({ kind: "all" })}
				title={tip({ ...all, name: `All ${prefs.transactionType.value} Transactions` })}
			>
				<span class="name">All {prefs.transactionType.value} Transactions</span>
				<span class="value">{prefs.sort.value === "total" ? "100.0 %" : shown(all)}</span>
			</button>
		</li>

		{#if unnamed > 0}
			<li>
				<button
					type="button"
					class="row unnamed"
					class:active={sel.kind === "unnamed"}
					onclick={() => select({ kind: "unnamed" })}
					title="Points listed without their trace. The name is known once the header is fetched (a headers run, or open one and fetch it)."
				>
					<span class="name">Not fetched yet</span>
					<span class="value">{num.format(unnamed)} pts</span>
				</button>
			</li>
		{/if}

		{#each visible as n (n.name)}
			<li>
				<button
					type="button"
					class="row"
					class:active={sel.kind === "name" && sel.name === n.name}
					onclick={() => select({ kind: "name", name: n.name })}
					title={tip(n)}
				>
					<span class="bar" style:width="{top > 0 ? (measure(n, prefs.sort.value) / top) * 100 : 0}%"></span>
					<span class="name">{n.name || "(no name)"}</span>
					{#if n.errorCount > 0}<span class="err" aria-label="{n.errorCount} with errors"></span>{/if}
					<span class="value">{shown(n)}</span>
				</button>
			</li>
		{:else}
			{#if !view.loading}
				<li class="empty">
					{unnamed > 0 ? "Names appear once trace headers are fetched." : "No traces stored for this type."}
				</li>
			{/if}
		{/each}

		{#if sorted.length > limit}
			<li>
				<button type="button" class="row more" onclick={() => (limit *= 2)}>
					Show more <span class="left">{num.format(sorted.length - limit)} left</span>
				</button>
			</li>
		{/if}
	</ul>
</div>

<style>
	.tree {
		background: var(--bg-soft);
		border: 1px solid var(--hairline);
		border-radius: calc(var(--radius) + 2px);
		overflow: hidden;
	}

	.sort {
		position: relative;
		display: block;
		border-bottom: 1px solid var(--hairline);
	}
	.sort select {
		appearance: none;
		width: 100%;
		padding: 12px 36px 12px 16px;
		background: color-mix(in srgb, var(--accent) 7%, var(--bg-soft));
		border: none;
		border-radius: 0;
		font-size: 12px;
		color: var(--fg-strong);
		cursor: pointer;
	}
	.sort select:hover {
		background: color-mix(in srgb, var(--accent) 12%, var(--bg-soft));
	}
	.caret {
		position: absolute;
		right: 16px;
		top: 50%;
		border: 4px solid transparent;
		border-top-color: var(--fg-muted);
		transform: translateY(-2px);
		pointer-events: none;
	}

	ul {
		margin: 0;
		padding: 0;
		list-style: none;
	}
	li + li {
		border-top: 1px solid var(--hairline);
	}

	.row {
		position: relative;
		display: flex;
		align-items: flex-start;
		gap: 10px;
		width: 100%;
		padding: 11px 16px;
		background: none;
		border: none;
		border-radius: 0;
		text-align: left;
		font-size: 12px;
		line-height: 1.45;
		color: var(--fg);
		cursor: pointer;
		transition: background 0.12s ease;
	}
	.row:hover {
		background: var(--bg-hover);
	}
	.row::before {
		content: "";
		position: absolute;
		left: 0;
		top: 0;
		bottom: 0;
		width: 3px;
		background: transparent;
		transition: background 0.12s ease;
	}
	.row.active {
		background: color-mix(in srgb, var(--accent) 13%, transparent);
		color: var(--fg-strong);
	}
	.row.active::before {
		background: var(--accent);
	}
	.row.all {
		padding-top: 13px;
		padding-bottom: 13px;
		font-weight: 700;
		color: var(--fg-strong);
	}

	.name {
		flex: 1;
		min-width: 0;
		/* URLs wrap like Glowroot's list, at most two lines */
		overflow-wrap: anywhere;
		display: -webkit-box;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		-webkit-box-orient: vertical;
		overflow: hidden;
	}
	.value {
		flex: none;
		font-family: var(--font-mono);
		font-variant-numeric: tabular-nums;
		color: var(--fg-muted);
	}
	.active .value,
	.all .value {
		color: var(--fg-strong);
	}
	.bar {
		position: absolute;
		left: 0;
		bottom: 0;
		height: 2px;
		background: color-mix(in srgb, var(--accent) 45%, transparent);
		pointer-events: none;
	}
	.err {
		flex: none;
		width: 6px;
		height: 6px;
		margin-top: 6px;
		border-radius: 50%;
		background: var(--red);
	}

	.unnamed {
		font-style: italic;
		color: var(--fg-muted);
	}
	.more {
		font-style: italic;
		color: var(--fg-muted);
	}
	.more:hover {
		color: var(--accent);
	}
	.left {
		margin-left: 6px;
		font-style: normal;
		font-size: 11px;
		opacity: 0.7;
	}
	.empty {
		padding: 14px 16px;
		font-size: 12px;
		color: var(--fg-muted);
	}
</style>
