/** Formatting for Glowroot's units: durations arrive in nanoseconds. */

/** 812_000 ns → "0.8 ms", 1_234_000_000 → "1,234.0 ms", like Glowroot's own
 *  millisecond columns; past a minute → "2m 05s". */
export function formatNanos(nanos: number): string {
	if (!Number.isFinite(nanos)) return "—";
	const ms = nanos / 1e6;
	if (ms < 60_000) return `${ms.toLocaleString(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} ms`;
	const s = Math.round(ms / 1000);
	return `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
}

/** seconds for an axis: 0.25 → "0.25", 12 → "12" */
export function secondsTick(nanos: number): string {
	const s = nanos / 1e9;
	return s >= 10 || Number.isInteger(s) ? s.toFixed(0) : s.toFixed(s >= 1 ? 1 : 2);
}

/** 81_548_448 → "77.8 MB" */
export function formatBytes(bytes: number): string {
	if (!Number.isFinite(bytes)) return "—";
	const units = ["B", "KB", "MB", "GB", "TB"];
	let v = bytes;
	let u = 0;
	while (v >= 1024 && u < units.length - 1) {
		v /= 1024;
		u += 1;
	}
	return `${v.toFixed(u === 0 ? 0 : 1)} ${units[u]}`;
}

/** A thread statistic: -1 means Glowroot could not measure it. */
export function stat(value: number | null, format: (v: number) => string): string {
	if (value === null) return "—";
	if (value < 0) return "n/a";
	return format(value);
}
