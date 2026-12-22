/**
 * State of the Glowroot Traces tab: what is selected (agent, transaction
 * type, transaction name, zoom, filters) and what was read for it.
 *
 * Laid out like Glowroot's own Transactions page, slow-traces tab: the
 * transaction list on the left aggregates the traces stored in the
 * database, so every name gets its own row; nothing goes into a "limit
 * exceeded" bucket. Its numbers describe CAPTURED traces only (slow or
 * errored), never all requests, and the UI says so.
 *
 * Zooming the chart narrows the whole page (list and chart), as in
 * Glowroot; the zoom is a stack so "back" undoes one step.
 */
import { db } from "$lib/database.svelte";
import { persisted } from "$lib/persisted.svelte";
import { history } from "$lib/glowroot.svelte";
import {
	glowrootFacets,
	glowrootScatter,
	glowrootTransactions,
	type Comparator,
	type Facet,
	type ScatterFilter,
	type ScatterPoint,
	type TraceScope,
	type Transactions,
} from "$lib/api/glowroot";

export type GlowrootTab = "ingest" | "traces";
export type NameSort = "total" | "average" | "count" | "max";

/** the top-right window, back from the newest stored trace of the agent and
 *  type (not from now: the database is usually a snapshot of the past) */
export const RANGES = [
	{ id: "all", label: "Everything stored", ms: null },
	{ id: "30m", label: "Last 30 minutes", ms: 30 * 60_000 },
	{ id: "1h", label: "Last 60 minutes", ms: 3_600_000 },
	{ id: "2h", label: "Last 2 hours", ms: 2 * 3_600_000 },
	{ id: "4h", label: "Last 4 hours", ms: 4 * 3_600_000 },
	{ id: "8h", label: "Last 8 hours", ms: 8 * 3_600_000 },
	{ id: "24h", label: "Last 24 hours", ms: 24 * 3_600_000 },
	{ id: "2d", label: "Last 2 days", ms: 2 * 86_400_000 },
	{ id: "7d", label: "Last 7 days", ms: 7 * 86_400_000 },
	{ id: "30d", label: "Last 30 days", ms: 30 * 86_400_000 },
] as const;
export type RangeId = (typeof RANGES)[number]["id"];

/** the form under the chart, applied by Refresh as in Glowroot */
export interface Criteria {
	durationCmp: "gt" | "lt";
	/** milliseconds as typed; "" = unset */
	millis: string;
	headlineCmp: Comparator;
	headline: string;
	userCmp: Comparator;
	user: string;
	/** "" = no limit */
	limit: string;
}

export function blankCriteria(): Criteria {
	return {
		durationCmp: "gt",
		millis: "",
		headlineCmp: "begins",
		headline: "",
		userCmp: "begins",
		user: "",
		limit: "500",
	};
}

/** the left list's selection: every name, one name, or the unnamed points */
export type Selection = { kind: "all" } | { kind: "name"; name: string } | { kind: "unnamed" };

export interface Zoom {
	from: number;
	to: number;
	/** duration band of the drag box, nanoseconds */
	minNanos: number;
	maxNanos: number;
}

export const prefs = {
	tab: persisted<GlowrootTab>("glowroot-tab", "ingest"),
	/** "" = every agent */
	agentId: persisted("glowroot-traces-agent", ""),
	transactionType: persisted("glowroot-traces-type", "Web"),
	sort: persisted<NameSort>("glowroot-traces-sort", "total"),
	slow: persisted("glowroot-traces-slow", true),
	error: persisted("glowroot-traces-error", true),
	range: persisted<RangeId>("glowroot-traces-range", "all"),
};

export const view = $state<{
	facets: Facet[];
	selection: Selection;
	/** what the last Refresh applied */
	criteria: Criteria;
	/** the result limit cut the chart: more traces match than are drawn */
	capped: boolean;
	/** zoom steps, newest last; empty = everything stored */
	zooms: Zoom[];
	transactions: Transactions | null;
	points: ScatterPoint[];
	loading: boolean;
	error: string | null;
	/** the trace whose modal is open */
	open: { agentId: string; traceId: string } | null;
	/** bumped after a trace is fetched, so the list and chart re-read */
	version: number;
}>({
	facets: [],
	selection: { kind: "all" },
	criteria: blankCriteria(),
	capped: false,
	zooms: [],
	transactions: null,
	points: [],
	loading: false,
	error: null,
	open: null,
	version: 0,
});

/** transaction types the database holds for the chosen agent */
export function typesForAgent(): string[] {
	const agent = prefs.agentId.value;
	const types = view.facets
		.filter((f) => agent === "" || f.agentId === agent)
		.map((f) => f.transactionType);
	return [...new Set(types)].toSorted();
}

export function agents(): { id: string; label: string }[] {
	const seen = new Map<string, string>();
	for (const f of view.facets) {
		if (!seen.has(f.agentId)) seen.set(f.agentId, f.agentDisplay ?? f.agentId);
	}
	return [...seen].map(([id, label]) => ({ id, label }));
}

export function currentZoom(): Zoom | null {
	return view.zooms.at(-1) ?? null;
}

/** newest capture time stored for the chosen agent and type */
function newest(): number | null {
	const agent = prefs.agentId.value;
	let last: number | null = null;
	for (const f of view.facets) {
		if (f.transactionType !== prefs.transactionType.value) continue;
		if (agent !== "" && f.agentId !== agent) continue;
		last = Math.max(last ?? 0, f.last);
	}
	return last;
}

/** the top-right range's [from, to], before any zoom; null = everything */
export function rangeWindow(): [number, number] | null {
	const span = RANGES.find((r) => r.id === prefs.range.value)?.ms ?? null;
	const last = newest();
	if (span === null || last === null) return null;
	return [last - span, last];
}

export function scope(): TraceScope {
	const z = currentZoom();
	const w = rangeWindow();
	return {
		agentId: prefs.agentId.value === "" ? null : prefs.agentId.value,
		transactionType: prefs.transactionType.value,
		from: z ? Math.floor(z.from) : w ? w[0] : 0,
		to: z ? Math.ceil(z.to) : w ? w[1] : Number.MAX_SAFE_INTEGER,
	};
}

function millis(text: string): number | null {
	const n = Number(text.trim());
	return text.trim() === "" || !Number.isFinite(n) || n < 0 ? null : n;
}

/** the result limit as typed, or null for none */
export function limitOf(c: Criteria): number | null {
	const n = millis(c.limit);
	return n === null || n < 1 ? null : Math.floor(n);
}

function filter(): ScatterFilter {
	const z = currentZoom();
	const s = view.selection;
	const c = view.criteria;
	const bound = millis(c.millis);
	const ms = bound === null ? null : Math.round(bound * 1e6);
	let minNanos = z ? Math.max(0, Math.floor(z.minNanos)) : null;
	let maxNanos = z ? Math.ceil(z.maxNanos) : null;
	if (ms !== null && c.durationCmp === "gt") minNanos = Math.max(minNanos ?? 0, ms);
	if (ms !== null && c.durationCmp === "lt") maxNanos = Math.min(maxNanos ?? Number.MAX_SAFE_INTEGER, ms);
	const text = (t: string, comparator: Comparator) => (t.trim() === "" ? null : { text: t.trim(), comparator });
	const limit = limitOf(c);
	return {
		name: s.kind === "name" ? s.name : null,
		unnamed: s.kind === "unnamed",
		minNanos,
		maxNanos,
		slow: prefs.slow.value,
		error: prefs.error.value,
		headline: text(c.headline, c.headlineCmp),
		user: text(c.user, c.userCmp),
		// one over, to tell "exactly the limit" from "cut at the limit"
		limit: limit === null ? null : limit + 1,
	};
}

/** Everything the reads depend on, so a page effect can track it. Plain
 *  values: the page keys a $derived on its JSON, so a facets refresh that
 *  leaves the range window where it was does not re-read. */
export function dependencies(): unknown[] {
	return [
		rangeWindow(),
		db.epoch,
		history.version,
		view.version,
		prefs.agentId.value,
		prefs.transactionType.value,
		prefs.slow.value,
		prefs.error.value,
		prefs.range.value,
		view.criteria,
		view.selection,
		view.zooms.length,
	];
}

let facetSeq = 0;

export async function loadFacets(): Promise<void> {
	const mine = ++facetSeq;
	try {
		const facets = await glowrootFacets();
		if (mine !== facetSeq) return;
		view.facets = facets;
		// keep the choices if they still exist, otherwise the busiest
		if (prefs.agentId.value !== "" && !facets.some((f) => f.agentId === prefs.agentId.value))
			prefs.agentId.value = "";
		const types = typesForAgent();
		if (types.length > 0 && !types.includes(prefs.transactionType.value)) {
			const busiest = facets
				.filter((f) => types.includes(f.transactionType))
				.toSorted((a, b) => b.count - a.count)[0];
			prefs.transactionType.value = busiest?.transactionType ?? types[0];
		}
	} catch (e) {
		if (mine === facetSeq) view.error = String(e);
	}
}

let readSeq = 0;

/** Read the list and the chart for the current selection. */
export async function load(): Promise<void> {
	const mine = ++readSeq;
	view.loading = true;
	view.error = null;
	try {
		const sc = scope();
		const [transactions, points] = await Promise.all([
			glowrootTransactions(sc),
			glowrootScatter(sc, filter()),
		]);
		if (mine !== readSeq) return;
		view.transactions = transactions;
		const limit = limitOf(view.criteria);
		view.capped = limit !== null && points.length > limit;
		if (view.capped) {
			// the read kept the slowest limit + 1: drop the fastest of them
			let fastest = 0;
			for (let i = 1; i < points.length; i++) {
				if (points[i].durationNanos < points[fastest].durationNanos) fastest = i;
			}
			points.splice(fastest, 1);
		}
		view.points = points;
		// a name that left the zoomed window is no longer a valid selection
		const s = view.selection;
		if (s.kind === "name" && !transactions.names.some((n) => n.name === s.name)) {
			view.selection = { kind: "all" };
		}
	} catch (e) {
		if (mine === readSeq) view.error = String(e);
	} finally {
		if (mine === readSeq) view.loading = false;
	}
}

export function select(selection: Selection): void {
	view.selection = selection;
}

export function zoomTo(zoom: Zoom): void {
	view.zooms = [...view.zooms, zoom];
}

export function zoomBack(): void {
	view.zooms = view.zooms.slice(0, -1);
}

export function zoomReset(): void {
	view.zooms = [];
}

/** a new agent or type starts from everything */
export function resetSelection(): void {
	view.selection = { kind: "all" };
	view.zooms = [];
}

/** a new range drops the zoom, as picking a range in Glowroot does */
export function setRange(id: RangeId): void {
	prefs.range.value = id;
	view.zooms = [];
}

/** Refresh: apply the form and re-read even when nothing changed */
export function applyCriteria(c: Criteria): void {
	view.criteria = { ...c };
	view.version += 1;
}

export function openTrace(agentId: string, traceId: string): void {
	view.open = { agentId, traceId };
}

export function closeTrace(): void {
	view.open = null;
}
