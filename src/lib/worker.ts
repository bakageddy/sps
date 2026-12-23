/**
 * The browser build's engine: the Rust module (parsers + DuckDB, compiled
 * with Emscripten, see src-tauri/src/web.rs) runs here, off the page's
 * thread. It speaks $lib/transport.svelte's messages:
 *
 * - invoke: one command through the `sps_invoke` export, reply freed with
 *   `sps_free` whatever happens;
 * - mount: dropped files become one folder via WORKERFS, which reads the
 *   File objects lazily (only possible in a worker: it needs FileReaderSync);
 * - events: `Module.onEvent` (src-tauri/web/library.js) posts each ingest
 *   event the moment Rust emits it, even mid-parse;
 * - a module abort posts `crashed`; the page tells the user to reload.
 *
 * The module is fetched at run time from /wasm/ (sps.js + sps.wasm, put
 * there by `pnpm build:web`, served from the cargo output in `pnpm dev:web`)
 * rather than imported, so the desktop build never needs the wasm files.
 */

import type { FromWorker, ToWorker } from "$lib/transport.svelte";

interface SpsModule {
	ccall(name: string, ret: string | null, types: string[], args: unknown[]): number;
	UTF8ToString(ptr: number): string;
	FS: {
		mkdir(path: string): void;
		mount(type: unknown, options: { files: File[] }, mountpoint: string): void;
		filesystems: { WORKERFS: unknown };
	};
}

const scope = self as unknown as {
	postMessage(message: FromWorker): void;
	onmessage: ((event: MessageEvent<ToWorker>) => void) | null;
	location: Location;
};

let engine: SpsModule | null = null;
let dead = false;
/** messages that arrived before the module loaded */
const queue: ToWorker[] = [];
let mounts = 0;

scope.onmessage = (event) => {
	if (engine) handle(event.data);
	else queue.push(event.data);
};

function crash(message: string) {
	dead = true;
	scope.postMessage({ kind: "crashed", message });
}

async function boot() {
	try {
		const url = new URL("/wasm/sps.js", scope.location.origin).href;
		const { default: createModule } = await import(/* @vite-ignore */ url);
		engine = (await createModule({
			onEvent: (name: string, payload: unknown) =>
				scope.postMessage({ kind: "event", name, payload }),
			onAbort: (what: unknown) => crash(String(what)),
			print: (text: string) => console.log(text),
			printErr: (text: string) => console.warn(text),
		})) as SpsModule;
		engine.FS.mkdir("/in");
		scope.postMessage({ kind: "ready" });
		for (const message of queue.splice(0)) handle(message);
	} catch (e) {
		crash(`could not load the engine: ${e}`);
	}
}

function handle(message: ToWorker) {
	if (dead || !engine) return;
	const { id } = message;
	try {
		if (message.kind === "mount") {
			const dir = `/in/${++mounts}`;
			engine.FS.mkdir(dir);
			engine.FS.mount(engine.FS.filesystems.WORKERFS, { files: message.files }, dir);
			scope.postMessage({ kind: "result", id, ok: true, data: dir });
			return;
		}
		const args = message.args === undefined ? "" : JSON.stringify(message.args);
		const ptr = engine.ccall("sps_invoke", "number", ["string", "string"], [message.cmd, args]);
		let reply: { ok: true; data: unknown } | { ok: false; error: string };
		try {
			reply = JSON.parse(engine.UTF8ToString(ptr));
		} finally {
			engine.ccall("sps_free", null, ["number"], [ptr]);
		}
		scope.postMessage({ kind: "result", id, ...reply });
	} catch (e) {
		// a trap or abort inside the module: nothing after it can be trusted
		scope.postMessage({ kind: "result", id, ok: false, error: String(e) });
		if (!dead) crash(String(e));
	}
}

void boot();
