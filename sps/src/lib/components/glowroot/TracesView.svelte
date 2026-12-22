<script lang="ts">
	/**
	 * The Traces tab, laid out like Glowroot's Transactions page on its
	 * slow-traces tab: agent | type on top with the range on the right, the
	 * transaction list on the left, and a card holding the chart and the
	 * criteria form (applied by Refresh). A click on a dot opens the trace.
	 *
	 * Only the slow-traces tab exists; the others (response time, queries,
	 * service calls, thread profile) need Glowroot's aggregates, which the
	 * database does not hold.
	 */
	import { untrack } from "svelte";
	import { formatTimestamp } from "$lib/format";
	import { COMPARATORS, type Comparator } from "$lib/api/glowroot";
	import {
		RANGES,
		agents,
		applyCriteria,
		blankCriteria,
		currentZoom,
		dependencies,
		limitOf,
		load,
		loadFacets,
		openTrace,
		prefs,
		rangeWindow,
		resetSelection,
		setRange,
		typesForAgent,
		view,
		zoomBack,
		zoomTo,
		type Criteria,
		type RangeId,
	} from "$lib/glowroot-traces.svelte";
	import { db } from "$lib/database.svelte";
	import { history } from "$lib/glowroot.svelte";
	import { formatNanos } from "$lib/components/glowroot/units";
	import Icon from "$lib/components/Icon.svelte";
	import TransactionTree from "$lib/components/glowroot/TransactionTree.svelte";
	import SlowTraceScatter from "$lib/components/glowroot/SlowTraceScatter.svelte";
	import TraceModal from "$lib/components/glowroot/TraceModal.svelte";

	const num = new Intl.NumberFormat();
	const rangeFmt = new Intl.DateTimeFormat(undefined, {
		month: "short",
		day: "numeric",
		hour: "2-digit",
		minute: "2-digit",
		hour12: false,
	});

	const comparatorLabel: Record<Comparator, string> = {
		begins: "Begins with",
		equals: "Equals",
		ends: "Ends with",
		contains: "Contains",
		"not-contains": "Does not contain",
	};

	// the agents and types follow the database and finished runs
	$effect(() => {
		void [db.epoch, history.version, view.version];
		untrack(() => void loadFacets());
	});

	// the list and chart follow every selection; keyed on the JSON so a
	// facets refresh that changes nothing does not re-read
	const key = $derived(JSON.stringify(dependencies()));
	$effect(() => {
		void key;
		untrack(() => void load());
	});

	const zoom = $derived(currentZoom());
	const counts = $derived.by(() => {
		let unfetched = 0;
		for (const p of view.points) if (p.stored === "point") unfetched += 1;
		return { unfetched };
	});

	const selectionLabel = $derived(
		view.selection.kind === "all"
			? `All ${prefs.transactionType.value} Transactions`
			: view.selection.kind === "unnamed"
				? "Not fetched yet"
				: view.selection.name || "(no name)",
	);

	// the form edits a draft; Refresh applies it, as in Glowroot
	let draft = $state<Criteria>({ ...untrack(() => view.criteria) });

	function refresh(e?: SubmitEvent) {
		e?.preventDefault();
		applyCriteria(draft);
	}

	function clear() {
		draft = blankCriteria();
		prefs.slow.value = true;
		prefs.error.value = true;
		applyCriteria(draft);
	}

	function onAgent(e: Event) {
		prefs.agentId.value = (e.currentTarget as HTMLSelectElement).value;
		const types = typesForAgent();
		if (types.length > 0 && !types.includes(prefs.transactionType.value))
			prefs.transactionType.value = types[0];
		resetSelection();
	}

	function onType(e: Event) {
		prefs.transactionType.value = (e.currentTarget as HTMLSelectElement).value;
		resetSelection();
	}

	const limit = $derived(limitOf(view.criteria));
</script>

<div class="traces">
	{#if view.facets.length === 0}
		<div class="nothing">
			{#if view.error}
				<p class="error">{view.error}</p>
			{:else}
				<p>No Glowroot traces in the open database yet.</p>
				<p class="muted">Run an ingest on the Ingest tab: points mode lists them in seconds.</p>
			{/if}
		</div>
	{:else}
		<header class="top">
			<label class="picker">
				<select value={prefs.agentId.value} onchange={onAgent} aria-label="Agent">
					<option value="">All agents</option>
					{#each agents() as a (a.id)}<option value={a.id}>{a.label}</option>{/each}
				</select>
				<span class="caret" aria-hidden="true"></span>
			</label>
			<span class="divider" aria-hidden="true"></span>
			<label class="picker">
				<select value={prefs.transactionType.value} onchange={onType} aria-label="Transaction type">
					{#each typesForAgent() as t (t)}<option value={t}>{t}</option>{/each}
				</select>
				<span class="caret" aria-hidden="true"></span>
			</label>
			<span class="spacer"></span>
			<label class="picker small">
				<select
					value={prefs.range.value}
					onchange={(e) => setRange((e.currentTarget as HTMLSelectElement).value as RangeId)}
					aria-label="Time range"
					title="Back from the newest stored trace of this agent and type"
				>
					{#each RANGES as r (r.id)}<option value={r.id}>{r.label}</option>{/each}
				</select>
				<span class="caret" aria-hidden="true"></span>
			</label>
		</header>

		<div class="main">
			<aside><TransactionTree /></aside>

			<section class="card">
				<header class="card-head">
					<h2 title={selectionLabel}>{selectionLabel}</h2>
				</header>

				<div class="card-body">
					<nav class="tabs" aria-label="Views">
						<span class="tab on" aria-current="page">
							Slow traces <span class="count">({num.format(view.points.length)}{view.capped ? "+" : ""})</span>
						</span>
					</nav>

					<div class="toolbar">
						{#if zoom}
							<span class="zoomed">
								{formatTimestamp(rangeFmt, zoom.from)} – {formatTimestamp(rangeFmt, zoom.to)}
								<span class="sep">·</span>
								{formatNanos(zoom.minNanos)} – {formatNanos(zoom.maxNanos)}
							</span>
						{/if}
						<span class="spacer"></span>
						{#if view.loading}<span class="spinner" aria-label="reading"></span>{/if}
						<button
							type="button"
							class="icon"
							onclick={zoomBack}
							disabled={!zoom}
							title="Zoom out (or double-click the chart)"
							aria-label="Zoom out"
						>
							<Icon name="zoomOut" size={15} />
						</button>
						<button type="button" class="icon" onclick={() => refresh()} title="Refresh" aria-label="Refresh">
							<Icon name="refresh" size={14} />
						</button>
						<button type="button" class="icon help" aria-label="Help">
							<Icon name="help" size={15} />
							<span class="pop">
								Each dot is a captured trace: Glowroot keeps a trace when it is slower than the agent's
								threshold or ends in an error, so these are not all requests.
								<br /><br />
								Drag a box to zoom in; double-click or the magnifier steps back. Click a dot to open the
								trace. <span class="dot error"></span> error, <span class="dot hollow"></span> only the
								point is stored.
							</span>
						</button>
					</div>

					{#if view.error}<p class="error">{view.error}</p>{/if}
					<div class="chart">
						<SlowTraceScatter
							points={view.points}
							{zoom}
							domain={rangeWindow()}
							onzoom={zoomTo}
							onback={zoomBack}
							onopen={(p) => openTrace(p.agentId, p.traceId)}
						/>
					</div>
					{#if view.capped && limit !== null}
						<p class="capped">
							Showing the slowest {num.format(limit)}. Raise the result limit or zoom in to see the rest.
						</p>
					{/if}

					<form class="criteria" onsubmit={refresh}>
						<span class="label">Response time</span>
						<div class="group">
							<select bind:value={draft.durationCmp} aria-label="Response time comparison">
								<option value="gt">Greater than</option>
								<option value="lt">Less than</option>
							</select>
							<input type="text" inputmode="decimal" bind:value={draft.millis} placeholder="0" aria-label="Response time" />
							<span class="suffix">milliseconds</span>
						</div>

						<span class="label">Headline/URL</span>
						<div class="group">
							<select bind:value={draft.headlineCmp} aria-label="Headline comparison">
								{#each COMPARATORS as c (c)}<option value={c}>{comparatorLabel[c]}</option>{/each}
							</select>
							<input type="text" bind:value={draft.headline} aria-label="Headline" spellcheck="false" />
						</div>

						<span class="label">User</span>
						<div class="group">
							<select bind:value={draft.userCmp} aria-label="User comparison">
								{#each COMPARATORS as c (c)}<option value={c}>{comparatorLabel[c]}</option>{/each}
							</select>
							<input type="text" bind:value={draft.user} aria-label="User" spellcheck="false" />
						</div>

						<span class="label">Include</span>
						<div class="checks">
							<label><input type="checkbox" bind:checked={prefs.slow.value} /><span class="dot slow"></span>slow</label>
							<label><input type="checkbox" bind:checked={prefs.error.value} /><span class="dot error"></span>error</label>
							{#if counts.unfetched > 0}
								<span class="hint"><span class="dot hollow"></span>{num.format(counts.unfetched)} not fetched</span>
							{/if}
						</div>

						<span class="label">Result limit</span>
						<div class="group narrow">
							<input type="text" inputmode="numeric" bind:value={draft.limit} placeholder="none" aria-label="Result limit" />
						</div>

						<span></span>
						<div class="buttons">
							<button type="submit" class="primary">Refresh</button>
							<button type="button" onclick={clear}>Clear criteria</button>
							<button type="button" class="icon help info" aria-label="About the criteria">
								<Icon name="info" size={16} />
								<span class="pop">
									Headline and user match stored traces only, ignoring case: a point listed without its
									trace has neither, so setting one hides the hollow dots. The result limit keeps the
									slowest; leave it empty for every trace.
								</span>
							</button>
						</div>
					</form>
				</div>
			</section>
		</div>
	{/if}
</div>

{#if view.open}
	{#key `${view.open.agentId}\u001f${view.open.traceId}`}
		<TraceModal agentId={view.open.agentId} traceId={view.open.traceId} />
	{/key}
{/if}

<style>
	.traces {
		max-width: 1440px;
		margin: 0 auto;
		padding: 22px 28px 48px;
	}
	.nothing {
		margin: 48px auto;
		text-align: center;
		font-size: 13px;
	}
	.spacer {
		flex: 1;
	}

	/* ── top bar: agent | type ····· range ─────────────────────────── */
	.top {
		display: flex;
		align-items: center;
		gap: 14px;
		flex-wrap: wrap;
		margin-bottom: 26px;
	}
	.picker {
		position: relative;
		display: inline-flex;
	}
	.picker select {
		appearance: none;
		max-width: 420px;
		padding: 9px 44px 9px 18px;
		background: var(--bg-soft);
		border: 1px solid var(--hairline);
		border-radius: calc(var(--radius) + 2px);
		font-size: 22px;
		font-weight: 600;
		letter-spacing: -0.01em;
		color: var(--fg-strong);
		cursor: pointer;
		text-overflow: ellipsis;
		transition:
			background 0.12s ease,
			border-color 0.12s ease;
	}
	.picker select:hover {
		background: var(--bg-hover);
		border-color: color-mix(in srgb, var(--accent) 40%, var(--hairline));
	}
	.picker.small select {
		padding: 8px 40px 8px 16px;
		font-size: 15px;
		font-weight: 500;
	}
	.caret {
		position: absolute;
		right: 18px;
		top: 50%;
		border: 5px solid transparent;
		border-top-color: var(--fg-muted);
		transform: translateY(-2px);
		pointer-events: none;
	}
	.small .caret {
		right: 15px;
		border-width: 4px;
	}
	.divider {
		width: 3px;
		height: 38px;
		border-radius: 2px;
		background: var(--accent);
	}

	/* ── list | card ───────────────────────────────────────────────── */
	.main {
		display: grid;
		grid-template-columns: minmax(260px, 360px) minmax(0, 1fr);
		gap: 22px;
		align-items: start;
	}
	@media (max-width: 960px) {
		.main {
			grid-template-columns: minmax(0, 1fr);
		}
	}

	.card {
		min-width: 0;
		background: var(--bg-soft);
		border: 1px solid var(--hairline);
		border-radius: calc(var(--radius) + 2px);
		overflow: hidden;
	}
	.card-head {
		padding: 20px 26px;
		background: color-mix(in srgb, var(--accent) 7%, var(--bg-soft));
		border-bottom: 1px solid var(--hairline);
	}
	h2 {
		margin: 0;
		font-size: 24px;
		font-weight: 600;
		letter-spacing: -0.01em;
		color: var(--fg-strong);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.card-body {
		padding: 18px 26px 28px;
	}

	.tabs {
		display: flex;
		gap: 4px;
		border-bottom: 1px solid var(--hairline);
	}
	.tab {
		margin-bottom: -1px;
		padding: 9px 18px;
		font-size: 13px;
		color: var(--fg-muted);
		border-bottom: 2px solid transparent;
	}
	.tab.on {
		color: var(--fg-strong);
		border-bottom-color: var(--accent);
	}
	.count {
		color: var(--fg-muted);
		font-variant-numeric: tabular-nums;
	}

	.toolbar {
		display: flex;
		align-items: center;
		gap: 4px;
		min-height: 34px;
		margin: 14px 0 4px;
	}
	.zoomed {
		padding: 3px 10px;
		border-radius: 99px;
		background: color-mix(in srgb, var(--accent) 14%, transparent);
		font-family: var(--font-mono);
		font-size: 11px;
		color: var(--fg-strong);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.sep {
		margin: 0 4px;
		opacity: 0.6;
	}
	.icon {
		position: relative;
		display: inline-grid;
		place-items: center;
		width: 30px;
		height: 30px;
		padding: 0;
		background: none;
		border: none;
		border-radius: 50%;
		color: var(--fg-muted);
		cursor: pointer;
		transition:
			background 0.12s ease,
			color 0.12s ease;
	}
	.icon:hover:not(:disabled),
	.icon:focus-visible {
		background: var(--bg-hover);
		color: var(--fg-strong);
	}
	.icon:disabled {
		opacity: 0.35;
		cursor: default;
	}
	.pop {
		position: absolute;
		top: calc(100% + 6px);
		right: 0;
		z-index: 5;
		width: 300px;
		padding: 12px 14px;
		background: var(--bg-hard);
		border: 1px solid var(--hairline);
		border-radius: var(--radius);
		box-shadow: var(--shadow);
		font-size: 12px;
		line-height: 1.55;
		text-align: left;
		color: var(--fg);
		cursor: default;
		visibility: hidden;
		opacity: 0;
		transform: translateY(-3px);
		transition:
			opacity 0.12s ease,
			transform 0.12s ease,
			visibility 0.12s;
	}
	.help:hover .pop,
	.help:focus-within .pop {
		visibility: visible;
		opacity: 1;
		transform: none;
	}
	.info .pop {
		left: 0;
		right: auto;
	}
	.info {
		color: var(--blue);
	}
	.help .pop {
		font-weight: 400;
		white-space: normal;
	}
	.spinner {
		width: 13px;
		height: 13px;
		margin-right: 6px;
		border: 2px solid var(--hairline);
		border-top-color: var(--accent);
		border-radius: 50%;
		animation: spin 0.7s linear infinite;
	}
	@keyframes spin {
		to {
			transform: rotate(360deg);
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.spinner {
			animation: none;
		}
	}

	.chart {
		height: 380px;
	}
	.capped {
		margin: 6px 0 0;
		font-size: 12px;
		color: var(--alert);
		text-align: center;
	}

	/* ── criteria: right-aligned labels, joined control groups ─────── */
	.criteria {
		display: grid;
		grid-template-columns: max-content minmax(0, 480px);
		justify-content: center;
		align-items: center;
		gap: 14px 22px;
		margin-top: 28px;
		font-size: 13px;
	}
	.label {
		justify-self: end;
		color: var(--fg);
	}
	.group {
		display: flex;
		min-width: 0;
		border: 1px solid var(--hairline);
		border-radius: var(--radius);
		background: var(--bg-hard);
		overflow: hidden;
		transition: border-color 0.12s ease;
	}
	.group:focus-within {
		border-color: color-mix(in srgb, var(--accent) 60%, transparent);
	}
	.group.narrow {
		width: 160px;
	}
	.group select,
	.group input,
	.suffix {
		padding: 8px 12px;
		background: none;
		border: none;
		border-radius: 0;
		font-size: 13px;
		color: var(--fg-strong);
	}
	.group select {
		flex: none;
		background: var(--bg-soft);
		border-right: 1px solid var(--hairline);
		cursor: pointer;
	}
	.group input {
		flex: 1;
		min-width: 0;
		outline: none;
		font-family: var(--font-mono);
	}
	.suffix {
		flex: none;
		background: var(--bg-soft);
		border-left: 1px solid var(--hairline);
		color: var(--fg-muted);
	}
	.checks {
		display: flex;
		align-items: center;
		gap: 18px;
		font-size: 12px;
	}
	.checks label {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		cursor: pointer;
		color: var(--fg);
	}
	.checks input {
		margin: 0;
		accent-color: var(--accent);
	}
	.hint {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		color: var(--fg-muted);
	}
	.buttons {
		display: flex;
		align-items: center;
		gap: 10px;
		margin-top: 4px;
	}
	.buttons button:not(.icon) {
		padding: 8px 18px;
		font-size: 13px;
		border: 1px solid var(--hairline);
		background: var(--bg-hard);
		color: var(--fg-strong);
	}
	.buttons button:not(.icon):hover {
		background: var(--bg-hover);
	}
	.buttons .primary {
		background: var(--accent);
		border-color: var(--accent);
		color: var(--bg);
		font-weight: 700;
	}
	.buttons .primary:hover {
		background: var(--accent);
		opacity: 0.88;
	}

	.dot {
		display: inline-block;
		width: 8px;
		height: 8px;
		border-radius: 50%;
		vertical-align: middle;
	}
	.dot.slow {
		background: var(--blue);
	}
	.dot.error {
		background: var(--red);
	}
	.dot.hollow {
		border: 1.5px solid var(--fg-muted);
	}
	.muted {
		color: var(--fg-muted);
		font-size: 12px;
	}
	.error {
		color: var(--red);
		font-size: 12px;
	}
</style>
