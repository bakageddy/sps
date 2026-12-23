/**
 * Which build this is, fixed at build time: the desktop app (Tauri) or the
 * browser build (`pnpm build:web` / `pnpm dev:web`, VITE_TARGET=web), where
 * parsing and DuckDB run in a Web Worker (see handoff/wasm-server.md).
 * Vite replaces the env read with a literal, so the other build's branches
 * drop out of the bundle.
 */
export const WEB = import.meta.env.VITE_TARGET === "web";
