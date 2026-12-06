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
macos) contents=$app/Contents; executable_dir=$contents/MacOS; template=$here/macOS/Info.plist ;;
ios) contents=$app; executable_dir=$app; template=$here/iOS/Info.plist ;;
*) usage ;;
esac

rm -rf "$app"
mkdir -p "$executable_dir"
cp "$binary" "$executable_dir/$name"
sed -e "s/\$(EXECUTABLE_NAME)/$name/" -e "s/\$(PRODUCT_BUNDLE_IDENTIFIER)/$bundle_id/" "$template" > "$contents/Info.plist"
codesign --force --sign - "$app"
