<script lang="ts">
	/**
	 * One trace, laid out like Glowroot 0.14's trace view: the header
	 * (transaction, timing, user, attributes, detail, error, JVM thread
	 * stats), then folding sections for the Breakdown (timer tree), Trace
	 * entries, Query stats and the main and auxiliary thread profiles.
	 *
	 * Reads only the database. A trace with only its point or its header
	 * stored offers "Fetch trace", which needs the collector connected on the
	 * Ingest tab; after it, everything re-reads.
	 */
	import {
		glowrootFetchTrace,
		glowrootTraceDetail,
		glowrootTraceProfile,
		type EntryRow,
		type GlowrootException,
		type ProfileTree as Profile,
		type QueryRow,
		type ScatterPoint,
		type TraceDetail,
	} from "$lib/api/glowroot";
	import { formatTimestamp } from "$lib/format";
	import { ready } from "$lib/glowroot.svelte";
	import { closeTrace, view } from "$lib/glowroot-traces.svelte";
	import ProfileTree from "$lib/components/glowroot/ProfileTree.svelte";
	import { formatBytes, formatNanos, stat } from "$lib/components/glowroot/units";

	interface Props {
		agentId: string;
		traceId: string;
	}

	let { agentId, traceId }: Props = $props();

	const num = new Intl.NumberFormat();
	const timeFmt = new Intl.DateTimeFormat(undefined, {
		year: "numeric",
		month: "short",
		day: "numeric",
		hour: "2-digit",
		minute: "2-digit",
		second: "2-digit",
		fractionalSecondDigits: 3,
		hour12: false,
	});

	let detail = $state<TraceDetail | null>(null);
	let loading = $state(true);
	let error = $state<string | null>(null);
	let fetching = $state(false);
	let fetchError = $state<string | null>(null);

	/** the scatter's point, for a trace with nothing but its point stored */
	const point = $derived<ScatterPoint | undefined>(
		view.points.find((p) => p.agentId === agentId && p.traceId === traceId),
	);

	let seq = 0;
	async function load() {
		const mine = ++seq;
		loading = true;
		error = null;
		try {
			const d = await glowrootTraceDetail(agentId, traceId);
			if (mine !== seq) return;
			detail = d;
		} catch (e) {
			if (mine === seq) error = String(e);
		} finally {
			if (mine === seq) loading = false;
		}
	}

	$effect(() => {
		void [agentId, traceId];
		detail = null;
		profiles = { main: null, aux: null };
		void load();
	});

	async function fetchTrace() {
		fetching = true;
		fetchError = null;
		try {
			await glowrootFetchTrace(agentId, traceId);
			profiles = { main: null, aux: null };
			await load();
			view.version += 1;
		} catch (e) {
			fetchError = String(e);
		} finally {
			fetching = false;
		}
	}

	// ── profiles, read when their section opens ─────────────────────────
	type ProfileState = { loading: boolean; tree: Profile | null; error: string | null };
	let profiles = $state<{ main: ProfileState | null; aux: ProfileState | null }>({
		main: null,
		aux: null,
	});

	async function loadProfile(kind: "main" | "aux") {
		if (!detail || profiles[kind] !== null) return;
		const key = detail.header.traceKey;
		profiles[kind] = { loading: true, tree: null, error: null };
		try {
			const tree = await glowrootTraceProfile(key, kind);
			if (detail?.header.traceKey !== key) return;
			profiles[kind] = { loading: false, tree, error: null };
		} catch (e) {
			profiles[kind] = { loading: false, tree: null, error: String(e) };
		}
	}

	function onkeydown(e: KeyboardEvent) {
		if (e.key === "Escape") closeTrace();
	}

	// ── helpers ──────────────────────────────────────────────────────────
	const h = $derived(detail?.header ?? null);
	const needsFetch = $derived(h === null || !h.detailsFetched);
	const timerKinds = $derived(
		detail ? [...new Set(detail.timers.map((t) => t.kind))] : [],
	);
	const kindLabel: Record<string, string> = {
		main: "Main thread",
		aux: "Auxiliary threads",
		async: "Async",
	};

	/** the exception and its causes, outermost first */
	function chain(e: GlowrootException | null): GlowrootException[] {
		const out: GlowrootException[] = [];
		let cur = e ?? undefined;
		while (cur && out.length < 50) {
			out.push(cur);
			cur = cur.cause;
		}
		return out;
	}

	/** Glowroot's detail map as label/value lines, nested maps indented */
	function detailLines(d: Record<string, unknown> | null): { depth: number; key: string; value: string }[] {
		const out: { depth: number; key: string; value: string }[] = [];
		if (!d) return out;
		const walk: { depth: number; key: string; value: unknown }[] = [];
		// iterative, keeping key order: push in reverse
		const pushMap = (m: Record<string, unknown>, depth: number) => {
			const entries = Object.entries(m);
			for (let i = entries.length - 1; i >= 0; i--)
				walk.push({ depth, key: entries[i][0], value: entries[i][1] });
		};
		pushMap(d, 0);
		while (walk.length > 0) {
			const { depth, key, value } = walk.pop()!;
			if (value !== null && typeof value === "object" && !Array.isArray(value)) {
				out.push({ depth, key, value: "" });
				pushMap(value as Record<string, unknown>, depth + 1);
			} else {
				out.push({
					depth,
					key,
					value: Array.isArray(value) ? value.map(String).join(", ") : String(value),
				});
			}
		}
		return out;
	}

	/** why a part has no rows */
	function existence(state: string, fetched: boolean): string {
		if (!fetched) return "Not fetched: only the header is stored.";
		if (state === "expired") return "The collector had already deleted it.";
		if (state === "no") return "This trace has none.";
		return "Nothing stored.";
	}

	function entryText(e: EntryRow): string {
		if (e.textKey !== null) {
			const t = detail?.texts[e.textKey];
			return `${e.prefix ?? ""}${t?.text ?? "(query text not stored)"}${e.suffix ?? ""}`;
		}
		return e.message ?? "";
	}

	let openEntries = $state(new Set<number>());
	function toggleEntry(i: number) {
		const next = new Set(openEntries);
		if (next.has(i)) next.delete(i);
		else next.add(i);
		openEntries = next;
	}

	// ── query stats sort, as Glowroot's sortable columns ─────────────────
	type QuerySort = "total" | "count" | "per" | "rows";
	let querySort = $state<QuerySort>("total");
	function queryMeasure(q: QueryRow, s: QuerySort): number {
		switch (s) {
			case "total":
				return q.totalNanos;
			case "count":
				return q.executionCount;
			case "per":
				return q.executionCount > 0 ? q.totalNanos / q.executionCount : 0;
			case "rows":
				return q.totalRows ?? -1;
		}
	}
	const queries = $derived(
		(detail?.queries ?? []).toSorted((a, b) => queryMeasure(b, querySort) - queryMeasure(a, querySort)),
	);
	let openQuery = $state<number | null>(null);
</script>

<svelte:window {onkeydown} />

<div class="backdrop" role="presentation" onclick={(e) => e.target === e.currentTarget && closeTrace()}>
	<div class="modal" role="dialog" aria-modal="true" aria-label="Trace {traceId}">
		<header>
			<div class="title">
				{#if h}
					<span class="kind">{h.transactionType}</span>
					<span class="headline" title={h.headline}>{h.headline}</span>
				{:else}
					<span class="kind">Trace</span>
					<span class="headline mono">{traceId}</span>
				{/if}
			</div>
			<button type="button" class="close" onclick={closeTrace} aria-label="Close">✕</button>
		</header>

		<div class="body">
			{#if loading && !detail}
				<p class="muted">Loading…</p>
			{:else if error}
				<p class="error">{error}</p>
			{/if}

			{#if needsFetch && !loading}
				<div class="fetch">
					<span>
						{h === null
							? "Only this trace's point is stored."
							: "Only this trace's header is stored: its entries, queries and profiles were not fetched."}
					</span>
					<button type="button" class="primary" onclick={fetchTrace} disabled={fetching || !ready()}>
						{fetching ? "Fetching…" : "Fetch trace"}
					</button>
					{#if !ready()}<span class="muted">Connect to the collector on the Ingest tab first.</span>{/if}
					{#if fetchError}<span class="error">{fetchError}</span>{/if}
				</div>
			{/if}

			{#if h === null && point && !loading}
				<dl class="facts">
					<dt>Captured</dt><dd>{formatTimestamp(timeFmt, point.captureTime)}</dd>
					<dt>Duration</dt><dd class="mono">{formatNanos(point.durationNanos)}</dd>
					<dt>Error</dt><dd>{point.error ? "yes" : "no"}</dd>
					<dt>Agent</dt><dd class="mono">{point.agentId}</dd>
					<dt>Trace id</dt><dd class="mono">{traceId}</dd>
				</dl>
			{/if}

			{#if h && detail}
				<dl class="facts">
					<dt>Transaction type</dt><dd>{h.transactionType}</dd>
					<dt>Transaction name</dt><dd class="mono wrap">{h.transactionName}</dd>
					<dt>Start</dt><dd>{formatTimestamp(timeFmt, h.startTime)}</dd>
					<dt>Duration</dt>
					<dd class="mono">
						{formatNanos(h.durationNanos)}{#if h.partial}<span class="tag warn">partial: still running when captured</span>{/if}{#if h.isAsync}<span class="tag">async</span>{/if}
					</dd>
					{#if h.user}<dt>User</dt><dd class="mono">{h.user}</dd>{/if}
					<dt>Agent</dt><dd class="mono">{h.agentDisplay ?? h.agentId}</dd>
					<dt>Trace id</dt><dd class="mono">{h.traceId}</dd>
					{#each detail.attributes as a, i (i)}
						<dt>{a.name}</dt><dd class="mono wrap">{a.value}</dd>
					{/each}
					{#each detailLines(h.detail) as line, i (i)}
						<dt style:padding-left="{line.depth * 12}px">{line.key}</dt>
						<dd class="mono wrap">{line.value}</dd>
					{/each}
					{#if h.errorMessage}
						<dt class="err">Error</dt><dd class="err wrap">{h.errorMessage}</dd>
					{/if}
				</dl>

				{#if h.errorException}
					{@render exception(h.errorException)}
				{/if}

				<div class="stats">
					{#each [["Main thread", h.mainThread], ["Auxiliary threads", h.auxThread]] as const as [label, s] (label)}
						{#if s.cpuNanos !== null || s.allocatedBytes !== null}
							<div class="statbox">
								<span class="statlabel">{label}</span>
								<span>CPU <b class="mono">{stat(s.cpuNanos, formatNanos)}</b></span>
								<span>blocked <b class="mono">{stat(s.blockedNanos, formatNanos)}</b></span>
								<span>waited <b class="mono">{stat(s.waitedNanos, formatNanos)}</b></span>
								<span>allocated <b class="mono">{stat(s.allocatedBytes, formatBytes)}</b></span>
							</div>
						{/if}
					{/each}
				</div>

				<details class="section" open>
					<summary>Breakdown</summary>
					{#each timerKinds as kind (kind)}
						<table class="timers">
							<thead>
								<tr><th>{kindLabel[kind] ?? kind}</th><th class="num">total (ms)</th><th class="num">count</th></tr>
							</thead>
							<tbody>
								{#each detail.timers.filter((t) => t.kind === kind) as t (t.idx)}
									<tr>
										<td style:padding-left="{8 + t.depth * 16}px">{t.name}{#if t.extended}<span class="tag">extended</span>{/if}</td>
										<td class="num mono">{(t.totalNanos / 1e6).toLocaleString(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}</td>
										<td class="num mono">{num.format(t.count)}</td>
									</tr>
								{/each}
							</tbody>
						</table>
					{:else}
						<p class="muted">No timers stored.</p>
					{/each}
				</details>

				<details class="section">
					<summary>
						Trace entries <span class="count">{num.format(detail.entries.length)}</span>
						{#if h.entryLimitExceeded}<span class="tag warn">Glowroot's entry limit was hit</span>{/if}
					</summary>
					{#if detail.entries.length === 0}
						<p class="muted">{existence(h.entriesExistence, h.detailsFetched)}</p>
					{:else}
						<div class="entries">
							{#each detail.entries as e (e.idx)}
								{@const text = entryText(e)}
								<div class="entry" class:has-error={e.errorMessage !== null}>
									<span class="offset mono">+{(e.startOffsetNanos / 1e6).toFixed(1)}</span>
									<span class="dur mono">{(e.durationNanos / 1e6).toFixed(1)}</span>
									<div class="etext" style:padding-left="{e.depth * 16}px">
										<button type="button" class="linkish" class:clamped={!openEntries.has(e.idx)} onclick={() => toggleEntry(e.idx)}>
											{text}
										</button>
										{#if e.errorMessage}<div class="err">{e.errorMessage}</div>{/if}
										{#if openEntries.has(e.idx)}
											{#if e.textKey && detail.texts[e.textKey]?.truncated}
												<div class="muted">Glowroot only kept the beginning and end of this query.</div>
											{/if}
											{#each detailLines(e.detail) as line, i (i)}
												<div class="muted" style:padding-left="{line.depth * 12}px">{line.key}: {line.value}</div>
											{/each}
											{#if e.errorException}{@render exception(e.errorException)}{/if}
											{#if e.locationStack}
												<pre class="stack">{e.locationStack.join("\n")}</pre>
											{/if}
										{/if}
									</div>
								</div>
							{/each}
						</div>
						<p class="legend muted">offset and duration in ms; click an entry for its full text and detail</p>
					{/if}
				</details>

				<details class="section">
					<summary>
						Query stats <span class="count">{num.format(detail.queries.length)}</span>
						{#if h.queryLimitExceeded}<span class="tag warn">Glowroot's query limit was hit</span>{/if}
					</summary>
					{#if queries.length === 0}
						<p class="muted">{existence(h.queriesExistence, h.detailsFetched)}</p>
					{:else}
						<table class="queries">
							<thead>
								<tr>
									{@render sortTh("total", "Total time (ms)")}
									{@render sortTh("count", "Execution count")}
									{@render sortTh("per", "Time per execution (ms)")}
									{@render sortTh("rows", "Rows per execution")}
									<th>Query</th>
								</tr>
							</thead>
							<tbody>
								{#each queries as q, i (i)}
									{@const text = q.textKey ? detail.texts[q.textKey] : undefined}
									<tr>
										<td class="num mono">{(q.totalNanos / 1e6).toFixed(1)}</td>
										<td class="num mono">{num.format(q.executionCount)}</td>
										<td class="num mono">{q.executionCount > 0 ? (q.totalNanos / q.executionCount / 1e6).toFixed(1) : "—"}</td>
										<td class="num mono">{q.totalRows === null || q.executionCount === 0 ? "—" : (q.totalRows / q.executionCount).toFixed(1)}</td>
										<td class="qtext">
											<button type="button" class="linkish mono" class:clamped={openQuery !== i} onclick={() => (openQuery = openQuery === i ? null : i)}>
												<span class="qtype">{q.queryType}</span> {text?.text ?? "(text not stored)"}
											</button>
										</td>
									</tr>
								{/each}
							</tbody>
						</table>
					{/if}
				</details>

				{#each [["main", "Main thread profile", h.mainProfileSamples, h.mainProfileLimitExceeded], ["aux", "Auxiliary thread profile", h.auxProfileSamples, h.auxProfileLimitExceeded]] as const as [kind, label, samples, capped] (kind)}
					<details class="section" ontoggle={(e) => e.currentTarget.open && void loadProfile(kind)}>
						<summary>
							{label} <span class="count">{num.format(samples)} samples</span>
							{#if capped}<span class="tag warn">Glowroot's sample limit was hit</span>{/if}
						</summary>
						{#if profiles[kind]?.loading}
							<p class="muted">Reading the profile…</p>
						{:else if profiles[kind]?.error}
							<p class="error">{profiles[kind]?.error}</p>
						{:else if profiles[kind]?.tree}
							<ProfileTree rows={profiles[kind].tree.rows} sampleCount={profiles[kind].tree.sampleCount} />
						{:else if profiles[kind]}
							<p class="muted">{samples === 0 ? "No samples were taken." : existence(h.profileExistence, h.detailsFetched)}</p>
						{/if}
					</details>
				{/each}
			{/if}
		</div>
	</div>
</div>

{#snippet sortTh(key: QuerySort, label: string)}
	<th class="num">
		<button type="button" class="sorter" class:on={querySort === key} onclick={() => (querySort = key)}>
			{label}{querySort === key ? " ▾" : ""}
		</button>
	</th>
{/snippet}

{#snippet exception(ex: GlowrootException)}
	<div class="exception">
		{#each chain(ex) as c, i (i)}
			<div class="exhead">{i > 0 ? "Caused by: " : ""}{c.className ?? ""}{c.message ? `: ${c.message}` : ""}</div>
			{#if c.stackTraceElements?.length}
				<pre class="stack">{c.stackTraceElements.map((f) => `at ${f}`).join("\n")}{c.framesInCommonWithEnclosing ? `\n... ${c.framesInCommonWithEnclosing} more` : ""}</pre>
			{/if}
		{/each}
	</div>
{/snippet}

<style>
	.backdrop {
		position: fixed;
		inset: 0;
		z-index: 50;
		display: grid;
		place-items: center;
		background: rgb(0 0 0 / 0.45);
		backdrop-filter: blur(2px);
	}
	.modal {
		display: flex;
		flex-direction: column;
		width: min(1200px, 94vw);
		height: 90vh;
		background: var(--bg);
		border-radius: calc(var(--radius) * 1.5);
		box-shadow: var(--shadow);
		overflow: hidden;
	}
	header {
		display: flex;
		align-items: center;
		gap: 12px;
		padding: 14px 18px;
		border-bottom: 1px solid var(--hairline);
	}
	.title {
		display: flex;
		align-items: baseline;
		gap: 10px;
		flex: 1;
		min-width: 0;
	}
	.kind {
		flex: none;
		font-size: 11px;
		text-transform: uppercase;
		letter-spacing: 0.06em;
		color: var(--accent);
	}
	.headline {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-size: 14px;
		color: var(--fg-strong);
	}
	.close {
		padding: 4px 10px;
		background: none;
		font-size: 14px;
		color: var(--fg-muted);
	}
	.close:hover {
		color: var(--fg-strong);
		background: var(--bg-hover);
	}
	.body {
		flex: 1;
		overflow-y: auto;
		padding: 16px 18px 28px;
		font-size: 13px;
	}
	.mono {
		font-family: var(--font-mono);
	}
	.wrap {
		word-break: break-word;
	}
	.muted {
		color: var(--fg-muted);
		font-size: 12px;
	}
	.error,
	.err {
		color: var(--red);
	}
	.fetch {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 10px;
		margin-bottom: 14px;
		padding: 10px 12px;
		background: color-mix(in srgb, var(--accent) 10%, var(--bg-soft));
		border-radius: var(--radius);
	}
	.primary {
		padding: 6px 16px;
		background: var(--accent);
		color: var(--bg);
		font-weight: 700;
		font-size: 12px;
	}
	.primary:disabled {
		opacity: 0.45;
		cursor: default;
	}
	.facts {
		display: grid;
		grid-template-columns: max-content minmax(0, 1fr);
		gap: 5px 18px;
		margin: 0 0 14px;
	}
	dt {
		color: var(--fg-muted);
		font-size: 12px;
	}
	dd {
		margin: 0;
	}
	.tag {
		margin-left: 8px;
		padding: 1px 7px;
		border-radius: 99px;
		font-size: 10px;
		font-family: var(--font-ui);
		background: var(--bg-hard);
		color: var(--fg-muted);
		vertical-align: middle;
	}
	.tag.warn {
		background: color-mix(in srgb, var(--alert) 20%, transparent);
		color: var(--alert);
	}
	.stats {
		display: flex;
		flex-wrap: wrap;
		gap: 10px;
		margin-bottom: 16px;
	}
	.statbox {
		display: flex;
		flex-wrap: wrap;
		gap: 4px 16px;
		align-items: baseline;
		padding: 8px 12px;
		background: var(--bg-soft);
		border-radius: var(--radius);
		font-size: 12px;
		color: var(--fg-muted);
	}
	.statlabel {
		font-size: 10px;
		text-transform: uppercase;
		letter-spacing: 0.06em;
	}
	.statbox b {
		font-weight: 600;
		color: var(--fg-strong);
	}
	.section {
		margin-top: 10px;
		border-top: 1px solid var(--hairline);
		padding-top: 10px;
	}
	.section summary {
		cursor: pointer;
		font-size: 12px;
		text-transform: uppercase;
		letter-spacing: 0.05em;
		color: var(--fg-muted);
		margin-bottom: 8px;
		user-select: none;
	}
	.section summary:hover {
		color: var(--fg-strong);
	}
	.count {
		margin-left: 6px;
		text-transform: none;
		letter-spacing: 0;
		font-family: var(--font-mono);
		opacity: 0.8;
	}
	table {
		width: 100%;
		border-collapse: collapse;
		margin-bottom: 10px;
		font-size: 12px;
	}
	th {
		text-align: left;
		font-weight: 600;
		font-size: 11px;
		color: var(--fg-muted);
		padding: 4px 8px;
		border-bottom: 1px solid var(--hairline);
	}
	td {
		padding: 3px 8px;
		vertical-align: top;
	}
	tbody tr:hover {
		background: var(--bg-hover);
	}
	.num {
		text-align: right;
		white-space: nowrap;
	}
	.sorter {
		padding: 0;
		background: none;
		font-size: 11px;
		font-weight: 600;
		color: var(--fg-muted);
	}
	.sorter.on {
		color: var(--accent);
	}
	.qtext {
		width: 100%;
	}
	.qtype {
		margin-right: 6px;
		font-size: 10px;
		color: var(--accent);
	}
	.linkish {
		display: block;
		width: 100%;
		padding: 0;
		background: none;
		border: none;
		text-align: left;
		font-size: 12px;
		color: var(--fg);
		white-space: pre-wrap;
		word-break: break-word;
		cursor: pointer;
	}
	.linkish.clamped {
		display: -webkit-box;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		-webkit-box-orient: vertical;
		overflow: hidden;
	}
	.entries {
		display: flex;
		flex-direction: column;
		font-size: 12px;
	}
	.entry {
		display: grid;
		grid-template-columns: 70px 60px minmax(0, 1fr);
		gap: 10px;
		padding: 3px 4px;
		border-radius: 4px;
	}
	.entry:hover {
		background: var(--bg-hover);
	}
	.entry.has-error .linkish {
		color: var(--red);
	}
	.offset,
	.dur {
		text-align: right;
		color: var(--fg-muted);
		font-size: 11px;
	}
	.legend {
		margin: 6px 0 0;
	}
	.exception {
		margin: 0 0 14px;
		padding: 8px 12px;
		background: color-mix(in srgb, var(--red) 8%, var(--bg-soft));
		border-radius: var(--radius);
		font-size: 12px;
	}
	.exhead {
		color: var(--red);
		font-family: var(--font-mono);
		word-break: break-word;
	}
	.stack {
		margin: 4px 0 8px;
		padding: 6px 10px;
		max-height: 260px;
		overflow: auto;
		background: var(--bg-hard);
		border-radius: 4px;
		font-family: var(--font-mono);
		font-size: 11px;
		color: var(--fg);
	}
</style>
