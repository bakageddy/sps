<script lang="ts">
	/**
	 * Drag-and-drop target for log files/folders.
	 *
	 * Why not HTML5 drag events? A webview's DOM drop event only exposes File
	 * objects, never filesystem PATHS — the browser sandbox hides them. Tauri
	 * bypasses this: the Rust side watches native window drops and streams
	 * them to us via onDragDropEvent, paths included. (Requires the window's
	 * `dragDropEnabled: true`, which is the default.)
	 *
	 * The $effect here shows the subscribe/cleanup pattern: the effect body
	 * runs on mount and RETURNS a teardown function that Svelte calls when the
	 * component unmounts — without it, navigating away and back would stack up
	 * duplicate listeners. This is the classic legitimate $effect use:
	 * syncing with an external event source.
	 *
	 * The browser build has no paths at all, only File objects: there the
	 * HTML5 drop and an <input webkitdirectory> collect them, each dropped
	 * folder's TOP level only (the backend reads a bundle folder flat; an
	 * access/ subfolder is its own drop), and the worker mounts each folder
	 * as one directory to parse — see $lib/transport.svelte `mount`.
	 */
	import { getCurrentWebview } from "@tauri-apps/api/webview";
	import { open } from "@tauri-apps/plugin-dialog";
	import { ingest, parse } from "$lib/ingest.svelte";
	import { WEB } from "$lib/target";
	import { engine, mount } from "$lib/transport.svelte";

	let hovering = $state(false);
	let pickError = $state<string | null>(null);
	let folderInput = $state<HTMLInputElement>();

	// the browser's engine takes a moment to load the first time
	const loading = $derived(WEB && engine.state === "loading");

	const parsing = $derived(ingest.state.status === "parsing");

	// The report renders DURING parsing (counts tick up live as file events
	// arrive) and stays after. One derived shape serves both states.
	const report = $derived.by(() => {
		if (ingest.state.status !== "parsing" && ingest.state.status !== "done")
			return null;
		return {
			kinds: Object.entries(ingest.state.kinds).toSorted(([a], [b]) =>
				a.localeCompare(b),
			),
			problems: ingest.state.problems,
			settled: ingest.state.status === "done",
		};
	});

	/**
	 * Native picker via tauri-plugin-dialog. `open()` resolves to the chosen
	 * absolute path, or null if the user cancelled — cancellation is a normal
	 * outcome, not an error, so it just does nothing.
	 *
	 * Rust side needed (dinesh):
	 *   cargo add tauri-plugin-dialog
	 *   .plugin(tauri_plugin_dialog::init()) in the Builder
	 *   add "dialog:default" to src-tauri/capabilities/*.json permissions
	 */
	async function pick() {
		pickError = null;
		if (WEB) {
			folderInput?.click();
			return;
		}
		try {
			const path = await open({
				directory: true,
				multiple: false,
				title: "Choose a log bundle folder",
			});
			if (path !== null) await parse(path);
		} catch (e) {
			pickError = String(e);
		}
	}

	$effect(() => {
		if (WEB) return; // the zone's own HTML5 handlers cover it
		// getCurrentWebview() throws synchronously outside Tauri (browser
		// dev/testing) — degrade to no drag-drop instead of killing boot.
		let webview;
		try {
			webview = getCurrentWebview();
		} catch (e) {
			console.warn("drag-drop unavailable:", e);
			return;
		}
		const unlisten = webview.onDragDropEvent((event) => {
			if (
				event.payload.type === "enter" ||
				event.payload.type === "over"
			) {
				hovering = true;
			} else if (event.payload.type === "leave") {
				hovering = false;
			} else if (event.payload.type === "drop") {
				hovering = false;
				void parseAll(event.payload.paths);
			}
		});
		// onDragDropEvent is async and resolves to the unlisten function,
		// so the teardown has to await it before calling.
		return () => {
			unlisten.then((fn) => fn());
		};
	});

	async function parseAll(paths: string[]) {
		// Sequential on purpose: parses share the store and one report is
		// shown at a time; dropping a single folder is the main use case.
		for (const p of paths) {
			await parse(p);
		}
	}

	// --- browser build: File objects instead of paths ---

	/** Each group is one folder's files: mounted together, parsed once. */
	async function parseGroups(groups: File[][]) {
		for (const files of groups) {
			if (files.length === 0) continue;
			try {
				await parse(await mount(files));
			} catch (e) {
				pickError = String(e);
			}
		}
	}

	/** Every entry of a dropped folder: readEntries hands them out in
	 *  batches (about 100 in Chrome) until it returns an empty one. */
	function readAll(dir: FileSystemDirectoryEntry): Promise<FileSystemEntry[]> {
		const reader = dir.createReader();
		const all: FileSystemEntry[] = [];
		return new Promise((resolve, reject) => {
			const next = () =>
				reader.readEntries((batch) => {
					if (batch.length === 0) resolve(all);
					else {
						all.push(...batch);
						next();
					}
				}, reject);
			next();
		});
	}

	function fileOf(entry: FileSystemEntry): Promise<File> {
		return new Promise((resolve, reject) =>
			(entry as FileSystemFileEntry).file(resolve, reject),
		);
	}

	function ondragover(event: DragEvent) {
		event.preventDefault(); // without it the browser never fires drop
		hovering = true;
	}

	async function ondrop(event: DragEvent) {
		event.preventDefault();
		hovering = false;
		pickError = null;
		// the entries must be taken before the first await: the drop's
		// DataTransfer is emptied once the event handler yields
		const entries = [...(event.dataTransfer?.items ?? [])]
			.map((item) => item.webkitGetAsEntry())
			.filter((entry) => entry !== null);
		const loose: File[] = [];
		const folders: File[][] = [];
		for (const entry of entries) {
			if (entry.isDirectory) {
				const children = await readAll(entry as FileSystemDirectoryEntry);
				folders.push(await Promise.all(children.filter((c) => c.isFile).map(fileOf)));
			} else if (entry.isFile) {
				loose.push(await fileOf(entry));
			}
		}
		await parseGroups([loose, ...folders]);
	}

	function onpicked() {
		// webkitdirectory lists the whole tree as "folder/…/name": keep the
		// top level, like a drop
		const files = [...(folderInput?.files ?? [])].filter(
			(f) => f.webkitRelativePath.split("/").length === 2,
		);
		if (folderInput) folderInput.value = ""; // picking the same folder again still fires
		void parseGroups([files]);
	}
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
	class="zone"
	class:hovering
	class:parsing
	ondragover={WEB ? ondragover : undefined}
	ondragleave={WEB ? () => (hovering = false) : undefined}
	ondrop={WEB ? ondrop : undefined}
>
	{#if WEB}
		<input bind:this={folderInput} type="file" webkitdirectory hidden onchange={onpicked} />
	{/if}
	{#if loading}
		<p class="big">Loading the analysis engine…</p>
		<p class="sub">the first visit downloads it; later visits use the cache</p>
	{:else if parsing}
		<p class="big">Parsing…</p>
		<p class="sub">results fill in below as files complete</p>
	{:else}
		<p class="big">Drop a log file or bundle folder here</p>
		<p class="sub">anything recognized gets parsed into the database</p>
		<div class="pickers">
			<button onclick={pick}>Choose folder…</button>
		</div>
		{#if pickError}
			<p class="pick-error" role="alert">{pickError}</p>
		{/if}
	{/if}
</div>

{#if report}
	<div class="report">
		{#each report.kinds as [kind, files] (kind)}
			<div class="kind">
				<span class="mono">{kind}</span>
				<span class="count">{files} {files === 1 ? "file" : "files"}</span>
			</div>
		{:else}
			{#if report.settled}
				<p class="none">Nothing recognized in that path.</p>
			{/if}
		{/each}
		{#if report.problems.length > 0}
			<!-- problems fold away: a bundle with a few unparseable lines is
			     normal, and the list can be long — the count is the headline -->
			<details class="problems">
				<summary>
					<span class="chev" aria-hidden="true">▸</span>
					{report.problems.length}
					{report.problems.length === 1 ? "problem" : "problems"} while parsing
				</summary>
				<ul>
					{#each report.problems as problem, i (i)}
						<li class="mono">{problem}</li>
					{/each}
				</ul>
			</details>
		{/if}
	</div>
{:else if ingest.state.status === "error"}
	<p class="error" role="alert">{ingest.state.message}</p>
{/if}

<style>
	.zone {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 6px;
		padding: 48px 24px;
		/* Its own surface, deliberately NOT the analyzer cards' --bg-soft:
		   a faint accent wash plus an accent-tinted dashed border reads as
		   "drop target", where a plain card would read as "another link". */
		background: color-mix(in srgb, var(--accent) 5%, var(--bg-soft));
		border: 2px dashed color-mix(in srgb, var(--accent) 40%, transparent);
		border-radius: calc(var(--radius) * 2);
		text-align: center;
		transition:
			border-color 0.15s,
			background-color 0.15s;
	}
	.zone.hovering {
		background: color-mix(in srgb, var(--accent) 14%, var(--bg-soft));
		border-color: var(--accent);
	}
	.zone.parsing {
		border-style: solid;
	}

	.big {
		margin: 0;
		font-size: 15px;
		color: var(--fg-strong);
	}
	.sub {
		margin: 0;
		font-size: 12px;
		color: var(--fg-muted);
	}

	.pickers {
		display: flex;
		gap: 8px;
		margin-top: 14px;
	}
	.pickers button {
		padding: 5px 14px;
		font-size: 12px;
		/* darker than the zone's wash so the button still lifts off it */
		background: var(--bg-hard);
		border: none;
		border-radius: var(--radius);
		cursor: pointer;
	}
	.pickers button:hover {
		background: var(--bg-hover);
	}

	.pick-error {
		margin: 10px 0 0;
		font-size: 12px;
		color: var(--red);
	}

	.report {
		display: flex;
		flex-direction: column;
		gap: 6px;
		margin-top: 16px;
	}
	.kind {
		display: flex;
		gap: 12px;
		align-items: baseline;
		padding: 8px 12px;
		background: var(--bg-soft);
		border: none;
		border-radius: var(--radius);
		font-size: 13px;
	}
	.count {
		color: var(--green);
	}
	.none {
		color: var(--fg-muted);
		font-size: 13px;
	}

	.error {
		margin-top: 16px;
		color: var(--red);
		font-size: 13px;
	}

	.problems {
		padding: 8px 12px;
		background: color-mix(in srgb, var(--alert) 8%, var(--bg-soft));
		border-radius: var(--radius);
	}
	.problems summary {
		display: flex;
		align-items: center;
		gap: 8px;
		font-size: 12.5px;
		color: var(--alert);
		cursor: pointer;
		list-style: none;
		user-select: none;
	}
	.problems summary::-webkit-details-marker {
		display: none;
	}
	.problems[open] summary .chev {
		transform: rotate(90deg);
	}
	.chev {
		display: inline-block;
		width: 10px;
		font-size: 11px;
		transition: transform 120ms;
	}
	.problems ul {
		margin: 8px 0 0;
		padding: 0 0 0 18px;
		max-height: 240px;
		overflow: auto;
		font-size: 11.5px;
		color: var(--fg-muted);
	}
	.problems li {
		margin: 2px 0;
		overflow-wrap: anywhere;
	}

	.mono {
		font-family: var(--font-mono);
	}
</style>
