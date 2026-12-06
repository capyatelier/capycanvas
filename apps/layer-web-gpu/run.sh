#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/../.."
site="${LAYER_WEB_GPU_SITE:-apps/layer-web-gpu/site}"
bash apps/layer-web-gpu/build.sh "$site"
exec python3 -m http.server "${LAYER_WEB_GPU_PORT:-4174}" --bind 127.0.0.1 --directory "$site"
