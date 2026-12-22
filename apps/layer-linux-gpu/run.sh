#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/../.."
if [[ -z ${CARGO_TARGET_DIR:-} && -d /mnt/localssd && -w /mnt/localssd ]]; then
    export CARGO_TARGET_DIR="/mnt/localssd/${PWD##*/}-target"
fi
if [[ -z ${WAYLAND_DISPLAY:-} && ! -v WAYLAND_SOCKET && ${XDG_RUNTIME_DIR:-} == /* ]]; then
    session_display=$(systemctl --user show-environment 2>/dev/null | sed -n 's/^WAYLAND_DISPLAY=//p') || session_display=
    session_display=${session_display#"$XDG_RUNTIME_DIR/"}
    if [[ -n $session_display && -S "$XDG_RUNTIME_DIR/$session_display" ]]; then
        export WAYLAND_DISPLAY="$session_display"
    elif [[ -S "$XDG_RUNTIME_DIR/wayland-0" ]]; then
        export WAYLAND_DISPLAY=wayland-0
    fi
fi
editor=$(
    cargo build --locked --profile "${CAPY_RUST_PROFILE:-dev-perf}" \
        -p layer-linux-gpu -p layer-linux-common --bin layer-linux-gpu --bin capy-photo-reader \
        --message-format=json-render-diagnostics | python3 -c '
import json, sys
for artifact in map(json.loads, sys.stdin):
    if artifact.get("executable") and artifact["target"]["name"] == "layer-linux-gpu":
        print(artifact["executable"])
'
)
exec "$editor" "$@"
