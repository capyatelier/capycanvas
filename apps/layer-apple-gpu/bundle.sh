#!/bin/sh
set -eu

usage() {
    echo "usage: $0 macos|ios BINARY APP_DIR [BUNDLE_ID]" >&2
    exit 2
}

[ $# -ge 3 ] || usage
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
platform=$1
binary=$2
app=$3
bundle_id=${4:-art.capycanvas.ctkbringup}
name=$(basename "$binary")

case $platform in
macos) contents=$app/Contents; executable_dir=$contents/MacOS; resources=$contents/Resources; template=$here/macOS/Info.plist; target=aarch64-apple-darwin ;;
ios) contents=$app; executable_dir=$app; resources=$app; template=$here/iOS/Info.plist; target=aarch64-apple-ios ;;
*) usage ;;
esac

rm -rf "$app"
mkdir -p "$executable_dir"
cp "$binary" "$executable_dir/$name"
sed -e "s/\$(EXECUTABLE_NAME)/$name/" -e "s/\$(PRODUCT_BUNDLE_IDENTIFIER)/$bundle_id/" "$template" > "$contents/Info.plist"
node "$here/package-notices.mjs" "$here/Cargo.toml" "$resources/packaged" "$target"
codesign --force --sign - "$app"
