# Arch Linux packaging

[Linux development](../../docs/development/linux.md)

`capycanvas-git/` contains the AUR recipe and `.SRCINFO`. It builds upstream Git
as the Flatpak does, packaging the ctk GPU UI client `apps/layer-linux-gpu` with
desktop integration and original license notices. A Wayland session and a
hardware Vulkan driver are required; the app uses no GTK libraries.

`prepare()` fetches Rust dependencies. `build()` runs
`node apps/layer-linux-gpu/package.mjs`, which also fetches original license
notices. makepkg's LTO is disabled because bundled SQLite's GCC objects cannot
link with Rust's LLVM linker.

## Build and install

From `packaging/arch/capycanvas-git`:

```bash
makepkg --syncdeps --install
```

For source development, use the [Linux prerequisites](../../docs/development/linux.md#prerequisites)
and launcher instead.

## Validate and submit

Build a clean package with Arch's `devtools`, then inspect it with `namcap`:

```bash
extra-x86_64-build
namcap PKGBUILD capycanvas-git-*.pkg.tar.zst
makepkg --printsrcinfo > .SRCINFO
```

Check installation, launch and removal in an isolated Arch environment. Submit
`PKGBUILD` and the matching `.SRCINFO` to the `capycanvas-git` AUR repository;
package archives and local build files stay out of that repository.
