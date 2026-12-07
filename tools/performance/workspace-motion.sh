#!/usr/bin/env bash
# Release builds, real input, and an isolated display; never moves a user's pointer.
set -euo pipefail
motion_script=$(realpath "${BASH_SOURCE[0]}")
cd "$(dirname "$motion_script")/../.."
if [[ "${1:-}" != --session ]]; then
    exec dbus-run-session -- bash "$motion_script" --session "${@}"
fi
shift
motion_platform=${1:-gtk}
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
if [[ $# -eq 0 ]]; then set -- --workspace-motion; fi
case "$motion_platform" in
    gtk)
        if [[ -n ${LAYER_NATIVE_TEST_EXECUTABLE:-} ]]; then
            [[ -x "$LAYER_NATIVE_TEST_EXECUTABLE" ]]
        else
            cargo test --locked --release -p layer-linux --no-run
        fi
        ;;
    gpu-wayland)
        export LAYER_NATIVE_PACKAGE=layer-linux-gpu
        if [[ -n ${LAYER_NATIVE_TEST_EXECUTABLE:-} ]]; then
            [[ -x "$LAYER_NATIVE_TEST_EXECUTABLE" ]]
        else
            cargo test --locked --release -p layer-linux-gpu --no-run
        fi
        ;;
    web) bash apps/layer-web/build.sh ;;
    command) ;;
    *) echo 'Usage: workspace-motion.sh [gtk|gpu-wayland|web] [test flag] | command COMMAND...' >&2; exit 2 ;;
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
export GDK_BACKEND=wayland GSK_RENDERER=vulkan GTK_A11Y=${GTK_A11Y:-none}
unset LAYER_NATIVE_CAPTURE_ENCODING
if [[ "$motion_platform" == gtk ]]; then
    if [[ ${LAYER_NATIVE_CAPTURE_SDR:-0} == 1 ]]; then
        [[ -n ${LAYER_NATIVE_CAPTURE_DIR:-} ]] || { echo 'SDR capture requires LAYER_NATIVE_CAPTURE_DIR' >&2; exit 2; }
        export GDK_DEBUG=no-portals LAYER_NATIVE_CAPTURE_ENCODING=gamma22-on-srgb
    else
        export GDK_DEBUG="${GDK_DEBUG:+$GDK_DEBUG:}no-portals:color-mgmt"
    fi
    export XDG_CONFIG_DIRS="$PWD/tools/performance/gtk-config:${XDG_CONFIG_DIRS:-/etc/xdg}"
    export XDG_DATA_HOME="$motion_run_dir/data"
    mkdir "$XDG_DATA_HOME"
fi
export LAYER_NATIVE_INPUT_DIR="$motion_run_dir/input"
export CAPY_STORAGE_DIR="$motion_run_dir/storage"
mkdir "$LAYER_NATIVE_INPUT_DIR" "$CAPY_STORAGE_DIR"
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
motion_server_pid=
trap 'kill ${motion_server_pid:+"$motion_server_pid"} ${motion_capture_policy_pid:+"$motion_capture_policy_pid"} "$motion_pipewire_pid" "$motion_compositor_pid" 2>/dev/null || true' EXIT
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
elif [[ "$motion_platform" == gtk || "$motion_platform" == gpu-wayland ]]; then
    G_DEBUG=fatal-criticals gjs apps/layer-linux/bench/native-input.js "$@" 2>&1 | tee "$motion_run_dir/test.log"
else
    motion_port=${LAYER_WEB_PORT:-4179}
    python3 -m http.server "$motion_port" --bind 127.0.0.1 --directory apps/layer-web >"$motion_run_dir/server.log" 2>&1 &
    motion_server_pid=$!
    export LAYER_WEB_URL="http://127.0.0.1:$motion_port"
    sleep .2
    kill -0 "$motion_server_pid"
    if [[ "$*" == --workspace-motion || "$*" == --workspace-resize || "$*" == --color-panel || "$*" == --numeric-controls || "$*" == --workspace-windows ]]; then
        gjs apps/layer-linux/bench/native-input.js "--web-${1#--}" 2>&1 | tee "$motion_run_dir/test.log"
    else
        node apps/layer-web/test.mjs "$@" 2>&1 | tee "$motion_run_dir/test.log"
    fi
fi
