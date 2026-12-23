import { defineConfig } from "vite";
import { sveltekit } from "@sveltejs/kit/vite";
// @ts-expect-error type error without @types/node package
import process from "node:process";
// @ts-expect-error type error without @types/node package
import fs from "node:fs";
// @ts-expect-error type error without @types/node package
import path from "node:path";
const host = process.env.TAURI_DEV_HOST;

// The browser build (VITE_TARGET=web, see handoff/wasm-server.md)
const web = process.env.VITE_TARGET === "web";
// where cargo leaves the browser module (sps.js + sps.wasm)
const wasmOut = "src-tauri/target/wasm32-unknown-emscripten/web";

/**
 * `pnpm dev:web`: serve /wasm/sps.js and /wasm/sps.wasm straight from the
 * cargo output, so rebuilding the module needs no copy step. The production
 * build copies them into build-web/wasm/ instead (scripts/build-web.sh).
 */
function serveWasm() {
  return {
    name: "sps-serve-wasm",
    /** @param {any} server */
    configureServer(server) {
      server.middlewares.use(
        "/wasm",
        /** @param {any} req @param {any} res @param {() => void} next */
        (req, res, next) => {
          const name = path.basename(req.url.split("?")[0]);
          const file = path.join(wasmOut, name);
          if (!/^sps\.(js|wasm)$/.test(name) || !fs.existsSync(file)) return next();
          res.setHeader(
            "Content-Type",
            name.endsWith(".wasm") ? "application/wasm" : "text/javascript",
          );
          fs.createReadStream(file).pipe(res);
        },
      );
    },
  };
}

// https://vite.dev/config/
export default defineConfig(() => ({
  plugins: web ? [serveWasm(), sveltekit()] : [sveltekit()],

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || "127.0.0.1",
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    // the browser build is cross-origin isolated, as `sps serve` will serve
    // it: what browser threads need later
    headers: web
      ? {
          "Cross-Origin-Opener-Policy": "same-origin",
          "Cross-Origin-Embedder-Policy": "require-corp",
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
  // the worker is an ES module (it imports the engine at run time)
  worker: { format: /** @type {const} */ ("es") },
}));
