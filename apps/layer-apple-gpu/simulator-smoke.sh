#!/bin/sh
set -eu

usage() {
    echo "usage: $0 [--skip-build] OUT_DIR [DEVICE_TYPE [RUNTIME]]" >&2
    exit 2
}

build_rust=1
if [ "${1:-}" = --skip-build ]; then
    build_rust=0
    shift
fi
[ "$#" -ge 1 ] && [ "$#" -le 3 ] || usage

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo=$(CDPATH= cd -- "$here/../.." && pwd)
mkdir -p "$1"
out=$(CDPATH= cd -- "$1" && pwd)
[ -z "$(ls -A "$out")" ] || { echo "Output directory must be empty: $out" >&2; exit 2; }
device_type=${2:-}
runtime=${3:-}
export DEVELOPER_DIR=${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}
export IPHONEOS_DEPLOYMENT_TARGET=${IPHONEOS_DEPLOYMENT_TARGET:-17.5}
export CARGO_TERM_COLOR=never
if [ -z "$device_type" ]; then
    device_type=$(xcrun simctl list devicetypes -j | python3 -c 'import json,sys; d=[x for x in json.load(sys.stdin)["devicetypes"] if x["name"].startswith("iPad Pro 13-inch (M4)")]; print(d[0]["identifier"])')
fi
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$repo/target"}
mkdir -p "$CARGO_TARGET_DIR"
CARGO_TARGET_DIR=$(CDPATH= cd -- "$CARGO_TARGET_DIR" && pwd)
build="$CARGO_TARGET_DIR/apple-simulator-smoke"
mkdir -p "$build"
binary="$CARGO_TARGET_DIR/aarch64-apple-ios-sim/release/layer-apple-gpu"
cd "$repo"
if [ "$build_rust" = 1 ]; then
    cargo build --locked --release --target aarch64-apple-ios-sim -p layer-apple-gpu --bin layer-apple-gpu >"$out/cargo.log" 2>&1
fi
"$here/bundle.sh" ios "$binary" "$out/CapyGPU.app"
python3 "$here/tests/project.py" "$build"
xcodebuild -project "$build/SimulatorSmoke.xcodeproj" -scheme SmokeFixture -configuration Release \
    -destination 'generic/platform=iOS Simulator' -derivedDataPath "$build/DerivedData" \
    -parallel-testing-enabled NO -jobs 2 build-for-testing >"$out/build-for-testing.log" 2>&1
products="$build/DerivedData/Build/Products"
python3 "$here/tests/project.py" "$build" "$products" "$out/Smoke.xctestrun"

if [ -n "$runtime" ]; then
    udid=$(xcrun simctl create "Capy GPU smoke $(basename "$out")" "$device_type" "$runtime")
else
    udid=$(xcrun simctl create "Capy GPU smoke $(basename "$out")" "$device_type")
fi
printf '%s\n' "$udid" >"$out/simulator.udid"
cleanup() {
    xcrun simctl shutdown "$udid" >>"$out/simulator-cleanup.log" 2>&1 || :
    xcrun simctl delete "$udid" >>"$out/simulator-cleanup.log" 2>&1
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
xcrun simctl bootstatus "$udid" -b >"$out/boot.log" 2>&1
xcrun simctl ui "$udid" appearance light
xcrun simctl install "$udid" "$out/CapyGPU.app"
SIMCTL_CHILD_CAPY_STORAGE_DIR=sim-smoke xcrun simctl launch "$udid" art.capycanvas.ctkbringup >"$out/launch.log" 2>&1
rc=0
xcodebuild -xctestrun "$out/Smoke.xctestrun" -destination "platform=iOS Simulator,id=$udid" \
    -parallel-testing-enabled NO -resultBundlePath "$out/test.xcresult" test-without-building >"$out/test.log" 2>&1 || rc=$?
if [ "$rc" -ne 0 ]; then
    xcrun simctl io "$udid" screenshot "$out/failure.png" >"$out/failure-screenshot.log" 2>&1 || :
    xcrun simctl spawn "$udid" log show --last 3m --style compact --predicate 'process == "layer-apple-gpu"' >"$out/app.log" 2>&1 || :
fi
if [ -d "$out/test.xcresult" ]; then
    xcrun xcresulttool export attachments --path "$out/test.xcresult" --output-path "$out/screenshots"
fi
exit "$rc"
