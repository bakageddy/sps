<script lang="ts">
	/**
	 * The slow-traces chart, as in Glowroot: one dot per trace, capture time
	 * across, duration up; errors red. Drag a box to zoom into that time and
	 * duration (the whole page follows), double-click to step back, click a
	 * dot to open the trace.
	 *
	 * Dots go on a canvas: a long window holds tens of thousands of points,
	 * too many for SVG nodes. D3 only does the scales and ticks; axes and the
	 * drag box stay in SVG so they pick up the theme like every other chart.
	 * A hollow dot is a trace with only its point stored.
	 */
	import { scaleLinear, scaleUtc } from "d3-scale";
	import { extent, max } from "d3-array";
	import type { ScatterPoint } from "$lib/api/glowroot";
	import { formatTimestamp } from "$lib/format";
	import { theme, effectiveMode } from "$lib/theme.svelte";
	import { formatNanos } from "$lib/components/glowroot/units";
	import type { Zoom } from "$lib/glowroot-traces.svelte";

	interface Props {
		points: ScatterPoint[];
		zoom: Zoom | null;
		/** the picked range's [from, to] when not zoomed; null = fit the dots */
		domain?: [number, number] | null;
		onzoom: (zoom: Zoom) => void;
		onback: () => void;
		onopen: (point: ScatterPoint) => void;
	}

	let { points, zoom, domain = null, onzoom, onback, onopen }: Props = $props();

	const margin = { top: 8, right: 8, bottom: 30, left: 76 };
	const msTick = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });
	const R = 3;
	const HIT = 7;
	const DRAG = 6;

	let width = $state(0);
	let height = $state(0);
	let canvas = $state<HTMLCanvasElement>();

	const innerW = $derived(Math.max(0, width - margin.left - margin.right));
	const innerH = $derived(Math.max(0, height - margin.top - margin.bottom));

	const xDomain = $derived.by((): [number, number] => {
		if (zoom) return [zoom.from, zoom.to];
		if (domain) return domain;
		const [lo, hi] = extent(points, (p) => p.captureTime);
		if (lo === undefined || hi === undefined) return [Date.now() - 3_600_000, Date.now()];
		const pad = Math.max(60_000, (hi - lo) * 0.02);
		return [lo - pad, hi + pad];
	});
	const yDomain = $derived.by((): [number, number] => {
		if (zoom) return [zoom.minNanos, zoom.maxNanos];
		return [0, (max(points, (p) => p.durationNanos) ?? 1e9) * 1.08 || 1e9];
	});

	const x = $derived(scaleUtc().domain(xDomain).range([0, innerW]));
	const y = $derived(scaleLinear().domain(yDomain).range([innerH, 0]).nice());

	const spanMs = $derived(xDomain[1] - xDomain[0]);
	const tickFmt = $derived(
		spanMs > 14 * 86_400_000
			? new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" })
			: spanMs > 20 * 3_600_000
				? new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: false })
				: new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hour12: false }),
	);
	const tipFmt = new Intl.DateTimeFormat(undefined, {
		year: "numeric",
		month: "short",
		day: "numeric",
		hour: "2-digit",
		minute: "2-digit",
		second: "2-digit",
		hour12: false,
	});

	const xTicks = $derived(x.ticks(Math.max(2, Math.floor(innerW / 110))));
	const yTicks = $derived(y.ticks(Math.max(2, Math.floor(innerH / 40))));

	function cssVar(el: Element, name: string): string {
		return getComputedStyle(el).getPropertyValue(name).trim();
	}

	// ── drawing ──────────────────────────────────────────────────────────
	$effect(() => {
		// redraw on data, size, scales and theme
		void [points, x, y, innerW, innerH, theme.mode, theme.colorscheme, effectiveMode()];
		const c = canvas;
		if (!c || innerW === 0 || innerH === 0) return;
		const frame = requestAnimationFrame(() => draw(c));
		return () => cancelAnimationFrame(frame);
	});

	function draw(c: HTMLCanvasElement) {
		const dpr = window.devicePixelRatio || 1;
		c.width = Math.round(innerW * dpr);
		c.height = Math.round(innerH * dpr);
		const ctx = c.getContext("2d");
		if (!ctx) return;
		ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
		ctx.clearRect(0, 0, innerW, innerH);
		const slow = cssVar(c, "--blue") || "#458588";
		const err = cssVar(c, "--red") || "#cc241d";
		ctx.lineWidth = 1.2;
		// slow first, errors on top, like Glowroot
		for (const pass of [false, true]) {
			const color = pass ? err : slow;
			ctx.fillStyle = color;
			ctx.strokeStyle = color;
			ctx.globalAlpha = 0.75;
			for (const p of points) {
				if (p.error !== pass) continue;
				const px = x(p.captureTime);
				const py = y(p.durationNanos);
				if (px < -R || px > innerW + R || py < -R || py > innerH + R) continue;
				ctx.beginPath();
				ctx.arc(px, py, R, 0, Math.PI * 2);
				if (p.stored === "point") ctx.stroke();
				else ctx.fill();
			}
		}
		ctx.globalAlpha = 1;
	}

	// ── hover, click, drag-zoom ──────────────────────────────────────────
	let hover = $state<ScatterPoint | null>(null);
	let drag = $state<{ x0: number; y0: number; x1: number; y1: number } | null>(null);

	const dragging = $derived(
		drag !== null && (Math.abs(drag.x1 - drag.x0) > DRAG || Math.abs(drag.y1 - drag.y0) > DRAG),
	);

	function local(e: PointerEvent | MouseEvent): [number, number] {
		const rect = (e.currentTarget as Element).getBoundingClientRect();
		return [
			Math.min(innerW, Math.max(0, e.clientX - rect.left)),
			Math.min(innerH, Math.max(0, e.clientY - rect.top)),
		];
	}

	function nearest(px: number, py: number): ScatterPoint | null {
		let best: ScatterPoint | null = null;
		let bestD = HIT * HIT;
		for (const p of points) {
			const dx = x(p.captureTime) - px;
			const dy = y(p.durationNanos) - py;
			const d = dx * dx + dy * dy;
			if (d <= bestD) {
				bestD = d;
				best = p;
			}
		}
		return best;
	}

	function onpointerdown(e: PointerEvent) {
		if (e.button !== 0) return;
		const [px, py] = local(e);
		drag = { x0: px, y0: py, x1: px, y1: py };
		(e.currentTarget as Element).setPointerCapture(e.pointerId);
	}

	function onpointermove(e: PointerEvent) {
		const [px, py] = local(e);
		if (drag) {
			drag = { ...drag, x1: px, y1: py };
			hover = null;
		} else {
			hover = nearest(px, py);
		}
	}

	function onpointerup(e: PointerEvent) {
		const d = drag;
		drag = null;
		if (!d) return;
		if (Math.abs(d.x1 - d.x0) > DRAG || Math.abs(d.y1 - d.y0) > DRAG) {
			const [xa, xb] = [Math.min(d.x0, d.x1), Math.max(d.x0, d.x1)];
			const [ya, yb] = [Math.min(d.y0, d.y1), Math.max(d.y0, d.y1)];
			// a flat drag keeps the duration band, a thin one the time range
			const keepY = Math.abs(d.y1 - d.y0) <= DRAG;
			const keepX = Math.abs(d.x1 - d.x0) <= DRAG;
			onzoom({
				from: keepX ? xDomain[0] : x.invert(xa).getTime(),
				to: keepX ? xDomain[1] : x.invert(xb).getTime(),
				minNanos: keepY ? y.domain()[0] : Math.max(0, y.invert(yb)),
				maxNanos: keepY ? y.domain()[1] : y.invert(ya),
			});
			return;
		}
		const [px, py] = local(e);
		const hit = nearest(px, py);
		if (hit) onopen(hit);
	}

	const box = $derived.by(() => {
		if (!drag || !dragging) return null;
		return {
			x: Math.min(drag.x0, drag.x1),
			y: Math.min(drag.y0, drag.y1),
			w: Math.abs(drag.x1 - drag.x0),
			h: Math.abs(drag.y1 - drag.y0),
		};
	});
</script>

<div class="chart" bind:clientWidth={width} bind:clientHeight={height}>
	<svg {width} {height} aria-hidden="true">
		<g transform="translate({margin.left},{margin.top})">
			<rect class="plot" width={innerW} height={innerH} rx="4" />
			{#each yTicks as t (t)}
				<line class="grid" x1="0" x2={innerW} y1={y(t)} y2={y(t)} />
				<text class="tick" x="-8" y={y(t)} dy="0.32em" text-anchor="end">{msTick.format(t / 1e6)}</text>
			{/each}
			<text class="unit" transform="translate({-margin.left + 12},{innerH / 2}) rotate(-90)" text-anchor="middle">milliseconds</text>
			{#each xTicks as t (t.getTime())}
				<line class="grid" x1={x(t)} x2={x(t)} y1="0" y2={innerH} />
				<text class="tick" x={x(t)} y={innerH + 20} text-anchor="middle">{formatTimestamp(tickFmt, t.getTime())}</text>
			{/each}
			<rect class="frame" width={innerW} height={innerH} rx="4" />
			{#if box}
				<rect class="brush" x={box.x} y={box.y} width={box.w} height={box.h} />
			{/if}
		</g>
	</svg>
	<canvas
		bind:this={canvas}
		style:left="{margin.left}px"
		style:top="{margin.top}px"
		style:width="{innerW}px"
		style:height="{innerH}px"
		class:pointer={hover !== null}
		{onpointerdown}
		{onpointermove}
		{onpointerup}
		onpointerleave={() => (hover = null)}
		ondblclick={() => onback()}
	></canvas>
	{#if hover && !drag}
		{@const hx = x(hover.captureTime) + margin.left}
		{@const hy = y(hover.durationNanos) + margin.top}
		<div
			class="tip"
			style:left="{hx}px"
			style:top="{hy}px"
			class:flip={hx > width * 0.65}
		>
			<div class="mono">{formatNanos(hover.durationNanos)}</div>
			<div class="dim">{formatTimestamp(tipFmt, hover.captureTime)}</div>
			<div class="dim">
				{hover.error ? "error · " : ""}{hover.stored === "point"
					? "not fetched"
					: hover.stored === "header"
						? "header only"
						: "fetched"}
			</div>
		</div>
	{/if}
	{#if points.length === 0}
		<p class="empty">No traces here.</p>
	{/if}
</div>

<style>
	.chart {
		position: relative;
		width: 100%;
		height: 100%;
		min-height: 220px;
		user-select: none;
	}
	svg {
		position: absolute;
		inset: 0;
		overflow: visible;
	}
	canvas {
		position: absolute;
		cursor: crosshair;
		touch-action: none;
	}
	canvas.pointer {
		cursor: pointer;
	}
	.plot {
		fill: color-mix(in srgb, var(--bg-hard) 55%, transparent);
	}
	.grid {
		stroke: var(--hairline);
		stroke-dasharray: 2 4;
	}
	.frame {
		fill: none;
		stroke: var(--hairline);
	}
	.tick {
		font-size: 10px;
		font-family: var(--font-mono);
		font-variant-numeric: tabular-nums;
		fill: var(--fg-muted);
	}
	.unit {
		font-size: 11px;
		fill: var(--fg-muted);
		letter-spacing: 0.04em;
	}
	.brush {
		fill: color-mix(in srgb, var(--accent) 14%, transparent);
		stroke: var(--accent);
		stroke-dasharray: 3 3;
	}
	.tip {
		position: absolute;
		transform: translate(12px, -50%);
		padding: 6px 9px;
		background: var(--bg-hard);
		border-radius: var(--radius);
		box-shadow: var(--shadow);
		font-size: 11px;
		white-space: nowrap;
		pointer-events: none;
		z-index: 2;
	}
	.tip.flip {
		transform: translate(calc(-100% - 12px), -50%);
	}
	.mono {
		font-family: var(--font-mono);
		color: var(--fg-strong);
	}
	.dim {
		color: var(--fg-muted);
	}
	.empty {
		position: absolute;
		inset: 0;
		display: grid;
		place-items: center;
		margin: 0;
		font-size: 12px;
		color: var(--fg-muted);
		pointer-events: none;
	}
</style>
