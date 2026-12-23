#!/bin/sh
# The browser build (handoff/wasm-server.md): the Rust module, then the site.
#   pnpm build:web          everything, into build-web/
#   pnpm build:web wasm     the module only (what `pnpm dev:web` serves)
# Needs emcc on PATH (the dev shell) and rustup's wasm32-unknown-emscripten.
set -eu
cd "$(dirname "$0")/.."

out=src-tauri/target/wasm32-unknown-emscripten/web

# The exports and module shape go on the binary's link only: in
# .cargo/config.toml they would also reach cargo's cdylib link of the lib.
(
  cd src-tauri
  cargo rustc --profile web --target wasm32-unknown-emscripten --bin sps -- \
    -C link-arg=-sEXPORTED_FUNCTIONS=_main,_sps_invoke,_sps_free \
    -C link-arg=-sEXPORTED_RUNTIME_METHODS=ccall,UTF8ToString,FS \
    -C link-arg=-sMODULARIZE=1 \
    -C link-arg=-sEXPORT_ES6=1 \
    -C link-arg=-sENVIRONMENT=worker \
    -C link-arg=-lworkerfs.js \
    -C link-arg=-Oz
)

[ "${1:-}" = wasm ] && exit 0

VITE_TARGET=web pnpm exec vite build
mkdir -p build-web/wasm
cp "$out/sps.js" "$out/sps.wasm" build-web/wasm/
echo "build-web/ is ready"
