#!/bin/bash
set -euo pipefail
trap 'CAPY_FAILURE=$?; printf "Apple release failed at line %s (exit %s)\n" "$LINENO" "$CAPY_FAILURE" >&2' ERR
CAPY_APP="$(cd "$(dirname "$0")" && pwd)"
CAPY_ROOT="$(cd "$CAPY_APP/../.." && pwd)"
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
case "${1:-}" in
  ipad) CAPY_RUST_TARGET=aarch64-apple-ios; CAPY_BUNDLE=ios ;;
  mac|mac-store) CAPY_RUST_TARGET=aarch64-apple-darwin; CAPY_BUNDLE=macos ;;
  *) echo 'Usage: release.sh ipad|mac|mac-store [build|export|publish]' >&2; exit 1 ;;
esac
CAPY_ACTION=${2:-build}
[[ $CAPY_ACTION == build || $CAPY_ACTION == export || $CAPY_ACTION == publish ]] || { echo 'Expected build, export or publish' >&2; exit 1; }
CAPY_VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$CAPY_ROOT/Cargo.toml")
CAPY_LABEL=${CAPY_BETA_VERSION:-$CAPY_VERSION}
CAPY_NAME=$(python3 "$CAPY_APP/release_bundle.py" name "$1" "$CAPY_LABEL")
CAPY_IDENTIFIER=$(python3 "$CAPY_APP/release_bundle.py" identifier "$1" "$CAPY_LABEL")
CAPY_OUT="$CAPY_ROOT/dist/apple-$1"
CAPY_ARCHIVE="$CAPY_OUT/CapyCanvas.xcarchive"
CAPY_APP_BUNDLE="$CAPY_ARCHIVE/Products/Applications/$CAPY_NAME.app"
CAPY_RESOURCES="$CAPY_APP_BUNDLE"
[[ $CAPY_BUNDLE == ios ]] || CAPY_RESOURCES+=/Contents/Resources
if [[ $CAPY_ACTION != build ]]; then
  [[ $1 != mac && -n "${CAPY_APPLE_TEAM:-}" && -d "$CAPY_ARCHIVE" && -f "${CAPY_APPLE_KEY:-}" &&
    -n "${CAPY_APPLE_KEY_ID:-}" && -n "${CAPY_APPLE_ISSUER:-}" ]] || { echo 'Store export needs an iPad or Mac Store archive and Apple credentials' >&2; exit 1; }
  CAPY_EXPORT_DESTINATION=export
  [[ $CAPY_ACTION != publish ]] || CAPY_EXPORT_DESTINATION=upload
  cat > "$CAPY_OUT/export.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>method</key><string>app-store-connect</string>
<key>destination</key><string>$CAPY_EXPORT_DESTINATION</string><key>teamID</key><string>$CAPY_APPLE_TEAM</string>
<key>signingStyle</key><string>automatic</string><key>manageAppVersionAndBuildNumber</key><false/></dict></plist>
PLIST
  exec xcodebuild -exportArchive -archivePath "$CAPY_ARCHIVE" -exportOptionsPlist "$CAPY_OUT/export.plist" \
    -exportPath "$CAPY_OUT/export" -allowProvisioningUpdates -authenticationKeyPath "$CAPY_APPLE_KEY" \
    -authenticationKeyID "$CAPY_APPLE_KEY_ID" -authenticationKeyIssuerID "$CAPY_APPLE_ISSUER"
fi
cd "$CAPY_ROOT"
rm -rf "$CAPY_OUT"
mkdir -p "$CAPY_OUT"
CAPY_MINIMUM=$(python3 "$CAPY_APP/release_bundle.py" minimum "$1")
if [[ $CAPY_BUNDLE == ios ]]; then export IPHONEOS_DEPLOYMENT_TARGET=$CAPY_MINIMUM; else export MACOSX_DEPLOYMENT_TARGET=$CAPY_MINIMUM; fi
CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --locked --release \
  --features release-identity --target "$CAPY_RUST_TARGET" -p layer-apple-gpu --bin layer-apple-gpu 2>&1 | tee "$CAPY_OUT/cargo.log"
CAPY_BINARY="${CARGO_TARGET_DIR:-$CAPY_ROOT/target}/$CAPY_RUST_TARGET/release/layer-apple-gpu"
sh "$CAPY_APP/bundle.sh" "$CAPY_BUNDLE" "$CAPY_BINARY" "$CAPY_APP_BUNDLE" "$CAPY_IDENTIFIER"
mkdir "$CAPY_ARCHIVE/dSYMs"
cp -RL "$CAPY_BINARY.dSYM" "$CAPY_ARCHIVE/dSYMs/$CAPY_NAME.app.dSYM"
python3 "$CAPY_APP/release_bundle.py" bundle "$1" "$CAPY_ARCHIVE" "$CAPY_LABEL" 2>&1 | tee "$CAPY_OUT/bundle.log"
node "$CAPY_APP/package-notices.mjs" "$CAPY_APP/Cargo.toml" "$CAPY_RESOURCES/licenses" "$CAPY_RUST_TARGET"
if [[ -z "${CAPY_APPLE_TEAM:-}" ]]; then
  CAPY_SIGNING=(--sign -)
elif [[ $1 == mac ]]; then
  CAPY_SIGNING=(--sign 'Developer ID Application' --timestamp)
else
  CAPY_SIGNING=(--sign 'Apple Development')
fi
[[ $CAPY_BUNDLE == ios ]] || CAPY_SIGNING+=(--options runtime --entitlements "$CAPY_APP/macOS/CapyCanvas.entitlements")
codesign --force "${CAPY_SIGNING[@]}" "$CAPY_APP_BUNDLE"
codesign --verify --strict --verbose=2 "$CAPY_APP_BUNDLE"
[[ $1 != mac ]] && exit 0
mkdir "$CAPY_OUT/dmg"
ditto "$CAPY_APP_BUNDLE" "$CAPY_OUT/dmg/$CAPY_NAME.app"
ln -s /Applications "$CAPY_OUT/dmg/Applications"
CAPY_DMG="$CAPY_ROOT/dist/capycanvas-$CAPY_LABEL-macos-arm64.dmg"
CAPY_DMG_SIZE=$(python3 - "$CAPY_OUT/dmg" <<'PY'
import os, sys
def fail(error):
    raise error
size = sum(max(os.lstat(os.path.join(parent, name)).st_size, 4096)
           for parent, directories, files in os.walk(sys.argv[1], followlinks=False, onerror=fail)
           for name in directories + files)
print(f'{max(128, (2 * size + 1048575) // 1048576 + 64)}m')
PY
)
{ printf 'DMG capacity: %s (HFS+)\n' "$CAPY_DMG_SIZE"; df -h "$CAPY_OUT"; du -sh "$CAPY_OUT/dmg"; hdiutil info; } > "$CAPY_OUT/dmg.log" 2>&1
hdiutil create -verbose -fs HFS+ -size "$CAPY_DMG_SIZE" -volname "$CAPY_NAME" -srcfolder "$CAPY_OUT/dmg" -format UDZO -ov "$CAPY_DMG" 2>&1 | tee -a "$CAPY_OUT/dmg.log"
hdiutil verify -verbose "$CAPY_DMG" 2>&1 | tee -a "$CAPY_OUT/dmg.log"
[[ -n "${CAPY_APPLE_TEAM:-}" ]] || exit 0
codesign --sign 'Developer ID Application' --timestamp "$CAPY_DMG"
CAPY_NOTARY=(--key "$CAPY_APPLE_KEY" --key-id "$CAPY_APPLE_KEY_ID" --issuer "$CAPY_APPLE_ISSUER")
CAPY_SUBMISSION=$(xcrun notarytool submit "$CAPY_DMG" "${CAPY_NOTARY[@]}" --output-format json | jq -r .id)
for _ in 1 2 3 4 5; do xcrun notarytool wait "$CAPY_SUBMISSION" "${CAPY_NOTARY[@]}" && break; sleep 60; done
xcrun stapler staple "$CAPY_DMG" || { xcrun notarytool log "$CAPY_SUBMISSION" "${CAPY_NOTARY[@]}"; exit 1; }
spctl --assess --type open --context context:primary-signature --verbose "$CAPY_DMG"
