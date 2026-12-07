#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/../.."
site="${1:-apps/layer-web-gpu/site}"
profile="${2:-${CAPY_RUST_PROFILE:-dev-perf}}"
cargo build --locked --profile "$profile" -p layer-web-gpu --target wasm32-unknown-unknown
directory="$profile"
if [[ "$profile" == dev || "$profile" == test ]]; then directory=debug; fi
mkdir -p "$site"
"${LAYER_WASM_BINDGEN:-wasm-bindgen}" --target web --no-typescript --out-dir "$site/pkg" \
  "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/$directory/layer_web_gpu.wasm"
LAUNCH_THEME="$(cargo run --locked --quiet -p layer-web-gpu --example launch_theme)" \
  awk '$0 == "@@launch-theme@@" { print ENVIRON["LAUNCH_THEME"]; next } { print }' apps/layer-web-gpu/index.html > "$site/index.html"
cp apps/layer-web-gpu/{manifest.webmanifest,start.js,workspace-worker.js,workspace-store.js,gpu.js,store-worker.js,store-worker-client.js,store-sources.js,legacy-restart-store.js,file-handles.js,launch-progress.js} "$site/"
