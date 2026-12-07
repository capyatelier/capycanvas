#!/usr/bin/env bash
set -euo pipefail
display_dir=$1
shift
cd "$(dirname "$(realpath "${BASH_SOURCE[0]}")")"
mapfile -t display_pin < <(python3 performance/gpu_pin.py bwrap-args "${CAPY_BENCH_GPU:?run under gpu-pick}" "$display_dir/udev")
export XDG_RUNTIME_DIR="$display_dir/runtime" GSETTINGS_BACKEND=memory
unset DISPLAY WAYLAND_DISPLAY G_DEBUG
printf '%s\n' "$CAPY_BENCH_GPU" >"$display_dir/gpu"
exec bwrap --die-with-parent --unshare-pid --dev-bind / / "${display_pin[@]}" -- dbus-run-session -- "$@"
