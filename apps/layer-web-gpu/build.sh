#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/../.."
site="${1:-apps/layer-web-gpu/site}"
profile="${2:-${CAPY_RUST_PROFILE:-dev-perf}}"
cargo build --locked --profile "$profile" -p layer-web-gpu --target wasm32-unknown-unknown ${CAPY_WEB_FEATURES:+--features "$CAPY_WEB_FEATURES"}
directory="$profile"
if [[ "$profile" == dev || "$profile" == test ]]; then directory=debug; fi
mkdir -p "$site"
"${LAYER_WASM_BINDGEN:-wasm-bindgen}" --target web --no-typescript --out-dir "$site/pkg" \
  "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/$directory/layer_web_gpu.wasm"
cp apps/layer-web-gpu/{index.html,manifest.webmanifest,start.js,workspace-worker.js,workspace-store.js,gpu.js,store-worker.js,store-worker-client.js,store-sources.js,legacy-restart-store.js,file-handles.js,launch-progress.js,packaged-files.js} "$site/"
node tools/build/packaged-files.mjs --browser "$site"
