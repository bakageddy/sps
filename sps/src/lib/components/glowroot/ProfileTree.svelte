<script lang="ts">
	/**
	 * A thread profile as Glowroot shows it: one line per frame, indented
	 * under its caller, with the share of samples that passed through it.
	 * Rows arrive flattened in pre-order (depth only), so a subtree is the
	 * run of rows after a node that are deeper than it: collapsing and
	 * filtering are single passes over that list, never recursion, since a
	 * profile can be hundreds of frames deep.
	 *
	 * The filter keeps frames whose text matches, with their callers (for
	 * the path) and everything they called.
	 */
	import type { ProfileRow } from "$lib/api/glowroot";
	import { virtualWindow } from "$lib/virtual";

	interface Props {
		rows: ProfileRow[];
		sampleCount: number;
	}

	let { rows, sampleCount }: Props = $props();

	const ROW = 22;
	const INDENT = 14;
	const num = new Intl.NumberFormat();

	let query = $state("");
	/** indices of collapsed rows */
	let collapsed = $state(new Set<number>());
	// indices belong to one tree: a new tree starts expanded
	$effect.pre(() => {
		void rows;
		collapsed = new Set();
	});

	/** index of the last row of each row's subtree */
	const subtreeEnd = $derived.by(() => {
		const end = new Int32Array(rows.length);
		const stack: number[] = [];
		for (let i = 0; i < rows.length; i++) {
			while (stack.length > 0 && rows[stack[stack.length - 1]].depth >= rows[i].depth) {
				end[stack.pop()!] = i - 1;
			}
			stack.push(i);
		}
		while (stack.length > 0) end[stack.pop()!] = rows.length - 1;
		return end;
	});

	/** which rows the filter keeps: matches, their ancestors and descendants */
	const kept = $derived.by((): Uint8Array | null => {
		const q = query.trim().toLowerCase();
		if (q === "") return null;
		const keep = new Uint8Array(rows.length);
		const path: number[] = [];
		for (let i = 0; i < rows.length; i++) {
			const d = rows[i].depth;
			path.length = Math.min(path.length, d);
			path.push(i);
			if (keep[i] === 0 && rows[i].frame.toLowerCase().includes(q)) {
				for (const a of path) keep[a] = 1;
				for (let j = i; j <= subtreeEnd[i]; j++) keep[j] = 1;
			}
		}
		return keep;
	});

	/** the rows on screen after collapsing and filtering */
	const visible = $derived.by(() => {
		const out: number[] = [];
		const keep = kept;
		let i = 0;
		while (i < rows.length) {
			if (keep && keep[i] === 0) {
				i += 1;
				continue;
			}
			out.push(i);
			i = collapsed.has(i) ? subtreeEnd[i] + 1 : i + 1;
		}
		return out;
	});

	function toggle(i: number) {
		const next = new Set(collapsed);
		if (next.has(i)) next.delete(i);
		else next.add(i);
		collapsed = next;
	}

	/** collapse everything below `depth`, or expand all */
	function collapseBelow(depth: number | null) {
		const next = new Set<number>();
		if (depth !== null) {
			for (let i = 0; i < rows.length; i++) {
				if (rows[i].depth === depth && subtreeEnd[i] > i) next.add(i);
			}
		}
		collapsed = next;
	}

	let scrollTop = $state(0);
	let viewport = $state(0);
	const win = $derived(virtualWindow(scrollTop, viewport, ROW, visible.length));

	function pct(samples: number): string {
		return sampleCount > 0 ? ((samples / sampleCount) * 100).toFixed(1) : "0.0";
	}
</script>

<div class="profile">
	<div class="bar">
		<input type="text" placeholder="filter frames, e.g. java.sql or a class name" bind:value={query} spellcheck="false" aria-label="Filter frames" />
		<button type="button" onclick={() => collapseBelow(null)}>Expand all</button>
		<button type="button" onclick={() => collapseBelow(2)}>Collapse to depth 3</button>
		<span class="meta">{num.format(sampleCount)} samples · {num.format(rows.length)} frames</span>
	</div>
	<div class="rows" bind:clientHeight={viewport} onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)}>
		<div style:height="{win.padTop}px"></div>
		{#each visible.slice(win.start, win.end) as i (i)}
			{@const r = rows[i]}
			{@const parent = subtreeEnd[i] > i}
			<div class="row" style:padding-left="{8 + r.depth * INDENT}px">
				<button
					type="button"
					class="twist"
					class:hidden={!parent}
					onclick={() => toggle(i)}
					aria-label={collapsed.has(i) ? "Expand" : "Collapse"}
				>{collapsed.has(i) ? "▸" : "▾"}</button>
				<span class="pct mono">{pct(r.samples)}%</span>
				<span class="frame mono" title={r.frame}>{r.frame}</span>
				{#if r.leafState}<span class="state">{r.leafState}</span>{/if}
				{#if r.ellipsed}<span class="state">+{num.format(r.ellipsed)} cut</span>{/if}
			</div>
		{/each}
		<div style:height="{win.padBottom}px"></div>
		{#if visible.length === 0}
			<p class="empty">{rows.length === 0 ? "No samples." : "No frame matches the filter."}</p>
		{/if}
	</div>
</div>

<style>
	.profile {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}
	.bar {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	input {
		flex: 1;
		min-width: 220px;
		padding: 5px 10px;
		background: var(--bg-hard);
		border: none;
		border-radius: var(--radius);
		font-size: 12px;
		font-family: var(--font-mono);
	}
	.bar button {
		padding: 4px 10px;
		font-size: 11px;
		background: var(--bg-hard);
	}
	.bar button:hover {
		background: var(--bg-hover);
	}
	.meta {
		font-size: 11px;
		color: var(--fg-muted);
	}
	.rows {
		height: min(60vh, 520px);
		overflow: auto;
		background: var(--bg-hard);
		border-radius: var(--radius);
	}
	.row {
		display: flex;
		align-items: center;
		gap: 8px;
		height: 22px;
		box-sizing: border-box;
		overflow: hidden;
		white-space: nowrap;
		font-size: 12px;
	}
	.row:hover {
		background: var(--bg-hover);
	}
	.twist {
		flex: none;
		width: 14px;
		padding: 0;
		background: none;
		border: none;
		color: var(--accent);
		font-size: 10px;
		cursor: pointer;
	}
	.twist.hidden {
		visibility: hidden;
	}
	.mono {
		font-family: var(--font-mono);
	}
	.pct {
		flex: none;
		width: 48px;
		text-align: right;
		color: var(--fg-muted);
		font-size: 11px;
	}
	.frame {
		color: var(--fg);
	}
	.state {
		flex: none;
		font-size: 10px;
		padding: 0 6px;
		border-radius: 99px;
		background: color-mix(in srgb, var(--accent) 16%, transparent);
		color: var(--fg-muted);
	}
	.empty {
		margin: 0;
		padding: 12px;
		font-size: 12px;
		color: var(--fg-muted);
	}
</style>
