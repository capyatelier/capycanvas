#!/usr/bin/env bash
set -euo pipefail
arch_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
source "$arch_root/packaging/arch/capycanvas-git/PKGBUILD"
gtk_reference=('cairo>=1.18.2' 'fontconfig>=2.17.0' 'freetype2' 'fribidi>=1.0.6' 'gdk-pixbuf2>=2.30.0' 'glib2' 'glib2-devel'
    'graphene>=1.10.0' 'gtk4>=1:4.22' 'harfbuzz>=11.0.0' 'libadwaita>=1:1.9' 'libdrm' 'libepoxy>=1.4' 'libffi>=3.0.0' 'libpng'
    'libthai>=0.1.9' 'libx11' 'libxcursor' 'libxdamage' 'libxext' 'libxfixes' 'libxi' 'libxinerama' 'libxrandr' 'libxrender'
    'meson>=1.8' 'ninja' 'pango' 'patchelf' 'pcre2>=10.32' 'python' 'shaderc' 'util-linux-libs>=2.23' 'vulkan-headers'
    'wayland-protocols>=1.48' 'xz' 'zlib')
arch_privilege=()
if (( EUID != 0 )); then arch_privilege=(sudo); fi
exec "${arch_privilege[@]}" pacman -Syu --needed \
    base-devel rust devtools namcap mutter gjs pipewire wireplumber gst-plugin-pipewire python-gobject python-pillow libxmlb colord imagemagick \
    "${depends[@]}" "${makedepends[@]}" "${gtk_reference[@]}" "$@"
