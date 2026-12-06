#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" != --inside ]]; then
    binary=$(realpath "${1:?Usage: delivered-binary-smoke.sh BINARY}")
    [[ -x "$binary" ]]
    exec bash "$(dirname "$(realpath "${BASH_SOURCE[0]}")")/workspace-motion.sh" command bash "$(realpath "${BASH_SOURCE[0]}")" --inside "$binary"
fi
binary=$2
home=$(mktemp -d "${TMPDIR:-/tmp}/capy-delivered.XXXXXX")
trap 'rm -rf "$home"' EXIT
mkdir "$home/home"
env -u CAPY_STORAGE_DIR -u LAYER_NATIVE_INPUT_DIR HOME="$home/home" XDG_DATA_HOME="$home/data" XDG_CONFIG_HOME="$home/config" \
    XDG_STATE_HOME="$home/state" XDG_CACHE_HOME="$home/cache" "$binary" >"$home/app.log" 2>&1 &
app=$!
patterns=('data/*/workspaces/workspaces.sqlite3' 'state/*/sessions' 'cache/*/shaders/*')
missing=("${patterns[@]}")
deadline=$((SECONDS + ${DELIVERED_SMOKE_SECONDS:-40}))
while ((${#missing[@]} > 0 && SECONDS < deadline)) && kill -0 "$app" 2>/dev/null; do
    sleep 0.5
    missing=()
    for pattern in "${patterns[@]}"; do
        compgen -G "$home/$pattern" >/dev/null || missing+=("$pattern")
    done
done
if ! kill -0 "$app" 2>/dev/null; then
    tail -20 "$home/app.log"
    echo "delivered-binary-smoke: the app exited before the smoke ended" >&2
    exit 1
fi
kill "$app"
wait "$app" 2>/dev/null || true
if [[ ${#missing[@]} -gt 0 ]]; then
    echo "delivered-binary-smoke: missing ${missing[*]}; this binary does not open the user's folders (a test build?)" >&2
    exit 1
fi
echo "delivered-binary-smoke: $binary opened the workspaces store, the sessions folder and the shader cache"
