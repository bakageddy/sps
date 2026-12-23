/**
 * The one door to the backend. Same signatures as Tauri's `invoke` and
 * `listen`, so the api/* modules only change their import line:
 *
 * - desktop: straight through to Tauri;
 * - browser build: messages to the worker ($lib/worker.ts), which runs the
 *   Rust module. Errors reject with the same strings the desktop gives.
 *
 * `engine` says whether the browser's engine is usable (always ready on the
 * desktop) and whether a call is in flight: the worker runs one at a time,
 * so a query sent during a parse waits for it.
 */

import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import { WEB } from "$lib/target";

export type EngineState = "loading" | "ready" | "crashed";

export const engine = $state<{ state: EngineState; pending: number; crash: string | null }>({
	state: WEB ? "loading" : "ready",
	pending: 0,
	crash: null,
});

/** What the worker posts back (see $lib/worker.ts). */
export type FromWorker =
	| { kind: "ready" }
	| { kind: "result"; id: number; ok: true; data: unknown }
	| { kind: "result"; id: number; ok: false; error: string }
	| { kind: "event"; name: string; payload: unknown }
	| { kind: "crashed"; message: string };

/** What the page posts to the worker. */
export type ToWorker =
	| { kind: "invoke"; id: number; cmd: string; args?: Record<string, unknown> }
	| { kind: "mount"; id: number; files: File[] };

type Pending = { resolve: (data: unknown) => void; reject: (error: string) => void };

let worker: Worker | null = null;
let nextId = 1;
const pending = new Map<number, Pending>();
const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();

/** Lazily: only the browser build ever starts it. */
function getWorker(): Worker {
	if (worker) return worker;
	worker = new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
	worker.onmessage = (message: MessageEvent<FromWorker>) => {
		const msg = message.data;
		switch (msg.kind) {
			case "ready":
				engine.state = "ready";
				break;
			case "result": {
				const call = pending.get(msg.id);
				if (!call) return;
				pending.delete(msg.id);
				engine.pending = pending.size;
				if (msg.ok) call.resolve(msg.data);
				else call.reject(msg.error);
				break;
			}
			case "event":
				for (const cb of listeners.get(msg.name) ?? []) cb({ payload: msg.payload });
				break;
			case "crashed":
				crashed(msg.message);
				break;
		}
	};
	worker.onerror = (event) => {
		event.preventDefault();
		crashed(event.message || "the engine stopped");
	};
	return worker;
}

/** No restart on purpose: the in-memory data is gone, the user reloads. */
function crashed(message: string) {
	engine.state = "crashed";
	engine.crash = message;
	for (const call of pending.values()) call.reject(`The engine crashed: ${message}`);
	pending.clear();
	engine.pending = 0;
}

function call<T>(message: Omit<ToWorker, "id">): Promise<T> {
	if (engine.state === "crashed")
		return Promise.reject(`The engine crashed: ${engine.crash}`);
	const id = nextId++;
	const w = getWorker();
	return new Promise<T>((resolve, reject) => {
		pending.set(id, { resolve: resolve as (data: unknown) => void, reject });
		engine.pending = pending.size;
		// the worker queues messages that arrive before its module loaded
		w.postMessage({ ...message, id } as ToWorker);
	});
}

export function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
	if (!WEB) return tauriInvoke<T>(cmd, args);
	return call<T>({ kind: "invoke", cmd, args } as Omit<ToWorker, "id">);
}

export function listen<T>(
	name: string,
	cb: (event: { payload: T }) => void,
): Promise<() => void> {
	if (!WEB) return tauriListen<T>(name, cb);
	getWorker(); // events can only come from a started worker
	let set = listeners.get(name);
	if (!set) listeners.set(name, (set = new Set()));
	const entry = cb as (event: { payload: unknown }) => void;
	set.add(entry);
	return Promise.resolve(() => set.delete(entry));
}

/**
 * Browser build only: hand dropped files to the worker, which mounts them
 * as one folder (lazily read, never copied). Resolves to that folder's
 * path, ready for parse_logs.
 */
export function mount(files: File[]): Promise<string> {
	if (!WEB) return Promise.reject("mount is for the browser build");
	return call<string>({ kind: "mount", files } as Omit<ToWorker, "id">);
}
