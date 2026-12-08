#!/usr/bin/env bash
# Release builds, real input, and an isolated display; never moves a user's pointer.
set -euo pipefail
motion_script=$(realpath "${BASH_SOURCE[0]}")
cd "$(dirname "$motion_script")/../.."
if [[ "${1:-}" != --session ]]; then
    exec dbus-run-session -- bash "$motion_script" --session "${@}"
fi
shift
motion_platform=${1:-gpu-wayland}
shift || true
motion_gpu=${CAPY_BENCH_GPU:-}
if [[ "$motion_platform" != command ]]; then
    motion_rest=()
    while (($#)); do
        case "$1" in
            --gpu) motion_gpu=${2:?--gpu needs a GPU}; shift 2 ;;
            --gpu=*) motion_gpu=${1#--gpu=}; shift ;;
            *) motion_rest+=("$1"); shift ;;
        esac
    done
    set -- ${motion_rest[@]+"${motion_rest[@]}"}
fi
case "$motion_platform" in
    gpu-wayland)
        if [[ -n ${LAYER_NATIVE_TEST_EXECUTABLE:-} ]]; then
            [[ -x "$LAYER_NATIVE_TEST_EXECUTABLE" ]]
        else
            cargo test --locked --release -p layer-linux-gpu --no-run
        fi
        ;;
    command) ;;
    *) echo 'Usage: workspace-motion.sh [gpu-wayland] --native-test=NAME [test flags] | command COMMAND...' >&2; exit 2 ;;
esac
motion_run_dir=$(mktemp -d "${TMPDIR:-/tmp}/capy-workspace-motion.XXXXXX")
export XDG_RUNTIME_DIR="$motion_run_dir/runtime"
mkdir -m 700 "$XDG_RUNTIME_DIR"
motion_schema_source=/usr/share/glib-2.0/schemas
motion_schema_dir="$motion_run_dir/schemas"
mkdir "$motion_schema_dir"
cp "$motion_schema_source/org.gnome.desktop.wm.keybindings.gschema.xml" "$motion_schema_dir/"
printf '[org.gnome.desktop.wm.keybindings]\nactivate-window-menu=[]\n' >"$motion_schema_dir/private.gschema.override"
if [[ ${LAYER_MOTION_AUTO_MAXIMIZE:-1} == 0 ]]; then
    cp "$motion_schema_source/org.gnome.mutter.gschema.xml" "$motion_schema_dir/"
    printf '[org.gnome.mutter]\nauto-maximize=false\n' >>"$motion_schema_dir/private.gschema.override"
fi
glib-compile-schemas "$motion_schema_dir"
export GSETTINGS_SCHEMA_DIR="$motion_schema_dir" GSETTINGS_BACKEND=memory
export WAYLAND_DISPLAY=layer-bench-motion
export LAYER_NATIVE_INPUT_DIR="$motion_run_dir/input"
export CAPY_STORAGE_DIR="$motion_run_dir/storage"
export LAYER_TEST_ARTIFACTS="${LAYER_TEST_ARTIFACTS:-$motion_run_dir/artifacts}"
mkdir "$LAYER_NATIVE_INPUT_DIR" "$CAPY_STORAGE_DIR"
mkdir -p "$LAYER_TEST_ARTIFACTS"
unset DISPLAY
printf 'Workspace test logs: %s\n' "$motion_run_dir"
motion_pin=()
if [[ -n $motion_gpu ]]; then
    motion_gpu=$(python3 tools/performance/gpu_pin.py resolve "$motion_gpu")
    mapfile -t motion_pin < <(python3 tools/performance/gpu_pin.py bwrap-args "$motion_gpu" "$motion_run_dir/udev")
    motion_pin=(bwrap --die-with-parent --dev-bind / / "${motion_pin[@]}" --)
    printf 'Workspace test GPU: %s\n' "$motion_gpu"
fi
env -u G_DEBUG ${motion_pin[@]+"${motion_pin[@]}"} mutter --headless --wayland --no-x11 \
    --virtual-monitor="${LAYER_MOTION_VIEWPORT:-1600x1000}@${LAYER_MOTION_REFRESH:-120}" \
    --wayland-display="$WAYLAND_DISPLAY" >"$motion_run_dir/mutter.log" 2>&1 &
motion_compositor_pid=$!
pipewire >"$motion_run_dir/pipewire.log" 2>&1 &
motion_pipewire_pid=$!
motion_capture_policy_pid=
if [[ -n ${LAYER_NATIVE_CAPTURE_DIR:-} ]]; then
    wireplumber --profile=video-only >"$motion_run_dir/wireplumber.log" 2>&1 &
    motion_capture_policy_pid=$!
fi
trap 'kill ${motion_capture_policy_pid:+"$motion_capture_policy_pid"} "$motion_pipewire_pid" "$motion_compositor_pid" 2>/dev/null || true' EXIT
for ((attempt=0; attempt<100; attempt++)); do
    [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] && break
    kill -0 "$motion_compositor_pid" 2>/dev/null || { cat "$motion_run_dir/mutter.log"; exit 1; }
    sleep .1
done
[[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]
if [[ ${LAYER_MOTION_SCALE:-1} != 1 ]]; then
    # Mutter can create its Wayland socket before exporting DisplayConfig.
    gdbus wait --session --timeout 10 org.gnome.Mutter.DisplayConfig
    gjs tools/performance/display-scale.js "$LAYER_MOTION_SCALE"
fi
if [[ "$motion_platform" == command ]]; then
    "$@" 2>&1 | tee "$motion_run_dir/test.log"
else
    G_DEBUG=fatal-criticals gjs apps/layer-linux-gpu/bench/native-input.js "$@" 2>&1 | tee "$motion_run_dir/test.log"
fi
