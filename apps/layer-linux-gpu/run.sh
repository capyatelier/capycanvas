#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/../.."
if [[ -z ${CARGO_TARGET_DIR:-} && -d /mnt/localssd && -w /mnt/localssd ]]; then
    export CARGO_TARGET_DIR="/mnt/localssd/${PWD##*/}-target"
fi
cargo build --locked --profile "${CAPY_RUST_PROFILE:-dev-perf}" -p layer-linux-common --bin capy-photo-reader
exec cargo run --locked --profile "${CAPY_RUST_PROFILE:-dev-perf}" -p layer-linux-gpu -- "$@"
