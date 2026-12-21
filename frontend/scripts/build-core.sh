#!/usr/bin/env bash
# Requiem Core for the browser (#68): the Rust crate as WebAssembly next to the Svelte sources,
# rebuilt with every web build so that the page and its module always come from the same commit.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd -P)
out="$root/frontend/src/lib/playback/pkg"
# The image builds the module in its own Rust stage and copies it here.
if [[ -n ${REQUIEM_CORE_PREBUILT:-} ]]; then
    [[ -f $out/requiem_wasm_bg.wasm ]] || { echo "REQUIEM_CORE_PREBUILT: falta $out" >&2; exit 1; }
    exit 0
fi
want=$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/[^0-9.]/,""); print; exit}' "$root/Cargo.lock")
if [[ $(wasm-bindgen --version 2>/dev/null) != "wasm-bindgen $want" ]]; then
    echo "Se necesita wasm-bindgen $want (tools/preparar-entorno.sh lo instala)." >&2
    exit 1
fi
cd "$root"
CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2} cargo build -q -p requiem-wasm --target wasm32-unknown-unknown --release --locked
wasm-bindgen --target web --out-dir "$out" target/wasm32-unknown-unknown/release/requiem_wasm.wasm
